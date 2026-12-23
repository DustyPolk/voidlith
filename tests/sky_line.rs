//! The sky line (SPEC.md section 13.4).

use voidlith::world::tilemap::{LayerDesc, TileAnimation, TileFrame, encode_cell};
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::sky::Eave;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const SMOKE: [u8; 4] = [70, 66, 64, 255];

/// A floor of rock at row 56, and a roof of `roof` from x 30 to 60, rows 20 to 24.
fn shelter(roof: Material, colour: [u8; 4]) -> impl Fn(u32, u32) -> Option<([u8; 4], Material)> {
    move |x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (30..60, 20..24) => Some((colour, roof)),
        _ => None,
    }
}

const UNDER: Vec2 = Vec2::new(45.5, 40.5);
const OPEN: Vec2 = Vec2::new(10.5, 40.5);

#[test]
fn a_point_under_a_roof_is_not_exposed_and_carving_through_exposes_it_and_painting_shelters_it() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    // Not kept yet: a query scans its column.
    assert!(!world.exposed(UNDER) && world.exposed(OPEN));
    assert_eq!((world.sky_y(45.5), world.sky_y(10.5)), (20.0, 56.0));
    world.enable_sky_line();
    assert_eq!(world.sky_scanned(), 96, "made whole: every column");
    assert!(!world.exposed(UNDER) && world.exposed(OPEN));
    assert_eq!((world.sky_y(45.5), world.sky_y(10.5)), (20.0, 56.0));
    // A point is exposed above the line, not on it.
    assert!(world.exposed(Vec2::new(10.5, 55.9)) && !world.exposed(Vec2::new(10.5, 56.0)));

    // Carved through the roof: what was under the hole is open to the sky.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(45.5, 22.0), 4.0, |_| {});
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert!(world.exposed(UNDER), "the hole lets the sky in: sky at {}", world.sky_y(45.5));
    assert_eq!(world.sky_y(45.5), 56.0);
    assert!(world.sky_scanned() > 0 && world.sky_scanned() <= 10, "only the columns of the hole: {}", world.sky_scanned());
    assert!(!world.exposed(Vec2::new(32.5, 40.5)), "the rest of the roof still shelters");

    // Painted back: sheltered again.
    world.terrain.as_mut().unwrap().paint_circle(Vec2::new(45.5, 22.0), 4.0, ROCK);
    world.simulate_materials(1, 0.0, &Bubbles::EMPTY);
    assert!(!world.exposed(UNDER));

    // A tick with no edits scans nothing.
    world.simulate_materials(2, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.sky_scanned(), 0);
    // A change below the line does not move it, and is not scanned.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(45.5, 59.0), 2.0, |_| {});
    world.simulate_materials(3, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.sky_scanned(), 0);
}

#[test]
fn a_solid_tile_shelters_and_taking_it_away_exposes_again() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    world.enable_sky_line();
    assert!(world.exposed(OPEN));
    // A map of 12 by 8 tiles of 8 pixels over the terrain, empty but for one solid tile
    // over the open point.
    let empty = vec![0; 12 * 8];
    let map = world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells: empty, ..Default::default() }], Vec::new());
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert!(world.exposed(OPEN), "an empty map shelters nothing");
    let block = encode_cell(Some(Sprite::WHITE), 0, true);
    world.tilemaps[map].set_cell(0, 1, 1, block);
    world.simulate_materials(1, 0.0, &Bubbles::EMPTY);
    assert!(!world.exposed(OPEN) && world.sky_y(10.5) == 8.0, "the tile at row 1 shelters it: sky at {}", world.sky_y(10.5));
    assert_eq!(world.sky_scanned(), 8, "the tile's eight columns");
    // A tile that is drawn but not solid shelters nothing.
    world.tilemaps[map].set_cell(0, 1, 1, encode_cell(Some(Sprite::WHITE), 0, false));
    world.simulate_materials(2, 0.0, &Bubbles::EMPTY);
    assert!(world.exposed(OPEN));
}

