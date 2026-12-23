//! Deterministic zero-allocation CPU Push Field (ADR-0002).
//!
//! `PushField` is plain `Copy` data with fixed inline storage (`MAX_PUSHES`), so it can be
//! snapshotted directly into `Rewind`, hashed with `PushField::hash_into`, ticked identically
//! across replays under `Bubbles`, sampled by `sim::Rope::tick_with_pushes`, and uploaded to
//! `shaders/sprite.wgsl` via `Frame::push_field` without touching the heap or reading back from
//! the GPU (rules R4, R6, R7).

use crate::bubbles::Bubbles;
use crate::sim::StateHash;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

/// Maximum number of active velocity impulses stored inline in a `PushField`.
pub const MAX_PUSHES: usize = 32;

/// Kind of decaying world-space velocity impulse stored in a `PushField`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PushKind {
    /// Directional wake (e.g. a moving actor parting grass or brushing a hanging rope),
    /// decaying with a damped spring-back rebound.
    Wake { vel: Vec2 },
    /// Radial outward blast from `pos` at `speed`, decaying with a damped spring-back rebound.
    Blast { speed: f32 },
    /// Localized directional gust with smooth linear decay (`1.0 - t`).
    Gust { vel: Vec2 },
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct PushEntry {
    pos: Vec2,
    radius: f32,
    age: f32,
    decay_ticks: f32,
    kind: PushKind,
}

impl PushEntry {
    const EMPTY: PushEntry = PushEntry {
        pos: Vec2::ZERO,
        radius: 0.0,
        age: 0.0,
        decay_ticks: 1.0,
        kind: PushKind::Blast { speed: 0.0 },
    };

    #[inline]
    fn progress(&self) -> f32 {
        (self.age / self.decay_ticks).clamp(0.0, 1.0)
    }

    #[inline]
    fn envelope(&self) -> f32 {
        let t = self.progress();
        match self.kind {
            PushKind::Wake { .. } | PushKind::Blast { .. } => (-3.0 * t).exp() * (t * std::f32::consts::TAU * 1.25).cos(),
            PushKind::Gust { .. } => 1.0 - t,
        }
    }
}

/// Packed 32-byte GPU representation of one Push Field entry (`shaders/sprite.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
#[doc(hidden)]
pub struct PushRaw {
    /// `(pos.x, pos.y, radius, kind_code)` where `0.0` = `Wake`/`Gust` and `1.0` = `Blast`.
    pub pos_rad_kind: [f32; 4],
    /// `(vel.x, vel.y, envelope_or_speed_env, 0.0)`.
    pub vel_env: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<PushRaw>() == 32);

impl PushRaw {
    #[inline]
    #[doc(hidden)]
    pub fn wake(pos: Vec2, vel: Vec2, radius: f32, env: f32) -> PushRaw {
        PushRaw { pos_rad_kind: [pos.x, pos.y, radius, 0.0], vel_env: [vel.x, vel.y, env, 0.0] }
    }

    #[inline]
    #[doc(hidden)]
    pub fn blast(pos: Vec2, speed: f32, radius: f32, env: f32) -> PushRaw {
        PushRaw { pos_rad_kind: [pos.x, pos.y, radius, 1.0], vel_env: [0.0, 0.0, speed * env, 0.0] }
    }

    #[inline]
    fn from_entry(e: &PushEntry) -> PushRaw {
        let env = e.envelope();
        match e.kind {
            PushKind::Wake { vel } | PushKind::Gust { vel } => PushRaw::wake(e.pos, vel, e.radius, env),
            PushKind::Blast { speed } => PushRaw::blast(e.pos, speed, e.radius, env),
        }
    }
}

/// Uniform buffer layout bound at `@group(1) @binding(6)` in `shaders/sprite.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
#[doc(hidden)]
pub struct PushFieldUniform {
    /// `[active_push_count, fluid_cell_scale_or_0, 0, 0]`.
    pub count: [u32; 4],
    pub items: [PushRaw; MAX_PUSHES],
}

const _: () = assert!(std::mem::size_of::<PushFieldUniform>() == 16 + MAX_PUSHES * 32);

