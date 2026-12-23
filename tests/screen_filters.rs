//! Window-resolution screen filters (SPEC §9.12).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::ScreenFilters;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

fn cfg(w: u32, h: u32) -> GfxConfig {
    GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    }
}

fn pixel(w: u32, px: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

#[test]
fn defaults_are_all_off_and_affect_ui_is_true() {
    let f = ScreenFilters::default();
    assert_eq!(f.crt_scanlines, 0.0);
    assert_eq!(f.crt_mask, 0.0);
    assert_eq!(f.crt_curvature, 0.0);
    assert_eq!(f.chromatic_aberration, 0.0);
    assert_eq!(f.vignette, 0.0);
    assert!(f.affect_ui);

    let s = Settings::default();
    assert_eq!(s.screen_filters, ScreenFilters::default());
}

#[test]
fn default_off_matches_sharp_bilinear_baseline_bit_for_bit() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    let draw = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(180, 140, 100)).layer(10);
        f.rect(Vec2::new(20.0, 10.0), Vec2::new(12.0, 8.0), Color::rgb8(60, 200, 220)).layer(20);
        f.ui_text(Vec2::new(4.0, 4.0), "HI", Color::rgb8(250, 240, 200));
    };

    draw(&mut h.renderer);
    h.render();
    let (w, ht, baseline) = h.read_output();
    assert_eq!((w, ht), (256, 144));
    // Verify a solid interior pixel matches the exact tint.
    assert_eq!(pixel(w, &baseline, 40, 80), [180, 140, 100, 255]);
    assert_eq!(pixel(w, &baseline, 25 * 4, 14 * 4), [60, 200, 220, 255]);

    // Explicitly setting negative / zero values and flipping affect_ui while all strengths are <= 0
    // must still take the fast path and match bit-for-bit.
    h.renderer.settings.screen_filters = ScreenFilters {
        crt_scanlines: 0.0,
        crt_mask: -0.5,
        crt_curvature: 0.0,
        chromatic_aberration: 0.0,
        vignette: 0.0,
        affect_ui: false,
    };
    draw(&mut h.renderer);
    h.render();
    let (_, _, second) = h.read_output();
    assert_eq!(second, baseline, "all-off screen filters must match baseline bit-for-bit");
}

#[test]
fn crt_scanlines_modulate_alternating_virtual_row_bands() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    let render_flat = |h: &mut Headless, strength: f32| {
        h.renderer.settings.screen_filters = ScreenFilters {
            crt_scanlines: strength,
            ..Default::default()
        };
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(180, 180, 180)).layer(10);
        drop(f);
        h.render();
        h.read_output()
    };

    let (w, _, full) = render_flat(&mut h, 1.0);
    let col = w / 2;
    let first_row: Vec<u8> = (0..4).map(|sub| pixel(w, &full, col, 4 * 4 + sub)[0]).collect();
    let min_l = *first_row.iter().min().unwrap();
    let max_l = *first_row.iter().max().unwrap();
    assert!(max_l - min_l >= 40, "expected clear scanline contrast within each virtual row, got {first_row:?}");

    // Virtual-row alignment: every virtual row must repeat the exact same sub-row band profile (no moire).
    for vr in 5..20 {
        let band: Vec<u8> = (0..4).map(|sub| pixel(w, &full, col, vr * 4 + sub)[0]).collect();
        assert_eq!(band, first_row, "virtual row {vr} drifted from virtual row 4 (moire): {band:?} vs {first_row:?}");
    }

    // Half strength produces strictly less contrast than full strength.
    let (_, _, half) = render_flat(&mut h, 0.5);
    let half_row: Vec<u8> = (0..4).map(|sub| pixel(w, &half, col, 4 * 4 + sub)[0]).collect();
    let half_contrast = *half_row.iter().max().unwrap() - *half_row.iter().min().unwrap();
    assert!(
        half_contrast > 5 && half_contrast < max_l - min_l,
        "half strength contrast {half_contrast} should be strictly between 0 and {}",
        max_l - min_l
    );
}

