//! Particle Colour Ramps (`ParticleRamp`) & Additive Particles in Pass 9 (`translucent`).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::particles::{Impulse, MAX_RAMP_STOPS, ParticleKind, ParticleRamp, ParticleRampStop, Shatter, Spawn};

const W: u32 = 96;
const H: u32 = 64;
const GUARD: u32 = 8;

fn headless(max_particles: usize, max_streaks: usize) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (W, H),
        guard: GUARD,
        max_sprites: 256,
        max_particles,
        max_streaks,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn render_steps(h: &mut Headless, steps: u32) {
    h.renderer.sim_steps = steps;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
    h.render();
}

fn px_at(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2], img.2[i + 3]]
}

fn floating_kind() -> ParticleKind {
    ParticleKind {
        gravity: 0.0,
        drag: 0.0,
        bounce: 0.0,
        friction: 0.0,
        collide: false,
        fade_ticks: 0.0,
        layer: 100,
        ..Default::default()
    }
}

#[test]
fn particle_ramp_sanitizes_clamps_truncates_and_sorts() {
    assert_eq!(ParticleRamp::from_stops(&[]), None);
    assert_eq!(ParticleRamp::from_stops(&[ParticleRampStop::new(Color::WHITE, 0.0)]), None);

    // Unsorted, out-of-range, and non-finite values are sanitized, clamped, and sorted ascending.
    let s0 = ParticleRampStop::new(Color::linear(1.0, 0.0, 0.0), 1.5).emissive(2.0);
    let s1 = ParticleRampStop::new(Color::linear(0.0, 1.0, 0.0), -0.4).emissive(-3.0);
    let s2 = ParticleRampStop::new(Color::linear(f32::NAN, 0.5, f32::INFINITY), f32::NAN).emissive(f32::INFINITY);
    let s3 = ParticleRampStop::new(Color::linear(0.2, -1.0, 0.8), 0.5).emissive(f32::NAN);
    let s4 = ParticleRampStop::new(Color::WHITE, 0.9).emissive(5.0);

    let ramp = ParticleRamp::from_stops(&[s0, s1, s2, s3, s4]).expect("at least 2 stops");
    assert_eq!(ramp.len(), MAX_RAMP_STOPS, "truncated at MAX_RAMP_STOPS (4)");
    assert!(!ramp.is_empty());

    let stops = ramp.stops();
    for s in stops {
        assert!(s.t.is_finite() && (0.0..=1.0).contains(&s.t), "t sanitized: {s:?}");
        assert!(s.emissive.is_finite() && s.emissive >= 0.0, "emissive sanitized: {s:?}");
        assert!(s.color.r.is_finite() && s.color.r >= 0.0, "r sanitized: {s:?}");
        assert!(s.color.g.is_finite() && s.color.g >= 0.0, "g sanitized: {s:?}");
        assert!(s.color.b.is_finite() && s.color.b >= 0.0, "b sanitized: {s:?}");
    }
    assert!(stops.windows(2).all(|w| w[0].t <= w[1].t), "sorted ascending by t: {stops:?}");
    // s1 (t=-0.4 -> 0.0) and s2 (t=NaN -> 0.0) are at t=0.0, s3 at 0.5, s0 (t=1.5 -> 1.0) at 1.0; s4 was truncated.
    assert_eq!(stops[0].t, 0.0);
    assert_eq!(stops[1].t, 0.0);
    assert_eq!(stops[2].t, 0.5);
    assert_eq!(stops[3].t, 1.0);
    assert_eq!(stops[0].emissive, 0.0);
    assert_eq!(stops[1].emissive, 0.0);
    assert_eq!(stops[2].emissive, 0.0);
    assert_eq!(stops[3].emissive, 2.0);
    assert_eq!(stops[2].color, Color::linear(0.2, 0.0, 0.8));

    // Constructor helpers produce identical results to from_stops.
    let a = ParticleRampStop::new(Color::hex(0xff0000), 1.0);
    let b = ParticleRampStop::new(Color::hex(0x0000ff), 0.0);
    let c = ParticleRampStop::new(Color::hex(0x00ff00), 0.5);
    assert_eq!(ParticleRamp::two(a, b), ParticleRamp::from_stops(&[a, b]).unwrap());
    assert_eq!(ParticleRamp::three(a, b, c), ParticleRamp::from_stops(&[a, b, c]).unwrap());
    assert_eq!(ParticleRamp::four(a, b, c, s3), ParticleRamp::from_stops(&[a, b, c, s3]).unwrap());
}

