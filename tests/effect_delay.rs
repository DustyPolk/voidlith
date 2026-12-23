//! Effects that start after a delay (SPEC.md section 10.1), run as whole games without a
//! window: each starts on its tick, on the clock it runs on, and plays as a spawn on that tick
//! would. They need a GPU adapter (a software one is fine). Stills go to `target/shots/83b`.

use voidlith::gfx::particles::{Burst, BurstShape, Shatter};
use voidlith::headless::{HeadlessGame, save_png};
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::fx::{BurstFx, Effect, Flash, HeatHaze, Ripple, Shake, Shockwave, Trail};
use voidlith::sim::transition::Transition;
use voidlith::sim::tween::{Ease, Tween, tween};
use std::cell::Cell;

type Image = (u32, u32, Vec<u8>);

fn config() -> Config {
    let mut cfg = Config::new("effect delay");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg
}

type Start = fn(&mut Ctx, &Stage, u32);

thread_local! {
    static SETUP: Cell<(Start, u32, f32, bool)> = const { Cell::new((nothing, 0, 1.0, false)) };
    static SPAWN: Cell<Spawn> = const { Cell::new(Spawn { at: 0, trail_ticks: 0.0 }) };
}

#[derive(Copy, Clone)]
struct Spawn {
    at: u64,
    trail_ticks: f32,
}

const TRAIL_TICKS: f32 = 8.0;

fn nothing(_: &mut Ctx, _: &Stage, _: u32) {}

/// Stripes to move and light, and a red block to break. Every test runs on its own thread, so
/// each has its own `SETUP`.
#[derive(Clone)]
struct Stage {
    wall: Sprite,
    block: Sprite,
    mask: Sprite,
    start: Start,
    at: u64,
    delay: u32,
    scale: f32,
    half_ways: Vec<u64>,
}

const BLOCK_AT: Vec2 = Vec2::new(24.0, 10.0);

impl Stage {
    fn init(ctx: &mut Ctx) -> Self {
        let (start, delay, scale, lit) = SETUP.get();
        let Spawn { at, trail_ticks } = SPAWN.get();
        ctx.gfx.settings.trail_ticks = trail_ticks;
        if lit {
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.ambient = Color::linear(0.0, 0.0, 0.0);
        }
        let stripes: Vec<u8> = (0..96 * 68).flat_map(|i| if (i % 96) / 4 % 2 == 0 { [255, 255, 255, 255] } else { [150, 150, 150, 255] }).collect();
        let block: Vec<u8> = (0..16 * 16).flat_map(|_| [220, 30, 30, 255]).collect();
        let mask: Vec<u8> = (0..24 * 12).flat_map(|i: u32| [255, 255, 255, (255 - (i % 24).abs_diff(12) * 12) as u8]).collect();
        Stage {
            wall: ctx.gfx.sprite_from_rgba(96, 68, &stripes, (0, 0)),
            block: ctx.gfx.sprite_from_rgba(16, 16, &block, (0, 0)),
            mask: ctx.gfx.sprite_from_rgba(24, 12, &mask, (0, 0)),
            start,
            at,
            delay,
            scale,
            half_ways: Vec::new(),
        }
    }
}

impl Game for Stage {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 0 {
            ctx.time.set_scale(self.scale);
        }
        if ctx.time.tick == self.at {
            (self.start)(ctx, self, self.delay);
        }
        if ctx.fx.transition_half_way() {
            self.half_ways.push(ctx.time.tick);
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.wall, Vec2::new(-16.0, -16.0));
        frame.sprite(self.block, BLOCK_AT);
    }
}

fn stage(start: Start, delay: u32, scale: f32, lit: bool) -> HeadlessGame<Stage> {
    SETUP.set((start, delay, scale, lit));
    HeadlessGame::new(&config(), 1, Stage::init).unwrap()
}

fn play(start: Start, delay: u32, scale: f32, lit: bool, frames: usize) -> Vec<Image> {
    let mut h = stage(start, delay, scale, lit);
    (0..frames)
        .map(|_| {
            h.step();
            h.engine.renderer.read_final()
        })
        .collect()
}

fn play_with_trails_at(start: Start, delay: u32, at: u64, frames: usize) -> Vec<Image> {
    SPAWN.set(Spawn { at, trail_ticks: TRAIL_TICKS });
    let played = play(start, delay, 1.0, false, frames);
    SPAWN.set(Spawn { at: 0, trail_ticks: 0.0 });
    played
}

