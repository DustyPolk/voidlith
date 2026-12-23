//! Non-deterministic gamepad rumble queue (SPEC.md section 16.1):
//! per-player max-merge per motor, tick decay, immediate clear on pause/rewind/focus loss,
//! zero rumble during recorded session and Bug Report replays, and complete isolation from
//! `SimState::state_hash()` and `InputLog`.

use voidlith::engine::bugs::BugReport;
use voidlith::headless::HeadlessGame;
use voidlith::input::{InputLog, MAX_PLAYERS, PadButton, Rumble};
use voidlith::prelude::*;

#[derive(Clone)]
struct RumbleGame {
    enable_rumble: bool,
    actor: ActorId,
    /// When set, `update` fires an overlapping pair on tick 0.
    overlap_demo: bool,
    /// When set, `update` triggers hit-stop + rumble on the specified tick.
    hitstop_at: Option<u64>,
    /// When set, `update` pauses the world on the specified tick.
    pause_world_at: Option<u64>,
    /// When set, `update` triggers a one-shot gameplay rewind on the specified tick.
    rewind_at: Option<u64>,
    /// When true, `update` calls `ctx.input.rumble(...)` every tick.
    rumble_every_tick: bool,
    /// When true, `while_rewinding` attempts to call `ctx.input.rumble(...)`.
    rumble_while_rewinding: bool,
}

impl RumbleGame {
    fn new(ctx: &mut Ctx, enable_rumble: bool) -> Self {
        ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 48).then_some([110, 90, 70, 255]));
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.bind_axis("move", Key::A, Key::D);
        let actor = ctx.actors.spawn(Actor::at(Vec2::new(32.0, 47.0))).unwrap();
        RumbleGame {
            enable_rumble,
            actor,
            overlap_demo: false,
            hitstop_at: None,
            pause_world_at: None,
            rewind_at: None,
            rumble_every_tick: false,
            rumble_while_rewinding: false,
        }
    }
}

impl Game for RumbleGame {
    fn update(&mut self, ctx: &mut Ctx) {
        let walk = ctx.input.value("move");
        let jump = ctx.input.pressed("jump");
        if let Some(a) = ctx.sim.actors.get_mut(self.actor) {
            a.vel.x = walk * 1.5;
            if jump && a.on_ground {
                a.vel.y = -3.0;
            }
        }
        let tick = ctx.time.tick;
        if self.overlap_demo && tick == 0 {
            ctx.input.rumble(0, 0.8, 0.2, 2);
            ctx.input.rumble(0, 0.3, 0.9, 4);
            ctx.input.rumble(1, 0.5, 0.1, 3);
        }
        if self.hitstop_at == Some(tick) {
            ctx.time.hitstop(2);
            ctx.input.rumble(0, 1.0, 0.5, 3);
        }
        if self.enable_rumble && (jump || self.rumble_every_tick) {
            ctx.input.rumble(0, 0.9, 0.4, 5);
            ctx.input.rumble(1, 0.2, 0.7, 3);
        }
        if self.pause_world_at == Some(tick) {
            ctx.time.pause_world(true);
        }
        if self.rewind_at == Some(tick) {
            ctx.time.rewind(3);
        }
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if self.rumble_while_rewinding {
            ctx.input.rumble(0, 1.0, 1.0, 4);
        }
    }

    fn draw(&self, _: &mut Frame) {}
}

fn game(enable_rumble: bool) -> HeadlessGame<RumbleGame> {
    let mut cfg = Config::new("rumble-test");
    cfg.audio = false;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
    HeadlessGame::without_gpu(&cfg, 1, move |ctx| RumbleGame::new(ctx, enable_rumble)).unwrap()
}

#[test]
fn overlapping_rumbles_take_stronger_per_motor_and_decay_across_ticks_including_hitstop() {
    let mut h = game(false);
    h.engine.game.overlap_demo = true;

    // Tick 0: update queues (0.8, 0.2, 2) + (0.3, 0.9, 4) on p0, and (0.5, 0.1, 3) on p1.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.8, weak: 0.9 });
    assert_eq!(h.engine.input.rumble_state(1), Rumble { strong: 0.5, weak: 0.1 });

    // Tick 1: both p0 entries still active (1 & 3 remaining); p1 has 2 remaining.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.8, weak: 0.9 });
    assert_eq!(h.engine.input.rumble_state(1), Rumble { strong: 0.5, weak: 0.1 });

    // Tick 2: p0's 2-tick strong burst expires; 4-tick request remains at (0.3, 0.9). p1 has 1 left.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.3, weak: 0.9 });
    assert_eq!(h.engine.input.rumble_state(1), Rumble { strong: 0.5, weak: 0.1 });

    // Tick 3: p0 has 1 left; p1 expires.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.3, weak: 0.9 });
    assert_eq!(h.engine.input.rumble_state(1), Rumble::ZERO);

    // Tick 4: p0 expires.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO);

    // Hit-stop: rumble queued alongside a 2-tick hit-stop counts down during hit-stop ticks
    // rather than getting stuck.
    let next_tick = h.engine.time.tick;
    h.engine.game.hitstop_at = Some(next_tick);
    h.step(); // queues hitstop(2) and rumble(0, 1.0, 0.5, 3)
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 1.0, weak: 0.5 });
    h.step(); // hitstop tick 1 (2 remaining)
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 1.0, weak: 0.5 });
    h.step(); // hitstop tick 2 (1 remaining)
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 1.0, weak: 0.5 });
    h.step(); // normal tick (0 remaining -> expired)
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO);
}

