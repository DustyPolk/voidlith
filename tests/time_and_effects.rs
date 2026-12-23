//! Time scale, hit-stop and timed effects, run as whole games without a window.
//! They need a GPU adapter (a software one is fine).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::particles::{Impulse, Shatter};
use voidlith::sim::fx::{Flash, Shake, Shockwave};
use voidlith::sim::tween::{Ease, tween};
use std::cell::Cell;

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg
}

/// Pixel of the pixel-exact output image.
fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

/// Counts its updates and remembers how far between two ticks the last frame was drawn.
#[derive(Clone)]
struct Counter {
    updates: u32,
    alpha: Cell<f32>,
}

impl Counter {
    fn init(_: &mut Ctx) -> Self {
        Counter { updates: 0, alpha: Cell::new(0.0) }
    }
}

impl Game for Counter {
    fn update(&mut self, _: &mut Ctx) {
        self.updates += 1;
    }
    fn draw(&self, frame: &mut Frame) {
        self.alpha.set(frame.alpha());
    }
}

#[test]
fn half_time_scale_runs_half_as_many_ticks() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    // One second of frames at the normal scale: one tick per frame.
    let second = |h: &mut HeadlessGame<Counter>| {
        let before = (h.engine.game.updates, h.engine.time.tick);
        for _ in 0..60 {
            h.step();
        }
        (h.engine.game.updates - before.0, h.engine.time.tick - before.1)
    };
    assert_eq!(second(&mut h), (60, 60));

    // Half scale: the same second of frames is half a second of game time.
    h.engine.time.set_scale(0.5);
    assert_eq!(h.engine.time.scale(), 0.5);
    assert_eq!(second(&mut h), (30, 30));
    // Every other frame falls half way between two ticks, which is what keeps slow motion smooth.
    h.step();
    assert_eq!(h.engine.game.alpha.get(), 0.5);
    h.step();
    assert_eq!(h.engine.game.alpha.get(), 0.0);

    // Double scale: two ticks per frame. A scale that is not a power of two still adds up.
    h.engine.time.set_scale(2.0);
    assert_eq!(second(&mut h), (120, 120));
    h.engine.time.set_scale(0.3);
    assert_eq!(second(&mut h), (18, 18));

    // The scale has limits: never zero, because `update` could then not set it back.
    h.engine.time.set_scale(0.0);
    assert_eq!(h.engine.time.scale(), 0.05);
    h.engine.time.set_scale(100.0);
    assert_eq!(h.engine.time.scale(), 4.0);
    h.engine.time.set_scale(f32::NAN);
    assert_eq!(h.engine.time.scale(), 4.0);
}

#[test]
fn effects_slow_down_with_the_game_unless_marked_unscaled() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    h.engine.time.set_scale(0.5);
    // Two effects of twenty ticks each. The shake belongs to the screen, so it keeps real time.
    h.engine.fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 20);
    h.engine.fx.shake(2.0, 20).unscaled();
    assert_eq!(h.engine.fx.active(), 2);
    for _ in 0..19 {
        h.step();
    }
    assert_eq!(h.engine.fx.active(), 2);
    h.step();
    assert_eq!(h.engine.fx.active(), 1, "after 20 frames the unscaled shake is over, the shockwave is half way");
    for _ in 0..19 {
        h.step();
    }
    assert_eq!(h.engine.fx.active(), 1);
    h.step();
    assert_eq!(h.engine.fx.active(), 0, "the shockwave took 40 frames at half speed");
}

#[test]
fn effects_keep_animating_during_hit_stop() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    h.step();
    h.engine.fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 5);
    h.engine.time.hitstop(5);
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(h.engine.game.updates, 1, "the game is frozen");
    assert_eq!(h.engine.fx.active(), 0, "the effect ran its five ticks");
    h.step();
    assert_eq!(h.engine.game.updates, 2);
}

/// A white wall under lighting with no ambient light, so that only effects light it. The first
/// update starts whatever the test put in `START`.
#[derive(Clone)]
struct Wall {
    wall: Sprite,
}

