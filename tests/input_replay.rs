//! Named actions, and recording and replaying the input of every tick (SPEC.md section 16.1).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::input::{InputDevice, InputLog, PadAxis, PadButton};
use voidlith::sim::Rewind;

/// A dot that walks along a line, counts its jumps, freezes for three ticks at each one,
/// rises to where the mouse is clicked, and draws a random number every tick.
#[derive(Clone, Debug, PartialEq)]
struct Walker {
    x: f32,
    y: f32,
    jumps: u32,
    noise: u32,
}

impl Walker {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind("jump", [Key::Space, Key::Up]);
        ctx.input.bind("rise", [MouseButton::Left]);
        // The same two actions on a gamepad.
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);
        ctx.input.bind("jump", [PadButton::South]);
        Walker { x: 0.0, y: 0.0, jumps: 0, noise: 0 }
    }
}

impl Game for Walker {

    fn update(&mut self, ctx: &mut Ctx) {
        self.x += ctx.input.value("move");
        if ctx.input.pressed("jump") {
            self.jumps += 1;
            ctx.time.hitstop(3);
        }
        if ctx.input.down("rise") {
            self.y = ctx.input.mouse_world.y;
        }
        self.noise = self.noise.wrapping_add(ctx.rng.below(1000));
    }

    fn draw(&self, _: &mut Frame) {}
}

fn game(seed: u64) -> HeadlessGame<Walker> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
    cfg.seed = seed;
    HeadlessGame::new(&cfg, 1, Walker::init).unwrap()
}

/// What a player does at each frame of a session: walk right, jump twice, walk left, click.
fn play(h: &mut HeadlessGame<Walker>, frame: u32) {
    let input = &mut h.engine.input;
    input.set_key(Key::D, (5..40).contains(&frame));
    input.set_key(Key::A, (60..75).contains(&frame));
    input.set_key(Key::Space, frame == 20 || frame == 50);
    input.set_mouse_button(MouseButton::Left, (30..35).contains(&frame));
    input.mouse_window = Vec2::new(frame as f32, 20.0);
}

#[test]
fn a_press_during_hit_stop_waits_for_the_next_tick() {
    let mut h = game(1);
    h.engine.input.set_key(Key::Space, true);
    h.step();
    assert_eq!((h.engine.game.jumps, h.engine.time.tick), (1, 1));
    h.engine.input.set_key(Key::Space, false);
    // Three frozen frames. A tap on the other jump key falls wholly inside them.
    h.step();
    h.engine.input.set_key(Key::Up, true);
    h.step();
    h.engine.input.set_key(Key::Up, false);
    h.step();
    assert_eq!((h.engine.game.jumps, h.engine.time.tick), (1, 1), "nothing runs during hit-stop");
    // The first tick after it sees the tap: pressed, though the key is up again.
    h.step();
    assert_eq!((h.engine.game.jumps, h.engine.time.tick), (2, 2));
}

#[test]
fn a_recorded_log_makes_a_fresh_game_do_the_same_again() {
    let mut h = game(1);
    h.engine.record_input(256);
    let mut states = Vec::new();
    for frame in 0..100 {
        play(&mut h, frame);
        h.step();
        states.push((h.engine.game.clone(), h.engine.time.tick, h.engine.state_hash()));
    }
    let end = h.engine.game.clone();
    // 35 frames to the right, three of them frozen by the first jump, then 15 to the left.
    assert!(end.x == 17.0 && end.jumps == 2 && end.y != 0.0 && end.noise > 0, "{end:?}");
    let log = h.engine.stop_recording().unwrap();
    // Two jumps froze three frames each: 94 ticks in 100 frames, and one frame of input per tick.
    assert_eq!((h.engine.time.tick, log.start_tick(), log.len()), (94, 0, 94));
    assert!(h.engine.input_log().is_none());

    // A fresh game, started with another seed and with a key stuck down. The log overrides both.
    let mut replay = game(999);
    replay.engine.input.set_key(Key::A, true);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in states.iter().enumerate() {
        assert!(replay.engine.playing_input());
        replay.step();
        assert_eq!((replay.engine.game.clone(), replay.engine.time.tick, replay.engine.state_hash()), *expected, "at frame {frame}");
    }
    // The log is used up: the keyboard is in charge again, and A is still held.
    assert!(!replay.engine.playing_input());
    replay.step();
    assert_eq!(replay.engine.game.x, end.x - 1.0);
    assert_eq!(replay.engine.stop_playing().map(|log| log.len()), Some(94));
}

