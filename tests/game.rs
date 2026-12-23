//! The reference game (examples/game.rs), played by its own scripted run. Later work on the
//! engine must keep the game playable from its title to its end, and able to be turned back.
#![cfg(feature = "lua")]

use voidlith::prelude::*;
use voidlith::audio::{Audio, Bus, MaterialSounds};
use voidlith::engine::tuning::TuneValue;
use voidlith::gfx::Gi;
use voidlith::input::InputLog;
use voidlith::sim::Rewind;
use voidlith::sim::weather::WeatherState;
use voidlith::world::events::MaterialEvent;

#[path = "../examples/game.rs"]
#[allow(dead_code)]
mod game;

thread_local! {
    static ALLOCATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts the allocations of the thread that makes them, for the test that a rewind save
/// allocates nothing.
struct Counting;

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn the_first_room_can_be_played_from_its_start_to_its_exit() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("game_run");
    std::fs::create_dir_all(&dir).unwrap();
    game::run_headless(dir.to_str().unwrap()).unwrap();
    // The run saves a picture at each stage: the first of the title, the last of the end screen.
    assert!(dir.join("game_00_title.png").exists() && dir.join("game_13_the_way_out.png").exists());
}

/// The game is turned back 120 ticks and played again.
///
/// The hero is Lua with its state in `self.vars`; the slimes and the bat also run `run`
/// coroutines, which a snapshot cannot hold (SPEC.md section 14.6). So the check has two
/// halves. Going back gives exactly the state of that tick. And playing on from there is
/// repeatable: two replays from the same snapshot agree at every frame, with every
/// coroutine starting again from the top in both.
#[test]
fn the_room_rewinds_120_ticks_and_replays_to_the_same_state() {
    // The hero digs. The game asks for an undo log in `init`, so the rock can come back.
    let mut h = game::headless().unwrap();
    let mut ring = Rewind::new(600);
    let mut bot = game::Bot::default();

    // Play until the hero is through the first wall of rubble and three more seconds have gone
    // by, saving before every frame and noting the tick, the bot's own state and the hash.
    let mut frames = Vec::new();
    let mut through_at = None;
    while through_at.is_none_or(|t| h.engine.time.tick < t + 180) {
        assert!(frames.len() < 3000, "the hero never got through the rubble");
        h.engine.record(&mut ring);
        frames.push((h.engine.time.tick, bot, h.engine.state_hash()));
        let pos = bot.drive(&mut h).unwrap();
        h.step();
        if pos.x > 300.0 && through_at.is_none() {
            through_at = Some(h.engine.time.tick);
        }
    }
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
    let end = h.engine.time.tick;
    let target = end - 120;
    // The last frame of the target tick: hit-stop holds a tick for several frames.
    let &(_, bot_then, hash_then) = frames.iter().rev().find(|f| f.0 == target).unwrap();
    let dug_then = bot_then.digs;
    assert!(bot.digs > dug_then, "the 120 ticks should include digging: {} swings before, {} after", dug_then, bot.digs);

    // Plays from the target tick to the end and returns the hash after every frame.
    let mut replay = |h: &mut voidlith::headless::HeadlessGame<game::Cave>| {
        assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
        assert_eq!(h.engine.state_hash(), hash_then, "going back gives the state of that tick: actors, vars, rock and all");
        for key in [Key::A, Key::D, Key::Space, Key::J] {
            h.engine.input.set_key(key, false);
        }
        let mut bot = bot_then;
        let mut hashes = Vec::new();
        while h.engine.time.tick < end {
            assert!(hashes.len() < 1000, "the replay never reached tick {end}");
            bot.drive(h).unwrap();
            h.step();
            hashes.push(h.engine.state_hash());
        }
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        (hashes, bot.digs)
    };
    let (first, digs) = replay(&mut h);
    let (second, _) = replay(&mut h);
    assert!(digs > dug_then, "the replay digs too");
    assert_eq!(first.len(), second.len());
    let differs = first.iter().zip(&second).position(|(a, b)| a != b);
    assert_eq!(differs, None, "the two replays part at frame {differs:?} of {}", first.len());
}

/// The game rewinds itself, so it saves a snapshot before every tick (SPEC.md section 15.2).
/// Saving into a snapshot that already holds a moment of play, the game's lists included,
/// allocates nothing: `Cave` writes its own `clone_from`.
#[test]
fn saving_a_snapshot_of_the_game_in_play_allocates_nothing() {
    let mut h = game::headless().unwrap();
    game::start(&mut h).unwrap();
    for _ in 0..60 {
        h.step();
    }
    assert!(!h.engine.game.rooms.is_empty() && !h.engine.game.zappers.is_empty(), "the game holds lists to copy");
    let mut snapshot = h.engine.snapshot();
    h.step();
    let before = ALLOCATIONS.with(|c| c.get());
    h.engine.save(&mut snapshot);
    let game = ALLOCATIONS.with(|c| c.get());
    snapshot.game.clone_from(&h.engine.game);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!((game - before, after - game), (0, 0), "saving the engine, then the game alone, allocated");
}

/// The determinism test of SPEC.md section 19.3: a session is recorded,
/// and a fresh game given only the recorded input does the same again, frame for frame.
#[test]
fn a_recorded_session_replays_to_the_same_state_at_every_frame() {
    // First play: the bot at the keys, from the start to a moment past the exit.
    let mut h = game::headless().unwrap();
    h.engine.record_input(4096);
    let mut bot = game::Bot::default();
    let mut hashes = Vec::new();
    let mut after_the_exit = 0;
    while after_the_exit < 30 {
        assert!(hashes.len() < 5400, "the hero never reached the exit");
        // At frame 300 the pause screen opens; 20 frames later it is
        // closed, and the bot goes on when the world does. The held world is replayed too.
        let frame = hashes.len();
        if (300..340).contains(&frame) {
            for key in [Key::A, Key::D, Key::J, Key::K, Key::Space] {
                h.engine.input.set_key(key, false);
            }
            h.engine.input.set_key(Key::Escape, frame == 300);
            h.engine.input.set_key(Key::Enter, frame == 320);
        } else {
            bot.drive(&mut h).unwrap();
        }
        h.step();
        if frame == 310 {
            assert!(h.engine.game.pause.is_some() && h.engine.time.world_paused(), "the session pauses");
        }
        hashes.push(game::state_hash(&h));
        after_the_exit += h.engine.game.won_at.is_some() as u32;
    }
    let (won_at, end_tick) = (h.engine.game.won_at, h.engine.time.tick);
    let log = h.engine.stop_recording().unwrap();
    // One frame of input per tick. Frames frozen by hit-stop take no input and are not in the log.
    assert_eq!((log.start_tick(), log.end_tick()), (0, end_tick));
    assert!(hashes.len() as u64 > end_tick, "the session should include hit-stop: {} frames, {end_tick} ticks", hashes.len());

    // The log goes through a file, as a saved session would.
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("game_session.rein");
    log.save(&path).unwrap();
    let log = InputLog::load(&path).unwrap();

    // Second play: a fresh game with nobody at the keys.
    let mut replay = game::headless().unwrap();
    replay.engine.play_input(log);
    for (frame, expected) in hashes.iter().enumerate() {
        assert!(replay.engine.playing_input(), "the log ran out at frame {frame}");
        replay.step();
        assert_eq!(game::state_hash(&replay), *expected, "the replay parts from the session at frame {frame} of {}", hashes.len());
    }
    assert_eq!((replay.engine.game.won_at, replay.engine.time.tick), (won_at, end_tick));
    assert!(!replay.engine.playing_input(), "the log is used up");

    // It was the input that did it: a game left alone is somewhere else after a second.
    let mut idle = game::headless().unwrap();
    for _ in 0..60 {
        idle.step();
    }
    assert_ne!(game::state_hash(&idle), hashes[59]);
}

/// The time controls scrub back through play, and the
/// recorded input is played again through a hero script that was changed meanwhile.
#[test]
fn the_room_is_scrubbed_back_and_replayed_with_a_changed_hero() {
    let shots = std::env::var("VOIDLITH_SHOTS").is_ok().then_some("target/shots/15");
    let save = |h: &voidlith::headless::HeadlessGame<game::Cave>, name: &str| {
        if let Some(dir) = shots {
            std::fs::create_dir_all(dir).unwrap();
            h.save_output(format!("{dir}/{name}.png")).unwrap();
        }
    };
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.enable_time_controls(game::HISTORY_TICKS);
    let mut bot = game::Bot::default();
    let hero = game::start(&mut h).unwrap();
    let hero_x = |h: &voidlith::headless::HeadlessGame<game::Cave>| h.engine.actors.get(hero).unwrap().pos.x;

    // Play until the hero has dug through the first wall and a second more.
    let mut seen = std::collections::HashMap::new();
    let mut through_at = None;
    while through_at.is_none_or(|t| h.engine.time.tick < t + 60) {
        assert!(h.engine.time.tick < 3000, "the hero never got through the rubble");
        seen.insert(h.engine.time.tick, (hero_x(&h), game::state_hash(&h)));
        let pos = bot.drive(&mut h).unwrap();
        h.step();
        if pos.x > 300.0 && through_at.is_none() {
            through_at = Some(h.engine.time.tick);
        }
    }
    let (end, end_x, end_hash) = (h.engine.time.tick, hero_x(&h), game::state_hash(&h));
    for key in [Key::A, Key::D, Key::Space, Key::J] {
        h.engine.input.set_key(key, false);
    }

    // Paused, then scrubbed back three seconds: the hero is before the wall again, and the wall is whole.
    h.engine.pause();
    h.step();
    save(&h, "game_1_paused");
    let target = end - 180;
    assert_eq!(h.engine.scrub_to(target), Ok(target));
    h.step();
    save(&h, "game_2_scrubbed_back");
    assert_eq!((h.engine.time.tick, hero_x(&h), game::state_hash(&h)), (target, seen[&target].0, seen[&target].1));
    assert!(hero_x(&h) < end_x - 20.0, "three seconds earlier the hero was well to the left: {} and {end_x}", hero_x(&h));

    // Forward to the present again: the wall is dug as it was. Then back once more.
    assert_eq!(h.engine.scrub_to(end), Ok(end));
    assert_eq!((hero_x(&h), game::state_hash(&h)), (end_x, end_hash));
    assert_eq!(h.engine.scrub_to(target), Ok(target));
    assert_eq!(game::state_hash(&h), seen[&target].1);

    // The hero's script is changed: it walks at half the speed. Then the same input again.
    let source = std::fs::read_to_string("assets/scripts/hero.luau").unwrap();
    let slower = source.replace("move * speed", "move * 0.65");
    assert_ne!(source, slower);
    h.engine.scripts.load_source("hero", &slower).unwrap();
    assert_eq!(h.engine.replay_recorded(), Ok(end));
    h.engine.set_debug_speed(0.5);
    for _ in 0..60 {
        h.step();
    }
    save(&h, "game_3_replaying_slowly");
    h.engine.set_debug_speed(1.0);
    while !h.engine.timeline.controls.paused {
        h.step();
    }
    save(&h, "game_4_replay_ended");
    // The same keys moved a slower hero less far. It is the changed script's state, reached
    // from the old moment: nothing was restarted.
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
    assert_eq!(h.engine.time.tick, end);
    let (was, now) = (end_x - seen[&target].0, hero_x(&h) - seen[&target].0);
    assert!(now < was * 0.8, "the slower hero should have got less far: {now} against {was}");
    // The history is the new timeline: one second back, the slow hero, not the fast one.
    assert_eq!(h.engine.scrub_by(-60), Ok(end - 60));
    assert!(hero_x(&h) < seen[&(end - 60)].0);
}

