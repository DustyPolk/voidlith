//! `Pool<T>`: fixed-capacity storage with generational handles (SPEC.md section 15.1).

use super::StateHash;
use std::marker::PhantomData;

/// A handle to an item in a `Pool`. It stays safe to use after the item is removed: the
/// pool then answers `None`, even if the slot has been given to a new item.
pub struct Handle<T> {
    index: u32,
    generation: u32,
    _of: PhantomData<fn() -> T>,
}

// Written by hand so that a handle is `Copy`, comparable and printable whatever `T` is.
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Handle<T> {}
impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}
impl<T> Eq for Handle<T> {}
impl<T> std::hash::Hash for Handle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.index, self.generation).hash(state);
    }
}
impl<T> std::fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Handle({}, generation {})", self.index, self.generation)
    }
}

impl<T> Handle<T> {
    /// The slot the item is in, from 0 to the pool's capacity.
    pub fn index(self) -> usize {
        self.index as usize
    }
}

#[derive(Clone)]
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// A fixed number of slots for values of one type. All memory is taken when the pool is
/// made; inserting, removing and iterating never allocate.
pub struct Pool<T> {
    slots: Vec<Slot<T>>,
    /// Free slot numbers. The next insert takes the last one.
    free: Vec<u32>,
}

impl<T> Pool<T> {
    /// A pool with room for `capacity` items.
    pub fn new(capacity: usize) -> Pool<T> {
        assert!(capacity <= u32::MAX as usize, "a pool holds at most 2^32 - 1 items");
        Pool { slots: (0..capacity).map(|_| Slot { generation: 0, value: None }).collect(), free: (0..capacity as u32).rev().collect() }
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_full(&self) -> bool {
        self.free.is_empty()
    }

    /// Puts a value in a free slot. Returns `None`, dropping the value, when the pool is full.
    /// Slots are handed out lowest first in a new pool; a freed slot is reused before an untouched one.
    pub fn insert(&mut self, value: T) -> Option<Handle<T>> {
        let index = self.free.pop()?;
        let slot = &mut self.slots[index as usize];
        slot.value = Some(value);
        Some(Handle { index, generation: slot.generation, _of: PhantomData })
    }

    /// Takes the item out. Every handle to it, this one included, is dead from now on.
    pub fn remove(&mut self, handle: Handle<T>) -> Option<T> {
        let slot = self.slots.get_mut(handle.index as usize).filter(|s| s.generation == handle.generation)?;
        let value = slot.value.take()?;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(handle.index);
        Some(value)
    }

    pub fn contains(&self, handle: Handle<T>) -> bool {
        self.get(handle).is_some()
    }

    pub fn get(&self, handle: Handle<T>) -> Option<&T> {
        self.slots.get(handle.index as usize).filter(|s| s.generation == handle.generation)?.value.as_ref()
    }

    pub fn get_mut(&mut self, handle: Handle<T>) -> Option<&mut T> {
        self.slots.get_mut(handle.index as usize).filter(|s| s.generation == handle.generation)?.value.as_mut()
    }

    /// Every item with its handle, in slot order. The order is the same on every run.
    pub fn iter(&self) -> impl Iterator<Item = (Handle<T>, &T)> {
        self.slots.iter().enumerate().filter_map(|(i, s)| Some((Handle { index: i as u32, generation: s.generation, _of: PhantomData }, s.value.as_ref()?)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Handle<T>, &mut T)> {
        self.slots.iter_mut().enumerate().filter_map(|(i, s)| Some((Handle { index: i as u32, generation: s.generation, _of: PhantomData }, s.value.as_mut()?)))
    }

    /// Removes the items for which `keep` answers false.
    pub fn retain(&mut self, mut keep: impl FnMut(Handle<T>, &mut T) -> bool) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            let handle = Handle { index: i as u32, generation: slot.generation, _of: PhantomData };
            if slot.value.as_mut().is_some_and(|v| !keep(handle, v)) {
                slot.value = None;
                slot.generation = slot.generation.wrapping_add(1);
                self.free.push(i as u32);
            }
        }
    }

    /// Removes everything. Handles made before are dead.
    pub fn clear(&mut self) {
        self.retain(|_, _| false);
    }
}

impl<T: bytemuck::NoUninit> Pool<T> {
    /// Adds the pool's whole state to a hash: which slots are in use, their generations and
    /// their contents, and the free slots in the order inserts will take them, with their
    /// generations. Two pools that went through the same inserts and removes hash the same.
    pub fn hash_into(&self, hash: &mut StateHash) {
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some(value) = &slot.value {
                hash.write_pod(&[i as u32, slot.generation]);
                hash.write_pod(value);
            }
        }
        hash.write_pod(&(self.len() as u32));
        for &i in &self.free {
            hash.write_pod(&[i, self.slots[i as usize].generation]);
        }
    }
}

