//! SDF Cavity AO with directional overhang bias, F3 tuning, and shader hot-reload.
//!

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const W: u32 = 96;
const H: u32 = 64;
const GUARD: u32 = 8;

fn headless() -> Headless {
    let cfg = GfxConfig {
        virtual_size: (W, H),
        guard: GUARD,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.ambient = Color::linear(0.8, 0.8, 0.8);
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn solid_sprite(h: &mut Headless, w: u32, h_px: u32, rgba: [u8; 4]) -> Sprite {
    let px = rgba.repeat((w * h_px) as usize);
    h.renderer.add_sprite(w, h_px, &px, None, (0, 0)).unwrap()
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(rgb: [u8; 3]) -> u32 {
    rgb[0] as u32 + rgb[1] as u32 + rgb[2] as u32
}

#[test]
fn ao_strength_zero_matches_baseline_and_skips_sdf_when_unlit() {
    let defaults = Settings::default();
    assert_eq!(defaults.ao_strength, 0.0);
    assert_eq!(defaults.ao_radius, 8.0);
    assert_eq!(defaults.ao_bias, Vec2::ZERO);

    let mut h = headless();
    h.renderer.settings.gpu_timings = true;
    let wall = solid_sprite(&mut h, W, H, [180, 180, 180, 255]);
    let pillar = solid_sprite(&mut h, 16, 16, [90, 90, 90, 255]);

    let draw = |h: &mut Headless| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(wall, Vec2::ZERO).layer(1);
            f.sprite(pillar, Vec2::new(40.0, 24.0)).layer(10).casts_shadow();
        }
        h.render();
        h.renderer.read_final()
    };

    let baseline = draw(&mut h);
    h.renderer.flush_gpu_times();
    let sdf_ms = h.renderer.gpu_times.passes().iter().find(|p| p.name == "sdf").unwrap().mean_ms;
    assert_eq!(sdf_ms, 0.0, "ao_strength = 0.0 with lighting = false must skip Pass 2 sdf");

    h.renderer.settings.ao_strength = 0.0;
    h.renderer.settings.ao_radius = 12.0;
    h.renderer.settings.ao_bias = Vec2::new(0.0, -4.0);
    let zero_ao = draw(&mut h);
    assert_eq!(zero_ao, baseline, "ao_strength = 0.0 must be bit-identical to baseline");
}

#[test]
fn cavity_ao_darkens_non_occluder_lit_surfaces_with_and_without_lighting() {
    for lighting in [false, true] {
        let mut h = headless();
        h.renderer.settings.lighting = lighting;
        h.renderer.settings.gpu_timings = true;
        let wall = solid_sprite(&mut h, W, H, [200, 200, 200, 255]);
        let pillar = solid_sprite(&mut h, 16, 16, [120, 120, 120, 255]);

        let shot = |h: &mut Headless, ao_strength: f32, ao_radius: f32| {
            h.renderer.settings.ao_strength = ao_strength;
            h.renderer.settings.ao_radius = ao_radius;
            {
                let mut f = h.renderer.begin_frame();
                f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
                f.sprite(wall, Vec2::ZERO).layer(1);
                f.sprite(pillar, Vec2::new(40.0, 24.0)).layer(10).casts_shadow();
            }
            h.render();
            h.renderer.read_final()
        };

        let base = shot(&mut h, 0.0, 10.0);
        h.renderer.gpu_times.reset();
        let ao = shot(&mut h, 0.75, 10.0);
        h.renderer.flush_gpu_times();

        if !lighting && h.renderer.gpu_times.supported() {
            let sdf_ms = h.renderer.gpu_times.passes().iter().find(|p| p.name == "sdf").unwrap().mean_ms;
            assert!(sdf_ms > 0.0, "ao_strength > 0.0 must auto-schedule Pass 2 sdf when lighting = false");
        }

        let base_near = luma(px(&base, 39, 32));
        let ao_near = luma(px(&ao, 39, 32));
        let ao_mid = luma(px(&ao, 35, 32));
        let base_far = luma(px(&base, 10, 32));

        assert!(ao_near + 80 < base_near, "lighting={lighting}: adjacent wall should darken strongly: near={ao_near} base={base_near}");
        assert!(ao_mid > ao_near + 20, "lighting={lighting}: mid-radius should be brighter than adjacent: mid={ao_mid} near={ao_near}");
        assert!(
            ao_mid + 15 < base_far,
            "lighting={lighting}: mid-radius should still be darker than open wall: mid={ao_mid} far={base_far}"
        );
        assert_eq!(px(&ao, 10, 32), px(&base, 10, 32), "lighting={lighting}: open wall well beyond ao_radius stays unchanged");
    }
}

#[test]
fn cavity_ao_leaves_unlit_emissive_and_occluders_untouched() {
    let mut h = headless();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.6, 0.6, 0.6);
    let wall = solid_sprite(&mut h, W, H, [200, 200, 200, 255]);
    let pillar = solid_sprite(&mut h, 12, 24, [150, 150, 150, 255]);
    let unlit_marker = solid_sprite(&mut h, 6, 12, [190, 140, 80, 255]);
    let emissive_rgba = [180u8, 120, 60, 255].repeat(6 * 12);
    let emissive_aux = [128u8, 128, 255, 0].repeat(6 * 12); // full emissive, non-occluder
    let emissive_sprite = h.renderer.add_sprite(6, 12, &emissive_rgba, Some(&emissive_aux), (0, 0)).unwrap();

    let shot = |h: &mut Headless, ao_strength: f32, ambient: Color| {
        h.renderer.settings.ao_strength = ao_strength;
        h.renderer.settings.ao_radius = 12.0;
        h.renderer.settings.ambient = ambient;
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(wall, Vec2::ZERO).layer(1);
            // Solid occluder pillar at x = 42..54, y = 20..44.
            f.sprite(pillar, Vec2::new(42.0, 20.0)).layer(10).casts_shadow();
            // `.unlit()` sprite immediately left of the pillar (x = 36..42, y = 26..38).
            f.sprite(unlit_marker, Vec2::new(36.0, 26.0)).layer(10).unlit();
            // Non-occluder emissive sprite immediately right of the pillar (x = 54..60, y = 26..38).
            f.sprite(emissive_sprite, Vec2::new(54.0, 26.0)).layer(10);
        }
        h.render();
        h.renderer.read_final()
    };

    let base = shot(&mut h, 0.0, Color::linear(0.6, 0.6, 0.6));
    let with_ao = shot(&mut h, 0.9, Color::linear(0.6, 0.6, 0.6));

    // Plain lit non-occluder wall directly below pillar (x = 48, y = 45) IS darkened.
    assert!(luma(px(&with_ao, 48, 45)) + 80 < luma(px(&base, 48, 45)), "sanity: adjacent lit wall darkens");
    // `.unlit()` sprite right beside pillar is untouched.
    assert_eq!(px(&with_ao, 40, 32), px(&base, 40, 32), ".unlit() sprite must be untouched by Cavity AO");
    // Solid occluder itself (interior & edge) is untouched.
    assert_eq!(px(&with_ao, 48, 32), px(&base, 48, 32), "occluder interior must be untouched by Cavity AO");
    assert_eq!(px(&with_ao, 42, 32), px(&base, 42, 32), "occluder edge must be untouched by Cavity AO");

    // With zero ambient, emissive glow is the sole contributor — it is added AFTER Cavity AO, so bit-identical.
    let dark_base = shot(&mut h, 0.0, Color::BLACK);
    let dark_ao = shot(&mut h, 0.9, Color::BLACK);
    assert!(luma(px(&dark_base, 55, 32)) > 200, "sanity: emissive pixel glows under black ambient");
    assert_eq!(px(&dark_ao, 55, 32), px(&dark_base, 55, 32), "emissive glow must be untouched by Cavity AO");
}

