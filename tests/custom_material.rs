//! Custom materials (SPEC.md section 10.3): a WGSL function,
//! `fn material(in: MaterialIn) -> MaterialOut`, that takes the place of the body of the
//! sprite fragment shader, or of the tile shader's for a tile layer that names it.

use voidlith::gfx::frame::SpriteBuilder;
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::custom_material::{MAX_MATERIALS, MaterialId};
use voidlith::tiled::load_tiled;
use std::path::PathBuf;

const W: u32 = 64;
const H: u32 = 32;

fn renderer() -> Headless {
    scaled(1)
}

/// The window is `scale` times the picture, for pictures to look at.
fn scaled(scale: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, scale).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

/// A sprite with some shape to it: a ring of two colours round a clear middle.
fn ring(h: &mut Headless) -> Sprite {
    let mut px = vec![0u8; 8 * 8 * 4];
    for y in 0..8i32 {
        for x in 0..8i32 {
            let d = (x * 2 - 7).abs().max((y * 2 - 7).abs());
            if d >= 3 {
                let c = if x < 4 { [200, 80, 60, 255] } else { [60, 120, 200, 255] };
                px[((y * 8 + x) * 4) as usize..][..4].copy_from_slice(&c);
            }
        }
    }
    h.renderer.add_sprite(8, 8, &px, None, (0, 0)).unwrap()
}

fn at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn shot(h: &mut Headless, draw: impl FnOnce(&mut Frame)) -> (u32, u32, Vec<u8>) {
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    draw(&mut f);
    h.render();
    h.renderer.read_final()
}

const STANDARD: &str = "fn material(in: MaterialIn) -> MaterialOut { return standard(in); }";

/// The material that changes nothing draws what the engine draws, pixel for pixel, with
/// every effect a sprite can have on it, so a material is given what the engine would draw.
#[test]
fn the_standard_material_draws_the_same_picture_as_none() {
    let mut h = renderer();
    let id = h.renderer.material_wgsl("standard.wgsl", STANDARD).unwrap();
    let s = ring(&mut h);
    let draw = |f: &mut Frame, m: Option<MaterialId>| {
        fn with_m(b: SpriteBuilder<'_>, m: Option<MaterialId>) -> SpriteBuilder<'_> {
            match m {
                Some(m) => b.material(m),
                None => b,
            }
        }
        with_m(f.sprite(s, Vec2::new(4.0, 4.0)).layer(2), m);
        with_m(f.sprite(s, Vec2::new(16.0, 4.0)).layer(2).flip_x(true).tint(Color::rgb8(255, 200, 100)), m);
        with_m(f.sprite(s, Vec2::new(28.0, 4.0)).layer(2).outline(Color::WHITE), m);
        with_m(f.sprite(s, Vec2::new(40.0, 4.0)).layer(2).flash(Color::WHITE, 0.5), m);
        with_m(f.sprite(s, Vec2::new(52.0, 4.0)).layer(2).opacity(0.5), m);
        with_m(f.sprite(s, Vec2::new(4.0, 18.0)).layer(2).emissive(1.0), m);
        with_m(f.sprite(s, Vec2::new(18.0, 18.0)).layer(2).rotate(0.6), m);
        with_m(f.sprite(s, Vec2::new(30.0, 18.0)).layer(2).unlit().casts_shadow(), m);
    };
    for lighting in [false, true] {
        h.renderer.settings.lighting = lighting;
        h.renderer.settings.ambient = Color::linear(0.3, 0.3, 0.3);
        let light = |f: &mut Frame| f.light(Light::point(Vec2::new(32.0, 10.0), 40.0));
        let plain = shot(&mut h, |f| {
            light(f);
            draw(f, None)
        });
        let with = shot(&mut h, |f| {
            light(f);
            draw(f, Some(id))
        });
        assert_eq!(h.renderer.material_sprite_count(), 8);
        assert!(plain.2 == with.2, "lighting {lighting}: the standard material changed the picture");
    }
}

const PULSE: &str = "
// Brightens and darkens the sprite with the game time.
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = in.color * (0.5 + 0.5 * sin(in.time * 3.0));
    return out;
}
";

