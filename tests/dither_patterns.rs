//! Quantizer dither patterns (`Bayer2`, `Bayer4`, `Bayer8`, `BlueNoise`, `Custom`),
//! coordinate anchoring (`World`, `Screen`), custom dither texture upload, and integration
//! with `dither_hold`, multi-palette regions, F3 tuning JSON, and shader hot-reload.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::{DitherAnchor, DitherPattern};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const W: u32 = 64;
const H: u32 = 36;

fn small() -> GfxConfig {
    GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 64,
        max_particles: 64,
        ..Default::default()
    }
}

fn palette_set(pal: &Palette) -> HashSet<[u8; 3]> {
    pal.colors.iter().map(|c| c.to_rgb8()).collect()
}

fn gradient_sprite(h: &mut Headless, w: u32, height: u32) -> Sprite {
    let mut rgba = Vec::with_capacity((w * height * 4) as usize);
    for y in 0..height {
        for x in 0..w {
            let v = (((x * 255) / (w - 1).max(1)) * 3 + ((y * 255) / (height - 1).max(1))) / 4;
            let b = v as u8;
            rgba.extend_from_slice(&[b, b, b, 255]);
        }
    }
    h.renderer.add_sprite(w, height, &rgba, None, (0, 0)).unwrap()
}

fn render_pattern(h: &mut Headless, sprite: Sprite, cam: Vec2, pattern: DitherPattern, anchor: DitherAnchor) -> (u32, u32, Vec<u8>) {
    h.renderer.settings.dither_pattern = pattern;
    h.renderer.settings.dither_anchor = anchor;
    let mut f = h.renderer.begin_frame();
    f.camera(cam);
    f.sprite(sprite, Vec2::new(-32.0, -32.0)).unlit();
    h.render();
    h.renderer.read_final()
}

#[test]
fn all_five_patterns_quantize_strictly_onto_the_active_palette_and_blue_noise_differs_from_bayer4() {
    let mut h = Headless::new(small(), 1).unwrap();
    let pal = Palette::from_hex(&[0x101018, 0x484c5c, 0x9098a8, 0xe8eef8]);
    let allowed = palette_set(&pal);
    h.renderer.set_palette(Some(pal));
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_bias = 0.0;

    // Defaults must be Bayer4 + World.
    assert_eq!(h.renderer.settings.dither_pattern, DitherPattern::Bayer4);
    assert_eq!(h.renderer.settings.dither_anchor, DitherAnchor::World);

    let grad = gradient_sprite(&mut h, W + 64, H + 64);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Baseline render before touching pattern/anchor matches explicit Bayer4 + World bit-identically.
    let mut f = h.renderer.begin_frame();
    f.camera(cam);
    f.sprite(grad, Vec2::new(-32.0, -32.0)).unlit();
    h.render();
    let default_img = h.renderer.read_final();

    let patterns = [DitherPattern::Bayer2, DitherPattern::Bayer4, DitherPattern::Bayer8, DitherPattern::BlueNoise, DitherPattern::Custom];
    let mut shots = Vec::new();
    for pat in patterns {
        let img = render_pattern(&mut h, grad, cam, pat, DitherAnchor::World);
        for px in img.2.chunks_exact(4) {
            let rgb = [px[0], px[1], px[2]];
            assert!(allowed.contains(&rgb), "{pat:?} emitted off-palette pixel {rgb:?}");
        }
        shots.push((pat, img.2));
    }

    let bayer2 = &shots[0].1;
    let bayer4 = &shots[1].1;
    let bayer8 = &shots[2].1;
    let blue = &shots[3].1;

    assert_eq!(*bayer4, default_img.2, "explicit Bayer4 + World must be bit-identical to default");
    let diff_count = |a: &[u8], b: &[u8]| a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(p, q)| p != q).count();
    let d_blue = diff_count(blue, bayer4);
    let d_b2 = diff_count(bayer2, bayer4);
    let d_b8 = diff_count(bayer8, bayer4);
    assert!(d_blue > 200, "BlueNoise should differ visibly from Bayer4 on a smooth gradient (diff={d_blue})");
    assert!(d_b2 > 50, "Bayer2 should differ from Bayer4 on a smooth gradient (diff={d_b2})");
    assert!(d_b8 > 15, "Bayer8 should refine Bayer4 on a smooth gradient (diff={d_b8})");
}

