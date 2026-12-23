//! The heat step on several threads (SPEC.md section 13.3): a terrain comes out the same on any
//! number of threads, and once warm no thread allocates. One test, alone in its binary, since
//! it sets the thread count of the whole process and counts allocations on every thread.
#![cfg(feature = "sim-world")]

use voidlith::prelude::*;
use voidlith::sim::StateHash;
use voidlith::sim::workers::{helper_items, set_threads, threads};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const TICKS: u64 = 300;

fn colour(m: Material) -> [u8; 4] {
    let [r, g, b] = match m {
        Material::Grass => [70, 150, 50],
        Material::Dirt => [110, 80, 55],
        Material::Wood => [120, 84, 50],
        Material::Lava => [240, 100, 30],
        Material::Water => [40, 110, 220],
        Material::Metal => [160, 160, 170],
        _ => [90, 80, 70],
    };
    [r, g, b, 255]
}

/// A lava pool, a lake on a bed of dirt with a metal bar in it, and a shelf of grass with a
/// wooden hut, in a terrain whose size is not a whole number of chunks.
fn scene() -> Terrain {
    let mut t = Terrain::new(760, 300, Vec2::ZERO, 0);
    t.generate_materials(|x, y| {
        let made_of = match (x, y) {
            (_, 280..) | (0..2 | 758.., _) => Material::Rock,
            (38..40 | 240..242 | 298..300 | 720..722, 200..) => Material::Rock,
            (300..720, 220..280) => Material::Lava,
            (40..240, 260..280) => Material::Dirt,
            (100..180, 250..254) => Material::Metal,
            (40..240, 225..260) => Material::Water,
            (0..700, 120..124) => Material::Dirt,
            (0..680, 118..120) => Material::Grass,
            (600..604 | 636..640, 88..118) | (600..640, 84..88) => Material::Wood,
            _ => return None,
        };
        Some((colour(made_of), made_of))
    });
    t.ignite_circle(Vec2::new(3.0, 119.0), 2.0);
    t.ignite_circle(Vec2::new(601.0, 110.0), 2.0);
    t
}

/// What the game does to the scene before a tick: a discharge into the lake every second, and
/// a blast in the shelf every two.
fn stir(t: &mut Terrain, tick: u64) {
    if tick % 60 == 0 {
        t.discharge(Vec2::new(140.5, 240.5), 255);
    }
    if tick % 120 == 60 {
        t.explode(Vec2::new(350.0, 120.0), 10.0, 80, |_| {});
    }
}

fn hash_of(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// The scene played for `TICKS` ticks: its hash after every tick, and the most chunks of heat
/// it had in use.
fn play() -> (Vec<u64>, usize) {
    let (mut t, mut hashes, mut most) = (scene(), Vec::with_capacity(TICKS as usize), 0);
    for tick in 0..TICKS {
        stir(&mut t, tick);
        t.simulate(tick);
        hashes.push(hash_of(&t));
        most = most.max(t.fields.regions_in_use());
    }
    (hashes, most)
}

#[test]
fn a_terrain_is_the_same_on_any_number_of_threads_and_they_allocate_nothing() {
    set_threads(1);
    let before = helper_items();
    let (one, most) = play();
    assert_eq!(helper_items(), before, "on one thread no helper works");
    assert!(most >= 512, "{most} chunks of heat in use at most: too few for eight threads");

    for n in [2, 3, 8] {
        set_threads(n);
        assert_eq!(threads(), n);
        let before = helper_items();
        let (hashes, _) = play();
        let differs = one.iter().zip(&hashes).position(|(a, b)| a != b);
        assert_eq!(differs, None, "on {n} threads the terrain differs from tick {differs:?} on");
        assert!(helper_items() > before, "on {n} threads no helper took a chunk");
    }

    // Warm, on eight threads, a tick takes no memory on any thread.
    let mut t = scene();
    for tick in 0..TICKS {
        stir(&mut t, tick);
        t.simulate(tick);
    }
    let (allocations, helped) = (ALLOCATIONS.load(Ordering::Relaxed), helper_items());
    for tick in TICKS..2 * TICKS {
        stir(&mut t, tick);
        t.simulate(tick);
    }
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed) - allocations, 0, "{TICKS} warm ticks allocated");
    assert!(helper_items() > helped, "the warm ticks ran on one thread");
}
