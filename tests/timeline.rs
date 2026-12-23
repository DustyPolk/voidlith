//! Pure-CPU tests for `Timeline` operating directly on `SimState` (no GPU or Renderer).

use voidlith::prelude::*;
use voidlith::audio::{Audio, Bus};
use voidlith::sim::SimState;
use voidlith::engine::timeline::Timeline;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[derive(Clone, Default, Debug, PartialEq)]
struct MiniGame {
    updates: u32,
    x: i32,
    rewinds: u32,
    last_before_updates: u32,
    while_rewinding_calls: u32,
}

fn new_world() -> (SimState, MiniGame, Input, Audio, Timeline<MiniGame>) {
    (SimState::new(60, 7, 32), MiniGame::default(), Input::default(), Audio::silent(), Timeline::new())
}

#[test]
fn tick_accumulation_respects_time_scale_debug_speed_and_catch_up_cap() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();

    // At 60 Hz, one 1/60s frame runs 1 tick; a half-step accumulates without running.
    let ran = tl.advance_cpu(
        1.0 / 120.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _input, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick, game.updates), (0, 0, 0));
    assert!((tl.render_alpha(&sim.time) - 0.5).abs() < 1e-4);

    // Another half-step crosses the threshold and runs tick 0 -> 1.
    let ran = tl.advance_cpu(
        1.0 / 120.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _input, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick, sim.time.played(), game.updates), (1, 1, 1, 1));
    assert!(tl.render_alpha(&sim.time) < 1e-4);

    // Time scale 0.5 + debug speed 0.5 -> quarter rate: 16 frames of 1/60s run 4 ticks.
    sim.time.set_scale(0.5);
    tl.set_debug_speed(0.5);
    for _ in 0..16 {
        tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_sim, g, _input, _clip| g.updates += 1,
            |_, _, _| {},
            |_, _| {},
        );
    }
    assert_eq!((sim.time.tick, game.updates), (5, 5));

    // A huge dt is clamped to MAX_CATCH_UP (5) ticks per frame.
    sim.time.set_scale(1.0);
    tl.set_debug_speed(1.0);
    let ran = tl.advance_cpu(
        1.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _input, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick, game.updates), (5, 10, 10));
}

#[test]
fn hitstop_freezes_game_tick_and_input_and_holds_render_alpha_at_zero() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();

    // Trigger 3 ticks of hit-stop on the first tick.
    sim.time.hitstop(3);
    input.set_key(Key::D, true);
    input.set_key(Key::D, false);

    for expected_left in [2u32, 1, 0] {
        let ran = tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_sim, g, inp, _clip| {
                g.updates += 1;
                if inp.key_pressed(Key::D) {
                    g.x += 1;
                }
            },
            |_, _, _| {},
            |_, _| {},
        );
        assert_eq!(ran, 1);
        assert_eq!((sim.time.tick, sim.time.played(), game.updates, game.x), (0, 0, 0, 0));
        if expected_left > 0 {
            assert_eq!(tl.render_alpha(&sim.time), 0.0, "hitstop holds render_alpha at 0");
        }
    }

    // Next tick runs update and sees the latched press of D that waited through hit-stop.
    tl.advance_cpu(
        1.0 / 60.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, inp, _clip| {
            g.updates += 1;
            if inp.key_pressed(Key::D) {
                g.x += 1;
            }
        },
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((sim.time.tick, sim.time.played(), game.updates, game.x), (1, 1, 1, 1));
}