#[test]
fn ao_bias_shifts_crevice_darkening_directionally() {
    let mut h = headless();
    h.renderer.settings.lighting = false;
    h.renderer.settings.ao_strength = 0.85;
    h.renderer.settings.ao_radius = 12.0;
    let wall = solid_sprite(&mut h, W, H, [200, 200, 200, 255]);
    // Horizontal overhang beam across the middle: y = 28..36.
    let overhang = solid_sprite(&mut h, 48, 8, [90, 90, 90, 255]);

    let shot = |h: &mut Headless, bias: Vec2| {
        h.renderer.settings.ao_bias = bias;
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(wall, Vec2::ZERO).layer(1);
            f.sprite(overhang, Vec2::new(24.0, 28.0)).layer(10).casts_shadow();
        }
        h.render();
        h.renderer.read_final()
    };

    // Sample equidistant pixels 4 px above (y = 23) and 4 px below (y = 40) the beam (y = 28..36 -> top edge 28, bottom edge 35).
    let neutral = shot(&mut h, Vec2::ZERO);
    let neutral_above = luma(px(&neutral, 48, 24));
    let neutral_below = luma(px(&neutral, 48, 39));
    assert!(
        (neutral_above as i32 - neutral_below as i32).abs() <= 3,
        "zero bias should be symmetric: above={neutral_above} below={neutral_below}"
    );

    // Negative y bias samples upward toward ceilings/overhangs -> underneath the overhang darkens strongly, above lightens.
    let under_biased = shot(&mut h, Vec2::new(0.0, -4.0));
    let above_u = luma(px(&under_biased, 48, 24));
    let below_u = luma(px(&under_biased, 48, 39));
    assert!(
        below_u + 80 < above_u,
        "negative y bias should darken underneath overhang much more than above: below={below_u} above={above_u}"
    );

    // Positive y bias reverses the directional asymmetry.
    let over_biased = shot(&mut h, Vec2::new(0.0, 4.0));
    let above_o = luma(px(&over_biased, 48, 24));
    let below_o = luma(px(&over_biased, 48, 39));
    assert!(
        above_o + 80 < below_o,
        "positive y bias should darken above overhang much more than below: above={above_o} below={below_o}"
    );
}