/// How loud a frame is: the largest sample in the 800 frames of sound a game frame lasts.
fn listen(output: &mut voidlith::audio::AudioOutput) -> f32 {
    let mut out = [0.0f32; 1600];
    output.render(&mut out);
    out.iter().fold(0.0, |loudest, s| s.abs().max(loudest))
}

/// The game has sound effects. No sound device is opened: the game's
/// sound goes to an output that this test renders, one frame's worth after every frame.
/// The music bus is turned off, and the materials' sounds, to hear the effects
/// alone.
#[test]
fn the_room_makes_a_sound_when_the_hero_jumps_digs_and_reaches_the_door() {
    // Left alone, the room is silent: nothing plays until something happens.
    let mut idle = game::headless().unwrap();
    let mut output = idle.engine.audio.connect_offline(48_000);
    idle.engine.audio.set_bus_volume(Bus::Music, 0.0);
    idle.engine.audio.materials = MaterialSounds::default();
    for _ in 0..120 {
        idle.step();
        assert_eq!(listen(&mut output), 0.0);
    }

    let mut h = game::headless().unwrap();
    let mut output = h.engine.audio.connect_offline(48_000);
    h.engine.audio.set_bus_volume(Bus::Music, 0.0);
    h.engine.audio.materials = MaterialSounds::default();
    let mut bot = game::Bot::default();
    // The frame of the first sound, and of the first key that should make one.
    let (mut first_sound, mut first_action, mut loud_frames, mut after_door) = (None, None, 0, 0.0f32);
    let mut frame = 0;
    while h.engine.game.won_at.is_none_or(|won| h.engine.time.tick < won + 30) {
        assert!(frame < 5400, "the hero never reached the exit");
        // There is no hero at the title, and none once it has gone through the last door.
        let hero = |h: &voidlith::headless::HeadlessGame<game::Cave>| h.engine.game.player.and_then(|id| h.engine.actors.get(id)).copied();
        let on_ground = hero(&h).is_some_and(|hero| hero.on_ground);
        bot.drive(&mut h).unwrap();
        h.step();
        // What should have made a sound in this tick: a jump from the ground, a swing of
        // the pick (the bot only swings at rubble or an enemy), or the hero being hurt.
        let keys = h.engine.input.frame();
        let hurt = hero(&h).is_some_and(|hero| hero.flash > 0.9);
        if first_action.is_none() && ((keys.key_pressed(Key::Space) && on_ground) || keys.key_pressed(Key::J) || hurt) {
            first_action = Some(frame);
        }
        let loud = listen(&mut output);
        if loud > 0.01 {
            loud_frames += 1;
            first_sound.get_or_insert(frame);
        }
        if h.engine.game.won_at.is_some() {
            after_door = after_door.max(loud);
        }
        frame += 1;
    }
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
    let (first_sound, first_action) = (first_sound.expect("no sound at all"), first_action.expect("the bot never acted"));
    assert_eq!(first_sound, first_action, "the first sound should come in the frame of the first jump, swing or hurt");
    assert!(loud_frames > 60, "jumps, digs and hits should be heard throughout: {loud_frames} loud frames");
    assert!(after_door > 0.1, "the door chimes: {after_door}");
    assert_eq!(h.engine.audio.dropped_commands(), 0);
}

/// The game has music. It starts in `init`, so the test connects the
/// sound before the game is made. The effects bus is turned off, to hear the music alone,
/// and the materials' sounds, which would hold voices on it.
#[test]
fn the_room_has_music_that_loops_and_gives_way_to_another_tune_at_the_door() {
    let listening = || {
        let (mut audio, output) = Audio::offline(48_000);
        audio.set_bus_volume(Bus::Effects, 0.0);
        let mut h = game::headless_with(audio).unwrap();
        h.engine.audio.materials = MaterialSounds::default();
        (h, output)
    };

    // Left alone for eleven seconds: a bar of introduction (72 frames), then four bars
    // (288 frames) that come round again.
    let (mut idle, mut output) = listening();
    let mut silent = game::headless().unwrap();
    // Of each frame, how loud it is and the sum of its samples, which tells notes apart.
    let (mut loud, mut sums) = (Vec::new(), Vec::new());
    for _ in 0..648 {
        idle.step();
        silent.step();
        let mut out = [0.0f32; 1600];
        output.render(&mut out);
        loud.push(out.iter().fold(0.0, |loudest: f32, s| s.abs().max(loudest)));
        sums.push(out.iter().sum::<f32>());
    }
    // A note every 18 frames, from the first frame on, with no gap where the tune goes round.
    assert!(loud.chunks(18).all(|note| note.iter().any(|&l| l > 0.05)), "the music stopped");
    // The second time round is the first time round again, frame for frame.
    for (n, (first, second)) in sums[72..360].iter().zip(&sums[360..648]).enumerate() {
        assert!((first - second).abs() < 1e-3, "frame {n} of the loop: {first} and then {second}");
    }
    // The introduction is not part of what repeats: the bar before the second round is another.
    assert!(sums[..72].iter().zip(&sums[288..360]).any(|(a, b)| (a - b).abs() > 0.1));
    // Two sounds are playing: the tune, and the door's hum, which is among the effects.
    assert_eq!(output.mixer().active(), 2);
    // Music changes nothing in the game: the same state as a game nobody listens to.
    assert_eq!(game::state_hash(&idle), game::state_hash(&silent));

    // Played to the door: there the cave's tune fades out as the other fades in.
    let (mut h, mut output) = listening();
    let mut bot = game::Bot::default();
    let mut frame = 0;
    while h.engine.game.won_at.is_none() {
        assert!(frame < 5400, "the hero never reached the exit");
        bot.drive(&mut h).unwrap();
        h.step();
        listen(&mut output);
        frame += 1;
    }
    // Half a second on, in the middle of the cross-fade, both tunes are sounding.
    let mut after = Vec::new();
    for _ in 0..150 {
        h.step();
        after.push((listen(&mut output), output.mixer().active()));
    }
    assert!(after[30].1 >= 3, "{} voices half a second after the door", after[30].1);
    // Two and a half seconds on, only the new tune is left beside the hum, and it is playing.
    assert_eq!(after[149].1, 2);
    assert!(after.chunks(18).all(|note| note.iter().any(|&(l, _)| l > 0.03)), "a gap in the music at the door");
}

/// The door hums, and the hum has a place. Heard from the hero, it is
/// silent from the far end of the room, dull and quiet from behind the rubble before the
/// door, and clear from beside the door.
#[test]
fn the_door_hums_louder_from_near_and_duller_from_behind_the_rubble() {
    let (mut audio, mut output) = Audio::offline(48_000);
    audio.set_bus_volume(Bus::Music, 0.0);
    let mut h = game::headless_with(audio).unwrap();
    // The materials' sounds are turned off: the pool in the room laps now and then.
    h.engine.audio.materials = MaterialSounds::default();
    // At the title the cave is heard from where the hero will stand: the door is far off.
    for _ in 0..30 {
        h.step();
        assert_eq!(listen(&mut output), 0.0);
    }
    let hero = game::start(&mut h).unwrap();
    // The enemies go, so that nothing but the hum makes a sound while the hero stands still.
    let enemy = h.engine.actors.tag("enemy");
    let enemies: Vec<ActorId> = h.engine.actors.iter().filter(|(_, a)| a.tags & enemy != 0).map(|(id, _)| id).collect();
    for id in enemies {
        h.engine.actors.despawn(id);
    }
    // The game hears them go, with a pop: that is let die away first.
    for _ in 0..120 {
        h.step();
        listen(&mut output);
    }
    // What is heard with the hero standing at a place: how loud, and how much of it is
    // high notes. The hero is given a second to land and the sound to settle.
    let mut heard_from = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, place: Option<Vec2>| {
        if let (Some(place), Some(actor)) = (place, h.engine.actors.get_mut(hero)) {
            (actor.pos, actor.vel) = (place, Vec2::ZERO);
        }
        let mut sound = Vec::new();
        for frame in 0..90 {
            h.step();
            let mut out = [0.0f32; 1600];
            output.render(&mut out);
            if frame >= 60 {
                sound.extend(out.iter().step_by(2).zip(out.iter().skip(1).step_by(2)).map(|(l, r)| l + r));
            }
        }
        let size = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt();
        let steps: Vec<f32> = sound.windows(2).map(|w| w[1] - w[0]).collect();
        let at = h.engine.actors.get(hero).unwrap();
        let door = (h.engine.game.exit.0 + h.engine.game.exit.1) * 0.5;
        (size(&sound), size(&steps) / size(&sound).max(1e-9), h.engine.world.solid_between(door, (at.bounds().0 + at.bounds().1) * 0.5))
    };
    // From where the room begins, more than 420 pixels away: nothing.
    let far = heard_from(&mut h, None);
    assert_eq!(far.0, 0.0);
    // On the ledge before the door, with the rubble between: quiet and dull.
    let behind = heard_from(&mut h, Some(Vec2::new(490.0, 80.0)));
    // On the same ledge past the rubble, beside the door: loud and clear.
    let near = heard_from(&mut h, Some(Vec2::new(530.0, 80.0)));
    assert!(behind.2 >= 16.0 && near.2 == 0.0, "{} pixels of rubble behind, {} near", behind.2, near.2);
    assert!(behind.0 > 0.0 && behind.0 < 0.5 * near.0, "{behind:?} behind the rubble, {near:?} beside the door");
    assert!(behind.1 < 0.7 * near.1, "{behind:?} behind the rubble, {near:?} beside the door");
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
}

