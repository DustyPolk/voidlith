//! Headless tests for asset loading: Aseprite data layers and slices, hot reload, unloading.
//! They need a GPU adapter (a software one is fine).
//!
//! `tests/assets/data_layers.aseprite` is a 16x16 canvas with an 8x8 grey block at (4, 4):
//! - `normal` (hidden): rows 4-7 point left on the left half and right on the right half; rows 8-9 point up.
//! - `emissive` (visible): (5,10) and (6,10) white, (9,10) and (10,10) half grey.
//! - `occluder` (hidden): row 11.
//! - Slices: `pivot` at canvas (8, 12), `hitbox` (10,5) 5x4, `hurtbox` (5,4) 6x8.
//! - Frame 2 has the same block and nothing on the data layers.

use voidlith::assets::{Assets, Pivot, Rect, SpriteSheetUnload, load_aseprite, load_png};
use voidlith::headless::{Headless, HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, LayerCfg};
use voidlith::gfx::paint::Paint;
use voidlith::tiled::load_tiled;
use std::path::{Path, PathBuf};

const ART: &str = "tests/assets/data_layers.aseprite";
const GREY: [u8; 3] = [128, 128, 128];

fn small() -> GfxConfig {
    GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() }
}

type Image = (u32, u32, Vec<u8>);

fn px(img: &Image, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn brightness(c: [u8; 3]) -> u32 {
    c.iter().map(|&v| v as u32).sum()
}

/// Renders one frame whose view covers world (0,0)..(64,36) and returns the pixel-exact image.
fn shot(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> Image {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(32.0, 18.0));
    draw(&mut f);
    h.render();
    h.renderer.read_final()
}

/// A fresh directory under the test build directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

fn solid_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
    let pixels: Vec<u8> = (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    save_png(path, w, h, &pixels).unwrap();
}

// ---- Step 1: data layers -------------------------------------------------------------------

#[test]
fn data_layers_are_kept_out_of_the_colour_image() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.emissive_scale = 0.0; // look at the colour alone
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    assert_eq!(sheet.frames.len(), 2);
    assert_eq!(h.renderer.atlas.size(sheet.frames[0]), (8, 8));
    assert!(h.renderer.atlas.has_aux(sheet.frames[0]), "frame 1 has painted data layers");
    assert!(!h.renderer.atlas.has_aux(sheet.frames[1]), "frame 2 has none, so it must not pay for them");

    // The emissive layer is visible in the file and painted white; none of it may reach the colour.
    let img = shot(&mut h, |f| {
        f.sprite(sheet.frames[0], Vec2::new(30.0, 20.0));
    });
    for y in 12..20 {
        for x in 26..34 {
            assert_eq!(px(&img, x, y), GREY, "pixel {x},{y}");
        }
    }
}

#[test]
fn a_painted_normal_layer_changes_how_a_sprite_is_lit() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let (painted, flat) = (sheet.frames[0], sheet.frames[1]);
    let at = Vec2::new(30.0, 20.0); // the block covers x 26..34, y 12..20

    // A light to the right: surfaces painted as facing right brighten, those facing left darken.
    let side = Light::point(Vec2::new(50.0, 14.0), 60.0).shadow(Shadow::None);
    let lit_flat = shot(&mut h, |f| {
        f.light(side);
        f.sprite(flat, at);
    });
    let lit_painted = shot(&mut h, |f| {
        f.light(side);
        f.sprite(painted, at);
    });
    let (facing, away) = ((32, 13), (27, 13));
    let b = |img: &Image, p: (u32, u32)| brightness(px(img, p.0, p.1));
    assert!(b(&lit_painted, facing) > b(&lit_flat, facing) + 40, "facing the light: {} vs flat {}", b(&lit_painted, facing), b(&lit_flat, facing));
    assert!(b(&lit_painted, away) + 40 < b(&lit_flat, away), "facing away: {} vs flat {}", b(&lit_painted, away), b(&lit_flat, away));
    // Rows without paint on the normal layer are flat, exactly like the sprite without the layer.
    assert_eq!(px(&lit_painted, 30, 18), px(&lit_flat, 30, 18));

    // Mirrored, the left-facing texels are on the right and must now face right.
    let mirrored = shot(&mut h, |f| {
        f.light(side);
        f.sprite(painted, at).flip_x(true);
    });
    assert_eq!(px(&mirrored, 32, 13), px(&lit_painted, 32, 13));
    assert_eq!(px(&mirrored, 27, 13), px(&lit_painted, 27, 13));

    // Green means up: a light above brightens the rows painted (128, 255, 128).
    let above = Light::point(Vec2::new(30.0, 0.0), 60.0).shadow(Shadow::None);
    let up_flat = shot(&mut h, |f| {
        f.light(above);
        f.sprite(flat, at);
    });
    let up_painted = shot(&mut h, |f| {
        f.light(above);
        f.sprite(painted, at);
    });
    assert!(b(&up_painted, (30, 16)) > b(&up_flat, (30, 16)) + 40, "facing up: {} vs flat {}", b(&up_painted, (30, 16)), b(&up_flat, (30, 16)));
}

