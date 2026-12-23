//! Tiles that collide by their drawn shape, and a layer or a tile that is passable (SPEC.md
//! sections 8.8 and 15.3). The map, its tileset and the pictures are made by
//! `tests/assets/tiled/shapes/make.mjs`: 16 pixel cells, the floor's top at y 144, a ramp of
//! four slopes at x 48 to 112 up to a plateau at y 80, the same ramp mirrored down at x 160 to
//! 224, a half-height block at x 256, a floor whose cell at x 320 is passable, a ledge at
//! x 352 on a layer marked passable, and a pillar at x 448.

use voidlith::gfx::BufferView;
use voidlith::headless::{Headless, HeadlessGame, save_png, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::tiled::load_tiled;
use voidlith::world::tilemap::{FLIP_D, FLIP_H, FLIP_V, encode_cell};
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/shapes";
const FLOOR: f32 = 144.0;
const PLATEAU: f32 = 80.0;

fn fixture() -> PathBuf {
    Path::new(DIR).join("shapes.tmj")
}

/// A copy of the fixture map in a folder of this test's own, with `edit` applied to its JSON,
/// and its tileset pointing back at the fixture's.
fn variant(test: &str, edit: impl FnOnce(&mut serde_json::Value)) -> PathBuf {
    let dir = PathBuf::from("target/test_tile_shapes").join(test);
    std::fs::create_dir_all(&dir).unwrap();
    let mut map: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(fixture()).unwrap()).unwrap();
    map["tilesets"][0]["source"] = serde_json::json!(format!("../../../{DIR}/shapes.tsj"));
    edit(&mut map);
    let path = dir.join("shapes.tmj");
    std::fs::write(&path, map.to_string()).unwrap();
    path
}

/// The layer of `map` called `name`.
fn layer<'a>(map: &'a mut serde_json::Value, name: &str) -> &'a mut serde_json::Value {
    map["layers"].as_array_mut().unwrap().iter_mut().find(|l| l["name"] == name).unwrap()
}

#[derive(Clone)]
struct Rig {
    actor: ActorId,
    seen: Option<(Vec2, f32)>,
    /// -1, 0 or 1: the way the actor walks, a pixel a tick.
    dir: f32,
}

impl Game for Rig {
    fn update(&mut self, ctx: &mut Ctx) {
        let dir = self.dir;
        let actor = ctx.actors.get_mut(self.actor).unwrap();
        actor.vel.x = dir;
        self.seen = Some((actor.pos, actor.height));
    }

    fn draw(&self, frame: &mut Frame) {
        if let Some((feet, height)) = self.seen {
            frame.camera(feet - Vec2::new(0.0, 24.0));
            frame.rect(feet + Vec2::new(-3.0, -height), Vec2::new(6.0, height), Color::rgb8(255, 60, 60));
        }
    }
}

fn config() -> Config {
    let mut cfg = Config::new("tile_shapes");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    cfg
}

/// A game on `map` with one actor of `height` pixels, its feet at `at`, walking `dir`.
fn rig(map: &Path, at: Vec2, height: f32, dir: f32) -> HeadlessGame<Rig> {
    let map = map.to_path_buf();
    HeadlessGame::without_gpu(&config(), 2, move |ctx| {
        ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, &map, Vec2::ZERO, 10).unwrap();
        let actor = ctx.actors.spawn(Actor { pos: at, prev: at, height, ..Actor::default() }).unwrap();
        Rig { actor, seen: None, dir }
    })
    .unwrap()
}

/// The sprite of the tile in cell (`tx`, `ty`) of the fixture's ground layer.
fn tile(h: &HeadlessGame<Rig>, tx: i32, ty: i32) -> Sprite {
    Sprite((h.engine.world.tilemaps[0].cell(0, tx, ty) & 0xffff) as u16 - 1)
}

