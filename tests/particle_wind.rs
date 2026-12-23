//! Particles in the wind (SPEC.md section 11.1): a kind's `wind`, its
//! `hit_life`, distortion rings that push wind-driven particles, and the gust function in
//! Rust and in the shader.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::particles::{ParticleKind, ParticleState, Spawn};
use voidlith::sim::weather::{GUST_LENGTH, GUST_SPEED, Readings, wind_at};

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// One tick of particles: a frame with one simulation step, and whatever `draw` adds.
fn tick(h: &mut Headless, draw: impl FnOnce(&mut Frame)) {
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    draw(&mut f);
    h.render();
}

/// Floats: no gravity, no drag, no collision, no fading.
fn floating(wind: f32) -> ParticleKind {
    ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, wind, ..Default::default() }
}

fn spawn(h: &mut Headless, pos: Vec2, kind: u8, life: f32) {
    h.renderer.particles.spawn(Spawn { pos, vel: Vec2::ZERO, rgb: [255, 255, 255], life, kind });
}

fn of_kind(h: &Headless, kind: u8) -> Vec<ParticleState> {
    h.renderer.read_particles().into_iter().filter(|p| p.kind == kind).collect()
}

#[test]
fn a_kind_with_wind_drifts_and_one_without_does_not() {
    let mut h = renderer();
    h.renderer.particles.set_kind(1, floating(0.2));
    h.renderer.particles.set_kind(2, floating(0.0));
    h.renderer.settings.wind = Vec2::new(1.0, 0.0);
    spawn(&mut h, Vec2::new(20.0, 20.0), 1, 500.0);
    spawn(&mut h, Vec2::new(20.0, 40.0), 2, 500.0);
    for _ in 0..40 {
        tick(&mut h, |_| {});
    }
    let (blown, still) = (of_kind(&h, 1)[0], of_kind(&h, 2)[0]);
    // It comes up to the wind's speed: 1 pixel a tick, a fifth of the way each tick.
    assert!(blown.pos.x > 50.0 && (blown.vel.x - 1.0).abs() < 0.01 && blown.pos.y == 20.0, "{blown:?}");
    assert_eq!((still.pos, still.vel), (Vec2::new(20.0, 40.0), Vec2::ZERO));
}

#[test]
fn with_gravity_the_wind_sets_how_fast_a_kind_falls() {
    let mut h = renderer();
    h.renderer.particles.set_kind(1, ParticleKind { gravity: 0.1, wind: 0.25, ..floating(0.0) });
    h.renderer.settings.wind = Vec2::new(0.5, 0.0);
    spawn(&mut h, Vec2::new(10.0, 0.0), 1, 500.0);
    for _ in 0..60 {
        tick(&mut h, |_| {});
    }
    let p = of_kind(&h, 1)[0];
    // Each tick: v += 0.1, then v += (0 - v) / 4, so it settles where v = 0.75 v + 0.075.
    assert!((p.vel.y - 0.3).abs() < 0.01 && (p.vel.x - 0.5).abs() < 0.01, "{p:?}");
}

#[test]
fn a_kind_with_hit_life_is_gone_soon_after_it_lands() {
    let mut h = renderer();
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate(|_, y| (y >= 40).then_some([90, 80, 70, 255]));
    h.renderer.particles.set_kind(1, ParticleKind { gravity: 0.3, drag: 0.0, bounce: 0.3, fade_ticks: 0.0, hit_life: 4.0, ..Default::default() });
    h.renderer.particles.set_kind(2, ParticleKind { gravity: 0.3, drag: 0.0, bounce: 0.3, fade_ticks: 0.0, ..Default::default() });
    // Falling 10 pixels from rest takes about 8 ticks.
    spawn(&mut h, Vec2::new(30.0, 30.0), 1, 300.0);
    spawn(&mut h, Vec2::new(60.0, 30.0), 2, 300.0);
    let mut gone_at = None;
    for n in 0..30 {
        tick(&mut h, |_| {});
        if gone_at.is_none() && of_kind(&h, 1).is_empty() {
            gone_at = Some(n);
        }
    }
    let gone_at = gone_at.expect("the kind with a hit life went");
    assert!((8..=8 + 4 + 2).contains(&gone_at), "gone at tick {gone_at}, within 4 ticks of landing at about 8");
    assert_eq!(of_kind(&h, 2).len(), 1, "the kind without one lives on");
}

#[test]
fn a_ring_pushes_wind_driven_particles_outward_and_leaves_the_others() {
    let mut h = renderer();
    h.renderer.particles.set_kind(1, floating(0.5));
    h.renderer.particles.set_kind(2, floating(0.0));
    let centre = Vec2::new(48.0, 32.0);
    // On the ring's crest, 20 pixels out, to the right and below.
    spawn(&mut h, centre + Vec2::new(20.0, 0.0), 1, 500.0);
    spawn(&mut h, centre + Vec2::new(0.0, 20.0), 2, 500.0);
    for _ in 0..3 {
        tick(&mut h, |f| f.distort_ring(centre, 20.0, 6.0, 3.0));
    }
    let (pushed, left) = (of_kind(&h, 1)[0], of_kind(&h, 2)[0]);
    assert!(pushed.pos.x > centre.x + 21.0 && (pushed.pos.y - centre.y).abs() < 1e-4, "pushed outward along its ray: {pushed:?}");
    assert_eq!(left.pos, centre + Vec2::new(0.0, 20.0), "a kind the wind does not carry is left");
    // No ring, no push.
    let before = of_kind(&h, 1)[0].pos;
    for _ in 0..30 {
        tick(&mut h, |_| {});
    }
    let after = of_kind(&h, 1)[0];
    assert!(after.vel.length() < 0.01, "with no wind it comes to rest: {after:?} from {before}");
}