#[test]
fn multi_stop_color_ramp_progresses_over_lifetime_and_multiplies_spawn_rgb() {
    let mut h = headless(1024, 64);
    // Stops placed at [0.25, 0.5, 0.75] so we also verify clamping outside [t0, t_last].
    let ramp = ParticleRamp::three(
        ParticleRampStop::new(Color::linear(1.0, 0.0, 0.0), 0.25),
        ParticleRampStop::new(Color::linear(0.0, 1.0, 0.0), 0.50),
        ParticleRampStop::new(Color::linear(0.0, 0.0, 1.0), 0.75),
    );
    h.renderer.particles.set_kind(1, ParticleKind { ramp: Some(ramp), ..floating_kind() });

    // Pure white spawn shows the ramp directly; tinted spawn multiplies ramp RGB by Spawn.rgb.
    let white_pos = Vec2::new(20.5, 20.5);
    let tint_pos = Vec2::new(40.5, 20.5);
    let tint_rgb = [180, 180, 180];
    let tint_lin = Color::rgb8(tint_rgb[0], tint_rgb[1], tint_rgb[2]);
    h.renderer.particles.spawn(Spawn {
        pos: white_pos,
        vel: Vec2::ZERO,
        rgb: [255, 255, 255],
        life: 100.0,
        kind: 1,
    });
    h.renderer.particles.spawn(Spawn {
        pos: tint_pos,
        vel: Vec2::ZERO,
        rgb: tint_rgb,
        life: 100.0,
        kind: 1,
    });

    // Early (age = 0, t = 0.0 <= 0.25): clamped to stop 0 (red).
    render_steps(&mut h, 0);
    let img = h.renderer.read_final();
    assert_eq!(px_at(&img, 20, 20), [255, 0, 0, 255], "early white particle clamps to red stop");
    let expected_tint_red = Color::linear(tint_lin.r, 0.0, 0.0).to_rgb8();
    let got_tint_red = px_at(&img, 40, 20);
    assert!(
        (got_tint_red[0] as i32 - expected_tint_red[0] as i32).abs() <= 1 && got_tint_red[1] == 0 && got_tint_red[2] == 0,
        "early tinted: {got_tint_red:?} vs {expected_tint_red:?}"
    );

    // Advance 50 ticks -> age = 50, life = 50 -> t = 0.50 -> stop 1 (green).
    for _ in 0..25 {
        render_steps(&mut h, 2);
    }
    let img = h.renderer.read_final();
    assert_eq!(px_at(&img, 20, 20), [0, 255, 0, 255], "mid white particle hits green stop");
    let expected_tint_green = Color::linear(0.0, tint_lin.g, 0.0).to_rgb8();
    let got_tint_green = px_at(&img, 40, 20);
    assert!(
        got_tint_green[0] == 0 && (got_tint_green[1] as i32 - expected_tint_green[1] as i32).abs() <= 1 && got_tint_green[2] == 0,
        "mid tinted: {got_tint_green:?} vs {expected_tint_green:?}"
    );

    // Advance 40 more ticks -> age = 90, life = 10 -> t = 0.90 >= 0.75 -> clamped to stop 2 (blue).
    for _ in 0..20 {
        render_steps(&mut h, 2);
    }
    let img = h.renderer.read_final();
    assert_eq!(px_at(&img, 20, 20), [0, 0, 255, 255], "late white particle clamps to blue stop");
    let expected_tint_blue = Color::linear(0.0, 0.0, tint_lin.b).to_rgb8();
    let got_tint_blue = px_at(&img, 40, 20);
    assert!(
        got_tint_blue[0] == 0 && got_tint_blue[1] == 0 && (got_tint_blue[2] as i32 - expected_tint_blue[2] as i32).abs() <= 1,
        "late tinted: {got_tint_blue:?} vs {expected_tint_blue:?}"
    );
}

