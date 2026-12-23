//! Foresight compiled out (SPEC.md section 6): without the `foresight` feature a game that
//! asks for films and commits plays as it does with it. `Ctx::foresee` does nothing, and
//! `Ctx::commit_foresight` still runs the action on the real world.
//!
//! `scripts/check.mjs` runs this with every default feature but `foresight`.

#![cfg(all(feature = "sim-world", not(feature = "foresight")))]

use voidlith::engine::foresight::{Playback, Tuning};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

fn blast(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), 6.0, 120, |_| {});
    }
}

/// Holds the world at tick 5, asks for a film in every held tick, commits at tick 20.
#[derive(Clone)]
struct Aims;

impl Game for Aims {
    fn update(&mut self, ctx: &mut Ctx) {
        let aim = IVec2::new(32, 30);
        match ctx.time.tick {
            5 => ctx.time.pause_world(true),
            20 => {
                ctx.commit_foresight(blast, aim);
                ctx.time.pause_world(false);
            }
            _ => {}
        }
        if (5..20).contains(&ctx.time.tick) {
            ctx.foresee(blast, aim, Playback::default());
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn without_the_feature_asking_does_nothing_and_a_commit_still_runs_the_action() {
    let mut cfg = Config::new("foresight off");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::without_gpu(&cfg, 1, |ctx| {
        ctx.world.create_terrain(64, 48, Vec2::ZERO, 10).generate(|_, y| (y >= 24).then_some([120, 90, 60, 255]));
        Aims
    })
    .unwrap();
    let rock = |h: &HeadlessGame<Aims>| (0..64).flat_map(|x| (0..48).map(move |y| (x, y))).filter(|&(x, y)| h.engine.world.terrain.as_ref().unwrap().solid_at(x, y)).count();
    let whole = rock(&h);
    for _ in 0..20 {
        h.step();
    }
    assert_eq!(rock(&h), whole, "asking for films changed nothing");
    h.step();
    assert!(rock(&h) < whole - 50, "the commit ran the blast: {} of {whole} pixels are left", rock(&h));
    assert!(!h.engine.time.world_paused(), "and the game lifted its hold");
}