#[test]
fn an_emissive_layer_glows_in_darkness() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.0, 0.0, 0.0);
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let at = Vec2::new(30.0, 20.0);

    let img = shot(&mut h, |f| {
        f.sprite(sheet.frames[0], at);
    });
    assert_eq!(px(&img, 27, 18), GREY, "full strength shows the sprite's own colour");
    assert_eq!(px(&img, 28, 18), GREY);
    let half = brightness(px(&img, 31, 18));
    assert!(half > 150 && half < brightness(GREY) - 60, "half strength glows less: {half}");
    assert_eq!(px(&img, 29, 18), [0, 0, 0], "pixels without emissive paint stay dark");
    assert_eq!(px(&img, 30, 14), [0, 0, 0]);

    let img = shot(&mut h, |f| {
        f.sprite(sheet.frames[1], at);
    });
    assert_eq!(px(&img, 27, 18), [0, 0, 0], "the frame without the layer does not glow");
}

#[test]
fn an_occluder_layer_casts_a_shadow() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    let wall = h.renderer.sprite_from_rgba(64, 36, &[255; 64 * 36 * 4], (0, 0));
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let at = Vec2::new(30.0, 20.0); // the occluder row is y 19, x 26..34

    let mut below = [0; 2];
    for (i, frame) in sheet.frames.iter().enumerate() {
        let img = shot(&mut h, |f| {
            f.light(Light::point(Vec2::new(30.0, 6.0), 60.0).shadow(Shadow::Hard));
            f.sprite(wall, Vec2::ZERO).layer(1);
            f.sprite(*frame, at).layer(5);
        });
        below[i] = brightness(px(&img, 30, 26));
    }
    assert!(below[0] * 3 < below[1], "under the occluder row: {} with the layer, {} without", below[0], below[1]);
}

// ---- Step 2: slices ------------------------------------------------------------------------

#[test]
fn slices_set_the_pivot_and_the_boxes() {
    let mut h = Headless::new(small(), 1).unwrap();
    // The `pivot` slice (canvas 8,12) wins over the argument.
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let hit = Rect { x: 2, y: -7, w: 5, h: 4 };
    let hurt = Rect { x: -3, y: -8, w: 6, h: 8 };
    assert_eq!(sheet.hitbox(0), Some(hit));
    assert_eq!(sheet.hurtbox(0), Some(hurt));
    assert_eq!(sheet.hitbox(1), Some(hit), "a slice with one key covers every frame");
    assert_eq!(sheet.hitbox(2), None);
    assert_eq!(hit.flipped_x(), Rect { x: -7, y: -7, w: 5, h: 4 });
    assert_eq!(hurt.at(Vec2::new(30.0, 20.0)), (Vec2::new(27.0, 12.0), Vec2::new(33.0, 20.0)));

    // Drawn at (30, 20), the block (canvas 4..12) lands on 26..34 x 12..20 although the frame was trimmed.
    let img = shot(&mut h, |f| {
        f.sprite(sheet.frames[0], Vec2::new(30.0, 20.0));
    });
    assert_eq!(px(&img, 26, 12), GREY);
    assert_eq!(px(&img, 33, 19), GREY);
    for (x, y) in [(25, 12), (34, 19), (26, 11), (30, 20)] {
        assert_eq!(px(&img, x, y), [0, 0, 0], "pixel {x},{y} is outside the block");
    }
    // The hurtbox, placed at the same position, covers exactly the block's middle six columns.
    let (min, max) = hurt.at(Vec2::new(30.0, 20.0));
    assert_eq!(px(&img, min.x as u32, min.y as u32), GREY);
    assert_eq!(px(&img, max.x as u32 - 1, max.y as u32 - 1), GREY);

    // A file without slices keeps the caller's pivot and has no boxes.
    let blob = load_aseprite(&mut h.renderer, "tests/assets/blob.aseprite", Pivot::TopLeft).unwrap();
    assert!(blob.slices.is_empty() && blob.panels.is_empty());
    assert_eq!(blob.hitbox(0), None);
}