#[test]
fn a_material_that_changes_with_time_draws_two_frames_that_differ() {
    let mut h = renderer();
    let pulse = h.renderer.material_wgsl("pulse.wgsl", PULSE).unwrap();
    let s = solid(&mut h, 16, 16, [200, 200, 200]);
    let mut frame_at = |tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let img = shot(&mut h, |f| {
            f.sprite(s, Vec2::new(24.0, 8.0)).layer(2).material(pulse);
        });
        at(&img, 32, 16)
    };
    let (a, b) = (frame_at(0), frame_at(30));
    // sin(0) = 0 gives half the colour; half a second on, sin(1.5) is near 1.
    assert!(b[0] > a[0] + 30, "the material follows the time: {a:?} then {b:?}");
}

/// Two materials that tilt the sprite's surface towards a light on its left and away from
/// it: the first is lit more brightly than the second.
#[test]
fn a_materials_normal_changes_how_a_light_falls_on_it() {
    let mut h = renderer();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.05, 0.05, 0.05);
    let facing = |x: f32| format!("fn material(in: MaterialIn) -> MaterialOut {{ var out = standard(in); out.normal = vec2f({x}, 0.5); return out; }}");
    let towards = h.renderer.material_wgsl("towards.wgsl", &facing(0.0)).unwrap();
    let away = h.renderer.material_wgsl("away.wgsl", &facing(1.0)).unwrap();
    let s = solid(&mut h, 12, 12, [200, 200, 200]);
    let mut lit = |m: MaterialId| {
        let img = shot(&mut h, |f| {
            f.light(Light::point(Vec2::new(10.0, 16.0), 60.0));
            f.sprite(s, Vec2::new(30.0, 10.0)).layer(2).material(m);
        });
        at(&img, 36, 16)[0]
    };
    let (t, a) = (lit(towards), lit(away));
    assert!(t > a + 20, "facing the light {t}, facing away {a}");
}

/// Water over a tile layer: waves of colour that travel with time, and a surface tilted by
/// their slope, so a light glints on it. The pictures are under target/shots/72d/.
const WATER: &str = "
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    let p = in.world;
    // Swell: slow bands of light and dark that roll along.
    let swell = sin(p.x * 0.2 + p.y * 0.45 + in.time * 1.5);
    // Glints: short horizontal streaks on every third row, drifting with the swell.
    let row = f32(i32(p.y) % 3 == 0);
    let glint = row * step(0.93, sin(p.x * 0.45 - in.time * 2.5 + sin(p.y * 1.3) * 3.0));
    out.albedo = mix(in.color * (0.85 + 0.15 * swell), vec3f(0.7, 0.88, 1.0), glint * 0.8);
    // The swell tilts the surface sideways, so a light catches one side of each band.
    out.normal = vec2f(0.5 + 0.35 * cos(p.x * 0.2 + p.y * 0.45 + in.time * 1.5), 0.5);
    out.emissive = glint * 0.2;
    return out;
}
";

