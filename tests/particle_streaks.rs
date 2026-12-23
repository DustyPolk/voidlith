//! Particle streaks and 32 kinds (SPEC.md section 11.1): kinds with a
//! `streak` live in their own slice of the particle buffer and are drawn a second time as a
//! line back along their velocity.

mod common;

use common::assert_golden;
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::gfx::particles::{ParticleKind, ParticleState, Spawn};

fn renderer(max_streaks: usize) -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles: 1024, max_streaks, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.sky_top = Color::hex(0x000000);
    h.renderer.settings.sky_bottom = Color::hex(0x000000);
    h
}

/// One tick of particles and a frame drawn.
fn tick(h: &mut Headless) {
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    h.render();
}

/// Floats where it is put, carried fully by the wind, never fading.
fn drop_kind(streak: f32) -> ParticleKind {
    ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, wind: 1.0, streak, ..Default::default() }
}

fn spawn(h: &mut Headless, pos: Vec2, kind: u8) {
    h.renderer.particles.spawn(Spawn { pos, vel: Vec2::ZERO, rgb: [255, 255, 255], life: 1000.0, kind });
}

/// The bright pixels of the final image.
fn lit(h: &Headless) -> Vec<(u32, u32)> {
    let (w, hgt, px) = h.renderer.read_final();
    (0..hgt).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| px[((y * w + x) * 4) as usize] > 128).collect()
}

/// The lit pixels after one particle of a kind with this streak has flown in this wind for
/// 10 ticks, and the particle.
fn one_streak(streak: f32, wind: Vec2) -> (Vec<(u32, u32)>, ParticleState) {
    let mut h = renderer(64);
    h.renderer.particles.set_kind(1, drop_kind(streak));
    h.renderer.settings.wind = wind;
    spawn(&mut h, Vec2::new(30.5, 20.5), 1);
    for _ in 0..10 {
        tick(&mut h);
    }
    let mut got = lit(&h);
    got.sort();
    (got, h.renderer.read_particles()[0])
}

#[test]
fn a_streak_is_a_line_back_along_the_velocity() {
    // Along a row, a streak of 4 is the particle's pixel and the 4 behind it.
    let (got, p) = one_streak(4.0, Vec2::new(1.0, 0.0));
    let (hx, hy) = (p.pos.x.floor() as u32, p.pos.y.floor() as u32);
    assert_eq!(got, (0..=4).rev().map(|d| (hx - d, hy)).collect::<Vec<_>>(), "head at {hx},{hy}");
    // At 45 degrees its length is measured along the line: 4 pixels reach 2.83 back on each
    // axis, rounded to the pixel there, and every pixel between is drawn.
    let (got, p) = one_streak(4.0, Vec2::new(1.0, 1.0));
    let tail = (p.pos - p.vel.normalize() * 4.0).floor();
    let (hx, hy, back) = (p.pos.x.floor() as u32, p.pos.y.floor() as u32, (p.pos.x.floor() - tail.x) as u32);
    assert_eq!(back, 3);
    assert_eq!(got, (0..=back).rev().map(|d| (hx - d, hy - d)).collect::<Vec<_>>(), "head at {hx},{hy}");
    // Without a streak, the same particle is one pixel.
    assert_eq!(one_streak(0.0, Vec2::new(1.0, 1.0)).0.len(), 1);
}

#[test]
fn a_streak_kind_never_takes_a_slot_outside_its_slice() {
    let mut h = renderer(64);
    h.renderer.particles.set_kind(1, drop_kind(3.0));
    h.renderer.particles.set_kind(2, drop_kind(0.0));
    let main = h.renderer.particles.capacity();
    assert_eq!((main, h.renderer.particles.streak_capacity()), (1024, 64));
    // More streaks than the slice holds, over two frames, so its ring wraps, and plain ones.
    for frame in 0..2 {
        for i in 0..50 {
            spawn(&mut h, Vec2::new(i as f32, 10.0 + frame as f32), 1);
            spawn(&mut h, Vec2::new(i as f32, 40.0 + frame as f32), 2);
        }
        tick(&mut h);
    }
    let parts = h.renderer.read_particles();
    let (streaks, plain): (Vec<ParticleState>, Vec<ParticleState>) = parts.iter().partition(|p| p.kind == 1);
    assert_eq!(streaks.len(), 64, "the slice is full, the oldest overwritten");
    assert!(streaks.iter().all(|p| (main..main + 64).contains(&p.slot)), "every streak in its slice");
    assert_eq!(plain.len(), 100);
    assert!(plain.iter().all(|p| p.slot < main), "every plain particle in the main ring");
    // The newest streaks are kept: all of the second frame's 50, and 14 of the first's.
    assert_eq!(streaks.iter().filter(|p| p.pos.y == 11.0).count(), 50);
}

