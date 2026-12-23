//! Sounds with a place in the world (SPEC.md section 16.3): quieter
//! with distance, to the side they come from, and muffled by the solid ground between
//! them and the listener. No sound device is opened: the game's sound goes to an output
//! that the test renders.
#![cfg(feature = "sim-world")]

use voidlith::audio::{Audio, AudioOutput, Heard, Hearing};
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

const RATE: u32 = 48_000;
/// Frames of sound per game frame.
const TICK: usize = 800;

/// A game with nothing in it and its sound connected to an output the test renders.
fn game() -> (HeadlessGame<Empty>, AudioOutput) {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let (audio, output) = Audio::offline(RATE);
    (HeadlessGame::with_audio(&cfg, 1, audio, Empty::init).unwrap(), output)
}

/// A second of hiss: every pitch at once, so that a filter shows. The same on every run.
fn hiss() -> (Sound, Vec<f32>) {
    let mut seed = 0x2545_f491u32;
    let samples: Vec<f32> = (0..RATE)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            ((seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.5
        })
        .collect();
    (Sound::from_samples(RATE, 1, samples.clone()).unwrap(), samples)
}

/// The next `frames` frames, left and right.
fn render(output: &mut AudioOutput, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut out = vec![9.0; frames * 2];
    output.render(&mut out);
    (out.iter().step_by(2).copied().collect(), out.iter().skip(1).step_by(2).copied().collect())
}

/// How loud a stretch of sound is.
fn loudness(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// How much of a stretch of sound is high notes: the size of the steps from sample to
/// sample against the size of the samples. About 1.4 for hiss, near 0 for a low hum, and
/// the same however loud the sound is.
fn brightness(samples: &[f32]) -> f32 {
    loudness(&samples.windows(2).map(|w| w[1] - w[0]).collect::<Vec<f32>>()) / loudness(samples)
}

/// The ground: a floor, and a wall 16 pixels thick from the floor to the top if asked for.
fn ground(h: &mut HeadlessGame<Empty>, wall: bool) {
    let rock = move |x: u32, y: u32| (y >= 60 || (wall && (120..136).contains(&x))).then_some([120, 90, 60, 255]);
    match &mut h.engine.world.terrain {
        Some(terrain) => terrain.generate(rock),
        None => h.engine.world.create_terrain(256, 72, Vec2::ZERO, 10).generate(rock),
    }
}

const SOURCE: Vec2 = Vec2::new(40.0, 40.0);
const LISTENER: Vec2 = Vec2::new(200.0, 40.0);

#[test]
fn a_sound_behind_a_wall_is_quieter_and_duller_and_carving_the_wall_away_brings_it_back() {
    let (mut h, mut output) = game();
    let (sound, samples) = hiss();
    ground(&mut h, false);
    h.engine.audio.set_listener(LISTENER);

    // In the open, 160 pixels to the left: distance takes the volume down to
    // (420 - 160) / (420 - 48), the sound is two thirds of the way to the left, and
    // nothing is filtered. The samples are the sound's own, scaled.
    let reach = (420.0 - 160.0) / (420.0 - 48.0);
    assert_eq!(h.engine.audio.hearing.heard(LISTENER, SOURCE, 0.0), Heard { volume: reach, pan: -160.0 / 240.0, cutoff: f32::INFINITY });
    assert_eq!(h.engine.world.solid_between(SOURCE, LISTENER), 0.0);
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), SOURCE);
    assert_eq!(h.engine.audio.placed(), 1);
    assert!(render(&mut output, TICK).0.iter().all(|&s| s == 0.0), "the sound starts at the end of its tick, with what is heard of it");
    h.step();
    let (open, open_right) = render(&mut output, 4800);
    for (n, (heard, own)) in open.iter().zip(&samples).enumerate() {
        assert!((heard - own * reach).abs() < 1e-6 && (open_right[n] - own * reach / 3.0).abs() < 1e-6, "frame {n}: {heard}");
    }
    let mut played = 4800;

    // A wall goes up between the two. Over ten ticks the sound sinks behind it.
    ground(&mut h, true);
    assert_eq!(h.engine.world.solid_between(SOURCE, LISTENER), 16.0);
    for _ in 0..12 {
        h.step();
        render(&mut output, TICK);
        played += TICK;
    }
    let (walled, _) = render(&mut output, 4800);
    played += 4800;
    // Quieter: the wall leaves 0.3 of the volume, and the filter takes most of the hiss.
    assert!(loudness(&walled) < 0.25 * loudness(&open), "{} behind the wall, {} in the open", loudness(&walled), loudness(&open));
    // Duller: what is left is the low end. A filter at 500 hertz leaves hiss a quarter as bright.
    assert!(brightness(&walled) < 0.3 * brightness(&open), "{} behind the wall, {} in the open", brightness(&walled), brightness(&open));
    assert!(brightness(&open) > 1.3 && loudness(&walled) > 0.0);

    // The wall is dug through where the sound passes. Over ten ticks the sound comes
    // back, and then it is again the sound's own samples, scaled as in the open.
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(128.0, 40.0), 12.0, |_| {});
    assert_eq!(h.engine.world.solid_between(SOURCE, LISTENER), 0.0);
    for _ in 0..12 {
        h.step();
        render(&mut output, TICK);
        played += TICK;
    }
    let (restored, _) = render(&mut output, 4800);
    for (n, heard) in restored.iter().enumerate() {
        let own = samples[(played + n) % samples.len()];
        assert!((heard - own * reach).abs() < 1e-5, "frame {n}: {heard} against {}", own * reach);
    }
    assert!((loudness(&restored) / loudness(&open) - 1.0).abs() < 0.05 && (brightness(&restored) / brightness(&open) - 1.0).abs() < 0.05);
    h.engine.audio.stop(voice);
    h.step();
    render(&mut output, TICK);
    h.step();
    assert_eq!((h.engine.audio.placed(), output.mixer().active()), (0, 0), "a sound that has ended is no longer looked after");
}