#[test]
fn emissive_ramp_progresses_and_feeds_hdr_lit_and_bloom() {
    let mut h = headless(1024, 64);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.bloom = 1.0;
    h.renderer.settings.bloom_threshold = 1.2;

    let ramp = ParticleRamp::two(ParticleRampStop::new(Color::WHITE, 0.0).emissive(0.0), ParticleRampStop::new(Color::WHITE, 1.0).emissive(3.0));
    h.renderer.particles.set_kind(
        2,
        ParticleKind {
            ramp: Some(ramp),
            emissive: 0.0,
            ..floating_kind()
        },
    );
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(48.5, 32.5),
        vel: Vec2::ZERO,
        rgb: [255, 255, 255],
        life: 60.0,
        kind: 2,
    });

    // At t = 0.0: emissive is 0, ambient is black -> dark pixel and zero bloom halo.
    render_steps(&mut h, 0);
    let mat_early = h.renderer.read_buffer(BufferView::Material);
    let lit_early = h.renderer.read_buffer(BufferView::Lit);
    assert_eq!(px_at(&mat_early, 48, 32)[0], 0, "early emissive channel is 0");
    assert_eq!(px_at(&lit_early, 48, 32)[0], 0, "early lit is black without light");
    assert_eq!(px_at(&lit_early, 50, 32)[0], 0, "early neighbour has no bloom");

    // Advance 54 ticks -> t = 0.9 -> emissive = 2.7 -> bright HDR lit and visible bloom halo.
    for _ in 0..18 {
        render_steps(&mut h, 3);
    }
    let mat_late = h.renderer.read_buffer(BufferView::Material);
    let lit_late = h.renderer.read_buffer(BufferView::Lit);
    assert!(px_at(&mat_late, 48, 32)[0] > 200, "late emissive channel is high: {:?}", px_at(&mat_late, 48, 32));
    assert!(px_at(&lit_late, 48, 32)[0] > 240, "late lit pixel glows brightly: {:?}", px_at(&lit_late, 48, 32));
    assert!(px_at(&lit_late, 50, 32)[0] > 5, "late emissive feeds bloom into neighbour: {:?}", px_at(&lit_late, 50, 32));
}

#[test]
fn shatter_waiting_and_assemble_reversed_pieces_keep_exact_texel_color() {
    let mut h = headless(1024, 64);
    // Distinctive pure-green -> pure-blue ramp; a red sprite would turn black if multiplied by it.
    let ramp = ParticleRamp::two(
        ParticleRampStop::new(Color::linear(0.0, 1.0, 0.0), 0.0).emissive(0.0),
        ParticleRampStop::new(Color::linear(0.0, 0.0, 1.0), 1.0).emissive(0.0),
    );
    h.renderer.particles.set_kind(3, ParticleKind { ramp: Some(ramp), ..floating_kind() });
    h.renderer.particles.set_kind(4, floating_kind());

    let rgba: Vec<u8> = (0..4 * 4).flat_map(|_| [255, 0, 0, 255]).collect();
    let red_block = h.renderer.sprite_from_rgba(4, 4, &rgba, (0, 0));

    // 1. Assemble (REVERSED) on kind 3 (which has a green->blue ramp): must keep exact red texel colour.
    h.renderer.assemble(
        Shatter::sprite(red_block, Vec2::new(20.0, 20.0)).impulse(Impulse::Explode { origin: Vec2::ZERO, speed: 0.0 }).kind(3),
        20,
    );
    // 2. Crumble shatter on kind 3: top row has delay ~ 3 * 20 = 60 ticks (age < 0), keeps exact red colour.
    h.renderer
        .shatter(Shatter::sprite(red_block, Vec2::new(40.0, 20.0)).impulse(Impulse::Crumble { row_delay: 20.0 }).kind(3).life(40.0));
    // 3. Default shatter (ramp: None) on kind 4: keeps exact red colour after detaching.
    h.renderer.shatter(
        Shatter::sprite(red_block, Vec2::new(60.0, 20.0))
            .impulse(Impulse::Explode { origin: Vec2::ZERO, speed: 0.0 })
            .kind(4)
            .life(40.0),
    );

    for _ in 0..5 {
        render_steps(&mut h, 1);
    }
    let img = h.renderer.read_final();
    assert_eq!(px_at(&img, 21, 21), [255, 0, 0, 255], "REVERSED assemble piece keeps exact red texel colour");
    assert_eq!(px_at(&img, 41, 20), [255, 0, 0, 255], "delayed crumble shatter piece (age < 0) keeps exact red texel colour");
    assert_eq!(px_at(&img, 61, 21), [255, 0, 0, 255], "non-ramp shatter piece keeps exact red texel colour");
}

