//! Integration tests for `GfxConfig::headless_test`, `HeadlessGame` driver helpers,
//! rendered-frame image diffing, and Virtual Frame vs Player Output HUD capture.

use voidlith::engine::Engine;
use voidlith::gfx::gpu::Gpu;
use voidlith::gfx::translucent::Blend;
use voidlith::headless::{
    ColorBounds, GoldenOptions, Headless, HeadlessGame, PixelRect, assert_golden_png, assert_not_blank, assert_region_color_bounds, capture_output, diff_png, diff_rgba, region_stats,
};
use voidlith::prelude::*;

#[test]
fn headless_test_preset_is_compact_and_renders_in_headless_and_headless_game() {
    let cfg = GfxConfig::headless_test((64, 36));
    let compact = GfxConfig::compact();
    assert_eq!(cfg.virtual_size, (64, 36));
    assert!(cfg.guard < compact.guard);
    assert!(cfg.max_sprites < compact.max_sprites);
    assert!(cfg.max_particles < compact.max_particles);
    assert!(cfg.max_lights < compact.max_lights);
    assert!(cfg.atlas_page_size < compact.atlas_page_size);
    assert_eq!(cfg.atlas_pages, 1);
    assert!(cfg.max_material_sprites > 0, "headless_test keeps custom materials usable");
    assert!(cfg.max_streaks > 0, "headless_test keeps streak particles usable");
    assert!(!cfg.track_palette_colors);

    // Boots and renders cleanly in `Headless` with zero dropped commands.
    let mut h = Headless::new(cfg.clone(), 1).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(Sprite::WHITE, Vec2::new(10.0, 10.0)).scale(8.0, 8.0).tint(Color::rgb8(255, 40, 40));
        f.sprite(Sprite::WHITE, Vec2::new(24.0, 10.0)).scale(8.0, 8.0).translucent(Blend::Alpha).opacity(0.5);
        f.light(Light::point(Vec2::new(20.0, 18.0), 40.0));
        f.ui_text(Vec2::new(2.0, 2.0), "OK", Color::WHITE);
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 0);
    let (w, hh, px) = h.renderer.read_final();
    assert_eq!((w, hh), (64, 36));
    assert_not_blank(w, hh, &px).expect("rendered Virtual Frame must not be blank");

    // Also boots and steps cleanly in `HeadlessGame`.
    #[derive(Clone)]
    struct Dot;
    impl Game for Dot {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(32.0, 18.0));
            f.sprite(Sprite::WHITE, Vec2::new(16.0, 16.0)).scale(4.0, 4.0).tint(Color::rgb8(40, 220, 80));
        }
    }
    let mut game_cfg = Config::new("headless_test_smoke");
    game_cfg.gfx = GfxConfig::headless_test((64, 36));
    let mut hg = HeadlessGame::new(&game_cfg, 2, |_| Dot).unwrap();
    hg.engine.hot_reload.enabled = false;
    hg.step();
    assert_eq!(hg.engine.renderer.dropped(), 0);
    let (ow, oh, opx) = hg.read_output();
    assert_eq!((ow, oh), (128, 72));
    assert_not_blank(ow, oh, &opx).expect("rendered Player Output must not be blank");
}

#[derive(Clone, Default)]
struct InteractiveGame {
    player: Vec2,
    jumps: u32,
    jump_releases: u32,
    clicks: Vec<(MouseButton, Vec2, Vec2)>,
    click_releases: u32,
    last_mouse_window: Vec2,
    last_mouse_world: Vec2,
}

impl Game for InteractiveGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_down(Key::D) {
            self.player.x += 2.0;
        }
        if ctx.input.key_pressed(Key::Space) {
            self.jumps += 1;
        }
        if ctx.input.key_released(Key::Space) {
            self.jump_releases += 1;
        }
        self.last_mouse_window = ctx.input.mouse_window;
        self.last_mouse_world = ctx.input.mouse_world;
        for btn in [MouseButton::Left, MouseButton::Right] {
            if ctx.input.mouse_pressed(btn) {
                self.clicks.push((btn, ctx.input.mouse_window, ctx.input.mouse_world));
            }
            if ctx.input.mouse_released(btn) {
                self.click_releases += 1;
            }
        }
    }

    fn draw(&self, f: &mut Frame) {
        // Camera at (32, 18) makes virtual view cover world (0,0)..(64,36).
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(Sprite::WHITE, self.player).scale(4.0, 4.0).tint(Color::rgb8(230, 50, 40));
    }
}