/// The cave rings. The game switches on the reverb that follows the
/// size of the space around the hero; the same sound lasts longer with it than without.
#[test]
fn a_sound_in_the_cave_rings_on_after_it_has_ended() {
    // How many frames a jump's sound is heard for, where the hero starts.
    let heard_for = |reverb: bool| {
        let mut h = game::headless().unwrap();
        let mut output = h.engine.audio.connect_offline(48_000);
        h.engine.audio.set_bus_volume(Bus::Music, 0.0);
        h.engine.audio.materials = MaterialSounds::default();
        h.engine.audio.hearing.reverb = reverb;
        // Leaving the title makes no sound either.
        game::start(&mut h).unwrap();
        for _ in 0..30 {
            h.step();
            assert_eq!(listen(&mut output), 0.0);
        }
        let jump = h.engine.audio.sound("jump").cloned().unwrap();
        h.engine.audio.play(&jump);
        let mut frames = 0;
        for _ in 0..120 {
            h.step();
            frames += usize::from(listen(&mut output) > 2e-4);
        }
        (frames, output.mixer().reverb_running())
    };
    let (dry, ringing) = (heard_for(false), heard_for(true));
    // The jump is an eighth of a second long: eight frames. In the cave it is heard for
    // at least a quarter of a second more.
    assert!(dry.0 <= 9 && !dry.1, "{dry:?}");
    assert!(ringing.0 >= dry.0 + 15, "{} frames in the cave, {} without the reverb", ringing.0, dry.0);
}

/// The room has a material in it, and the scripted run meets it.
#[test]
fn the_run_goes_through_the_pool_in_the_pit_and_reaches_the_exit() {
    let mut h = game::headless().unwrap();
    // How many pixels of water the first room holds, and how many of them are in the pit:
    // three tiles wide and two deep, on the bedrock that lies under the room's floor.
    let water = |h: &voidlith::headless::HeadlessGame<game::Cave>| {
        let t = h.engine.world.terrain.as_ref().unwrap();
        let all = (0..208).flat_map(|y| (0..576).map(move |x| (x, y))).filter(|&(x, y)| t.liquid_at(x, y)).count();
        let pit = (152..168).flat_map(|y| (112..136).map(move |x| (x, y))).filter(|&(x, y)| t.liquid_at(x, y)).count();
        (all, pit)
    };
    assert_eq!(water(&h), (384, 384));

    let (mut bot, mut wet_ticks) = (game::Bot::default(), 0);
    for _ in 0..5400 {
        bot.drive(&mut h).unwrap();
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        wet_ticks += h.engine.game.wet as u32;
        if h.engine.game.won_at.is_some() {
            break;
        }
    }
    // The hero fell into the pool, was in the water for a while, and still got to the door.
    let game = &h.engine.game;
    assert!(game.won_at.is_some() && game.splashes >= 1 && wet_ticks >= 3, "{} splashes, {wet_ticks} ticks in the water", game.splashes);
    // The pool is still full: nothing an actor does moves it, and it does not leak
    // through the floor, which is tiles to the eye and bedrock to the water. The rain
    // over the open part of the room added water, within its budget.
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (all, pit) = water(&h);
    assert!(pit == 384 && all > 384 && all - 384 <= game::RAIN_CELLS as usize, "{all} pixels of water, {pit} in the pit");
    // The pick dug the rubble and not the floor under it: where the first wall stood the
    // air is open, and the bedrock just below it is whole.
    assert_eq!((t.material_at(290, 140), t.material_at(290, 145), t.material_at(290, 144 + 9)), (None, Some(Material::Bedrock), Some(Material::Bedrock)));
    assert!(bot.digs > 0);
}