fn stage_with_trails(start: Start, delay: u32) -> HeadlessGame<Stage> {
    SPAWN.set(Spawn { at: 0, trail_ticks: TRAIL_TICKS });
    let stage = stage(start, delay, 1.0, false);
    SPAWN.set(Spawn { at: 0, trail_ticks: 0.0 });
    stage
}

fn first_change(frames: &[Image], blank: &[Image]) -> Option<usize> {
    frames.iter().zip(blank).position(|(a, b)| a.2 != b.2)
}

fn stills() -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots/83b");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn save_still(name: &str, img: &Image) {
    save_png(stills().join(name), img.0, img.1, &img.2).unwrap();
}

fn shockwave(ctx: &mut Ctx, _: &Stage, after: u32) {
    ctx.fx.shockwave(Vec2::new(32.0, 18.0), 30.0, 4.0, 14).after(after);
}

fn flash(ctx: &mut Ctx, _: &Stage, after: u32) {
    ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::hex(0xf9a03a), 4.0, 12).after(after);
}

fn shake(ctx: &mut Ctx, _: &Stage, after: u32) {
    ctx.fx.shake(5.0, 12).after(after);
}

fn burst(ctx: &mut Ctx, _: &Stage, after: u32) {
    let template = Burst::new(Vec2::ZERO, 40).shape(BurstShape::Circle { radius: 6.0 }).speed(0.5, 1.5).life(40.0, 40.0).rgb([255, 0, 0]).seed(11);
    ctx.fx.spawn(BurstFx::new(tween(Vec2::new(32.0, 18.0), Vec2::new(40.0, 18.0), 8), template)).after(after);
}

fn shatter(ctx: &mut Ctx, stage: &Stage, after: u32) {
    ctx.fx.spawn(Shatter::sprite(stage.block, BLOCK_AT).seed(5)).after(after);
}

fn fade(ctx: &mut Ctx, _: &Stage, after: u32) {
    ctx.fx.transition(Transition::fade(10)).after(after);
}

fn ripple(ctx: &mut Ctx, _: &Stage, after: u32) {
    ctx.fx.spawn(Ripple::new(Vec2::new(32.0, 18.0), tween(2.0, 30.0, 20), tween(4.0, 0.0, 20).ease(Ease::OutCubic))).after(after);
}

fn haze(ctx: &mut Ctx, stage: &Stage, after: u32) {
    ctx.fx.spawn(HeatHaze::new(stage.mask, Vec2::new(20.0, 12.0), Tween::hold(3.0, 40))).after(after);
}

fn trail(ctx: &mut Ctx, stage: &Stage, after: u32) {
    ctx.fx.spawn(Trail::new(stage.block, tween(Vec2::new(-4.0, 20.0), Vec2::new(44.0, 20.0), 30), 1.0).layer(1)).after(after);
}

const NEW_EFFECTS: [(&str, Start); 3] = [("ripple", ripple), ("haze", haze), ("trail", trail)];

const EFFECTS: [(&str, Start, bool); 6] = [
    ("shockwave", shockwave, false),
    ("flash", flash, true),
    ("shake", shake, false),
    ("burst", burst, false),
    ("shatter", shatter, false),
    ("transition", fade, false),
];

#[test]
fn every_effect_starts_on_its_tick_and_then_plays_as_a_spawn_would() {
    const AFTER: usize = 7;
    const FRAMES: usize = 24;
    for (name, start, lit) in EFFECTS {
        let blank = play(nothing, 0, 1.0, lit, FRAMES + AFTER);
        let now = play(start, 0, 1.0, lit, FRAMES + AFTER);
        let later = play(start, AFTER as u32, 1.0, lit, FRAMES + AFTER);
        let first = first_change(&now, &blank).unwrap_or_else(|| panic!("{name}: a spawn with no delay changes nothing"));
        assert_eq!(first_change(&later, &blank), Some(first + AFTER), "{name}: the picture first changes on its start tick");
        for k in 0..FRAMES {
            assert_eq!(later[AFTER + k].2, now[k].2, "{name}: frame {k} after its start differs from a spawn with no delay");
        }
        save_still(&format!("{name}_before.png"), &later[first + AFTER - 1]);
        save_still(&format!("{name}_start.png"), &later[first + AFTER]);
    }
}