#[test]
fn headless_game_driver_helpers_step_keys_and_mouse_accurately() {
    let mut cfg = Config::new("driver_test");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    // Scale 2 -> output/window size is (128, 72).
    let mut h = HeadlessGame::new(&cfg, 2, |_| InteractiveGame {
        player: Vec2::new(10.0, 10.0),
        ..Default::default()
    })
    .unwrap();
    h.engine.hot_reload.enabled = false;

    // step_ticks advances the exact number of ticks.
    h.step_ticks(3);
    assert_eq!(h.engine.time.tick, 3);

    // hold_key(0) does nothing.
    h.hold_key(Key::D, 0);
    assert_eq!(h.engine.time.tick, 3);
    assert_eq!(h.engine.game.player.x, 10.0);

    // hold_key holds for exactly 5 ticks (+10 px), then releases on the next step.
    h.hold_key(Key::D, 5);
    assert_eq!(h.engine.time.tick, 8);
    assert_eq!(h.engine.game.player.x, 20.0);
    h.step();
    assert_eq!(h.engine.game.player.x, 20.0, "D must be released after hold_key");

    // tap_key delivers one press, then release on next step; back-to-back taps deliver two presses.
    h.tap_key(Key::Space);
    assert_eq!(h.engine.game.jumps, 1);
    assert_eq!(h.engine.game.jump_releases, 0);
    h.step();
    assert_eq!(h.engine.game.jump_releases, 1);
    h.tap_key(Key::Space);
    h.tap_key(Key::Space);
    assert_eq!(h.engine.game.jumps, 3);

    // step_until: already-true predicate returns true with zero extra steps.
    let tick_before = h.engine.time.tick;
    assert!(h.step_until(10, |e| e.game.jumps == 3));
    assert_eq!(h.engine.time.tick, tick_before);

    // step_until: reaches target tick and stops immediately.
    h.engine.input.set_key(Key::D, true);
    let reached = h.step_until(20, |e| e.game.player.x >= 30.0);
    h.engine.input.set_key(Key::D, false);
    assert!(reached);
    assert_eq!(h.engine.game.player.x, 30.0);
    assert_eq!(h.engine.time.tick, tick_before + 5);

    // step_until: times out and returns false after max_ticks.
    let tick_before = h.engine.time.tick;
    assert!(!h.step_until(4, |e| e.game.player.x >= 999.0));
    assert_eq!(h.engine.time.tick, tick_before + 4);

    // move_mouse does not step a tick, and maps window coords (scale=2) to world coords on next step.
    let tick_before = h.engine.time.tick;
    h.move_mouse(Vec2::new(40.0, 24.0));
    assert_eq!(h.engine.time.tick, tick_before);
    h.step();
    assert_eq!(h.engine.game.last_mouse_window, Vec2::new(40.0, 24.0));
    assert_eq!(h.engine.game.last_mouse_world, Vec2::new(20.0, 12.0));

    // click_mouse moves, clicks for 1 tick, and releases on the following tick.
    h.click_mouse(Vec2::new(80.0, 36.0), MouseButton::Left);
    assert_eq!(h.engine.game.clicks.len(), 1);
    assert_eq!(h.engine.game.clicks[0], (MouseButton::Left, Vec2::new(80.0, 36.0), Vec2::new(40.0, 18.0)));
    assert_eq!(h.engine.game.click_releases, 0);
    h.step();
    assert_eq!(h.engine.game.click_releases, 1);

    // Visual assertions against real rendered Virtual Frame and golden PNG round-trip.
    let (vw, vh, vpx) = h.engine.renderer.read_final();
    assert_not_blank(vw, vh, &vpx).unwrap();
    // Player sprite (4x4 red) is at (30, 10)..(34, 14).
    assert_region_color_bounds(vw, vh, &vpx, PixelRect::new(30, 10, 4, 4), ColorBounds::rgb([220, 40, 30], [240, 60, 50])).unwrap();

    let dir = std::env::temp_dir().join(format!("voidlith_driver_golden_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let golden = dir.join("player.png");
    let diff_out = dir.join("player_diff.png");
    assert_golden_png(&golden, vw, vh, &vpx, &GoldenOptions::exact().update_golden(true)).unwrap();
    assert_golden_png(&golden, vw, vh, &vpx, &GoldenOptions::exact().update_golden(false)).unwrap();

    // Move player right and confirm golden mismatch + diff PNG generation.
    h.hold_key(Key::D, 4);
    let (vw2, vh2, vpx2) = h.engine.renderer.read_final();
    let d = diff_rgba((vw2, vh2), &vpx2, (vw, vh), &vpx, 0);
    assert!(d.changed_pixels >= 16, "moving a 4x4 sprite changes at least 16 pixels, got {}", d.changed_pixels);
    let err = assert_golden_png(&golden, vw2, vh2, &vpx2, &GoldenOptions::exact().diff_output(&diff_out).update_golden(false)).unwrap_err();
    assert!(err.contains("mismatch"), "{err}");
    assert!(diff_out.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Clone)]
struct HudGame;

impl Game for HudGame {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(32.0, 18.0));
        // World sprite: green square in the lower-right corner (visible in BOTH Virtual Frame and Player Output).
        f.sprite(Sprite::WHITE, Vec2::new(40.0, 20.0)).scale(8.0, 8.0).tint(Color::rgb8(30, 210, 50));
        // HUD overlay: bright red bar in the top-left corner (visible ONLY in Player Output, NOT in Virtual Frame).
        f.ui_sprite(Sprite::WHITE, Vec2::new(4.0, 4.0)).scale(12.0, 6.0).tint(Color::rgb8(240, 20, 30));
        f.ui_text(Vec2::new(4.0, 12.0), "HUD", Color::WHITE);
        // Debug layer rectangle in window pixels (visible ONLY in Player Output when `debug-overlay` is on).
        f.debug_rect(Vec2::new(40.0, 4.0), Vec2::new(10.0, 6.0), Color::rgb8(20, 40, 240));
    }
}

