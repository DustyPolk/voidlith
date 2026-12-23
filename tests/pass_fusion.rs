//! True-color & distortion-free GPU pass fusion tests.

use voidlith::gfx::custom::{Buf, Stage};
use voidlith::gfx::raster::RasterPreset;
use voidlith::gfx::frame::Distort;
use voidlith::gfx::{BufferView, Feedback, ScreenFilters};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::transition::TransitionLook;
use voidlith::sim::weather::Readings;

const W: u32 = 64;
const H: u32 = 36;
const GUARD: u32 = 8;

fn cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (W, H),
        guard: GUARD,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    }
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2], img.2[i + 3]]
}

fn max_channel_diff(a: &(u32, u32, Vec<u8>), b: &(u32, u32, Vec<u8>)) -> u8 {
    assert_eq!((a.0, a.1), (b.0, b.1), "image dimensions differ");
    assert_eq!(a.2.len(), b.2.len());
    a.2.iter().zip(&b.2).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
}

#[test]
fn true_color_distortion_free_skips_distort_and_quantize_with_and_without_bloom() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize());
    assert_eq!(h.renderer.last_frame_pass_count(), 0);

    let bg = h.renderer.add_sprite(W, H, &[36, 44, 62, 255].repeat((W * H) as usize), None, (0, 0)).unwrap();
    let lamp = h.renderer.add_sprite(6, 6, &[255, 220, 120, 255].repeat(36), None, (3, 3)).unwrap();
    // Identity AfterQuantize custom pass forces Pass 12 (`quantize`) to run so we can compare
    // true-color fast-path pixels against the full quantized pipeline bit-for-bit (within 1/255).
    let identity_after = h
        .renderer
        .custom_pass_wgsl("identity_after.wgsl", "fn custom(in: PassIn) -> vec4f { return in.color; }", Stage::AfterQuantize, &[])
        .unwrap();

    // 1. Without bloom: neither distort nor quantize runs.
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.25, 0.25, 0.30);
    h.renderer.settings.bloom = 0.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::ZERO).layer(1);
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(10).emissive(2.5);
        f.light(Light::point(Vec2::new(32.0, 18.0), 28.0).color(Color::hex(0xffc060)).intensity(2.2));
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort(), "distortion-free frame must skip Pass 10 (distort)");
    assert!(!h.renderer.last_frame_ran_quantize(), "true-color frame must skip Pass 12 (quantize)");
    let fast_no_bloom_passes = h.renderer.last_frame_pass_count();
    assert!(fast_no_bloom_passes > 0);
    let fast_no_bloom_out = h.read_output();
    let fast_no_bloom_final = h.renderer.read_final();
    assert!(
        max_channel_diff(&fast_no_bloom_out, &fast_no_bloom_final) <= 1,
        "read_final() must match read_output() when quantize is skipped (max diff {})",
        max_channel_diff(&fast_no_bloom_out, &fast_no_bloom_final)
    );

    // Compare against full quantize path (no bloom).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::ZERO).layer(1);
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(10).emissive(2.5);
        f.light(Light::point(Vec2::new(32.0, 18.0), 28.0).color(Color::hex(0xffc060)).intensity(2.2));
        f.pass(identity_after);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(h.renderer.last_frame_ran_quantize(), "AfterQuantize custom pass must run Pass 12 (quantize)");
    let full_no_bloom_out = h.read_output();
    assert!(
        max_channel_diff(&fast_no_bloom_out, &full_no_bloom_out) <= 1,
        "true-color fast path (no bloom) must match full quantize path (max diff {})",
        max_channel_diff(&fast_no_bloom_out, &full_no_bloom_out)
    );

    // 2. With bloom ON: neither distort nor quantize runs, and bloom halo matches the distort+bloom path!
    h.renderer.settings.bloom = 0.8;
    h.renderer.settings.bloom_threshold = 0.7;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::ZERO).layer(1);
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(10).emissive(2.5);
        f.light(Light::point(Vec2::new(32.0, 18.0), 28.0).color(Color::hex(0xffc060)).intensity(2.2));
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort(), "bloom without distortion must skip Pass 10 (distort)");
    assert!(!h.renderer.last_frame_ran_quantize(), "true-color bloom frame must skip Pass 12 (quantize)");
    let fast_bloom_out = h.read_output();
    let fast_bloom_final = h.renderer.read_final();
    assert!(
        max_channel_diff(&fast_bloom_out, &fast_bloom_final) <= 1,
        "read_final() must include additive bloom when quantize is skipped (max diff {})",
        max_channel_diff(&fast_bloom_out, &fast_bloom_final)
    );
    // Bloom must visibly brighten halo pixels around the emissive lamp compared to no-bloom.
    let halo_no_bloom = px(&fast_no_bloom_out, 37, 18);
    let halo_bloom = px(&fast_bloom_out, 37, 18);
    assert!(
        halo_bloom[0] > halo_no_bloom[0] + 10,
        "bloom_v_add must brighten halo pixels around emissive lamp: bloom={halo_bloom:?} vs no_bloom={halo_no_bloom:?}"
    );

    // Compare against the full distort + bloom_v + quantize path by placing a zero-strength ring offscreen.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        f.sprite(bg, Vec2::ZERO).layer(1);
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(10).emissive(2.5);
        f.light(Light::point(Vec2::new(32.0, 18.0), 28.0).color(Color::hex(0xffc060)).intensity(2.2));
        f.distort_ring(Vec2::new(-500.0, -500.0), 4.0, 2.0, 0.0);
        f.pass(identity_after);
    }
    h.render();
    assert!(h.renderer.last_frame_ran_distort(), "distortion ring must run Pass 10 (distort)");
    assert!(h.renderer.last_frame_ran_quantize(), "AfterQuantize must run Pass 12 (quantize)");
    let full_bloom_out = h.read_output();
    assert!(
        max_channel_diff(&fast_bloom_out, &full_bloom_out) <= 1,
        "bloom_v_add + HDR upscale must match full bloom_v + distort + quantize path (max diff {})",
        max_channel_diff(&fast_bloom_out, &full_bloom_out)
    );
}

