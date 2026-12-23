//! The debug time controls and the rewind scrubber (SPEC.md section 18.3): pause, step,
//! slow motion, scrubbing through the history, and playing the recorded input again from a
//! scrubbed moment, also through a script that was changed meanwhile.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

/// A game whose only state is in the engine: one Lua actor, walked by the `move` axis.
#[derive(Clone)]
struct Stage {
    walker: Option<ActorId>,
}

/// Walks one pixel per tick of held direction and counts its ticks in a var.
const WALKER: &str = "return {
    spawn = function(self) self.vars.ticks = 0 end,
    update = function(self)
        self.vars.ticks += 1
        self.pos = self.pos + vec2(input.axis('move'), 0)
        self.height = self.vars.ticks
    end,
}";

impl Stage {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("walker", WALKER).unwrap();
        let walker = ctx.spawn_scripted("walker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) });
        Stage { walker }
    }
}

impl Game for Stage {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Stage> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Stage::init).unwrap()
}

/// Where the walker is, and how many ticks it has counted.
fn walker(h: &HeadlessGame<Stage>) -> (f32, f32) {
    let a = h.engine.actors.get(h.engine.game.walker.unwrap()).unwrap();
    (a.pos.x, a.height)
}

/// The keys of a session: right for forty frames, nothing for twenty, left for ten, right to the end.
fn hold(h: &mut HeadlessGame<Stage>, frame: u32) {
    let (left, right) = match frame {
        0..40 => (false, true),
        40..60 => (false, false),
        60..70 => (true, false),
        _ => (false, true),
    };
    h.engine.input.set_key(Key::A, left);
    h.engine.input.set_key(Key::D, right);
}

/// The sum of the `move` axis over the ticks from `from` up to `to`, by the same table.
fn moved(from: u32, to: u32) -> f32 {
    (from..to).map(|f| if (60..70).contains(&f) { -1.0 } else if (40..60).contains(&f) { 0.0 } else { 1.0 }).sum()
}

fn no_errors(h: &mut HeadlessGame<Stage>) {
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn the_controls_do_nothing_until_they_are_turned_on() {
    let mut h = game();
    assert!(!h.engine.time_controls_on() && h.engine.history_range().is_none());
    // The hotkeys are not read, and the calls that need a history say why they fail.
    h.engine.input.set_key(Key::F5, true);
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, 10);
    assert!(h.engine.scrub_to(3).unwrap_err().contains("enable_time_controls"));
    assert!(h.engine.replay_recorded().unwrap_err().contains("enable_time_controls"));
    assert_eq!(h.engine.time.tick, 10);
}

#[test]
fn pause_step_and_slow_motion() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    h.engine.input.set_key(Key::D, true);
    for _ in 0..10 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h)), (10, (10.0, 10.0)));

    // Paused: frames go by, the game does not.
    h.engine.pause();
    for _ in 0..10 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h)), (10, (10.0, 10.0)));
    // One step is one tick, however many frames follow.
    h.engine.step_tick();
    for _ in 0..5 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h)), (11, (11.0, 11.0)));
    h.engine.step_tick();
    h.engine.step_tick();
    h.step();
    assert_eq!(h.engine.time.tick, 13);

    // Going on, at a quarter of the speed: sixty frames are fifteen ticks. The game's own
    // time scale is not touched; it belongs to the game.
    h.engine.resume();
    h.engine.set_debug_speed(0.25);
    for _ in 0..60 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, h.engine.time.scale()), (28, 1.0));
    h.engine.set_debug_speed(1.0);
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, 38);
    no_errors(&mut h);
}