/// A door leads from the first room to the second, which is dark, lit by
/// what glows in it, and has a wooden bridge that catches fire behind the hero. With sound,
/// the fire is heard.
#[test]
fn the_first_door_leads_to_a_second_room_whose_bridge_burns_behind_the_hero() {
    let (mut h, mut output) = {
        let (audio, output) = Audio::offline(48_000);
        (game::headless_with(audio).unwrap(), output)
    };
    let mut heard_the_fire = false;
    let rooms = h.engine.game.rooms.clone();
    assert_eq!(rooms.len(), 4);
    // The rooms lie side by side in one world, apart. The first and the hillside are open to
    // the sky; the others are deep. The hillside is the biggest.
    assert!(rooms.windows(2).all(|pair| pair[1].min.x >= pair[0].max.x + 32.0));
    assert!(!rooms[0].deep && rooms[1].deep && !rooms[2].deep && rooms[3].deep);
    let width = |room: &game::Room| room.max.x - room.min.x;
    assert!(rooms.iter().all(|room| width(room) <= width(&rooms[2])), "the hillside is the widest room");
    let hero = game::start(&mut h).unwrap();
    // What the bridge is made of now: pixels of wood, of fire, and of anything else.
    let bridge = |h: &voidlith::headless::HeadlessGame<game::Cave>| {
        let t = h.engine.world.terrain.as_ref().unwrap();
        let (x0, y0) = (rooms[1].min.x as i32 + 12 * 8, 18 * 8);
        let made_of = |m: Material| (y0..y0 + 8).flat_map(|y| (x0..x0 + 14 * 8).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count();
        (made_of(Material::Wood), made_of(Material::Fire))
    };
    assert_eq!(bridge(&h), (14 * 8 * 8, 0), "the bridge is whole, and nothing burns before the hero comes");

    let mut bot = game::Bot::default();
    let (mut came_in, mut wet_in_the_second, mut burning_while_crossing) = (None, 0, false);
    for _ in 0..5400 {
        let room = h.engine.game.room;
        bot.drive(&mut h).unwrap();
        h.step();
        listen(&mut output);
        let fire = h.engine.audio.materials.get(MaterialEvent::Burning).is_some() && h.engine.world.terrain.as_ref().unwrap().events().total(MaterialEvent::Burning) > 0;
        heard_the_fire |= h.engine.game.room == 1 && bridge(&h).1 > 0 && fire && h.engine.audio.material_voices() > 0;
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        let (game, pos) = (&h.engine.game, h.engine.actors.get(hero).unwrap().pos);
        // The rooms open to the sky are lit by their lamps; the deep ones by what glows in them.
        assert_eq!(h.engine.renderer.settings.gi != Gi::Off, rooms[game.room].deep);
        if game.room == 1 && room == 0 {
            // Through the first door: the hero stands where the second room begins, the
            // way out is now the second room's, and the game is not won.
            came_in = Some(h.engine.time.tick);
            assert!((pos - rooms[1].start).length() < 4.0 && game.exit == rooms[1].exit && game.won_at.is_none(), "the hero is at {pos}");
            assert_eq!(bridge(&h), (14 * 8 * 8, 0));
        }
        if game.room == 1 {
            // Wet in the pit under the bridge, that is; the live water further on is meant
            // to be waded through.
            wet_in_the_second += (game.wet && pos.x < rooms[1].min.x + 26.0 * 8.0) as u32;
            let on_the_bridge = pos.x > rooms[1].min.x + 12.0 * 8.0 + 40.0 && pos.x < rooms[1].min.x + 26.0 * 8.0;
            burning_while_crossing |= on_the_bridge && bridge(&h).1 > 0;
        }
        // The second door leads on to the third room, the hillside.
        if game.room == 2 {
            break;
        }
    }
    let game = &h.engine.game;
    assert!(came_in.is_some() && game.room == 2 && game.won_at.is_none(), "the second door leads on");
    // The bridge caught fire behind the hero, who crossed it dry: the fire did not catch up.
    assert!(burning_while_crossing && wet_in_the_second == 0, "burning while crossing {burning_while_crossing}, wet in the pit {wet_in_the_second}");
    assert!(heard_the_fire, "the burning bridge is heard");
    // The plug of rubble was dug through, crystal and all. A crystal that was not in the
    // way is still there: rock that glows.
    let t = h.engine.world.terrain.as_ref().unwrap();
    let plug = (rooms[1].min.x as i32 + 41 * 8 + 4, 16 * 8 + 4);
    let crystal = (rooms[1].min.x as i32 + 58 * 8 + 4, 10 * 8 + 4);
    // The tunnel is at whatever height the hero dug it, at least as tall as the hero.
    let open = (13 * 8..18 * 8).filter(|&y| t.material_at(plug.0, y).is_none()).count();
    assert!(open >= 11, "a tunnel through the plug: {open} pixels open in its middle column");
    assert_eq!((t.material_at(crystal.0, crystal.1), t.pixel(crystal.0, crystal.1).unwrap()[3]), (Some(Material::Rock), 110));

    // Out of health, the hero's script puts it back where the game began. That is another
    // room, so the game starts the room the hero was in again instead.
    h.engine.actors.get_mut(hero).unwrap().pos = rooms[0].start;
    h.step();
    assert!((h.engine.actors.get(hero).unwrap().pos - rooms[2].start).length() < 4.0 && h.engine.game.room == 2);

    // Left alone, the whole bridge burns away, and the water under it is as it was.
    for _ in 0..3000 {
        h.engine.tick();
        if bridge(&h) == (0, 0) {
            break;
        }
    }
    assert_eq!(bridge(&h), (0, 0));
    let t = h.engine.world.terrain.as_ref().unwrap();
    let ditch = (rooms[1].min.x as i32 + 12 * 8, 20 * 8);
    assert_eq!((ditch.1..ditch.1 + 8).flat_map(|y| (ditch.0..ditch.0 + 14 * 8).map(move |x| (x, y))).filter(|&(x, y)| t.liquid_at(x, y)).count(), 14 * 8 * 8);
}

/// Every moment the time controls keep comes back exactly as it was, also across the door
/// between two rooms and while effects on real time are running.
#[test]
fn every_tick_of_the_history_comes_back_exactly_across_a_door() {
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.enable_time_controls(game::HISTORY_TICKS);
    let mut bot = game::Bot::default();
    let mut seen = std::collections::HashMap::new();
    let mut came_in = None;
    // Play until the hero has been in the second room for two seconds.
    while came_in.is_none_or(|tick| h.engine.time.tick < tick + 120) {
        assert!(h.engine.time.tick < 3000, "the hero never got to the second room");
        seen.insert(h.engine.time.tick, game::state_hash(&h));
        bot.drive(&mut h).unwrap();
        h.step();
        if h.engine.game.room == 1 && came_in.is_none() {
            came_in = Some(h.engine.time.tick);
        }
    }
    for key in [Key::A, Key::D, Key::Space, Key::J] {
        h.engine.input.set_key(key, false);
    }
    h.engine.pause();
    h.step();
    let (end, came_in) = (h.engine.time.tick, came_in.unwrap());
    let (oldest, _) = h.engine.history_range().unwrap();
    assert!(oldest < came_in - 60, "the history reaches back before the door: {oldest} and {came_in}");
    let mut wrong = Vec::new();
    for tick in (oldest + 1..end).rev() {
        assert_eq!(h.engine.scrub_to(tick), Ok(tick));
        if game::state_hash(&h) != seen[&tick] {
            wrong.push(tick);
        }
        assert_eq!(h.engine.game.room, (tick >= came_in) as usize, "tick {tick}");
    }
    assert!(wrong.is_empty(), "these ticks did not come back as they were: {wrong:?}");
}

/// The last room is the warden's. Its pattern is a coroutine: asleep
/// until the hero is near, then three leaps that end in a slam, then out of breath, and
/// round again. Its door is shut until the pick has broken it.
#[test]
fn the_warden_leaps_slams_and_tires_and_its_door_opens_when_it_is_broken() {
    let mut h = game::headless().unwrap();
    let rooms = h.engine.game.rooms.clone();
    let hero = game::start(&mut h).unwrap();
    let boss_tag = h.engine.actors.tag("boss");
    let warden = |h: &voidlith::headless::HeadlessGame<game::Cave>| h.engine.actors.iter().find(|(_, a)| a.tags & boss_tag != 0).map(|(_, a)| *a);
    let asleep_at = warden(&h).unwrap().pos;
    let hall = rooms.len() - 1;
    assert!(asleep_at.x > rooms[hall].min.x && asleep_at.x < rooms[hall].max.x, "the warden is in the last room");

    // The bot plays to the last room. All that time the warden has not stirred, and no
    // door has been shut.
    let mut bot = game::Bot::default();
    while h.engine.game.room < hall {
        assert!(h.engine.time.tick < game::PLAY_TICKS, "the hero never got to the last room");
        bot.drive(&mut h).unwrap();
        h.step();
        assert!(!h.engine.game.shut || h.engine.game.room == hall);
    }
    for key in [Key::A, Key::D, Key::Space, Key::J] {
        h.engine.input.set_key(key, false);
    }
    h.step();
    assert!(h.engine.game.shut && warden(&h).unwrap().pos == asleep_at);

    // The hero stands still within the warden's sight, and the warden wakes. What it does,
    // tick by tick: is it in the air, and how many effects are running.
    h.engine.actors.get_mut(hero).unwrap().pos = asleep_at - Vec2::new(120.0, 0.0);
    let mut seen = Vec::new();
    for _ in 0..460 {
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        seen.push((!warden(&h).unwrap().on_ground, h.engine.fx.active()));
    }
    // Every leap: the tick it left the ground and the tick it came down.
    let leaps: Vec<(usize, usize)> = (1..seen.len())
        .filter(|&t| seen[t].0 && !seen[t - 1].0)
        .map(|up| (up, (up..seen.len()).find(|&t| !seen[t].0).unwrap_or(seen.len() - 1)))
        .collect();
    assert!(leaps.len() >= 4, "three leaps, a rest, and at least one more: {leaps:?}");
    // It gathers itself for 26 ticks before the first leap, and each leap ends in a slam:
    // more effects are running just after it lands than just before.
    assert!(leaps[0].0 >= 26, "{leaps:?}");
    for &(_, down) in &leaps[..3] {
        assert!(seen[(down + 2).min(seen.len() - 1)].1 > seen[down - 1].1, "a slam at tick {down}: {:?}", &seen[down - 1..down + 3]);
    }
    // The leaps of a round follow one another within a second. After the third it is out
    // of breath: more than 100 ticks on the ground before the fourth.
    assert!(leaps[1].0 - leaps[0].1 < 60 && leaps[2].0 - leaps[1].1 < 60, "{leaps:?}");
    assert!(leaps[3].0 - leaps[2].1 > 100, "{leaps:?}");

    // Every leap of a stretch of ticks, from whether it was in the air at each, and the rounds
    // they make: a gap of more than 50 ticks on the ground between two leaps is a rest.
    let rounds = |in_air: &[bool]| {
        let leaps: Vec<(usize, usize)> = (1..in_air.len())
            .filter(|&t| in_air[t] && !in_air[t - 1])
            .map(|up| (up, (up..in_air.len()).find(|&t| !in_air[t]).unwrap_or(in_air.len() - 1)))
            .collect();
        let mut rounds = vec![vec![leaps[0]]];
        for pair in leaps.windows(2) {
            if pair[1].0 - pair[0].1 > 50 {
                rounds.push(Vec::new());
            }
            rounds.last_mut().unwrap().push(pair[1]);
        }
        rounds
    };
    let calm = rounds(&seen.iter().map(|s| s.0).collect::<Vec<_>>());
    assert_eq!(calm[0].len(), 3, "three leaps a round while calm: {calm:?}");

    // The sword takes two of its twenty health a blow. At half health it is enraged, and its
    // light turns to an ember's. Strike it from close by, facing it, until then.
    let ember = Color::hex(0xf07b23);
    let mut blows = 0;
    while warden(&h).unwrap().light_color != ember {
        assert!(blows < 60, "ten sword blows did not enrage the warden");
        let at = warden(&h).unwrap().pos;
        let hero_actor = h.engine.actors.get_mut(hero).unwrap();
        (hero_actor.pos, hero_actor.prev, hero_actor.vel, hero_actor.flip) = (at - Vec2::new(14.0, 0.0), at - Vec2::new(14.0, 0.0), Vec2::ZERO, false);
        h.engine.input.set_key(Key::K, true);
        h.step();
        h.engine.input.set_key(Key::K, false);
        for _ in 0..20 {
            h.step();
        }
        blows += 1;
    }
    assert!((5..=12).contains(&blows), "{blows} swings of the sword to take half its health");
    // Enraged, it leaps four times a round, gathers itself in less time, and rests for less.
    h.engine.actors.get_mut(hero).unwrap().pos = warden(&h).unwrap().pos - Vec2::new(120.0, 0.0);
    let mut in_air = Vec::new();
    for _ in 0..700 {
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        in_air.push(!warden(&h).unwrap().on_ground);
    }
    let enraged = rounds(&in_air);
    // The first stretch may be the end of a round already begun; the whole rounds after it are four leaps.
    let whole = &enraged[1..enraged.len() - 1];
    assert!(!whole.is_empty() && whole.iter().all(|round| round.len() == 4), "four leaps a round when enraged: {enraged:?}");
    let gather = |round: &[(usize, usize)]| round.windows(2).map(|pair| pair[1].0 - pair[0].1).max().unwrap();
    let rest = |rounds: &[Vec<(usize, usize)>]| rounds.windows(2).map(|pair| pair[1][0].0 - pair[0].last().unwrap().1).min().unwrap();
    assert!(gather(&whole[0]) < gather(&calm[0]), "it gathers itself faster: {enraged:?} against {calm:?}");
    assert!(rest(&enraged) < leaps[3].0 - leaps[2].1, "it rests for less: {enraged:?} against {leaps:?}");

    // The door is shut: standing in it does nothing.
    let door = Vec2::new((rooms[hall].exit.0.x + rooms[hall].exit.1.x) * 0.5, rooms[hall].exit.1.y);
    h.engine.actors.get_mut(hero).unwrap().pos = door;
    for _ in 0..3 {
        h.step();
    }
    assert!(h.engine.game.won_at.is_none() && h.engine.game.room == hall);

    // The bot fights it, with the sword. Broken, the warden is gone and the door is open.
    let mut fight = 0;
    while h.engine.game.shut {
        assert!(fight < 3600, "the warden was not broken in a minute");
        bot.drive(&mut h).unwrap();
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        fight += 1;
    }
    assert!(warden(&h).is_none() && h.engine.game.won_at.is_none());
    // And the open door is the way out.
    while h.engine.game.won_at.is_none() {
        assert!(fight < 5400, "the hero did not leave the last room");
        bot.drive(&mut h).unwrap();
        h.step();
        fight += 1;
    }
    assert_eq!(h.engine.game.room, hall);
}

/// How many pixels of the world's terrain are rock, wood, bedrock and water.
fn census(h: &voidlith::headless::HeadlessGame<game::Cave>) -> [usize; 4] {
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (w, h) = t.size();
    let mut found = [0; 4];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            match t.material_at(x, y) {
                Some(Material::Rock) => found[0] += 1,
                Some(Material::Wood) => found[1] += 1,
                Some(Material::Bedrock) => found[2] += 1,
                Some(Material::Water) => found[3] += 1,
                _ => {}
            }
        }
    }
    found
}