#[test]
fn world_anchor_tracks_world_pixels_including_negative_coords_while_screen_anchor_stays_fixed() {
    let mut h = Headless::new(small(), 1).unwrap();
    let pal = Palette::from_hex(&[0x181820, 0xd8dce8]);
    h.renderer.set_palette(Some(pal));
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_bias = 0.0;

    // A solid mid-grey sprite that spans far into negative and positive world coordinates.
    let rgba: Vec<u8> = (0..256 * 256).flat_map(|_| [120, 120, 120, 255]).collect();
    let solid = h.renderer.add_sprite(256, 256, &rgba, None, (0, 0)).unwrap();

    let shot = |h: &mut Headless, cam: Vec2, pattern: DitherPattern, anchor: DitherAnchor| {
        h.renderer.settings.dither_pattern = pattern;
        h.renderer.settings.dither_anchor = anchor;
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(solid, Vec2::new(-128.0, -128.0)).unlit();
        h.render();
        h.renderer.read_final()
    };
    let px = |img: &(u32, u32, Vec<u8>), x: u32, y: u32| {
        let i = ((y * img.0 + x) * 4) as usize;
        [img.2[i], img.2[i + 1], img.2[i + 2]]
    };

    // Camera pans across negative world coordinates by (+7, +4) whole pixels (odd Manhattan sum so
    // even 2x2 Bayer checkerboard shifts phase on screen).
    let cam_a = Vec2::new(-37.0, -29.0);
    let cam_b = Vec2::new(-30.0, -25.0);
    for pat in [DitherPattern::Bayer2, DitherPattern::Bayer4, DitherPattern::Bayer8, DitherPattern::BlueNoise] {
        // World anchor: world pixels shift on screen by (-7, -4) and keep bit-identical dither.
        let wa = shot(&mut h, cam_a, pat, DitherAnchor::World);
        let wb = shot(&mut h, cam_b, pat, DitherAnchor::World);
        assert_ne!(wa.2, wb.2, "{pat:?} World-anchored pattern should shift on screen under camera pan");
        for y in 4..H {
            for x in 7..W {
                assert_eq!(px(&wa, x, y), px(&wb, x - 7, y - 4), "{pat:?} World anchor drifted at screen ({x}, {y})");
            }
        }

        // Screen anchor: uniform colour under camera pan stays bit-identical at every screen pixel.
        let sa = shot(&mut h, cam_a, pat, DitherAnchor::Screen);
        let sb = shot(&mut h, cam_b, pat, DitherAnchor::Screen);
        assert_eq!(sa.2, sb.2, "{pat:?} Screen anchor must remain fixed to screen coordinates under camera pan");
    }
}

