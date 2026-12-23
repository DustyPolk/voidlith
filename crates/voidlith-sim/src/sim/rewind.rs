//! `Rewind<W>`: a ring of saved copies of a world (SPEC.md section 15.2).

/// Keeps the last `capacity` snapshots of a world, each with the tick it was taken at, for
/// rewinding, save states and a debug scrubber.
///
/// A world is anything that is `Clone`. Saving copies the world into the ring with
/// `clone_from`, which reuses the memory of the snapshot it replaces: once the ring has
/// been round once, saving and restoring allocate nothing, as long as the world's own
/// `clone_from` does not. Plain data, arrays and `Pool`s of plain data all qualify.
pub struct Rewind<W> {
    /// Snapshots in slot order, not time order. Filled up to `capacity`, then reused.
    ring: Vec<(u64, W)>,
    capacity: usize,
    /// The slot of the oldest snapshot, and how many are in use.
    start: usize,
    len: usize,
}

impl<W: Clone> Rewind<W> {
    /// A ring that keeps up to `capacity` snapshots. Saving one a tick, that is `capacity` ticks of history.
    pub fn new(capacity: usize) -> Rewind<W> {
        assert!(capacity > 0, "a rewind ring needs room for at least one snapshot");
        Rewind { ring: Vec::with_capacity(capacity), capacity, start: 0, len: 0 }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// How many snapshots are held.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn slot(&self, nth: usize) -> usize {
        (self.start + nth) % self.capacity
    }

    /// The tick of the oldest snapshot held.
    pub fn oldest(&self) -> Option<u64> {
        (self.len > 0).then(|| self.ring[self.start].0)
    }

    /// The tick of the newest snapshot held.
    pub fn newest(&self) -> Option<u64> {
        (self.len > 0).then(|| self.ring[self.slot(self.len - 1)].0)
    }

    /// Saves the world as it is at `tick`. When the ring is full the oldest snapshot goes.
    /// Saving a tick that is not later than the newest one means time was turned back: the
    /// snapshots from that tick on belonged to a future that no longer happens, and are dropped first.
    pub fn record(&mut self, tick: u64, world: &W) {
        self.record_with(tick, || world.clone(), |slot| slot.clone_from(world));
    }

    /// Like `record`, for a world that is expensive to build: `fresh` makes a new snapshot
    /// while the ring is still filling up, and `reuse` overwrites an old one in place afterwards.
    pub fn record_with(&mut self, tick: u64, fresh: impl FnOnce() -> W, reuse: impl FnOnce(&mut W)) {
        while self.newest().is_some_and(|newest| newest >= tick) {
            self.len -= 1;
        }
        if self.len == self.capacity {
            self.start = (self.start + 1) % self.capacity;
            self.len -= 1;
        }
        let slot = self.slot(self.len);
        if slot < self.ring.len() {
            self.ring[slot].0 = tick;
            reuse(&mut self.ring[slot].1);
        } else {
            self.ring.push((tick, fresh()));
        }
        self.len += 1;
    }

    /// Drops the snapshots taken after `tick`. `restore` does this itself; this is for a
    /// world that was restored by other means from a snapshot found with `get`.
    pub fn forget_after(&mut self, tick: u64) {
        while self.newest().is_some_and(|newest| newest > tick) {
            self.len -= 1;
        }
    }

    /// The tick of the oldest snapshot for which `holds` is true, given that it is false for
    /// some run of the oldest snapshots and true for every one after them. Asks `holds` of
    /// about log2 of the snapshots held, not of each.
    #[doc(hidden)]
    pub fn oldest_where(&self, mut holds: impl FnMut(&W) -> bool) -> Option<u64> {
        let (mut lo, mut hi) = (0, self.len);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if holds(&self.ring[self.slot(mid)].1) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        (lo < self.len).then(|| self.ring[self.slot(lo)].0)
    }

    /// Where in the ring the newest snapshot at or before `tick` is.
    fn find(&self, tick: u64) -> Option<usize> {
        (0..self.len).rev().find(|&nth| self.ring[self.slot(nth)].0 <= tick)
    }

    /// The newest snapshot taken at or before `tick`, with its tick.
    pub fn get(&self, tick: u64) -> Option<(u64, &W)> {
        let (at, world) = &self.ring[self.slot(self.find(tick)?)];
        Some((*at, world))
    }

    /// Turns the world back to the newest snapshot taken at or before `tick` and returns the
    /// tick it is now at. Later snapshots are dropped; that one is kept. `None`, leaving the
    /// world alone, when nothing that old is held.
    pub fn restore(&mut self, tick: u64, world: &mut W) -> Option<u64> {
        let nth = self.find(tick)?;
        let (at, saved) = &self.ring[self.slot(nth)];
        world.clone_from(saved);
        self.len = nth + 1;
        Some(*at)
    }

    /// Forgets every snapshot. The memory is kept for the next ones.
    pub fn clear(&mut self) {
        (self.start, self.len) = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_the_newest_snapshots_and_restores_the_one_asked_for() {
        let mut ring = Rewind::new(4);
        assert!(ring.is_empty() && ring.oldest().is_none() && ring.get(10).is_none());
        // The world is one number, equal to ten times the tick.
        for tick in 0..10u64 {
            ring.record(tick, &(tick * 10));
        }
        assert_eq!((ring.len(), ring.oldest(), ring.newest()), (4, Some(6), Some(9)));
        assert_eq!(ring.get(8), Some((8, &80)));
        assert_eq!(ring.get(100), Some((9, &90)), "the newest one at or before the tick");
        assert_eq!(ring.get(5), None, "older than anything held");

        let mut world = 12345;
        assert_eq!(ring.restore(3, &mut world), None);
        assert_eq!(world, 12345, "a failed restore leaves the world alone");
        assert_eq!(ring.restore(7, &mut world), Some(7));
        assert_eq!((world, ring.newest(), ring.len()), (70, Some(7), 2), "later snapshots are gone");
    }

    #[test]
    fn recording_after_a_rewind_replaces_the_future() {
        let mut ring = Rewind::new(8);
        for tick in [0u64, 2, 4, 6, 8] {
            ring.record(tick, &tick);
        }
        // Snapshots need not be one tick apart: tick 5 gives the one from tick 4.
        let mut world = 0;
        assert_eq!(ring.restore(5, &mut world), Some(4));
        // Play on from there along another path.
        ring.record(5, &500);
        ring.record(6, &600);
        assert_eq!((ring.len(), ring.get(6), ring.get(8)), (5, Some((6, &600)), Some((6, &600))));
        // Saving the same tick twice keeps the later save.
        ring.record(6, &601);
        assert_eq!((ring.len(), ring.get(6)), (5, Some((6, &601))));
        ring.clear();
        assert!(ring.is_empty() && ring.capacity() == 8);
        ring.record(1, &1);
        assert_eq!(ring.get(1), Some((1, &1)));
    }

    #[test]
    fn the_oldest_snapshot_that_holds_is_found_in_a_ring_gone_round() {
        let mut ring = Rewind::new(8);
        for tick in 0..13u64 {
            ring.record(tick, &tick);
        }
        // Held: ticks 5 to 12, in slots that wrap round the end of the ring.
        assert_eq!(ring.oldest_where(|&world| world >= 9), Some(9));
        assert_eq!(ring.oldest_where(|_| true), Some(5));
        assert_eq!(ring.oldest_where(|&world| world == 12), Some(12));
        assert_eq!(ring.oldest_where(|_| false), None);
        assert_eq!(Rewind::<u64>::new(4).oldest_where(|_| true), None);
    }
}