#[test]
fn pause_and_step_tick_control_execution_without_touching_time_scale() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.enable_time_controls(60);

    // Pause stops ticks and holds render_alpha & real_alpha at 1.0.
    tl.pause();
    for _ in 0..5 {
        let ran = tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_sim, g, _inp, _clip| g.updates += 1,
            |_, _, _| {},
            |_, _| {},
        );
        assert_eq!(ran, 0);
    }
    assert_eq!((sim.time.tick, game.updates), (0, 0));
    assert_eq!((tl.render_alpha(&sim.time), tl.real_alpha()), (1.0, 1.0));

    // step_tick runs exact requested count on the next advance.
    tl.step_tick();
    tl.step_tick();
    let ran = tl.advance_cpu(
        1.0 / 60.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _inp, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick, game.updates), (2, 2, 2));

    // Subsequent advance while still paused runs 0.
    let ran = tl.advance_cpu(
        1.0 / 60.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _inp, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick), (0, 2));

    // Resume runs normally again.
    tl.resume();
    let ran = tl.advance_cpu(
        1.0 / 60.0,
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_sim, g, _inp, _clip| g.updates += 1,
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!((ran, sim.time.tick, sim.time.scale()), (1, 3, 1.0));
}

#[test]
fn scrub_back_and_forth_and_edit_state_truncates_future_and_unified_input_log() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.enable_time_controls(120);

    let mut seen = Vec::new();
    for frame in 0..40u32 {
        seen.push((sim.state_hash(), game.clone()));
        input.set_key(Key::D, frame < 20);
        input.set_key(Key::A, frame >= 20);
        tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_sim, g, inp, _clip| {
                g.updates += 1;
                if inp.key_down(Key::D) {
                    g.x += 1;
                }
                if inp.key_down(Key::A) {
                    g.x -= 1;
                }
            },
            |_, _, _| {},
            |_, _| {},
        );
    }
    let present = (sim.state_hash(), game.clone());
    assert_eq!(tl.history_range(), Some((0, 39)));
    assert_eq!(game.x, 0, "20 right then 20 left");

    // Scrub back to tick 15, forward to 25, back to present (saved on first scrub).
    assert_eq!(tl.scrub_to(15, &mut sim, &mut game), Ok(15));
    assert!(tl.controls.paused);
    assert_eq!((sim.state_hash(), game.clone()), seen[15]);
    assert_eq!(game.x, 15);
    assert_eq!(tl.scrub_by(10, &mut sim, &mut game), Ok(25));
    assert_eq!((sim.state_hash(), game.clone()), seen[25]);
    assert_eq!(tl.scrub_to(999, &mut sim, &mut game), Ok(40));
    assert_eq!((sim.state_hash(), game.clone()), present);
    assert_eq!(tl.history_range(), Some((0, 40)), "scrubbing preserves the future");

    // Scrub to tick 20, start a replay, then edit_state -> drops future snapshots & input log and stops replay.
    assert_eq!(tl.scrub_to(20, &mut sim, &mut game), Ok(20));
    assert_eq!(tl.replay_recorded(&mut sim), Ok(40));
    assert!(tl.replaying() && tl.playing_input(sim.time.played()));

    let edited_tick = tl.edit_state(&mut sim, &mut game, |s, g| {
        g.x = 777;
        s.time.played()
    });
    assert_eq!(edited_tick, 20);
    assert_eq!(tl.history_range(), Some((0, 20)), "future snapshots dropped");
    assert_eq!(tl.input_log().unwrap().end_tick(), 20, "unified input log truncated to played");
    assert!(!tl.replaying() && !tl.playing_input(sim.time.played()));
    assert!(tl.replay_recorded(&mut sim).is_err(), "no future recorded input left to replay");
    // Scrubbing forward clamps at the edited moment.
    assert_eq!(tl.scrub_to(40, &mut sim, &mut game), Ok(20));
    assert_eq!(game.x, 777);
}