/// The sky line passes over a map that cannot collide, and over one that lies elsewhere
/// (every map was asked at every pixel of every column scanned, which
/// made a game with two scenery maps several milliseconds a tick slower).
#[test]
fn a_map_with_nothing_solid_is_passed_over_and_one_solid_tile_makes_it_count() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    world.enable_sky_line();
    let layer = |cells: Vec<u32>| vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }];
    let map = world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), layer(vec![0; 12 * 8]), Vec::new());
    assert_eq!(world.tilemaps[map].solid_extent(), None, "nothing in it can collide");
    let block = encode_cell(Some(Sprite::WHITE), 0, true);
    world.tilemaps[map].set_cell(0, 1, 1, block);
    assert_eq!(world.tilemaps[map].solid_extent(), Some((Vec2::ZERO, Vec2::new(96.0, 64.0))), "one solid tile: the whole grid");
    // A second map far to the right, solid everywhere, does not reach the column over OPEN.
    world.add_tilemap(Vec2::new(200.0, 0.0), (4, 8), (8, 8), layer(vec![encode_cell(Some(Sprite::WHITE), 0, true); 4 * 8]), Vec::new());
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert!(!world.exposed(OPEN) && world.sky_y(10.5) == 8.0, "the first map's tile shelters it: sky at {}", world.sky_y(10.5));
    assert_eq!(world.sky_y(45.5), 20.0, "the roof, under no tile");
    world.tilemaps[map].set_cell(0, 1, 1, encode_cell(Some(Sprite::WHITE), 0, false));
    assert_eq!(world.tilemaps[map].solid_extent(), None, "the tile taken away");
    world.simulate_materials(1, 0.0, &Bubbles::EMPTY);
    assert!(world.exposed(OPEN));
}

#[test]
fn a_wooden_roof_that_burns_away_exposes_what_was_under_it() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Wood, WOOD));
    world.enable_sky_line();
    assert!(!world.exposed(UNDER));
    world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(31.0, 21.0), 3.0);
    let mut tick = 0;
    while !world.exposed(UNDER) {
        assert!(tick < 3000, "the roof never burnt through");
        world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
        tick += 1;
    }
    // While it burns, flames shelter as the wood did: it was the fire going out that opened it.
    let t = world.terrain.as_ref().unwrap();
    assert!((20..24).all(|y| t.material_at(45, y).is_none()), "the roof is gone over the point");
}

#[test]
fn water_and_smoke_do_not_shelter() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (0..4 | 50..54, 30..56) => Some((ROCK, Material::Rock)),
        (4..50, 30..56) => Some((WATER, Material::Water)),
        (60..90, 10..20) => Some((SMOKE, Material::Smoke)),
        _ => None,
    });
    world.enable_sky_line();
    // Rain falls into water: a point in the pool is exposed, down to its floor.
    assert!(world.exposed(Vec2::new(20.5, 50.5)));
    assert_eq!(world.sky_y(20.5), 56.0);
    // And through smoke.
    assert!(world.exposed(Vec2::new(70.5, 30.5)));
    assert_eq!(world.sky_y(70.5), 56.0);
}

#[test]
fn a_column_outside_the_world_is_exposed() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::new(100.0, 0.0), 10).generate_materials(shelter(Material::Rock, ROCK));
    world.enable_sky_line();
    assert!(world.exposed(Vec2::new(50.0, 1000.0)) && world.exposed(Vec2::new(500.0, 1000.0)));
    assert_eq!(world.sky_y(-20.0), f32::INFINITY);
    // The world moved by its origin: the roof is at x 130 to 160.
    assert!(!world.exposed(Vec2::new(145.5, 40.5)) && world.exposed(Vec2::new(110.5, 40.5)));
}

