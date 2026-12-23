//! Built-in HDR Feedback pass, presets, F3 `"post"` tuning, and shader hot-reload tests
//!.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, Feedback, FeedbackBlend};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static HOT_RELOAD_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static TUNING_PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const W: u32 = 64;
const H: u32 = 48;
const GUARD: u32 = 8;

fn cfg() -> GfxConfig {
    GfxConfig { virtual_size: (W, H), guard: GUARD, max_sprites: 128, max_particles: 64, ..Default::default() }
}

fn headless() -> Headless {
    Headless::new(cfg(), 1).unwrap()
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn srgb8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn close(got: [u8; 3], want: [u8; 3], what: &str) {
    let off = got.iter().zip(want).map(|(&g, w)| (g as i32 - w as i32).abs()).max().unwrap();
    assert!(off <= 3, "{what}: got {got:?}, want {want:?}");
}

#[test]
fn feedback_off_skips_pass_with_zero_gpu_time_and_bit_identical_output() {
    let mut h = headless();
    h.renderer.settings.gpu_timings = true;
    let bar = solid(&mut h, 8, 8, [210, 130, 80]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Check pass order in `gpu_times`: "raster" < "feedback" < "quantize".
    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let raster_idx = names.iter().position(|&n| n == "raster").expect("raster timer row");
    let fb_idx = names.iter().position(|&n| n == "feedback").expect("feedback timer row");
    let quant_idx = names.iter().position(|&n| n == "quantize").expect("quantize timer row");
    assert!(raster_idx < fb_idx && fb_idx < quant_idx, "expected raster < feedback < quantize, got {names:?}");

    // Default Settings::feedback is Feedback::off().
    assert_eq!(h.renderer.settings.feedback, Feedback::off());

    // Frame 1 & Frame 2 with Feedback::off(): zero GPU time, FrameHistory untouched.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bar, Vec2::new(16.0, 16.0)).layer(1);
    }
    h.render();
    let baseline1 = h.renderer.read_final();
    assert_eq!(
        h.renderer.read_buffer(BufferView::FrameHistory).2.as_chunks::<4>().0.iter().find(|p| p[..3] != [0, 0, 0]),
        None,
        "Feedback::off() must not trigger Frame History capture"
    );

    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bar, Vec2::new(16.0, 16.0)).layer(1);
    }
    h.render();
    let baseline2 = h.renderer.read_final();
    assert_eq!(baseline1.2, baseline2.2, "Feedback::off() output is bit-identical across frames");
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[fb_idx].mean_ms, 0.0, "Feedback::off() must report 0.000 ms");

    // Frame 3 & 4: enable echo, verify output changes, then turn off again and verify 0.000 ms + bit-identical.
    h.renderer.settings.feedback = Feedback::echo(0.5);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bar, Vec2::new(16.0, 16.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();
    assert_ne!(px(&h.renderer.read_final(), 20, 20), [0, 0, 0], "echo carried frame 3 into frame 4");
    h.renderer.flush_gpu_times();

    h.renderer.settings.feedback = Feedback::off();
    h.renderer.gpu_times.reset();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bar, Vec2::new(16.0, 16.0)).layer(1);
    }
    h.render();
    let after = h.renderer.read_final();
    assert_eq!(after.2, baseline1.2, "turning Feedback off returns bit-identical output");
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[fb_idx].mean_ms, 0.0, "turning Feedback off returns to 0.000 ms");
}

