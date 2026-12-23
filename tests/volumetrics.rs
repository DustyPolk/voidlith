//! Volumetric SDF god rays.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::frame::MAX_VOLUMETRIC_LIGHTS;

const W: u32 = 96;
const H: u32 = 64;

fn cfg() -> GfxConfig {
    GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }
}

fn solid(h: &mut Headless, w: u32, hgt: u32, rgb: [u8; 3]) -> Sprite {
    let px: Vec<u8> = (0..w * hgt).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    h.renderer.add_sprite(w, hgt, &px, None, (0, 0)).unwrap()
}

fn rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(c: [u8; 3]) -> u32 {
    c[0] as u32 + c[1] as u32 + c[2] as u32
}

#[test]
fn directional_skylight_casts_shaft_through_gap_and_is_dark_behind_roof() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let roof = solid(&mut h, 36, 8, [60, 60, 70]);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.volumetrics.dust_strength = 0.0;

    // Two roof slabs leaving a 24px gap in the middle (x = 36..60), rays shining straight down.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(roof, Vec2::new(0.0, 8.0)).layer(10).casts_shadow();
        f.sprite(roof, Vec2::new(60.0, 8.0)).layer(10).casts_shadow();
        f.light(Light::directional(Vec2::Y).color(Color::linear(1.0, 0.9, 0.7)).intensity(1.2).volumetric(1.5));
    }
    h.render();

    let vol = h.renderer.read_buffer(BufferView::Volumetrics);
    let in_shaft = rgb(&vol, 48, 36);
    let under_left_roof = rgb(&vol, 16, 36);
    let under_right_roof = rgb(&vol, 80, 36);
    let inside_roof = rgb(&vol, 16, 12);
    assert!(luma(in_shaft) > 120, "open skylight shaft should glow: {in_shaft:?}");
    assert_eq!(under_left_roof, [0, 0, 0], "pixel under left roof must be dark: {under_left_roof:?}");
    assert_eq!(under_right_roof, [0, 0, 0], "pixel under right roof must be dark: {under_right_roof:?}");
    assert_eq!(inside_roof, [0, 0, 0], "pixel inside occluder must be dark: {inside_roof:?}");

    // The shaft also appears in the final rendered image over empty air.
    let fin = h.renderer.read_final();
    assert!(luma(rgb(&fin, 48, 36)) > 120, "shaft should composite onto final image");
    assert_eq!(rgb(&fin, 16, 36), [0, 0, 0], "shadowed air should remain dark");
}

#[test]
fn spot_and_point_volumetric_lights_respect_cones_radius_and_pillars() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let pillar = solid(&mut h, 8, 16, [80, 80, 90]);
    h.renderer.settings.lighting = false; // Volumetrics must trigger SDF even with lighting off.
    h.renderer.settings.volumetrics.dust_strength = 0.0;

    // Spot at (16, 32) pointing right (+X) with narrow cone; pillar at x=42..50 blocks (60, 32).
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(pillar, Vec2::new(42.0, 24.0)).layer(10).casts_shadow();
        f.light(Light::spot(Vec2::new(16.0, 32.0), 64.0, Vec2::X, 0.45).color(Color::linear(0.5, 0.9, 1.0)).intensity(2.0).volumetric(1.5));
    }
    h.render();
    let vol = h.renderer.read_buffer(BufferView::Volumetrics);
    assert!(luma(rgb(&vol, 30, 32)) > 80, "in-cone ahead of pillar should glow: {:?}", rgb(&vol, 30, 32));
    assert_eq!(rgb(&vol, 60, 32), [0, 0, 0], "behind pillar must be occluded");
    assert_eq!(rgb(&vol, 30, 6), [0, 0, 0], "outside spot cone must be dark");
    assert_eq!(rgb(&vol, 90, 32), [0, 0, 0], "beyond spot radius must be dark");
}