fn actor(h: &HeadlessGame<Rig>) -> Actor {
    h.engine.actors.get(h.engine.game.actor).unwrap().clone()
}

/// The actor's place and whether it stood on something, after each of `ticks` ticks.
fn walk(h: &mut HeadlessGame<Rig>, ticks: u32) -> Vec<(Vec2, bool)> {
    (0..ticks)
        .map(|_| {
            h.step();
            let a = actor(h);
            (a.pos, a.on_ground)
        })
        .collect()
}

#[test]
fn an_actor_walks_up_a_sloped_tile() {
    let mut h = rig(&fixture(), Vec2::new(24.0, FLOOR), 8.0, 1.0);
    let trail = walk(&mut h, 119);
    let reached = trail.iter().position(|(p, _)| p.y == PLATEAU).expect("the actor reaches the plateau in under 120 ticks");
    assert!(trail[reached].0.x < 130.0, "at the top of the ramp, not past the plateau: {}", trail[reached].0);
    for (p, _) in &trail[..reached] {
        let edge = p.x + 3.0;
        if (48.0..=112.0).contains(&edge) {
            let surface = FLOOR - (edge - 48.0);
            assert!((p.y - surface).abs() <= 1.0, "feet at {p} where the slope is at y {surface}");
        }
    }
    assert!(trail.windows(2).all(|w| w[1].0.y <= w[0].0.y), "the actor never goes down while it climbs");
    h.engine.assert_no_errors().unwrap();
}

#[test]
fn an_actor_walks_down_a_sloped_tile_on_the_ground() {
    for speed in [1.0, 1.3, 2.0, 3.0] {
        let mut h = rig(&fixture(), Vec2::new(120.0, PLATEAU), 8.0, -speed);
        let trail = walk(&mut h, (90.0 / speed) as u32);
        let on_ramp: Vec<_> = trail.iter().filter(|(p, _)| (48.0..112.0).contains(&(p.x + 3.0))).collect();
        assert!(on_ramp.len() as f32 >= 60.0 / speed, "{speed} px a tick: walked the ramp in {} ticks", on_ramp.len());
        for (p, ground) in on_ramp {
            let surface = FLOOR - (p.x + 3.0 - 48.0);
            assert!(*ground && p.y.fract() == 0.0 && (p.y - surface).abs() <= 1.0, "{speed} px a tick: feet at {p}, on the ground {ground}, where the slope is at y {surface}");
        }
        let (end, ground) = *trail.last().unwrap();
        assert_eq!((end.y, ground), (FLOOR, true), "{speed} px a tick: on the floor past the foot of the ramp: {end}");
        h.engine.assert_no_errors().unwrap();
    }
}

#[test]
fn an_actor_walks_under_a_half_height_tile() {
    let mut h = rig(&fixture(), Vec2::new(240.0, FLOOR), 8.0, 1.0);
    let trail = walk(&mut h, 60);
    let (end, _) = *trail.last().unwrap();
    assert!(end.x > 280.0, "an actor 8 pixels tall passes under the block: {end}");
    assert!(trail.iter().all(|(p, _)| p.y == FLOOR), "it never leaves the floor");
}

#[test]
fn a_taller_actor_is_stopped_by_a_half_height_tile() {
    let mut h = rig(&fixture(), Vec2::new(240.0, FLOOR), 12.0, 1.0);
    let trail = walk(&mut h, 60);
    let (end, _) = *trail.last().unwrap();
    assert_eq!((end.x + 3.0, end.y), (256.0, FLOOR), "an actor 12 pixels tall stops at the block's left edge");
    assert!(actor(&h).hit_wall);
}