#[test]
fn a_shatter_after_twenty_ticks_shows_no_fragment_until_then() {
    let outside = |img: &Image| -> usize {
        let in_box = |x: u32, y: u32| (24..40).contains(&x) && (10..26).contains(&y);
        let mut n = 0;
        for y in 0..img.1 {
            for x in 0..img.0 {
                let i = ((y * img.0 + x) * 4) as usize;
                if !in_box(x, y) && img.2[i..i + 3] == [220, 30, 30] {
                    n += 1;
                }
            }
        }
        n
    };
    let frames = play(shatter, 20, 1.0, false, 30);
    let started = (0..frames.len()).find(|&i| outside(&frames[i]) > 0).expect("fragments appear");
    assert!((20..=22).contains(&started), "first fragment outside the box on frame {started}");
    assert!(outside(&frames[26]) >= 10, "{} fragment pixels outside the box by tick 26", outside(&frames[26]));
    save_still("shatter_delayed.png", &frames[26]);
}

#[test]
fn ripple_haze_and_trail_start_on_their_tick() {
    const AT: usize = 25;
    const FRAMES: usize = AT + 20;
    let blank = play_with_trails_at(nothing, 0, 0, FRAMES);
    for (name, start) in NEW_EFFECTS {
        let delayed = play_with_trails_at(start, AT as u32, 0, FRAMES);
        let spawned_then = play_with_trails_at(start, 0, AT as u64, FRAMES);
        for (how, frames) in [("after(25)", &delayed), ("a spawn on tick 25", &spawned_then)] {
            assert_eq!(first_change(frames, &blank), Some(AT), "{name}, {how}: blank through spawn plus 24, drawn from spawn plus 25");
        }
        for k in AT..FRAMES {
            assert_eq!(delayed[k].2, spawned_then[k].2, "{name}: frame {k} differs from a spawn with no delay on tick {AT}");
        }
        save_still(&format!("{name}_before.png"), &delayed[AT - 1]);
        save_still(&format!("{name}_start.png"), &delayed[AT]);
    }
    let trails_off = play(trail, AT as u32, 1.0, false, FRAMES);
    let trails_on = play_with_trails_at(trail, AT as u32, 0, FRAMES);
    assert_eq!(first_change(&trails_off, &play(nothing, 0, 1.0, false, FRAMES)), Some(AT));
    let ghosts = trails_on[AT + 10].2.chunks(4).zip(trails_off[AT + 10].2.chunks(4)).filter(|(on, off)| on != off).count();
    assert!(ghosts > 0, "a trail drawn with trail_ticks at 8 leaves ghost pixels behind the sprite");
    save_still("trail_ghosts.png", &trails_on[AT + 10]);
}

#[test]
fn a_delay_counts_on_the_clock_the_effect_runs_on() {
    let blank = play(nothing, 0, 0.5, true, 80);
    let scaled = play(flash, 30, 0.5, true, 80);
    let scaled_now = play(flash, 0, 0.5, true, 80);
    let unscaled = play(
        |ctx, _, after| {
            ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::hex(0xf9a03a), 4.0, 12).unscaled().after(after);
        },
        30,
        0.5,
        true,
        80,
    );
    let unscaled_now = play(
        |ctx, _, after| {
            ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::hex(0xf9a03a), 4.0, 12).unscaled().after(after);
        },
        0,
        0.5,
        true,
        80,
    );
    let (s0, s30) = (first_change(&scaled_now, &blank).unwrap(), first_change(&scaled, &blank).unwrap());
    let (u0, u30) = (first_change(&unscaled_now, &blank).unwrap(), first_change(&unscaled, &blank).unwrap());
    assert_eq!(u30 - u0, 30, "real time: 30 frames");
    assert_eq!(s30 - s0, 60, "game time at half speed: 60 frames");
    let mut both = scaled[s30].clone();
    both.2.extend_from_slice(&unscaled[u30].2);
    save_png(stills().join("scaled_vs_unscaled.png"), both.0, both.1 * 2, &both.2).unwrap();
}