// ---- Step 3: hot reload --------------------------------------------------------------------

#[test]
fn a_changed_png_reloads_under_the_same_sprite_id() {
    let dir = scratch("reload_png");
    let path = dir.join("dot.png");
    solid_png(&path, 4, 4, [255, 0, 0]);

    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let sprite = assets.load_png(&mut h.renderer, &path, Pivot::TopLeft).unwrap();
    let id = sprite.0;
    let draw = |h: &mut Headless| {
        shot(h, |f| {
            f.sprite(sprite, Vec2::new(10.0, 5.0));
        })
    };
    assert_eq!(px(&draw(&mut h), 10, 5), [255, 0, 0]);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "nothing changed yet");

    // A bigger image no longer fits the old atlas rectangle; the id must survive the move.
    solid_png(&path, 9, 6, [0, 0, 255]);
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(sprite.0, id);
    assert_eq!(h.renderer.atlas.size(sprite), (9, 6));
    let img = draw(&mut h);
    assert_eq!(px(&img, 10, 5), [0, 0, 255]);
    assert_eq!(px(&img, 18, 10), [0, 0, 255]);
    assert_eq!(px(&img, 19, 10), [0, 0, 0]);

    // A broken save keeps the last good version and reports why.
    std::fs::write(&path, b"this is not a png").unwrap();
    touch(&path, 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    let errors = assets.take_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("keeping the old version") && errors[0].contains("dot.png"), "{errors:?}");
    assert_eq!(px(&draw(&mut h), 10, 5), [0, 0, 255]);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0, "the broken file is not retried until it changes again");

    // A smaller image reuses the rectangle in place.
    solid_png(&path, 2, 2, [0, 255, 0]);
    touch(&path, 6);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let img = draw(&mut h);
    assert_eq!(px(&img, 11, 6), [0, 255, 0]);
    assert_eq!(px(&img, 12, 6), [0, 0, 0]);
}