thread_local! {
    static START: Cell<fn(&mut Ctx)> = const { Cell::new(|_| {}) };
}

impl Wall {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::linear(0.0, 0.0, 0.0);
        // Stripes, so that a shockwave or a shake has something to move.
        let stripes: Vec<u8> = (0..96 * 68).flat_map(|i| if (i % 96) / 4 % 2 == 0 { [255, 255, 255, 255] } else { [150, 150, 150, 255] }).collect();
        Wall { wall: ctx.gfx.sprite_from_rgba(96, 68, &stripes, (0, 0)) }
    }
}

impl Game for Wall {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 0 {
            START.get()(ctx);
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.wall, Vec2::new(-16.0, -16.0));
    }
}

/// Runs the wall for `frames` frames with `start` as its first update and returns every picture.
fn play(start: fn(&mut Ctx), frames: usize) -> Vec<(u32, u32, Vec<u8>)> {
    START.set(start);
    let mut h = HeadlessGame::new(&config(), 1, Wall::init).unwrap();
    (0..frames)
        .map(|_| {
            h.step();
            h.engine.renderer.read_final()
        })
        .collect()
}

#[test]
fn an_effect_setting_can_be_a_tween() {
    // A light that grows brighter while it turns from red to blue, which no fading flash could do.
    let frames = play(
        |ctx| {
            let colour = tween(Color::hex(0xff0000), Color::hex(0x0000ff), 20);
            let intensity = tween(0.2, 3.0, 20).ease(Ease::InQuad);
            ctx.fx.spawn(Flash::new(Vec2::new(32.0, 18.0), 60.0, colour, intensity));
        },
        22,
    );
    // A pixel of a white stripe near the light, early and late in the effect.
    let (early, late) = (px(&frames[2], 34, 20), px(&frames[18], 34, 20));
    assert!(early[0] > early[2], "red first: {early:?}");
    assert!(late[2] > late[0], "blue at the end: {late:?}");
    assert!(late[2] as u32 > early[0] as u32 + 60, "and brighter: {early:?} then {late:?}");
    // The effect lasts as long as its longest tween, twenty ticks counting the one it started
    // in. Then the wall is dark again.
    assert_ne!(px(&frames[18], 34, 20), [0, 0, 0]);
    assert_eq!(px(&frames[19], 34, 20), [0, 0, 0]);
}

#[test]
fn the_short_forms_are_the_same_effects_written_out() {
    let short = play(
        |ctx| {
            let centre = Vec2::new(30.0, 16.0);
            ctx.fx.shockwave(centre, 30.0, 4.0, 14);
            ctx.fx.flash(centre, 50.0, Color::hex(0xf9a03a), 4.0, 12);
            ctx.fx.shake(3.0, 10);
        },
        16,
    );
    let long = play(
        |ctx| {
            let centre = Vec2::new(30.0, 16.0);
            ctx.fx.spawn(Shockwave::new(centre, tween(4.0, 34.0, 14).ease(Ease::OutQuad), tween(4.0, 0.0, 14)));
            ctx.fx.spawn(Flash::new(centre, 50.0, Color::hex(0xf9a03a), tween(4.0, 0.0, 12).ease(Ease::OutQuad)));
            ctx.fx.spawn(Shake::new(tween(3.0, 0.0, 10)));
        },
        16,
    );
    for (i, (a, b)) in short.iter().zip(&long).enumerate() {
        assert_eq!(a.2, b.2, "frame {i} differs");
    }
    // And the effects did something: the first frames differ from the last, when all three are over.
    assert_ne!(short[0].2, short[15].2);
    assert_eq!(short[14].2, short[15].2);
}