#[test]
fn replay_recorded_plays_until_log_end_then_pauses_automatically() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.enable_time_controls(100);

    let mut hashes = Vec::new();
    for frame in 0..30u32 {
        input.set_key(Key::D, frame % 3 != 0);
        tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |s, g, inp, _clip| {
                g.updates += 1;
                if inp.key_down(Key::D) {
                    g.x += 1;
                }
                let _ = s.rng.next_u32();
            },
            |_, _, _| {},
            |_, _| {},
        );
        hashes.push((sim.state_hash(), game.x));
    }
    let final_x = game.x;

    // Scrub back to tick 10, release live keys, and replay recorded input.
    assert_eq!(tl.scrub_to(10, &mut sim, &mut game), Ok(10));
    input.set_key(Key::D, false);
    assert_eq!(tl.replay_recorded(&mut sim), Ok(30));
    assert!(tl.replaying() && !tl.controls.paused);

    let mut steps = 0;
    while !tl.controls.paused {
        tl.advance_cpu(
            1.0 / 60.0,
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |s, g, inp, _clip| {
                g.updates += 1;
                if inp.key_down(Key::D) {
                    g.x += 1;
                }
                let _ = s.rng.next_u32();
            },
            |_, _, _| {},
            |_, _| {},
        );
        assert_eq!((sim.state_hash(), game.x), hashes[10 + steps]);
        steps += 1;
        assert!(steps <= 25, "replay did not pause at end");
    }
    assert_eq!((steps, sim.time.tick, game.x), (20, 30, final_x));
    assert!(tl.controls.paused && !tl.replaying() && !tl.playing_input(sim.time.played()));
}

#[test]
fn unified_input_log_retention_and_clip_trigger_mailbox() {
    // 1. Time controls alone prune the unified log when it exceeds 2 * history.
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.enable_time_controls(10);
    for _ in 0..50 {
        tl.advance_cpu(1.0 / 60.0, &mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |_, _| {});
    }
    let log = tl.input_log().unwrap();
    assert!(log.start_tick() > 0 && log.len() <= 22, "pruned to recent history: start={}, len={}", log.start_tick(), log.len());

    // 2. Enabling clip retention prevents pruning and keeps tick 0 + RNG seed intact in the same single log.
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.enable_time_controls(10);
    tl.set_clips_retention(true, 128);
    let mut clip_seen = None;
    for t in 0..50u32 {
        let req = tl.tick_cpu(
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_sim, g, _inp, clip| {
                g.updates += 1;
                if t == 25 {
                    *clip = Some(3.5);
                }
            },
            |_, _, _| {},
            |_, _| {},
        );
        if req.is_some() {
            clip_seen = req;
        }
    }
    let log = tl.input_log().unwrap();
    assert_eq!((log.start_tick(), log.len()), (0, 50), "clip retention keeps the unified log from tick 0");
    assert!(log.seed().is_some());
    assert_eq!(clip_seen, Some(3.5), "clip request mailbox drained after tick 25");

    // 3. Manual record_input keeps whole; stop_recording returns it and leaves log alive while clips need it.
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.record_input(64);
    for _ in 0..15 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |_, _| {});
    }
    let taken = tl.stop_recording().unwrap();
    assert_eq!((taken.start_tick(), taken.len()), (0, 15));
    assert!(tl.input_log().is_none(), "no other consumer needed the log");
}