#[test]
fn the_hotkeys_work_while_the_game_is_paused() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    h.engine.input.set_key(Key::D, true);
    let press = |h: &mut HeadlessGame<Stage>, key: Key, frames: u32| {
        h.engine.input.set_key(key, true);
        for _ in 0..frames {
            h.step();
        }
        h.engine.input.set_key(key, false);
        h.step();
    };
    for _ in 0..20 {
        h.step();
    }
    // F5 pauses. Held for several frames, it still counts once.
    press(&mut h, Key::F5, 3);
    let paused_at = h.engine.time.tick;
    assert!(h.engine.timeline.controls.paused && (20..=21).contains(&paused_at));
    // F6 steps one tick. F9 held goes back a tick per frame, F10 forward again.
    press(&mut h, Key::F6, 4);
    assert_eq!(h.engine.time.tick, paused_at + 1);
    press(&mut h, Key::F9, 6);
    assert_eq!(h.engine.time.tick, paused_at + 1 - 6);
    assert_eq!(walker(&h).0, (paused_at + 1 - 6) as f32, "the game is shown as it was then");
    press(&mut h, Key::F10, 2);
    assert_eq!(h.engine.time.tick, paused_at + 1 - 4);
    // F7 slows, twice: a quarter speed. F8 brings it back up one step. F5 goes on.
    press(&mut h, Key::F7, 1);
    press(&mut h, Key::F7, 1);
    assert_eq!(h.engine.timeline.controls.speed, 0.25);
    press(&mut h, Key::F8, 1);
    assert_eq!(h.engine.timeline.controls.speed, 0.5);
    press(&mut h, Key::F5, 1);
    assert!(!h.engine.timeline.controls.paused);
    // With no hotkeys set, the keys are the game's own again.
    h.engine.timeline.controls.keys = None;
    press(&mut h, Key::F5, 2);
    assert!(!h.engine.timeline.controls.paused);
    no_errors(&mut h);
}

#[test]
fn scrubbing_goes_back_and_forth_and_going_on_replaces_what_came_after() {
    let mut h = game();
    h.engine.enable_time_controls(200);
    let mut seen = Vec::new();
    for frame in 0..100 {
        seen.push((walker(&h), h.engine.state_hash()));
        hold(&mut h, frame);
        h.step();
    }
    let present = (walker(&h), h.engine.state_hash());
    assert_eq!(h.engine.history_range(), Some((0, 99)), "one snapshot before each tick");

    // Back to tick 40, forward to 70, and to the present, which was saved on the way out.
    assert_eq!(h.engine.scrub_to(40), Ok(40));
    assert!(h.engine.timeline.controls.paused);
    assert_eq!((walker(&h), h.engine.state_hash()), seen[40]);
    assert_eq!(h.engine.scrub_by(30), Ok(70));
    assert_eq!((walker(&h), h.engine.state_hash()), seen[70]);
    assert_eq!(h.engine.scrub_to(100), Ok(100));
    assert_eq!((walker(&h), h.engine.state_hash()), present);
    // Past either end is the end.
    assert_eq!(h.engine.scrub_to(5000), Ok(100));
    assert_eq!(h.engine.scrub_by(-5000), Ok(0));
    assert_eq!(h.engine.history_range(), Some((0, 100)), "scrubbing drops nothing");
    h.step();
    assert_eq!(h.engine.time.tick, 0, "still paused");

    // From tick 50 the player goes on, standing still: the old future is gone.
    assert_eq!(h.engine.scrub_to(50), Ok(50));
    h.engine.input.set_key(Key::A, false);
    h.engine.input.set_key(Key::D, false);
    h.engine.resume();
    for _ in 0..10 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h)), (60, (seen[50].0.0, 60.0)));
    assert_eq!(h.engine.history_range(), Some((0, 59)));
    assert_eq!(h.engine.scrub_to(100), Ok(60), "tick 100 no longer happened");
    no_errors(&mut h);
}

#[test]
fn only_the_last_ticks_are_kept() {
    let mut h = game();
    h.engine.enable_time_controls(30);
    for frame in 0..100 {
        hold(&mut h, frame);
        h.step();
    }
    assert_eq!(h.engine.history_range(), Some((69, 99)));
    assert_eq!(h.engine.scrub_to(10), Ok(70), "the oldest moment kept: thirty ticks before the present");
    // The input log is cut back with it, now and then, and never falls behind the snapshots.
    let log = h.engine.input_log().unwrap();
    assert!(log.start_tick() <= 70 && log.len() <= 62, "from {} with {} ticks", log.start_tick(), log.len());
    assert_eq!(h.engine.replay_recorded(), Ok(100));
    while !h.engine.timeline.controls.paused {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h).0), (100, moved(0, 100)));
    no_errors(&mut h);
}