/// A copy of a pool is a snapshot of it. `clone_from` reuses the memory the target already
/// has, so saving into an old snapshot allocates nothing as long as cloning a `T` does not.
impl<T: Clone> Clone for Pool<T> {
    fn clone(&self) -> Self {
        Pool { slots: self.slots.clone(), free: self.free.clone() }
    }

    fn clone_from(&mut self, source: &Self) {
        self.slots.clone_from(&source.slots);
        self.free.clone_from(&source.free);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_finds_its_item_until_the_item_is_removed() {
        let mut pool = Pool::new(3);
        let (a, b) = (pool.insert("a").unwrap(), pool.insert("b").unwrap());
        assert_eq!((pool.get(a), pool.get(b), pool.len()), (Some(&"a"), Some(&"b"), 2));
        assert_eq!((a.index(), b.index()), (0, 1), "a new pool fills from the first slot");
        *pool.get_mut(b).unwrap() = "B";

        assert_eq!(pool.remove(a), Some("a"));
        assert_eq!((pool.get(a), pool.contains(a), pool.len()), (None, false, 1));
        assert_eq!(pool.remove(a), None, "removing twice does nothing");
        // The freed slot is reused, and the old handle does not see the newcomer.
        let c = pool.insert("c").unwrap();
        assert_eq!((c.index(), pool.get(c), pool.get(a)), (0, Some(&"c"), None));
        assert_ne!(a, c);
        assert_eq!(pool.iter().map(|(_, v)| *v).collect::<Vec<_>>(), ["c", "B"], "iteration is in slot order");
    }

    #[test]
    fn a_full_pool_refuses_and_an_emptied_one_starts_again() {
        let mut pool = Pool::new(2);
        let first = pool.insert(1).unwrap();
        pool.insert(2).unwrap();
        assert!(pool.is_full() && pool.insert(3).is_none());
        pool.retain(|_, v| *v != 1);
        assert_eq!((pool.len(), pool.get(first)), (1, None));
        pool.clear();
        assert!(pool.is_empty() && pool.capacity() == 2);
        assert!(pool.insert(4).is_some() && pool.insert(5).is_some() && pool.insert(6).is_none());
    }

    #[test]
    fn a_copy_is_a_snapshot_and_hashes_like_the_original() {
        let mut pool = Pool::new(4);
        let a = pool.insert([1.0f32, 2.0]).unwrap();
        pool.insert([3.0, 4.0]).unwrap();
        let hash = |p: &Pool<[f32; 2]>| {
            let mut h = StateHash::new();
            p.hash_into(&mut h);
            h.finish()
        };
        let saved = pool.clone();
        assert_eq!(hash(&saved), hash(&pool));

        pool.get_mut(a).unwrap()[0] = 9.0;
        pool.insert([5.0, 6.0]).unwrap();
        assert_ne!(hash(&saved), hash(&pool));
        // Going back: handles made before the snapshot work again, with the old contents.
        pool.clone_from(&saved);
        assert_eq!((hash(&saved), pool.get(a), pool.len()), (hash(&pool), Some(&[1.0, 2.0]), 2));
        // Removing and inserting the same value again is a different state: the generation moved.
        let again = pool.remove(a).and_then(|v| pool.insert(v)).unwrap();
        assert_eq!(pool.get(again), Some(&[1.0, 2.0]));
        assert_ne!(hash(&saved), hash(&pool));
    }
}
