//! GPU Particle Burst (`particle_spawn.wgsl`), `BurstFx` (`Effect::Burst`), and opt-in
//! fluid / distortion coupling.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::gfx::fluid::FluidSettings;
use voidlith::gfx::particles::{Burst, BurstShape, MAX_BURSTS, ParticleKind, ParticleState};
use voidlith::sim::fx::BurstFx;
use voidlith::sim::tween::tween;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

fn renderer(max_particles: usize, max_streaks: usize) -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles, max_streaks, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h
}

fn static_kind(streak: f32) -> ParticleKind {
    ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, wind: 0.0, streak, ..Default::default() }
}

fn render_once(h: &mut Headless, steps: u32, draw: impl FnOnce(&mut Frame)) {
    h.renderer.sim_steps = steps;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    draw(&mut f);
    h.render();
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    d.abs()
}

fn particle_bits(parts: &[ParticleState]) -> Vec<[u32; 7]> {
    parts
        .iter()
        .map(|p| [p.pos.x.to_bits(), p.pos.y.to_bits(), p.vel.x.to_bits(), p.vel.y.to_bits(), p.life.to_bits(), p.kind as u32, p.slot as u32])
        .collect()
}

#[test]
fn gpu_burst_shapes_are_deterministic_and_match_bounds() {
    let center = Vec2::new(48.0, 32.0);
    let shapes = [
        ("point", BurstShape::Point),
        ("circle", BurstShape::Circle { radius: 14.0 }),
        ("ring", BurstShape::Ring { radius: 10.0 }),
        ("cone", BurstShape::Cone { angle: FRAC_PI_2 * 0.5, spread: 0.8 }),
        ("box", BurstShape::Box { half: Vec2::new(12.0, 6.0) }),
    ];

    for (name, shape) in shapes {
        let burst = Burst::new(center, 128).kind(2).shape(shape).speed(1.5, 4.0).life(20.0, 50.0).color(Color::hex(0xffaa33)).seed(1337);

        let run = |b: Burst| {
            let mut h = renderer(512, 64);
            h.renderer.particles.set_kind(2, static_kind(0.0));
            render_once(&mut h, 0, |f| f.burst(b));
            assert_eq!(h.renderer.particles.burst_count(), b.count, "{name}: burst_count");
            h.renderer.read_particles()
        };

        let a = run(burst);
        let b = run(burst);
        assert_eq!(a.len(), 128, "{name}: particle count");
        assert_eq!(particle_bits(&a), particle_bits(&b), "{name}: same seed must produce bit-identical particles");

        let c = run(burst.seed(9999));
        assert_ne!(particle_bits(&a), particle_bits(&c), "{name}: different seed must change particles");

        let mut quadrants = [false; 4];
        for p in &a {
            assert_eq!(p.kind, 2, "{name}: kind");
            let spd = p.vel.length();
            assert!((1.5 - 1e-4..=4.0 + 1e-4).contains(&spd), "{name}: speed {spd} out of [1.5, 4.0]");
            assert!((20.0 - 1e-4..=50.0 + 1e-4).contains(&p.life), "{name}: life {} out of [20, 50]", p.life);
            let off = p.pos - center;
            let q = ((p.vel.x >= 0.0) as usize) | (((p.vel.y >= 0.0) as usize) << 1);
            quadrants[q] = true;

            match shape {
                BurstShape::Point => {
                    assert!(off.length() < 1e-5, "point offset {off}");
                }
                BurstShape::Circle { radius } => {
                    assert!(off.length() <= radius + 1e-4, "circle offset len {} > {radius}", off.length());
                    if off.length() > 1e-3 {
                        let cos_align = off.normalize().dot(p.vel.normalize());
                        assert!(cos_align > 0.999, "circle velocity must be radial outward, dot={cos_align}");
                    }
                }
                BurstShape::Ring { radius } => {
                    assert!((off.length() - radius).abs() < 1e-3, "ring offset len {} != {radius}", off.length());
                    let cos_align = off.normalize().dot(p.vel.normalize());
                    assert!(cos_align > 0.999, "ring velocity must be radial outward, dot={cos_align}");
                }
                BurstShape::Cone { angle, spread } => {
                    assert!(off.length() < 1e-5, "cone offset {off}");
                    let vel_ang = p.vel.y.atan2(p.vel.x);
                    let diff = angle_diff(vel_ang, angle);
                    assert!(diff <= spread * 0.5 + 1e-3, "cone angle diff {diff} > {}", spread * 0.5);
                }
                BurstShape::Box { half } => {
                    assert!(off.x.abs() <= half.x + 1e-4 && off.y.abs() <= half.y + 1e-4, "box offset {off} outside {half}");
                }
            }
        }
        if !matches!(shape, BurstShape::Cone { .. }) {
            assert!(quadrants.iter().all(|&q| q), "{name}: directions should cover all 4 quadrants: {quadrants:?}");
        }
    }
}