/// Deterministic fixed-capacity CPU Push Field of decaying world-space velocity impulses
/// (`Wake`, `Blast`, `Gust`) shared by `sim::Rope` and `.sway()` foliage sprites.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PushField {
    entries: [PushEntry; MAX_PUSHES],
    len: u8,
}

impl Default for PushField {
    fn default() -> Self {
        PushField::new()
    }
}

impl PushField {
    /// Creates an empty `PushField`.
    pub const fn new() -> PushField {
        PushField { entries: [PushEntry::EMPTY; MAX_PUSHES], len: 0 }
    }

    /// Number of currently active impulses (`0..=MAX_PUSHES`).
    #[inline]
    pub fn len(&self) -> usize {
        (self.len as usize).min(MAX_PUSHES)
    }

    /// Whether no impulses are active.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Removes all active impulses without allocating.
    pub fn clear(&mut self) {
        let n = self.len();
        for slot in &mut self.entries[..n] {
            *slot = PushEntry::EMPTY;
        }
        self.len = 0;
    }

    /// Records a directional `Wake` impulse at `pos` with velocity `vel`, radial reach `radius`,
    /// and lifetime `decay_ticks`. Non-finite inputs or non-positive `radius`/`decay_ticks` are ignored.
    pub fn wake(&mut self, pos: Vec2, vel: Vec2, radius: f32, decay_ticks: f32) {
        if !pos.is_finite() || !vel.is_finite() || !radius.is_finite() || !decay_ticks.is_finite() || radius <= 0.0 || decay_ticks <= 0.0 {
            return;
        }
        self.insert(PushEntry { pos, radius, age: 0.0, decay_ticks, kind: PushKind::Wake { vel } });
    }

    /// Records a radial `Blast` impulse at `pos` pushing outward at `speed` within `radius` over
    /// `decay_ticks`. Non-finite inputs or non-positive `radius`/`decay_ticks` are ignored.
    pub fn blast(&mut self, pos: Vec2, speed: f32, radius: f32, decay_ticks: f32) {
        if !pos.is_finite() || !speed.is_finite() || !radius.is_finite() || !decay_ticks.is_finite() || radius <= 0.0 || decay_ticks <= 0.0 {
            return;
        }
        self.insert(PushEntry { pos, radius, age: 0.0, decay_ticks, kind: PushKind::Blast { speed } });
    }

    /// Records a localized directional `Gust` impulse at `pos` with velocity `vel`, radial reach
    /// `radius`, and linear decay over `decay_ticks`. Non-finite inputs or non-positive
    /// `radius`/`decay_ticks` are ignored.
    pub fn gust(&mut self, pos: Vec2, vel: Vec2, radius: f32, decay_ticks: f32) {
        if !pos.is_finite() || !vel.is_finite() || !radius.is_finite() || !decay_ticks.is_finite() || radius <= 0.0 || decay_ticks <= 0.0 {
            return;
        }
        self.insert(PushEntry { pos, radius, age: 0.0, decay_ticks, kind: PushKind::Gust { vel } });
    }

    fn insert(&mut self, entry: PushEntry) {
        let len = self.len();
        if len < MAX_PUSHES {
            self.entries[len] = entry;
            self.len = (len + 1) as u8;
            return;
        }
        // Deterministically evict the entry with the highest `age / decay_ticks`, tie-breaking by lowest index.
        let mut evict = 0usize;
        let mut best_progress = self.entries[0].progress();
        for i in 1..MAX_PUSHES {
            let p = self.entries[i].progress();
            if p > best_progress {
                best_progress = p;
                evict = i;
            }
        }
        self.entries.copy_within(evict + 1..MAX_PUSHES, evict);
        self.entries[MAX_PUSHES - 1] = entry;
    }