#[test]
fn a_changed_aseprite_file_reloads_frames_and_metadata() {
    let dir = scratch("reload_ase");
    let path = dir.join("sheet.aseprite");
    std::fs::copy("tests/assets/blob.aseprite", &path).unwrap();

    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let id = assets.load_sheet(&mut h.renderer, "hero", &path, Pivot::TopLeft).unwrap();
    let frames = assets.sheet(id).frames.clone();
    assert_eq!(h.renderer.atlas.size(frames[0]), (8, 6));
    assert_eq!(assets.sheet(id).tags.len(), 1);
    let count = h.renderer.atlas.count();

    // Save different art over it: other sizes, other durations, slices, data layers.
    std::fs::copy(ART, &path).unwrap();
    touch(&path, 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    let sheet = assets.sheet(id);
    assert_eq!(sheet.frames, frames, "sprite ids are stable across a reload");
    assert_eq!(h.renderer.atlas.count(), count, "the old rectangles were given back, not leaked");
    assert_eq!(h.renderer.atlas.size(frames[0]), (8, 8));
    assert_eq!(sheet.durations_ms, vec![100, 100]);
    assert!(sheet.tags.is_empty());
    assert_eq!(sheet.hitbox(0), Some(Rect { x: 2, y: -7, w: 5, h: 4 }));
    let img = shot(&mut h, |f| {
        f.sprite(frames[0], Vec2::new(30.0, 20.0));
    });
    assert_eq!(px(&img, 26, 12), [128, 128, 128], "an id recorded before the reload shows the new art");

    // And back again.
    std::fs::copy("tests/assets/blob.aseprite", &path).unwrap();
    touch(&path, 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(assets.sheet(id).frames, frames);
    assert_eq!(h.renderer.atlas.size(frames[1]), (10, 4));
    assert!(!h.renderer.atlas.has_aux(frames[0]));
    let img = shot(&mut h, |f| {
        f.sprite(frames[0], Vec2::new(20.0, 10.0));
    });
    assert_eq!(px(&img, 26, 18), [0xff, 0xff, 0xff]); // the blob's eye, as in the loading test
}

#[test]
fn a_changed_tiled_map_reloads_tiles_layers_and_collision() {
    let dir = scratch("reload_tiled");
    for name in ["level.tmj", "tiles.tsj", "tiles.png"] {
        std::fs::copy(Path::new("assets").join(name), dir.join(name)).unwrap();
    }
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let index = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("level.tmj"), Vec2::ZERO, 10).unwrap();
    let brick = h.world.tilemaps[index].cell(1, 0, 0);
    assert_eq!(px(&shot(&mut h, |_| {}), 0, 0), [0x6d, 0x7a, 0x99]);
    assert!(h.world.tilemaps[index].solid_at(0, 0));

    // Repaint the tileset image: every tile keeps its sprite id and shows the new pixels.
    solid_png(&dir.join("tiles.png"), 32, 16, [10, 200, 30]);
    touch(&dir.join("tiles.png"), 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(h.world.tilemaps.len(), 1, "the map is replaced in place");
    assert_eq!(h.world.tilemaps[index].cell(1, 0, 0), brick);
    assert_eq!(px(&shot(&mut h, |_| {}), 0, 0), [10, 200, 30]);

    // Edit the map: remove the top-left tile of the ground layer.
    let text = std::fs::read_to_string(dir.join("level.tmj")).unwrap();
    let mut map: serde_json::Value = serde_json::from_str(&text).unwrap();
    map["layers"][1]["data"][0] = 0.into();
    std::fs::write(dir.join("level.tmj"), map.to_string()).unwrap();
    touch(&dir.join("level.tmj"), 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(h.world.tilemaps[index].cell(1, 0, 0), 0);
    assert!(!h.world.tilemaps[index].solid_at(0, 0));
    assert!(h.world.tilemaps[index].solid_at(1, 0));

    // Edit the tileset: nothing is solid any more.
    let text = std::fs::read_to_string(dir.join("tiles.tsj")).unwrap();
    let mut set: serde_json::Value = serde_json::from_str(&text).unwrap();
    set.as_object_mut().unwrap().remove("tiles");
    std::fs::write(dir.join("tiles.tsj"), set.to_string()).unwrap();
    touch(&dir.join("tiles.tsj"), 6);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert!(!h.world.tilemaps[index].solid_at(1, 0));

    // A map that no longer parses keeps the last good one.
    std::fs::write(dir.join("level.tmj"), "{ not json").unwrap();
    touch(&dir.join("level.tmj"), 8);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 0);
    assert_eq!(assets.take_errors().len(), 1);
    assert_eq!(px(&shot(&mut h, |_| {}), 8, 0), [10, 200, 30]);
}

/// A game that shows one watched PNG, to check that the engine itself polls for changes.
#[derive(Clone)]
struct Watcher {
    sprite: Sprite,
}

fn watcher_png() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("reload_engine").join("dot.png")
}

impl Watcher {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = true;
        Watcher { sprite: ctx.assets.load_png(ctx.gfx, watcher_png(), Pivot::TopLeft).unwrap() }
    }
}

impl Game for Watcher {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.sprite, Vec2::new(10.0, 5.0));
    }
}

#[test]
fn the_engine_reloads_art_while_the_game_runs() {
    scratch("reload_engine");
    solid_png(&watcher_png(), 4, 4, [255, 0, 0]);
    let mut cfg = Config::new("watcher");
    cfg.gfx = small();
    let mut game = HeadlessGame::new(&cfg, 1, Watcher::init).unwrap();
    game.step();
    assert_eq!(px(&game.engine.renderer.read_final(), 10, 5), [255, 0, 0]);

    solid_png(&watcher_png(), 4, 4, [0, 0, 255]);
    touch(&watcher_png(), 2);
    for _ in 0..31 {
        game.step(); // files are checked every 30 ticks
    }
    assert_eq!(px(&game.engine.renderer.read_final(), 10, 5), [0, 0, 255]);
}

