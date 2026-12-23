//! Terrain layers (SPEC.md sections 8.8 and 13.1): a tile layer with the
//! property `terrain` is not drawn as tiles; the level made of it has its pixels as
//! destructible terrain. The maps, and Tiled's own pictures of them from `tmxrasterizer`, are
//! made by `tests/assets/tiled/terrain/make.mjs`.

use voidlith::assets::decode_png;
use voidlith::headless::HeadlessGame;
use voidlith::engine::hot_reload::POLL_INTERVAL_FRAMES;
use voidlith::prelude::*;
use voidlith::sim::weather::{Climate, WeatherState};
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::world::walk::WalkKind;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/terrain";

type Image = (u32, u32, Vec<u8>);

#[derive(Clone)]
struct Plain;

impl Plain {
    fn init(ctx: &mut Ctx) -> Self {
        // A tile is drawn in its own colours on black, as `tmxrasterizer` draws it.
        let s = &mut ctx.gfx.settings;
        (s.sky_top, s.sky_bottom, s.ambient) = (Color::BLACK, Color::BLACK, Color::WHITE);
        Plain
    }
}

impl Game for Plain {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

/// A view of 96 by 64 pixels whose top-left is the world's (0, 0).
fn game() -> HeadlessGame<Plain> {
    let mut cfg = Config::new("level_terrain");
    cfg.gfx = GfxConfig {
        virtual_size: (96, 64),
        guard: 8,
        max_sprites: 64,
        max_particles: 64,
        ..Default::default()
    };
    HeadlessGame::new(&cfg, 1, Plain::init).unwrap()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(DIR).join(name)
}

fn enter(h: &mut HeadlessGame<Plain>, name: &str) {
    h.engine.enter_level(fixture(name), "").unwrap_or_else(|e| panic!("{e}"));
}

fn load(name: &str) -> Image {
    let path = fixture(name);
    decode_png(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn terrain(h: &HeadlessGame<Plain>) -> &Terrain {
    h.engine.world.terrain.as_ref().expect("the level made a terrain")
}

fn picture(h: &mut HeadlessGame<Plain>) -> Image {
    h.render();
    h.engine.renderer.read_final()
}

fn carve(h: &mut HeadlessGame<Plain>, at: Vec2, radius: f32) -> u32 {
    let mut removed = 0;
    h.engine.world.terrain.as_mut().unwrap().carve_circle(at, radius, |_| removed += 1);
    removed
}

/// Where the terrain has a pixel, it is Tiled's, in the picture of Tiled's whose top-left is the
/// world point `at`; where Tiled's picture has none, it has none.
fn assert_terrain_is_tiled_picture(t: &Terrain, tiled: &Image, at: (i32, i32)) {
    let mut wrong = Vec::new();
    for y in 0..tiled.1 {
        for x in 0..tiled.0 {
            let want = &tiled.2[((y * tiled.0 + x) * 4) as usize..][..4];
            let got = t.pixel(at.0 + x as i32 - t.origin.x as i32, at.1 + y as i32 - t.origin.y as i32).filter(|p| p[3] != 0);
            let want = (want[3] != 0).then(|| [want[0], want[1], want[2]]);
            if got.map(|p| [p[0], p[1], p[2]]) != want {
                wrong.push((x, y, got, want));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} pixels differ from Tiled's picture, the first (x, y, ours, Tiled's): {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
    let (w, h) = t.size();
    let (x, y) = (t.origin.x as i32 - at.0, t.origin.y as i32 - at.1);
    assert!(
        x >= 0 && y >= 0 && x + w as i32 <= tiled.0 as i32 && y + h as i32 <= tiled.1 as i32,
        "the terrain lies inside Tiled's picture"
    );
}

/// The engine's picture is Tiled's, with the engine's black sky where Tiled has no pixel and
/// everything past Tiled's picture black.
fn assert_picture_is_tiled(ours: &Image, tiled: &Image) {
    let mut wrong = Vec::new();
    for y in 0..ours.1 {
        for x in 0..ours.0 {
            let want = if x < tiled.0 && y < tiled.1 {
                &tiled.2[((y * tiled.0 + x) * 4) as usize..][..4]
            } else {
                &[0, 0, 0, 0][..]
            };
            let want = if want[3] == 0 { [0, 0, 0] } else { [want[0], want[1], want[2]] };
            let got = &ours.2[((y * ours.0 + x) * 4) as usize..][..3];
            if got != want {
                wrong.push((x, y, got.to_vec(), want));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} pixels differ from Tiled's picture, the first (x, y, ours, Tiled's): {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
}

/// The pixel of the `mats` tileset's picture at (`x`, `y`) of tile `id`.
fn mats(id: u32, x: u32, y: u32) -> [u8; 3] {
    let img = load("mats.png");
    let p = &img.2[((y * img.0 + id * 8 + x) * 4) as usize..];
    [p[0], p[1], p[2]]
}

#[test]
fn a_terrain_layer_is_terrain_and_not_drawn_as_tiles() {
    let mut h = game();
    enter(&mut h, "ground.tmj");

    let world = &h.engine.world;
    let map = &world.tilemaps[world.level().unwrap().maps[0].index];
    assert_eq!(
        map.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["sky"],
        "the terrain layer is not a tile layer of the map"
    );
    let t = terrain(&h);
    assert_eq!(
        (t.origin, t.size(), t.layer),
        (Vec2::new(0.0, 16.0), (48, 16), 11),
        "the terrain holds the layer's tiles, on the layer its place gives it"
    );
    assert!(
        t.solid(Vec2::new(4.0, 20.0)) && !t.solid(Vec2::new(4.0, 12.0)) && !t.solid(Vec2::new(36.0, 20.0)),
        "its tiles are solid, and the cells with no tile are open"
    );

    // The terrain is drawn: the picture is Tiled's, which draws the layer as tiles.
    assert_picture_is_tiled(&picture(&mut h), &load("ground.png"));

    // Carved, it shows what is behind it: the sky layer's backdrop tile.
    let removed = carve(&mut h, Vec2::new(44.0, 28.0), 3.0);
    assert!(removed > 20, "{removed} pixels carved");
    let after = picture(&mut h);
    let at = |x: u32, y: u32| {
        [
            after.2[((y * after.0 + x) * 4) as usize],
            after.2[((y * after.0 + x) * 4) as usize + 1],
            after.2[((y * after.0 + x) * 4) as usize + 2],
        ]
    };
    assert_eq!(at(44, 28), mats(4, 44 % 8, 28 % 8), "the middle of the hole shows the backdrop");
    assert!(!terrain(&h).solid(Vec2::new(44.0, 28.0)));
    assert_eq!(at(44, 18), load("ground.png").2[(18 * 48 + 44) * 4..][..3], "far from the hole the tile is as it was");
}

#[test]
fn a_tile_is_made_of_the_material_it_names_and_otherwise_of_rock() {
    let mut h = game();
    enter(&mut h, "ground.tmj");
    let t = terrain(&h);
    let made_of = |x: i32| t.material_at(x, 4);
    assert_eq!(made_of(4), Some(Material::Sand), "`sand` names the sand row");
    assert_eq!(made_of(12), Some(Material::Bedrock), "`Bedrock`, in any case");
    assert_eq!(made_of(20), Some(Material::Rock), "a tile with no material is rock");
    assert_eq!(made_of(28), Some(Material::Rock), "so is one whose material the table does not have");
    assert_eq!(t.material_at(20, 12), Some(Material::Rock));
    assert_eq!(t.material_at(4, 12), Some(Material::Rock));

    let errors = h.engine.assets.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with(&fixture("ground.tmj").display().to_string()) && errors[0].contains("tile 3 of mats.tsx") && errors[0].contains("'slime'") && errors[0].contains("rock"),
        "{}",
        errors[0]
    );
}

#[test]
fn sand_falls_and_bedrock_cannot_be_carved() {
    let mut h = game();
    enter(&mut h, "ground.tmj");
    let sand_rows = |h: &HeadlessGame<Plain>| -> Vec<i32> {
        let t = terrain(h);
        (0..48)
            .flat_map(|x| (0..16).map(move |y| (x, y)))
            .filter(|&(x, y)| t.material_at(x, y) == Some(Material::Sand) && t.solid_at(x, y))
            .map(|(_, y)| y)
            .collect()
    };
    assert_eq!(sand_rows(&h).len(), 64, "the sand tile");

    // Under the sand tile is a plain tile. Dig a pocket under and into the sand: what is
    // left of the sand comes down into it.
    carve(&mut h, Vec2::new(4.0, 26.0), 4.0);
    let before = sand_rows(&h);
    assert!(before.len() < 64 && before.len() > 40, "{}", before.len());
    for _ in 0..40 {
        h.engine.tick();
    }
    let after = sand_rows(&h);
    assert_eq!(after.len(), before.len(), "no sand is lost");
    assert!(
        after.iter().sum::<i32>() > before.iter().sum::<i32>() + 100,
        "the sand fell: rows {} from {}",
        after.iter().sum::<i32>(),
        before.iter().sum::<i32>()
    );

    // Bedrock stays where the same blow takes rock away.
    let plain = carve(&mut h, Vec2::new(20.0, 20.0), 3.0);
    let bedrock = carve(&mut h, Vec2::new(12.0, 20.0), 3.0);
    assert!(plain > 20, "{plain}");
    assert_eq!(bedrock, 0);
    assert!(terrain(&h).solid_at(12, 4) && terrain(&h).solid_at(10, 6));
}

#[test]
fn flipped_tiles_and_pictures_of_other_sizes_land_where_tiled_draws_them() {
    // Pictures of 8 by 16 and 16 by 24 in cells of 8 by 8, every flip, overlapping.
    let mut h = game();
    enter(&mut h, "flips.tmj");
    assert_terrain_is_tiled_picture(terrain(&h), &load("flips.png"), (0, 0));
    assert!(
        h.engine.world.tilemaps.iter().all(|m| !m.is_loaded() || m.layers.is_empty()),
        "both layers are terrain layers: no tile layer is left"
    );

    // Pictures smaller and larger than 16 by 16 cells, each on the cell's bottom-left corner.
    let mut h = game();
    enter(&mut h, "cells16.tmj");
    assert_terrain_is_tiled_picture(terrain(&h), &load("cells16.png"), (0, 0));
    assert_eq!(terrain(&h).origin.y, 8.0, "a tall picture reaches over the cells above it");
}

#[test]
fn an_infinite_maps_terrain_reaches_negative_coordinates_as_tiled_draws_it() {
    let mut h = game();
    enter(&mut h, "infinite.tmj");
    let t = terrain(&h);
    assert_eq!(
        (t.origin, t.size()),
        (Vec2::new(-24.0, -16.0), (72, 48)),
        "from the sand tile left of the map, and the plain one above it, to the row below"
    );
    assert_terrain_is_tiled_picture(t, &load("infinite.png"), (-128, -128));
    assert_eq!(
        (t.material_at(4, 28), t.material_at(44, 4), t.material_at(28, 36)),
        (Some(Material::Sand), Some(Material::Rock), Some(Material::Sand)),
        "the tile left of the map, the one above it, and the one in the map"
    );
}

#[test]
fn the_terrain_layers_of_a_worlds_maps_make_one_terrain() {
    let mut h = game();
    enter(&mut h, "pair.world");
    let t = terrain(&h);
    // Map A's tiles reach (0, 16); map B at (40, 8) has its layer offset by (3, -2).
    assert_eq!((t.origin, t.size()), (Vec2::new(0.0, 14.0), (83, 18)));
    assert_terrain_is_tiled_picture(t, &load("pair.png"), (0, 0));
    let at = |x: i32, y: i32| t.material_at(x, y - 14);
    assert_eq!(
        (at(20, 20), at(60, 18), at(79, 26)),
        (Some(Material::Sand), Some(Material::Bedrock), Some(Material::Sand)),
        "each map's tiles have their own materials"
    );
    let world = &h.engine.world;
    assert_eq!(world.level().unwrap().maps.len(), 2);
    assert_eq!(world.tilemaps.iter().filter(|m| m.is_loaded()).count(), 2);
    assert!(h.engine.assets.errors().is_empty(), "{:?}", h.engine.assets.errors());
}

#[test]
fn a_level_with_no_terrain_layer_creates_no_terrain() {
    let mut h = game();
    enter(&mut h, "../levels/cave.tmj");
    assert!(h.engine.world.terrain.is_none());

    // Leaving takes the terrain of the level before; a level with none then leaves none.
    enter(&mut h, "ground.tmj");
    assert!(h.engine.world.terrain.is_some());
    enter(&mut h, "../levels/cave.tmj");
    assert!(h.engine.world.terrain.is_none(), "the earlier level's terrain is gone");
}

#[test]
fn entering_the_level_again_builds_its_terrain_again() {
    let mut h = game();
    enter(&mut h, "ground.tmj");
    carve(&mut h, Vec2::new(20.0, 20.0), 6.0);
    assert!(!terrain(&h).solid_at(20, 4));
    enter(&mut h, "ground.tmj");
    assert!(terrain(&h).solid_at(20, 4), "carving is undone by entering again");
    assert_picture_is_tiled(&picture(&mut h), &load("ground.png"));
}

#[test]
fn saving_a_map_of_the_level_keeps_its_terrain_as_it_is() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("level_terrain_reload");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(DIR).unwrap() {
        let from = entry.unwrap().path();
        std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
    }
    let mut h = game();
    h.engine.hot_reload.enabled = true;
    h.engine.enter_level(dir.join("ground.tmj"), "").unwrap();
    carve(&mut h, Vec2::new(20.0, 20.0), 6.0);
    let carved = picture(&mut h);

    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(dir.join("ground.tmj")).unwrap().set_modified(later).unwrap();
    for _ in 0..=POLL_INTERVAL_FRAMES {
        h.step();
    }
    let world = &h.engine.world;
    let map = &world.tilemaps[world.level().unwrap().maps[0].index];
    assert_eq!(
        map.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["sky"],
        "the rebuilt map still has no terrain layer drawn"
    );
    assert_eq!(picture(&mut h), carved, "the terrain is not made again: what was carved stays carved");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A game that defines the row `slime` when a level is entered, as `Game::level_entered` may, or
/// another row, under the name it is given.
#[derive(Clone)]
struct Definer(&'static str);

impl Definer {
    fn init(_: &mut Ctx) -> Self {
        Definer("slime")
    }
}

impl Game for Definer {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
    fn level_entered(&mut self, ctx: &mut Ctx) {
        let terrain = ctx.world.terrain.as_mut().expect("the level made a terrain");
        terrain.define_material(MaterialDef { density: 77, ..MaterialDef::new(self.0, Phase::Liquid, 77) }).unwrap();
    }
}

fn definer_game(name: &'static str) -> HeadlessGame<Definer> {
    let mut cfg = Config::new("level_terrain");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Definer::init).unwrap();
    h.engine.game.0 = name;
    h
}

#[test]
fn a_tile_may_name_a_material_the_game_defines_when_the_level_is_entered() {
    let mut h = definer_game("Slime");
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    let t = h.engine.world.terrain.as_ref().expect("the level made a terrain");
    let slime = t.material_at(28, 4).expect("the slime tile is terrain");
    assert_eq!(t.material_def(slime).density, 77, "the tile is made of the row the game defined, which only that row has");
    assert_eq!(t.material_def(slime).phase, Phase::Liquid);
    assert_eq!(t.material_at(20, 4), Some(Material::Rock), "a tile that names no material is still rock");
    assert_eq!(t.material_at(4, 4), Some(Material::Sand));
    let errors = h.engine.assets.errors();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_material_name_no_row_has_is_reported_once_and_is_rock() {
    let mut h = definer_game("mud_not_slime");
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    let t = h.engine.world.terrain.as_ref().expect("the level made a terrain");
    assert_eq!(t.material_at(28, 4), Some(Material::Rock));
    let errors = h.engine.assets.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("'slime'") && errors[0].contains("rock"), "{}", errors[0]);
}

/// A map of `cols` by 2 cells of 8 pixels with the tile `1` (the sand tile of `mats.tsx`) in the
/// first column of one terrain layer and the last column of another, which has `offset_x`.
fn wide_map(name: &str, cols: u32, offset_x: i32) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("level_terrain_size");
    std::fs::create_dir_all(&dir).unwrap();
    let tsx = std::fs::canonicalize(fixture("mats.tsx")).unwrap();
    let cells = |col: u32| {
        let mut data = vec![0u32; (cols * 2) as usize];
        data[col as usize] = 1;
        data.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
    };
    let layer = |id: u32, col: u32, offset: i32| {
        format!(
            r#"{{"id":{id},"name":"ground{id}","type":"tilelayer","width":{cols},"height":2,"x":0,"y":0,"offsetx":{offset},"visible":true,"opacity":1,"data":[{}],"properties":[{{"name":"terrain","type":"bool","value":true}}]}}"#,
            cells(col)
        )
    };
    let map = format!(
        r#"{{"type":"map","version":"1.10","orientation":"orthogonal","renderorder":"right-down","infinite":false,"width":{cols},"height":2,"tilewidth":8,"tileheight":8,"nextlayerid":3,"nextobjectid":1,"tilesets":[{{"firstgid":1,"source":"{}"}}],"layers":[{},{}]}}"#,
        tsx.display(),
        layer(1, 0, 0),
        layer(2, cols - 1, offset_x)
    );
    let path = dir.join(name);
    std::fs::write(&path, map).unwrap();
    path
}

#[test]
fn a_terrain_wider_than_a_texture_may_be_is_refused_naming_the_level() {
    let mut h = game();
    enter(&mut h, "ground.tmj");
    let before = terrain(&h).size();

    let too_wide = wide_map("too_wide.tmj", 1024, 1);
    let e = h.engine.enter_level(&too_wide, "").expect_err("an 8,193 pixel span is refused");
    assert!(e.starts_with(&too_wide.display().to_string()) && e.contains("8193") && e.contains("8192"), "{e}");
    h.step();
    assert_eq!(terrain(&h).size(), before, "the level that was entered stays");

    let widest = wide_map("widest.tmj", 1024, 0);
    h.engine.enter_level(&widest, "").expect("an 8,192 pixel span is accepted");
    h.step();
    assert_eq!(terrain(&h).size().0, 8192);
    h.render();
}

/// A game that replaces the level's terrain in `level_entered` with a smaller one of its own and
/// defines the row `slime` there.
#[derive(Clone)]
struct Replacer;

impl Replacer {
    fn init(_: &mut Ctx) -> Self {
        Replacer
    }
}

impl Game for Replacer {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
    fn level_entered(&mut self, ctx: &mut Ctx) {
        let t = ctx.world.create_terrain(4, 4, Vec2::ZERO, 10);
        t.generate_materials(|_, _| Some(([9, 9, 9, 255], Material::Rock)));
        t.define_material(MaterialDef::new("slime", Phase::Liquid, 77)).unwrap();
    }
}

#[test]
fn a_terrain_the_game_replaces_in_level_entered_is_left_alone_and_the_names_are_reported() {
    let mut cfg = Config::new("level_terrain");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Replacer::init).unwrap();
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    let t = h.engine.world.terrain.as_ref().expect("the game's terrain");
    assert_eq!(t.size(), (4, 4), "the terrain is the game's own");
    for y in 0..4 {
        for x in 0..4 {
            assert_eq!(t.material_at(x, y), Some(Material::Rock), "pixel {x},{y} was not changed");
        }
    }
    let errors = h.engine.assets.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("ground.tmj") && errors[0].contains("'slime'") && errors[0].contains("replaced"), "{}", errors[0]);
}

fn slime_at_28_4(h: &HeadlessGame<Definer>) -> (u32, Phase) {
    let t = h.engine.world.terrain.as_ref().expect("a terrain");
    let slime = t.material_at(28, 4).expect("terrain");
    (t.material_def(slime).density as u32, t.material_def(slime).phase)
}

/// How many pixels of the terrain are made of the row the game defined.
fn slime_pixels(h: &HeadlessGame<Definer>) -> usize {
    let t = h.engine.world.terrain.as_ref().expect("a terrain");
    let slime = t.material_named("slime").expect("the game's row");
    (0..64).flat_map(|y| (0..96).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(slime)).count()
}

#[test]
fn a_world_save_brings_back_the_row_the_game_defined_and_the_pixels_made_of_it() {
    let mut h = definer_game("slime");
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    h.step();
    h.step();
    assert_eq!(slime_at_28_4(&h), (77, Phase::Liquid));
    let save = h.engine.save_world_cpu().unwrap();
    assert!(save.cpu.world.level.is_some());
    let mut fresh = definer_game("slime");
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(slime_at_28_4(&fresh), (77, Phase::Liquid), "the pixel is slime and the row is the game's, after a load");
    assert_eq!(fresh.engine.state_hash(), h.engine.state_hash());
    let errors = fresh.engine.assets.errors();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn a_held_rewind_after_the_entry_does_not_turn_the_named_material_back_to_rock() {
    for edits in [0, 4096] {
        let mut h = definer_game("slime");
        h.engine.world.keep_edits(edits);
        h.engine.keep_rewind(240);
        h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
        h.step();
        let made = slime_pixels(&h);
        assert!(made > 0, "the tiles that name slime are slime");
        for _ in 0..30 {
            h.step();
        }
        h.engine.time.rewinding(true);
        for _ in 0..100 {
            h.engine.tick();
        }
        assert_eq!(slime_pixels(&h), made, "{edits} edits: the entry's own writes are not undone");
        h.engine.time.rewinding(false);
        h.step();
        assert!(slime_pixels(&h) > 0);
    }
}

/// A game whose `level_entered` hook turns the whole terrain of the level to rock, and that
/// reads the world's caches in the first tick after the entry.
#[derive(Clone, Default)]
struct Raiser {
    entered: bool,
    checked: bool,
    stale_sky_columns: usize,
    rain_inside_rock: usize,
    open_walk_cells: usize,
}

impl Raiser {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.weather.set_climate(Climate::stormy());
        ctx.weather.force(WeatherState::Rain, 1);
        Raiser::default()
    }
}

impl Game for Raiser {
    fn update(&mut self, ctx: &mut Ctx) {
        if !self.entered || self.checked {
            return;
        }
        self.checked = true;
        let world = &ctx.world;
        let t = world.terrain.as_ref().expect("terrain");
        let (w, h) = t.size();
        let (ox, oy) = (t.origin.x as i32, t.origin.y as i32);
        let top = |x: i32| (0..h as i32).find(|&y| t.solid_at(x, y)).map(|y| (oy + y) as f32);
        for x in 0..w as i32 {
            if world.sky_y((ox + x) as f32 + 0.5) != top(x).unwrap_or(f32::INFINITY) {
                self.stale_sky_columns += 1;
            }
        }
        for hit in ctx.weather.rain_hits() {
            let x = hit.pos.x.floor() as i32 - ox;
            if (0..w as i32).contains(&x) && top(x).is_some_and(|direct| hit.pos.y > direct + 2.0) {
                self.rain_inside_rock += 1;
            }
        }
        self.open_walk_cells = open_walk_cells(world);
    }
    fn draw(&self, _: &mut Frame) {}
    fn level_entered(&mut self, ctx: &mut Ctx) {
        let t = ctx.world.terrain.as_mut().expect("the level made a terrain");
        t.generate_materials(|_, _| Some(([0x66, 0x52, 0x48, 255], Material::Rock)));
        self.entered = true;
    }
}

/// How many cells of the walk map hold nothing solid.
fn open_walk_cells(world: &World) -> usize {
    let Some(walk) = world.walk_map() else { return 0 };
    let (cols, rows) = walk.size();
    (0..rows as i32).flat_map(|cy| (0..cols as i32).map(move |cx| (cx, cy))).filter(|&(cx, cy)| !walk.blocked(cx, cy)).count()
}

fn raiser_game() -> HeadlessGame<Raiser> {
    let mut cfg = Config::new("raiser");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Raiser::init).unwrap();
    for _ in 0..120 {
        h.step();
    }
    h
}

#[test]
fn a_hook_that_raises_the_ground_leaves_no_stale_sky_line_for_the_first_tick() {
    let mut h = raiser_game();
    h.engine.world.enable_sky_line();
    h.engine.weather.set_focus(Vec2::new(24.0, 16.0));
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    h.step();
    let r = &h.engine.game;
    assert!(r.checked);
    assert_eq!(r.stale_sky_columns, 0, "every kept column is the top of the terrain the hook made");
    assert_eq!(r.rain_inside_rock, 0, "the first tick's rain lands on the ground the hook made");
}

#[test]
fn a_hook_that_raises_the_ground_leaves_the_walk_map_whole_for_the_first_tick() {
    let mut h = raiser_game();
    h.engine.world.enable_walk_map(&[WalkKind::new(6.0, 10.0)]);
    h.engine.enter_level(fixture("ground.tmj"), "").unwrap();
    h.step();
    assert!(h.engine.game.checked);
    let kept = h.engine.game.open_walk_cells;
    h.engine.world.enable_walk_map(&[WalkKind::new(6.0, 10.0)]);
    assert_eq!(kept, open_walk_cells(&h.engine.world), "the kept map is the one made from scratch");
}