#[test]
fn a_roof_edge_is_reported_as_an_eave() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    // Not kept: no eaves.
    assert!(world.eaves(0.0, 96.0).is_empty());
    world.enable_sky_line();
    let eaves = world.eaves(0.0, 96.0).to_vec();
    assert_eq!(eaves, vec![Eave { pos: Vec2::new(30.0, 20.0), side: -1 }, Eave { pos: Vec2::new(60.0, 20.0), side: 1 }], "the roof's two edges, and not the floor");
    // Only those in the range asked for.
    assert_eq!(world.eaves(50.0, 96.0), &[Eave { pos: Vec2::new(60.0, 20.0), side: 1 }]);
    // A step smaller than an eave is not one.
    world.terrain.as_mut().unwrap().paint_circle(Vec2::new(80.5, 53.5), 2.5, ROCK);
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.eaves(62.0, 96.0).len(), 0, "a bump of 3 pixels: {:?}", world.eaves(62.0, 96.0));
}

#[test]
fn sand_that_slides_moves_the_sky_line_and_the_kept_line_agrees_with_a_scan() {
    let world = &mut World::new();
    // A tall heap of sand on a shelf over the floor: it falls and spreads.
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (40..56, 4..30) => Some(([220, 190, 110, 255], Material::Sand)),
        _ => None,
    });
    world.enable_sky_line();
    for tick in 0..400 {
        world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
    }
    let kept: Vec<f32> = (0..96).map(|x| world.sky_y(x as f32 + 0.5)).collect();
    // The same, scanned afresh.
    let f = &mut World::new();
    let t = world.terrain.as_ref().unwrap();
    let (w, hgt) = t.size();
    let pixels: Vec<Option<([u8; 4], Material)>> = (0..hgt).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| t.pixel(x as i32, y as i32).filter(|p| p[3] != 0).map(|p| (p, t.material_at(x as i32, y as i32).unwrap()))).collect();
    f.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| pixels[(y * w + x) as usize]);
    let scanned: Vec<f32> = (0..96).map(|x| f.sky_y(x as f32 + 0.5)).collect();
    assert_eq!(kept, scanned);
    assert!(kept[30] < 56.0 && kept[47] > 30.0, "the heap spread out and came down: {kept:?}");
}

#[test]
fn water_that_falls_and_spreads_scans_no_column_and_sand_beside_it_still_moves_the_line() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (10..30, 4..20) => Some((WATER, Material::Water)),
        _ => None,
    });
    world.enable_sky_line();
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    let water_at = |world: &World| (0..64).filter(|&y| world.terrain.as_ref().unwrap().material_at(20, y) == Some(Material::Water)).count();
    let before = water_at(world);
    for tick in 1..60 {
        world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
        assert_eq!(world.sky_scanned(), 0, "tick {tick}: water moved, nothing turned solid");
    }
    assert_ne!(water_at(world), before, "the water fell and spread");
    assert_eq!(world.sky_y(20.5), 56.0);

    world.terrain.as_mut().unwrap().paint_material(Vec2::new(65.0, 12.0), 6.0, [220, 190, 110, 255], Material::Sand);
    let mut scanned = 0;
    for tick in 60..400 {
        world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
        scanned += world.sky_scanned();
    }
    assert!(scanned > 0 && world.sky_y(65.5) > 20.0 && world.sky_y(65.5) < 56.0, "the sand came down onto the floor: {}", world.sky_y(65.5));
}

#[test]
fn the_kept_sky_line_follows_a_terrain_put_back_in_place_of_another() {
    let world = &mut World::new();
    let floor = |top: u32| move |_, y| (y >= top).then_some((ROCK, Material::Rock));
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(floor(20));
    world.enable_sky_line();
    assert_eq!(world.sky_y(10.5), 20.0);
    let first = world.terrain.take();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(floor(40));
    world.update_sky_line();
    assert_eq!(world.sky_y(10.5), 40.0);
    world.terrain = first;
    world.update_sky_line();
    assert_eq!(world.sky_y(10.5), 20.0, "the first terrain is back");
    world.terrain = None;
    world.update_sky_line();
    assert_eq!(world.sky_y(10.5), f32::INFINITY, "no terrain, no sky line");
}

