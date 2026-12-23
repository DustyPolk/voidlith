//! HeadlessGame integration test loading a **Level** built purely with `TilesetBuilder`,
//! `TiledMapBuilder`, and `TiledWorldBuilder` (SPEC 8.8).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::tiled::{Gid, ObjectLayerBuilder, TileLayerBuilder, TiledMapBuilder, TiledObjectBuilder, TiledWorldBuilder, TilesetBuilder};
use voidlith::world::tilemap::Prop;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_builders_level").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes an RGBA PNG of `w` by `h` where the left half has `left` and right half has `right`.
fn write_two_tile_png(path: &Path, left: [u8; 4], right: [u8; 4]) {
    let (w, h) = (16u32, 8u32);
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _y in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(if x < 8 { &left } else { &right });
        }
    }
    writer.write_image_data(&pixels).unwrap();
}

#[derive(Clone)]
struct BuilderLevelGame {
    player: ActorId,
    entered: u32,
}

impl Game for BuilderLevelGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 32.0));
    }
    fn level_entered(&mut self, _ctx: &mut Ctx) {
        self.entered += 1;
    }
}

#[test]
fn headless_game_enters_builder_generated_world_and_tmj_levels_without_errors() {
    let dir = scratch("world_level");
    write_two_tile_png(&dir.join("tiles.png"), [120, 120, 130, 255], [220, 190, 90, 255]);

    TilesetBuilder::from_image("terrain", "tiles.png", 8, 8, 2, 2)
        .tile_solid(0, true)
        .tile_material(0, "rock")
        .tile_material(1, "sand")
        .write(dir.join("terrain.tsj"))
        .unwrap();

    // Map A: terrain layer (rock + sand), solid tile platform, entry, spawn, light, Moving Solid.
    let map_a = dir.join("room_a.tmj");
    TiledMapBuilder::new(8, 8, 8, 8)
        .external_tileset(1, "terrain.tsj")
        .tile_layer(TileLayerBuilder::new("ground_terrain", 8, 8).terrain(true).fill_rect(0, 7, 4, 1, Gid(1)).fill_rect(4, 7, 4, 1, Gid(2)))
        .tile_layer(TileLayerBuilder::new("platform", 8, 8).solid(true).fill_rect(1, 5, 3, 1, Gid(1)))
        .object_layer(
            ObjectLayerBuilder::new("objects")
                .object(TiledObjectBuilder::entry("west", Vec2::new(16.0, 40.0)))
                .object(TiledObjectBuilder::spawn("slime", Vec2::new(40.0, 48.0), Vec2::new(8.0, 8.0)))
                .object(
                    TiledObjectBuilder::light("torch", Vec2::new(32.0, 16.0))
                        .property("radius", Prop::Number(48.0))
                        .property("color", Prop::Color([255, 210, 140, 255])),
                )
                .object(TiledObjectBuilder::solid("lift", Vec2::new(20.0, 24.0), Vec2::new(16.0, 8.0))),
        )
        .write(&map_a)
        .unwrap();

    // Map B placed to the right of Map A at x = 64.
    let map_b = dir.join("room_b.tmj");
    TiledMapBuilder::new(8, 8, 8, 8)
        .external_tileset(1, "terrain.tsj")
        .tile_layer(TileLayerBuilder::new("ground_terrain", 8, 8).terrain(true).fill_rect(0, 7, 8, 1, Gid(1)))
        .object_layer(ObjectLayerBuilder::new("objects").object(TiledObjectBuilder::spawn("bat", Vec2::new(24.0, 24.0), Vec2::new(8.0, 8.0))))
        .write(&map_b)
        .unwrap();

    let world_path = dir.join("caverns.world");
    TiledWorldBuilder::new()
        .map_sized("room_a.tmj", Vec2::new(0.0, 0.0), (64, 64))
        .map_sized("room_b.tmj", Vec2::new(64.0, 0.0), (64, 64))
        .write(&world_path)
        .unwrap();

    let mut cfg = Config::new("builder_level");
    cfg.gfx = GfxConfig {
        virtual_size: (128, 64),
        guard: 8,
        max_sprites: 256,
        max_particles: 256,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        let player = ctx
            .actors
            .spawn(Actor {
                survives_level: true,
                gravity: 0.0,
                collides: false,
                ..Actor::at(Vec2::ZERO)
            })
            .unwrap();
        BuilderLevelGame { player, entered: 0 }
    })
    .unwrap();

    // Enter the `.world` Level.
    h.engine.enter_level(&world_path, "west").unwrap();
    assert!(h.engine.assets.take_errors().is_empty(), "expected zero asset errors entering .world Level");
    assert_eq!(h.engine.game.entered, 1);

    let level = h.engine.world.level().expect("Level entered");
    assert_eq!(level.maps.len(), 2);
    assert_eq!(level.maps[0].origin, Vec2::new(0.0, 0.0));
    assert_eq!(level.maps[1].origin, Vec2::new(64.0, 0.0));
    assert_eq!(level.maps[0].spawned.len(), 1, "slime spawned in room_a");
    assert_eq!(level.maps[1].spawned.len(), 1, "bat spawned in room_b");
    assert_eq!(level.maps[0].solids.len(), 1, "Moving Solid lift spawned in room_a");

    // Surviving player arrived at entry point "west".
    assert_eq!(h.engine.actors.get(h.engine.game.player).unwrap().pos, Vec2::new(16.0, 40.0));

    // Destructible terrain was built across both maps with rock and sand materials.
    let terrain = h.engine.world.terrain.as_ref().expect("terrain built from terrain layers");
    let mat_at_world = |p: Vec2| terrain.material_at((p.x - terrain.origin.x) as i32, (p.y - terrain.origin.y) as i32);
    let rock = terrain.material_named("rock").unwrap();
    let sand = terrain.material_named("sand").unwrap();
    assert_eq!(mat_at_world(Vec2::new(4.0, 60.0)), Some(rock), "room_a rock pixel");
    assert_eq!(mat_at_world(Vec2::new(36.0, 60.0)), Some(sand), "room_a sand pixel");
    assert_eq!(mat_at_world(Vec2::new(80.0, 60.0)), Some(rock), "room_b rock pixel");

    // Solid tile platform in room_a collides.
    assert!(h.engine.world.solid_point(Vec2::new(12.0, 44.0)));
    assert!(!h.engine.world.solid_point(Vec2::new(12.0, 12.0)));

    // Step and render cleanly.
    for _ in 0..3 {
        h.engine.tick();
    }
    h.render();
    assert!(h.engine.assets.take_errors().is_empty(), "expected zero asset errors after ticking and rendering");

    // Also enter a standalone `.tmj` Level directly (embedded tileset).
    let single_tmj = dir.join("single.tmj");
    let embedded = TilesetBuilder::from_image("single", "tiles.png", 8, 8, 2, 2).tile_solid(0, true);
    TiledMapBuilder::new(6, 6, 8, 8)
        .embedded_tileset(1, embedded)
        .tile_layer(TileLayerBuilder::new("floor", 6, 6).solid(true).fill_rect(0, 5, 6, 1, Gid(1)))
        .object_layer(ObjectLayerBuilder::new("ents").object(TiledObjectBuilder::entry("start", Vec2::new(24.0, 40.0))))
        .write(&single_tmj)
        .unwrap();

    h.engine.enter_level(&single_tmj, "start").unwrap();
    assert!(h.engine.assets.take_errors().is_empty(), "expected zero asset errors entering standalone .tmj Level");
    assert_eq!(h.engine.game.entered, 2);
    assert_eq!(h.engine.world.level().unwrap().maps.len(), 1);
    assert_eq!(h.engine.actors.get(h.engine.game.player).unwrap().pos, Vec2::new(24.0, 40.0));

    let _ = std::fs::remove_dir_all(&dir);
}
