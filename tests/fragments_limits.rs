//! The limits of Fragment detection (SPEC.md sections 13.1 and 19.5): the two numbers the
//! spec records, the work a tick may do, and what that work costs. They drive a bare
//! `World` and need no GPU. The time is held to its measured cost in release builds only
//! (`cargo test --release --all-features --test fragments_limits`).

use voidlith::prelude::*;
use voidlith::sim::actors::Actors;
use voidlith::world::terrain::FragmentSettings;
use std::time::Instant;

const ROCK: [u8; 4] = [120, 110, 100, 255];
/// The second reference size (SPEC 19.1).
const W: u32 = 640;
const H: u32 = 360;

fn world(settings: FragmentSettings, scene: impl Fn(u32, u32) -> bool) -> World {
    let mut world = World::new();
    let terrain = world.create_terrain(W, H, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| scene(x, y).then_some((ROCK, Material::Rock)));
    terrain.set_fragments(Some(settings));
    world
}

#[test]
fn the_search_budget_and_the_least_fragment_are_the_ones_the_spec_records() {
    // SPEC 13.1 and the Fragments row of 19.5 state both numbers and what they cost. A
    // change here is a change there, with the costs measured again (`bench_fragments`).
    let settings = FragmentSettings::default();
    assert_eq!((settings.search_pixels, settings.min_pixels), (16_000, 8));
}

#[test]
fn a_tick_of_detection_does_no_more_than_its_share_of_work_within_its_time() {
    let settings = FragmentSettings::default();
    let budget = settings.search_pixels;
    // The most a tick can be made to do: a path of rock one pixel wide and a little
    // shorter than the budget, which a search walks from its far end to the bottom edge,
    // and a block that touches no edge and is larger than the budget, which the next
    // search gives up on. Both are cut every tick.
    let block = (578, 5, 630, H - 5);
    let (path_w, rows) = (558, (budget - 400) / 559);
    let first = H - rows * 2;
    let on_path = move |x: u32, y: u32| (2..2 + path_w).contains(&x) && y >= first && ((y - first) % 2 == 0 || x == if (y - first) / 2 % 2 == 0 { 2 + path_w - 1 } else { 2 });
    let mut world = world(settings, |x, y| on_path(x, y) || (block.0..block.2).contains(&x) && (block.1..block.3).contains(&y));
    let mut actors = Actors::new(4);
    let (mut most, mut fastest_full) = (0, f64::MAX);
    for tick in 0..60 {
        let terrain = world.terrain.as_mut().unwrap();
        terrain.carve_circle(Vec2::new(2.5 + tick as f32, first as f32 + 0.5), 0.6, |_| {});
        terrain.carve_circle(Vec2::new(block.0 as f32 + 0.5, (block.3 - 1 - tick) as f32 + 0.5), 0.6, |_| {});
        let start = Instant::now();
        world.step_solids(&mut actors);
        let micros = start.elapsed().as_secs_f64() * 1e6;
        let searched = world.terrain.as_ref().unwrap().fragment_pixels_searched();
        assert!(world.solids.is_empty(), "both are held: nothing comes loose");
        assert!(searched <= 3 * budget + 2, "tick {tick} searched {searched} pixels: more than twice the budget reached and once the budget looked at");
        most = most.max(searched);
        if searched > budget * 19 / 10 {
            fastest_full = fastest_full.min(micros);
        }
    }
    assert!(most > budget * 19 / 10, "the scene reaches about twice the budget in a tick: {most}");
    // 0.18 ms measured (SPEC 19.5). Debug builds are slower.
    let limit = if cfg!(debug_assertions) { 20_000.0 } else { 450.0 };
    assert!(fastest_full < limit, "a tick that searched twice the budget took {fastest_full:.0} us");
}

#[test]
fn a_cut_into_terrain_too_large_to_search_keeps_the_search_busy_for_one_tick_a_cell_and_not_one_a_pixel() {
    // A block of 180,000 pixels that touches no edge: every search of it gives up.
    let mut world = world(FragmentSettings::default(), |x, y| (20..W - 20).contains(&x) && (30..H - 30).contains(&y));
    let mut actors = Actors::new(4);
    // A carve of radius 2 on its left side lies in one cell of 16 by 16 pixels, or in two.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(20.0, 180.0), 2.0, |_| {});
    let mut busy = 0;
    loop {
        world.step_solids(&mut actors);
        if world.terrain.as_ref().unwrap().fragment_pixels_searched() == 0 {
            break;
        }
        busy += 1;
        assert!(busy <= 2, "the search is still at it after {busy} ticks");
    }
    assert!(busy >= 1 && world.solids.is_empty(), "it was looked into, and it is held");
}

#[test]
fn a_search_keeps_to_a_budget_smaller_than_a_cell() {
    // A cell's seeds are 18 by 18 pixels, more than the smallest budgets. In solid rock a
    // search of any budget gives up at one pixel more than it, wherever in the cell that is.
    for budget in 64..=330 {
        let mut settings = FragmentSettings::default();
        settings.search_pixels = budget;
        let mut world = World::new();
        let terrain = world.create_terrain(128, 128, Vec2::ZERO, 10);
        terrain.generate_materials(|_, _| Some((ROCK, Material::Rock)));
        terrain.set_fragments(Some(settings));
        terrain.carve_circle(Vec2::new(79.5, 79.5), 0.6, |_| {});
        world.step_solids(&mut Actors::new(4));
        let searched = world.terrain.as_ref().unwrap().fragment_pixels_searched();
        assert!(world.solids.is_empty() && searched > budget && searched <= 2 * budget + 1, "budget {budget}: {searched} pixels searched");
    }
}