#[test]
fn virtual_frame_excludes_hud_while_player_output_includes_hud_for_rgba_and_bgra() {
    let mut cfg = Config::new("hud_capture");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    let mut hg = HeadlessGame::new(&cfg, 1, |_| HudGame).unwrap();
    hg.engine.hot_reload.enabled = false;
    hg.step();

    let dir = std::env::temp_dir().join(format!("voidlith_hud_capture_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let virt_path = dir.join("virtual_frame.png");
    let out_path = dir.join("player_output.png");
    hg.save_final(&virt_path).unwrap();
    hg.save_output(&out_path).unwrap();

    // Virtual Frame (save_final) vs Player Output (save_output) must differ in the HUD region.
    let file_diff = diff_png(&out_path, &virt_path, 0).unwrap();
    assert!(
        file_diff.changed_pixels >= 72,
        "HUD bar (12x6 = 72 px) + text must differ between Virtual Frame and Player Output, got {}",
        file_diff.changed_pixels
    );

    let (vw, vh, vpx) = hg.engine.renderer.read_final();
    let (ow, oh, opx) = hg.read_output();
    let hud_rect = PixelRect::new(4, 4, 12, 6);
    let world_rect = PixelRect::new(40, 20, 8, 8);

    // Virtual Frame: dark in HUD rect, bright green in world rect.
    assert_region_color_bounds(vw, vh, &vpx, hud_rect, ColorBounds::rgb([0, 0, 0], [5, 5, 5])).unwrap();
    assert_region_color_bounds(vw, vh, &vpx, world_rect, ColorBounds::rgb([20, 200, 40], [40, 220, 60])).unwrap();

    // Player Output: bright red in HUD rect, bright green in world rect.
    assert_region_color_bounds(ow, oh, &opx, hud_rect, ColorBounds::rgb([230, 10, 20], [250, 30, 40])).unwrap();
    assert_region_color_bounds(ow, oh, &opx, world_rect, ColorBounds::rgb([20, 200, 40], [40, 220, 60])).unwrap();

    // Shared `capture_output` helper used by `VOIDLITH_OUTPUT_SCREENSHOT` works on BOTH
    // Rgba8UnormSrgb and Bgra8UnormSrgb surfaces at 2x scale without swapping R and B channels.
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Bgra8UnormSrgb] {
        let gpu = Gpu::headless().unwrap();
        let mut renderer = Renderer::new(gpu, cfg.gfx.clone(), format).unwrap();
        renderer.settings = Settings::pixel_art();
        let mut engine = Engine::with_audio(renderer, &cfg, voidlith::audio::Audio::silent(), |_| HudGame);
        engine.hot_reload.enabled = false;
        engine.tick();

        let cap_size = (128, 72);
        let cap_rgba = capture_output(&mut engine, cap_size, format);
        let (fw, fh, fpx) = engine.renderer.read_final();
        assert_eq!((fw, fh), (64, 36));
        // Virtual Frame from the same render call still has NO HUD.
        let virt_hud = region_stats(fw, fh, &fpx, hud_rect).unwrap();
        assert!(virt_hud.max_rgba[0] <= 5, "{format:?}: Virtual Frame must exclude HUD, got {:?}", virt_hud.max_rgba);

        // Player Output at 2x scale has the bright RED HUD bar at (8, 8, 24x12) (R high, B low!).
        let out_hud = assert_region_color_bounds(cap_size.0, cap_size.1, &cap_rgba, PixelRect::new(8, 8, 24, 12), ColorBounds::rgb([230, 10, 20], [250, 30, 40])).unwrap();
        assert!(
            out_hud.mean_rgba[0] > 230.0 && out_hud.mean_rgba[2] < 40.0,
            "{format:?}: red/blue channels swapped: {:?}",
            out_hud.mean_rgba
        );
        // World sprite at 2x scale is still bright GREEN at (80, 40, 16x16).
        assert_region_color_bounds(cap_size.0, cap_size.1, &cap_rgba, PixelRect::new(80, 40, 16, 16), ColorBounds::rgb([20, 200, 40], [40, 220, 60])).unwrap();
        // Debug layer rect in window pixels at (40, 4, 10x6) is bright BLUE in Player Output (when debug-overlay is enabled)
        // and absent from the Virtual Frame.
        #[cfg(feature = "debug-overlay")]
        {
            assert_region_color_bounds(cap_size.0, cap_size.1, &cap_rgba, PixelRect::new(40, 4, 10, 6), ColorBounds::rgb([10, 30, 230], [30, 50, 250])).unwrap();
            let virt_dbg = region_stats(fw, fh, &fpx, PixelRect::new(20, 2, 5, 3)).unwrap();
            assert!(virt_dbg.max_rgba[2] <= 5, "{format:?}: Virtual Frame must exclude debug layer, got {:?}", virt_dbg.max_rgba);
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}