#[test]
fn pause_stops_active_rumble_immediately_for_world_pause_and_debug_time_controls() {
    let mut h = game(true);
    h.engine.enable_time_controls(64);
    h.engine.game.rumble_every_tick = true;

    // Live tick starts rumble.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });

    // World pause (ctx.time.pause_world(true)) stops rumble immediately and keeps it off
    // even if update runs while world_paused.
    h.engine.game.pause_world_at = Some(h.engine.time.tick);
    h.step();
    assert!(h.engine.time.world_paused());
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "world_paused must stop rumble immediately");
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "world_paused must keep rumble silent");
    h.engine.time.pause_world(false);

    // Resume live ticking -> rumble returns.
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });

    // Debug time controls pause (`Engine::pause`) stops rumble immediately.
    h.engine.pause();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "Engine::pause must stop rumble immediately");
    // Single-stepping while paused must not leave motors running while paused.
    h.engine.step_tick();
    h.engine.advance(1.0 / 60.0);
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "step_tick while paused must not leave rumble active");

    // Resuming restores live rumble.
    h.engine.resume();
    h.engine.advance(1.0 / 60.0);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });

    // F5 debug pause hotkey also stops rumble immediately.
    h.engine.input.set_key(Key::F5, true);
    h.engine.advance(1.0 / 60.0);
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "F5 pause hotkey must stop rumble immediately");
}

#[test]
fn rewind_scrub_restore_and_load_world_stop_active_rumble_immediately() {
    let mut h = game(true);
    h.engine.enable_time_controls(64);
    h.engine.keep_rewind(32);
    h.engine.game.rumble_every_tick = true;

    h.step_ticks(6);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });

    // 1. One-shot gameplay rewind (`ctx.time.rewind(3)`) stops active rumble immediately,
    // even though the same tick called `ctx.input.rumble`.
    h.engine.game.rewind_at = Some(h.engine.time.tick);
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "one-shot gameplay rewind must clear rumble");
    h.engine.game.rewind_at = None;

    // 2. Held gameplay rewind (`ctx.time.rewinding(true)`) stops active rumble and suppresses
    // rumble requested inside `while_rewinding`.
    h.step_ticks(4);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
    h.engine.game.rumble_while_rewinding = true;
    h.engine.time.rewinding(true);
    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "held rewind must suppress rumble");
    h.engine.time.rewinding(false);

    // 3. Debug scrub stops active rumble immediately.
    h.step_ticks(2);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
    let _ = h.engine.scrub_by(-1).unwrap();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "debug scrub must clear rumble");
    h.engine.resume();

    // 4. Explicit snapshot restore stops active rumble immediately.
    let snap = h.engine.snapshot();
    h.step_ticks(2);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "Engine::restore must clear rumble");

    // 5. Loading a World Save stops active rumble immediately.
    let save = h.engine.save_world_cpu().unwrap();
    h.step_ticks(2);
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
    h.engine.load_world(&save).unwrap();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO, "Engine::load_world must clear rumble");
}

#[test]
fn focus_loss_stops_active_rumble_immediately() {
    let mut h = game(true);
    h.engine.game.rumble_every_tick = true;

    h.step();
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
    assert_eq!(h.engine.input.rumble_state(1), Rumble { strong: 0.2, weak: 0.7 });

    // Immediate stop on lose_focus(), before the next tick even runs.
    h.engine.input.lose_focus();
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO);
    assert_eq!(h.engine.input.rumble_state(1), Rumble::ZERO);

    // Suppressed on the focus_lost() tick itself.
    h.step();
    assert!(h.engine.input.focus_lost());
    assert_eq!(h.engine.input.rumble_state(0), Rumble::ZERO);

    // Live tick after resumes normal rumble.
    h.step();
    assert!(!h.engine.input.focus_lost());
    assert_eq!(h.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
}

