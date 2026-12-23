//! The last `TIMED_FRAMES` samples of one measure (SPEC 18), shared by the engine's frame
//! timing and the renderer's GPU timing.

/// How many recent frames `TimeRing` holds.
pub const TIMED_FRAMES: usize = 1024;

/// The last `TIMED_FRAMES` samples of one measure, in milliseconds. Fixed size, so keeping
/// it touches no memory (SPEC 19.2); a spike stays in it whole until 1,024 frames pass.
#[derive(Clone)]
pub struct TimeRing {
    ms: [f32; TIMED_FRAMES],
    next: usize,
    len: usize,
}

/// The middle, the 99th percentile and the largest of a `TimeRing`'s samples.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Spread {
    pub p50: f32,
    pub p99: f32,
    pub max: f32,
}

impl Default for TimeRing {
    fn default() -> Self {
        TimeRing { ms: [0.0; TIMED_FRAMES], next: 0, len: 0 }
    }
}

impl TimeRing {
    pub fn push(&mut self, ms: f32) {
        self.ms[self.next] = ms;
        self.next = (self.next + 1) % TIMED_FRAMES;
        self.len = (self.len + 1).min(TIMED_FRAMES);
    }

    /// Samples held, up to `TIMED_FRAMES`.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.next = 0;
        self.len = 0;
    }

    /// The last `n` samples (all of them when fewer are held), oldest first.
    pub fn recent(&self, n: usize) -> impl ExactSizeIterator<Item = f32> + '_ {
        let k = n.min(self.len);
        let first = (self.next + TIMED_FRAMES - k) % TIMED_FRAMES;
        (0..k).map(move |i| self.ms[(first + i) % TIMED_FRAMES])
    }

    /// Percentiles by rank: the 99th is the sample that 99% of the others do not exceed.
    /// All zero while empty.
    pub fn spread(&self) -> Spread {
        if self.len == 0 {
            return Spread::default();
        }
        let mut sorted = self.ms;
        let held = &mut sorted[..self.len];
        held.sort_unstable_by(f32::total_cmp);
        let at = |q: f32| held[((q * self.len as f32).ceil() as usize).clamp(1, self.len) - 1];
        Spread { p50: at(0.5), p99: at(0.99), max: held[self.len - 1] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_ring_recent_is_in_order() {
        let mut ring = TimeRing::default();
        assert_eq!(ring.recent(5).count(), 0);
        for i in 0..3 {
            ring.push(i as f32);
        }
        assert_eq!(ring.recent(5).collect::<Vec<_>>(), [0.0, 1.0, 2.0]);
        assert_eq!(ring.recent(2).collect::<Vec<_>>(), [1.0, 2.0]);
        for i in 3..TIMED_FRAMES + 10 {
            ring.push(i as f32);
        }
        let last = TIMED_FRAMES as f32 + 9.0;
        let got: Vec<f32> = ring.recent(240).collect();
        assert_eq!(got.len(), 240);
        assert_eq!(got[239], last);
        assert!(got.windows(2).all(|w| w[1] == w[0] + 1.0), "oldest first, one after another across the wrap");
        assert_eq!(ring.recent(usize::MAX).count(), TIMED_FRAMES);
    }

    #[test]
    fn recent_allocates_nothing() {
        let mut ring = TimeRing::default();
        for i in 0..300 {
            ring.push(i as f32);
        }
        let before = crate::test_alloc::alloc_count();
        let sum: f32 = ring.recent(240).sum();
        assert_eq!(crate::test_alloc::alloc_count() - before, 0);
        assert!(sum > 0.0);
    }
}