#[test]
fn crt_mask_modulates_rgb_subpixel_columns() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    h.renderer.settings.screen_filters.crt_mask = 1.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(180, 180, 180)).layer(10);
    }
    h.render();
    let (w, ht, out) = h.read_output();
    let y = ht / 2;
    let p0 = pixel(w, &out, 60, y); // 60 % 3 == 0 -> R
    let p1 = pixel(w, &out, 61, y); // 61 % 3 == 1 -> G
    let p2 = pixel(w, &out, 62, y); // 62 % 3 == 2 -> B
    assert!(p0[0] > p0[1] + 25 && p0[0] > p0[2] + 25, "column 0 mod 3 must boost R: {p0:?}");
    assert!(p1[1] > p1[0] + 25 && p1[1] > p1[2] + 25, "column 1 mod 3 must boost G: {p1:?}");
    assert!(p2[2] > p2[0] + 25 && p2[2] > p2[1] + 25, "column 2 mod 3 must boost B: {p2:?}");
    // Period-3 repetition across physical columns.
    for x in 60..72 {
        assert_eq!(pixel(w, &out, x, y), pixel(w, &out, x + 3, y), "phosphor triad must repeat every 3 physical columns");
    }
}

#[test]
fn crt_curvature_blacks_out_corners_cleanly() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    h.renderer.settings.screen_filters.crt_curvature = 0.8;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(200, 190, 180)).layer(10);
    }
    h.render();
    let (w, ht, out) = h.read_output();
    for (cx, cy) in [(0, 0), (w - 1, 0), (0, ht - 1), (w - 1, ht - 1)] {
        assert_eq!(pixel(w, &out, cx, cy), [0, 0, 0, 255], "corner ({cx}, {cy}) must be clean black");
    }
    assert_eq!(pixel(w, &out, w / 2, ht / 2), [200, 190, 180, 255], "screen center must stay untouched");
}

#[test]
fn chromatic_aberration_separates_r_and_b_symmetrically_toward_edges() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    h.renderer.settings.screen_filters.chromatic_aberration = 1.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::BLACK).layer(10);
        // Symmetric left, center, and right vertical white stripes (each 2 virtual px wide).
        f.rect(Vec2::new(6.0, 4.0), Vec2::new(2.0, 28.0), Color::WHITE).layer(20);
        f.rect(Vec2::new(31.0, 4.0), Vec2::new(2.0, 28.0), Color::WHITE).layer(20);
        f.rect(Vec2::new(56.0, 4.0), Vec2::new(2.0, 28.0), Color::WHITE).layer(20);
    }
    h.render();
    let (w, ht, out) = h.read_output();
    let y = ht / 2;

    // Center stays neutral white (zero radial offset at center).
    let center = pixel(w, &out, w / 2, y);
    assert!(center[0] > 240 && center[0] == center[1] && center[1] == center[2], "center stripe must stay neutral: {center:?}");

    // Left stripe shows distinct R-dominant and B-dominant fringes on opposite sides.
    let left_r_fringe = (12..44).any(|x| {
        let p = pixel(w, &out, x, y);
        p[0] > p[2].saturating_add(50)
    });
    let left_b_fringe = (12..44).any(|x| {
        let p = pixel(w, &out, x, y);
        p[2] > p[0].saturating_add(50)
    });
    assert!(left_r_fringe && left_b_fringe, "expected both R and B fringes around left edge stripe");

    // Left and right halves must be symmetric mirror images.
    for x in 0..w / 2 {
        let lp = pixel(w, &out, x, y);
        let rp = pixel(w, &out, w - 1 - x, y);
        for c in 0..4 {
            assert!(lp[c].abs_diff(rp[c]) <= 1, "asymmetry at x={x}: left={lp:?} vs right={rp:?}");
        }
    }
}

#[test]
fn vignette_darkens_corners_relative_to_center() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    h.renderer.settings.screen_filters.vignette = 1.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(200, 200, 200)).layer(10);
    }
    h.render();
    let (w, ht, out) = h.read_output();
    let center = pixel(w, &out, w / 2, ht / 2)[0];
    let edge = pixel(w, &out, w / 2, 0)[0];
    let corners = [(0, 0), (w - 1, 0), (0, ht - 1), (w - 1, ht - 1)].map(|(x, y)| pixel(w, &out, x, y)[0]);

    assert!(center >= 195, "center should stay near original brightness: {center}");
    assert!(edge < center - 10, "edge midpoint ({edge}) should be darker than center ({center})");
    for c in corners {
        assert!(c < edge - 10, "corner ({c}) should be darker than edge midpoint ({edge})");
        assert!(c.abs_diff(corners[0]) <= 1, "corners should darken symmetrically: {corners:?}");
    }
}