/// A recording the game started itself, to replay the whole session later, is kept whole
/// while the time controls are on, and the controls replay from it.
#[test]
fn a_recording_the_game_started_is_kept_whole() {
    let mut h = game();
    h.engine.enable_time_controls(30);
    h.engine.record_input(200);
    for frame in 0..100 {
        hold(&mut h, frame);
        h.step();
    }
    let log = h.engine.input_log().unwrap();
    assert_eq!((log.start_tick(), log.len()), (0, 100), "not cut back to the history");
    assert_eq!(h.engine.scrub_by(-20), Ok(80));
    assert_eq!(h.engine.replay_recorded(), Ok(100));
    while !h.engine.timeline.controls.paused {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h).0), (100, moved(0, 100)));
    // The log was written again over the replayed ticks, the same as before.
    assert_eq!(h.engine.input_log().unwrap().len(), 100);
    no_errors(&mut h);
}

/// The scrubber: rewind, swap a script for a changed version, play
/// the recorded input again, and get the state the changed script should produce.
#[test]
fn recorded_input_replays_through_a_changed_script() {
    let mut h = game();
    h.engine.enable_time_controls(200);
    let mut hashes = Vec::new();
    for frame in 0..100 {
        hold(&mut h, frame);
        h.step();
        hashes.push(h.engine.state_hash());
    }
    let first_play = walker(&h);
    assert_eq!(first_play, (moved(0, 100), 100.0));

    // First with the script as it was: the replay is the first play again, tick for tick.
    assert_eq!(h.engine.scrub_to(40), Ok(40));
    let at_40 = walker(&h);
    assert_eq!(at_40, (40.0, 40.0));
    // Hands off the keys: what happens next comes from the recording.
    h.engine.input.set_key(Key::A, false);
    h.engine.input.set_key(Key::D, false);
    assert_eq!(h.engine.replay_recorded(), Ok(100));
    assert!(h.engine.replaying() && !h.engine.timeline.controls.paused);
    for expected in &hashes[40..] {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {}", h.engine.time.tick);
    }
    assert!(h.engine.timeline.controls.paused && !h.engine.replaying(), "the replay stops where the recording ended");
    assert_eq!((h.engine.time.tick, walker(&h)), (100, first_play));

    // Now the changed script: twice as fast, and it drifts down a pixel a tick.
    let changed = WALKER.replace("vec2(input.axis('move'), 0)", "vec2(input.axis('move') * 2, 1)");
    assert_ne!(changed, WALKER);
    assert_eq!(h.engine.scrub_to(40), Ok(40));
    h.engine.scripts.load_source("walker", &changed).unwrap();
    assert_eq!(walker(&h), at_40, "changing the script moves nothing by itself");
    assert_eq!(h.engine.replay_recorded(), Ok(100));
    let mut frames = 0;
    while !h.engine.timeline.controls.paused {
        h.step();
        frames += 1;
        assert!(frames <= 60, "the replay did not end");
    }
    // Sixty ticks of the same input through the new code, from where the actor was at tick 40.
    // Its var went on counting: vars are state, the script is not.
    let actor = *h.engine.actors.get(h.engine.game.walker.unwrap()).unwrap();
    assert_eq!((h.engine.time.tick, frames), (100, 60));
    assert_eq!((actor.pos, actor.height), (Vec2::new(40.0 + 2.0 * moved(40, 100), 60.0), 100.0));
    assert_ne!(h.engine.state_hash(), *hashes.last().unwrap());

    // The new timeline is the history now: scrubbing shows the changed script's past.
    assert_eq!(h.engine.scrub_to(70), Ok(70));
    assert_eq!(walker(&h).0, 40.0 + 2.0 * moved(40, 70));
    no_errors(&mut h);
}

/// The same with a script file saved while the game is paused, as when editing by hand.
#[test]
fn a_script_saved_while_scrubbed_back_is_loaded_before_the_replay() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("scrub_walker.luau");
    std::fs::write(&path, WALKER).unwrap();
    let mut h = game();
    h.engine.hot_reload.enabled = true;
    h.engine.scripts.load_file("walker", &path).unwrap();
    h.engine.enable_time_controls(200);
    for frame in 0..100 {
        hold(&mut h, frame);
        h.step();
    }
    assert_eq!(walker(&h).0, moved(0, 100));

    assert_eq!(h.engine.scrub_to(60), Ok(60));
    // Saved while paused: no tick runs, so the usual check every 30 ticks never comes.
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&path, WALKER.replace("input.axis('move')", "input.axis('move') * 3")).unwrap();
    h.engine.replay_recorded().unwrap();
    while !h.engine.timeline.controls.paused {
        h.step();
    }
    assert_eq!((h.engine.time.tick, walker(&h).0), (100, moved(0, 60) + 3.0 * moved(60, 100)));
    no_errors(&mut h);
}