#[test]
fn an_unloaded_map_no_longer_shelters_in_the_kept_line() {
    // A solid tile over OPEN, in a map that is then unloaded: the world's box and the
    // number of maps stay the same, and the kept line must still see it go.
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    world.enable_sky_line();
    let mut cells = vec![0; 12 * 8];
    cells[12 + 1] = encode_cell(Some(Sprite::WHITE), 0, true);
    let map = world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.sky_y(10.5), 8.0, "the tile shelters");
    assert!(world.unload_tilemap(map).is_some());
    world.simulate_materials(1, 0.0, &Bubbles::EMPTY);
    assert!(world.exposed(OPEN), "sky at {}", world.sky_y(10.5));
    // A map added in its place counts again.
    let mut cells = vec![0; 12 * 8];
    cells[2 * 12 + 1] = encode_cell(Some(Sprite::WHITE), 0, true);
    assert_eq!(world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }], Vec::new()), map);
    world.simulate_materials(2, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.sky_y(10.5), 16.0);
}

/// A tile animated between a solid frame and an open one shelters whatever frame it shows:
/// the line does not follow the animation's clock (SPEC 8.8), so it is the same whenever it
/// was made, and a rewind or a World Save that puts the clock back finds the line the world
/// had.
#[test]
fn a_tile_animated_between_solid_and_open_shelters_whatever_frame_it_shows() {
    let frames = vec![TileFrame { sprite: Sprite::WHITE, ms: 500, solid: true }, TileFrame { sprite: Sprite::WHITE, ms: 500, solid: false }];
    let gate = [TileAnimation { tile: Sprite::WHITE, frames }];
    let world_at = |ms: u64| {
        let mut world = World::new();
        world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
        let mut cells = vec![0; 12 * 8];
        cells[12 + 1] = encode_cell(Some(Sprite::WHITE), 0, false);
        let map = world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "gate".into(), layer: 12, cells, ..Default::default() }], Vec::new());
        world.animate_tiles(map, &gate);
        world.set_tile_clock(ms);
        world
    };
    for (ms, frame) in [(0, "solid"), (600, "open")] {
        let mut world = world_at(ms);
        assert_eq!(world.solid_point(Vec2::new(10.5, 12.0)), ms == 0, "the gate shows its {frame} frame");
        assert_eq!(world.sky_y(10.5), 8.0, "scanned while the gate is {frame}");
        world.enable_sky_line();
        assert_eq!(world.sky_y(10.5), 8.0, "kept, made while the gate is {frame}");
        world.set_tile_clock(ms + 500);
        world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
        assert_eq!(world.sky_y(10.5), 8.0, "kept, made while the gate is {frame}, read after it changed frame");
    }
    // A tile that becomes one that can be solid once the line is kept counts from the next update.
    let mut world = world_at(0);
    world.animate_tiles(0, &[]);
    world.enable_sky_line();
    assert_eq!(world.sky_y(10.5), 56.0, "a tile that is never solid shelters nothing");
    world.animate_tiles(0, &gate);
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert_eq!(world.sky_y(10.5), 8.0, "animated with a solid frame, it shelters");
}

#[test]
fn every_map_edited_in_one_tick_moves_the_line_with_the_terrain() {
    let world = &mut World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(shelter(Material::Rock, ROCK));
    // Ten maps of one 8-pixel tile each, side by side over the open ground from x 0 to 80.
    let maps: Vec<usize> = (0..10).map(|i| world.add_tilemap(Vec2::new(i as f32 * 8.0, 0.0), (1, 4), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells: vec![0; 4], ..Default::default() }], Vec::new())).collect();
    world.enable_sky_line();
    // In one tick the roof is carved and every map is given a solid tile at row 1.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(45.5, 22.0), 4.0, |_| {});
    for &map in &maps {
        world.tilemaps[map].set_cell(0, 0, 1, encode_cell(Some(Sprite::WHITE), 0, true));
    }
    world.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    let under_a_map = |x: usize| x / 8 < maps.len();
    let wrong: Vec<f32> = (0..96).map(|x| x as f32 + 0.5).filter(|&x| under_a_map(x as usize) && world.sky_y(x) != 8.0).collect();
    assert!(wrong.is_empty(), "every map's tile shelters its columns; the line is wrong at x {wrong:?}");
}
