//! Raster effects pass & presets integration tests (SPEC §9.9).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::custom::Stage;
use voidlith::gfx::raster::{RasterPreset, RasterRow};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    static HOT_RELOAD_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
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

fn cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    }
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn direct_row_shift_displaces_by_exact_whole_pixels_and_tint_modulates_colors() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let bar = solid(&mut h, 4, H, [200, 200, 200]);

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        // Vertical grey bar spanning x = 20..24 across all virtual rows.
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        // Row 10: shift right by +6 px, keep colour.
        f.raster_row(10, 6.0, Color::WHITE);
        // Row 14: shift left by -5 px, keep colour.
        f.raster_row(14, -5.0, Color::WHITE);
        // Row 18: fractional shift +3.2 rounds to +3 whole pixels; tint red-only.
        f.raster_row(18, 3.2, Color::linear(1.0, 0.0, 0.0));
        // Row 22: direct RasterRow override shifted +2 and tinted green-only.
        f.set_raster_row(22, RasterRow::new(2.0, Color::linear(0.0, 1.0, 0.0)));
        // Out-of-bounds row must be ignored safely without panicking.
        f.raster_row(H + 100, 12.0, Color::WHITE);
    }
    h.render();
    let img = h.renderer.read_final();

    // Unshifted reference row 6: bar is strictly at x = 20..24.
    for x in 0..W {
        let expected = if (20..24).contains(&x) { [200, 200, 200] } else { [0, 0, 0] };
        assert_eq!(rgb(&img, x, 6), expected, "unshifted row 6 at x={x}");
    }

    // Row 10 shifted +6 -> bar is strictly at x = 26..30.
    for x in 0..W {
        let expected = if (26..30).contains(&x) { [200, 200, 200] } else { [0, 0, 0] };
        assert_eq!(rgb(&img, x, 10), expected, "row 10 (+6) at x={x}");
    }

    // Row 14 shifted -5 -> bar is strictly at x = 15..19.
    for x in 0..W {
        let expected = if (15..19).contains(&x) { [200, 200, 200] } else { [0, 0, 0] };
        assert_eq!(rgb(&img, x, 14), expected, "row 14 (-5) at x={x}");
    }

    // Row 18 shifted +3.2 (rounds to +3) and tinted red -> bar at x = 23..27, red only.
    for x in 0..W {
        let expected = if (23..27).contains(&x) { [200, 0, 0] } else { [0, 0, 0] };
        assert_eq!(rgb(&img, x, 18), expected, "row 18 (+3, red tint) at x={x}");
    }

    // Row 22 shifted +2 and tinted green -> bar at x = 22..26, green only.
    for x in 0..W {
        let expected = if (22..26).contains(&x) { [0, 200, 0] } else { [0, 0, 0] };
        assert_eq!(rgb(&img, x, 22), expected, "row 22 (+2, green tint) at x={x}");
    }
}