#[test]
fn cavity_ao_works_with_ramp_aware_lighting_and_palette_snapping() {
    // Red on a painter's ramp whose shadow is purple, alongside the plain-darkened red on a separate ramp.
    let (shadow, red, highlight) = (0x4a2a6a, 0xc0403a, 0xf0a060);
    let k = (Color::hex(shadow).oklab()[0] / Color::hex(red).oklab()[0]).powi(3);
    let [dr, dg, db] = Color::hex(red).scale(k).to_rgb8();
    let dark_red = (dr as u32) << 16 | (dg as u32) << 8 | db as u32;
    let hexes = [shadow, red, highlight, dark_red, 0xd0b090, 0x000000];
    let palette = Palette::from_hex(&hexes).with_ramps(&[&[shadow, red, highlight], &[dark_red, 0xd0b090]]);
    let bytes = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];
    let allowed: Vec<[u8; 3]> = hexes.into_iter().map(bytes).collect();

    let mut h = headless();
    h.renderer.set_palette(Some(palette));
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::WHITE;
    h.renderer.settings.dither = 0.0;
    // Choose ao_strength so a pixel right next to the occluder (d = 1, ao_radius = 12) lands near `k`.
    let d1_factor = {
        let t = (1.0f32 / 12.0).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let ao_strength = ((1.0 - k) / (1.0 - d1_factor)).clamp(0.0, 1.0);
    let [rr, rg, rb] = bytes(red);
    let wall = solid_sprite(&mut h, W, H, [rr, rg, rb, 255]);
    let pillar = solid_sprite(&mut h, 16, 16, [0, 0, 0, 255]);

    let shot = |h: &mut Headless, ao: f32, ramp: f32| {
        h.renderer.settings.ao_strength = ao;
        h.renderer.settings.ao_radius = 12.0;
        h.renderer.settings.ramp_lighting = ramp;
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(wall, Vec2::ZERO).layer(1);
            f.sprite(pillar, Vec2::new(40.0, 24.0)).layer(10).casts_shadow();
        }
        h.render();
        h.renderer.read_final()
    };

    let no_ao = shot(&mut h, 0.0, 1.0);
    let plain_ao = shot(&mut h, ao_strength, 0.0);
    let ramp_ao = shot(&mut h, ao_strength, 1.0);

    // Rule R2: every single pixel in the quantized output must belong strictly to the active palette.
    for chunk in ramp_ao.2.chunks_exact(4) {
        let rgb = [chunk[0], chunk[1], chunk[2]];
        assert!(allowed.contains(&rgb), "off-palette colour {rgb:?} leaked under Cavity AO");
    }

    // Without AO, the adjacent wall stays full red; with plain AO it snaps to dark_red;
    // with ramp_lighting = 1.0, Cavity AO runs BEFORE ramp_shift so it shifts down the ramp to purple `shadow`!
    assert_eq!(px(&no_ao, 39, 32), bytes(red));
    assert_eq!(px(&plain_ao, 39, 32), bytes(dark_red));
    assert_eq!(px(&ramp_ao, 39, 32), bytes(shadow), "Cavity AO must run before ramp_shift so crevices hue-shift down the ramp");
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!("voidlith-cavity-ao-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        TempDir(d)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn f3_tuning_visits_and_round_trips_cavity_ao_settings() {
    thread_local! {
        static TUNING_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    #[derive(Clone)]
    struct AoGame;

    impl AoGame {
        fn init(ctx: &mut Ctx) -> Self {
            if let Some(path) = TUNING_PATH.with(|p| p.borrow().clone()) {
                ctx.load_tuning(path);
            }
            AoGame
        }
    }

    impl Game for AoGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    let dir = TempDir::new("tuning");
    let path = dir.0.join("ao.json");
    std::fs::write(&path, r#"{"settings": {"ao_strength": 0.65, "ao_radius": 14.0, "ao_bias.x": -2.5, "ao_bias.y": 3.5}}"#).unwrap();

    TUNING_PATH.with(|p| *p.borrow_mut() = Some(path.clone()));
    let mut cfg = Config::new("cavity ao tuning");
    cfg.gfx = GfxConfig {
        virtual_size: (320, 180),
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 2, AoGame::init).unwrap();
    h.step();

    let s = &h.engine.renderer.settings;
    assert_eq!(s.ao_strength, 0.65);
    assert_eq!(s.ao_radius, 14.0);
    assert_eq!(s.ao_bias, Vec2::new(-2.5, 3.5));
    assert!(h.engine.tuning.errors().is_empty(), "{:?}", h.engine.tuning.errors());

    #[cfg(feature = "debug-overlay")]
    {
        h.engine.set_tune_panel(true);
        h.step();
        // Expand the "light" group (or confirm widgets are visible) and click Save to verify JSON round-trip.
        if h.engine.tune_widget_rect("ao_strength").is_none() {
            let light_btn = h.engine.tune_widget_rect("light").expect("light group heading").centre();
            h.engine.input.mouse_window = light_btn;
            h.engine.input.set_mouse_button(MouseButton::Left, true);
            h.step();
            h.engine.input.set_mouse_button(MouseButton::Left, false);
            h.step();
        }
        for key in ["ao_strength", "ao_radius", "ao_bias.x", "ao_bias.y"] {
            assert!(h.engine.tune_widget_rect(key).is_some(), "F3 panel should expose {key} under light");
        }
        let save_btn = h.engine.tune_widget_rect("save").expect("save button").centre();
        h.engine.input.mouse_window = save_btn;
        h.engine.input.set_mouse_button(MouseButton::Left, true);
        h.step();
        h.engine.input.set_mouse_button(MouseButton::Left, false);
        h.step();

        let saved = std::fs::read_to_string(&path).unwrap();
        for key in ["\"ao_strength\": 0.65", "\"ao_radius\": 14.0", "\"ao_bias.x\": -2.5", "\"ao_bias.y\": 3.5"] {
            assert!(saved.contains(key), "saved tuning JSON missing {key}: {saved}");
        }

        // Reload the saved file in a fresh game and verify exact round-trip.
        let mut h2 = HeadlessGame::new(&cfg, 2, AoGame::init).unwrap();
        h2.step();
        let s2 = &h2.engine.renderer.settings;
        assert_eq!(s2.ao_strength, 0.65);
        assert_eq!(s2.ao_radius, 14.0);
        assert_eq!(s2.ao_bias, Vec2::new(-2.5, 3.5));
        assert!(h2.engine.tuning.errors().is_empty(), "{:?}", h2.engine.tuning.errors());
    }
}

#[test]
fn engine_shader_hot_reload_recompiles_composite_wgsl() {
    let dir = TempDir::new("hot-reload");
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(src_dir).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dir.0.join(entry.file_name())).unwrap();
    }

    #[derive(Clone)]
    struct HotReloadGame {
        wall: Sprite,
        pillar: Sprite,
    }

    impl HotReloadGame {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            ctx.gfx.settings.lighting = false;
            ctx.gfx.settings.ao_strength = 0.8;
            ctx.gfx.settings.ao_radius = 10.0;
            let wall_px = [200u8, 200, 200, 255].repeat((W * H) as usize);
            let pillar_px = [90u8, 90, 90, 255].repeat(16 * 16);
            let wall = ctx.gfx.add_sprite(W, H, &wall_px, None, (0, 0)).unwrap();
            let pillar = ctx.gfx.add_sprite(16, 16, &pillar_px, None, (0, 0)).unwrap();
            HotReloadGame { wall, pillar }
        }
    }

    impl Game for HotReloadGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(self.wall, Vec2::ZERO).layer(1);
            f.sprite(self.pillar, Vec2::new(40.0, 24.0)).layer(10).casts_shadow();
        }
    }

    let mut cfg = Config::new("cavity ao hot reload");
    cfg.gfx = GfxConfig {
        virtual_size: (W, H),
        guard: GUARD,
        max_sprites: 64,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, HotReloadGame::init).unwrap();
    h.engine.renderer.set_engine_shader_dir(Some(dir.0.clone()));
    h.step();

    let before = px(&h.engine.renderer.read_final(), 39, 32);
    assert!(luma(before) < 480, "sanity: crevice is darkened before reload: {before:?}");

    // Edit composite.wgsl in the watched copy so the Cavity AO branch tints crevices pure red.
    let comp_path = dir.0.join("composite.wgsl");
    let text = std::fs::read_to_string(&comp_path).unwrap();
    let needle = "lit *= mix(1.0 - clamp(g.ao.x, 0.0, 1.0), 1.0, factor);";
    assert!(text.contains(needle), "composite.wgsl should contain AO attenuation line");
    let edited = text.replacen(needle, "lit = vec3f(1.0, 0.0, 0.0);", 1);
    std::fs::write(&comp_path, edited).unwrap();

    // HotReload polls every ~0.5 s (30 ticks at 60 Hz).
    for _ in 0..35 {
        h.step();
    }

    assert!(
        h.engine.renderer.shader_errors().is_empty(),
        "composite.wgsl hot-reload errors: {:?}",
        h.engine.renderer.shader_errors()
    );
    assert_eq!(px(&h.engine.renderer.read_final(), 39, 32), [255, 0, 0], "engine hot-reload must recompile composite.wgsl cleanly");
}