#[test]
fn a_delayed_transition_holds_the_picture_clear_then_closes_and_opens_once() {
    let run = |delay: u32| {
        let mut h = stage(fade, delay, 1.0, false);
        let mut amounts = Vec::new();
        for _ in 0..80 {
            h.step();
            amounts.push(h.engine.fx.transition_amount());
        }
        (amounts, h.engine.game.half_ways.clone())
    };
    let (now, now_half) = run(0);
    let (later, later_half) = run(45);
    assert!(later[..45].iter().all(|&a| a == 0.0), "the picture is clear through tick 44");
    assert!(later[45] > 0.0, "it closes from tick 45");
    assert_eq!(&later[45..], &now[..80 - 45]);
    assert_eq!(now_half.len(), 1);
    assert_eq!(later_half, vec![now_half[0] + 45], "half way fires once, 45 ticks later");
}

#[test]
fn a_rewind_taken_during_the_delay_replays_the_start() {
    let emitted_at = |h: &mut HeadlessGame<Stage>, ring: &mut Rewind<_>, rewind_to: Option<u64>| {
        let mut emits = Vec::new();
        let mut rewound = false;
        while h.engine.time.tick < 100 {
            h.engine.record(ring);
            h.step();
            if h.engine.renderer.particles.burst_count() > 0 {
                emits.push(h.engine.time.tick - 1);
            }
            if let Some(to) = rewind_to
                && !rewound
                && h.engine.time.tick == 30
            {
                h.engine.rewind(ring, to).unwrap();
                rewound = true;
                emits.clear();
            }
        }
        (emits, h.engine.state_hash())
    };
    let mut straight = stage(burst, 40, 1.0, false);
    let mut ring = Rewind::new(200);
    let (straight_emits, straight_hash) = emitted_at(&mut straight, &mut ring, None);
    assert_eq!(straight_emits, vec![40]);

    let mut again = stage(burst, 40, 1.0, false);
    let mut ring = Rewind::new(200);
    let (again_emits, again_hash) = emitted_at(&mut again, &mut ring, Some(10));
    assert_eq!(again_emits, vec![40], "the burst starts on the same tick after a rewind taken during the wait");
    assert_eq!(again_hash, straight_hash, "state hash at tick 100 matches");
    let img = again.engine.renderer.read_final();
    save_still("rewind_mid_delay.png", &img);
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_taken_during_the_delay_starts_the_effect_on_time() {
    let mut live = stage(shatter, 30, 1.0, false);
    live.step_ticks(15);
    let save = live.engine.save_world_cpu().expect("save");
    let mut fresh = stage(nothing, 0, 1.0, false);
    fresh.engine.load_world(&save).expect("load");
    assert_eq!(fresh.engine.state_hash(), live.engine.state_hash());

    let blank = play(nothing, 0, 1.0, false, 40);
    let mut loaded = Vec::new();
    for t in 0..30 {
        fresh.step();
        live.step();
        assert_eq!(fresh.engine.state_hash(), live.engine.state_hash(), "tick {t} after the load");
        loaded.push(fresh.engine.renderer.read_final());
        assert_eq!(loaded[t].2, live.engine.renderer.read_final().2, "tick {t} after the load");
    }
    let first = loaded.iter().position(|img| img.2 != blank[0].2).expect("fragments appear");
    let spawn_to_start = play(shatter, 30, 1.0, false, 40);
    let from_spawn = first_change(&spawn_to_start, &blank).unwrap();
    assert_eq!(first + 15, from_spawn, "fragments first show {first} ticks after the load, 15 into the wait");
    save_still("save_mid_delay.png", &loaded[first]);
}

#[cfg(feature = "save")]
#[test]
fn ripple_haze_and_trail_in_a_world_save_play_on_after_the_load() {
    for (name, start) in NEW_EFFECTS {
        for delay in [0, 10] {
            let mut live = stage_with_trails(start, delay);
            let mut fresh = stage_with_trails(nothing, 0);
            live.step_ticks(5);
            let save = live.engine.save_world_cpu().expect("save");
            fresh.engine.load_world(&save).expect("load");
            assert_eq!(fresh.engine.state_hash(), live.engine.state_hash(), "{name} after({delay})");
            for t in 0..30 {
                fresh.step();
                live.step();
                assert_eq!(fresh.engine.state_hash(), live.engine.state_hash(), "{name} after({delay}): tick {t} after the load");
                let (a, b) = (fresh.engine.renderer.read_final(), live.engine.renderer.read_final());
                let ghosts_from_before_the_save = name == "trail" && delay == 0 && (t as f32) < TRAIL_TICKS;
                if !ghosts_from_before_the_save {
                    assert_eq!(a.2, b.2, "{name} after({delay}): frame {t} after the load");
                }
                if t == 10 && delay == 10 {
                    save_still(&format!("{name}_save.png"), &a);
                }
            }
        }
    }
}

#[test]
fn a_full_pool_refuses_as_it_did_and_nothing_waiting_draws() {
    let fill = |ctx: &mut Ctx, _: &Stage, after: u32| {
        for _ in 0..voidlith::sim::fx::EFFECTS_PER_CLOCK {
            ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::WHITE, 2.0, 12).after(after);
            ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::WHITE, 2.0, 12).unscaled().after(after);
        }
        ctx.fx.flash(Vec2::new(32.0, 18.0), 50.0, Color::WHITE, 2.0, 12).after(after);
    };
    let counts = |delay: u32| {
        let mut h = stage(fill, delay, 1.0, true);
        h.step();
        h.engine.fx.active()
    };
    assert_eq!(counts(5), counts(0), "the 129th is refused as it was");
    assert_eq!(counts(5), 2 * voidlith::sim::fx::EFFECTS_PER_CLOCK);
    let blank = play(nothing, 0, 1.0, true, 12);
    let waiting = play(fill, 5, 1.0, true, 12);
    assert_eq!(first_change(&waiting, &blank), Some(5));
    save_still("pool_full.png", &waiting[5]);
}