#[test]
fn waterline_preset_mirrors_rows_above_waterline_with_optional_wave_and_tint() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    // Two distinct 4-row horizontal bands above waterline y = 24:
    // - rows 20..24: bright red
    // - rows 16..20: bright blue
    let red_band = solid(&mut h, 16, 4, [220, 0, 0]);
    let blue_band = solid(&mut h, 16, 4, [0, 0, 220]);

    // 1. Crisp still mirror (amplitude 0, white tint).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(blue_band, Vec2::new(24.0, 16.0)).layer(10);
        f.sprite(red_band, Vec2::new(24.0, 20.0)).layer(10);
        f.raster(RasterPreset::waterline(24));
    }
    h.render();
    let img = h.renderer.read_final();

    // Above waterline: untouched.
    assert_eq!(rgb(&img, 30, 18), [0, 0, 220], "blue band above waterline");
    assert_eq!(rgb(&img, 30, 22), [220, 0, 0], "red band above waterline");
    // Immediately below waterline (rows 24..28) mirrors rows 23..20 (red).
    for vy in 24..28 {
        assert_eq!(rgb(&img, 30, vy), [220, 0, 0], "mirrored red at vy={vy}");
    }
    // Further below (rows 28..32) mirrors rows 19..16 (blue).
    for vy in 28..32 {
        assert_eq!(rgb(&img, 30, vy), [0, 0, 220], "mirrored blue at vy={vy}");
    }
    // Deeper still (rows 32..48) mirrors black sky above row 16.
    assert_eq!(rgb(&img, 30, 36), [0, 0, 0], "mirrored black sky at vy=36");

    // 2. Waterline with tint and ripple wave: tinted reflection + horizontal shift below waterline.
    h.renderer.set_time(0, 0.0, 60.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(red_band, Vec2::new(24.0, 20.0)).layer(10);
        f.raster(RasterPreset::Waterline {
            y: 24,
            amplitude: 4.0,
            wavelength: 8.0,
            speed: 0.0,
            tint: Color::linear(0.5, 0.5, 1.0),
        });
    }
    h.render();
    let rippled = h.renderer.read_final();

    // Above waterline: untinted & unshifted.
    assert_eq!(rgb(&rippled, 24, 22), [220, 0, 0]);
    assert_eq!(rgb(&rippled, 23, 22), [0, 0, 0]);
    // At vy = 26 (d = 2, quarter wavelength of 8 -> sin(pi/2) = +1.0 -> shift +4 px):
    // Red band originally x=24..40 shifts to x=28..44 and dims to half linear red!
    assert_eq!(rgb(&rippled, 26, 26), [0, 0, 0], "shifted right past x=26");
    let shifted_px = rgb(&rippled, 30, 26);
    assert!(
        shifted_px[0] > 100 && shifted_px[0] < 180 && shifted_px[1] == 0 && shifted_px[2] == 0,
        "tinted mirrored red at (30, 26): {shifted_px:?}"
    );
    assert_eq!(rgb(&rippled, 42, 26), shifted_px, "shifted band reaches x=42");
}