#[test]
fn a_water_material_over_a_tile_layer() {
    let mut h = scaled(6);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.35, 0.4, 0.5);
    let water = h.renderer.material_wgsl("water.wgsl", WATER).unwrap();
    let tile = solid(&mut h, 8, 8, [40, 90, 150]);
    let rock = solid(&mut h, 8, 8, [110, 100, 90]);
    let (w, rows) = (10usize, 6usize);
    let mut sea = vec![0u32; w * rows];
    let mut stone = vec![0u32; w * rows];
    for y in 0..rows {
        for x in 0..w {
            if y >= 2 && !(3..=4).contains(&x) {
                sea[y * w + x] = encode_cell(Some(tile), 0, false);
            }
            if (3..=4).contains(&x) && y >= 3 {
                stone[y * w + x] = encode_cell(Some(rock), 0, true);
            }
        }
    }
    let layers = vec![
        LayerDesc { name: "sea".into(), layer: 4, cells: sea.clone(), material: Some(water), ..Default::default() },
        LayerDesc { name: "rock".into(), layer: 5, cells: stone, ..Default::default() },
    ];
    let map = h.world.add_tilemap(Vec2::new(-8.0, -8.0), (w as u32, rows as u32), (8, 8), layers, Vec::new());
    let dir = PathBuf::from("target/shots/72d");
    std::fs::create_dir_all(&dir).unwrap();
    let frame_at = |h: &mut Headless, tick: u64, name: &str| {
        h.renderer.set_time(tick, 0.0, 60.0);
        let img = shot(h, |f| {
            f.light(Light::point(Vec2::new(40.0, 4.0), 48.0).intensity(1.5));
        });
        h.save_output(dir.join(name)).unwrap();
        img
    };
    let a = frame_at(&mut h, 0, "water_0.png");
    let b = frame_at(&mut h, 20, "water_20.png");
    let _ = frame_at(&mut h, 40, "water_40.png");
    // The sea's pixels move with time; the rock's, drawn plainly, do not.
    let sea_px = |img: &(u32, u32, Vec<u8>)| (0..W).map(|x| at(img, x, 24)).collect::<Vec<_>>();
    assert_ne!(sea_px(&a), sea_px(&b), "the water moves");
    assert_eq!(at(&a, 30, 26), at(&b, 30, 26), "the rock does not");
    // Without its material the layer is drawn plainly, in the tile's one colour.
    h.world.tilemaps[map].layers[0].material = None;
    let plain = frame_at(&mut h, 0, "plain.png");
    assert_ne!(sea_px(&plain), sea_px(&a), "the material changed the layer");
}

#[test]
fn a_broken_material_is_refused_with_its_line_and_nothing_crashes() {
    let mut h = renderer();
    let broken = "fn material(in: MaterialIn) -> MaterialOut {\n    return standard(in)\n}\n";
    let err = h.renderer.material_wgsl("broken.wgsl", broken).unwrap_err();
    assert!(err.starts_with("material refused: broken.wgsl:"), "{err}");
    assert!(err.contains("broken.wgsl:3:"), "names the line the compiler gives: {err}");
    let err = h.renderer.material_wgsl("nameless.wgsl", "fn shade_it() {}").unwrap_err();
    assert!(err.contains("fn material(in: MaterialIn) -> MaterialOut"), "a material with no `material` says what is missing: {err}");
    let err = h.renderer.material("no/such/file.wgsl").unwrap_err();
    assert!(err.contains("no/such/file.wgsl"), "{err}");
    assert_eq!(h.renderer.material_count(), 0);
    assert_eq!(h.renderer.shader_errors().len(), 3, "each refusal is kept for the screen");
    // The game goes on: a frame draws as before.
    let s = solid(&mut h, 8, 8, [200, 50, 50]);
    let img = shot(&mut h, |f| {
        f.sprite(s, Vec2::new(28.0, 12.0)).layer(2);
    });
    assert_eq!(at(&img, 30, 14), [200, 50, 50]);
    // At most MAX_MATERIALS.
    for i in 0..MAX_MATERIALS {
        h.renderer.material_wgsl(&format!("m{i}"), STANDARD).unwrap();
    }
    let err = h.renderer.material_wgsl("one_more", STANDARD).unwrap_err();
    assert!(err.contains("all 16 materials are in use"), "{err}");
}