#[test]
fn distort_and_quantize_run_whenever_any_required_feature_is_active() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let solid = h.renderer.add_sprite(8, 8, &[200, 140, 80, 255].repeat(64), None, (4, 4)).unwrap();
    let dmap = h.renderer.add_sprite(8, 8, &[255, 128, 0, 255].repeat(64), None, (4, 4)).unwrap();

    // 1. Distortion sprite activates Pass 10 (`distort`) while Pass 12 (`quantize`) stays skipped.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
        f.distort(dmap, Vec2::new(32.0, 18.0), Distort::map(2.0));
    }
    h.render();
    assert!(h.renderer.last_frame_ran_distort(), "distortion sprite must run Pass 10");
    assert!(!h.renderer.last_frame_ran_quantize(), "true-color distorted frame still skips Pass 12");

    // 2. Wet ground mirror (wetness > 0 && rain.detail >= 0.5) activates Pass 10 (`distort`).
    h.renderer.weather_look.rain.detail = 1.0;
    h.renderer.apply_weather(&mut h.world, Some(&Readings { cover: 0.0, wetness: 1.0, ..Default::default() }), 0);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
    }
    h.render();
    assert!(h.renderer.last_frame_ran_distort(), "wet mirror (g.wet.w > 0.5) must run Pass 10");
    assert!(!h.renderer.last_frame_ran_quantize());

    // Below rain.detail 0.5, wet mirror is off so Pass 10 skips again.
    h.renderer.weather_look.rain.detail = 0.4;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort(), "wet ground without mirror (detail < 0.5) must skip Pass 10");
    h.renderer.apply_weather(&mut h.world, None, 0);

    // 3. Palette activates Pass 12 (`quantize`) while Pass 10 (`distort`) stays skipped.
    h.renderer.set_palette(Some(Palette::from_hex(&[0x101018, 0xe0c080])));
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort(), "palette without distortion must skip Pass 10");
    assert!(h.renderer.last_frame_ran_quantize(), "active palette must run Pass 12");
    let pal_px = px(&h.read_output(), 32, 18);
    assert!(
        pal_px[..3] == [0x10, 0x10, 0x18] || pal_px[..3] == [0xe0, 0xc0, 0x80],
        "quantized pixel must be snapped to palette, got {pal_px:?}"
    );
    h.renderer.set_palette(None);

    // 4. Screen transition activates Pass 12 (`quantize`).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
        f.transition(TransitionLook { fade: 0.5, ..Default::default() });
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(h.renderer.last_frame_ran_quantize(), "active screen transition must run Pass 12");
    let faded_px = px(&h.read_output(), 32, 18);
    assert!(faded_px[0] < 180, "transition fade must darken pixel, got {faded_px:?}");

    // 5. Buffer inspector replaces Pass 12 (`quantize`) and shows `BufferView::Lit` from active `lit[0]`.
    h.renderer.settings.buffer_view = BufferView::Lit;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize(), "inspector replaces Pass 12");
    let lit_live = h.renderer.read_final();
    let lit_read = h.renderer.read_buffer(BufferView::Lit);
    assert!(max_channel_diff(&lit_live, &lit_read) <= 1, "live BufferView::Lit must match read_buffer(Lit)");
    assert_eq!(px(&lit_live, 32, 18)[..3], [200, 140, 80], "BufferView::Lit must read active lit[0] when distort is skipped");
    h.renderer.settings.buffer_view = BufferView::Off;

    // 6. Screen custom pass reading `Buf::Final` activates Pass 12 (`quantize`).
    let screen_reads_final = h
        .renderer
        .custom_pass_wgsl("screen_final.wgsl", "fn custom(in: PassIn) -> vec4f { return final_at(in.scene); }", Stage::Screen, &[Buf::Final])
        .unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(solid, Vec2::new(32.0, 18.0)).layer(5);
        f.pass(screen_reads_final);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(h.renderer.last_frame_ran_quantize(), "Screen custom pass reading Buf::Final must run Pass 12");
    assert_eq!(px(&h.read_output(), 32, 18)[..3], [200, 140, 80]);
}