#[test]
fn read_final_is_bit_identical_with_screen_filters_on_or_off() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    let draw = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(170, 130, 190)).layer(10);
        f.rect(Vec2::new(10.0, 6.0), Vec2::new(20.0, 16.0), Color::rgb8(230, 180, 60)).layer(20);
    };

    h.renderer.settings.screen_filters = ScreenFilters::default();
    draw(&mut h.renderer);
    h.render();
    let final_off = h.renderer.read_final();
    let out_off = h.read_output();

    h.renderer.settings.screen_filters = ScreenFilters {
        crt_scanlines: 0.8,
        crt_mask: 0.7,
        crt_curvature: 0.6,
        chromatic_aberration: 0.75,
        vignette: 0.85,
        affect_ui: true,
    };
    draw(&mut h.renderer);
    h.render();
    let final_on = h.renderer.read_final();
    let out_on = h.read_output();

    assert_eq!(final_on, final_off, "low-res read_final() must be bit-identical regardless of screen filters");
    assert!(out_on.2 != out_off.2, "window-res read_output() must visibly reflect active screen filters");
}

#[test]
fn affect_ui_controls_whether_ui_overlay_is_filtered() {
    let mut h = Headless::new(cfg(64, 36), 4).unwrap();
    h.renderer.settings = Settings::pixel_art();
    let draw = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.rect(Vec2::ZERO, Vec2::new(64.0, 36.0), Color::rgb8(80, 90, 100)).layer(10);
        // Solid UI sprite block near top-left + UI text glyphs near center.
        f.ui_sprite(Sprite::WHITE, Vec2::new(2.0, 2.0)).scale(8.0, 6.0).tint(Color::rgb8(220, 200, 160));
        f.ui_text(Vec2::new(24.0, 14.0), "UI", Color::rgb8(240, 240, 240));
    };

    // Baseline with filters off.
    h.renderer.settings.screen_filters = ScreenFilters::default();
    draw(&mut h.renderer);
    h.render();
    let (w, ht, baseline) = h.read_output();
    assert_eq!(pixel(w, &baseline, 16, 16), [220, 200, 160, 255], "sanity: UI block drawn");

    // Collect every physical pixel belonging to opaque UI text glyphs in the center region.
    let mut glyph_pixels = Vec::new();
    for y in (14 * 4)..(19 * 4) {
        for x in (24 * 4)..(32 * 4) {
            if pixel(w, &baseline, x, y) == [240, 240, 240, 255] {
                glyph_pixels.push((x, y));
            }
        }
    }
    assert!(glyph_pixels.len() >= 16, "expected rendered UI text glyphs, found {}", glyph_pixels.len());

    // Filters active with affect_ui = false: UI block and UI glyphs must stay bit-identical to baseline.
    let active = ScreenFilters {
        crt_scanlines: 1.0,
        crt_mask: 1.0,
        crt_curvature: 0.6,
        chromatic_aberration: 0.5,
        vignette: 1.0,
        affect_ui: false,
    };
    h.renderer.settings.screen_filters = active;
    draw(&mut h.renderer);
    h.render();
    let (_, _, ui_exempt) = h.read_output();
    for y in (2 * 4)..(8 * 4) {
        for x in (2 * 4)..(10 * 4) {
            assert_eq!(pixel(w, &ui_exempt, x, y), [220, 200, 160, 255], "affect_ui = false must leave UI sprite untouched at ({x}, {y})");
        }
    }
    for &(x, y) in &glyph_pixels {
        assert_eq!(pixel(w, &ui_exempt, x, y), [240, 240, 240, 255], "affect_ui = false must leave UI glyph untouched at ({x}, {y})");
    }
    // Background outside UI IS filtered (corners blacked by curvature).
    assert_eq!(pixel(w, &ui_exempt, w - 1, ht - 1), [0, 0, 0, 255]);

    // Filters active with affect_ui = true: UI glyphs and UI block ARE filtered.
    h.renderer.settings.screen_filters = ScreenFilters { affect_ui: true, ..active };
    draw(&mut h.renderer);
    h.render();
    let (_, _, ui_filtered) = h.read_output();
    let changed_glyphs = glyph_pixels.iter().filter(|&&(x, y)| pixel(w, &ui_filtered, x, y) != [240, 240, 240, 255]).count();
    assert!(
        changed_glyphs > glyph_pixels.len() / 2,
        "affect_ui = true must filter UI glyphs ({changed_glyphs}/{})",
        glyph_pixels.len()
    );
    assert_ne!(pixel(w, &ui_filtered, 16, 16), [220, 200, 160, 255], "affect_ui = true must filter UI sprite");
}