#[test]
fn a_sound_is_muffled_from_its_first_sample_and_by_as_much_as_stands_in_the_way() {
    let (mut h, mut output) = game();
    let (sound, _) = hiss();
    ground(&mut h, true);
    h.engine.audio.set_listener(LISTENER);
    // How bright the first tick of a sound from `source` is, and how loud.
    let mut first_tick = |h: &mut HeadlessGame<Empty>, source: Vec2| {
        let voice = h.engine.audio.play_at(&sound, source);
        h.step();
        let (left, _) = render(&mut output, TICK);
        h.engine.audio.stop(voice);
        h.step();
        render(&mut output, TICK);
        (brightness(&left), loudness(&left))
    };
    // Behind the whole wall, dull from the start: no burst of hiss before the filter closes.
    let behind = first_tick(&mut h, SOURCE);
    assert!(behind.0 < 0.5, "{behind:?}");
    // Half the wall dug away along the line: half muffled, between the two.
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(121.0, 40.0), 7.0, |_| {});
    assert_eq!(h.engine.world.solid_between(SOURCE, LISTENER), 8.0);
    let half = first_tick(&mut h, SOURCE);
    // On the listener's side of the wall, at the same distance: clear.
    let clear = first_tick(&mut h, LISTENER + Vec2::new(0.0, -160.0));
    assert!(behind.0 < half.0 && half.0 < clear.0 && clear.0 > 1.3, "{behind:?} {half:?} {clear:?}");
    assert!(behind.1 < half.1 && half.1 < clear.1, "{behind:?} {half:?} {clear:?}");
    // With walls switched off the ray is not cast and the wall counts for nothing.
    h.engine.audio.hearing.walls = false;
    let unwalled = first_tick(&mut h, SOURCE);
    assert!((unwalled.0 - clear.0).abs() < 0.05 && (unwalled.1 / clear.1 - 1.0).abs() < 0.05, "{unwalled:?} {clear:?}");
    h.engine.audio.hearing.walls = true;

    // Solid tiles are in the way as much as terrain is: one tile of 8 pixels here.
    let block = encode_cell(Some(Sprite::WHITE), 0, true);
    let cells = (0..4 * 4).map(|i| if i == 5 { block } else { 0 }).collect();
    h.engine.world.add_tilemap(Vec2::new(0.0, -64.0), (4, 4), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    assert_eq!(h.engine.world.solid_between(Vec2::new(0.0, -52.0), Vec2::new(32.0, -52.0)), 8.0);
    assert_eq!(h.engine.world.solid_between(Vec2::new(0.0, -60.0), Vec2::new(32.0, -60.0)), 0.0);
}