/// How closely the shader's gusts must agree with Rust's, in pixels a tick.
const TOLERANCE: f32 = 1e-4;

#[test]
fn the_rust_and_shader_gusts_agree_at_sampled_points() {
    let mut h = renderer();
    // A kind the wind carries fully: after one step its velocity is the wind where it was.
    h.renderer.particles.set_kind(1, floating(1.0));
    let (wind, gust) = (Vec2::new(1.3, -0.2), 0.7);
    (h.renderer.settings.wind, h.renderer.settings.gust) = (wind, gust);
    let xs: Vec<f32> = (0..64).map(|i| -900.0 + i as f32 * 37.3).collect();
    for &x in &xs {
        spawn(&mut h, Vec2::new(x, 10.0), 1, 500.0);
    }
    tick(&mut h, |_| {});
    let parts = of_kind(&h, 1);
    assert_eq!(parts.len(), xs.len());
    let mut worst = 0.0f32;
    for p in &parts {
        let x = p.pos.x - p.vel.x;
        let rust = wind_at(x, 0.0, wind, gust, GUST_LENGTH, GUST_SPEED);
        worst = worst.max((rust - p.vel).abs().max_element());
    }
    assert!(worst <= TOLERANCE, "worst difference {worst}");
    // The gusts vary: not all the same.
    let speeds: Vec<f32> = parts.iter().map(|p| p.vel.x).collect();
    assert!(speeds.iter().cloned().fold(0.0, f32::max) - speeds.iter().cloned().fold(9.0, f32::min) > 0.5);
}

/// A game whose weather blows, and which lets particles go in the wind at tick 50.
#[derive(Clone)]
struct Breeze;

impl Breeze {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.particles.set_kind(1, floating(1.0));
        ctx.weather.set(Readings { cover: 0.3, wind: Vec2::new(-1.1, 0.0), gust: 0.6, ..Default::default() });
        Breeze
    }
}

impl Game for Breeze {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 50 {
            for i in 0..32 {
                ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(i as f32 * 53.0 - 600.0, 10.0), vel: Vec2::ZERO, rgb: [255; 3], life: 500.0, kind: 1 });
            }
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_weather_blows_the_particles_and_its_gusts_agree_with_rust_at_a_later_tick() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Breeze::init).unwrap();
    for _ in 0..51 {
        h.step();
    }
    let tick = h.engine.time.tick;
    assert_eq!(h.engine.renderer.settings.wind, Vec2::new(-1.1, 0.0), "the engine hands the weather's wind to the particles");
    let parts: Vec<ParticleState> = h.engine.renderer.read_particles().into_iter().filter(|p| p.kind == 1).collect();
    assert_eq!(parts.len(), 32);
    for p in &parts {
        let rust = h.engine.weather.wind_at(p.pos.x - p.vel.x, tick);
        assert!((rust - p.vel).abs().max_element() <= TOLERANCE, "at tick {tick}: {} against {rust}", p.vel);
    }
}

#[test]
fn wind_and_a_ring_in_pictures() {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 8192, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    let t = h.world.create_terrain(160, 90, Vec2::ZERO, 10);
    t.generate(|_, y| (y >= 80).then_some([90, 80, 70, 255]));
    // Light motes that the wind carries, falling slowly, gone soon after they land.
    h.renderer.particles.set_kind(1, ParticleKind { gravity: 0.03, drag: 0.0, bounce: 0.2, fade_ticks: 0.0, wind: 0.08, hit_life: 6.0, emissive: 0.6, ..Default::default() });
    (h.renderer.settings.wind, h.renderer.settings.gust) = (Vec2::new(1.2, 0.0), 0.8);
    std::fs::create_dir_all("target/shots/37a").unwrap();
    let mut seed = 1u32;
    for n in 0..240 {
        for _ in 0..12 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = (seed >> 8) as f32 / 16_777_216.0 * 320.0 - 160.0;
            h.renderer.particles.spawn(Spawn { pos: Vec2::new(x, -4.0), vel: Vec2::ZERO, rgb: [200, 220, 255], life: 400.0, kind: 1 });
        }
        let ring = n >= 200;
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        if ring {
            f.distort_ring(Vec2::new(80.0, 45.0), (n - 200) as f32 * 1.5, 6.0, 2.0);
        }
        h.render();
        if n == 199 || n == 225 {
            h.save_final(format!("target/shots/37a/wind_{n:03}.png")).unwrap();
        }
    }
}