#[test]
fn raster_feedback_screen_filters_and_save_final_work_when_passes_skipped() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let bar = h.renderer.add_sprite(4, 16, &[220, 80, 60, 255].repeat(64), None, (2, 8)).unwrap();

    // Raster + Feedback + ScreenFilters on a distortion-free true-color frame.
    h.renderer.settings.feedback = Feedback::echo(0.5);
    h.renderer.settings.screen_filters = ScreenFilters {
        vignette: 0.4,
        ..Default::default()
    };
    for step in 0..2 {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(bar, Vec2::new(28.0 + step as f32 * 8.0, 18.0)).layer(5);
        f.raster(RasterPreset::wave(2.0, 8.0, 0.0));
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize());

    // save_final() must produce a valid non-empty PNG matching read_final().
    let path = std::env::temp_dir().join(format!("voidlith-t156-save-final-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    h.save_final(&path).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
    let _ = std::fs::remove_file(&path);

    let fin = h.renderer.read_final();
    assert_eq!((fin.0, fin.1), (W, H));
    // Verify the shifted/tinted/echoed bar pixels are actually present in read_final().
    let bright_red = fin.2.chunks_exact(4).filter(|p| p[0] > 150 && p[1] < 120).count();
    assert!(bright_red >= 16, "expected rendered bar pixels in read_final(), got {bright_red}");
}

#[test]
fn bloom_transitions_between_fast_and_distorted_paths_and_custom_before_quantize_works() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let lamp = h.renderer.add_sprite(6, 6, &[255, 210, 100, 255].repeat(36), None, (3, 3)).unwrap();
    let tint_before = h
        .renderer
        .custom_pass_wgsl("tint_before.wgsl", "fn custom(in: PassIn) -> vec4f { return vec4f(in.color.r, 0.0, in.color.b, 1.0); }", Stage::BeforeQuantize, &[])
        .unwrap();

    // Frame 1: bloom ON, distortion OFF -> allocates bloom.a only (not bloom.b), runs bloom_v_add, skips distort & quantize.
    let vram_before_bloom = h.renderer.render_target_vram_bytes();
    h.renderer.settings.bloom = 0.7;
    h.renderer.settings.bloom_threshold = 0.5;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(5).emissive(2.0);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize());
    let fast_passes = h.renderer.last_frame_pass_count();
    let vram_bloom_fast = h.renderer.render_target_vram_bytes();
    assert!(vram_bloom_fast > vram_before_bloom, "bloom.a must be allocated");

    // Offline read_buffer(Lit) must read active lit[0] (including additive bloom).
    let lit_buf = h.renderer.read_buffer(BufferView::Lit);
    let fast_final = h.renderer.read_final();
    assert!(
        max_channel_diff(&lit_buf, &fast_final) <= 1,
        "read_buffer(Lit) must match read_final() on true-color distortion-free bloom frame"
    );

    // Frame 2: bloom ON + distortion ring -> lazily allocates bloom.b + distortion target, runs bloom_v + distort.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(5).emissive(2.0);
        f.distort_ring(Vec2::new(32.0, 18.0), 8.0, 4.0, 2.0);
    }
    h.render();
    assert!(h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize());
    assert!(h.renderer.last_frame_pass_count() > fast_passes);
    assert!(
        h.renderer.render_target_vram_bytes() > vram_bloom_fast,
        "distorted bloom frame must lazily allocate bloom.b + distortion target"
    );

    // Frame 3: BeforeQuantize custom pass on a distortion-free true-color frame still skips distort & quantize,
    // copies lit[0] -> lit[1], zeroes green in BeforeQuantize, and upscales HDR lit[1] directly!
    h.renderer.settings.bloom = 0.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(lamp, Vec2::new(32.0, 18.0)).layer(5);
        f.pass(tint_before);
    }
    h.render();
    assert!(!h.renderer.last_frame_ran_distort());
    assert!(!h.renderer.last_frame_ran_quantize());
    let out_px = px(&h.read_output(), 32, 18);
    let fin_px = px(&h.renderer.read_final(), 32, 18);
    assert!(out_px[0] > 200 && out_px[1] == 0, "BeforeQuantize must zero green in upscaled HDR output, got {out_px:?}");
    assert!(fin_px[0] > 200 && fin_px[1] == 0, "BeforeQuantize must zero green in read_final(), got {fin_px:?}");
}

