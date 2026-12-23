//! Shared rolling async checkpoint ring for O(1) fast clips (`Engine::keep_clips`) and
//! bug reports (SPEC.md section 18.5, ADR-0004).
//!
//! When inactive (`kept_ticks == 0`), every check reduces to a single integer comparison with
//! zero heap allocations and zero GPU staging buffers (rule R9). When active, snaps CPU
//! `WorldSave` state and starts a non-blocking async GPU readback (`Renderer::begin_gpu_save`)
//! every `(kept_ticks / 2).clamp(120, 300)` ticks, retaining up to [`MAX_CHECKPOINTS`] (3)
//! completed checkpoints in chronological order covering `[now - kept_ticks, now]`.

#![cfg_attr(not(all(feature = "clips", feature = "bugs")), allow(dead_code))]

use crate::save::{GpuSave, WorldSave};

/// Minimum number of completed rolling `WorldSave` checkpoints retained in memory.
/// Larger windows (`kept_ticks > 600`) automatically retain `kept_ticks.div_ceil(interval) + 1`
/// checkpoints so the ring always spans `[now - kept_ticks, now]` across evictions.
pub const MAX_CHECKPOINTS: usize = 3;

/// Minimum spacing (in `Time::played` ticks) between consecutive rolling checkpoints.
pub const MIN_CHECKPOINT_INTERVAL: u64 = 120;

/// Maximum spacing (in `Time::played` ticks) between consecutive rolling checkpoints.
pub const MAX_CHECKPOINT_INTERVAL: u64 = 300;

/// Computes the checkpoint spacing in ticks for a rolling window of `kept_ticks`.
/// Returns 0 when `kept_ticks == 0` (inactive).
#[inline]
pub(crate) const fn checkpoint_interval(kept_ticks: u64) -> u64 {
    if kept_ticks == 0 {
        0
    } else {
        let half = kept_ticks / 2;
        if half < MIN_CHECKPOINT_INTERVAL {
            MIN_CHECKPOINT_INTERVAL
        } else if half > MAX_CHECKPOINT_INTERVAL {
            MAX_CHECKPOINT_INTERVAL
        } else {
            half
        }
    }
}

/// Computes how many completed checkpoints must be retained so that evicting the oldest
/// checkpoint never leaves `[now - kept_ticks, now]` uncovered.
#[inline]
pub(crate) const fn max_checkpoints_for(kept_ticks: u64, interval: u64) -> usize {
    if kept_ticks == 0 || interval == 0 {
        0
    } else {
        let needed = kept_ticks.div_ceil(interval) as usize + 1;
        if needed > MAX_CHECKPOINTS { needed } else { MAX_CHECKPOINTS }
    }
}

/// Shared rolling ring of completed `WorldSave` checkpoints plus at most one in-flight
/// CPU+async-GPU capture pair, serving both `Clips` and `Bugs`.
pub(crate) struct CheckpointRing {
    clips_kept: u64,
    bugs_kept: u64,
    kept_ticks: u64,
    interval: u64,
    max_checkpoints: usize,
    next_capture: u64,
    pending: Option<(u64, WorldSave)>,
    /// Set when `pending` is discarded mid-flight (`clear` / disabled) so the engine still
    /// polls and discards the stale GPU readback completion once, unmapping staging cleanly.
    draining_gpu: bool,
    completed: Vec<WorldSave>,
}

impl Default for CheckpointRing {
    fn default() -> Self {
        Self::new()
    }
}

impl CheckpointRing {
    /// Creates an inactive ring with zero heap allocations (rule R9).
    pub(crate) const fn new() -> Self {
        CheckpointRing {
            clips_kept: 0,
            bugs_kept: 0,
            kept_ticks: 0,
            interval: 0,
            max_checkpoints: 0,
            next_capture: 0,
            pending: None,
            draining_gpu: false,
            completed: Vec::new(),
        }
    }

    /// Whether rolling checkpoints are currently enabled (`kept_ticks > 0`).
    #[inline]
    pub(crate) fn is_enabled(&self) -> bool {
        self.kept_ticks > 0
    }

