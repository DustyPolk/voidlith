//! `EditLog<T>`: an undo log for a large array that changes a little each tick.

/// Remembers the old value of every element that was changed, newest last, up to a fixed
/// number of entries. A snapshot of the array is then one number, the log's `mark`, and
/// going back is undoing the entries written since.
///
/// What was undone can be done again, until the array is next edited: an undone entry
/// keeps the value it replaced, so going forward to a later mark is the same walk the
/// other way. This is what lets a scrubber move back and forth through a history.
///
/// The engine uses it for destructible terrain and tile maps, which are too large to copy
/// every tick. With a capacity of zero it keeps nothing and only counts edits, so that a
/// snapshot can still tell whether anything changed since it was taken.
#[derive(Clone)]
pub struct EditLog<T> {
    /// Entry number `n` is at `n % capacity`.
    entries: Vec<(u32, T)>,
    capacity: usize,
    /// How many entries were written since the log was last emptied, less those undone.
    written: u64,
    /// How many entries after `written` were undone and can be done again. They hold the
    /// values that undoing replaced. The next `push` discards them.
    undone: u64,
    /// Entries below this number have been overwritten.
    floor: u64,
    /// Added to `written` to make a mark. It grows whenever the log is emptied, which puts
    /// every mark handed out before out of range.
    offset: u64,
}