#[test]
fn wave_and_heat_shimmer_compose_with_direct_writes_and_snap_strictly_to_palette() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::hex(0x1a1c2c);
    h.renderer.settings.sky_bottom = Color::hex(0x3b5dc9);
    let palette_hex = [
        0x1a1c2c, 0x5d275d, 0xb13e53, 0xef7d57, 0xffcd75, 0xa7f070, 0x38b764, 0x257179, 0x29366f, 0x3b5dc9, 0x41a6f6, 0x73eff7, 0xf4f4f4,
    ];
    let pal = Palette::from_hex(&palette_hex);
    let allowed: Vec<[u8; 3]> = palette_hex.iter().map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]).collect();
    h.renderer.set_palette(Some(pal));
    let bar = solid(&mut h, 4, H, [244, 244, 244]);

    // 1. Wave at t=0: amplitude=4, wavelength=16, speed=1, phase=0.
    //    At vy=4: sin(2π * 4/16) = +1 => shift = +4.
    //    Compose a direct +2 shift and warm tint on row 4 => total shift = +6!
    h.renderer.set_time(0, 0.0, 60.0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        f.raster(RasterPreset::wave(4.0, 16.0, 1.0));
        f.raster_row(4, 2.0, Color::linear(1.0, 0.6, 0.3));
        f.raster(RasterPreset::HeatShimmer {
            strength: 3.0,
            wavelength: 10.0,
            speed: 2.0,
            y_start: 28,
            y_end: 44,
        });
        // Compose multiplicative tint via raster_rows over rows 32..36.
        f.raster_rows(|vy, row| {
            if (32..36).contains(&vy) {
                row.tint[0] *= 0.8;
                row.tint[1] *= 0.4;
                row.tint[2] *= 0.2;
            }
        });
    }
    h.render();
    let img_t0 = h.renderer.read_final();

    // Every single output pixel MUST belong strictly to the active palette (Rule R2).
    for y in 0..H {
        for x in 0..W {
            let px = rgb(&img_t0, x, y);
            assert!(allowed.contains(&px), "off-palette pixel {px:?} at ({x}, {y})");
        }
    }

    // Row 0: sin(0) = 0, outside heat shimmer -> bar remains at x = 20..24 (white = 0xf4f4f4).
    assert_eq!(rgb(&img_t0, 21, 0), [0xf4, 0xf4, 0xf4], "row 0 bar unshifted at x=21");
    assert_ne!(rgb(&img_t0, 26, 0), [0xf4, 0xf4, 0xf4], "row 0 has no bar at x=26");

    // Row 4: Wave (+4) + direct (+2) = +6 -> bar moves from x=20..24 to x=26..30, warm-tinted (no longer pure white).
    assert_ne!(rgb(&img_t0, 21, 4), [0xf4, 0xf4, 0xf4], "row 4 bar moved off x=21");
    let warm_bar = rgb(&img_t0, 27, 4);
    assert!(
        warm_bar[0] > warm_bar[2] && warm_bar != [0xf4, 0xf4, 0xf4],
        "row 4 bar at x=27 is warm-tinted and quantized: {warm_bar:?}"
    );

    // Row 12: sin(2π * 12/16) = -1 -> shift = -4 -> bar moves to x=16..20.
    assert_eq!(rgb(&img_t0, 17, 12), [0xf4, 0xf4, 0xf4], "row 12 bar shifted left to x=17");

    // 2. HeatShimmer alone respects [y_start, y_end) and animates with simulated time.
    let render_shimmer = |h: &mut Headless, tick: u64| {
        h.renderer.set_time(tick, 0.0, 60.0);
        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
            f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
            f.raster(RasterPreset::HeatShimmer {
                strength: 4.0,
                wavelength: 8.0,
                speed: 2.0,
                y_start: 20,
                y_end: 40,
            });
        }
        h.render();
        h.renderer.read_final()
    };
    let s0 = render_shimmer(&mut h, 0);
    let s1 = render_shimmer(&mut h, 15);
    // Rows above y_start (e.g. row 10) and at/after y_end (e.g. row 42) are untouched.
    for x in 0..W {
        assert_eq!(rgb(&s0, x, 10), rgb(&s1, x, 10), "row 10 outside shimmer range changed at x={x}");
        assert_eq!(rgb(&s0, x, 42), rgb(&s1, x, 42), "row 42 outside shimmer range changed at x={x}");
    }
    // Rows inside [20, 40) actually displace and animate across time.
    let shimmer_diffs = (20..40).flat_map(|y| (12..32).map(move |x| (x, y))).filter(|&(x, y)| rgb(&s0, x, y) != rgb(&s1, x, y)).count();
    assert!(shimmer_diffs > 10, "HeatShimmer should animate rows in [20, 40) across time; diffs={shimmer_diffs}");
}

#[test]
fn inactive_frame_skips_raster_pass_with_zero_gpu_time_and_bit_identical_output() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.gpu_timings = true;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let bar = solid(&mut h, 6, H, [180, 140, 220]);

    // Check pass order in `gpu_times`: "raster" sits between "distort" and "quantize".
    let names: Vec<&str> = h.renderer.gpu_times.passes().iter().map(|p| p.name).collect();
    let distort_idx = names.iter().position(|&n| n == "distort").expect("distort timer row");
    let raster_idx = names.iter().position(|&n| n == "raster").expect("raster timer row");
    let quantize_idx = names.iter().position(|&n| n == "quantize").expect("quantize timer row");
    assert!(distort_idx < raster_idx && raster_idx < quantize_idx, "expected distort < raster < quantize, got {names:?}");

    // 1. Baseline inactive frame.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        assert!(!f.has_raster());
    }
    h.render();
    let baseline = h.renderer.read_final();
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[raster_idx].mean_ms, 0.0, "inactive frame must report 0.000 ms for raster");

    // 2. Active raster frame changes output.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        f.raster(RasterPreset::wave(5.0, 12.0, 0.0));
        f.raster_row(8, 3.0, Color::linear(0.5, 1.0, 0.5));
        assert!(f.has_raster());
    }
    h.render();
    let active_img = h.renderer.read_final();
    assert_ne!(active_img.2, baseline.2, "active raster frame must differ from baseline");
    // Drain the active frame's in-flight GPU timestamp readback before resetting for step 3.
    h.renderer.flush_gpu_times();

    // 3. Subsequent inactive frame clears raster state completely: bit-identical output & 0.000 ms.
    h.renderer.gpu_times.reset();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        assert!(!f.has_raster());
    }
    h.render();
    let after = h.renderer.read_final();
    assert_eq!(after.2, baseline.2, "inactive frame after active raster frame must be bit-identical to baseline");
    h.renderer.flush_gpu_times();
    assert_eq!(h.renderer.gpu_times.passes()[raster_idx].mean_ms, 0.0, "subsequent inactive frame must report 0.000 ms for raster");
}