/// The game starts at a title. Nobody is in the cave until the jump key
/// is pressed, however long that takes, and the press itself does not make the hero jump.
#[test]
fn the_game_waits_at_its_title_until_the_jump_key_is_pressed() {
    let mut h = game::headless().unwrap();
    let start = h.engine.game.rooms[0].start;
    let at_the_title = |h: &voidlith::headless::HeadlessGame<game::Cave>| {
        let game = &h.engine.game;
        game.phase == game::Phase::Title && game.player.is_none() && h.engine.actors.is_empty() && game.won_at.is_none()
    };
    assert!(at_the_title(&h));
    // Five seconds with nobody at the keys, then the keys that are not the one asked for.
    for frame in 0..360 {
        h.engine.input.set_key(Key::D, frame >= 300);
        h.engine.input.set_key(Key::J, frame >= 330 && frame % 2 == 0);
        h.step();
        assert!(at_the_title(&h), "frame {frame}");
    }
    for key in [Key::D, Key::J] {
        h.engine.input.set_key(key, false);
    }

    // The press: the title fades out, and play begins when the picture is dark, with the
    // hero where the first room begins and everybody else in their places.
    let pressed_at = h.engine.time.tick;
    let hero = game::start(&mut h).unwrap();
    let game = &h.engine.game;
    assert_eq!((game.phase, game.started_at, game.room), (game::Phase::Play, pressed_at + game::FADE_TICKS as u64, 0));
    assert!(h.engine.fx.transition_amount() > 0.9, "it begins while the fade covers the picture");
    let (enemy, boss) = (h.engine.actors.tag("enemy"), h.engine.actors.tag("boss"));
    let count = |h: &voidlith::headless::HeadlessGame<game::Cave>, tag: u32| h.engine.actors.iter().filter(|(_, a)| a.tags & tag != 0).count();
    assert!(count(&h, enemy) >= 6 && count(&h, boss) == 1, "{} enemies, {} of them bosses", count(&h, enemy), count(&h, boss));
    // The press was for the title, not for the hero: it does not leave the ground.
    for _ in 0..30 {
        h.step();
        let at = h.engine.actors.get(hero).unwrap();
        assert!((at.pos - start).length() < 2.0 && at.vel.y >= 0.0, "the hero is at {}, moving {}", at.pos, at.vel);
    }
    assert!(h.engine.actors.get(hero).unwrap().on_ground);
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
}

/// The game ends at an end screen, and can be played again. The hero
/// goes through the last door and is gone. A press, not at once but a second later, makes
/// the world as it was at the start and begins play in the first room, and the game can be
/// played to its end a second time.
#[test]
fn the_end_screen_starts_the_game_again_in_a_world_made_new() {
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    h.engine.enable_time_controls(game::HISTORY_TICKS);
    let rooms = h.engine.game.rooms.clone();
    let whole = census(&h);
    let boss = h.engine.actors.tag("boss");
    let lives = |h: &voidlith::headless::HeadlessGame<game::Cave>| (h.engine.actors.len(), h.engine.actors.iter().filter(|(_, a)| a.tags & boss != 0).count());

    // From the title to the end, noting who was there when play began.
    let play = |h: &mut voidlith::headless::HeadlessGame<game::Cave>| {
        let (mut bot, mut cast) = (game::Bot::default(), None);
        for _ in 0..5400 {
            bot.drive(h).unwrap();
            h.step();
            assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
            if h.engine.game.phase == game::Phase::Play && cast.is_none() {
                cast = Some(lives(h));
            }
            if h.engine.game.phase == game::Phase::End {
                break;
            }
        }
        (cast.expect("play never began"), bot.digs)
    };
    let (cast, digs) = play(&mut h);
    let game = &h.engine.game;
    let won = game.won_at.expect("the hero did not reach the end");
    assert!(game.phase == game::Phase::End && game.room == rooms.len() - 1 && game.player.is_none());
    let player = h.engine.actors.tag("player");
    assert!(h.engine.actors.iter().all(|(_, a)| a.tags & player == 0), "the hero has gone through the door");
    // The world shows what was done in it: rock dug away, the bridge burnt, the warden broken.
    let used = census(&h);
    // The rain added water, within its budget for each of the two times the
    // hero was under the open sky: the weather is turned off under the hill, which starts its
    // count again.
    let rained = used[3] >= whole[3] && used[3] - whole[3] <= 2 * game::RAIN_CELLS as usize;
    assert!(digs > 0 && used[0] < whole[0] && used[1] < whole[1] && used[2] == whole[2] && rained, "{used:?} of {whole:?}");
    assert_eq!(lives(&h).1, 0);

    // A press at once does nothing: it may have been meant for a jump.
    let again = |h: &mut voidlith::headless::HeadlessGame<game::Cave>| {
        h.engine.input.set_key(Key::Space, true);
        h.step();
        h.engine.input.set_key(Key::Space, false);
        h.step();
    };
    again(&mut h);
    assert!(h.engine.game.phase == game::Phase::End && h.engine.time.tick < won + game::AGAIN_AFTER);
    // Left alone, the end screen stays.
    while h.engine.time.tick < won + game::AGAIN_AFTER + 30 {
        h.step();
    }
    assert!(h.engine.game.phase == game::Phase::End && h.engine.game.won_at == Some(won));

    // Now the press plays again, behind a fade: the first room, the same cast, the terrain whole.
    let pressed_at = h.engine.time.tick;
    again(&mut h);
    while h.engine.game.phase == game::Phase::End {
        assert!(h.engine.time.tick <= pressed_at + game::FADE_TICKS as u64, "the fade never covered the end screen");
        h.step();
    }
    let game = &h.engine.game;
    assert_eq!((game.phase, game.room, game.won_at, game.started_at, game.exit), (game::Phase::Play, 0, None, pressed_at + game::FADE_TICKS as u64, rooms[0].exit));
    // The water is as it was, and what the rain has added since the game began again.
    let mut now = census(&h);
    now[3] -= h.engine.weather.rain_water() as usize;
    assert_eq!((lives(&h), now), (cast, whole));
    let hero = h.engine.actors.get(game.player.unwrap()).unwrap();
    assert!((hero.pos - rooms[0].start).length() < 4.0, "the hero is at {}", hero.pos);
    // The time controls cannot go back past this: the terrain was made again, and what it
    // was before is not kept. They say so and change nothing.
    assert!(h.engine.scrub_to(pressed_at - 5).is_err());
    assert_eq!(h.engine.game.phase, game::Phase::Play);
    h.engine.resume();

    // And it is a game: played to the end a second time, with the rock to dig again.
    let (cast_again, digs_again) = play(&mut h);
    let game = &h.engine.game;
    assert!(game.phase == game::Phase::End && game.won_at.is_some_and(|tick| tick > pressed_at + 600) && digs_again > 0);
    assert_eq!(cast_again, cast);
    assert_eq!(game.started_at, pressed_at + game::FADE_TICKS as u64);
}