#[test]
fn echo_carries_and_decays_cleanly_across_three_frames_and_keeps_static_sprite_steady() {
    let mut h = headless();
    h.renderer.settings.feedback = Feedback::echo(0.5);
    let white = solid(&mut h, 8, 8, [255, 255, 255]);
    let static_spr = solid(&mut h, 8, 8, [200, 100, 50]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // Frame 1: draw moving white sprite at (10, 10) and static sprite at (40, 10).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(white, Vec2::new(10.0, 10.0)).layer(1);
        f.sprite(static_spr, Vec2::new(40.0, 10.0)).layer(1);
    }
    h.render();
    let img1 = h.renderer.read_final();
    close(px(&img1, 14, 14), [255, 255, 255], "frame 1 white sprite");
    close(px(&img1, 44, 14), [200, 100, 50], "frame 1 static sprite");

    // Frame 2: white sprite removed, static sprite stays.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(static_spr, Vec2::new(40.0, 10.0)).layer(1);
    }
    h.render();
    let img2 = h.renderer.read_final();
    let w2 = srgb8(0.5);
    close(px(&img2, 14, 14), [w2, w2, w2], "frame 2 echoes at 0.5 linear");
    close(px(&img2, 44, 14), [200, 100, 50], "frame 2 static sprite remains at 100% brightness");

    // Frame 3: white sprite still gone -> 0.25 linear recursively.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(static_spr, Vec2::new(40.0, 10.0)).layer(1);
    }
    h.render();
    let img3 = h.renderer.read_final();
    let w3 = srgb8(0.25);
    close(px(&img3, 14, 14), [w3, w3, w3], "frame 3 echoes recursively at 0.25 linear");
    close(px(&img3, 44, 14), [200, 100, 50], "frame 3 static sprite still at 100%");
}

#[test]
fn bright_trails_gates_on_luminance_keeps_static_bright_stable_and_supports_tint_and_add() {
    let mut h = headless();
    let bright = solid(&mut h, 6, 6, [255, 255, 255]);
    let dim = solid(&mut h, 6, 6, [90, 90, 90]); // linear ~0.104 << threshold 0.6
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    h.renderer.settings.feedback = Feedback::bright_trails(0.6, 0.7).with_tint(Color::linear(1.0, 0.5, 0.25));

    // Frame 1: moving bright sprite at (8, 10), moving dim sprite at (26, 10), static bright at (44, 10).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bright, Vec2::new(8.0, 10.0)).layer(1).emissive(1.0);
        f.sprite(dim, Vec2::new(26.0, 10.0)).layer(1);
        f.sprite(bright, Vec2::new(44.0, 10.0)).layer(1);
    }
    h.render();

    // Frame 2: moving sprites gone, static bright stays.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(bright, Vec2::new(44.0, 10.0)).layer(1);
    }
    h.render();
    let img2 = h.renderer.read_final();
    // Moving bright pixel had linear 1.0 (unlit emissive doesn't blow out past 1.0 when lighting is off, lum == 1.0 >= 0.6).
    // Wait: with lighting off, emissive adds to albedo in composite -> lum >= 1.0 >= 0.6!
    let trail = px(&img2, 11, 13);
    assert!(trail[0] > 180 && trail[0] > trail[1] && trail[1] > trail[2], "bright sprite leaves warm-tinted trail: {trail:?}");
    assert_eq!(px(&img2, 29, 13), [0, 0, 0], "dim sprite below luminance threshold leaves no trail");
    close(px(&img2, 47, 13), [255, 255, 255], "static bright sprite stays stable under Max blend");

    // Verify Add blend accumulates brightness above single-frame level.
    h.renderer.settings.feedback = Feedback::off();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render(); // 1-frame reset

    let mid_red = solid(&mut h, 6, 6, [150, 0, 0]);
    h.renderer.settings.feedback = Feedback::echo(0.5).with_blend(FeedbackBlend::Add);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(mid_red, Vec2::new(20.0, 20.0)).layer(1);
    }
    h.render();
    let add1 = px(&h.renderer.read_final(), 23, 23)[0];
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(mid_red, Vec2::new(20.0, 20.0)).layer(1);
    }
    h.render();
    let add2 = px(&h.renderer.read_final(), 23, 23)[0];
    assert!(add2 > add1 + 20, "Add blend accumulates brightness on static sprite: frame1={add1}, frame2={add2}");
}