#[test]
fn a_line_at_the_bottom_says_what_the_controls_are_doing() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    for frame in 0..60 {
        hold(&mut h, frame);
        h.step();
    }
    // Rows of the picture that have any lit pixel in the strip where the line is drawn.
    let lit = |h: &HeadlessGame<Stage>| {
        let (w, _, rgba) = h.read_output();
        (76..82).filter(|y| (0..w).any(|x| rgba[((y * w + x) * 4) as usize] > 128)).count()
    };
    assert_eq!(lit(&h), 0, "nothing is drawn while the game simply runs");
    h.engine.scrub_to(30).unwrap();
    h.step();
    assert!(lit(&h) >= 5, "PAUSED, the tick and the bar");
    // Turned off, or with the game running again, the line is gone.
    h.engine.timeline.controls.show = false;
    h.step();
    assert_eq!(lit(&h), 0);
    h.engine.timeline.controls.show = true;
    h.engine.resume();
    h.step();
    assert_eq!(lit(&h), 0);
    if std::env::var("VOIDLITH_SHOTS").is_ok() {
        let dir = "target/shots/15";
        std::fs::create_dir_all(dir).unwrap();
        h.engine.scrub_to(30).unwrap();
        h.step();
        h.save_output(format!("{dir}/line_paused.png")).unwrap();
        h.engine.set_debug_speed(0.25);
        h.engine.replay_recorded().unwrap();
        h.step();
        h.save_output(format!("{dir}/line_replay.png")).unwrap();
    }
}

/// A game that lands one blow at tick 20: a shockwave and a flash on game time, a shake on
/// real time, and three ticks of hit-stop.
#[derive(Clone)]
struct Blow;

impl Blow {
    fn init(_: &mut Ctx) -> Self {
        Blow
    }
}

impl Game for Blow {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 20 {
            ctx.impact(Impact::at(Vec2::ZERO).hitstop(3));
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_moment_with_an_effect_on_real_time_in_it_comes_back_as_it_was_seen() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Blow::init).unwrap();
    h.engine.enable_time_controls(120);
    // Sixty frames. After every frame the state is noted under its tick.
    let mut seen = std::collections::HashMap::new();
    let mut with_effects = 0;
    for _ in 0..60 {
        h.step();
        with_effects += (h.engine.fx.active() > 0) as u32;
        seen.insert(h.engine.time.tick, h.engine.state_hash());
    }
    // The blow's effects ran, and its three frames of hit-stop gave no tick.
    assert!(with_effects >= 8 && h.engine.time.tick == 57, "{with_effects} frames with effects, tick {}", h.engine.time.tick);
    // Every tick kept comes back as it was at the end of its frame: the effects too, the
    // one on real time among them.
    h.engine.pause();
    assert_eq!(h.engine.history_range(), Some((0, 56)));
    for tick in (1..=56).rev() {
        assert_eq!(h.engine.scrub_to(tick), Ok(tick));
        assert_eq!(h.engine.state_hash(), seen[&tick], "tick {tick}");
    }
}

#[test]
fn a_key_let_go_before_the_frame_still_acts() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    h.engine.input.set_key(Key::D, true);
    for _ in 0..20 {
        h.step();
    }
    let tap = |h: &mut HeadlessGame<Stage>, key: Key| {
        h.engine.input.set_key(key, true);
        h.engine.input.set_key(key, false);
        h.step();
    };
    tap(&mut h, Key::F5);
    assert!(h.engine.timeline.controls.paused, "F5 down and up between two frames pauses");
    let paused_at = h.engine.time.tick;
    tap(&mut h, Key::F6);
    assert_eq!(h.engine.time.tick, paused_at + 1, "a tap of F6 while paused steps one tick");
    tap(&mut h, Key::F9);
    assert_eq!(h.engine.time.tick, paused_at, "a tap of F9 goes back one tick");
    h.engine.input.set_key(Key::F9, true);
    for _ in 0..3 {
        h.step();
    }
    h.engine.input.set_key(Key::F9, false);
    assert_eq!(h.engine.time.tick, paused_at - 3, "F9 held goes back one tick every frame");
    h.engine.input.set_key(Key::F5, true);
    h.engine.input.release_keyboard_and_mouse();
    h.step();
    assert!(!h.engine.timeline.controls.paused, "a press whose release came from the window losing focus counts");
    no_errors(&mut h);
}