#[test]
fn volumetrics_off_or_zero_lights_skips_pass_and_is_bit_identical() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let block = solid(&mut h, 20, 20, [140, 120, 100]);
    h.renderer.settings.lighting = true;
    h.renderer.settings.gpu_timings = true;
    let draw = |r: &mut Renderer, vol: f32| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(block, Vec2::new(38.0, 22.0)).layer(10).casts_shadow();
        f.light(Light::point(Vec2::new(20.0, 32.0), 60.0).volumetric(vol));
    };

    draw(&mut h.renderer, 0.0);
    h.render();
    let baseline = h.renderer.read_final();
    let view_off = h.renderer.read_buffer(BufferView::Volumetrics);
    assert!(view_off.2.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]), "BufferView::Volumetrics must be black when skipped");

    h.renderer.flush_gpu_times();
    let row_ms = h.renderer.gpu_times.passes().iter().find(|p| p.name == "volumetrics").expect("volumetrics timer row").mean_ms;
    assert_eq!(row_ms, 0.0, "volumetrics timer must be 0.0 when no light opts in");

    // Same with a volumetric light present but Settings::volumetrics.enabled = false.
    h.renderer.settings.volumetrics.enabled = false;
    draw(&mut h.renderer, 2.0);
    h.render();
    assert_eq!(h.renderer.read_final().2, baseline.2, "disabled volumetrics must be bit-identical");
}

#[test]
fn camera_scrolling_keeps_volumetric_shaft_and_dither_world_anchored() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    let roof = solid(&mut h, 36, 8, [60, 60, 70]);
    h.renderer.settings.volumetrics.bands = 4;
    h.renderer.settings.volumetrics.dust_strength = 0.4;
    h.renderer.set_time(90, 0.0, 60.0);

    let render_at = |h: &mut Headless, cam_x: f32| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(cam_x, 32.0));
        f.sprite(roof, Vec2::new(0.0, 8.0)).layer(10).casts_shadow();
        f.sprite(roof, Vec2::new(60.0, 8.0)).layer(10).casts_shadow();
        f.light(Light::directional(Vec2::Y).color(Color::linear(1.0, 0.9, 0.7)).intensity(1.2).volumetric(1.5));
        drop(f);
        h.render();
        h.renderer.read_buffer(BufferView::Volumetrics)
    };

    let a = render_at(&mut h, 48.0);
    let b = render_at(&mut h, 53.0); // Camera shifted right by 5 whole world pixels.
    // World pixel (48, 36) is screen x=48 in `a` and screen x=43 in `b`.
    for dy in 0..8 {
        for dx in 0..8 {
            let pa = rgb(&a, 44 + dx, 28 + dy);
            let pb = rgb(&b, 39 + dx, 28 + dy);
            assert_eq!(pa, pb, "world pixel ({}, {}) swam across camera shift: a={pa:?}, b={pb:?}", 44 + dx, 28 + dy);
        }
    }
}

#[test]
fn volumetric_light_overflow_is_dropped_and_counted_without_panicking() {
    let mut h = Headless::new(cfg(), 1).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        for i in 0..(MAX_VOLUMETRIC_LIGHTS + 5) {
            f.light(Light::point(Vec2::new(i as f32, 32.0), 20.0).volumetric(1.0));
        }
    }
    assert_eq!(h.renderer.dropped(), 5, "overflow past MAX_VOLUMETRIC_LIGHTS must be counted in dropped()");
    h.render();
}

#[derive(Clone, Default)]
struct SkyGame;

impl SkyGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.weather.set_day(0.5, 0); // Noon, sun high.
        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::BLACK;
        ctx.gfx.settings.volumetrics.dust_strength = 0.0;
        SkyGame
    }
}

impl Game for SkyGame {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(48.0, 32.0));
    }
}

#[test]
fn day_clock_emits_volumetric_sun_when_configured_and_none_at_zero() {
    let mut config = Config::new("vol sky");
    config.gfx = cfg();
    let mut h = HeadlessGame::new(&config, 1, SkyGame::init).unwrap();
    h.step();
    h.render();
    let off = h.engine.renderer.read_buffer(BufferView::Volumetrics);
    assert!(off.2.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]), "sun_volumetric=0 must not run volumetrics");

    h.engine.renderer.settings.volumetrics.sun_volumetric = 1.5;
    h.step();
    h.render();
    let on = h.engine.renderer.read_buffer(BufferView::Volumetrics);
    assert!(luma(rgb(&on, 48, 24)) > 80, "sun_volumetric=1.5 at noon should light Volumetrics buffer: {:?}", rgb(&on, 48, 24));
}