#[test]
fn burst_sanitizes_non_finite_inverted_and_zero_count() {
    let mut h = renderer(256, 64);
    h.renderer.particles.set_kind(0, static_kind(0.0));
    // Count 0 is a no-op (zero-cost skip).
    render_once(&mut h, 0, |f| f.burst(Burst::new(Vec2::new(20.0, 20.0), 0)));
    assert_eq!(h.renderer.particles.burst_count(), 0);
    assert!(h.renderer.read_particles().is_empty());

    // Inverted min/max and non-finite inputs sanitize cleanly without NaN particles.
    let weird = Burst::new(Vec2::new(f32::NAN, 16.0), 32)
        .shape(BurstShape::Circle { radius: f32::INFINITY })
        .speed(4.0, 1.0)
        .life(30.0, 10.0)
        .fluid_push(f32::NAN)
        .distortion(f32::INFINITY);
    render_once(&mut h, 0, |f| f.burst(weird));
    let parts = h.renderer.read_particles();
    assert_eq!(parts.len(), 32);
    for p in &parts {
        assert!(p.pos.is_finite() && p.vel.is_finite() && p.life.is_finite());
        assert!((1.0 - 1e-4..=4.0 + 1e-4).contains(&p.vel.length()));
        assert!((10.0 - 1e-4..=30.0 + 1e-4).contains(&p.life));
    }
    // Next frame with no bursts skips the compute pass.
    render_once(&mut h, 0, |_| {});
    assert_eq!(h.renderer.particles.burst_count(), 0);
}

#[test]
fn streak_routing_ring_clamping_and_chunk_expiry() {
    let mut h = renderer(512, 64);
    h.renderer.particles.set_kind(1, static_kind(0.0));
    h.renderer.particles.set_kind(2, static_kind(4.0));
    let cap = h.renderer.particles.capacity();
    let streak_cap = h.renderer.particles.streak_capacity();
    assert_eq!((cap, streak_cap), (512, 64));

    // Plain burst goes to main ring; streak burst (requesting > streak_cap) clamps and routes to streak slice.
    h.renderer.burst(Burst::new(Vec2::new(30.0, 20.0), 40).kind(1).life(4.0, 6.0).seed(1));
    h.renderer.burst(Burst::new(Vec2::new(60.0, 20.0), 200).kind(2).life(4.0, 6.0).seed(2));
    render_once(&mut h, 0, |_| {});

    assert_eq!(h.renderer.particles.burst_count(), 40 + 64, "streak burst clamped to streak ring size");
    assert!(h.renderer.particles.streaks_drawn(), "streak slice chunk is live and drawn");

    let parts = h.renderer.read_particles();
    let (streaks, plain): (Vec<_>, Vec<_>) = parts.into_iter().partition(|p| p.kind == 2);
    assert_eq!(plain.len(), 40);
    assert!(plain.iter().all(|p| p.slot < cap), "non-streak burst lands in main ring");
    assert_eq!(streaks.len(), 64);
    assert!(streaks.iter().all(|p| (cap..cap + streak_cap).contains(&p.slot)), "streak burst lands in streak slice");

    // Advance past max life (6) + 2 steps: every particle dies and both chunks expire on CPU.
    for _ in 0..8 {
        render_once(&mut h, 1, |_| {});
    }
    assert!(h.renderer.read_particles().is_empty(), "all burst particles expired");
    assert!(!h.renderer.particles.streaks_drawn(), "streak chunk expired on CPU");
}