/// The second room's puzzle. Dry brambles block the way; the pick cannot
/// cut them, but strikes sparks from them, and they burn away. Then live water: a crystal
/// discharges into a channel every two seconds, and a hero in it is thrown back, so the
/// way across is to wade in just after a zap.
#[test]
fn the_second_room_is_a_puzzle_of_brambles_that_burn_and_live_water() {
    let mut h = game::headless().unwrap();
    let rooms = h.engine.game.rooms.clone();
    let hero = game::start(&mut h).unwrap();
    let origin = rooms[1].min;
    let hedge = (origin.x as i32 + 30 * 8, 13 * 8, origin.x as i32 + 33 * 8, 18 * 8);
    let count = |h: &voidlith::headless::HeadlessGame<game::Cave>, m: Material| {
        let t = h.engine.world.terrain.as_ref().unwrap();
        (hedge.1..hedge.3).flat_map(|y| (hedge.0..hedge.2).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
    };
    assert_eq!(count(&h, Material::Grass), 3 * 5 * 8 * 8, "a hedge of brambles three tiles wide and five high");
    // The pick cannot cut them: carving leaves them whole.
    let mut removed = 0;
    let centre = Vec2::new(hedge.0 as f32 + 12.0, hedge.1 as f32 + 20.0);
    h.engine.world.terrain.as_mut().unwrap().carve_circle(centre, 9.0, |_| removed += 1);
    assert_eq!(removed, 0);
    let zapper = h.engine.game.zappers.iter().find(|z| z.room == 1).expect("a zapper in the second room").at;

    // The bot plays through. It is held up at the brambles until they burn, and goes into
    // the live water only just after a zap.
    let mut bot = game::Bot::default();
    let (mut held_at_the_hedge, mut lit_at, mut entries, mut zaps, mut was_in) = (0, None, Vec::new(), 0, false);
    let mut last = h.engine.game.last_zap;
    while h.engine.actors.get(hero).unwrap().pos.x < origin.x + 312.0 || h.engine.game.room != 1 {
        assert!(h.engine.time.tick < 3000, "the hero never got past the puzzle");
        bot.drive(&mut h).unwrap();
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        let (game, pos) = (&h.engine.game, h.engine.actors.get(hero).unwrap().pos);
        if game.room != 1 {
            continue;
        }
        held_at_the_hedge += (pos.x > hedge.0 as f32 - 8.0 && pos.x < hedge.0 as f32) as u32;
        if lit_at.is_none() && count(&h, Material::BurningGrass) > 0 {
            lit_at = Some(h.engine.time.tick);
        }
        assert!(pos.x < hedge.2 as f32 || count(&h, Material::Grass) < 3 * 5 * 8 * 8 / 4, "the hero got past brambles that had not burnt");
        if game.last_zap != last {
            (last, zaps) = (game.last_zap, zaps + 1);
        }
        let in_channel = game.wet && (pos.x - zapper.x).abs() < 22.0;
        if in_channel && !was_in {
            entries.push(h.engine.time.tick - 1 - game.last_zap);
        }
        was_in = in_channel;
    }
    assert!(lit_at.is_some() && held_at_the_hedge > 20, "the pick lit the brambles, and the hero waited {held_at_the_hedge} ticks for them to burn");
    assert!(zaps >= 2 && !entries.is_empty(), "{zaps} zaps, {} times into the water", entries.len());
    assert!(entries.iter().all(|&since| since < 60), "the bot waded in just after a zap: {entries:?} ticks after one");

    // A hero standing in the channel when it is zapped is thrown back, and flashes.
    let start = Vec2::new(zapper.x, 152.0);
    h.engine.actors.get_mut(hero).unwrap().pos = start;
    for key in [Key::A, Key::D, Key::Space, Key::J] {
        h.engine.input.set_key(key, false);
    }
    let (mut shocked, mut thrown) = (false, false);
    for _ in 0..game::ZAP_EVERY + 10 {
        h.step();
        let a = h.engine.actors.get(hero).unwrap();
        shocked |= a.flash > 0.5;
        thrown |= a.vel.x < -1.0 && a.vel.y < -1.0;
    }
    assert!(shocked && thrown, "the zap threw the hero back: flash {shocked}, thrown {thrown}");
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
}

/// The weather goes round its cycle over the rooms open to the sky, from the start of play,
/// and is off in the deep rooms under the hill. On the hillside it is where the cycle has got
/// to, and a whole round there brings every state: rain, a storm, cloud and a clear sky.
#[test]
fn the_weather_goes_round_its_cycle_over_the_rooms_open_to_the_sky() {
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    game::start(&mut h).unwrap();
    let started_at = h.engine.game.started_at;
    // The weather is at its stage where the sky is open, and off where it is not. The stage
    // is taken at this tick or the last, as `update` saw it.
    let as_it_should_be = |h: &voidlith::headless::HeadlessGame<game::Cave>| {
        let (game, weather) = (&h.engine.game, &h.engine.weather);
        let since = h.engine.time.tick - started_at;
        let stage = |ticks: u64| game::weather_stage(ticks).0;
        if game.rooms[game.room].deep { !weather.is_on() } else { weather.is_on() && (weather.state() == stage(since) || weather.state() == stage(since.saturating_sub(1))) }
    };
    let mut bot = game::Bot::default();
    let mut under_the_hill = 0;
    while h.engine.game.room < 2 {
        assert!(h.engine.time.tick < game::PLAY_TICKS, "the hero never got to the hillside");
        bot.drive(&mut h).unwrap();
        h.step();
        assert!(as_it_should_be(&h), "tick {}, room {}, weather {:?}", h.engine.time.tick, h.engine.game.room, h.engine.weather.state());
        under_the_hill += h.engine.game.room as u32;
    }
    assert!(under_the_hill > 60, "the hero went through the deep room");
    for key in [Key::A, Key::D, Key::Space, Key::J, Key::K] {
        h.engine.input.set_key(key, false);
    }
    // A whole round on the hillside, and a second more.
    let (mut seen, mut most_rain, mut most_storm, mut least_cover) = (Vec::new(), 0.0f32, 0.0f32, 1.0f32);
    for _ in 0..135 * 60 + 60 {
        h.engine.tick();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        assert_eq!(h.engine.game.room, 2);
        assert!(as_it_should_be(&h), "tick {}, weather {:?}", h.engine.time.tick, h.engine.weather.state());
        let (state, now) = (h.engine.weather.state(), h.engine.weather.readings());
        if seen.last() != Some(&state) {
            seen.push(state);
        }
        match state {
            WeatherState::Rain => most_rain = most_rain.max(now.rain),
            WeatherState::Storm => most_storm = most_storm.max(now.storm),
            WeatherState::Clear => least_cover = least_cover.min(now.cover),
            WeatherState::Cloudy => {}
        }
    }
    // The states come in the cycle's order, from wherever it had got to: rain, storm, rain,
    // cloud, clear, cloud, and round again.
    use WeatherState::{Clear, Cloudy, Rain, Storm};
    let cycle = [Rain, Storm, Rain, Cloudy, Clear, Cloudy];
    let in_order = (0..cycle.len()).any(|from| seen.iter().enumerate().all(|(i, state)| *state == cycle[(from + i) % cycle.len()]));
    assert!(seen.len() >= 7 && in_order, "every stage of the round, in order, and the next: {seen:?}");
    // And it looks it: the rain pours, the storm builds, and the clear sky clears.
    assert!(most_rain > 0.5 && most_storm > 0.5 && least_cover < 0.3, "rain {most_rain}, storm {most_storm}, cover {least_cover}");
}

/// The hero carries a sword at its hand, on the side it faces. A blow of it costs an enemy
/// two health, a blow of the pick one: a slime takes two of the sword or four of the pick,
/// a bat two of the sword or three of the pick. The two share one time to recover, so both
/// pressed at once are one blow of the sword.
#[test]
fn the_sword_breaks_enemies_in_fewer_blows_than_the_pick() {
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    let hero = game::start(&mut h).unwrap();
    h.step();
    let sword_sheet = h.engine.assets.find("sword").unwrap();
    let sword = |h: &voidlith::headless::HeadlessGame<game::Cave>| {
        let mut swords = h.engine.actors.iter().filter(|(_, a)| a.sheet == Some(sword_sheet));
        let (_, first) = swords.next().expect("the hero carries a sword");
        assert!(swords.next().is_none(), "one sword");
        *first
    };
    for (key, faces_left) in [(Key::D, false), (Key::A, true)] {
        h.engine.input.set_key(key, true);
        for _ in 0..12 {
            h.step();
        }
        h.engine.input.set_key(key, false);
        h.step();
        let (held, at) = (sword(&h), h.engine.actors.get(hero).unwrap().pos);
        let hand = at + Vec2::new(if faces_left { -3.0 } else { 3.0 }, -5.0);
        assert!(held.flip == faces_left && (held.pos - hand).length() < 2.0, "the sword is at {}, the hand at {hand}", held.pos);
    }

    // Blows until an enemy is broken: the first with the keys `first`, the rest with `key`.
    // Before each, the hero is put where the blow lands on the enemy's middle: the pick strikes
    // 6 pixels ahead of the hero's middle and reaches 14, the sword 9 and reaches 16.
    let blows_to_break = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, enemy: ActorId, first: &[Key], key: Key| {
        let mut blows = 0;
        while let Some(target) = h.engine.actors.get(enemy).copied() {
            assert!(blows < 10, "{blows} blows and the enemy still stands");
            let keys = if blows == 0 { first } else { std::slice::from_ref(&key) };
            let feet = target.center() + Vec2::new(-7.5, 6.5);
            let at = h.engine.actors.get_mut(hero).unwrap();
            (at.pos, at.prev, at.vel, at.flip) = (feet, feet, Vec2::ZERO, false);
            for &k in keys {
                h.engine.input.set_key(k, true);
            }
            h.step();
            for &k in keys {
                h.engine.input.set_key(k, false);
            }
            blows += 1;
            for _ in 0..24 {
                h.step();
            }
            assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        }
        blows
    };
    let first_room = h.engine.game.rooms[0].clone();
    let of_kind = |h: &voidlith::headless::HeadlessGame<game::Cave>, name: &str| {
        let sheet = h.engine.assets.find(name).unwrap();
        h.engine.actors.iter().filter(|(_, a)| a.sheet == Some(sheet) && a.pos.x < first_room.max.x).map(|(id, _)| id).collect::<Vec<_>>()
    };
    let (slimes, bats) = (of_kind(&h, "slime"), of_kind(&h, "bat"));
    assert!(slimes.len() >= 3 && bats.len() >= 2, "{} slimes and {} bats in the first room", slimes.len(), bats.len());
    let (sword, pick) = (Key::K, Key::J);
    let counts = [
        blows_to_break(&mut h, slimes[0], &[sword], sword),
        blows_to_break(&mut h, slimes[1], &[pick], pick),
        blows_to_break(&mut h, bats[0], &[sword], sword),
        blows_to_break(&mut h, bats[1], &[pick], pick),
        blows_to_break(&mut h, slimes[2], &[sword, pick], pick),
    ];
    assert_eq!(counts, [2, 4, 2, 3, 3], "blows to break a slime with the sword and the pick, then a bat, then a slime with both at once and the pick");
}

/// At a door the picture fades out, the hero goes through while it is dark,
/// and the next room fades in. Pictures of the fade go to `target/shots/53/`.
#[test]
fn a_door_fades_out_and_the_room_changes_while_the_picture_is_dark() {
    let mut h = game::headless().unwrap();
    let mut bot = game::Bot::default();
    game::start(&mut h).unwrap();
    let dir = std::path::Path::new("target/shots/53");
    std::fs::create_dir_all(dir).unwrap();
    let mut chimed_at = None;
    while h.engine.game.room == 0 {
        assert!(h.engine.time.tick < game::PLAY_TICKS, "the hero never reached the first door");
        bot.drive(&mut h).unwrap();
        h.step();
        if chimed_at.is_none() && h.engine.game.pending == Some(game::Pending::Door) {
            chimed_at = Some(h.engine.time.tick);
            assert_eq!(h.engine.game.room, 0, "the door starts a fade, not the move");
        }
        if chimed_at.is_some_and(|t| h.engine.time.tick == t + game::FADE_TICKS as u64 / 2) {
            h.render();
            h.save_output(dir.join("game_door_fading_out.png")).unwrap();
        }
    }
    let chimed_at = chimed_at.expect("the door never started a fade");
    // The room changed in the update that was told the fade had covered the picture.
    assert_eq!(h.engine.time.tick, chimed_at + game::FADE_TICKS as u64, "the move waited for the fade");
    assert!(h.engine.fx.transition_running() && h.engine.fx.transition_amount() > 0.9, "and happened while it was dark");
    for _ in 0..game::FADE_TICKS / 2 {
        h.step();
    }
    h.render();
    h.save_output(dir.join("game_door_fading_in.png")).unwrap();
    for _ in 0..game::FADE_TICKS {
        h.step();
    }
    assert!(!h.engine.fx.transition_running(), "the second room has faded in");
    assert_eq!(h.engine.game.pending, None);
}

/// The game loads `assets/tuning/game.json`, and the hero's script registers its
/// numbers with the same names, whatever the build.
#[test]
fn the_game_loads_its_tuning_file_and_the_hero_tunes_its_speed_and_jump() {
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string("assets/tuning/game.json").unwrap()).unwrap();
    let reach = file["tune"]["torch.reach"].as_f64().expect("the file tunes the torches' reach") as f32;
    let mut h = game::headless().unwrap();
    h.step();
    assert_eq!(h.engine.tuning.get("torch.reach"), Some(TuneValue::Number(reach)));
    game::start(&mut h).unwrap();
    h.step();
    assert_eq!(h.engine.tuning.get("hero.speed"), Some(TuneValue::Number(1.3)), "registered by the hero's script");
    assert_eq!(h.engine.tuning.get("hero.jump"), Some(TuneValue::Number(3.6)));
    assert!(h.engine.tuning.errors().is_empty(), "{:?}", h.engine.tuning.errors());
}