#[derive(Clone, Default)]
struct FlatGame;

impl FlatGame {
    fn init(_: &mut Ctx) -> Self {
        FlatGame
    }
}

impl Game for FlatGame {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(160.0, 90.0));
        frame.rect(Vec2::ZERO, Vec2::new(320.0, 180.0), Color::rgb8(160, 160, 160)).layer(10);
    }
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("voidlith-screen-filters-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn game_cfg() -> Config {
    let mut c = Config::new("screen filters");
    c.gfx = GfxConfig {
        virtual_size: (320, 180),
        max_particles: 64,
        ..Default::default()
    };
    c
}

#[cfg(feature = "debug-overlay")]
#[test]
fn debug_overlay_remains_unaffected_above_screen_filters() {
    let mut h = HeadlessGame::new(&game_cfg(), 4, FlatGame::init).unwrap();
    h.engine.set_tune_panel(true);
    h.step();
    let heading = h.engine.tune_widget_rect("screen filters").expect("F3 panel must draw the 'screen filters' group");
    let (w, _, off_px) = h.read_output();

    // Max out every screen filter including affect_ui = true; debug layer still draws after upscale.
    h.engine.renderer.settings.screen_filters = ScreenFilters {
        crt_scanlines: 1.0,
        crt_mask: 1.0,
        crt_curvature: 1.0,
        chromatic_aberration: 1.0,
        vignette: 1.0,
        affect_ui: true,
    };
    h.step();
    let (_, _, on_px) = h.read_output();

    let x0 = heading.min.x.ceil() as u32;
    let y0 = heading.min.y.ceil() as u32;
    let x1 = (heading.min.x + heading.size.x).floor() as u32;
    let y1 = (heading.min.y + heading.size.y).floor() as u32;
    assert!(x1 > x0 + 20 && y1 > y0 + 4, "heading rect too small: {heading:?}");
    for y in y0..y1 {
        for x in x0..x1 {
            assert_eq!(
                pixel(w, &on_px, x, y),
                pixel(w, &off_px, x, y),
                "debug overlay pixel ({x}, {y}) must remain razor sharp and untouched above screen filters"
            );
        }
    }
}