#[test]
fn zoom_displaces_radially_with_crisp_palette_snapping_and_smear_drifts_along_offset() {
    let mut h = headless();
    let palette_hex = [0x000000, 0x202030, 0x506080, 0xa0b0d0, 0xf0f4ff];
    let allowed: Vec<[u8; 3]> = palette_hex.iter().map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    h.renderer.set_palette(Some(Palette::from_hex(&palette_hex)));
    let dot = solid(&mut h, 2, 2, [0xf0, 0xf4, 0xff]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // 1. Feedback::zoom(1.2, 0.8): outward radial displacement around center (0.5, 0.5) = (32, 24).
    // Place 2x2 dot at (42, 23) (+10 px right of center). With zoom=1.2, it maps outward to ~+12 px right -> x=44.
    h.renderer.settings.feedback = Feedback::zoom(1.2, 0.8);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(dot, Vec2::new(42.0, 23.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();
    let zoomed = h.renderer.read_final();
    // Every pixel must strictly belong to the active palette (Rule R2).
    for y in 0..H {
        for x in 0..W {
            assert!(allowed.contains(&px(&zoomed, x, y)), "off-palette pixel {:?} at ({x}, {y})", px(&zoomed, x, y));
        }
    }
    assert_eq!(px(&zoomed, 42, 23), [0, 0, 0], "original dot position cleared after outward zoom");
    assert_ne!(px(&zoomed, 44, 23), [0, 0, 0], "dot echoed radially outward to x=44");

    // 2. Feedback::smear(Vec2::new(4.0, -2.0), 0.8) shifts history by (+4, -2) per frame.
    h.renderer.set_palette(None);
    h.renderer.settings.feedback = Feedback::off();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();

    h.renderer.settings.feedback = Feedback::smear(Vec2::new(4.0, -2.0), 0.8);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(dot, Vec2::new(20.0, 24.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();
    let sm2 = h.renderer.read_final();
    assert_eq!(px(&sm2, 20, 24), [0, 0, 0], "smear moved echo off (20, 24)");
    assert!(px(&sm2, 24, 22)[0] > 150, "smear shifted echo by (+4, -2) to (24, 22): {:?}", px(&sm2, 24, 22));

    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();
    let sm3 = h.renderer.read_final();
    assert!(px(&sm3, 28, 20)[0] > 100, "frame 3 smear shifted echo another (+4, -2) to (28, 20): {:?}", px(&sm3, 28, 20));
}

#[test]
fn world_locked_follows_camera_scroll_screen_locked_stays_anchored_and_teleport_resets() {
    let mut h = headless();
    let marker = solid(&mut h, 4, 4, [240, 200, 40]);
    let edge_spr = solid(&mut h, 6, 6, [60, 220, 90]);
    let cam1 = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    let cam2 = cam1 + Vec2::new(6.0, 3.0);

    // Part A: world_locked = true (echo) follows whole-pixel camera scroll.
    h.renderer.settings.feedback = Feedback::echo(0.5);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
        f.sprite(marker, Vec2::new(24.0, 18.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
    }
    h.render();
    let world_img = h.renderer.read_final();
    // World (25, 19) moved on screen to (19, 16) under cam delta (+6, +3).
    assert!(px(&world_img, 19, 16)[0] > 140, "world-locked echo moved to (19, 16): {:?}", px(&world_img, 19, 16));
    assert_eq!(px(&world_img, 25, 19), [0, 0, 0], "old screen coordinate (25, 19) is empty under world_locked=true");

    // Part B: newly scrolled-in edge (where q is out-of-bounds of previous internal texture) must not darken cur.
    let (iw, _ih) = h.renderer.internal_size();
    let edge_scroll = cam2 + Vec2::new((iw - 20) as f32, 0.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(edge_scroll);
        // Draw green sprite at right side of visible screen (screen x = W - 8).
        let world_x = edge_scroll.x - W as f32 * 0.5 + (W - 8) as f32;
        let world_y = edge_scroll.y - H as f32 * 0.5 + 16.0;
        f.sprite(edge_spr, Vec2::new(world_x, world_y)).layer(1);
    }
    h.render();
    let edge_img = h.renderer.read_final();
    close(px(&edge_img, W - 5, 19), [60, 220, 90], "newly scrolled-in edge under Mix keeps full cur brightness");

    // Part C: camera teleport past internal bounds resets Frame History cleanly (no ghost).
    let teleport_cam = edge_scroll + Vec2::new(iw as f32 + 16.0, 0.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(teleport_cam);
    }
    h.render();
    let tele_img = h.renderer.read_final();
    assert_eq!(px(&tele_img, W - 5, 19), [0, 0, 0], "teleport past internal bounds clears history cleanly");

    // Part D: world_locked = false stays screen-anchored across camera scroll.
    h.renderer.settings.feedback = Feedback::echo(0.5).with_world_locked(false);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam1);
        f.sprite(marker, Vec2::new(24.0, 18.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam2);
    }
    h.render();
    let screen_img = h.renderer.read_final();
    assert!(px(&screen_img, 25, 19)[0] > 140, "screen-locked echo stays at (25, 19): {:?}", px(&screen_img, 25, 19));
    assert_eq!(px(&screen_img, 19, 16), [0, 0, 0], "world-shifted pixel is empty under world_locked=false");
}

#[test]
fn frame_override_applies_for_one_frame_and_non_finite_inputs_sanitize_safely() {
    let mut h = headless();
    let white = solid(&mut h, 8, 8, [255, 255, 255]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);

    // 1. Settings::feedback is off; Frame::feedback enables echo on frames 1 & 2, then frame 3 reverts to off.
    assert_eq!(h.renderer.settings.feedback, Feedback::off());
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(white, Vec2::new(16.0, 16.0)).layer(1);
        f.feedback(Feedback::echo(0.5));
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.feedback(Feedback::echo(0.5));
    }
    h.render();
    let w2 = srgb8(0.5);
    close(px(&h.renderer.read_final(), 20, 20), [w2, w2, w2], "Frame::feedback enables echo while Settings is off");

    // Frame 3: no override -> reverts to Settings::feedback (off) -> black.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
    }
    h.render();
    assert_eq!(px(&h.renderer.read_final(), 20, 20), [0, 0, 0], "next frame without Frame::feedback reverts to Settings::feedback");

    // 2. Settings::feedback is on; Frame::feedback(Feedback::off()) disables it for one frame.
    h.renderer.settings.feedback = Feedback::echo(0.5);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(white, Vec2::new(16.0, 16.0)).layer(1);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.feedback(Feedback::off());
    }
    h.render();
    assert_eq!(px(&h.renderer.read_final(), 20, 20), [0, 0, 0], "Frame::feedback(Feedback::off()) suppresses Settings::feedback");

    // 3. Non-finite inputs sanitize safely (NaN/inf zoom, offset, center, tint, threshold, decay).
    let nasty = Feedback {
        decay: 0.5,
        zoom: f32::NAN,
        center: Vec2::new(f32::INFINITY, f32::NEG_INFINITY),
        offset: Vec2::new(f32::NAN, f32::INFINITY),
        threshold: f32::NAN,
        tint: Color::linear(f32::NAN, f32::INFINITY, -2.0),
        world_locked: true,
        blend: FeedbackBlend::Mix,
    };
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(white, Vec2::new(16.0, 16.0)).layer(1);
        f.feedback(nasty);
    }
    h.render();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.feedback(nasty);
    }
    h.render();
    let img_nasty = h.renderer.read_final();
    // Sanitized tint is (1.0, 1.0, 0.0) -> yellow echo at 0.5 linear, zero NaN artifacts.
    close(px(&img_nasty, 20, 20), [w2, w2, 0], "non-finite inputs sanitize to clean yellow echo");
}

