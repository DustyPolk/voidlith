//! `FrameArena`: scratch memory that lives for one tick (SPEC.md section 15.1).

use std::cell::{Cell, UnsafeCell};
use std::mem::{MaybeUninit, align_of, size_of};

/// The arena's memory is made of these, so that anything aligned to 16 bytes or less fits.
#[derive(Copy, Clone)]
#[repr(C, align(16))]
struct Block([MaybeUninit<u8>; 16]);

/// A bump allocator: handing out memory is adding to a counter, and giving it all back is
/// setting the counter to zero. Use it for lists and scratch values that are needed during
/// one tick only, where a `Vec` would allocate every time.
///
/// The engine keeps one in `Ctx::arena` and empties it at the start of every tick. Values
/// put in it must be `Copy`: nothing is dropped when the arena is emptied.
pub struct FrameArena {
    /// Each block is in a cell of its own, so that handing out one part of the memory through
    /// a shared reference to the arena never touches a reference to another part.
    memory: Box<[UnsafeCell<Block>]>,
    used: Cell<usize>,
}

impl FrameArena {
    /// An arena of at least `bytes` bytes, rounded up to a multiple of 16. This is the only allocation it ever makes.
    pub fn new(bytes: usize) -> FrameArena {
        let blocks = bytes.div_ceil(size_of::<Block>());
        FrameArena { memory: (0..blocks).map(|_| UnsafeCell::new(Block([MaybeUninit::uninit(); 16]))).collect(), used: Cell::new(0) }
    }

    /// Size in bytes.
    pub fn capacity(&self) -> usize {
        self.memory.len() * size_of::<Block>()
    }

    /// Bytes handed out since the arena was last emptied, padding included.
    pub fn used(&self) -> usize {
        self.used.get()
    }

    /// Reserves room for `count` values of `T` and returns where it starts, or `None` if it
    /// does not fit or `T` needs more than 16-byte alignment.
    fn reserve<T>(&self, count: usize) -> Option<*mut T> {
        if align_of::<T>() > align_of::<Block>() {
            return None;
        }
        let start = self.used.get().checked_next_multiple_of(align_of::<T>())?;
        let end = start.checked_add(size_of::<T>().checked_mul(count)?)?;
        if end > self.capacity() {
            return None;
        }
        self.used.set(end);
        // Inside the buffer and aligned for `T`: the buffer is aligned to 16 and `start` is a
        // multiple of T's alignment. Writing through a pointer that came from `&UnsafeCell` is allowed.
        Some(unsafe { self.memory.as_ptr().cast::<u8>().cast_mut().add(start).cast::<T>() })
    }

    /// Stores one value and returns a reference to it that lasts until the arena is emptied.
    /// `None` when the arena is full.
    #[allow(clippy::mut_from_ref)]
    pub fn alloc<T: Copy>(&self, value: T) -> Option<&mut T> {
        let at = self.reserve::<T>(1)?;
        // `at` is valid, aligned, and no other reference covers these bytes: every call
        // reserves a range of its own, and `reset` cannot run while a reference is alive
        // because it takes `&mut self`.
        unsafe {
            at.write(value);
            Some(&mut *at)
        }
    }

    /// A slice of `len` copies of `value`. `None` when the arena is full.
    #[allow(clippy::mut_from_ref)]
    pub fn alloc_slice<T: Copy>(&self, len: usize, value: T) -> Option<&mut [T]> {
        let at = self.reserve::<T>(len)?;
        // As in `alloc`: a range of its own, written before it is read.
        unsafe {
            for i in 0..len {
                at.add(i).write(value);
            }
            Some(std::slice::from_raw_parts_mut(at, len))
        }
    }

    /// A slice holding what the iterator yields, up to `max` items. Room for `max` is taken
    /// whatever the iterator's length. `None` when the arena is full.
    #[allow(clippy::mut_from_ref)]
    pub fn alloc_from_iter<T: Copy>(&self, max: usize, items: impl IntoIterator<Item = T>) -> Option<&mut [T]> {
        let at = self.reserve::<T>(max)?;
        let mut len = 0;
        for item in items.into_iter().take(max) {
            // As in `alloc`. Only the first `len` values, all written, are handed back.
            unsafe { at.add(len).write(item) };
            len += 1;
        }
        Some(unsafe { std::slice::from_raw_parts_mut(at, len) })
    }

    /// Empties the arena. Everything that was in it is gone; the borrow checker makes sure
    /// nothing still refers to it.
    pub fn reset(&mut self) {
        self.used.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_slices_live_side_by_side_until_the_arena_is_emptied() {
        let mut arena = FrameArena::new(100);
        assert_eq!((arena.capacity(), arena.used()), (112, 0), "rounded up to whole blocks");
        {
            let byte = arena.alloc(7u8).unwrap();
            let wide = arena.alloc(0x1122_3344_5566_7788u64).unwrap();
            let list = arena.alloc_slice(5, 1.5f32).unwrap();
            let evens = arena.alloc_from_iter(8, (0..100u16).filter(|n| n % 2 == 0)).unwrap();
            list[4] = 9.0;
            *byte += 1;
            assert_eq!((*byte, *wide, &list[..], &evens[..3], evens.len()), (8, 0x1122_3344_5566_7788, &[1.5, 1.5, 1.5, 1.5, 9.0][..], &[0, 2, 4][..], 8));
            // Each value sits where its type needs it: the u64 was moved up to offset 8.
            assert_eq!((wide as *mut u64 as usize) % 8, 0);
        }
        assert_eq!(arena.used(), 1 + 7 + 8 + 20 + 16);
        arena.reset();
        assert_eq!(arena.used(), 0);
        assert!(arena.alloc_slice(28, 0u32).is_some(), "all of it is free again");
    }

    #[test]
    fn a_full_arena_says_no_and_stays_usable() {
        let arena = FrameArena::new(32);
        assert!(arena.alloc_slice(4, 0u64).is_some());
        assert!(arena.alloc(1u8).is_none() && arena.alloc_slice(1, 0u64).is_none());
        assert!(arena.alloc_slice(usize::MAX, 0u64).is_none(), "a size that overflows is refused, not wrapped");
        assert_eq!(arena.used(), 32);
        // An empty slice needs no room.
        assert_eq!(arena.alloc_slice(0, 0u64).map(|s| s.len()), Some(0));
        // More alignment than the arena has is refused.
        #[derive(Copy, Clone)]
        #[repr(align(32))]
        #[allow(dead_code)]
        struct Wide(u8);
        assert!(FrameArena::new(256).alloc(Wide(1)).is_none());
    }
}