#[cfg(feature = "debug-overlay")]
#[test]
fn f3_tuning_visits_and_json_round_trips_all_screen_filters() {
    let dir = ScratchDir::new("tuning");
    let path = dir.0.join("game.json");
    std::fs::write(
        &path,
        r#"{
  "settings": {
    "screen_filters.crt_scanlines": 0.4,
    "screen_filters.crt_mask": 0.3,
    "screen_filters.crt_curvature": 0.25,
    "screen_filters.chromatic_aberration": 0.2,
    "screen_filters.vignette": 0.5,
    "screen_filters.affect_ui": false
  }
}"#,
    )
    .unwrap();

    let mut h = HeadlessGame::new(&game_cfg(), 4, FlatGame::init).unwrap();
    h.engine.ctx().load_tuning(&path);
    h.step();
    assert!(h.engine.tuning.errors().is_empty(), "unexpected tuning errors: {:?}", h.engine.tuning.errors());
    assert_eq!(
        h.engine.renderer.settings.screen_filters,
        ScreenFilters {
            crt_scanlines: 0.4,
            crt_mask: 0.3,
            crt_curvature: 0.25,
            chromatic_aberration: 0.2,
            vignette: 0.5,
            affect_ui: false,
        }
    );

    // Open F3 panel, unfold "screen filters", verify all 6 widgets exist, edit & save.
    let click = |h: &mut HeadlessGame<FlatGame>, key: &str| {
        let r = h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("missing widget {key}"));
        let at = r.centre();
        h.engine.input.mouse_window = at;
        h.engine.input.set_mouse_button(MouseButton::Left, true);
        h.step();
        h.engine.input.set_mouse_button(MouseButton::Left, false);
        h.step();
    };
    let type_value = |h: &mut HeadlessGame<FlatGame>, key: &str, text: &str| {
        click(h, key);
        h.engine.input.type_text(text);
        h.step();
        h.engine.input.set_key(Key::Enter, true);
        h.step();
        h.engine.input.set_key(Key::Enter, false);
        h.step();
    };

    h.engine.set_tune_panel(true);
    h.step();
    click(&mut h, "screen filters");
    for key in [
        "screen_filters.crt_scanlines",
        "screen_filters.crt_mask",
        "screen_filters.crt_curvature",
        "screen_filters.chromatic_aberration",
        "screen_filters.vignette",
        "screen_filters.affect_ui",
    ] {
        assert!(h.engine.tune_widget_rect(key).is_some(), "expected widget {key} inside 'screen filters' group");
    }

    type_value(&mut h, "screen_filters.crt_scanlines", "0.75");
    click(&mut h, "screen_filters.affect_ui");
    click(&mut h, "save");

    // Reload saved JSON into a fresh engine and verify full round-trip.
    let mut reloaded = HeadlessGame::new(&game_cfg(), 4, FlatGame::init).unwrap();
    reloaded.engine.ctx().load_tuning(&path);
    reloaded.step();
    assert!(reloaded.engine.tuning.errors().is_empty(), "{:?}", reloaded.engine.tuning.errors());
    assert_eq!(
        reloaded.engine.renderer.settings.screen_filters,
        ScreenFilters {
            crt_scanlines: 0.75,
            crt_mask: 0.3,
            crt_curvature: 0.25,
            chromatic_aberration: 0.2,
            vignette: 0.5,
            affect_ui: true,
        }
    );
}

#[test]
fn engine_shader_hot_reload_recompiles_upscale_with_screen_filters() {
    let dir = ScratchDir::new("hot-reload");
    let src_shaders = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(&src_shaders).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dir.0.join(entry.file_name())).unwrap();
    }

    let mut h = HeadlessGame::new(&game_cfg(), 4, FlatGame::init).unwrap();
    h.engine.hot_reload.enabled = true;
    h.engine.renderer.set_engine_shader_dir(Some(dir.0.clone()));
    h.engine.renderer.settings.screen_filters = ScreenFilters {
        crt_scanlines: 0.6,
        vignette: 0.5,
        ..Default::default()
    };
    h.step();
    let (w, ht, before) = h.read_output();
    let c_before = pixel(w, &before, w / 2, ht / 2);
    assert!(c_before[0] > 50 && c_before[1] > 50 && c_before[2] > 50, "baseline grey center: {c_before:?}");

    // Edit upscale.wgsl on disk so the active filter path outputs red only, and let HotReload pick it up.
    let upscale_path = dir.0.join("upscale.wgsl");
    let text = std::fs::read_to_string(&upscale_path).unwrap();
    assert!(text.contains("return vec4f(color, 1.0);"));
    std::fs::write(&upscale_path, text.replacen("return vec4f(color, 1.0);", "return vec4f(color.r, 0.0, 0.0, 1.0);", 1)).unwrap();

    for _ in 0..31 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "shader reload errors: {:?}", h.engine.renderer.shader_errors());
    let (_, _, after) = h.read_output();
    let c_after = pixel(w, &after, w / 2, ht / 2);
    assert!(c_after[0] > 50 && c_after[1] == 0 && c_after[2] == 0, "expected reloaded upscale.wgsl to tint red, got {c_after:?}");
}