    /// Whether the ring needs any per-frame attention (either enabled or draining a stale
    /// in-flight GPU readback). When `false`, normal frames pay one check and zero work (rule R9).
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.kept_ticks > 0 || self.draining_gpu
    }

    /// Whether an async GPU readback owned by this ring needs non-blocking polling.
    #[inline]
    pub(crate) fn needs_poll(&self) -> bool {
        self.pending.is_some() || self.draining_gpu
    }

    /// Updates the clip retention window in ticks (keeping the max of clips and bugs windows).
    pub(crate) fn set_clips_window(&mut self, clips_ticks: u64, current_played: u64) {
        self.enable_for(clips_ticks, self.bugs_kept, current_played);
    }

    /// Updates the bug-report retention window in ticks (keeping the max of clips and bugs windows).
    pub(crate) fn set_bugs_window(&mut self, bugs_ticks: u64, current_played: u64) {
        self.enable_for(self.clips_kept, bugs_ticks, current_played);
    }

    /// Sets both clips and bugs retention windows, sizing the shared ring to `max(clips_ticks, bugs_ticks)`.
    pub(crate) fn enable_for(&mut self, clips_ticks: u64, bugs_ticks: u64, current_played: u64) {
        self.clips_kept = clips_ticks;
        self.bugs_kept = bugs_ticks;
        self.set_window(clips_ticks.max(bugs_ticks), current_played);
    }

    /// Configures the active rolling window in ticks (`0` disables checkpoints and drops stored saves).
    pub(crate) fn set_window(&mut self, kept_ticks: u64, current_played: u64) {
        let interval = checkpoint_interval(kept_ticks);
        if kept_ticks == 0 {
            if self.pending.take().is_some() {
                self.draining_gpu = true;
            }
            self.completed.clear();
            self.kept_ticks = 0;
            self.interval = 0;
            self.max_checkpoints = 0;
            self.next_capture = 0;
            return;
        }
        let was_disabled = self.kept_ticks == 0;
        self.kept_ticks = kept_ticks;
        self.interval = interval;
        self.max_checkpoints = max_checkpoints_for(kept_ticks, interval);
        if self.completed.len() > self.max_checkpoints {
            let excess = self.completed.len() - self.max_checkpoints;
            self.completed.drain(..excess);
        }
        if was_disabled {
            self.next_capture = current_played.saturating_add(interval);
        } else {
            let ceiling = current_played.saturating_add(interval);
            if self.next_capture > ceiling {
                self.next_capture = ceiling;
            }
        }
    }

    /// Whether a new CPU+GPU checkpoint capture should start at `played` (after rendering tick `played`).
    #[inline]
    pub(crate) fn should_capture(&self, played: u64) -> bool {
        self.kept_ticks > 0 && self.pending.is_none() && !self.draining_gpu && played >= self.next_capture
    }

    /// Records the CPU `WorldSave` and async GPU readback `token` for an in-flight checkpoint.
    pub(crate) fn begin_pending(&mut self, token: u64, cpu: WorldSave) {
        let played = cpu.played();
        self.pending = Some((token, cpu));
        self.next_capture = played.saturating_add(self.interval);
    }

    /// Completes the in-flight checkpoint if `token` matches, attaching `gpu` and pushing it
    /// into the rolling ring (evicting oldest past [`MAX_CHECKPOINTS`]). Returns `true` when
    /// a new completed checkpoint was committed.
    pub(crate) fn complete_pending(&mut self, token: u64, gpu: GpuSave) -> bool {
        if let Some((pending_token, mut cpu)) = self.pending.take() {
            if pending_token == token {
                cpu.gpu = Some(gpu);
                self.push_completed(cpu);
                self.draining_gpu = false;
                return true;
            }
            // Different token (e.g., an unrelated external readback completed first).
            self.pending = Some((pending_token, cpu));
        } else if self.draining_gpu {
            self.draining_gpu = false;
        }
        false
    }

    /// Called when `Renderer::poll_gpu_save` returned `None` and the renderer reports no
    /// readback in flight (e.g., map failure): drops pending state so future captures proceed.
    pub(crate) fn on_gpu_idle(&mut self) {
        self.pending = None;
        self.draining_gpu = false;
    }

    fn push_completed(&mut self, save: WorldSave) {
        let played = save.played();
        // Maintain strictly increasing chronological order by `played`.
        while self.completed.last().is_some_and(|last| last.played() >= played) {
            self.completed.pop();
        }
        let limit = self.max_checkpoints.max(MAX_CHECKPOINTS);
        if self.completed.len() >= limit {
            let excess = self.completed.len() + 1 - limit;
            self.completed.drain(..excess);
        }
        self.completed.push(save);
    }

    /// Returns the oldest completed checkpoint's `played` tick once the ring covers the full
    /// `[now_played - kept_ticks, now_played]` window (`oldest <= now_played.saturating_sub(kept_ticks)`),
    /// indicating that recorded input strictly before `oldest` can be pruned safely.
    pub(crate) fn prune_floor(&self, now_played: u64) -> Option<u64> {
        if self.kept_ticks == 0 {
            return None;
        }
        let oldest = self.oldest_completed_played()?;
        (oldest <= now_played.saturating_sub(self.kept_ticks)).then_some(oldest)
    }

    /// Newest completed checkpoint whose `played` tick is `<= played`, if any.
    pub(crate) fn latest_at_or_before(&self, played: u64) -> Option<&WorldSave> {
        self.completed.iter().rev().find(|cp| cp.played() <= played)
    }

    /// The `played` tick of the oldest completed checkpoint in the ring, if any.
    pub(crate) fn oldest_completed_played(&self) -> Option<u64> {
        self.completed.first().map(WorldSave::played)
    }

    /// Iterates completed checkpoints from newest to oldest.
    pub(crate) fn iter_rev(&self) -> impl Iterator<Item = &WorldSave> {
        self.completed.iter().rev()
    }

    /// The newest completed checkpoint in the ring, if any.
    #[allow(dead_code)]
    pub(crate) fn latest_completed(&self) -> Option<&WorldSave> {
        self.completed.last()
    }

    /// Number of completed checkpoints currently held (`0..=MAX_CHECKPOINTS`).
    pub(crate) fn completed_count(&self) -> usize {
        self.completed.len()
    }

    /// Drops any completed or in-flight checkpoints at or after `played` (e.g., after scrubbing
    /// back in debug time controls and diverging onto a new timeline).
    pub(crate) fn discard_from(&mut self, played: u64) {
        if self.completed.last().is_some_and(|last| last.played() >= played) {
            self.completed.retain(|cp| cp.played() < played);
            if self.kept_ticks > 0 {
                let floor = self.completed.last().map_or(played, |cp| cp.played().saturating_add(self.interval));
                self.next_capture = self.next_capture.min(floor);
            }
        }
        if self.pending.as_ref().is_some_and(|(_, cpu)| cpu.played() >= played) {
            self.pending = None;
            self.draining_gpu = true;
            if self.kept_ticks > 0 {
                self.next_capture = played.saturating_add(self.interval);
            }
        }
    }

    /// Drops all checkpoints and marks any in-flight capture stale (called on `Engine::load_world`
    /// and `Engine::edit_state` so stale checkpoints from another timeline are never reused).
    pub(crate) fn clear(&mut self, current_played: u64) {
        if self.pending.take().is_some() {
            self.draining_gpu = true;
        }
        self.completed.clear();
        if self.kept_ticks > 0 {
            self.next_capture = current_played.saturating_add(self.interval);
        }
    }

    /// Replaces any stale checkpoints after `Engine::load_world`: if the loaded save includes GPU
    /// state and checkpoints are active, seeds it as the baseline checkpoint at `save.played()`
    /// so `save_clip` and `save_bug_report` work immediately after Continue/Load; otherwise clears
    /// and schedules an immediate capture at the next rendered frame.
    pub(crate) fn reset_after_load(&mut self, save: &WorldSave) {
        let played = save.played();
        self.clear(played);
        if self.kept_ticks > 0 {
            if save.gpu.is_some() {
                self.push_completed(save.clone());
            } else {
                self.next_capture = played;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::cpu::dummy_world_save as dummy_save;

    #[test]
    fn inactive_by_default_and_interval_clamps_to_120_300() {
        let mut ring = CheckpointRing::new();
        assert!(!ring.is_enabled());
        assert!(!ring.is_active());
        assert!(!ring.needs_poll());
        assert!(!ring.should_capture(10_000));
        assert_eq!(ring.completed_count(), 0);
        assert_eq!(ring.prune_floor(10_000), None);

        assert_eq!(checkpoint_interval(0), 0);
        assert_eq!(checkpoint_interval(60), 120);
        assert_eq!(checkpoint_interval(240), 120);
        assert_eq!(checkpoint_interval(300), 150);
        assert_eq!(checkpoint_interval(600), 300);
        assert_eq!(checkpoint_interval(1800), 300);

        // Shared clips + bugs window takes max(clips, bugs).
        ring.enable_for(240, 600, 0);
        assert!(ring.is_enabled());
        assert_eq!(ring.kept_ticks, 600);
        assert_eq!(ring.interval, 300);
        assert!(!ring.should_capture(299));
        assert!(ring.should_capture(300));
    }

    #[test]
    fn rolling_ring_evicts_past_three_and_computes_prune_floor() {
        let mut ring = CheckpointRing::new();
        ring.set_clips_window(240, 0); // interval = 120

        // Capture 120, 240, 360, 480.
        for (i, tick) in [120u64, 240, 360, 480].into_iter().enumerate() {
            assert!(ring.should_capture(tick), "should capture at {tick}");
            let token = i as u64 + 1;
            ring.begin_pending(token, dummy_save(tick));
            assert!(!ring.should_capture(tick + 1), "must not overlap while pending");
            assert!(ring.needs_poll());
            assert!(ring.complete_pending(token, GpuSave::default()));
            assert!(!ring.needs_poll());
            assert!(ring.latest_completed().unwrap().has_gpu());
        }

        assert_eq!(ring.completed_count(), MAX_CHECKPOINTS);
        assert_eq!(ring.oldest_completed_played(), Some(240));
        assert_eq!(ring.latest_completed().map(WorldSave::played), Some(480));
        assert_eq!(ring.latest_at_or_before(239).map(WorldSave::played), None);
        assert_eq!(ring.latest_at_or_before(240).map(WorldSave::played), Some(240));
        assert_eq!(ring.latest_at_or_before(359).map(WorldSave::played), Some(240));
        assert_eq!(ring.latest_at_or_before(360).map(WorldSave::played), Some(360));
        assert_eq!(ring.latest_at_or_before(500).map(WorldSave::played), Some(480));

        // Window of 240 ticks is covered once now - 240 >= oldest (240), i.e., now >= 480.
        assert_eq!(ring.prune_floor(479), None);
        assert_eq!(ring.prune_floor(480), Some(240));
        assert_eq!(ring.prune_floor(599), Some(240));
    }

    #[test]
    fn clear_and_discard_from_drop_stale_entries_and_drain_in_flight_gpu() {
        let mut ring = CheckpointRing::new();
        ring.set_clips_window(240, 0);

        ring.begin_pending(1, dummy_save(120));
        assert!(ring.complete_pending(1, GpuSave::default()));
        ring.begin_pending(2, dummy_save(240));
        assert!(ring.complete_pending(2, GpuSave::default()));
        ring.begin_pending(3, dummy_save(360));

        // Diverging from tick 200 drops 240 and the pending 360, keeping 120.
        ring.discard_from(200);
        assert_eq!(ring.completed_count(), 1);
        assert_eq!(ring.oldest_completed_played(), Some(120));
        assert!(ring.needs_poll(), "stale in-flight GPU readback must still drain");
        assert!(!ring.complete_pending(3, GpuSave::default()), "stale token must be discarded");
        assert!(!ring.needs_poll());

        // Full clear resets everything and schedules next capture relative to current_played.
        ring.begin_pending(4, dummy_save(400));
        ring.clear(410);
        assert_eq!(ring.completed_count(), 0);
        assert!(ring.needs_poll());
        ring.on_gpu_idle();
        assert!(!ring.needs_poll());
        assert!(!ring.should_capture(529));
        assert!(ring.should_capture(530));
    }

    #[test]
    fn large_window_expands_capacity_so_prune_floor_and_clips_work() {
        let mut ring = CheckpointRing::new();
        // 12 seconds = 720 ticks (> 600), interval = 300 -> needs ceil(720/300)+1 = 4 checkpoints.
        ring.set_clips_window(720, 0);
        assert_eq!(ring.interval, 300);
        assert_eq!(ring.max_checkpoints, 4);

        for (i, tick) in [300u64, 600, 900, 1200, 1500].into_iter().enumerate() {
            assert!(ring.should_capture(tick), "should capture at {tick}");
            let token = i as u64 + 1;
            ring.begin_pending(token, dummy_save(tick));
            assert!(ring.complete_pending(token, GpuSave::default()));
        }

        // Ring holds [600, 900, 1200, 1500]: window [1500 - 720 = 780, 1500] is covered by 600!
        assert_eq!(ring.completed_count(), 4);
        assert_eq!(ring.oldest_completed_played(), Some(600));
        assert_eq!(ring.prune_floor(1500), Some(600));
        assert_eq!(ring.latest_at_or_before(780).map(WorldSave::played), Some(600));

        // 20 seconds = 1200 ticks, interval = 300 -> needs 5 checkpoints.
        ring.set_clips_window(1200, 1500);
        assert_eq!(ring.max_checkpoints, 5);
        ring.begin_pending(6, dummy_save(1800));
        assert!(ring.complete_pending(6, GpuSave::default()));
        assert_eq!(ring.completed_count(), 5);
        assert_eq!(ring.prune_floor(1800), Some(600));

        // reset_after_load with GPU save seeds it as baseline checkpoint.
        let mut loaded = dummy_save(420);
        loaded.gpu = Some(GpuSave::default());
        ring.reset_after_load(&loaded);
        assert_eq!(ring.completed_count(), 1);
        assert_eq!(ring.oldest_completed_played(), Some(420));
        assert_eq!(ring.latest_at_or_before(420).map(WorldSave::played), Some(420));
    }
}