#[test]
fn burst_couples_into_fluid_velocity_and_distortion_buffer() {
    let center = Vec2::new(48.0, 32.0);

    // 1. Baseline: no fluid_push, no distortion -> zero fluid speed and black distortion buffer.
    let mut base = renderer(256, 64);
    base.renderer.settings.fluid = Some(FluidSettings { half: false, iterations: 10, ..Default::default() });
    render_once(&mut base, 1, |f| {
        f.burst(Burst::new(center, 16).shape(BurstShape::Circle { radius: 12.0 }));
    });
    let base_fluid = base.renderer.read_fluid().unwrap();
    let base_max_vel = base_fluid.velocity.iter().map(|v| Vec2::from(*v).length()).fold(0.0f32, f32::max);
    assert!(base_max_vel < 1e-4, "uncoupled burst must not push fluid: {base_max_vel}");
    let (_, _, base_dist) = base.renderer.read_buffer(BufferView::Distortion);
    let is_distorted = |p: &[u8]| (p[0] as i32 - 128).abs() > 2 || (p[1] as i32 - 128).abs() > 2 || (p[2] as i32 - 128).abs() > 2;
    let base_dist_nonzero = base_dist.chunks_exact(4).filter(|p| is_distorted(p)).count();
    assert_eq!(base_dist_nonzero, 0, "uncoupled burst must not write distortion");

    // 2. Coupled via Frame::burst and Renderer::burst.
    for via_renderer in [false, true] {
        let mut h = renderer(256, 64);
        h.renderer.settings.fluid = Some(FluidSettings { half: false, iterations: 10, ..Default::default() });
        let b = Burst::new(center, 16).shape(BurstShape::Ring { radius: 14.0 }).fluid_push(4.0).distortion(5.0);
        if via_renderer {
            h.renderer.burst(b);
            render_once(&mut h, 1, |_| {});
        } else {
            render_once(&mut h, 1, |f| f.burst(b));
        }

        let fluid = h.renderer.read_fluid().unwrap();
        let max_vel = fluid.velocity.iter().map(|v| Vec2::from(*v).length()).fold(0.0f32, f32::max);
        assert!(max_vel > 0.25, "via_renderer={via_renderer}: expected fluid velocity from fluid_push, got {max_vel}");

        let (_, _, dist) = h.renderer.read_buffer(BufferView::Distortion);
        let dist_nonzero = dist.chunks_exact(4).filter(|p| is_distorted(p)).count();
        assert!(dist_nonzero > 16, "via_renderer={via_renderer}: expected distortion ring pixels, got {dist_nonzero}");
    }
}

#[derive(Clone)]
struct BurstGame {
    spawn_tick: u64,
    fx: BurstFx,
}

impl BurstGame {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.particles.set_kind(3, static_kind(0.0));
        BurstGame {
            spawn_tick: u64::MAX,
            fx: BurstFx::new(Vec2::new(48.0, 32.0), Burst::new(Vec2::ZERO, 8).kind(3).speed(0.0, 0.0).life(200.0, 200.0)),
        }
    }
}

impl Game for BurstGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == self.spawn_tick {
            ctx.fx.spawn(self.fx);
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

fn game_cfg() -> Config {
    let mut cfg = Config::new("burst-fx");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 64, max_particles: 1024, max_streaks: 64, ..Default::default() };
    cfg
}