#[test]
fn a_passable_ground_layer_lets_an_actor_fall_through() {
    let mut h = rig(&fixture(), Vec2::new(370.0, 40.0), 8.0, 0.0);
    let trail = walk(&mut h, 120);
    let (end, ground) = *trail.last().unwrap();
    assert_eq!((end.y, ground), (FLOOR, true), "it falls past the ledge to the floor: {end}");

    let solid = variant("ledge_solid", |map| layer(map, "ledge")["properties"] = serde_json::json!([{ "name": "solid", "type": "bool", "value": true }]));
    let mut h = rig(&solid, Vec2::new(370.0, 40.0), 8.0, 0.0);
    assert_eq!(walk(&mut h, 120).last().unwrap().0.y, PLATEAU, "without `passable` the same ledge holds it");
}

#[test]
fn a_passable_tile_makes_a_hole_in_a_solid_tileset() {
    let mut h = rig(&fixture(), Vec2::new(290.0, FLOOR), 8.0, 1.0);
    let trail = walk(&mut h, 80);
    let (end, ground) = *trail.last().unwrap();
    assert_eq!((end.y, ground), (FLOOR + 16.0, true), "it falls through the one cell to the floor below: {end}");
    assert!((323.0..=333.0).contains(&end.x), "inside the cell: {end}");

    let mut h = rig(&fixture(), Vec2::new(290.0, FLOOR), 8.0, 1.0);
    let ground = tile(&h, 0, 9);
    h.engine.world.tilemaps[0].set_cell(0, 20, 9, encode_cell(Some(ground), 0, true));
    let trail = walk(&mut h, 80);
    assert!(trail.iter().all(|(p, _)| p.y == FLOOR), "the same cell as the first tile of the set is ground, and the actor walks over it");
}

#[test]
fn a_mirrored_slope_collides_mirrored() {
    let h = rig(&fixture(), Vec2::new(24.0, FLOOR), 8.0, 0.0);
    let map = &h.engine.world.tilemaps[0];
    assert!(map.solid(Vec2::new(161.0, 82.0)) && map.solid(Vec2::new(161.0, 95.0)) && map.solid(Vec2::new(174.0, 95.0)));
    assert!(!map.solid(Vec2::new(174.0, 82.0)) && !map.solid(Vec2::new(170.0, 84.0)));
    assert!(map.solid(Vec2::new(62.0, 130.0)) && !map.solid(Vec2::new(49.0, 130.0)));

    let mut h = rig(&fixture(), Vec2::new(240.0, FLOOR), 8.0, -1.0);
    let trail = walk(&mut h, 120);
    assert_eq!(trail.last().unwrap().0.y, PLATEAU, "walking left up the mirrored ramp reaches the plateau: {}", trail.last().unwrap().0);
}

#[test]
fn a_solid_tile_without_shapes_still_collides_by_cell() {
    let h = rig(&fixture(), Vec2::new(24.0, FLOOR), 8.0, 0.0);
    let map = &h.engine.world.tilemaps[0];
    for (x, y) in [(0.5, 144.5), (15.5, 159.5), (8.0, 152.0), (31.5, 144.5)] {
        assert!(map.solid(Vec2::new(x, y)), "({x}, {y}) is in the floor's first tiles");
    }
    assert!(!map.solid(Vec2::new(8.0, 143.5)));
    assert!(map.overlaps(Vec2::new(4.0, 143.0), Vec2::new(8.0, 145.0)));
    assert!(!map.overlaps(Vec2::new(4.0, 140.0), Vec2::new(8.0, 144.0)));
}