#[test]
fn additive_particles_skip_gbuffer_stack_brightly_respect_depth_and_support_streaks() {
    let mut h = headless(1024, 64);
    let wall_rgba: Vec<u8> = (0..12 * 12).flat_map(|_| [40, 40, 40, 255]).collect();
    let wall = h.renderer.sprite_from_rgba(12, 12, &wall_rgba, (0, 0));

    let draw_scene = |h: &mut Headless, steps: u32| {
        h.renderer.sim_steps = steps;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(W as f32 * 0.5, H as f32 * 0.5));
        // Opaque wall at (50..62, 24..36) on layer 150.
        f.sprite(wall, Vec2::new(50.0, 24.0)).layer(150);
        h.render();
    };

    // Baseline frame with no additive particles: G-buffer snapshot and zero-cost skip.
    draw_scene(&mut h, 0);
    assert!(!h.renderer.particles.additive_drawn(), "no additive kind active");
    let base_albedo = h.renderer.read_buffer(BufferView::Albedo).2;
    let base_depth = h.renderer.read_buffer(BufferView::Depth).2;
    let base_material = h.renderer.read_buffer(BufferView::Material).2;
    let base_wall_lit = px_at(&h.renderer.read_buffer(BufferView::Lit), 54, 28);

    // Configure additive kinds: kind 10 = behind wall (layer 100), kind 11 = in front of wall (layer 200),
    // kind 12 = additive streak with ramp.
    h.renderer.particles.set_kind(
        10,
        ParticleKind {
            additive: true,
            layer: 100,
            ..floating_kind()
        },
    );
    h.renderer.particles.set_kind(
        11,
        ParticleKind {
            additive: true,
            layer: 200,
            ..floating_kind()
        },
    );
    let streak_ramp = ParticleRamp::two(
        ParticleRampStop::new(Color::linear(1.0, 0.5, 0.0), 0.0).emissive(1.0),
        ParticleRampStop::new(Color::linear(1.0, 0.5, 0.0), 1.0).emissive(1.0),
    );
    h.renderer.particles.set_kind(
        12,
        ParticleKind {
            additive: true,
            layer: 200,
            wind: 1.0,
            streak: 4.0,
            ramp: Some(streak_ramp),
            ..floating_kind()
        },
    );
    h.renderer.settings.wind = Vec2::new(1.0, 0.0);

    // Before spawning any particles, additive pass is still skipped.
    draw_scene(&mut h, 0);
    assert!(!h.renderer.particles.additive_drawn(), "additive kinds set, but no live particles");

    // 1 particle at (16, 20), 4 overlapping particles at (32, 20) (both dim red, linear ~0.216 each).
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(16.5, 20.5),
        vel: Vec2::ZERO,
        rgb: [128, 0, 0],
        life: 20.0,
        kind: 11,
    });
    for _ in 0..4 {
        h.renderer.particles.spawn(Spawn {
            pos: Vec2::new(32.5, 20.5),
            vel: Vec2::ZERO,
            rgb: [128, 0, 0],
            life: 20.0,
            kind: 11,
        });
    }
    // Depth occlusion: behind wall (54, 28, layer 100 < 150) vs in front of wall (58, 28, layer 200 > 150).
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(54.5, 28.5),
        vel: Vec2::ZERO,
        rgb: [255, 255, 255],
        life: 20.0,
        kind: 10,
    });
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(58.5, 28.5),
        vel: Vec2::ZERO,
        rgb: [200, 100, 0],
        life: 20.0,
        kind: 11,
    });
    // Additive streak at (20, 48) flying right.
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(20.5, 48.5),
        vel: Vec2::new(1.0, 0.0),
        rgb: [255, 255, 255],
        life: 20.0,
        kind: 12,
    });

    draw_scene(&mut h, 1);
    assert!(h.renderer.particles.additive_drawn(), "additive Pass 9 ran");
    assert!(h.renderer.particles.streaks_drawn(), "additive streak line draw ran");

    // 1. Opaque G-buffer is completely untouched by additive particles (points and streaks).
    assert_eq!(h.renderer.read_buffer(BufferView::Albedo).2, base_albedo, "additive particles must not write Albedo");
    assert_eq!(h.renderer.read_buffer(BufferView::Depth).2, base_depth, "additive particles must not write Depth");
    assert_eq!(h.renderer.read_buffer(BufferView::Material).2, base_material, "additive particles must not write Material");

    // 2. Additive stacking: 4 overlapping particles sum linearly and are much brighter than 1.
    let lit = h.renderer.read_buffer(BufferView::Lit);
    let single = px_at(&lit, 16, 20);
    let stacked = px_at(&lit, 32, 20);
    assert!((single[0] as i32 - 128).abs() <= 2 && single[1] == 0 && single[2] == 0, "single additive pixel: {single:?}");
    assert!(stacked[0] > 220 && stacked[0] > single[0] + 80, "4 stacked additive particles sum brightly: {stacked:?} vs {single:?}");

    // 3. Depth occlusion against opaque wall on layer 150.
    let behind_wall = px_at(&lit, 54, 28);
    let front_wall = px_at(&lit, 58, 28);
    assert_eq!(behind_wall, base_wall_lit, "additive particle behind opaque wall is occluded");
    assert!(
        front_wall[0] > base_wall_lit[0] + 100,
        "additive particle in front of wall adds light: {front_wall:?} vs {base_wall_lit:?}"
    );

    // 4. Additive streak draws a multi-pixel horizontal line along its velocity.
    let streak_pixels: Vec<u32> = (10..30).filter(|&x| px_at(&lit, x, 48)[0] > 100).collect();
    assert!(streak_pixels.len() >= 4, "additive streak drew a line of >= 4 pixels: {streak_pixels:?}");

    // 5. After all particles expire, additive pass skips cleanly again.
    for _ in 0..8 {
        draw_scene(&mut h, 3);
    }
    assert!(!h.renderer.particles.additive_drawn(), "additive pass skips once particles expire");
    assert!(!h.renderer.particles.streaks_drawn(), "streak pass skips once particles expire");
}