impl<T: Copy> EditLog<T> {
    /// A log that keeps the newest `capacity` edits. Its memory is taken here, at once.
    pub fn new(capacity: usize) -> EditLog<T> {
        EditLog { entries: Vec::with_capacity(capacity), capacity, written: 0, undone: 0, floor: 0, offset: 0 }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Changes how many edits are kept. What was logged so far can no longer be undone.
    pub fn resize(&mut self, capacity: usize) {
        self.entries = Vec::with_capacity(capacity);
        self.capacity = capacity;
        self.forget();
    }

    /// Notes that the element at `index` held `old` before it was changed.
    pub fn push(&mut self, index: u32, old: T) {
        if self.capacity > 0 {
            let slot = (self.written % self.capacity as u64) as usize;
            if slot < self.entries.len() {
                self.entries[slot] = (index, old);
            } else {
                self.entries.push((index, old));
            }
        }
        self.written += 1;
        // An edit after an undo is a new future: the old one cannot be done again.
        self.undone = 0;
        self.floor = self.floor.max(self.written.saturating_sub(self.capacity as u64));
    }

    /// The present moment, to hand to `undo_to` later.
    pub fn mark(&self) -> u64 {
        self.written + self.offset
    }

    /// Can the array be taken to how it was at `mark`? Not if more edits were made since
    /// than the log holds, and not to a mark from a future that an edit has since replaced.
    pub fn can_undo_to(&self, mark: u64) -> bool {
        mark.checked_sub(self.offset).is_some_and(|entry| entry >= self.floor && entry <= self.written + self.undone)
    }

    /// Takes the array to how it was at `mark`: back, by undoing every edit made since,
    /// newest first, or forward again, by redoing edits that were undone. `swap(index,
    /// value)` must put `value` in the array at `index` and return what was there.
    /// Returns false, doing nothing, if the edits between here and `mark` are no longer
    /// all in the log.
    pub fn undo_to(&mut self, mark: u64, mut swap: impl FnMut(u32, T) -> T) -> bool {
        if !self.can_undo_to(mark) {
            return false;
        }
        let target = mark - self.offset;
        while self.written > target {
            self.written -= 1;
            self.undone += 1;
            let entry = &mut self.entries[(self.written % self.capacity as u64) as usize];
            entry.1 = swap(entry.0, entry.1);
        }
        while self.written < target {
            let entry = &mut self.entries[(self.written % self.capacity as u64) as usize];
            entry.1 = swap(entry.0, entry.1);
            self.written += 1;
            self.undone -= 1;
        }
        true
    }

    /// Makes every earlier mark impossible to return to. For changes that are not logged
    /// element by element, such as rebuilding the whole array.
    pub fn forget(&mut self) {
        self.offset += self.written + self.undone + 1;
        (self.written, self.undone, self.floor) = (0, 0, 0);
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_undone_newest_first_back_to_a_mark() {
        let mut array = [0u8; 8];
        let mut log = EditLog::new(16);
        let set = |array: &mut [u8; 8], log: &mut EditLog<u8>, i: usize, v: u8| {
            log.push(i as u32, array[i]);
            array[i] = v;
        };
        set(&mut array, &mut log, 1, 10);
        let mark = log.mark();
        set(&mut array, &mut log, 1, 11);
        set(&mut array, &mut log, 5, 50);
        set(&mut array, &mut log, 1, 12);
        assert_eq!(array, [0, 12, 0, 0, 0, 50, 0, 0]);
        let end = log.mark();
        assert!(log.undo_to(mark, |i, old| std::mem::replace(&mut array[i as usize], old)));
        assert_eq!(array, [0, 10, 0, 0, 0, 0, 0, 0], "the same element, changed twice, ends on its oldest value");
        assert_eq!(log.mark(), mark);
        // What was undone can be done again, part of the way or all of it, and undone again.
        assert!(log.can_undo_to(end) && !log.can_undo_to(end + 1));
        assert!(log.undo_to(mark + 2, |i, v| std::mem::replace(&mut array[i as usize], v)));
        assert_eq!(array, [0, 11, 0, 0, 0, 50, 0, 0]);
        assert!(log.undo_to(end, |i, v| std::mem::replace(&mut array[i as usize], v)));
        assert_eq!((array, log.mark()), ([0, 12, 0, 0, 0, 50, 0, 0], end));
        assert!(log.undo_to(mark + 1, |i, v| std::mem::replace(&mut array[i as usize], v)));
        assert_eq!(array, [0, 11, 0, 0, 0, 0, 0, 0]);
        // A new edit replaces the future that was undone: its marks are refused from then on.
        set(&mut array, &mut log, 7, 70);
        assert!(!log.can_undo_to(end) && !log.undo_to(end, |_, _| unreachable!()));
        assert!(log.undo_to(mark, |i, v| std::mem::replace(&mut array[i as usize], v)));
        assert_eq!(array, [0, 10, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_full_log_drops_its_oldest_edits_and_says_so() {
        let mut log = EditLog::new(4);
        let start = log.mark();
        for i in 0..4 {
            log.push(i, 0u8);
        }
        assert!(log.can_undo_to(start));
        log.push(4, 0);
        assert!(!log.can_undo_to(start), "five edits do not fit in four entries");
        assert!(log.can_undo_to(start + 1));
        let mut undone = Vec::new();
        assert!(log.undo_to(start + 1, |i, v| {
            undone.push(i);
            v
        }));
        assert_eq!(undone, [4, 3, 2, 1]);

        // A log with no room keeps count only: nothing changed since the mark is fine, anything else is not.
        let mut counter: EditLog<u8> = EditLog::new(0);
        let mark = counter.mark();
        assert!(counter.undo_to(mark, |_, _| unreachable!()));
        counter.push(0, 0);
        assert!(!counter.can_undo_to(mark));
        // Forgetting cuts every earlier mark off, also when nothing was pushed since.
        let mut log: EditLog<u8> = EditLog::new(4);
        let mark = log.mark();
        log.forget();
        assert!(!log.can_undo_to(mark) && log.can_undo_to(log.mark()));
        // And the log goes on working after it, and after a change of size.
        for round in 0..2 {
            let mark = log.mark();
            log.push(7, 70);
            log.push(8, 80);
            let mut undone = Vec::new();
            assert!(log.undo_to(mark, |i, old| {
                undone.push((i, old));
                old
            }));
            assert_eq!(undone, [(8, 80), (7, 70)], "round {round}");
            log.push(9, 90);
            log.resize(3);
            assert!(!log.can_undo_to(mark));
        }
    }
}