#[test]
fn one_impact_starts_every_part_of_a_hit() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    let block = h.engine.renderer.sprite_from_rgba(6, 5, &[255; 6 * 5 * 4], (0, 0));
    h.step();
    // A hit with a sprite to break: shockwave, flash and shake start, the game freezes, the sprite is in pieces.
    let at = Vec2::new(10.0, 8.0);
    let what = Shatter::sprite(block, at);
    let centre = h.engine.renderer.center_of(&what);
    assert_eq!(centre, Vec2::new(13.0, 10.5));
    let pieces = h.engine.ctx().impact(Impact::at(at).shatter(what.impulse(Impulse::Explode { origin: at - centre, speed: 2.0 })));
    assert_eq!(pieces, 30);
    assert_eq!(h.engine.fx.active(), 3);
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.engine.game.updates, 1, "three ticks of hit-stop");
    h.step();
    assert_eq!(h.engine.game.updates, 2);

    // Scaled down to nothing, a hit starts nothing; without a sprite it breaks nothing.
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    assert_eq!(h.engine.ctx().impact(Impact::at(at).power(0.0)), 0);
    assert_eq!(h.engine.fx.active(), 0);
    h.step();
    h.step();
    assert_eq!(h.engine.game.updates, 2, "no hit-stop");
    // Twice the power: twice the size and shake, and a longer freeze.
    let big = Impact::at(at).power(2.0);
    assert_eq!((big.radius, big.strength, big.shake, big.hitstop, big.ticks), (96.0, 10.0, 6.0, 4, 34));
}

/// Goes into slow motion with a hit on its first tick: a shockwave on game time and a camera shake on real time.
#[derive(Clone)]
struct SlowHit;

impl SlowHit {
    fn init(_: &mut Ctx) -> Self {
        SlowHit
    }
}

impl Game for SlowHit {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 0 {
            ctx.time.set_scale(0.5);
            ctx.fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 60);
            ctx.fx.shake(2.0, 60).unscaled();
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_state_hash_leaves_out_effects_on_real_time() {
    // The same four ticks of slow motion at 60 frames a second, at 20, and one tick at a time
    // as a replay runs them: real time has moved by a different amount in each.
    let ticks = 4;
    let step = 1.0 / 60.0;
    let run = |frame: Option<f64>| {
        let mut h = HeadlessGame::new(&config(), 1, SlowHit::init).unwrap();
        while h.engine.time.tick < ticks {
            match frame {
                Some(dt) => h.engine.advance(dt),
                None => h.engine.tick(),
            }
        }
        assert_eq!((h.engine.time.tick, h.engine.fx.active()), (ticks, 2), "both effects still run");
        h.engine.state_hash()
    };
    let at_60 = run(Some(step));
    assert_eq!(run(Some(step * 3.0)), at_60, "20 frames a second");
    assert_eq!(run(None), at_60, "one tick at a time");
}

/// Effects on game time and on real time have room for 64 each, counted apart, so a full
/// count of camera shakes on real time never stops a shockwave on game time from starting,
/// whatever the frames shown have done to the real-time ones.
#[test]
fn effects_on_game_time_and_on_real_time_are_counted_apart() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    let per_clock = voidlith::sim::fx::EFFECTS_PER_CLOCK;
    let fx = &mut h.engine.fx;
    for _ in 0..per_clock + 5 {
        fx.shake(1.0, 600).unscaled();
    }
    assert_eq!(fx.active(), per_clock, "real time is full, and the extra shakes are ignored");
    for _ in 0..per_clock {
        fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 600);
    }
    assert_eq!(fx.active(), 2 * per_clock, "game time still has all its room");
    fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 600);
    fx.shake(1.0, 600).unscaled();
    assert_eq!(fx.active(), 2 * per_clock, "both are full now");
}

/// An effect spawned when game time is full still runs if it is moved to real time, which has room.
#[test]
fn an_effect_with_no_room_on_game_time_starts_on_real_time_when_marked_unscaled() {
    let mut h = HeadlessGame::new(&config(), 1, Counter::init).unwrap();
    let per_clock = voidlith::sim::fx::EFFECTS_PER_CLOCK;
    let fx = &mut h.engine.fx;
    for _ in 0..per_clock {
        fx.shockwave(Vec2::new(32.0, 18.0), 20.0, 3.0, 600);
    }
    fx.shake(1.0, 600).unscaled();
    assert_eq!(fx.active(), per_clock + 1);
}