#[derive(Clone)]
struct TuningGame;

impl TuningGame {
    fn init(ctx: &mut Ctx) -> Self {
        if let Some(path) = TUNING_PATH.with(|p| p.borrow().clone()) {
            ctx.load_tuning(path);
        }
        TuningGame
    }
}

impl Game for TuningGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _f: &mut Frame) {}
}

#[test]
fn tuning_json_round_trips_feedback_settings_cleanly() {
    let dir = std::env::temp_dir().join(format!("voidlith-fb-tuning-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("feedback.json");

    std::fs::write(
        &path,
        r##"{
  "settings": {
    "feedback.decay": 0.75,
    "feedback.zoom": 1.05,
    "feedback.offset.x": 2.5,
    "feedback.offset.y": -1.5,
    "feedback.threshold": 0.8,
    "feedback.tint": "#80c0ff",
    "feedback.world_locked": false,
    "feedback.blend": "add"
  }
}"##,
    )
    .unwrap();

    TUNING_PATH.with(|p| *p.borrow_mut() = Some(path.clone()));
    let mut c = Config::new("feedback_tuning");
    c.gfx = GfxConfig { virtual_size: (320, 180), max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&c, 4, TuningGame::init).unwrap();
    h.step();

    assert!(h.engine.tuning.errors().is_empty(), "tuning errors: {:?}", h.engine.tuning.errors());
    let fb = h.engine.renderer.settings.feedback;
    assert_eq!(fb.decay, 0.75);
    assert_eq!(fb.zoom, 1.05);
    assert_eq!(fb.offset, Vec2::new(2.5, -1.5));
    assert_eq!(fb.threshold, 0.8);
    assert_eq!(fb.tint.to_rgb8(), [0x80, 0xc0, 0xff]);
    assert!(!fb.world_locked);
    assert_eq!(fb.blend, FeedbackBlend::Add);

    // Save back from F3 panel and reload to verify exact JSON round-trip.
    #[cfg(feature = "debug-overlay")]
    {
        h.engine.set_tune_panel(true);
        h.step();
        let post_rect = h.engine.tune_widget_rect("post").expect("F3 panel must expose 'post' group");
        let click = |g: &mut HeadlessGame<TuningGame>, at: Vec2| {
            g.engine.input.mouse_window = at;
            g.engine.input.set_mouse_button(MouseButton::Left, true);
            g.step();
            g.engine.input.set_mouse_button(MouseButton::Left, false);
            g.step();
        };
        click(&mut h, post_rect.centre());
        for key in ["feedback.decay", "feedback.zoom", "feedback.offset.x", "feedback.offset.y", "feedback.threshold", "feedback.tint", "feedback.world_locked", "feedback.blend"] {
            assert!(h.engine.tune_widget_rect(key).is_some(), "F3 'post' group missing widget {key}");
        }
        let save_rect = h.engine.tune_widget_rect("save").expect("save button");
        click(&mut h, save_rect.centre());

        let reloaded = HeadlessGame::new(&c, 1, TuningGame::init).unwrap();
        assert!(reloaded.engine.tuning.errors().is_empty(), "reload errors: {:?}", reloaded.engine.tuning.errors());
        let fb2 = reloaded.engine.renderer.settings.feedback;
        assert_eq!(fb2.decay, 0.75);
        assert_eq!(fb2.zoom, 1.05);
        assert_eq!(fb2.offset, Vec2::new(2.5, -1.5));
        assert_eq!(fb2.threshold, 0.8);
        assert_eq!(fb2.tint.to_rgb8(), [0x80, 0xc0, 0xff]);
        assert!(!fb2.world_locked);
        assert_eq!(fb2.blend, FeedbackBlend::Add);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

struct TempShaders(PathBuf);

impl TempShaders {
    fn copy_engine(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-fb-hr-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders"));
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) == Some("wgsl") {
                std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
            }
        }
        Self(dir)
    }
}

impl Drop for TempShaders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct FeedbackReloadGame {
    white: Sprite,
    frame: u32,
}

impl FeedbackReloadGame {
    fn init(ctx: &mut Ctx) -> Self {
        let dir = HOT_RELOAD_DIR.with(|c| c.borrow().clone().expect("HOT_RELOAD_DIR set"));
        ctx.hot_reload.enabled = true;
        ctx.gfx.set_engine_shader_dir(Some(dir));
        ctx.gfx.settings.feedback = Feedback::echo(0.5);
        let px: Vec<u8> = (0..8 * 8).flat_map(|_| [255u8, 255, 255, 255]).collect();
        let white = ctx.gfx.add_sprite(8, 8, &px, None, (0, 0)).unwrap();
        FeedbackReloadGame { white, frame: 0 }
    }
}

impl Game for FeedbackReloadGame {
    fn update(&mut self, _ctx: &mut Ctx) {
        self.frame += 1;
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        if self.frame % 2 == 1 {
            f.sprite(self.white, Vec2::new(20.0, 20.0)).layer(1);
        }
    }
}

#[test]
fn feedback_shader_hot_reloads_cleanly() {
    let dir = TempShaders::copy_engine("feedback");
    HOT_RELOAD_DIR.with(|c| *c.borrow_mut() = Some(dir.0.clone()));
    let mut config = Config::new("feedback_hot_reload");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, FeedbackReloadGame::init).unwrap();
    h.engine.hot_reload.enabled = true;

    // Step twice: frame 1 draws white, frame 2 echoes neutral grey.
    h.step();
    h.step();
    let before = h.engine.renderer.read_final();
    let b = px(&before, 24, 24);
    assert!(b[0] > 150 && b[1] > 150 && b[2] > 150, "baseline echo is grey: {b:?}");

    // Edit feedback.wgsl to zero out green on feedback output.
    let path = dir.0.join("feedback.wgsl");
    let orig = std::fs::read_to_string(&path).unwrap();
    let edited = orig.replacen("return vec4f(out_rgb, cur.a);", "return vec4f(out_rgb.r, 0.0, out_rgb.b, cur.a);", 1);
    assert_ne!(orig, edited, "expected return line in feedback.wgsl");
    std::fs::write(&path, &edited).unwrap();
    for _ in 0..32 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "unexpected reload errors: {:?}", h.engine.renderer.shader_errors());
    // Ensure we land on an echo frame (even frame).
    if h.engine.time.tick % 2 == 1 {
        h.step();
    }
    let after = h.engine.renderer.read_final();
    let a = px(&after, 24, 24);
    assert!(a[0] > 120 && a[1] == 0 && a[2] > 120, "reloaded feedback.wgsl drops green channel: {a:?}");

    // Broken edit keeps last working pipeline and reports feedback.wgsl.
    std::fs::write(&path, "fn broken( {").unwrap();
    for _ in 0..32 {
        h.step();
    }
    let errs = h.engine.renderer.take_shader_errors();
    assert!(errs.iter().any(|e| e.contains("feedback.wgsl")), "expected feedback.wgsl error, got {errs:?}");
    if h.engine.time.tick % 2 == 1 {
        h.step();
    }
    let kept = h.engine.renderer.read_final();
    let k = px(&kept, 24, 24);
    assert!(k[0] > 120 && k[1] == 0 && k[2] > 120, "broken reload keeps previous feedback pipeline: {k:?}");
}

#[test]
fn steady_state_feedback_recording_performs_zero_heap_allocations() {
    let mut h = headless();
    let spr = solid(&mut h, 6, 6, [200, 180, 160]);
    let cam = Vec2::new(W as f32 * 0.5, H as f32 * 0.5);
    h.renderer.settings.feedback = Feedback::echo(0.5);

    // Warm-up.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(spr, Vec2::new(20.0, 20.0)).layer(1);
        f.feedback(Feedback::bright_trails(0.8, 0.7));
    }
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..10 {
        let mut f = h.renderer.begin_frame();
        f.camera(cam);
        f.sprite(spr, Vec2::new(20.0, 20.0)).layer(1);
        if i % 2 == 0 {
            f.feedback(Feedback::smear(Vec2::new(1.0, 0.0), 0.7));
        }
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "steady-state feedback recording allocated {} times", after - before);
}