/// A file is compiled once: asking for it again returns the same material.
#[test]
fn a_material_file_is_loaded_once_and_named_by_a_tiled_layer() {
    let dir = PathBuf::from("target/test_custom_material");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("red.wgsl"), "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(1.0, 0.0, 0.0); return out; }").unwrap();
    save_png(dir.join("t.png"), 8, 8, &[[40u8, 90, 150, 255]; 64].concat()).unwrap();
    let set = serde_json::json!({ "firstgid": 1, "image": "t.png", "imagewidth": 8, "imageheight": 8, "tilewidth": 8, "tileheight": 8, "tilecount": 1, "columns": 1 });
    let file = serde_json::json!([{ "name": "material", "type": "file", "value": "red.wgsl" }]);
    let map = serde_json::json!({
        "width": 4, "height": 2, "tilewidth": 8, "tileheight": 8, "tilesets": [set],
        "layers": [
            { "type": "tilelayer", "name": "red", "data": [1, 1, 1, 1, 0, 0, 0, 0], "properties": file },
            { "type": "tilelayer", "name": "plain", "data": [0, 0, 0, 0, 1, 1, 1, 1] },
        ],
    });
    std::fs::write(dir.join("m.tmj"), map.to_string()).unwrap();

    let mut h = renderer();
    let first = h.renderer.material(dir.join("red.wgsl")).unwrap();
    let index = load_tiled(&mut h.renderer, &mut h.world, dir.join("m.tmj"), Vec2::ZERO, 3).unwrap();
    assert_eq!(h.world.tilemaps[index].layers[0].material, Some(first), "the layer's material is the file's, compiled once");
    assert_eq!(h.world.tilemaps[index].layers[1].material, None);
    assert_eq!(h.renderer.material_count(), 1);
    let img = {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        h.render();
        h.renderer.read_final()
    };
    assert_eq!(at(&img, 4, 4), [255, 0, 0], "the top row is drawn by the material");
    assert_eq!(at(&img, 4, 12), [40, 90, 150], "the bottom row plainly");

    // A layer whose material is refused loads and is drawn plainly.
    std::fs::write(dir.join("bad.wgsl"), "fn material(").unwrap();
    let bad = map.to_string().replace("red.wgsl", "bad.wgsl");
    std::fs::write(dir.join("bad.tmj"), bad).unwrap();
    let index = load_tiled(&mut h.renderer, &mut h.world, dir.join("bad.tmj"), Vec2::ZERO, 3).unwrap();
    assert_eq!(h.world.tilemaps[index].layers[0].material, None);
    assert!(h.renderer.shader_errors().iter().any(|e| e.contains("bad.wgsl")));
}

/// Past `max_material_sprites` a sprite is drawn without its material and counted.
#[test]
fn past_the_capacity_a_sprite_is_drawn_without_its_material_and_counted() {
    let cfg = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 64, max_material_sprites: 1, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let red = h.renderer.material_wgsl("red", "fn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = vec3f(1.0, 0.0, 0.0); return out; }").unwrap();
    let s = solid(&mut h, 8, 8, [0, 200, 0]);
    let img = shot(&mut h, |f| {
        f.sprite(s, Vec2::new(8.0, 8.0)).layer(2).material(red);
        f.sprite(s, Vec2::new(32.0, 8.0)).layer(2).material(red).material(red);
    });
    assert_eq!(at(&img, 10, 10), [255, 0, 0]);
    assert_eq!(at(&img, 34, 10), [0, 200, 0]);
    assert_eq!(h.renderer.dropped(), 1, "counted once, however often it asks");
}

#[test]
fn a_material_may_use_common_names_such_as_tau_and_stir() {
    let mut h = renderer();
    let src = "const TAU: f32 = 6.2831853;\nconst STIR: f32 = 2.0;\nconst STIR_TICKS: f32 = 1.0;\nfn stir(x: f32) -> f32 { return sin(TAU * x) * STIR * STIR_TICKS; }\nfn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.albedo = out.albedo * (0.5 + 0.5 * stir(in.time)); return out; }";
    assert!(h.renderer.material_wgsl("names.wgsl", src).is_ok(), "the engine's own shader code leaves these names free");
}