// ---- Step 4: unloading and a full atlas ----------------------------------------------------

/// One 64x64 page: room for the built-in sprites and a few dozen small ones.
fn tiny_atlas() -> GfxConfig {
    GfxConfig { atlas_page_size: 64, atlas_pages: 1, ..small() }
}

/// Adds 8x8 sprites until the atlas refuses one.
fn fill(h: &mut Headless) -> Vec<Sprite> {
    let mut all = Vec::new();
    while let Ok(s) = h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)) {
        all.push(s);
        assert!(all.len() < 1000, "a 64x64 page cannot hold this many sprites");
    }
    all
}

#[test]
fn a_full_atlas_is_an_error_and_freed_space_is_reused() {
    let mut h = Headless::new(tiny_atlas(), 1).unwrap();
    let filler = fill(&mut h);
    assert!(filler.len() >= 8, "only {} sprites fitted", filler.len());
    let err = h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).unwrap_err();
    assert!(err.contains("atlas is full"), "{err}");
    assert_eq!(h.renderer.sprite_from_rgba(8, 8, &[255; 8 * 8 * 4], (0, 0)), Sprite::MISSING);

    // Every loader reports it instead of handing back the placeholder.
    let count = h.renderer.atlas.count();
    assert!(load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap_err().contains("atlas is full"));
    assert!(load_png(&mut h.renderer, "assets/tiles.png", Pivot::TopLeft).unwrap_err().contains("atlas is full"));
    assert!(load_tiled(&mut h.renderer, &mut h.world, "assets/level.tmj", Vec2::ZERO, 10).unwrap_err().contains("atlas is full"));
    assert!(h.world.tilemaps.is_empty());

    // With room for exactly one more sprite, a two-frame sheet and an eight-tile set still fail,
    // and must give back the part they took.
    let last = *filler.last().unwrap();
    assert!(h.renderer.free_sprite(last));
    assert!(!h.renderer.free_sprite(last), "freeing twice is refused");
    assert!(load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).is_err());
    assert!(load_tiled(&mut h.renderer, &mut h.world, "assets/level.tmj", Vec2::ZERO, 10).is_err());
    assert_eq!(h.renderer.atlas.count(), count - 1);

    // The freed id and its space come back, any number of times.
    for _ in 0..200 {
        let s = h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).unwrap();
        assert_eq!(s, last);
        assert!(h.renderer.add_sprite(8, 8, &[255; 8 * 8 * 4], None, (0, 0)).is_err());
        assert!(h.renderer.free_sprite(s));
    }

    // Freeing neighbours joins their space: four 8x8 slots take one 32x8 sprite.
    let n = filler.len();
    for s in &filler[n - 5..n - 1] {
        assert!(h.renderer.free_sprite(*s));
    }
    h.renderer.add_sprite(32, 8, &[255; 32 * 8 * 4], None, (0, 0)).unwrap();

    // Built-in sprites cannot be freed.
    assert!(!h.renderer.free_sprite(Sprite::WHITE));
    assert!(!h.renderer.free_sprite(Sprite::MISSING));
}

fn solid(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect()
}