#[test]
fn custom_dither_texture_validates_inputs_uses_red_channel_and_wraps_non_power_of_two() {
    let mut h = Headless::new(small(), 1).unwrap();
    let dark = [0x18, 0x18, 0x20];
    let light = [0xd8, 0xdc, 0xe8];
    let pal = Palette::from_hex(&[0x181820, 0xd8dce8]);
    h.renderer.set_palette(Some(pal));
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_bias = 0.0;
    h.renderer.settings.dither_pattern = DitherPattern::Custom;

    // Invalid dimensions & byte lengths must error cleanly without panicking.
    assert!(h.renderer.set_dither_texture(0, 4, &[]).is_err());
    assert!(h.renderer.set_dither_texture(4, 0, &[]).is_err());
    assert!(h.renderer.set_dither_texture(2, 2, &[0u8; 12]).is_err(), "short buffer must fail");
    assert!(h.renderer.set_dither_texture(2, 2, &[0u8; 20]).is_err(), "oversized buffer must fail");
    assert!(h.renderer.set_dither_texture(1_000_000, 1, &[]).is_err(), "dimension above GPU limit must fail");

    let rgba: Vec<u8> = (0..256 * 256).flat_map(|_| [100, 100, 100, 255]).collect();
    let solid = h.renderer.add_sprite(256, 256, &rgba, None, (0, 0)).unwrap();

    let render = |h: &mut Headless, cam: Vec2| {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(solid, Vec2::new(-128.0, -128.0)).unlit();
        h.render();
        h.renderer.read_final()
    };

    // Custom before upload falls back safely to the 1x1 neutral stand-in (strictly on palette).
    let before = render(&mut h, Vec2::ZERO);
    assert!(before.2.chunks_exact(4).all(|p| [p[0], p[1], p[2]] == dark || [p[0], p[1], p[2]] == light));

    // Non-power-of-2 3x5 custom texture: only (x % 3 == 0 && y % 5 == 0) has red = 0 (always flips
    // to second colour); all other texels have red = 255 (always keeps first colour). G/B vary to
    // prove only the red channel is sampled.
    let mut custom = Vec::with_capacity(3 * 5 * 4);
    for y in 0..5u32 {
        for x in 0..3u32 {
            let r = if x == 0 && y == 0 { 0 } else { 255 };
            custom.extend_from_slice(&[r, 255 - r, 128, 255]);
        }
    }
    h.renderer.set_dither_texture(3, 5, &custom).unwrap();

    // Test at negative world origin to verify Euclidean modulo on non-power-of-2 dimensions.
    h.renderer.settings.dither_anchor = DitherAnchor::World;
    let cam = Vec2::new(-17.0, -13.0);
    let img = render(&mut h, cam);
    // origin of visible screen (0,0) in world pixels is floor(cam - virt/2).
    let wx0 = (cam.x - W as f32 * 0.5).floor() as i32;
    let wy0 = (cam.y - H as f32 * 0.5).floor() as i32;
    let (mut flipped, mut kept) = (0usize, 0usize);
    for y in 0..H {
        for x in 0..W {
            let wx = wx0 + x as i32;
            let wy = wy0 + y as i32;
            let i = ((y * W + x) * 4) as usize;
            let rgb = [img.2[i], img.2[i + 1], img.2[i + 2]];
            if wx.rem_euclid(3) == 0 && wy.rem_euclid(5) == 0 {
                assert_eq!(rgb, light, "world ({wx}, {wy}) should hit custom texel (0,0) with red=0");
                flipped += 1;
            } else {
                assert_eq!(rgb, dark, "world ({wx}, {wy}) should hit custom texel with red=255");
                kept += 1;
            }
        }
    }
    assert!(flipped > 100 && kept > 1000);

    // Failed upload after a valid one must keep the previous custom texture intact.
    assert!(h.renderer.set_dither_texture(0, 5, &[]).is_err());
    let after_err = render(&mut h, cam);
    assert_eq!(after_err.2, img.2, "invalid set_dither_texture must not clobber existing texture");
}

