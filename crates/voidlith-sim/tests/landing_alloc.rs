#![cfg(feature = "sim-world")]
//! Rule R4 for Fragments: a landing that has to spill the liquid it covers into the columns
//! beside it allocates nothing once Fragment detection has reserved its memory.

use glam::{IVec2, UVec2, Vec2};
use voidlith_sim::world::materials::Material;
use voidlith_sim::world::terrain::{FragmentSettings, Terrain};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn a_landing_that_spills_beside_it_allocates_nothing() {
    let rows = ["####........", "####........", "####........", "####........", "#~~~~~~~~~~#", "#~~~~~~~~~~#", "#~~~~~~~~~~#", "############"];
    let mut t = Terrain::new(rows[0].len() as u32, rows.len() as u32, Vec2::ZERO, 3);
    t.generate_materials(|x, y| match rows[y as usize].as_bytes()[x as usize] {
        b'#' => Some(([40, 40, 40, 255], Material::Rock)),
        b'~' => Some(([40, 40, 200, 255], Material::Water)),
        _ => None,
    });
    t.set_fragments(Some(FragmentSettings::default()));
    let pixels: Vec<_> = (4..7).flat_map(|y| (1..4).map(move |x| (UVec2::new(x, y), [90, 60, 30, 255], Material::Wood))).collect();
    let before = ALLOCS.load(Ordering::Relaxed);
    t.stamp(IVec2::ZERO, pixels.iter().copied());
    let allocs = ALLOCS.load(Ordering::Relaxed) - before;
    assert_eq!(allocs, 0, "a landing under a wall that spilled into the pool allocated {allocs} times");
}