#[cfg(feature = "lua")]
#[test]
fn lua_effects_take_an_after_field() {
    const PULSE: &str = "
local P = {}
function P.spawn(self)
    self.gravity = 0
    self.collides = false
    fx.flash(vec2(32, 18), 50, 0xf9a03a, 4, 12, { after = AFTER })
end
return P";
    let run = |source: String| {
        let mut h = stage(nothing, 0, 1.0, true);
        h.engine.hot_reload.enabled = false;
        h.engine.scripts.load_source("pulse", &source).unwrap();
        h.engine.ctx().spawn_scripted("pulse", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        let frames: Vec<Image> = (0..50)
            .map(|_| {
                h.step();
                h.engine.renderer.read_final()
            })
            .collect();
        let errors = h.engine.scripts.take_errors();
        assert!(errors.is_empty(), "{errors:?}");
        frames
    };
    let blank = play(nothing, 0, 1.0, true, 50);
    let now = run(PULSE.replace("{ after = AFTER }", "nil"));
    let later = run(PULSE.replace("AFTER", "30"));
    let f0 = first_change(&now, &blank).expect("the flash lights the wall");
    assert_eq!(first_change(&later, &blank), Some(f0 + 30), "the flash starts 30 ticks after the call");
    save_still("lua_after.png", &later[f0 + 30]);
}

#[cfg(feature = "lua")]
#[test]
fn lua_ripple_haze_and_trail_take_an_after_field() {
    const EFFECTS: &str = "
local P = {}
function P.spawn(self)
    self.gravity = 0
    self.collides = false
    fx.ripple(vec2(32, 18), 30, 4, 20, OPTS)
    fx.haze(\"mask\", vec2(20, 12), 3, 40, OPTS)
    fx.trail(\"block\", vec2(-4, 20), vec2(44, 20), 30, TRAIL_OPTS)
end
return P";
    let run = |source: String| {
        let mut h = stage_with_trails(nothing, 0);
        let (mask, block) = (h.engine.game.mask, h.engine.game.block);
        let sheet = |sprite: Sprite| voidlith::assets::SpriteSheet { frames: vec![sprite], size: (16, 16), ..Default::default() };
        h.engine.assets.add_sheet("mask", sheet(mask));
        h.engine.assets.add_sheet("block", sheet(block));
        h.engine.hot_reload.enabled = false;
        h.engine.scripts.load_source("effects", &source).unwrap();
        h.engine.ctx().spawn_scripted("effects", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        let mut spawned = 0;
        let frames: Vec<Image> = (0..50)
            .map(|_| {
                h.step();
                spawned = spawned.max(h.engine.fx.active());
                h.engine.renderer.read_final()
            })
            .collect();
        (frames, spawned, h.engine.scripts.take_errors())
    };
    let blank = play_with_trails_at(nothing, 0, 0, 50);
    let (now, _, errors) = run(EFFECTS.replace("TRAIL_OPTS", "{ layer = 1 }").replace("OPTS", "nil"));
    assert!(errors.is_empty(), "{errors:?}");
    let (later, _, errors) = run(EFFECTS.replace("TRAIL_OPTS", "{ layer = 1, after = 30 }").replace("OPTS", "{ after = 30 }"));
    assert!(errors.is_empty(), "{errors:?}");
    let f0 = first_change(&now, &blank).expect("the effects show");
    assert_eq!(first_change(&later, &blank), Some(f0 + 30), "they start 30 ticks after the call");
    save_still("lua_new_effects.png", &later[f0 + 30]);

    let (_, count, errors) = run(EFFECTS.replace("TRAIL_OPTS", "nil").replace("OPTS", "nil").replace("\"mask\"", "\"nope\""));
    assert_eq!(count, 1, "only the ripple, called before the haze that failed, is in the pool");
    assert!(errors.iter().any(|e| e.contains("there is no sprite sheet named 'nope'")), "{errors:?}");
}

#[test]
fn the_effect_structs_take_a_delay_through_spawn() {
    let a = play(
        |ctx, _, after| {
            ctx.fx.spawn(Shockwave::new(Vec2::new(32.0, 18.0), tween(4.0, 34.0, 14), tween(4.0, 0.0, 14))).after(after);
            ctx.fx.spawn(Flash::new(Vec2::new(32.0, 18.0), 50.0, Color::WHITE, tween(3.0, 0.0, 12))).after(after);
            ctx.fx.spawn(Shake::new(tween(3.0, 0.0, 10))).after(after);
        },
        6,
        1.0,
        true,
        20,
    );
    let blank = play(nothing, 0, 1.0, true, 20);
    assert_eq!(first_change(&a, &blank), Some(6));
}

#[test]
fn shatters_past_a_frames_room_are_counted_as_dropped() {
    let mut h = voidlith::headless::Headless::new(config().gfx, 1).unwrap();
    let mut f = h.renderer.begin_frame();
    for i in 0..20 {
        f.shatter(Shatter::sprite(Sprite::WHITE, Vec2::new(i as f32, 4.0)));
    }
    h.render();
    assert_eq!(h.renderer.dropped(), 4, "16 sprites a frame, the rest counted");
}

#[derive(Copy, Clone)]
struct SheetsSetup {
    blue_first: bool,
    made_first: u32,
    shatter_blue: bool,
}

thread_local! {
    static SHEETS: Cell<SheetsSetup> = const { Cell::new(SheetsSetup { blue_first: false, made_first: 0, shatter_blue: false }) };
}

#[derive(Clone)]
struct Sheets {
    blue: Sprite,
    shatter: bool,
}

impl Sheets {
    fn init(ctx: &mut Ctx) -> Self {
        let SheetsSetup { blue_first, made_first, shatter_blue: shatter } = SHEETS.get();
        let square = |rgba: [u8; 4]| -> Vec<u8> { (0..16 * 16).flat_map(|_| rgba).collect() };
        for _ in 0..made_first {
            ctx.gfx.sprite_from_rgba(16, 16, &square([90, 90, 90, 255]), (0, 0));
        }
        let mut sheet = |name: &str, rgba: [u8; 4]| {
            let sprite = ctx.gfx.sprite_from_rgba(16, 16, &square(rgba), (0, 0));
            ctx.assets.add_sheet(name, voidlith::assets::SpriteSheet { frames: vec![sprite], size: (16, 16), ..Default::default() });
            sprite
        };
        let blue = if blue_first {
            let blue = sheet("blue", [30, 60, 220, 255]);
            sheet("red", [220, 30, 30, 255]);
            blue
        } else {
            sheet("red", [220, 30, 30, 255]);
            sheet("blue", [30, 60, 220, 255])
        };
        Sheets { blue, shatter }
    }
}

impl Game for Sheets {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.shatter && ctx.time.tick == 0 {
            ctx.fx.shatter(Shatter::sprite(self.blue, BLOCK_AT).seed(5)).after(30);
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
    }
}

fn sheets(blue_first: bool, made_first: u32, shatter_blue: bool) -> HeadlessGame<Sheets> {
    SHEETS.set(SheetsSetup { blue_first, made_first, shatter_blue });
    HeadlessGame::new(&config(), 1, Sheets::init).unwrap()
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_shatters_the_same_sheet_frame_in_a_game_that_loaded_its_sheets_in_another_order() {
    let mut live = sheets(false, 0, true);
    live.step_ticks(15);
    let save = live.engine.save_world_cpu().expect("save");
    let mut other_order = sheets(true, 0, false);
    other_order.engine.load_world(&save).expect("load");
    let blank: Vec<u8> = other_order.engine.renderer.read_final().2;
    let mut shown = false;
    for t in 0..30 {
        live.step();
        other_order.step();
        let (a, b) = (live.engine.renderer.read_final(), other_order.engine.renderer.read_final());
        assert_eq!(a.2, b.2, "tick {t} after the load: the blue sheet's frame breaks in both games");
        shown |= b.2 != blank;
        if t == 20 {
            save_still("shatter_sheet_other_order.png", &b);
        }
    }
    assert!(shown, "fragments appear after the load");
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_that_shatters_a_sprite_the_game_never_made_is_refused() {
    let mut live = sheets(false, 20, false);
    let px: Vec<u8> = (0..16 * 16).flat_map(|_| [220, 30, 30, 255]).collect();
    let own = live.engine.ctx().gfx.sprite_from_rgba(16, 16, &px, (0, 0));
    live.engine.ctx().fx.shatter(Shatter::sprite(own, BLOCK_AT).seed(5)).after(30);
    live.step_ticks(15);
    let save = live.engine.save_world_cpu().expect("save");

    let mut fresh = sheets(false, 0, false);
    let before = fresh.engine.state_hash();
    let err = fresh.engine.load_world(&save).expect_err("a sprite this game never made is refused, not shattered");
    assert!(err.contains("sprite"), "{err}");
    assert_eq!(fresh.engine.state_hash(), before, "a refused load leaves the game as it was");
    for _ in 0..30 {
        fresh.step();
    }
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_names_a_haze_or_trail_sprite_by_sheet_frame_and_refuses_one_the_game_never_made() {
    fn haze(s: Sprite) -> Effect {
        HeatHaze::new(s, BLOCK_AT, Tween::hold(3.0, 60)).into()
    }
    fn trail(s: Sprite) -> Effect {
        Trail::new(s, tween(BLOCK_AT, BLOCK_AT + Vec2::new(20.0, 0.0), 60), 1.0).into()
    }
    let sprite_of = |h: &HeadlessGame<Sheets>| {
        h.engine.fx.effects().find_map(|e| match e {
            Effect::HeatHaze(e) => Some(e.sprite),
            Effect::Trail(e) => Some(e.sprite),
            _ => None,
        })
    };
    let px: Vec<u8> = (0..16 * 16).flat_map(|_| [220, 30, 30, 255]).collect();
    for (name, effect) in [("haze", haze as fn(Sprite) -> Effect), ("trail", trail)] {
        for delay in [0, 30] {
            let mut live = sheets(false, 0, false);
            let blue = live.engine.game.blue;
            live.engine.ctx().fx.spawn(effect(blue)).after(delay);
            live.step_ticks(15);
            let save = live.engine.save_world_cpu().expect("save");
            let mut other_order = sheets(true, 0, false);
            assert_ne!(other_order.engine.game.blue, blue, "the two games number the blue frame differently");
            other_order.engine.load_world(&save).expect("load");
            assert_eq!(sprite_of(&other_order), Some(other_order.engine.game.blue), "{name} after({delay}): the blue sheet's frame in the loading game");

            let mut made = sheets(false, 20, false);
            let own = made.engine.ctx().gfx.sprite_from_rgba(16, 16, &px, (0, 0));
            made.engine.ctx().fx.spawn(effect(own)).after(delay);
            made.step_ticks(15);
            let save = made.engine.save_world_cpu().expect("save");
            let mut fresh = sheets(false, 0, false);
            let before = fresh.engine.state_hash();
            let err = fresh.engine.load_world(&save).expect_err("a sprite this game never made is refused");
            assert!(err.contains(&format!("sprite {}, which this game does not have", own.0)), "{name} after({delay}): {err}");
            assert_eq!(fresh.engine.state_hash(), before, "a refused load leaves the game as it was");
            fresh.step_ticks(30);
        }
    }
}
