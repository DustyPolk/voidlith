//! Shared camera-shifted temporal ping-pong state for multi-frame GPU passes
//! (`GiPass`, `TrailsPass`, `QuantizePass`, and Frame History).

use glam::Vec2;

/// One frame's temporal transition: which ping-pong slot to read/write, how far the camera
/// origin moved in internal pixels since the previous frame, and whether the previous frame's
/// buffer is valid to carry forward.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct TemporalStep {
    /// Ping-pong slot holding the previous frame's buffer (`0` or `1`).
    pub read: usize,
    /// Ping-pong slot to write this frame's output into (`1 - read`).
    pub write: usize,
    /// Camera origin delta (`origin - prev_origin`), or `Vec2::ZERO` when `!carried`.
    pub shift: Vec2,
    /// Whether the previous frame's buffer can be carried forward into this frame.
    pub carried: bool,
}

/// Tracks ping-pong slot alternation, previous camera origin, and frame continuity for passes
/// that carry history across consecutive frames.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct TemporalState {
    slot: usize,
    origin: Vec2,
    last_frame: u64,
}

impl TemporalState {
    pub(crate) fn new() -> TemporalState {
        TemporalState::default()
    }

    /// Advances the temporal state to `frame_no` at world-space top-left `origin`, checking
    /// whether the previous frame's history is contiguous and overlaps `bounds`.
    pub(crate) fn step(&mut self, frame_no: u64, origin: Vec2, bounds: (u32, u32)) -> TemporalStep {
        let read = self.slot;
        let write = 1 - self.slot;
        let delta = origin - self.origin;
        let consecutive = self.last_frame != 0 && self.last_frame.checked_add(1) == Some(frame_no);
        let in_bounds = delta.is_finite() && delta.x.abs() < bounds.0 as f32 && delta.y.abs() < bounds.1 as f32;
        let carried = consecutive && in_bounds;
        let shift = if carried { delta } else { Vec2::ZERO };

        self.slot = write;
        self.origin = origin;
        self.last_frame = frame_no;

        TemporalStep { read, write, shift, carried }
    }

    /// Discards carried history so the next `step` starts fresh even on the very next frame.
    pub(crate) fn invalidate(&mut self) {
        self.last_frame = 0;
    }

    /// Whether this pass ran on `frame_no` (and was not invalidated afterwards).
    #[cfg(any(test, feature = "gfx-gi", feature = "gfx-feedback", feature = "gfx-custom-shaders", all(feature = "gfx-trails", feature = "gfx-inspect")))]
    pub(crate) fn ran_on(&self, frame_no: u64) -> bool {
        frame_no > 0 && self.last_frame == frame_no
    }