#[test]
fn before_quantize_custom_pass_reads_rasterized_lit_image() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let bar = solid(&mut h, 4, H, [200, 200, 200]);
    let drop_blue = h
        .renderer
        .custom_pass_wgsl(
            "drop_blue.wgsl",
            "fn custom(in: PassIn) -> vec4f {\n    return vec4f(in.color.r, in.color.g, 0.0, in.color.a);\n}\n",
            Stage::BeforeQuantize,
            &[],
        )
        .unwrap();

    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        f.raster_row(12, 8.0, Color::WHITE);
        f.pass(drop_blue);
    }
    h.render();
    let img = h.renderer.read_final();
    // Row 12 shifted +8 -> x = 28..32, then BeforeQuantize dropped blue -> yellow [200, 200, 0].
    assert_eq!(rgb(&img, 29, 12), [200, 200, 0], "BeforeQuantize must see raster-shifted lit image");
    assert_eq!(rgb(&img, 21, 12), [0, 0, 0], "original bar location on row 12 is empty");
}

struct TempShaders(PathBuf);

impl TempShaders {
    fn copy_engine(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("voidlith-raster-hr-{tag}-{}-{n}", std::process::id()));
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
struct RasterReloadGame {
    bar: Sprite,
}

impl RasterReloadGame {
    fn init(ctx: &mut Ctx) -> Self {
        let dir = HOT_RELOAD_DIR.with(|c| c.borrow().clone().expect("HOT_RELOAD_DIR set"));
        ctx.hot_reload.enabled = true;
        ctx.gfx.set_engine_shader_dir(Some(dir));
        ctx.gfx.settings.lighting = false;
        ctx.gfx.settings.sky_top = Color::BLACK;
        ctx.gfx.settings.sky_bottom = Color::BLACK;
        let px: Vec<u8> = (0..4 * H).flat_map(|_| [200u8, 200, 200, 255]).collect();
        let bar = ctx.gfx.add_sprite(4, H, &px, None, (0, 0)).unwrap();
        RasterReloadGame { bar }
    }
}

impl Game for RasterReloadGame {

    fn update(&mut self, _ctx: &mut Ctx) {}

    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(self.bar, Vec2::new(20.0, 0.0)).layer(10);
        f.raster_row(12, 4.0, Color::WHITE);
    }
}