#[test]
fn the_atlas_grows_a_page_at_a_time_and_every_page_still_draws() {
    let cfg = GfxConfig { atlas_page_size: 64, atlas_pages: 3, ..small() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.set_layer(1, LayerCfg { paint: 1, ..Default::default() });
    let (red, green, blue) = ([220, 30, 30], [30, 200, 60], [40, 60, 230]);
    let flat = |w: u32, hgt: u32| -> Vec<u8> { (0..w * hgt).flat_map(|_| [128, 128, 0, 0]).collect() };
    // A 1x1 sprite fits beside the built-in white pixel on the first page. Its lighting data
    // creates the aux atlas while there is one page; growing must carry that along too.
    let dot = h.renderer.add_sprite(1, 1, &solid(1, 1, red), Some(&flat(1, 1)), (0, 0)).unwrap();
    let img = shot(&mut h, |f| {
        f.sprite(dot, Vec2::ZERO);
    });
    assert_eq!(px(&img, 0, 0), red);

    // The frame built its bind groups for one page. A 64x48 sprite needs a page of its own;
    // that a third one does not fit shows the first page holds neither.
    let second = h.renderer.add_sprite(64, 48, &solid(64, 48, green), None, (0, 0)).unwrap();
    let third = h.renderer.add_sprite(64, 48, &solid(64, 48, blue), Some(&flat(64, 48)), (0, 0)).unwrap();
    let err = h.renderer.add_sprite(64, 48, &solid(64, 48, blue), None, (0, 0)).unwrap_err();
    assert!(err.contains("atlas is full") && err.contains("atlas_pages (now 3)"), "{err}");

    h.renderer.paint(1, Paint::sprite(third, Vec2::new(8.0, 0.0)));
    let img = shot(&mut h, |f| {
        f.sprite(Sprite::WHITE, Vec2::ZERO).scale(64.0, 36.0).layer(1);
        f.sprite(dot, Vec2::ZERO).layer(3);
        f.sprite(second, Vec2::new(16.0, 0.0)).layer(3);
        f.sprite(third, Vec2::new(-56.0, 12.0)).layer(3);
    });
    assert_eq!(px(&img, 0, 0), red, "page 1");
    assert_eq!(px(&img, 4, 4), [255; 3], "page 1, the built-in white pixel");
    assert_eq!(px(&img, 30, 20), green, "page 2");
    assert_eq!(px(&img, 2, 30), blue, "page 3");
    assert_eq!(px(&img, 12, 4), blue, "a paint stamp from page 3");
}

#[test]
fn sheets_and_sprites_can_be_unloaded() {
    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let count = h.renderer.atlas.count();

    let id = assets.load_sheet(&mut h.renderer, "blob", "tests/assets/blob.aseprite", Pivot::TopLeft).unwrap();
    let mut frames = assets.sheet(id).frames.clone();
    assert_eq!(h.renderer.atlas.count(), count + 2);
    assets.unload_sheet(&mut h.renderer, id);
    assert_eq!(h.renderer.atlas.count(), count);
    assert_eq!(assets.find("blob"), None);
    assert!(assets.sheet(id).frames.is_empty());
    assets.unload_sheet(&mut h.renderer, id); // a second time does nothing

    // A freed sprite that is still drawn shows the placeholder.
    let img = shot(&mut h, |f| {
        f.sprite(frames[0], Vec2::new(10.0, 5.0));
    });
    assert_eq!(px(&img, 10, 5), [255, 0, 255]);

    // The next sheet takes over the slot and the sprite ids.
    let again = assets.load_sheet(&mut h.renderer, "other", ART, Pivot::TopLeft).unwrap();
    assert_eq!(again, id);
    let mut reused = assets.sheet(again).frames.clone();
    frames.sort_by_key(|s| s.0);
    reused.sort_by_key(|s| s.0);
    assert_eq!(reused, frames);

    // Loading a name again replaces the sheet and frees what it replaces.
    assets.load_sheet(&mut h.renderer, "other", "tests/assets/blob.aseprite", Pivot::TopLeft).unwrap();
    assert_eq!(h.renderer.atlas.count(), count + 2);

    // Sheets and sprites held by value.
    let sheet = load_aseprite(&mut h.renderer, ART, Pivot::TopLeft).unwrap();
    let png = assets.load_png(&mut h.renderer, "assets/tiles.png", Pivot::TopLeft).unwrap();
    assert_eq!(h.renderer.atlas.count(), count + 5);
    sheet.unload(&mut h.renderer);
    assets.unload_sprite(&mut h.renderer, png);
    assert_eq!(h.renderer.atlas.count(), count + 2);
}

#[test]
fn a_tile_with_the_emissive_property_glows() {
    let dir = scratch("emissive_tile");
    for name in ["level.tmj", "tiles.tsj", "tiles.png"] {
        std::fs::copy(Path::new("assets").join(name), dir.join(name)).unwrap();
    }
    // The top-left tile of the level is tile 2 of the tileset. Give it a glow of one half.
    let set_glow = |glow: Option<f64>, seconds: u64| {
        let text = std::fs::read_to_string(dir.join("tiles.tsj")).unwrap();
        let mut set: serde_json::Value = serde_json::from_str(&text).unwrap();
        let tile = set["tiles"].as_array_mut().unwrap().iter_mut().find(|t| t["id"] == 2).unwrap();
        let props = tile["properties"].as_array_mut().unwrap();
        props.retain(|p| p["name"] != "emissive");
        if let Some(value) = glow {
            props.push(serde_json::json!({ "name": "emissive", "type": "float", "value": value }));
        }
        std::fs::write(dir.join("tiles.tsj"), set.to_string()).unwrap();
        touch(&dir.join("tiles.tsj"), seconds);
    };
    set_glow(Some(0.5), 0);

    let mut h = Headless::new(small(), 1).unwrap();
    let mut assets = Assets::default();
    let index = assets.load_tiled(&mut h.renderer, &mut h.world, dir.join("level.tmj"), Vec2::ZERO, 10).unwrap();
    // The material view: red is the glow, green the occluder flag (the tile is solid), blue the lit amount.
    let material = |h: &mut Headless| {
        shot(h, |_| {});
        px(&h.renderer.read_buffer(BufferView::Material), 0, 0)
    };
    let m = material(&mut h);
    assert!(m[0].abs_diff(128) <= 1 && m[1] == 255, "{m:?}");
    // Tiles without the property do not glow: the background behind the open part of the level.
    assert_eq!(px(&h.renderer.read_buffer(BufferView::Material), 20, 20)[0], 0);
    assert!(h.world.tilemaps[index].solid_at(0, 0));

    // The property follows a reload: brighter, then gone.
    set_glow(Some(1.0), 2);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(material(&mut h)[0], 255);
    set_glow(None, 4);
    assert_eq!(assets.reload_changed(&mut h.renderer, &mut h.world), 1);
    assert_eq!(material(&mut h)[0], 0);
}

#[test]
fn a_map_or_tileset_with_impossible_sizes_is_an_error_not_a_crash() {
    let mut h = Headless::new(small(), 1).unwrap();
    let most = h.renderer.gpu.device.limits().max_texture_dimension_2d as u64;
    let dir = scratch("impossible_sizes");
    std::fs::copy("assets/tiles.png", dir.join("tiles.png")).unwrap();
    let mut map = |width: u64, firstgid: u64, set: serde_json::Value| {
        let layer = serde_json::json!({ "type": "tilelayer", "name": "ground", "data": vec![0; width as usize] });
        let mut tileset = set;
        tileset["firstgid"] = firstgid.into();
        let map = serde_json::json!({ "width": width, "height": 1, "tilewidth": 8, "tileheight": 8, "tilesets": [tileset], "layers": [layer] });
        std::fs::write(dir.join("map.tmj"), map.to_string()).unwrap();
        load_tiled(&mut h.renderer, &mut h.world, dir.join("map.tmj"), Vec2::ZERO, 10)
    };
    let set = |count: u64, margin: u64| serde_json::json!({ "image": "tiles.png", "imagewidth": 32, "imageheight": 16, "tilewidth": 8, "tileheight": 8, "tilecount": count, "columns": 4, "margin": margin, "spacing": 0 });
    assert!(map(4, 1, set(8, 0)).is_ok(), "the tileset itself is fine");
    let err = map(4, 1, set(4_000_000_000, 0)).unwrap_err();
    assert!(err.contains("tilecount"), "{err}");
    assert!(map(4, 1, set(8, 1 << 31)).unwrap_err().contains("smaller than one tile"));
    assert!(map(4, u32::MAX as u64 - 2, set(8, 0)).unwrap_err().contains("firstgid"));
    // A layer is kept in chunks (SPEC 8.8): wider than the GPU's largest
    // texture loads, and only a side past 65,535 tiles is refused.
    assert!(map(most + 1, 1, set(8, 0)).is_ok(), "wider than the GPU's largest texture");
    let err = map(65_536, 1, set(8, 0)).unwrap_err();
    assert!(err.contains("65536x1") && err.contains("65535"), "{err}");
    assert!(map(65_535, 1, set(8, 0)).is_ok());
}