#[test]
fn a_tile_with_a_mask_collides_in_the_pixels_a_box_touches() {
    let h = rig(&fixture(), Vec2::new(24.0, FLOOR), 8.0, 0.0);
    let map = &h.engine.world.tilemaps[0];
    assert!(map.overlaps(Vec2::new(260.0, 130.0), Vec2::new(264.0, 134.0)));
    assert!(!map.overlaps(Vec2::new(260.0, 136.0), Vec2::new(264.0, 144.0)));
    assert!(map.overlaps(Vec2::new(260.0, 135.5), Vec2::new(264.0, 144.0)), "a box that reaches into the last solid row touches it");
    assert!(!map.overlaps(Vec2::new(260.0, 136.0), Vec2::new(264.0, 143.999)));
    assert!(map.solid(Vec2::new(456.0, 136.0)) && !map.solid(Vec2::new(448.5, 128.5)) && !map.solid(Vec2::new(463.5, 143.5)));
    assert!(!map.overlaps(Vec2::new(448.0, 128.0), Vec2::new(450.0, 130.0)));
    assert!(map.blocks_walk(Vec2::new(260.0, 130.0), Vec2::new(264.0, 134.0)));
    assert!(!map.blocks_walk(Vec2::new(260.0, 136.0), Vec2::new(264.0, 144.0)), "a walker under the block is not walled off");
}

#[test]
fn a_tile_edit_makes_the_actor_climb_and_a_rewind_takes_the_climb_back() {
    let mut h = rig(&fixture(), Vec2::new(4.0, FLOOR), 8.0, 1.0);
    let slope = tile(&h, 3, 8);
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    let mut highest = FLOOR;
    for tick in 0..60 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        if tick == 4 {
            h.engine.world.tilemaps[0].set_cell(0, 1, 8, encode_cell(Some(slope), 0, true));
        }
        h.step();
        let a = actor(&h);
        if a.pos.x < 40.0 {
            highest = highest.min(a.pos.y);
        }
    }
    assert!((highest - 130.0).abs() <= 2.0, "the walker climbed the edited cell: its feet reached {highest}");
    assert!(h.engine.world.tilemaps[0].solid(Vec2::new(30.0, 142.0)) && !h.engine.world.tilemaps[0].solid(Vec2::new(17.0, 130.0)));
    assert_eq!(h.engine.rewind(&mut ring, 5), Ok(5));
    assert_eq!(h.engine.state_hash(), seen[5], "the rewound hash is the hash recorded at that tick");
    for expected in &seen[6..40] {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {}", h.engine.time.tick);
    }
}

/// The gids of the 45-degree slope and of the uneven one, which a diagonal flip changes.
const SLOPE_45: u32 = 2;
const SLOPE_UNEVEN: u32 = 6;

#[test]
fn collision_is_where_a_flipped_tile_is_drawn() {
    if skip_without_gpu() {
        return;
    }
    let combos: Vec<u32> = (0..8).map(|i| (if i & 1 != 0 { FLIP_H } else { 0 }) | (if i & 2 != 0 { FLIP_V } else { 0 }) | (if i & 4 != 0 { FLIP_D } else { 0 })).collect();
    let path = variant("flips", |map| {
        let data: Vec<u32> = (0..32 * 11).map(|i| if i / 32 == 2 && i % 32 < 16 { [SLOPE_45, SLOPE_UNEVEN][i % 32 / 8] + combos[i % 8] } else { 0 }).collect();
        layer(map, "ground")["data"] = serde_json::json!(data);
        layer(map, "ledge")["data"] = serde_json::json!(vec![0u32; 32 * 11]);
    });
    let cfg = GfxConfig { virtual_size: (256, 16), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.ambient = Color::WHITE;
    let index = load_tiled(&mut h.renderer, &mut h.world, &path, Vec2::ZERO, 10).unwrap();
    h.renderer.begin_frame().camera(Vec2::new(128.0, 40.0));
    h.render();
    let (w, _, rgba) = h.renderer.read_final();
    std::fs::create_dir_all("target/shots/82a").unwrap();
    save_png("target/shots/82a/flips.png", w, 16, &rgba).unwrap();
    let map = &h.world.tilemaps[index];
    for n in 0..16 {
        let (tile, flips) = (["45-degree", "uneven"][n / 8], combos[n % 8]);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let at = ((y * w + n as u32 * 16 + x) * 4) as usize;
                let drawn = rgba[at..at + 3] != [0, 0, 0];
                let solid = map.solid(Vec2::new((n as u32 * 16 + x) as f32 + 0.5, 32.0 + y as f32 + 0.5));
                assert_eq!(solid, drawn, "{tile} slope, flips {flips:#x}, pixel ({x}, {y})");
            }
        }
    }
}

