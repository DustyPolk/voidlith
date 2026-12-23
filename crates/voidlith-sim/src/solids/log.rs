//! The journal of the two pools the pixel shapes of Moving Solids live in. It is what lets a
//! rewind cross the making or the removal of a pixel shape without a snapshot copying a pool.

use super::SolidPixel;
use super::shape::Bank;
use crate::world::materials::Material;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// The next mark of any log in the process. A mark other than 0 is then never one that
/// another store handed out, so a snapshot of another world's solids is refused and not
/// put over the wrong pools. Marks are not state: nothing hashes or saves them.
static NEXT_MARK: AtomicU64 = AtomicU64::new(1);

fn new_mark() -> u64 {
    NEXT_MARK.fetch_add(1, Ordering::Relaxed)
}

/// The most edits kept, whatever the budget. The oldest is dropped at the limit. A Fragment
/// is two edits, so this holds a rewind of ten seconds across three Fragments a tick.
const MAX_SHAPE_EDITS: usize = 4096;

/// What a mask word and a pixel (its colour, then its material's number) take in the log.
const WORD_BYTES: usize = 8;
const PIXEL_BYTES: usize = 5;

/// One change to the two pools: a span put in at an offset of each, or taken out. Its bytes
/// are kept, so it can be undone and done again.
#[derive(Copy, Clone, Debug)]
struct Edit {
    /// Names the pools as they were after this edit. No other edit of any log has it.
    id: u64,
    insert: bool,
    words_at: u32,
    words: u32,
    texels_at: u32,
    texels: u32,
    /// Where its bytes start: an index into `ShapeLog::bytes` once `ShapeLog::dropped` is
    /// taken off, so it stays right while older bytes are dropped.
    start: u64,
}

impl Edit {
    fn bytes(&self) -> usize {
        self.words as usize * WORD_BYTES + self.texels as usize * PIXEL_BYTES
    }
}

/// Remembers the spans put into and taken out of the two pools, newest last, up to a budget
/// of bytes. The pools at one moment are then one number, the log's `mark`, as an array is
/// for an `EditLog`, and going to a mark is undoing or redoing the edits in between.
///
/// What was undone can be done again until the pools are next edited. A mark is never used
/// twice, so one from a future that an edit replaced is refused, not taken for another. The
/// one mark every log shares is 0, the empty pools of a log that was never used.
#[derive(Clone, Debug, Default)]
pub(super) struct ShapeLog {
    /// The edits kept. Their ids rise along it.
    edits: VecDeque<Edit>,
    /// Each edit's span, end to end: its mask words, then its pixels.
    bytes: VecDeque<u8>,
    /// How many bytes were dropped from the front of `bytes` since the start.
    dropped: u64,
    /// `edits[..done]` are in the pools. Those after were undone and can be done again.
    done: usize,
    /// Names the pools as they were before `edits[0]`. 0 until an edit is dropped or forgotten.
    floor: u64,
    /// How many bytes are kept. 0 keeps nothing.
    budget: usize,
}

impl ShapeLog {
    /// Sets how many bytes are kept. Forgets what was kept.
    pub fn keep(&mut self, bytes: usize) {
        // A log that never held an edit has nothing to forget, and its mark stays the one a
        // snapshot of a store that was never used holds.
        if self.floor != 0 || !self.edits.is_empty() {
            self.forget();
        }
        if bytes != self.budget {
            self.budget = bytes;
            (self.edits, self.bytes) = (VecDeque::new(), VecDeque::new());
        }
    }

    /// Names the pools as they are now.
    pub fn mark(&self) -> u64 {
        if self.done == 0 { self.floor } else { self.edits[self.done - 1].id }
    }

    /// Can the pools be taken to how they were at `mark`? Allocates nothing.
    pub fn reaches(&self, mark: u64) -> bool {
        self.edits_at(mark).is_some()
    }

    /// How many of the edits kept are in the pools at `mark`, if the log reaches it.
    fn edits_at(&self, mark: u64) -> Option<usize> {
        if mark == self.floor {
            return Some(0);
        }
        self.edits.binary_search_by_key(&mark, |e| e.id).ok().map(|i| i + 1)
    }