#[test]
fn additive_particles_skip_splat_keys_when_splatting_is_active() {
    let mut h = headless(131_072, 64);
    h.renderer.particles.set_kind(1, floating_kind());
    h.renderer.particles.set_kind(
        2,
        ParticleKind {
            additive: true,
            layer: 120,
            ..floating_kind()
        },
    );

    // Enough off-screen opaque particles (>= 32 chunks) to force the splat path on.
    for _ in 0..36_000 {
        h.renderer.particles.spawn(Spawn {
            pos: Vec2::splat(-10_000.0),
            vel: Vec2::ZERO,
            rgb: [255; 3],
            life: 20.0,
            kind: 1,
        });
    }
    // One visible additive particle at (30, 30).
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(30.5, 30.5),
        vel: Vec2::ZERO,
        rgb: [200, 80, 40],
        life: 20.0,
        kind: 2,
    });

    render_steps(&mut h, 1);
    assert!(h.renderer.particles.splatted(), "splat path active");
    assert!(h.renderer.particles.additive_drawn(), "additive pass active alongside splat");

    // Additive particle must not appear in Albedo (skipped by `offer()` in particle_sim.wgsl),
    // yet must appear in HDR Lit / final output via Pass 9.
    let albedo = h.renderer.read_buffer(BufferView::Albedo);
    let final_img = h.renderer.read_final();
    assert_eq!(px_at(&albedo, 30, 30), [0, 0, 0, 255], "splat offer() skipped additive particle");
    assert_eq!(px_at(&final_img, 30, 30), [200, 80, 40, 255], "additive particle still rendered in Pass 9");
}

#[test]
fn non_finite_ramp_inputs_render_cleanly_on_gpu() {
    let mut h = headless(1024, 64);
    let ramp = ParticleRamp::two(
        ParticleRampStop::new(Color::linear(f32::NAN, 0.5, f32::NEG_INFINITY), f32::NAN).emissive(f32::INFINITY),
        ParticleRampStop::new(Color::linear(1.0, 1.0, 1.0), f32::INFINITY).emissive(-10.0),
    );
    h.renderer.particles.set_kind(
        5,
        ParticleKind {
            ramp: Some(ramp),
            additive: true,
            ..floating_kind()
        },
    );
    h.renderer.particles.spawn(Spawn {
        pos: Vec2::new(40.5, 30.5),
        vel: Vec2::ZERO,
        rgb: [255, 255, 255],
        life: 10.0,
        kind: 5,
    });

    // Both non-finite `t` sanitize to 0.0: at t = 0.0 (before stepping), stop 0 (0.0, 0.5, 0.0) is chosen.
    render_steps(&mut h, 0);
    let p0 = px_at(&h.renderer.read_final(), 40, 30);
    assert_eq!(p0[0], 0, "sanitized NaN red renders as 0: {p0:?}");
    assert!(p0[1] > 150, "valid green renders brightly: {p0:?}");
    assert_eq!(p0[2], 0, "sanitized -inf blue renders as 0: {p0:?}");

    // Once t > 0.0 (after 1 step), t >= t_last (0.0) clamps cleanly to stop 1 (white, emissive 0.0).
    render_steps(&mut h, 1);
    let p1 = px_at(&h.renderer.read_final(), 40, 30);
    assert_eq!(p1, [255, 255, 255, 255], "clamps cleanly to last stop after t > t_last: {p1:?}");
}