#[test]
fn gameplay_rewind_and_held_rewind_step_back_hush_audio_and_invoke_on_rewound() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    assert!(!tl.rewind_kept());
    tl.keep_rewind(60, &mut sim);
    assert!(tl.rewind_kept());

    let mut seen = vec![(sim.state_hash(), game.updates, game.x)];
    for _ in 0..40 {
        tl.tick_cpu(
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |s, g, _inp, _clip| {
                g.updates += 1;
                g.x += 2;
                let _ = s.rng.next_u32();
            },
            |_, _, _| {},
            |_, _| {},
        );
        seen.push((sim.state_hash(), game.updates, game.x));
    }
    assert_eq!((sim.time.tick, sim.time.played(), sim.time.rewind_range()), (40, 40, 40));

    // One-shot rewind of 15 ticks from tick 40 -> lands at tick 26 (41 - 15), played becomes 41.
    tl.tick_cpu(
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |s, g, _inp, _clip| {
            g.updates += 1;
            g.x += 2;
            s.time.rewind(15);
        },
        |_, _, _| {},
        |g, before| {
            g.rewinds = before.rewinds + 1;
            g.last_before_updates = before.updates;
        },
    );
    assert_eq!((sim.time.tick, sim.time.played()), (26, 41));
    assert_eq!((sim.state_hash(), game.updates, game.x), seen[26]);
    assert_eq!((game.rewinds, game.last_before_updates), (1, 41));

    // Held rewind at speed 3: pauses Effects bus while active and steps back 3 ticks per tick.
    sim.time.set_rewind_speed(3);
    sim.time.rewinding(true);
    for step in 1..=5u64 {
        tl.tick_cpu(
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |_s, g, _inp, _clip| g.updates += 1,
            |_s, g, _inp| g.while_rewinding_calls += 1,
            |g, before| {
                g.rewinds = before.rewinds + 1;
                g.while_rewinding_calls = before.while_rewinding_calls;
            },
        );
        assert_eq!(sim.time.tick, 26 - 3 * step);
        assert_eq!(sim.time.played(), 41 + step);
        assert!(audio.bus_paused(Bus::Effects), "effects bus hushed during held rewind");
        assert!(!audio.bus_paused(Bus::Music), "music bus untouched");
        assert_eq!(tl.render_alpha(&sim.time), 1.0);
    }
    assert_eq!((sim.time.tick, game.while_rewinding_calls, game.rewinds), (11, 5, 6));

    // Releasing inside while_rewinding lets the SAME tick play on and resumes Effects bus.
    tl.tick_cpu(
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |s, g, _inp, _clip| {
            g.updates += 1;
            g.x += 2;
            let _ = s.rng.next_u32();
        },
        |s, g, _inp| {
            g.while_rewinding_calls += 1;
            s.time.rewinding(false);
        },
        |_, _| panic!("should not rewind after releasing"),
    );
    assert!(!sim.time.is_rewinding());
    assert!(!audio.bus_paused(Bus::Effects), "effects bus resumed once rewind stopped");
    assert_eq!((sim.time.tick, sim.time.played()), (12, 47));
    assert_eq!((sim.state_hash(), game.updates, game.x), seen[12]);

    // A bus paused by the game itself remains paused after a held rewind ends.
    audio.pause_bus(Bus::Effects);
    sim.time.rewinding(true);
    tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, _, _, _| {}, |_, _, _| {}, |_, _| {});
    tl.tick_cpu(
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |_, _, _, _| {},
        |s, _, _| s.time.rewinding(false),
        |_, _| {},
    );
    assert!(!sim.time.is_rewinding());
    assert!(audio.bus_paused(Bus::Effects), "user-paused effects bus stays paused");
}

#[test]
fn pure_cpu_timeline_steady_state_rewind_allocates_nothing_once_warm() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.keep_rewind(128, &mut sim);
    tl.enable_time_controls(128);
    tl.record_input(1024);

    // Warm up both rings, the reusable `before` slot, actors, lights, and weather.
    for i in 0..8 {
        sim.actors.spawn(Actor::at(Vec2::new(i as f32 * 4.0, 0.0))).unwrap();
        sim.lights.place(Light::point(Vec2::new(i as f32 * 6.0, 0.0), 16.0)).unwrap();
    }
    for _ in 0..160 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |_, _| {});
    }
    sim.time.set_rewind_speed(2);
    sim.time.rewinding(true);
    for _ in 0..10 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |g, b| g.rewinds = b.rewinds + 1);
    }
    sim.time.rewinding(false);
    for _ in 0..160 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |_, _| {});
    }

    let tick_before = sim.time.tick;
    let before_allocs = ALLOCATIONS.with(|c| c.get());
    sim.time.rewinding(true);
    for _ in 0..40 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |g, b| g.rewinds = b.rewinds + 1);
    }
    sim.time.rewinding(false);
    for _ in 0..40 {
        tl.tick_cpu(&mut sim, &mut game, &mut input, &mut audio, |_, g, _, _| g.updates += 1, |_, _, _| {}, |_, _| {});
    }
    let after_allocs = ALLOCATIONS.with(|c| c.get());
    assert_eq!(sim.time.tick, tick_before - 40);
    assert_eq!(after_allocs - before_allocs, 0, "warm timeline rewind + forward play allocated {} times", after_allocs - before_allocs);
}