    /// Notes a span that was just put into the pools (`insert`) or is about to be taken out.
    /// The edits that were undone are dropped: this is a new future. An edit larger than the
    /// budget, or any edit with a budget of 0, forgets everything instead, so no earlier mark
    /// is reachable. Otherwise the oldest edits are dropped until it fits. The first edit
    /// kept takes the log's memory, all at once.
    pub fn record(&mut self, insert: bool, words_at: u32, words: &[u64], texels_at: u32, texels: &[SolidPixel]) {
        let need = words.len() * WORD_BYTES + texels.len() * PIXEL_BYTES;
        if self.budget == 0 || need > self.budget {
            self.forget();
            return;
        }
        self.edits.truncate(self.done);
        let kept = self.edits.back().map_or(0, |e| (e.start - self.dropped) as usize + e.bytes());
        self.bytes.truncate(kept);
        if self.edits.capacity() < MAX_SHAPE_EDITS {
            self.edits.reserve_exact(MAX_SHAPE_EDITS - self.edits.len());
        }
        if self.bytes.capacity() < self.budget {
            self.bytes.reserve_exact(self.budget - self.bytes.len());
        }
        while self.edits.len() == MAX_SHAPE_EDITS || self.bytes.len() + need > self.budget {
            let Some(oldest) = self.edits.pop_front() else { break };
            self.bytes.drain(..oldest.bytes());
            self.dropped += oldest.bytes() as u64;
            self.floor = oldest.id;
            self.done -= 1;
        }
        let start = self.dropped + self.bytes.len() as u64;
        self.bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        self.bytes.extend(texels.iter().flat_map(|px| [px.rgba[0], px.rgba[1], px.rgba[2], px.rgba[3], px.material.id()]));
        self.edits.push_back(Edit {
            id: new_mark(),
            insert,
            words_at,
            words: words.len() as u32,
            texels_at,
            texels: texels.len() as u32,
            start,
        });
        self.done += 1;
    }

    /// Takes the pools to `mark`, back or forward. False, and nothing changes, if the log
    /// does not reach it.
    pub fn seek(&mut self, mark: u64, masks: &mut Bank<u64>, texels: &mut Bank<SolidPixel>) -> bool {
        let Some(target) = self.edits_at(mark) else { return false };
        while self.done > target {
            self.done -= 1;
            let edit = self.edits[self.done];
            self.apply(edit, !edit.insert, masks, texels);
        }
        while self.done < target {
            let edit = self.edits[self.done];
            self.apply(edit, edit.insert, masks, texels);
            self.done += 1;
        }
        true
    }

    /// Puts an edit's span into the pools, or takes it out of them.
    fn apply(&self, edit: Edit, put: bool, masks: &mut Bank<u64>, texels: &mut Bank<SolidPixel>) {
        if !put {
            masks.give_back(edit.words_at, edit.words as usize);
            texels.give_back(edit.texels_at, edit.texels as usize);
            return;
        }
        let at = (edit.start - self.dropped) as usize;
        let mut bytes = self.bytes.range(at..at + edit.bytes()).copied();
        let mut next = || bytes.next().unwrap();
        for word in masks.open(edit.words_at, edit.words as usize) {
            *word = u64::from_le_bytes(std::array::from_fn(|_| next()));
        }
        for px in texels.open(edit.texels_at, edit.texels as usize) {
            let [r, g, b, a, material] = std::array::from_fn(|_| next());
            *px = SolidPixel {
                rgba: [r, g, b, a],
                material: Material::from_number(material),
            };
        }
    }