#[test]
fn replays_and_bug_reports_emit_zero_rumble_and_keep_state_hash_and_input_log_identical() {
    const TICKS: u32 = 40;
    let drive = |h: &mut HeadlessGame<RumbleGame>, t: u32| {
        h.engine.input.set_key(Key::D, t < 25);
        h.engine.input.set_player_pad_button(0, PadButton::South, t % 10 == 2);
    };

    // Run A: heavy rumble calls on every tick; Run B: zero rumble calls.
    let mut with_rumble = game(true);
    with_rumble.engine.game.rumble_every_tick = true;
    with_rumble.engine.record_input(128);
    with_rumble.engine.enable_time_controls(64);

    let mut without_rumble = game(false);
    without_rumble.engine.record_input(128);

    let mut hashes = Vec::with_capacity(TICKS as usize);
    for t in 0..TICKS {
        drive(&mut with_rumble, t);
        drive(&mut without_rumble, t);
        with_rumble.step();
        without_rumble.step();
        assert_eq!(with_rumble.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });
        assert_eq!(without_rumble.engine.input.rumble_state(0), Rumble::ZERO);
        let h_a = with_rumble.engine.state_hash();
        let h_b = without_rumble.engine.state_hash();
        assert_eq!(h_a, h_b, "SimState::state_hash() must be unaffected by rumble at tick {t}");
        hashes.push(h_a);
    }

    let log_a = with_rumble.engine.stop_recording().unwrap();
    let log_b = without_rumble.engine.stop_recording().unwrap();
    assert_eq!(log_a.to_bytes(), log_b.to_bytes(), "InputLog bytes must be completely unaffected by rumble");

    // 1. Recorded session replay via Engine::play_input must emit ZERO rumble and match hashes.
    let mut replay = game(true);
    replay.engine.game.rumble_every_tick = true;
    // Queue stale rumble before play_input to confirm play_input clears it immediately.
    replay.engine.input.rumble(0, 1.0, 1.0, 20);
    replay.engine.play_input(InputLog::from_bytes(&log_a.to_bytes()).unwrap());
    assert_eq!(replay.engine.input.rumble_state(0), Rumble::ZERO, "play_input must clear any active rumble");
    for (t, &expected_hash) in hashes.iter().enumerate() {
        assert!(replay.engine.playing_input());
        replay.step();
        assert_eq!(replay.engine.state_hash(), expected_hash, "replay hash mismatch at tick {t}");
        for p in 0..MAX_PLAYERS {
            assert_eq!(replay.engine.input.rumble_state(p), Rumble::ZERO, "recorded session replay must emit zero rumble for player {p} at tick {t}");
        }
    }
    // Control returns to live input after the log ends.
    assert!(!replay.engine.playing_input());
    replay.step();
    assert_eq!(replay.engine.input.rumble_state(0), Rumble { strong: 0.9, weak: 0.4 });

    // 2. Debug replay via scrub_to + replay_recorded must emit ZERO rumble.
    let _ = with_rumble.engine.scrub_to(10).unwrap();
    let _ = with_rumble.engine.replay_recorded().unwrap();
    while with_rumble.engine.replaying() {
        with_rumble.step();
        for p in 0..MAX_PLAYERS {
            assert_eq!(with_rumble.engine.input.rumble_state(p), Rumble::ZERO, "debug replay must emit zero rumble");
        }
    }

    // 3. Bug Report replay must emit ZERO rumble on every replayed tick.
    let mut bugged = game(true);
    bugged.engine.game.rumble_every_tick = true;
    bugged.engine.keep_bugs(2);
    for t in 0..20 {
        drive(&mut bugged, t);
        bugged.step();
    }
    let dir = std::env::temp_dir().join(format!("voidlith-rumble-bug-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = bugged.engine.save_bug_report(dir.join("rumble.vlbug")).unwrap();
    let report = BugReport::load(&path).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();

    let mut bug_replay = game(true);
    bug_replay.engine.game.rumble_every_tick = true;
    bug_replay.engine.input.rumble(0, 1.0, 1.0, 20);
    bug_replay.engine.load_bug_report(&report).unwrap();
    assert_eq!(bug_replay.engine.input.rumble_state(0), Rumble::ZERO, "load_bug_report must clear active rumble");
    while bug_replay.engine.playing_input() {
        bug_replay.step();
        for p in 0..MAX_PLAYERS {
            assert_eq!(bug_replay.engine.input.rumble_state(p), Rumble::ZERO, "Bug Report replay must emit zero rumble");
        }
    }
}