#[test]
fn blue_noise_works_with_dither_hold_and_invalidates_temporal_on_pattern_anchor_or_texture_change() {
    // 1. BlueNoise + dither_hold reduces shimmer under a slowly swaying light.
    let run_sway = |hold: f32| {
        let mut h = Headless::new(small(), 1).unwrap();
        h.renderer.set_palette(Some(Palette::from_hex(&[0x0b0d1a, 0x2d3350, 0x6d7a99, 0xcdd6e3])));
        h.renderer.settings.lighting = true;
        h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.03);
        h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
        h.renderer.settings.dither_hold = hold;
        let rgba: Vec<u8> = (0..160 * 60).flat_map(|_| [0xcd, 0xd6, 0xe3, 255]).collect();
        let back = h.renderer.add_sprite(160, 60, &rgba, None, (0, 0)).unwrap();
        let mut last: Option<Vec<u8>> = None;
        let mut changed = 0usize;
        for frame in 0..45 {
            let moved = (frame as f32 * 0.25).sin() * 0.75;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0));
            f.sprite(back, Vec2::new(-8.0, -8.0)).layer(1);
            f.light(Light::point(Vec2::new(20.0 + moved, 16.0), 40.0).shadow(Shadow::None));
            h.render();
            let img = h.renderer.read_final().2;
            if let Some(prev) = &last {
                changed += prev.chunks_exact(4).zip(img.chunks_exact(4)).filter(|(a, b)| a != b).count();
            }
            last = Some(img);
        }
        changed
    };
    let plain = run_sway(0.0);
    let held = run_sway(0.03);
    assert!(plain > 200, "plain BlueNoise should shimmer under swaying light (changed={plain})");
    assert!(held * 3 < plain, "BlueNoise + dither_hold should suppress shimmer (held={held}, plain={plain})");

    // 2. Switching pattern, anchor, or custom texture while dither_hold is large must immediately
    // invalidate carried choices instead of clinging to stale pixels.
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x181820, 0xd8dce8])));
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_bias = 0.0;
    h.renderer.settings.dither_hold = 0.2;
    let rgba: Vec<u8> = (0..128 * 128).flat_map(|_| [110, 110, 110, 255]).collect();
    let solid = h.renderer.add_sprite(128, 128, &rgba, None, (0, 0)).unwrap();
    let cam = Vec2::new(11.0, 7.0); // non-zero origin so World != Screen

    let render = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(solid, Vec2::new(-64.0, -64.0)).unlit();
        h.render();
        h.renderer.read_final().2
    };

    h.renderer.settings.dither_pattern = DitherPattern::Bayer4;
    h.renderer.settings.dither_anchor = DitherAnchor::World;
    let bayer_world = render(&mut h);

    // Switch pattern Bayer4 -> BlueNoise on next frame: must change immediately despite hold=0.2.
    h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
    let blue_world = render(&mut h);
    assert_ne!(bayer_world, blue_world, "switching dither_pattern must invalidate temporal hold");

    // Switch anchor World -> Screen on next frame: must change immediately despite hold=0.2.
    h.renderer.settings.dither_anchor = DitherAnchor::Screen;
    let blue_screen = render(&mut h);
    assert_ne!(blue_world, blue_screen, "switching dither_anchor must invalidate temporal hold");

    // Switch to Custom with red=0 (all light), then update texture to red=255 (all dark) while staying on Custom.
    h.renderer.settings.dither_pattern = DitherPattern::Custom;
    h.renderer.set_dither_texture(1, 1, &[0, 0, 0, 255]).unwrap();
    let custom_zero = render(&mut h);
    h.renderer.set_dither_texture(1, 1, &[255, 0, 0, 255]).unwrap();
    let custom_full = render(&mut h);
    assert_ne!(custom_zero, custom_full, "set_dither_texture must invalidate temporal hold");
}