/// Holding R turns the reference game back, two ticks a frame, with the
/// picture tinted, and play goes on from the moment shown when it is let go. The pictures
/// are saved under target/shots/64b.
#[test]
fn holding_the_rewind_turns_the_game_back_and_play_goes_on_from_there() {
    let dir = "target/shots/64b";
    std::fs::create_dir_all(dir).unwrap();
    let (began, let_go) = game::hold_rewind(dir).unwrap();
    // The press tick plays, then 120 frames go back two ticks each.
    assert_eq!(let_go, began + 1 - 240);
}

/// On the hillside, under snow laid ahead of it, the hero presses a trail
/// of footprints as the bot walks on, and holding R puts the snow back. The pictures are
/// saved under target/shots/68c.
#[test]
fn the_hero_leaves_footprints_in_the_hillside_snow_and_a_rewind_puts_it_back() {
    let dir = "target/shots/68c";
    std::fs::create_dir_all(dir).unwrap();
    let (trail, after) = game::footprints_on_the_hillside(dir).unwrap();
    assert!(trail >= 20, "{trail} columns of the trail pressed");
    assert!(after < trail, "the rewind took back the latest prints: {after} of {trail} still pressed");
}

/// Held for longer than play has lasted, the rewind stops where play began
/// and never lands on the title; with the key still down, play then goes on.
#[test]
fn holding_the_rewind_stops_where_play_began() {
    let mut h = game::headless().unwrap();
    game::start(&mut h).unwrap();
    let began = h.engine.game.started_at;
    h.engine.input.set_key(Key::D, true);
    for _ in 0..120 {
        h.step();
    }
    h.engine.input.set_key(Key::D, false);
    h.engine.input.set_key(Key::R, true);
    h.step();
    assert!(h.engine.time.is_rewinding());
    let mut frames = 0;
    while h.engine.time.is_rewinding() {
        assert!(frames < 200, "time is still going back");
        h.step();
        frames += 1;
    }
    // It let go in the tick that would have stepped past the start, and that tick played on.
    assert_eq!(h.engine.game.phase, game::Phase::Play);
    let stopped = h.engine.time.tick;
    assert!(stopped > began + 1 && stopped <= began + 2 + game::REWIND_SPEED as u64, "at tick {stopped}, play began at {began}");
    for _ in 0..30 {
        h.step();
    }
    assert!(!h.engine.time.is_rewinding(), "R still down does not start it again");
    assert_eq!((h.engine.game.phase, h.engine.time.tick), (game::Phase::Play, stopped + 30));
}

/// A burning bat loses its last health in `Bat.update` and despawns mid-tick; its `run`
/// coroutine must not resume on the dead actor or surface a script error on the HUD.
#[test]
fn a_burning_bat_dies_without_raising_a_script_error() {
    let mut h = game::headless().unwrap();
    h.engine.hot_reload.enabled = false;
    game::start(&mut h).unwrap();
    let bat_sheet = h.engine.assets.find("bat").unwrap();
    let room = h.engine.game.rooms[1].clone();
    let bat = h.engine.actors.iter().find(|(_, a)| a.sheet == Some(bat_sheet) && a.pos.x >= room.min.x && a.pos.x < room.max.x).map(|(id, _)| id).expect("a bat in the second room");
    assert!(h.engine.actors.ignite(bat, 240), "the bat catches fire");

    // Step until the bat burns away without draining `scripts.take_errors()`, so `Cave`'s
    // own update path ingests any error into `last_error`.
    for _ in 0..200 {
        h.step();
        assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
        if !h.engine.actors.alive(bat) {
            break;
        }
    }
    assert!(!h.engine.actors.alive(bat), "the burning bat died");

    // One more tick so `Cave` ingests any error raised on the death tick into `last_error`.
    h.step();
    assert!(h.engine.game.last_error.is_empty(), "{}", h.engine.game.last_error);
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

/// End-to-end Options screen reachable from both Title and Pause
/// menus, built on **Menu Kit** + **Localization**, persisting every preference category
/// (audio volumes, rebound controls with pad-family prompts, window mode + vsync, live language
/// switching, and presentation-only comfort overrides) across a fresh engine restart against the
/// same `user_dir`, while keeping `PlayerPrefs` outside simulation determinism (ADR-0015).
#[test]
fn options_screen_persists_every_preference_category_across_restart() {
    use voidlith::engine::WindowMode;
    use voidlith::input::{Button, InputDevice, PadButton, PadFamily};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-game-options-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    struct Guard(PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = Guard(dir.clone());

    let tap_key = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, key: Key| {
        h.engine.input.set_key(key, true);
        h.step();
        h.engine.input.set_key(key, false);
        h.step();
    };
    let tap_pad = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, btn: PadButton| {
        h.engine.input.set_pad_button(btn, true);
        h.step();
        h.engine.input.set_pad_button(btn, false);
        h.step();
    };

    // --- Boot 1: drive Title -> Options, mutate every category, verify live effect + Pause -> Options + Quit ---
    {
        let mut h = game::headless_with_user_dir(&dir, Audio::silent()).unwrap();
        assert_eq!(h.engine.game.phase, game::Phase::Title);
        assert!(!h.engine.game.options_open);
        assert_eq!(h.engine.locale().active_locale(), "en");
        assert_eq!(h.engine.tr("pause.resume", &[]), "Resume");

        // Warm up one frame on Title, then navigate Down to Options (index 1 when no save) and Enter.
        h.step();
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.title_menu.focus(), 1, "index 1 on title without save must be Options");
        tap_key(&mut h, Key::Enter);
        assert!(h.engine.game.options_open, "Enter on Options must open the Options screen from Title");
        assert_eq!(h.engine.game.options_menu.focus(), 0);

        // 1. Audio volumes: Master (0) -> 0.8, Music (1) -> 0.6, Effects (2) -> 0.7
        tap_key(&mut h, Key::Left);
        tap_key(&mut h, Key::Left);
        assert!((h.engine.audio.master_volume() - 0.8).abs() < 1e-4, "master={}", h.engine.audio.master_volume());

        tap_key(&mut h, Key::Down);
        for _ in 0..4 {
            tap_key(&mut h, Key::Left);
        }
        assert!((h.engine.audio.bus_volume(Bus::Music) - 0.6).abs() < 1e-4, "music={}", h.engine.audio.bus_volume(Bus::Music));

        tap_key(&mut h, Key::Down);
        for _ in 0..3 {
            tap_key(&mut h, Key::Left);
        }
        assert!((h.engine.audio.bus_volume(Bus::Effects) - 0.7).abs() < 1e-4, "sfx={}", h.engine.audio.bus_volume(Bus::Effects));

        // 2. Control rebinding:
        //    Row 3 (Jump) on Keyboard -> capture Key::W
        tap_key(&mut h, Key::Down);
        tap_key(&mut h, Key::Enter);
        assert_eq!(h.engine.game.options_menu.capturing_row(), Some(3), "Jump key_capture row must arm capture");
        tap_key(&mut h, Key::W);
        assert_eq!(h.engine.input.binding_slot("jump", 0), Some(Button::Key(Key::W)));

        //    Switch to PlayStation gamepad and rebind Row 4 (Pick / "dig") gamepad slot to PadButton::North (TRIANGLE)
        h.engine.input.set_pad_family(0, PadFamily::PlayStation);
        tap_pad(&mut h, PadButton::DPadDown);
        assert_eq!(h.engine.input.device(), InputDevice::Gamepad);
        assert_eq!(h.engine.game.options_menu.focus(), 4);
        assert!(
            h.engine.hint("hud.controls").contains("SQUARE"),
            "PlayStation pad prompt must show SQUARE before rebind, got: {}",
            h.engine.hint("hud.controls")
        );
        tap_pad(&mut h, PadButton::South);
        assert_eq!(h.engine.game.options_menu.capturing_row(), Some(4), "Pick key_capture row must arm capture on gamepad");
        tap_pad(&mut h, PadButton::North);
        assert_eq!(h.engine.input.binding_slot("dig", 2), Some(Button::Pad(PadButton::North)));
        assert!(
            h.engine.hint("hud.controls").contains("TRIANGLE"),
            "PlayStation pad prompt must update to TRIANGLE after rebind, got: {}",
            h.engine.hint("hud.controls")
        );

        // 3. Window mode (row 7) -> Fullscreen, VSync (row 8) -> Off
        //    From row 4 -> down 3 times (past Attack=5, Rewind=6) to Window=7
        tap_key(&mut h, Key::Down);
        tap_key(&mut h, Key::Down);
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.options_menu.focus(), 7);
        tap_key(&mut h, Key::Right);
        assert_eq!(h.engine.window.mode(), WindowMode::Fullscreen);

        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.options_menu.focus(), 8);
        tap_key(&mut h, Key::Enter);
        assert!(!h.engine.window.vsync());

        // 4. Live language switching (row 9): English ("en") -> Deutsch ("de")
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.options_menu.focus(), 9);
        tap_key(&mut h, Key::Right);
        assert_eq!(h.engine.locale().active_locale(), "de");
        assert_eq!(h.engine.tr("options.heading", &[]), "OPTIONEN");
        assert_eq!(h.engine.tr("pause.resume", &[]), "Fortsetzen");
        assert!(
            h.engine.hint("hud.controls").contains("W SPRINGEN"),
            "localized hint must reflect both German copy and rebound jump key W: {}",
            h.engine.hint("hud.controls")
        );

        // 5. Comfort overrides: Reduce flashes (row 10) -> true, Screen shake (row 11) -> 0.5
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.options_menu.focus(), 10);
        tap_key(&mut h, Key::Enter);
        assert!(h.engine.prefs().reduce_flashes());
        assert!(h.engine.renderer.effective_reduce_flashes());
        assert!(!h.engine.renderer.settings.reduce_flashes, "Player Prefs must not mutate author Settings");

        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.options_menu.focus(), 11);
        for _ in 0..5 {
            tap_key(&mut h, Key::Left);
        }
        assert!((h.engine.renderer.comfort().shake_scale - 0.5).abs() < 1e-4, "shake={}", h.engine.renderer.comfort().shake_scale);

        // Close Options via Back (Escape) -> returns cleanly to Title.
        tap_key(&mut h, Key::Escape);
        assert!(!h.engine.game.options_open);
        assert_eq!(h.engine.game.phase, game::Phase::Title);

        // Start play from Title (Up back to index 0 "Neues Spiel", then Enter).
        tap_key(&mut h, Key::Up);
        assert_eq!(h.engine.game.title_menu.focus(), 0);
        tap_key(&mut h, Key::Enter);
        for _ in 0..=game::FADE_TICKS {
            if h.engine.game.phase == game::Phase::Play {
                break;
            }
            h.step();
        }
        assert_eq!(h.engine.game.phase, game::Phase::Play);
        for _ in 0..game::FADE_TICKS + 2 {
            h.step();
        }

        // Open Pause menu (Escape), navigate Down twice (Save=1 -> Options=2), Enter -> Options reachable from Pause!
        tap_key(&mut h, Key::Escape);
        for _ in 0..game::PAUSE_TICKS + 2 {
            h.step();
        }
        assert!(h.engine.game.pause.is_some() && h.engine.time.world_paused());
        tap_key(&mut h, Key::Down);
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.pause_menu.focus(), 2, "index 2 on pause menu must be Options");
        tap_key(&mut h, Key::Enter);
        assert!(h.engine.game.options_open, "Options must open from Pause menu");
        assert!(h.engine.time.world_paused(), "world must stay paused while Options is open");

        // Escape closes Options back to Pause menu without unpausing.
        tap_key(&mut h, Key::Escape);
        assert!(!h.engine.game.options_open);
        assert!(h.engine.game.pause.is_some() && h.engine.time.world_paused());

        // Navigate Down twice (Back to title=3 -> Quit=4) and Enter to quit cleanly.
        tap_key(&mut h, Key::Down);
        tap_key(&mut h, Key::Down);
        assert_eq!(h.engine.game.pause_menu.focus(), 4);
        tap_key(&mut h, Key::Enter);
        assert!(h.engine.time.quit_requested(), "Quit on pause menu must request quit");
        assert!(h.engine.assert_no_errors().is_ok());
    }

    // --- Boot 2: fresh engine against the same user_dir verifies every preference persisted and took effect ---
    let mut h2 = game::headless_with_user_dir(&dir, Audio::silent()).unwrap();
    assert!(h2.engine.assert_no_errors().is_ok());
    assert_eq!(h2.engine.game.phase, game::Phase::Title);

    // Audio volumes persisted and applied to mixer
    assert!((h2.engine.audio.master_volume() - 0.8).abs() < 1e-4);
    assert!((h2.engine.audio.bus_volume(Bus::Music) - 0.6).abs() < 1e-4);
    assert!((h2.engine.audio.bus_volume(Bus::Effects) - 0.7).abs() < 1e-4);

    // Rebound controls persisted (both keyboard and gamepad slots)
    assert_eq!(h2.engine.input.binding_slot("jump", 0), Some(Button::Key(Key::W)));
    assert_eq!(h2.engine.input.binding_slot("dig", 2), Some(Button::Pad(PadButton::North)));

    // Window mode & vsync persisted
    assert_eq!(h2.engine.window.mode(), WindowMode::Fullscreen);
    assert!(!h2.engine.window.vsync());

    // Language persisted and active immediately at startup
    assert_eq!(h2.engine.prefs().language(), Some("de"));
    assert_eq!(h2.engine.locale().active_locale(), "de");
    assert_eq!(h2.engine.tr("options.heading", &[]), "OPTIONEN");
    assert_eq!(h2.engine.tr("pause.resume", &[]), "Fortsetzen");
    assert!(h2.engine.hint("hud.controls").contains("W SPRINGEN"));

    // Comfort overrides persisted and applied presentation-only
    assert!(h2.engine.prefs().reduce_flashes());
    assert!(h2.engine.renderer.effective_reduce_flashes());
    assert!(!h2.engine.renderer.settings.reduce_flashes);
    assert!((h2.engine.renderer.comfort().shake_scale - 0.5).abs() < 1e-4);

    // Prove the rebound jump key (Key::W) actually drives gameplay while old Key::Space does not!
    let hero = game::start(&mut h2).unwrap();
    for _ in 0..20 {
        h2.step();
    }
    assert!(h2.engine.actors.get(hero).unwrap().on_ground);
    // Old Key::Space must NOT jump anymore
    h2.engine.input.set_key(Key::Space, true);
    h2.step();
    h2.engine.input.set_key(Key::Space, false);
    h2.step();
    assert!(h2.engine.actors.get(hero).unwrap().on_ground, "old Key::Space must not jump after rebind to W");
    // Rebound Key::W MUST jump!
    h2.engine.input.set_key(Key::W, true);
    h2.step();
    h2.engine.input.set_key(Key::W, false);
    h2.step();
    assert!(!h2.engine.actors.get(hero).unwrap().on_ground, "persisted rebound Key::W must make the hero jump");

    // ADR-0015 determinism check: running with persisted German + comfort + audio + window prefs
    // produces bit-identical simulation state_hash() vs a clean default-prefs engine on identical ticks.
    let mut a = game::headless_with_user_dir(&dir, Audio::silent()).unwrap();
    let mut b = game::headless().unwrap();
    assert_eq!(a.engine.locale().active_locale(), "de");
    assert_eq!(b.engine.locale().active_locale(), "en");
    assert!(a.engine.renderer.effective_reduce_flashes() && !b.engine.renderer.effective_reduce_flashes());
    game::start(&mut a).unwrap();
    game::start(&mut b).unwrap();
    for _ in 0..60 {
        a.step();
        b.step();
        assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "Player Prefs must never affect SimState::state_hash()");
        assert_eq!(game::state_hash(&a), game::state_hash(&b), "Player Prefs must never affect game state_hash()");
    }
}