#[test]
fn burst_fx_oneshot_repeating_rewind_hash_and_multidraw() {
    // 1. One-shot emits exactly once on tick 0, even across multiple display draws per tick.
    let mut h = HeadlessGame::new(&game_cfg(), 1, BurstGame::init).unwrap();
    h.engine.game.spawn_tick = 0;
    h.engine.game.fx = BurstFx::new(Vec2::new(30.0, 24.0), Burst::new(Vec2::ZERO, 10).kind(3).speed(0.0, 0.0).life(200.0, 200.0)).seed(77);
    h.engine.time.set_scale(0.5); // 1 game tick every 2 rendered frames (accumulator hits 1.0 on frame 2)
    h.step(); // frame 1: accumulator = 0.5, no game tick yet
    assert_eq!(h.engine.renderer.particles.burst_count(), 0);
    h.step(); // frame 2: tick 0 runs, renders frame 2
    assert_eq!(h.engine.renderer.particles.burst_count(), 10, "one-shot emitted on tick 0");
    assert_eq!(h.engine.renderer.read_particles().len(), 10);
    // Frame 3 draws again before the next game tick: must NOT duplicate the burst!
    h.step();
    assert_eq!(h.engine.renderer.particles.burst_count(), 0, "multi-draw on same tick must not duplicate burst");
    assert_eq!(h.engine.renderer.read_particles().len(), 10);
    for _ in 0..6 {
        h.step();
    }
    assert_eq!(h.engine.renderer.read_particles().len(), 10, "one-shot never re-emits");
    assert_eq!(h.engine.fx.active(), 0);

    // 2. Repeating BurstFx along a tweened position: emits at ticks 0, 3, 6, 9 (duration 10, every_ticks 3).
    let template = Burst::new(Vec2::ZERO, 5).kind(3).shape(BurstShape::Point).speed(0.0, 0.0).life(200.0, 200.0);
    let path = tween(Vec2::new(10.0, 20.0), Vec2::new(50.0, 20.0), 10);
    let repeating = BurstFx::new(path, template).every_ticks(3).duration(10).seed(500);

    let mut h = HeadlessGame::new(&game_cfg(), 1, BurstGame::init).unwrap();
    h.engine.game.spawn_tick = 0;
    h.engine.game.fx = repeating;

    let mut emit_ticks = Vec::new();
    let mut snap_at_4 = None;
    let mut hash_at_4 = 0u64;
    let mut hash_at_8 = 0u64;

    for t in 0..12u64 {
        h.step();
        // Extra render without ticking: must neither duplicate bursts nor perturb StateHash!
        let hash_before_extra_render = h.engine.state_hash();
        let count_this_tick = h.engine.renderer.particles.burst_count();
        h.render();
        assert_eq!(h.engine.renderer.particles.burst_count(), 0, "tick {t}: extra render must not duplicate burst");
        assert_eq!(h.engine.state_hash(), hash_before_extra_render, "tick {t}: render must not change StateHash");

        if count_this_tick > 0 {
            emit_ticks.push((t, count_this_tick));
        }
        if t == 4 {
            snap_at_4 = Some(h.engine.snapshot());
            hash_at_4 = h.engine.state_hash();
        }
        if t == 8 {
            hash_at_8 = h.engine.state_hash();
        }
    }
    // Note: tick 0 spawns (emits age 0, fresh->false), tick 1->age 1, tick 2->age 2,
    // tick 3->age 3 (emits), tick 6->age 6 (emits), tick 9->age 9 (emits), tick 10->age 10 (expires).
    assert_eq!(emit_ticks, vec![(0, 5), (3, 5), (6, 5), (9, 5)], "expected 4 repeating emissions over duration 10");
    assert_eq!(h.engine.fx.active(), 0, "repeating BurstFx expired after 10 ticks");

    let parts = h.engine.renderer.read_particles();
    assert_eq!(parts.len(), 20, "4 emissions * 5 particles");
    let expected_xs = [10.0f32, 22.0, 34.0, 46.0];
    for (idx, &ex) in expected_xs.iter().enumerate() {
        let group: Vec<_> = parts.iter().filter(|p| (p.pos.x - ex).abs() < 1e-3).collect();
        assert_eq!(group.len(), 5, "emission {idx} at x={ex}: found {} particles", group.len());
    }

    // 3. Rewind snapshot restores exact StateHash and replays remaining emissions identically.
    let snap = snap_at_4.unwrap();
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.state_hash(), hash_at_4, "restored snapshot StateHash matches");
    let mut replay_emits = Vec::new();
    for t in 5..=9u64 {
        h.step();
        if h.engine.renderer.particles.burst_count() > 0 {
            replay_emits.push((t, h.engine.renderer.particles.burst_count()));
        }
        if t == 8 {
            assert_eq!(h.engine.state_hash(), hash_at_8, "StateHash after rewind+replay matches bit-for-bit");
        }
    }
    assert_eq!(replay_emits, vec![(6, 5), (9, 5)], "replayed emissions after rewind match original");

    // 4. Regression: every_ticks(1) emits exactly once on tick 0 (never double-emits) and once per tick after.
    let every_one = voidlith::sim::fx::Burst::new(Vec2::new(24.0, 24.0), template).every_ticks(1).duration(4).seed(77);
    let mut h1 = HeadlessGame::new(&game_cfg(), 1, BurstGame::init).unwrap();
    h1.engine.game.spawn_tick = 0;
    h1.engine.game.fx = every_one;
    let mut per_tick = Vec::new();
    for _ in 0..6 {
        h1.step();
        per_tick.push(h1.engine.renderer.particles.burst_count());
    }
    assert_eq!(per_tick, vec![5, 5, 5, 5, 0, 0], "every_ticks(1) over duration 4 emits once on ticks 0..=3");
    assert_eq!(h1.engine.fx.active(), 0);
}