#[test]
fn raster_shader_hot_reloads_cleanly() {
    let dir = TempShaders::copy_engine("raster");
    HOT_RELOAD_DIR.with(|c| *c.borrow_mut() = Some(dir.0.clone()));
    let mut config = Config::new("raster_hot_reload");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, RasterReloadGame::init).unwrap();
    h.engine.hot_reload.enabled = true;
    h.step();

    // Baseline: bar shifted +4 to x = 24..28 in neutral grey.
    let before = h.engine.renderer.read_final();
    assert_eq!(rgb(&before, 25, 12), [200, 200, 200]);

    // Edit raster.wgsl to drop green channel and step enough frames for HotReload to pick it up.
    let path = dir.0.join("raster.wgsl");
    let orig = std::fs::read_to_string(&path).unwrap();
    let edited = orig.replacen(
        "return vec4f(c.rgb * row.tint_shift.rgb, c.a);",
        "return vec4f(c.r * row.tint_shift.r, 0.0, c.b * row.tint_shift.b, c.a);",
        1,
    );
    assert_ne!(orig, edited, "expected return line in raster.wgsl");
    std::fs::write(&path, &edited).unwrap();
    for _ in 0..32 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "unexpected reload errors: {:?}", h.engine.renderer.shader_errors());
    let after = h.engine.renderer.read_final();
    assert_eq!(rgb(&after, 25, 12), [200, 0, 200], "reloaded raster.wgsl should drop green while keeping +4 shift");

    // Syntax error in raster.wgsl keeps the last working pipeline and reports raster.wgsl.
    std::fs::write(&path, "fn broken( {").unwrap();
    for _ in 0..32 {
        h.step();
    }
    let errs = h.engine.renderer.take_shader_errors();
    assert!(errs.iter().any(|e| e.contains("raster.wgsl")), "expected raster.wgsl error, got {errs:?}");
    let kept = h.engine.renderer.read_final();
    assert_eq!(rgb(&kept, 25, 12), [200, 0, 200], "broken reload must keep previous raster pipeline");
}

#[test]
fn steady_state_raster_recording_performs_zero_heap_allocations() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    h.renderer.settings.lighting = false;
    let bar = solid(&mut h, 4, H, [200, 200, 200]);

    let record_active = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
        f.raster(RasterPreset::wave(3.0, 12.0, 1.5));
        f.raster(RasterPreset::heat_shimmer(2.0));
        f.raster(RasterPreset::Waterline {
            y: 28,
            amplitude: 2.0,
            wavelength: 6.0,
            speed: 1.0,
            tint: Color::linear(0.7, 0.85, 1.0),
        });
        f.raster_row(5, 4.0, Color::linear(1.0, 0.8, 0.6));
        f.set_raster_row(6, RasterRow::new(-2.0, Color::WHITE).with_src_y(4.0));
        f.raster_rows(|vy, row| {
            if vy < 4 {
                row.shift_x += 1.0;
            }
        });
    };
    let record_inactive = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bar, Vec2::new(20.0, 0.0)).layer(10);
    };

    // Warm-up.
    record_active(&mut h.renderer);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..10 {
        if i % 2 == 0 {
            record_active(&mut h.renderer);
        } else {
            record_inactive(&mut h.renderer);
        }
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "steady-state raster recording allocated {} times", after - before);
}

#[test]
fn subpixel_vertical_camera_pan_does_not_leave_bottom_row_unshifted() {
    let mut h = Headless::new(cfg(), 2).unwrap();
    h.renderer.settings.lighting = false;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    let fill = solid(&mut h, W, H + 4, [200, 200, 200]);

    {
        let mut f = h.renderer.begin_frame();
        // Fractional vertical camera remainder (`cam_frac.y = 0.75`) pulls internal row `guard + H`
        // into the bottom visible output row during upscale.
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5 + 0.75));
        f.sprite(fill, Vec2::new(0.0, 0.0)).layer(10);
        // Tint every virtual row strictly red-only.
        f.raster_rows(|_, row| {
            row.tint = [1.0, 0.0, 0.0];
        });
    }
    h.render();
    let (ow, oh, out) = h.read_output();
    // Bottom-most upscaled row must remain tinted red-only (no un-tinted grey seam from guard row).
    let bottom_y = oh - 1;
    let idx = ((bottom_y * ow + ow / 2) * 4) as usize;
    assert!(out[idx] > 150 && out[idx + 1] < 10 && out[idx + 2] < 10, "bottom row leaked untinted guard pixel: {:?}", &out[idx..idx + 3]);
}