    /// Makes every earlier mark unreachable: the pools were replaced as a whole.
    pub fn forget(&mut self) {
        self.dropped += self.bytes.len() as u64;
        self.edits.clear();
        self.bytes.clear();
        self.done = 0;
        self.floor = new_mark();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two pools with their log, edited the way the store edits them.
    #[derive(Default)]
    struct Pools {
        masks: Bank<u64>,
        texels: Bank<SolidPixel>,
        log: ShapeLog,
    }

    /// Where a shape is in the pools: its words and its pixels, each as (offset, count).
    type Span = ((u32, usize), (u32, usize));

    impl Pools {
        fn keeping(bytes: usize) -> Pools {
            let mut pools = Pools::default();
            pools.log.keep(bytes);
            pools
        }

        /// Appends a shape whose every word and pixel is its own, made from `seed`.
        fn add(&mut self, seed: u8, words: usize, pixels: usize) -> Span {
            let (words_at, texels_at) = (self.masks.take(words, usize::MAX).unwrap(), self.texels.take(pixels, usize::MAX).unwrap());
            for (i, word) in self.masks.span_mut(words_at, words).iter_mut().enumerate() {
                *word = 0x0102_0304_0506_0708u64.wrapping_mul(seed as u64 + 1) + i as u64;
            }
            for (i, px) in self.texels.span_mut(texels_at, pixels).iter_mut().enumerate() {
                *px = SolidPixel {
                    rgba: [seed, i as u8, !seed, 255],
                    material: if i % 2 == 0 { Material::Sand } else { Material::Rock },
                };
            }
            self.log.record(true, words_at, self.masks.span(words_at, words), texels_at, self.texels.span(texels_at, pixels));
            ((words_at, words), (texels_at, pixels))
        }

        fn remove(&mut self, ((words_at, words), (texels_at, pixels)): Span) {
            self.log.record(false, words_at, self.masks.span(words_at, words), texels_at, self.texels.span(texels_at, pixels));
            self.masks.give_back(words_at, words);
            self.texels.give_back(texels_at, pixels);
        }

        fn clear(&mut self) {
            self.log.record(false, 0, self.masks.all(), 0, self.texels.all());
            self.masks.clear();
            self.texels.clear();
        }

        fn seek(&mut self, mark: u64) -> bool {
            self.log.seek(mark, &mut self.masks, &mut self.texels)
        }

        /// The log's mark and everything in the pools.
        fn now(&self) -> (u64, Vec<u64>, Vec<SolidPixel>) {
            (self.log.mark(), self.masks.all().to_vec(), self.texels.all().to_vec())
        }
    }

    /// Two shapes added, the first removed, then everything cleared: the pools at each of the
    /// five moments, oldest first.
    fn history(pools: &mut Pools) -> Vec<(u64, Vec<u64>, Vec<SolidPixel>)> {
        let mut seen = vec![pools.now()];
        let first = pools.add(1, 3, 7);
        seen.push(pools.now());
        pools.add(2, 2, 5);
        seen.push(pools.now());
        pools.remove(first);
        seen.push(pools.now());
        pools.clear();
        seen.push(pools.now());
        seen
    }

    #[test]
    fn seeking_to_any_mark_gives_the_pools_of_that_moment_back_and_forward() {
        let mut pools = Pools::keeping(1 << 12);
        let seen = history(&mut pools);
        assert_eq!((seen[2].1.len(), seen[2].2.len(), seen[3].1.len(), seen[3].2.len(), seen[4].1.len()), (5, 12, 2, 5, 0));
        assert_eq!(seen[3].2[0].rgba[0], 2, "the second shape's pixels moved down to the start of the pool");
        for (from, to) in (0..5).flat_map(|from| (0..5).map(move |to| (from, to))) {
            assert!(pools.seek(seen[from].0) && pools.now() == seen[from], "to moment {from}");
            assert!(pools.seek(seen[to].0), "from moment {from} to moment {to}");
            assert_eq!(pools.now(), seen[to], "from moment {from} to moment {to}");
        }
    }

    #[test]
    fn the_marks_of_a_future_that_an_edit_replaced_are_refused() {
        let mut pools = Pools::keeping(1 << 12);
        let seen = history(&mut pools);
        assert!(pools.seek(seen[1].0));
        pools.add(9, 1, 4);
        let other = pools.now();
        for old in &seen[2..] {
            assert!(!pools.log.reaches(old.0) && !pools.seek(old.0), "a mark of the future that was replaced");
            assert_eq!(pools.now(), other, "a refused mark changes nothing");
        }
        assert!(seen.iter().all(|old| old.0 != other.0), "a mark is never used twice");
        assert!(pools.seek(seen[0].0) && pools.now() == seen[0], "the past the two futures share is still there");
        assert!(pools.seek(other.0) && pools.now() == other, "and so is the new future");
        assert!(pools.seek(seen[1].0) && pools.now() == seen[1]);
    }

    #[test]
    fn a_mark_of_another_log_is_refused_unless_both_logs_were_never_used() {
        let (mut ours, mut theirs) = (Pools::keeping(1 << 12), Pools::keeping(1 << 12));
        assert!(ours.log.reaches(theirs.log.mark()), "two logs that were never used both hold empty pools");
        ours.add(1, 1, 4);
        theirs.add(2, 3, 9);
        let (now, mark) = (ours.now(), theirs.log.mark());
        assert!(!ours.log.reaches(mark) && !ours.seek(mark), "the two logs made one edit each, of different shapes");
        assert_eq!(ours.now(), now);
        // Also with nothing kept, where each edit only moves the mark on.
        let (mut ours, mut theirs) = (Pools::default(), Pools::default());
        ours.add(1, 1, 4);
        theirs.add(2, 3, 9);
        assert!(!ours.log.reaches(theirs.log.mark()) && ours.log.reaches(ours.log.mark()));
    }

    #[test]
    fn a_small_budget_gives_up_the_oldest_marks_and_keeps_the_newer_ones() {
        // A shape of one word and four pixels is 28 bytes: two fit in 60.
        let mut pools = Pools::keeping(60);
        let mut seen = vec![pools.now()];
        for seed in 0..4 {
            pools.add(seed, 1, 4);
            seen.push(pools.now());
        }
        for old in &seen[..2] {
            assert!(!pools.log.reaches(old.0) && !pools.seek(old.0));
            assert_eq!(pools.now(), seen[4], "a refused mark changes nothing");
        }
        for at in [2, 4, 3, 2, 4] {
            assert!(pools.seek(seen[at].0) && pools.now() == seen[at], "moment {at} is within the last two edits");
        }
        // An edit that is larger than the whole budget cannot be undone, nor anything before it.
        pools.add(7, 4, 10);
        assert!(seen.iter().all(|old| !pools.log.reaches(old.0)));
        let after = pools.now();
        assert!(pools.seek(after.0) && pools.now() == after);

        // With no budget a mark from before an edit is refused and one from after it works.
        let mut pools = Pools::default();
        let before = pools.now();
        assert!(pools.seek(before.0), "nothing changed since");
        let shape = pools.add(1, 1, 4);
        let after = pools.now();
        assert!(!pools.log.reaches(before.0) && !pools.seek(before.0));
        assert!(pools.log.reaches(after.0) && pools.seek(after.0) && pools.now() == after);
        pools.remove(shape);
        assert!(!pools.log.reaches(after.0) && !pools.log.reaches(before.0) && pools.log.reaches(pools.log.mark()));
    }

    #[test]
    fn the_log_takes_its_memory_with_the_first_edit_kept_and_holds_as_many_edits_as_it_may() {
        let mut pools = Pools::keeping(1 << 16);
        assert_eq!((pools.log.edits.capacity(), pools.log.bytes.capacity()), (0, 0), "nothing before the first edit");
        let mut marks = vec![pools.log.mark()];
        let mut shape = pools.add(0, 1, 1);
        marks.push(pools.log.mark());
        let memory = (pools.log.edits.capacity(), pools.log.bytes.capacity());
        for n in 0..3000u32 {
            pools.remove(shape);
            marks.push(pools.log.mark());
            shape = pools.add(n as u8, 1, 1);
            marks.push(pools.log.mark());
            // Now and then a step back and a new future.
            if n % 500 == 100 {
                assert!(pools.seek(marks[marks.len() - 4]));
                marks.truncate(marks.len() - 3);
                shape = pools.add(n as u8, 1, 1);
                marks.push(pools.log.mark());
            }
            // And early on a shape that takes most of the budget, which pushes the rest out.
            if n == 250 {
                let large = pools.add(3, 4000, 6000);
                marks.push(pools.log.mark());
                pools.remove(large);
                marks.push(pools.log.mark());
            }
        }
        assert_eq!((pools.log.edits.capacity(), pools.log.bytes.capacity()), memory, "the log took memory again");
        let newest = marks.len() - 1;
        assert!(pools.log.reaches(marks[newest - MAX_SHAPE_EDITS]), "the last `MAX_SHAPE_EDITS` edits can be undone");
        assert!(!pools.log.reaches(marks[newest - MAX_SHAPE_EDITS - 1]) && !pools.log.reaches(marks[1]));
        let now = pools.now();
        assert!(pools.seek(marks[newest - MAX_SHAPE_EDITS]) && pools.seek(now.0) && pools.now() == now);
    }
}