#[test]
fn the_line_draw_is_skipped_when_no_kind_has_a_streak() {
    let mut h = renderer(64);
    h.renderer.particles.set_kind(2, drop_kind(0.0));
    spawn(&mut h, Vec2::new(10.0, 10.0), 2);
    tick(&mut h);
    assert!(!h.renderer.particles.streaks_drawn(), "no kind has a streak");
    h.renderer.particles.set_kind(1, drop_kind(3.0));
    tick(&mut h);
    assert!(!h.renderer.particles.streaks_drawn(), "a kind has one, but nothing was spawned into the slice");
    spawn(&mut h, Vec2::new(20.0, 10.0), 1);
    tick(&mut h);
    assert!(h.renderer.particles.streaks_drawn());
    h.renderer.particles.set_kind(1, drop_kind(0.0));
    tick(&mut h);
    assert!(!h.renderer.particles.streaks_drawn(), "no kind has a streak any more");
    // With no slice, a streak kind goes in the main ring and is drawn as a point.
    let mut h = renderer(0);
    h.renderer.particles.set_kind(1, drop_kind(3.0));
    spawn(&mut h, Vec2::new(20.0, 10.0), 1);
    tick(&mut h);
    assert!(!h.renderer.particles.streaks_drawn());
    assert!(h.renderer.read_particles()[0].slot < h.renderer.particles.capacity());
}

#[test]
fn there_are_32_kinds() {
    let mut h = renderer(64);
    h.renderer.particles.set_kind(31, drop_kind(0.0));
    // Kind 15 keeps the default: it falls. Kind 31 floats, so it is not kind 15 under another name.
    spawn(&mut h, Vec2::new(10.0, 10.0), 15);
    spawn(&mut h, Vec2::new(20.0, 10.0), 31);
    for _ in 0..10 {
        tick(&mut h);
    }
    let parts = h.renderer.read_particles();
    let of = |k: u8| parts.iter().find(|p| p.kind == k).unwrap();
    assert!(of(15).pos.y > 12.0, "kind 15 fell: {:?}", of(15));
    assert_eq!(of(31).pos, Vec2::new(20.0, 10.0), "kind 31 floats");
}

/// Rain in a wind: streaks of three lengths slanting right, over a floor of rock.
fn rain(h: &mut Headless) {
    let r = &mut h.renderer;
    r.settings.sky_top = Color::hex(0x10141f);
    r.settings.sky_bottom = Color::hex(0x2a3348);
    h.world.create_terrain(96, 64, Vec2::ZERO, 10).generate(|_, y| (y >= 56).then_some([70, 66, 64, 255]));
    for (kind, streak) in [(1u8, 2.0), (2, 4.0), (3, 6.0)] {
        r.particles.set_kind(kind, ParticleKind { gravity: 0.3, drag: 0.0, bounce: 0.0, fade_ticks: 0.0, wind: 0.1, streak, hit_life: 1.0, ..Default::default() });
    }
    r.settings.wind = Vec2::new(1.5, 0.0);
    let mut seed = 7u32;
    // They settle at 1.5 pixels a tick across and 2.7 down.
    for _ in 0..60 {
        for _ in 0..4 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = (seed >> 8) as f32 / 16_777_216.0 * 120.0 - 30.0;
            let kind = 1 + (seed % 3) as u8;
            let rgb = [[120, 140, 170], [160, 180, 210], [210, 225, 245]][kind as usize - 1];
            h.renderer.particles.spawn(Spawn { pos: Vec2::new(x.floor() + 0.5, -2.5), vel: Vec2::new(1.5, 2.7), rgb, life: 200.0, kind });
        }
        tick(h);
    }
}

#[test]
fn golden_streaks_slant_with_the_wind() {
    let mut h = renderer(4096);
    rain(&mut h);
    assert!(h.renderer.particles.streaks_drawn());
    let (w, hgt, got) = h.renderer.read_final();
    std::fs::create_dir_all("target/shots/38").unwrap();
    save_png("target/shots/38/streaks.png", w, hgt, &got).unwrap();
    assert_golden("tests/golden/streaks.png", w, hgt, &got);
}