    /// The ping-pong slot written most recently (`0` or `1`).
    #[cfg(any(test, feature = "gfx-feedback", feature = "gfx-custom-shaders", all(feature = "gfx-trails", feature = "gfx-inspect")))]
    pub(crate) fn current_slot(&self) -> usize {
        self.slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_does_not_carry_and_advances_ping_pong_slot() {
        let mut t = TemporalState::new();
        assert!(!t.ran_on(0));
        assert!(!t.ran_on(1));

        // Frame 1: last_frame starts at 0, so even though 0 + 1 == 1, frame 1 must NOT carry.
        let s1 = t.step(1, Vec2::new(100.0, 200.0), (384, 244));
        assert_eq!(s1, TemporalStep { read: 0, write: 1, shift: Vec2::ZERO, carried: false });
        assert!(t.ran_on(1));
        assert!(!t.ran_on(2));
        assert_eq!(t.current_slot(), 1);
    }

    #[test]
    fn consecutive_frames_carry_camera_shift_and_alternate_slots() {
        let mut t = TemporalState::new();
        let bounds = (384, 244);

        let s1 = t.step(1, Vec2::new(10.0, 20.0), bounds);
        assert!(!s1.carried);
        assert_eq!((s1.read, s1.write), (0, 1));

        let s2 = t.step(2, Vec2::new(15.0, 17.0), bounds);
        assert_eq!(s2, TemporalStep { read: 1, write: 0, shift: Vec2::new(5.0, -3.0), carried: true });
        assert_eq!(t.current_slot(), 0);
        assert!(t.ran_on(2));
        assert!(!t.ran_on(1));

        let s3 = t.step(3, Vec2::new(15.0, 17.0), bounds);
        assert_eq!(s3, TemporalStep { read: 0, write: 1, shift: Vec2::ZERO, carried: true });
        assert_eq!(t.current_slot(), 1);
    }

    #[test]
    fn skipped_frame_resets_continuity_then_resumes_next_frame() {
        let mut t = TemporalState::new();
        let bounds = (320, 180);

        t.step(1, Vec2::new(0.0, 0.0), bounds);
        let s2 = t.step(2, Vec2::new(4.0, 0.0), bounds);
        assert!(s2.carried);

        // Pass skipped on frame 3; runs again on frame 4.
        assert!(!t.ran_on(3));
        let s4 = t.step(4, Vec2::new(6.0, 0.0), bounds);
        assert_eq!(s4, TemporalStep { read: 0, write: 1, shift: Vec2::ZERO, carried: false });
        assert!(t.ran_on(4));

        // Frame 5 is consecutive with frame 4, so shift is relative to frame 4's origin (6, 0).
        let s5 = t.step(5, Vec2::new(9.0, -2.0), bounds);
        assert_eq!(s5, TemporalStep { read: 1, write: 0, shift: Vec2::new(3.0, -2.0), carried: true });
    }

    #[test]
    fn teleport_past_bounds_resets_continuity_while_partial_overlap_carries() {
        let mut t = TemporalState::new();
        let bounds = (100, 80);

        t.step(1, Vec2::new(0.0, 0.0), bounds);

        // Shift by (99, -79): pixel (0, 79) still maps to (99, 0) in previous frame -> carries.
        let edge = t.step(2, Vec2::new(99.0, -79.0), bounds);
        assert_eq!(edge, TemporalStep { read: 1, write: 0, shift: Vec2::new(99.0, -79.0), carried: true });

        // Shift by +100 on x: no pixel overlaps -> resets.
        let tele_x = t.step(3, Vec2::new(199.0, -79.0), bounds);
        assert_eq!(tele_x, TemporalStep { read: 0, write: 1, shift: Vec2::ZERO, carried: false });

        // Shift by -80 on y: no pixel overlaps -> resets.
        let tele_y = t.step(4, Vec2::new(199.0, -159.0), bounds);
        assert_eq!(tele_y, TemporalStep { read: 1, write: 0, shift: Vec2::ZERO, carried: false });

        // Subsequent small shift carries from frame 4's origin.
        let next = t.step(5, Vec2::new(201.0, -158.0), bounds);
        assert_eq!(next, TemporalStep { read: 0, write: 1, shift: Vec2::new(2.0, 1.0), carried: true });
    }

    #[test]
    fn explicit_invalidation_discards_history_even_on_next_consecutive_frame() {
        let mut t = TemporalState::new();
        let bounds = (384, 244);

        t.step(1, Vec2::new(10.0, 10.0), bounds);
        let s2 = t.step(2, Vec2::new(12.0, 10.0), bounds);
        assert!(s2.carried);
        assert!(t.ran_on(2));

        // E.g. palette swap invalidates dither history.
        t.invalidate();
        assert!(!t.ran_on(2));

        let s3 = t.step(3, Vec2::new(12.0, 10.0), bounds);
        assert_eq!(s3, TemporalStep { read: 0, write: 1, shift: Vec2::ZERO, carried: false });
        assert!(t.ran_on(3));

        // Consecutive frame after recovery carries again.
        let s4 = t.step(4, Vec2::new(13.0, 10.0), bounds);
        assert_eq!(s4, TemporalStep { read: 1, write: 0, shift: Vec2::new(1.0, 0.0), carried: true });
    }

    #[test]
    fn stepping_allocates_nothing() {
        let mut t = TemporalState::new();
        let bounds = (384, 244);
        t.step(1, Vec2::ZERO, bounds);

        let before = super::super::translucent::tests::alloc_count();
        for f in 2..=20u64 {
            let s = t.step(f, Vec2::new(f as f32, -(f as f32)), bounds);
            assert!(s.carried);
        }
        t.invalidate();
        let s = t.step(21, Vec2::ZERO, bounds);
        assert!(!s.carried);
        let after = super::super::translucent::tests::alloc_count();
        assert_eq!(after - before, 0, "TemporalState allocated {} times", after - before);
    }
}
