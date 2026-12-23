//! Weather sound (SPEC.md section 16.4): the rain loop's level follows
//! `rain`, thunder arrives after the delay its distance gives, and both are quieter and
//! duller under cover. No sound device is opened: the game's sound goes to an output that
//! the test renders, a tick at a time.
#![cfg(all(feature = "sim-world", feature = "sim-weather"))]

use voidlith::audio::{Audio, AudioOutput, WeatherSounds};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::weather::{Readings, WeatherEvent, thunder_by_distance};

const RATE: u32 = 48_000;
/// Frames of sound per tick.
const TICK: usize = 800;

/// A floor at row 80 and a roof from x 100 to 200, rows 40 to 46. Strikes the test asks
/// for are called down from `update`, so that they land as any would.
#[derive(Clone)]
struct Field {
    strikes: Vec<(u64, Vec2)>,
}

impl Field {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(800, 96, Vec2::ZERO, 10).generate(|x, y| (y >= 80 || ((100..200).contains(&x) && (40..46).contains(&y))).then_some([110, 100, 90, 255]));
        Field { strikes: Vec::new() }
    }
}

impl Game for Field {
    fn update(&mut self, ctx: &mut Ctx) {
        for &(tick, at) in &self.strikes {
            if tick == ctx.time.tick {
                ctx.weather.strike(at);
            }
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

const OPEN: Vec2 = Vec2::new(40.0, 70.0);
const COVERED: Vec2 = Vec2::new(150.0, 70.0);

/// The game, heard from `hearer` (also the weather's focus), with the engine's weather
/// sounds, and the output to render.
fn game(hearer: Vec2, sounds: impl FnOnce(&mut WeatherSounds)) -> (HeadlessGame<Field>, AudioOutput) {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 4096, max_streaks: 1024, ..Default::default() };
    let (audio, output) = Audio::offline(RATE);
    let mut h = HeadlessGame::with_audio(&cfg, 1, audio, Field::init).unwrap();
    h.engine.audio.set_listener(hearer);
    h.engine.weather.set_focus(hearer);
    let mut ws = WeatherSounds::made();
    sounds(&mut ws);
    h.engine.audio.weather = ws;
    (h, output)
}

/// One tick of the game and its tick of sound, both channels mixed: thunder from one side
/// is panned to that side.
fn tick(h: &mut HeadlessGame<Field>, output: &mut AudioOutput) -> Vec<f32> {
    h.step();
    let mut out = vec![0.0; TICK * 2];
    output.render(&mut out);
    out.chunks(2).map(|lr| (lr[0] + lr[1]) * 0.5).collect()
}

fn loudness(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

/// How much of a stretch of sound is high notes: the size of the steps from sample to
/// sample against the size of the samples, whatever the volume.
fn brightness(samples: &[f32]) -> f32 {
    loudness(&samples.windows(2).map(|w| w[1] - w[0]).collect::<Vec<f32>>()) / loudness(samples)
}

/// The rain alone, at `rain`, heard from `hearer`: how loud and how bright over a second,
/// after half a second to settle.
fn rain_heard(rain: f32, hearer: Vec2) -> (f32, f32) {
    let (mut h, mut output) = game(hearer, |ws| (ws.wind, ws.thunder) = (None, None));
    h.engine.weather.set(Readings { cover: 1.0, rain, ..Default::default() });
    let mut heard = Vec::new();
    for t in 0..90 {
        let samples = tick(&mut h, &mut output);
        if t >= 30 {
            heard.extend(samples);
        }
    }
    (loudness(&heard), brightness(&heard))
}

#[test]
fn the_rain_loop_follows_rain() {
    let levels: Vec<f32> = [0.0, 0.2, 0.5, 1.0].iter().map(|&r| rain_heard(r, OPEN).0).collect();
    assert!(levels[0] < 1e-6, "no rain, no sound: {levels:?}");
    assert!(levels[1] > 0.005 && levels[1] < levels[2] && levels[2] < levels[3], "louder the harder it rains: {levels:?}");
}

#[test]
fn rain_under_cover_is_quieter_and_duller() {
    let (open, open_bright) = rain_heard(1.0, OPEN);
    let (covered, covered_bright) = rain_heard(1.0, COVERED);
    assert!(covered < open * 0.5, "quieter under the roof: {covered} against {open}");
    assert!(covered_bright < open_bright * 0.7, "duller under the roof: {covered_bright} against {open_bright}");
}

/// Thunder alone, from strikes the game calls down: for each, the tick it landed, how far
/// it was from the hearer, the tick its `Thunder` event came and the tick its sound began;
/// and how loud and bright each clap was over its first half second.
fn thunder_heard(hearer: Vec2, strikes: &[(u64, Vec2)]) -> Vec<(u64, f32, u64, u64, f32, f32)> {
    let (mut h, mut output) = game(hearer, |ws| (ws.rain_light, ws.rain_heavy, ws.wind) = (None, None, None));
    h.engine.weather.set(Readings { cover: 0.5, ..Default::default() });
    h.engine.game.strikes = strikes.to_vec();
    let mut landed: Vec<(u64, f32)> = Vec::new();
    let mut arrived = Vec::new();
    let mut sound: Vec<Vec<f32>> = Vec::new();
    for _ in 0..600 {
        let samples = tick(&mut h, &mut output);
        let now = h.engine.time.tick;
        for e in h.engine.weather.events() {
            match *e {
                WeatherEvent::Lightning { pos, ground: true } => landed.push((now, pos.distance(hearer))),
                WeatherEvent::Thunder { .. } => arrived.push(now),
                _ => {}
            }
        }
        sound.push(samples);
    }
    // The first tick of each clap: a tick with sound in it after a silent one.
    let starts: Vec<usize> = (0..sound.len()).filter(|&t| loudness(&sound[t]) > 1e-5 && (t == 0 || loudness(&sound[t - 1]) < 1e-6)).collect();
    let tick_of = |i: usize| h.engine.time.tick - (sound.len() - 1 - i) as u64;
    landed.iter().zip(&arrived).zip(&starts).map(|((&(at, distance), &came), &start)| {
        let clap: Vec<f32> = sound[start..start + 30].concat();
        (at, distance, came, tick_of(start), loudness(&clap), brightness(&clap))
    }).collect()
}

#[test]
fn thunder_arrives_after_the_delay_its_distance_gives() {
    // A strike near (it lands on the roof, the highest ground in reach), and once its clap
    // has died away one some 500 pixels away.
    let heard = thunder_heard(OPEN, &[(20, Vec2::new(80.0, 0.0)), (300, Vec2::new(540.0, 0.0))]);
    assert_eq!(heard.len(), 2, "{heard:?}");
    for &(at, distance, came, began, _, _) in &heard {
        let (delay, _) = thunder_by_distance(distance);
        assert_eq!(came - at, delay, "{distance} pixels away: the event after {} ticks, {delay} expected", came - at);
        assert_eq!(began, came, "the sound starts in the tick its event comes");
    }
    let (near, far) = (heard[0], heard[1]);
    assert!(far.1 > 400.0 && near.1 < 100.0, "one near, one far: {} and {} pixels", near.1, far.1);
    assert!(far.4 < near.4, "far thunder is quieter: {} against {}", far.4, near.4);
    assert!(far.5 < near.5, "and duller: {} against {}", far.5, near.5);
}

#[test]
fn thunder_under_cover_is_quieter_and_duller() {
    // The same strike, 50 pixels to the right, heard in the open and under the roof.
    let open = thunder_heard(OPEN, &[(20, OPEN + Vec2::new(50.0, -70.0))])[0];
    let covered = thunder_heard(COVERED, &[(20, COVERED + Vec2::new(50.0, -70.0))])[0];
    assert!(covered.4 < open.4 * 0.6, "quieter under the roof: {} against {}", covered.4, open.4);
    assert!(covered.5 < open.5 * 0.8, "duller under the roof: {} against {}", covered.5, open.5);
}

#[test]
fn with_no_weather_sounds_nothing_plays() {
    let (mut h, mut output) = game(OPEN, |ws| *ws = WeatherSounds::default());
    h.engine.weather.set(Readings { cover: 1.0, rain: 1.0, storm: 1.0, wind: Vec2::new(2.0, 0.0), ..Default::default() });
    for _ in 0..120 {
        assert_eq!(loudness(&tick(&mut h, &mut output)), 0.0);
    }
    assert_eq!(output.mixer().active(), 0);
}