#[test]
fn distance_and_side_decide_how_loud_a_sound_is_and_where() {
    let (mut h, mut output) = game();
    let tone = Sound::from_samples(RATE, 1, vec![0.5; 64]).unwrap();
    let mut heard = |h: &mut HeadlessGame<Empty>, source: Vec2| {
        let voice = h.engine.audio.play_at(Play::new(&tone).looped(true), source);
        h.step();
        let (left, right) = render(&mut output, 8);
        h.engine.audio.stop(voice);
        h.step();
        render(&mut output, TICK);
        (left[7], right[7])
    };
    let close = |got: (f32, f32), want: (f32, f32)| assert!((got.0 - want.0).abs() < 1e-6 && (got.1 - want.1).abs() < 1e-6, "{got:?} against {want:?}");
    // With no listener set a sound is heard as if from where it is: whole, in the middle.
    close(heard(&mut h, Vec2::new(500.0, 0.0)), (0.5, 0.5));
    h.engine.audio.set_listener(Vec2::ZERO);
    assert_eq!(h.engine.audio.listener(), Some(Vec2::ZERO));
    // Near: whole. Further: less, in a straight line, down to nothing at 420 pixels.
    close(heard(&mut h, Vec2::new(0.0, 48.0)), (0.5, 0.5));
    close(heard(&mut h, Vec2::new(0.0, 234.0)), (0.25, 0.25));
    close(heard(&mut h, Vec2::new(0.0, 420.0)), (0.0, 0.0));
    close(heard(&mut h, Vec2::new(0.0, -900.0)), (0.0, 0.0));
    // To one side the other side is turned down: wholly at 240 pixels across.
    let reach = |d: f32| 0.5 * (420.0 - d) / 372.0;
    close(heard(&mut h, Vec2::new(120.0, 0.0)), (reach(120.0) * 0.5, reach(120.0)));
    close(heard(&mut h, Vec2::new(-240.0, 0.0)), (reach(240.0), 0.0));
    // The distances are the game's to choose.
    h.engine.audio.hearing = Hearing { near: 10.0, far: 110.0, pan_width: 50.0, ..Hearing::default() };
    close(heard(&mut h, Vec2::new(25.0, 0.0)), (0.5 * 0.85 * 0.5, 0.5 * 0.85));
    h.engine.audio.hearing = Hearing::default();

    // A sound follows its source and its listener while it plays, and keeps its own volume apart.
    let voice = h.engine.audio.play_at(Play::new(&tone).looped(true).volume(0.5), Vec2::new(0.0, 234.0));
    h.step();
    close((render(&mut output, TICK).0[TICK - 1], 0.0), (0.125, 0.0));
    h.engine.audio.set_position(voice, Vec2::new(0.0, 48.0));
    h.step();
    close((render(&mut output, TICK).0[TICK - 1], 0.0), (0.25, 0.0));
    h.engine.audio.set_listener(Vec2::new(0.0, -186.0));
    h.engine.audio.set_volume(voice, 1.0);
    h.step();
    close((render(&mut output, TICK).0[TICK - 1], 0.0), (0.25, 0.0));

    // A sound stopped in the tick it was asked for in is never heard.
    let never = h.engine.audio.play_at(&tone, Vec2::ZERO);
    h.engine.audio.stop(never);
    assert_eq!(h.engine.audio.placed(), 1);
    // With nothing connected, a sound with a place is not looked after at all.
    let mut silent = Audio::silent();
    silent.play_at(&tone, Vec2::ZERO);
    assert_eq!(silent.placed(), 0);
}