#[test]
fn blue_noise_works_with_multi_palette_regions() {
    let mut h = Headless::new(small(), 1).unwrap();
    let warm = Palette::from_hex(&[0x240808, 0xa83820, 0xf8c070]);
    let cool = Palette::from_hex(&[0x081428, 0x2068b8, 0x90e0ff]);
    let warm_set = palette_set(&warm);
    let cool_set = palette_set(&cool);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_bias = 0.0;
    h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;

    let grad = gradient_sprite(&mut h, W + 64, H + 64);
    for hold in [0.0f32, 0.05] {
        h.renderer.settings.dither_hold = hold;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(grad, Vec2::new(-32.0, -32.0)).unlit();
        f.palette_rect(Vec2::new(16.0, 8.0), Vec2::new(48.0, 28.0), cool_id);
        h.render();
        let img = h.renderer.read_final();
        let px = |x: u32, y: u32| {
            let i = ((y * img.0 + x) * 4) as usize;
            [img.2[i], img.2[i + 1], img.2[i + 2]]
        };
        for y in 0..H {
            for x in 0..W {
                let c = px(x, y);
                if (17..47).contains(&x) && (9..27).contains(&y) {
                    assert!(cool_set.contains(&c), "hold={hold} interior ({x},{y}) off cool palette: {c:?}");
                } else if !(15..=49).contains(&x) || !(7..=29).contains(&y) {
                    assert!(warm_set.contains(&c), "hold={hold} exterior ({x},{y}) off warm palette: {c:?}");
                }
            }
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-dither-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn tuning_json_round_trips_dither_pattern_and_anchor() {
    thread_local! {
        static TUNING_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(ctx: &mut Ctx) -> Self {
            if let Some(p) = TUNING_PATH.with(|cell| cell.borrow().clone()) {
                ctx.load_tuning(p);
            }
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }

    let dir = TempDir::new("tuning");
    let path = dir.0.join("game.json");
    let launch = |path: &Path| {
        TUNING_PATH.with(|cell| *cell.borrow_mut() = Some(path.to_path_buf()));
        let mut cfg = Config::new("dither tuning");
        cfg.gfx = GfxConfig {
            virtual_size: (320, 180),
            max_particles: 256,
            ..Default::default()
        };
        let mut h = HeadlessGame::new(&cfg, 4, Empty::init).unwrap();
        h.step();
        h
    };

    // Every valid choice loads cleanly with zero errors.
    for (pat_str, pat_val) in [
        ("bayer2", DitherPattern::Bayer2),
        ("bayer4", DitherPattern::Bayer4),
        ("bayer8", DitherPattern::Bayer8),
        ("blue_noise", DitherPattern::BlueNoise),
        ("custom", DitherPattern::Custom),
    ] {
        for (anc_str, anc_val) in [("world", DitherAnchor::World), ("screen", DitherAnchor::Screen)] {
            std::fs::write(&path, format!(r#"{{"settings": {{"dither_pattern": "{pat_str}", "dither_anchor": "{anc_str}"}}}}"#)).unwrap();
            let h = launch(&path);
            assert!(h.engine.tuning.errors().is_empty(), "{:?}", h.engine.tuning.errors());
            assert_eq!(h.engine.renderer.settings.dither_pattern, pat_val);
            assert_eq!(h.engine.renderer.settings.dither_anchor, anc_val);
        }
    }

    // Invalid choice reports a tuning error and keeps the default.
    std::fs::write(&path, r#"{"settings": {"dither_pattern": "bogus", "dither_anchor": "mars"}}"#).unwrap();
    let h = launch(&path);
    assert_eq!(h.engine.renderer.settings.dither_pattern, DitherPattern::Bayer4);
    assert_eq!(h.engine.renderer.settings.dither_anchor, DitherAnchor::World);
    let errs = h.engine.tuning.errors();
    assert_eq!(errs.len(), 2, "{errs:?}");
    assert!(errs.iter().any(|e| e.contains("dither_pattern")), "{errs:?}");
    assert!(errs.iter().any(|e| e.contains("dither_anchor")), "{errs:?}");

    // F3 panel click + Save round-trip persists changed dither_pattern and dither_anchor to JSON.
    #[cfg(feature = "debug-overlay")]
    {
        std::fs::write(&path, "{}\n").unwrap();
        let mut h = launch(&path);
        h.engine.set_tune_panel(true);
        h.step();
        let click = |h: &mut HeadlessGame<Empty>, key: &str| {
            let at = h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("panel missing {key}")).centre();
            h.engine.input.mouse_window = at;
            h.engine.input.set_mouse_button(MouseButton::Left, true);
            h.step();
            h.engine.input.set_mouse_button(MouseButton::Left, false);
            h.step();
        };
        click(&mut h, "dither");
        // Verify both choice widgets exist in the dither group.
        assert!(h.engine.tune_widget_rect("dither_pattern").is_some());
        assert!(h.engine.tune_widget_rect("dither_anchor").is_some());
        // Change directly to BlueNoise + Screen, save from panel, and reload into a fresh game.
        h.engine.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
        h.engine.renderer.settings.dither_anchor = DitherAnchor::Screen;
        h.step();
        click(&mut h, "save");
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("\"dither_pattern\": \"blue_noise\""), "{saved}");
        assert!(saved.contains("\"dither_anchor\": \"screen\""), "{saved}");
        let reloaded = launch(&path);
        assert!(reloaded.engine.tuning.errors().is_empty(), "{:?}", reloaded.engine.tuning.errors());
        assert_eq!(reloaded.engine.renderer.settings.dither_pattern, DitherPattern::BlueNoise);
        assert_eq!(reloaded.engine.renderer.settings.dither_anchor, DitherAnchor::Screen);
    }
}

#[test]
fn engine_shader_hot_reload_recompiles_quantize_cleanly_with_blue_noise() {
    let dir = TempDir::new("hot-reload");
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(&src_dir).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dir.0.join(entry.file_name())).unwrap();
    }

    thread_local! {
        static SHADER_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }
    #[derive(Clone)]
    struct Scene {
        solid: Sprite,
    }
    impl Scene {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            let sdir = SHADER_DIR.with(|c| c.borrow().clone().unwrap());
            ctx.gfx.set_engine_shader_dir(Some(sdir));
            ctx.gfx.set_palette(Some(Palette::from_hex(&[0x181820, 0xd8dce8])));
            ctx.gfx.settings.dither_pattern = DitherPattern::BlueNoise;
            let rgba: Vec<u8> = (0..128 * 128).flat_map(|_| [120, 120, 120, 255]).collect();
            let solid = ctx.gfx.add_sprite(128, 128, &rgba, None, (0, 0)).unwrap();
            Scene { solid }
        }
    }

    impl Game for Scene {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(self.solid, Vec2::new(-32.0, -32.0)).unlit();
        }
    }

    SHADER_DIR.with(|c| *c.borrow_mut() = Some(dir.0.clone()));
    let mut cfg = Config::new("dither hot reload");
    cfg.gfx = small();
    let mut h = HeadlessGame::new(&cfg, 1, Scene::init).unwrap();
    h.step();
    let before = h.engine.renderer.read_final().2;
    assert!(h.engine.renderer.shader_errors().is_empty());

    // Edit quantize.wgsl (invert the blue-noise threshold so the output visibly changes).
    let qpath = dir.0.join("quantize.wgsl");
    let text = std::fs::read_to_string(&qpath).unwrap();
    let target = "let v = textureLoad(blue_noise_t, p & vec2i(63), 0).r;";
    assert!(text.contains(target));
    std::fs::write(&qpath, text.replacen(target, "let v = 1.0 - textureLoad(blue_noise_t, p & vec2i(63), 0).r;\n// reloaded", 1)).unwrap();

    for _ in 0..31 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "{:?}", h.engine.renderer.shader_errors());
    let after = h.engine.renderer.read_final().2;
    assert_ne!(before, after, "hot-reloaded quantize.wgsl must take effect under BlueNoise");
}

#[test]
fn screen_anchor_with_dither_hold_stays_pinned_to_screen_under_camera_pan() {
    let mut h = Headless::new(small(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.set_palette(Some(Palette::from_hex(&[0x101018, 0xe0e4f0])));
    h.renderer.settings.dither = 1.0;
    h.renderer.settings.dither_hold = 0.08;
    h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
    h.renderer.settings.dither_anchor = DitherAnchor::Screen;

    let flat_mid = {
        let rgba: Vec<u8> = (0..256 * 128).flat_map(|_| [128, 128, 128, 255]).collect();
        h.renderer.add_sprite(256, 128, &rgba, None, (0, 0)).unwrap()
    };

    let render_at = |h: &mut Headless, cam_x: f32| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(cam_x, 32.0));
            f.sprite(flat_mid, Vec2::new(-64.0, -32.0)).unlit();
        }
        h.render();
        h.renderer.read_final().2
    };

    let first = render_at(&mut h, 32.0);
    let panned = render_at(&mut h, 39.0);
    assert_eq!(first, panned, "DitherAnchor::Screen with dither_hold must remain pinned to screen coordinates when panning across a uniform surface");
}