    /// Evaluates the summed world-space velocity impulse at `pos`. Returns `Vec2::ZERO` for
    /// non-finite positions or when no active impulses cover `pos`.
    pub fn sample(&self, pos: Vec2) -> Vec2 {
        if !pos.is_finite() {
            return Vec2::ZERO;
        }
        let n = self.len();
        let mut sum = Vec2::ZERO;
        for e in &self.entries[..n] {
            let delta = pos - e.pos;
            let d2 = delta.length_squared();
            let r2 = e.radius * e.radius;
            if d2 >= r2 {
                continue;
            }
            let d = d2.sqrt();
            if d >= e.radius {
                continue;
            }
            let u = 1.0 - d / e.radius;
            let falloff = u * u;
            let env = e.envelope();
            match e.kind {
                PushKind::Wake { vel } | PushKind::Gust { vel } => {
                    sum += vel * (falloff * env);
                }
                PushKind::Blast { speed } => {
                    if d >= 1e-4 {
                        sum += (delta / d) * (falloff * (speed * env));
                    }
                }
            }
        }
        sum
    }

    /// Advances every active impulse by `bubbles.rate_at(entry.pos)` (freezing bit-identically at
    /// rate `0`) and removes expired entries (`age >= decay_ticks`) by compacting in place while
    /// preserving deterministic order. Zero heap allocations.
    pub fn tick(&mut self, bubbles: &Bubbles) {
        let old_len = self.len();
        let mut write = 0usize;
        for read in 0..old_len {
            let mut e = self.entries[read];
            let rate = bubbles.rate_at(e.pos);
            if rate > 0.0 {
                e.age += rate;
            }
            if e.age < e.decay_ticks {
                self.entries[write] = e;
                write += 1;
            }
        }
        for slot in &mut self.entries[write..old_len] {
            *slot = PushEntry::EMPTY;
        }
        self.len = write as u8;
    }

    /// Writes the full simulation state of this Push Field into `h` with zero heap allocations.
    pub fn hash_into(&self, h: &mut StateHash) {
        let n = self.len();
        h.write_pod(&self.len);
        for e in &self.entries[..n] {
            h.write_pod(&[e.pos.x.to_bits(), e.pos.y.to_bits(), e.radius.to_bits(), e.age.to_bits(), e.decay_ticks.to_bits()]);
            match e.kind {
                PushKind::Wake { vel } => {
                    h.write_pod(&0u8);
                    h.write_pod(&[vel.x.to_bits(), vel.y.to_bits()]);
                }
                PushKind::Blast { speed } => {
                    h.write_pod(&1u8);
                    h.write_pod(&speed.to_bits());
                }
                PushKind::Gust { vel } => {
                    h.write_pod(&2u8);
                    h.write_pod(&[vel.x.to_bits(), vel.y.to_bits()]);
                }
            }
        }
    }

    /// Appends active entries (with precomputed CPU envelopes) into `dst` up to `MAX_PUSHES`.
    #[doc(hidden)]
    pub fn write_raw(&self, dst: &mut [PushRaw; MAX_PUSHES], count: &mut usize, dropped: &mut u32) {
        let n = self.len();
        for e in &self.entries[..n] {
            if *count < MAX_PUSHES {
                dst[*count] = PushRaw::from_entry(e);
                *count += 1;
            } else {
                *dropped += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bubbles::BubbleShape;
    use crate::test_alloc::alloc_count;

    #[test]
    fn push_field_tick_sample_and_hash_allocate_nothing() {
        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(64.0, 50.0), 16.0), 0.25);

        let mut field = PushField::new();
        for i in 0..16 {
            field.wake(Vec2::new(i as f32 * 4.0, 50.0), Vec2::new(2.0, 0.0), 24.0, 20.0);
        }
        field.blast(Vec2::new(32.0, 50.0), 4.0, 32.0, 15.0);
        field.gust(Vec2::new(48.0, 50.0), Vec2::new(-1.5, 0.0), 40.0, 30.0);

        // Warm-up.
        let _ = field.sample(Vec2::new(36.0, 50.0));
        field.tick(&bubbles);
        let mut h = StateHash::new();
        field.hash_into(&mut h);
        let _ = h.finish();

        let before = alloc_count();
        for i in 0..64 {
            field.wake(Vec2::new(i as f32, 50.0), Vec2::new(1.0, 0.0), 16.0, 10.0);
            let _ = field.sample(Vec2::new(36.0, 50.0));
            field.tick(&bubbles);
            let mut hash = StateHash::new();
            field.hash_into(&mut hash);
            assert_ne!(hash.finish(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "PushField operations allocated {} times", after - before);
    }
}