/// Walks an actor up the ramp and under the half-height block in a window with a GPU, and saves
/// what is drawn.
#[test]
fn the_actor_is_pictured_on_the_slope_and_under_the_block() {
    if skip_without_gpu() {
        return;
    }
    let mut cfg = config();
    cfg.gfx = GfxConfig::headless_test((128, 72));
    std::fs::create_dir_all("target/shots/82a").unwrap();
    let map = fixture();
    for (name, at, until, height) in [("slope", Vec2::new(40.0, FLOOR), 76.0, 8.0), ("half_height", Vec2::new(240.0, FLOOR), 266.0, 8.0)] {
        let map = map.clone();
        let mut h = HeadlessGame::new(&cfg, 2, move |ctx| {
            ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, &map, Vec2::ZERO, 10).unwrap();
            let actor = ctx.actors.spawn(Actor { pos: at, prev: at, height, ..Actor::default() }).unwrap();
            Rig { actor, seen: None, dir: 1.0 }
        })
        .unwrap();
        assert!(h.step_until(200, |e| e.actors.get(e.game.actor).unwrap().pos.x >= until), "{name}: the actor reached x {until}");
        let feet = actor(&h).pos;
        if name == "slope" {
            assert!(feet.y < FLOOR - 8.0, "on the slope, above the floor: {feet}");
        } else {
            assert_eq!(feet.y, FLOOR, "under the block, on the floor: {feet}");
        }
        h.step();
        h.render();
        h.save_final(format!("target/shots/82a/{name}.png")).unwrap();
    }
}

#[test]
fn an_animated_solid_tile_in_a_passable_layer_casts_no_occluder() {
    if skip_without_gpu() {
        return;
    }
    let path = variant("passable_animated", |map| {
        let mut tileset: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(Path::new(DIR).join("shapes.tsj")).unwrap()).unwrap();
        tileset["firstgid"] = serde_json::json!(1);
        tileset["image"] = serde_json::json!(format!("../../../{DIR}/tiles.png"));
        let frame = serde_json::json!({ "tileid": 0, "duration": 100 });
        tileset["tiles"].as_array_mut().unwrap().push(serde_json::json!({ "id": 0, "animation": [frame, frame], "type": "tile" }));
        map["tilesets"][0] = tileset;
        let at = |col: usize| -> Vec<u32> { (0..32 * 11).map(|i| u32::from(i == 2 * 32 + col)).collect() };
        layer(map, "ground")["data"] = serde_json::json!(at(1));
        layer(map, "ledge")["data"] = serde_json::json!(at(5));
    });
    let cfg = GfxConfig { virtual_size: (128, 16), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let index = load_tiled(&mut h.renderer, &mut h.world, &path, Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[index];
    assert!(map.solid(Vec2::new(24.0, 40.0)) && !map.solid(Vec2::new(88.0, 40.0)), "the plain layer's tile collides, the passable layer's does not");
    h.renderer.begin_frame().camera(Vec2::new(64.0, 40.0));
    h.render();
    let (w, _, material) = h.renderer.read_buffer(BufferView::Material);
    std::fs::create_dir_all("target/shots/82a").unwrap();
    save_png("target/shots/82a/passable_occluder.png", w, 16, &material).unwrap();
    let occluder = |col: u32| (0..16u32).flat_map(|y| (0..16u32).map(move |x| (x, y))).map(|(x, y)| material[((y * w + col * 16 + x) * 4 + 1) as usize] as u32).max().unwrap();
    assert!(occluder(1) > 200, "the animated tile in the plain layer is an occluder: {}", occluder(1));
    assert_eq!(occluder(5), 0, "the animated tile in the passable layer is no occluder");
}