/// Rule R4: active Menu Kit screens (Title, Options, Pause) — both `update` navigation and
/// `draw` — and steady-state gameplay draw allocate zero heap bytes once warm.
#[test]
fn active_menu_kit_screens_and_gameplay_draw_allocate_nothing_once_warm() {
    let cfg = game::game_config();
    let mut h = voidlith::headless::HeadlessGame::with_audio(&cfg, 4, Audio::silent(), |ctx| game::Cave::new(ctx, None)).unwrap();
    h.engine.hot_reload.enabled = false;
    // Warm up weather rain, terrain edit/dirty buffers, and renderer caches before measuring.
    for _ in 0..120 {
        h.step();
    }

    let check_draw_no_alloc = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, label: &str| {
        let locale = h.engine.locale().clone();
        // Warm up renderer overlay buffers and font glyph cache.
        for _ in 0..3 {
            let mut f = h.engine.renderer.begin_frame().with_input(&h.engine.input).with_locale(&locale);
            h.engine.game.draw(&mut f);
        }
        let before = ALLOCATIONS.with(|c| c.get());
        for _ in 0..10 {
            let mut f = h.engine.renderer.begin_frame().with_input(&h.engine.input).with_locale(&locale);
            h.engine.game.draw(&mut f);
        }
        let after = ALLOCATIONS.with(|c| c.get());
        assert_eq!(after - before, 0, "{label} draw allocated {} times", after - before);
    };

    let check_menu_tick_no_alloc = |h: &mut voidlith::headless::HeadlessGame<game::Cave>, label: &str| {
        // Warm up weather/terrain/menu buffers on this screen.
        for _ in 0..30 {
            h.engine.tick();
        }
        let before = ALLOCATIONS.with(|c| c.get());
        for i in 0..12 {
            match i % 4 {
                0 => h.engine.input.set_key(Key::Down, true),
                1 => h.engine.input.set_key(Key::Down, false),
                2 => h.engine.input.set_key(Key::Up, true),
                _ => h.engine.input.set_key(Key::Up, false),
            }
            h.engine.tick();
        }
        let after = ALLOCATIONS.with(|c| c.get());
        assert_eq!(after - before, 0, "{label} update allocated {} times", after - before);
    };

    // 1. Title screen (Menu Kit + Localization)
    h.step();
    check_menu_tick_no_alloc(&mut h, "title menu");
    check_draw_no_alloc(&mut h, "title menu");

    // 2. Options screen opened from Title (Menu Kit + Localization + key_capture + sliders + choices + toggles)
    h.engine.input.set_key(Key::Down, true);
    h.step();
    h.engine.input.set_key(Key::Down, false);
    h.step();
    h.engine.input.set_key(Key::Enter, true);
    h.step();
    h.engine.input.set_key(Key::Enter, false);
    h.step();
    assert!(h.engine.game.options_open);
    check_menu_tick_no_alloc(&mut h, "options menu");
    check_draw_no_alloc(&mut h, "options menu");

    // Close Options, enter Play, check steady-state gameplay draw and Pause menu update+draw.
    h.engine.input.set_key(Key::Escape, true);
    h.step();
    h.engine.input.set_key(Key::Escape, false);
    h.step();
    h.engine.input.set_key(Key::Up, true);
    h.step();
    h.engine.input.set_key(Key::Up, false);
    h.step();
    game::start(&mut h).unwrap();
    for _ in 0..20 {
        h.step();
    }
    check_draw_no_alloc(&mut h, "steady-state gameplay");

    h.engine.input.set_key(Key::Escape, true);
    h.step();
    h.engine.input.set_key(Key::Escape, false);
    for _ in 0..game::PAUSE_TICKS + 2 {
        h.step();
    }
    assert!(h.engine.game.pause.is_some());
    check_menu_tick_no_alloc(&mut h, "pause menu");
    check_draw_no_alloc(&mut h, "pause menu");
}