/// A recording the game starts mid-session while clips keep the shared log from tick 0
/// must not cut that log: clips still need tick 0 and its seed. The recording comes back
/// from `stop_recording` starting where it was asked for, with the generator's state there.
#[test]
fn record_input_mid_session_keeps_the_log_clips_need() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    tl.set_clips_retention(true, 128);
    let tick = |tl: &mut Timeline<MiniGame>, sim: &mut SimState, game: &mut MiniGame, input: &mut Input, audio: &mut Audio| {
        tl.tick_cpu(sim, game, input, audio, |s, g, _, _| g.x += s.rng.next_u32() as i32 % 7, |_, _, _| {}, |_, _| {});
    };
    for _ in 0..10 {
        tick(&mut tl, &mut sim, &mut game, &mut input, &mut audio);
    }
    let seed_at_10 = sim.rng.state();
    tl.record_input(64);
    for _ in 0..15 {
        tick(&mut tl, &mut sim, &mut game, &mut input, &mut audio);
    }
    let log = tl.input_log().unwrap();
    assert_eq!((log.start_tick(), log.len()), (0, 25), "clips still have the log from tick 0");
    assert!(log.seed().is_some(), "and its seed");

    let taken = tl.stop_recording().unwrap();
    assert_eq!((taken.start_tick(), taken.len()), (10, 15), "the recording starts where it was asked for");
    assert_eq!(taken.seed(), Some(seed_at_10), "with the generator's state at that tick");
    let log = tl.input_log().unwrap();
    assert_eq!((log.start_tick(), log.len()), (0, 25), "stopping leaves the clips' log alone");
}

#[test]
fn pure_cpu_timeline_rewinds_and_scrubs_world_terrain_solids_and_wind_without_gpu() {
    let (mut sim, mut game, mut input, mut audio, mut tl) = new_world();
    sim.world.keep_edits(8192);
    sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|_x, y| {
        (y >= 48).then_some(([90, 80, 70, 255], Material::Rock))
    });
    let platform = sim.world.solids.add_box(IVec2::new(8, 24), UVec2::new(12, 6)).unwrap();
    sim.world.solids.set_velocity(platform, Vec2::new(1.0, 0.0));
    tl.keep_rewind(60, &mut sim);
    tl.enable_time_controls(60);

    let mut seen = Vec::new();
    for tick in 0..20u64 {
        seen.push((sim.state_hash(), sim.world.solids.get(platform).unwrap().pos, sim.wind));
        tl.tick_cpu(
            &mut sim,
            &mut game,
            &mut input,
            &mut audio,
            |s, g, _, _| {
                g.updates += 1;
                if tick == 10 {
                    s.wind = Vec2::new(1.5, 0.0);
                    s.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(32.0, 52.0), 4.0, |_| {});
                }
                s.world.simulate_materials(s.time.tick, s.wind.x, s.time.bubbles());
                s.world.step_solids(&mut s.actors);
            },
            |_, _, _| {},
            |_, _| {},
        );
    }
    assert!(!sim.world.solid_point(Vec2::new(32.0, 52.0)));
    assert_eq!(sim.wind, Vec2::new(1.5, 0.0));

    // Gameplay rewind back 12 ticks (to tick 9, before the carve and wind change).
    tl.tick_cpu(
        &mut sim,
        &mut game,
        &mut input,
        &mut audio,
        |s, _, _, _| s.time.rewind(12),
        |_, _, _| {},
        |_, _| {},
    );
    assert_eq!(sim.time.tick, 9);
    assert_eq!((sim.state_hash(), sim.world.solids.get(platform).unwrap().pos, sim.wind), seen[9]);
    assert!(sim.world.solid_point(Vec2::new(32.0, 52.0)), "terrain restored by pure-CPU Timeline rewind");

    // Debug scrub to tick 15 restores the carved terrain and wind cleanly without Renderer.
    assert_eq!(tl.scrub_to(15, &mut sim, &mut game), Ok(15));
    assert_eq!((sim.state_hash(), sim.world.solids.get(platform).unwrap().pos, sim.wind), seen[15]);
    assert!(!sim.world.solid_point(Vec2::new(32.0, 52.0)));
}