/// The size of the space around the listener, measured by rays, sets
/// the reverb.
#[test]
fn a_large_room_rings_for_longer_than_a_small_one_and_open_air_not_at_all() {
    // Rock everywhere but for two rooms: one of 24 by 24 pixels, one of 200 by 140.
    let (small, large) = (Vec2::new(40.0, 40.0), Vec2::new(300.0, 128.0));
    let in_room = |x: u32, y: u32, middle: Vec2, half: Vec2| (Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - middle).abs().cmple(half).all();
    let rock = move |x: u32, y: u32| (!in_room(x, y, small, Vec2::splat(12.0)) && !in_room(x, y, large, Vec2::new(100.0, 70.0))).then_some([120, 90, 60, 255]);
    // A clap: a fiftieth of a second of hiss.
    let clap = Sound::from_samples(RATE, 1, hiss().1[..960].to_vec()).unwrap();
    // What is heard for two seconds after a clap, by a listener who has stood at a place
    // for a moment: the frame of the last sample that can be heard, and how loud the
    // first tenth of a second after the clap is.
    let clap_at = |h: &mut HeadlessGame<Empty>, output: &mut AudioOutput, place: Vec2| {
        h.engine.audio.set_listener(place);
        for _ in 0..12 {
            h.step();
            render(output, TICK);
        }
        h.engine.audio.play(&clap);
        let mut heard = Vec::new();
        for _ in 0..120 {
            h.step();
            heard.extend(render(output, TICK).0);
        }
        (heard.iter().rposition(|s| s.abs() > 2e-4).unwrap_or(0), loudness(&heard[960..5760]), heard)
    };

    let (mut h, mut output) = game();
    h.engine.world.create_terrain(512, 256, Vec2::ZERO, 10).generate(rock);
    // What the rays find: the walls of the small room are 12 pixels away on every side.
    for (direction, distance) in [(Vec2::X, 13.0), (Vec2::NEG_X, 13.0), (Vec2::Y, 13.0)] {
        assert_eq!(h.engine.world.solid_ahead(small, direction, 320.0), Some(distance));
    }
    assert_eq!(h.engine.world.solid_ahead(large, Vec2::X, 320.0), Some(101.0));
    assert_eq!(h.engine.world.solid_ahead(large, Vec2::X, 60.0), None, "no wall within reach");
    assert_eq!(h.engine.world.solid_ahead(Vec2::new(-2000.0, 0.0), Vec2::NEG_Y, 320.0), None);
    // And what they make of it: more reverb, and longer, the further away the walls are.
    let hearing = h.engine.audio.hearing;
    assert_eq!(hearing.room_reverb(&[None; 8]), (0.0, 0.3));
    assert_eq!(hearing.room_reverb(&[Some(160.0); 8]), (0.35, 1.8));
    assert_eq!(hearing.room_reverb(&[Some(400.0); 8]), (0.35, 1.8));
    assert_eq!(hearing.room_reverb(&[Some(80.0), None, Some(80.0), None, Some(80.0), None, Some(80.0), None]), (0.35 * 0.5 * 0.5, 0.3 + 1.5 * 0.5));

    // Without the switch nothing rings anywhere: the clap ends when its samples do.
    let dry = clap_at(&mut h, &mut output, large);
    assert!(dry.0 < 960 && dry.1 == 0.0 && !output.mixer().reverb_running());

    h.engine.audio.hearing.reverb = true;
    let in_small = clap_at(&mut h, &mut output, small);
    let in_large = clap_at(&mut h, &mut output, large);
    let in_the_open = clap_at(&mut h, &mut output, Vec2::new(-2000.0, -2000.0));
    // The clap itself is the same everywhere.
    assert_eq!(dry.2[..960], in_small.2[..960]);
    assert_eq!(dry.2[..960], in_large.2[..960]);
    // A small room rings a little and briefly; a large one more, and for much longer.
    assert!(in_small.0 > 2000 && in_small.1 > 0.0, "{} frames, {} loud", in_small.0, in_small.1);
    assert!(in_large.0 > 3 * in_small.0, "{} frames in the large room, {} in the small", in_large.0, in_small.0);
    assert!(in_large.1 > 3.0 * in_small.1, "{} in the large room, {} in the small", in_large.1, in_small.1);
    // Under the open sky there is nothing for a sound to come back from: sample for
    // sample what is heard with the reverb switched off.
    assert_eq!(in_the_open.2, dry.2);
    assert!(!output.mixer().reverb_running());

    // Switched off again, the reverb the engine had set is taken away.
    clap_at(&mut h, &mut output, large);
    h.engine.audio.hearing.reverb = false;
    let off = clap_at(&mut h, &mut output, large);
    assert_eq!(off.2, dry.2);
    // A game can set the reverb by hand, whatever the room.
    h.engine.audio.set_reverb(0.3, 1.0);
    let by_hand = clap_at(&mut h, &mut output, Vec2::new(-2000.0, -2000.0));
    assert!(by_hand.0 > 20_000 && by_hand.2[..960] == dry.2[..960]);
}

/// What the engine decided can be read back: a game that logs what is heard sees the wall's
/// muffling in a sound's cutoff and volume, and the room's reverb.
#[test]
fn a_game_can_read_what_is_heard_of_a_sound_and_the_reverb_of_the_room() {
    let (mut h, mut output) = game();
    ground(&mut h, true);
    h.engine.audio.set_listener(LISTENER);
    let (sound, _) = hiss();
    let id = h.engine.audio.play_at(Play::new(&sound).looped(true), SOURCE);
    assert_eq!(h.engine.audio.heard_of(id), None, "not heard before its first tick's end");
    h.step();
    render(&mut output, TICK);
    let behind = h.engine.audio.heard_of(id).unwrap();
    assert_eq!(h.engine.audio.muffled(id), Some(1.0), "behind a wall as thick as `hearing.wall`");
    assert!(behind.cutoff < 1000.0 && behind.volume < 0.3, "{behind:?}");
    // Moved to the listener's side of the wall, it is heard plainly, over a few ticks.
    h.engine.audio.set_position(id, Vec2::new(160.0, 40.0));
    for _ in 0..12 {
        h.step();
        render(&mut output, TICK);
    }
    let open = h.engine.audio.heard_of(id).unwrap();
    assert_eq!(h.engine.audio.muffled(id), Some(0.0));
    assert!(open.cutoff.is_infinite() && open.volume > 0.8, "{open:?}");
    // No reverb until it is switched on; then the wall and the floor make some.
    assert_eq!(h.engine.audio.room_reverb().0, 0.0);
    h.engine.audio.hearing.reverb = true;
    h.step();
    assert!(h.engine.audio.room_reverb().0 > 0.0, "{:?}", h.engine.audio.room_reverb());
}