#[test]
fn overflow_past_max_bursts_counts_dropped_without_panicking() {
    // 1. Frame::burst overflow.
    let mut h = renderer(2048, 64);
    h.renderer.particles.set_kind(0, static_kind(0.0));
    render_once(&mut h, 0, |f| {
        for i in 0..(MAX_BURSTS + 7) {
            f.burst(Burst::new(Vec2::new(20.0, 20.0), 4).seed(i as u32));
        }
    });
    assert_eq!(h.renderer.dropped(), 7);
    assert_eq!(h.renderer.particles.burst_count(), (MAX_BURSTS * 4) as u32);
    assert_eq!(h.renderer.read_particles().len(), MAX_BURSTS * 4);

    // 2. Renderer::burst overflow.
    let mut h = renderer(2048, 64);
    h.renderer.particles.set_kind(0, static_kind(0.0));
    for i in 0..(MAX_BURSTS + 5) {
        h.renderer.burst(Burst::new(Vec2::new(20.0, 20.0), 4).seed(i as u32));
    }
    render_once(&mut h, 0, |_| {});
    assert_eq!(h.renderer.dropped(), 5);
    assert_eq!(h.renderer.particles.burst_count(), (MAX_BURSTS * 4) as u32);

    // 3. Combined Frame::burst (20) + Renderer::burst (20) -> 32 expanded, 8 dropped.
    let mut h = renderer(2048, 64);
    h.renderer.particles.set_kind(0, static_kind(0.0));
    for i in 0..20 {
        h.renderer.burst(Burst::new(Vec2::new(20.0, 20.0), 4).seed(i as u32));
    }
    render_once(&mut h, 0, |f| {
        for i in 20..40 {
            f.burst(Burst::new(Vec2::new(20.0, 20.0), 4).seed(i as u32));
        }
    });
    assert_eq!(h.renderer.dropped(), 8);
    assert_eq!(h.renderer.particles.burst_count(), (MAX_BURSTS * 4) as u32);
}