#[test]
fn recorded_input_replays_from_a_snapshot_and_a_rewind_cuts_the_log() {
    let mut h = game(1);
    h.engine.record_input(256);
    let mut ring = Rewind::new(128);
    let mut states = Vec::new();
    for frame in 0..100 {
        h.engine.record(&mut ring);
        play(&mut h, frame);
        h.step();
        states.push((h.engine.game.clone(), h.engine.time.tick));
    }
    let log = h.engine.input_log().unwrap().clone();

    // Back to tick 30, hands off the keys, and the log plays the rest of the session again.
    for key in [Key::A, Key::D, Key::Space] {
        h.engine.input.set_key(key, false);
    }
    assert_eq!(h.engine.rewind(&mut ring, 30), Ok(30));
    h.engine.play_input(log.clone());
    while h.engine.playing_input() {
        h.step();
    }
    assert_eq!((h.engine.game.clone(), h.engine.time.tick), *states.last().unwrap());
    // The recording went on through the replay and holds the same session.
    assert_eq!(h.engine.input_log(), Some(&log));

    // Back again, and this time the player does something else: the log follows the new path.
    h.engine.stop_playing();
    assert_eq!(h.engine.rewind(&mut ring, 30), Ok(30));
    for _ in 0..10 {
        h.engine.input.set_key(Key::A, true);
        h.step();
    }
    let now = h.engine.input_log().unwrap();
    assert_eq!((now.start_tick(), now.end_tick()), (0, 40));
    assert!(now.get(29) == log.get(29) && now.get(35).unwrap().key_down(Key::A) && !log.get(35).unwrap().key_down(Key::A));
}

/// No pad is needed to test pad input: `set_pad_button` and `set_pad_axis` are what the
/// gamepad reader itself calls.
#[test]
fn a_pad_drives_the_same_actions_and_its_stick_is_in_the_log() {
    let mut h = game(1);
    h.engine.record_input(64);
    // The stick half way to the right: half speed, for ten ticks.
    h.engine.input.set_pad_axis(PadAxis::LeftX, 0.5);
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.game.x, 5.0);
    // The jump button: one more half step, a jump, and three frozen frames.
    h.engine.input.set_pad_button(PadButton::South, true);
    h.step();
    h.engine.input.set_pad_button(PadButton::South, false);
    h.engine.input.set_pad_axis(PadAxis::LeftX, -1.0);
    for _ in 0..7 {
        h.step();
    }
    let end = (h.engine.game.clone(), h.engine.time.tick);
    assert_eq!((end.0.x, end.0.jumps, end.1), (1.5, 1, 15), "three of the seven frames were frozen, four went left");

    let log = h.engine.stop_recording().unwrap();
    assert_eq!(log.get(3).unwrap().pad_axis(PadAxis::LeftX), 0.5);
    assert!(log.get(10).unwrap().pad_down(PadButton::South) && !log.get(11).unwrap().pad_down(PadButton::South));
    let mut replay = game(1);
    replay.engine.play_input(log);
    while replay.engine.playing_input() {
        replay.step();
    }
    assert_eq!((replay.engine.game.clone(), replay.engine.time.tick), end);
}

/// A game that only shows a prompt for its jump, and keeps the last line it drew.
#[derive(Clone)]
struct Prompt {
    shown: std::cell::RefCell<String>,
}

impl Prompt {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        Prompt { shown: Default::default() }
    }
}

impl Game for Prompt {

    fn update(&mut self, _: &mut Ctx) {}

    fn draw(&self, frame: &mut Frame) {
        let line = frame.input().hint("PRESS {jump}");
        frame.ui_text(Vec2::ZERO, &line, Color::WHITE);
        *self.shown.borrow_mut() = line;
    }
}

#[test]
fn prompts_drawn_follow_the_device_the_player_used_last() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Prompt::init).unwrap();
    let shown = |h: &mut HeadlessGame<Prompt>| {
        h.step();
        h.render();
        h.engine.game.shown.borrow().clone()
    };
    assert_eq!(shown(&mut h), "PRESS SPACE");
    h.engine.input.set_pad_button(PadButton::South, true);
    assert_eq!((shown(&mut h), h.engine.input.device()), ("PRESS A".to_string(), InputDevice::Gamepad));
    // Paused, no tick runs, but what is drawn still follows the player.
    h.engine.enable_time_controls(60);
    h.engine.pause();
    let tick = h.engine.time.tick;
    h.engine.input.set_key(Key::Space, true);
    assert_eq!(shown(&mut h), "PRESS SPACE");
    h.engine.input.set_pad_axis(PadAxis::LeftY, 1.0);
    assert_eq!(shown(&mut h), "PRESS A");
    assert_eq!(h.engine.time.tick, tick, "paused");
    // A frame the engine did not make has an input with nothing bound.
    let f = h.engine.renderer.begin_frame();
    assert_eq!((f.input().hint("PRESS {jump}"), f.input().device()), ("PRESS {jump}".to_string(), InputDevice::Keyboard));
}
