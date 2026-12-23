//! Material sound (SPEC.md section 16.5): fire, water, sand and blasts
//! heard from where they happen. No sound device is opened: the game's sound goes to an
//! output that the test renders, a tick at a time.
#![cfg(all(feature = "sim-world", feature = "sim-actors"))]

use voidlith::audio::{Audio, AudioOutput, MATERIAL_VOICES, MaterialSounds, Mixer, Play, VoiceId};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::events::MaterialEvent;

const RATE: u32 = 48_000;
/// Frames of sound per tick.
const TICK: usize = 800;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 1];
const LAVA: [u8; 4] = [240, 100, 30, 1];

/// What the test world holds.
#[derive(Clone, Copy, PartialEq)]
enum Scene {
    /// A plank of wood 40 by 3 at x 300 to 340 on a rock floor, lit at tick 1.
    Plank,
    /// A floor, and sand poured onto it at x 300 for the first 180 ticks.
    Pour,
    /// Everything at once, as in `bench_elements`: grass and a hut burning, a lake, a sand
    /// bank blown up every second, acid poured, and sand poured.
    Worst,
    /// A pool of water 200 wide and 20 deep on a rock floor, for actors the test spawns.
    Pool,
    TwoPools,
    Rivers,
    LavaRiver,
    WaterRiver,
    LavaPourAndPool,
    SideBySide,
    SideBySideAndFar,
}

#[derive(Clone)]
struct World {
    scene: Scene,
}

const W: u32 = 640;
const H: u32 = 96;

impl World {
    fn init(ctx: &mut Ctx) -> Self {
        let t = ctx.world.create_terrain(W, H, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            (_, 90..) => Some((ROCK, Material::Rock)),
            (300..340, 87..90) => Some((WOOD, Material::Wood)),
            _ => None,
        });
        World { scene: Scene::Plank }
    }
}

impl Game for World {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        let Some(t) = ctx.world.terrain.as_mut() else { return };
        match self.scene {
            Scene::Plank => {
                if tick == 1 {
                    t.ignite_circle(Vec2::new(301.0, 88.0), 1.5);
                }
            }
            Scene::Pour => {
                if tick < 180 {
                    t.paint_material(Vec2::new(300.5, 50.0), 1.5, SAND, Material::Sand);
                }
            }
            Scene::Pool | Scene::TwoPools => {}
            Scene::Rivers | Scene::LavaRiver | Scene::WaterRiver | Scene::LavaPourAndPool => {
                if tick < 60 {
                    if self.scene != Scene::WaterRiver {
                        t.paint_material(Vec2::new(150.5, 50.0), 1.5, LAVA, Material::Lava);
                    }
                    if self.scene == Scene::Rivers || self.scene == Scene::WaterRiver {
                        t.paint_material(Vec2::new(350.5, 50.0), 1.5, WATER, Material::Water);
                    }
                }
            }
            Scene::SideBySide | Scene::SideBySideAndFar => {
                if self.scene == Scene::SideBySideAndFar && tick < 120 {
                    t.paint_material(Vec2::new(40.5, 50.0), 2.5, WATER, Material::Water);
                }
                if (20..120).contains(&tick) {
                    t.paint_material(Vec2::new(146.5, 50.0), 1.5, LAVA, Material::Lava);
                    t.paint_material(Vec2::new(156.5, 50.0), 1.5, WATER, Material::Water);
                }
            }
            Scene::Worst => {
                if tick % 60 == 30 {
                    t.explode(Vec2::new(470.0, 70.0), 8.0, 80, |_| {});
                }
                if tick < 300 {
                    t.paint_material(Vec2::new(560.5, 10.0), 1.5, SAND, Material::Sand);
                    t.paint_material(Vec2::new(600.5, 10.0), 1.5, rgba(Material::Acid), Material::Acid);
                }
            }
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn rgba(m: Material) -> [u8; 4] {
    match m {
        Material::Acid => [140, 230, 60, 1],
        _ => [255, 255, 255, 255],
    }
}

/// The worst case's ground: grass on a shelf with a hut, a lake, a sand bank and a floor.
fn worst(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 90..) | (0..2, _) | (638.., _) => Some((ROCK, Material::Rock)),
        (100..102 | 250..252, 60..) => Some((ROCK, Material::Rock)),
        (102..250, 64..90) => Some((WATER, Material::Water)),
        (420..520, 66..90) => Some((SAND, Material::Sand)),
        (0..400, 40..42) => Some((ROCK, Material::Dirt)),
        (0..400, 38..40) => Some(([70, 150, 50, 255], Material::Grass)),
        (360..362 | 390..392, 26..38) | (360..392, 24..26) => Some((WOOD, Material::Wood)),
        _ => None,
    }
}

/// The pool's ground: rock below row 90, and water from x 100 to 300, 20 deep.
fn pool(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 90..) => Some((ROCK, Material::Rock)),
        (100..300, 70..90) => Some((WATER, Material::Water)),
        _ => None,
    }
}

fn lava_pool(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 90..) => Some((ROCK, Material::Rock)),
        (340..540, 70..90) => Some((LAVA, Material::Lava)),
        _ => None,
    }
}

fn two_pools(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 90..) => Some((ROCK, Material::Rock)),
        (100..300, 70..90) => Some((WATER, Material::Water)),
        (340..540, 70..90) => Some((LAVA, Material::Lava)),
        _ => None,
    }
}

/// The game in `scene`, heard from `hearer` with the engine's made material sounds
/// changed by `sounds`, and the output to render.
fn game(scene: Scene, hearer: Vec2, sounds: impl FnOnce(&mut MaterialSounds)) -> (HeadlessGame<World>, AudioOutput) {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 4096, max_streaks: 1024, ..Default::default() };
    let (audio, output) = Audio::offline(RATE);
    let mut h = HeadlessGame::with_audio(&cfg, 1, audio, World::init).unwrap();
    h.engine.game.scene = scene;
    if scene == Scene::Worst {
        let t = h.engine.world.terrain.as_mut().unwrap();
        t.generate_materials(worst);
        t.ignite_circle(Vec2::new(3.0, 37.0), 2.0);
        t.ignite_circle(Vec2::new(361.0, 30.0), 2.0);
    }
    if scene == Scene::Pool {
        h.engine.world.terrain.as_mut().unwrap().generate_materials(pool);
    }
    if scene == Scene::TwoPools {
        h.engine.world.terrain.as_mut().unwrap().generate_materials(two_pools);
    }
    if scene == Scene::LavaPourAndPool {
        h.engine.world.terrain.as_mut().unwrap().generate_materials(lava_pool);
    }
    h.engine.audio.set_listener(hearer);
    let mut ms = MaterialSounds::made();
    sounds(&mut ms);
    h.engine.audio.materials = ms;
    (h, output)
}

/// One tick of the game and its tick of sound, as stereo frames.
fn tick(h: &mut HeadlessGame<World>, output: &mut AudioOutput) -> Vec<[f32; 2]> {
    h.step();
    let mut out = vec![0.0; TICK * 2];
    output.render(&mut out);
    out.chunks(2).map(|lr| [lr[0], lr[1]]).collect()
}

fn loudness(samples: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = samples.fold((0.0f64, 0usize), |(s, n), x| (s + (x * x) as f64, n + 1));
    (sum / n.max(1) as f64).sqrt() as f32
}

/// The burning plank heard from `hearer` for a second, after it has caught: how loud on
/// the left and on the right.
fn plank_heard(hearer: Vec2) -> (f32, f32) {
    let (mut h, mut output) = game(Scene::Plank, hearer, |_| {});
    let mut heard = Vec::new();
    for t in 0..90 {
        let frames = tick(&mut h, &mut output);
        if t >= 30 {
            heard.extend(frames);
        }
    }
    (loudness(heard.iter().map(|f| f[0])), loudness(heard.iter().map(|f| f[1])))
}

#[test]
fn a_burning_plank_is_louder_near_and_on_its_side() {
    let near_left = plank_heard(Vec2::new(250.0, 80.0));
    let far_left = plank_heard(Vec2::new(20.0, 80.0));
    let near_right = plank_heard(Vec2::new(390.0, 80.0));
    eprintln!("near, plank to the right: {near_left:?}; far: {far_left:?}; near, plank to the left: {near_right:?}");
    // The listener is to the left of the plank, so the plank is heard on the right.
    assert!(near_left.1 > 0.01, "the fire is heard: {near_left:?}");
    assert!(near_left.1 > near_left.0 * 1.2, "heard on its side, the right: {near_left:?}");
    assert!(near_right.0 > near_right.1 * 1.2, "heard on its side, the left: {near_right:?}");
    // 300 pixels away it is quieter on both sides.
    assert!(far_left.1 < near_left.1 * 0.6 && far_left.0 < near_left.0 * 0.6, "quieter far away: {far_left:?} against {near_left:?}");
}

#[test]
fn sand_patters_as_it_lands_and_a_pile_at_rest_is_silent() {
    let (mut h, mut output) = game(Scene::Pour, Vec2::new(300.0, 60.0), |_| {});
    let mut pouring = Vec::new();
    for t in 0..180 {
        let frames = tick(&mut h, &mut output);
        // The first grains reach the floor after about a second.
        if t >= 60 {
            pouring.extend(frames.iter().map(|f| f[0] + f[1]));
        }
    }
    let poured = loudness(pouring.into_iter());
    assert!(poured > 0.0015, "the pour is heard: {poured}");
    // Once the pile is at rest, and the last sounds have ended, nothing is heard.
    let mut t = 0;
    while h.engine.world.terrain.as_ref().unwrap().awake_regions() > 0 {
        tick(&mut h, &mut output);
        t += 1;
        assert!(t < 2000, "the pile never came to rest");
    }
    for _ in 0..30 {
        tick(&mut h, &mut output);
    }
    let mut rest = Vec::new();
    for _ in 0..60 {
        rest.extend(tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]));
    }
    assert!(loudness(rest.into_iter()) < 1e-6, "a pile at rest is silent");
    assert_eq!(h.engine.audio.material_voices(), 0);
    assert_eq!(output.mixer().active(), 0);
}

/// The worst case for ten seconds, with `sounds`: the most voices the mixer had at once,
/// checking every tick that the material sounds keep to their budget.
fn most_voices(sounds: impl FnOnce(&mut MaterialSounds)) -> usize {
    let (mut h, mut output) = game(Scene::Worst, Vec2::new(320.0, 50.0), sounds);
    let mut most = 0;
    for _ in 0..600 {
        tick(&mut h, &mut output);
        let (ours, mixer) = (h.engine.audio.material_voices(), output.mixer().active());
        assert!(ours <= MATERIAL_VOICES && mixer <= MATERIAL_VOICES, "{ours} material voices, {mixer} in the mixer");
        most = most.max(mixer);
    }
    most
}

#[test]
fn everything_at_once_keeps_to_sixteen_voices() {
    let most = most_voices(|_| {});
    eprintln!("at most {most} voices");
    assert!(most >= 6, "the worst case is heard: at most {most} voices");
    // With no gap between brief sounds every group plays every tick, and the budget is
    // what holds them back.
    let most = most_voices(|ms| MaterialEvent::ALL.iter().for_each(|&k| ms.get_mut(k).unwrap().gap = 0));
    assert_eq!(most, MATERIAL_VOICES, "with no gaps the budget is reached");
}

#[test]
fn with_no_sounds_nothing_plays() {
    let (mut h, mut output) = game(Scene::Worst, Vec2::new(320.0, 50.0), |ms| *ms = MaterialSounds::default());
    for _ in 0..120 {
        let frames = tick(&mut h, &mut output);
        assert!(frames.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
        assert_eq!(output.mixer().active(), 0);
        assert_eq!(h.engine.audio.placed(), 0);
    }
}

#[test]
fn taking_a_sound_away_stops_its_loop() {
    let (mut h, mut output) = game(Scene::Plank, Vec2::new(250.0, 80.0), |_| {});
    for _ in 0..40 {
        tick(&mut h, &mut output);
    }
    assert!(h.engine.audio.material_voices() > 0, "the fire's loop plays");
    h.engine.audio.materials = MaterialSounds::default();
    // The loop fades over 50 ms; a brief sound that was playing plays to its end.
    for _ in 0..30 {
        tick(&mut h, &mut output);
    }
    assert_eq!(h.engine.audio.material_voices(), 0);
    assert_eq!(output.mixer().active(), 0);
}

/// Only the splash sound, without the loops and sounds of the terrain.
fn splash_only(ms: &mut MaterialSounds) {
    let sound = ms.splash().expect("made sounds include a splash").sound.clone();
    *ms = MaterialSounds::default().with_splash(sound);
    ms.pitch_spread = 0.0;
}

fn faller(x: f32, y: f32) -> Actor {
    Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, y)) }
}

/// An actor dropped from `y` onto the pool at `x`, heard for two seconds from `hearer` with
/// `sounds`: the loudness on the left and on the right, how many splashes were reported and
/// the most voices the material sounds held.
fn plunge(x: f32, y: f32, hearer: Vec2, sounds: impl FnOnce(&mut MaterialSounds)) -> ((f32, f32), usize, usize) {
    let (mut h, mut output) = game(Scene::Pool, hearer, sounds);
    h.engine.actors.spawn(faller(x, y)).unwrap();
    let (mut heard, mut splashes, mut most) = (Vec::new(), 0, 0);
    for _ in 0..120 {
        heard.extend(tick(&mut h, &mut output));
        splashes += h.engine.actors.splashes().len();
        most = most.max(h.engine.audio.material_voices());
    }
    ((loudness(heard.iter().map(|f| f[0])), loudness(heard.iter().map(|f| f[1]))), splashes, most)
}

#[test]
fn an_actor_that_falls_into_water_is_heard_when_a_splash_sound_is_set() {
    let (heard, splashes, most) = plunge(200.0, 40.0, Vec2::new(200.0, 60.0), splash_only);
    assert!(splashes >= 1, "the actor crossed the surface");
    assert!(heard.0 > 0.003 && heard.1 > 0.003, "the splash is heard: {heard:?}");
    assert!(most >= 1, "it holds a voice");
}

#[test]
fn an_actor_that_falls_into_water_is_silent_when_no_splash_sound_is_set() {
    let (heard, splashes, most) = plunge(200.0, 40.0, Vec2::new(200.0, 60.0), |ms| *ms = MaterialSounds::default());
    assert!(splashes >= 1, "the actor crossed the surface");
    assert_eq!(heard, (0.0, 0.0));
    assert_eq!(most, 0);
    // The terrain's own sounds, with none for the splash, do not make one.
    let (heard, _, _) = plunge(200.0, 40.0, Vec2::new(200.0, 60.0), |ms| {
        ms.remove_splash();
        *ms = MaterialSounds::default().with(MaterialEvent::Blast, Sound::from_samples(RATE, 1, vec![0.5; 100]).unwrap());
    });
    assert_eq!(heard, (0.0, 0.0));
}

#[test]
fn a_splash_at_zero_speed_makes_no_sound_and_takes_no_voice() {
    let (mut h, mut output) = game(Scene::Pool, Vec2::new(200.0, 60.0), splash_only);
    // Spawned in the water and at rest: it reports Entered on its first tick, with no speed.
    h.engine.actors.spawn(faller(200.0, 85.0)).unwrap();
    tick(&mut h, &mut output);
    let reported = h.engine.actors.splashes();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert_eq!(reported[0].vel, Vec2::ZERO);
    assert_eq!(h.engine.audio.material_voices(), 0);
    assert_eq!(output.mixer().active(), 0);
    assert_eq!(h.engine.audio.placed(), 0);
}

#[test]
fn a_faster_entry_is_louder_than_a_slower_one() {
    let at = Vec2::new(200.0, 60.0);
    let slow = plunge(200.0, 66.0, at, splash_only).0;
    let fast = plunge(200.0, 20.0, at, splash_only).0;
    let (slow, fast) = (slow.0 + slow.1, fast.0 + fast.1);
    eprintln!("slow {slow}, fast {fast}");
    assert!(slow > 0.0005, "a slow entry is still heard: {slow}");
    assert!(fast > slow * 1.3, "a fast entry is louder: {fast} against {slow}");
}

#[test]
fn a_splash_is_heard_on_its_side_and_quieter_far_away() {
    let right = plunge(280.0, 40.0, Vec2::new(200.0, 60.0), splash_only).0;
    let left = plunge(120.0, 40.0, Vec2::new(200.0, 60.0), splash_only).0;
    assert!(right.1 > right.0 * 1.2, "a splash to the right is heard on the right: {right:?}");
    assert!(left.0 > left.1 * 1.2, "a splash to the left is heard on the left: {left:?}");
    let far = plunge(280.0, 40.0, Vec2::new(40.0, 60.0), splash_only).0;
    assert!(far.0 + far.1 < (right.0 + right.1) * 0.6, "quieter far away: {far:?} against {right:?}");
}

#[test]
fn many_splashes_in_one_tick_keep_to_the_voice_budget() {
    let drop_crowd = |gap: u32| {
        let (mut h, mut output) = game(Scene::Pool, Vec2::new(200.0, 60.0), |ms| {
            splash_only(ms);
            ms.splash_mut().unwrap().gap = gap;
        });
        for i in 0..40 {
            h.engine.actors.spawn(faller(110.0 + i as f32 * 4.5, 40.0)).unwrap();
        }
        let (mut most, mut crossed) = (0, 0);
        for _ in 0..120 {
            tick(&mut h, &mut output);
            crossed = crossed.max(h.engine.actors.splashes().len());
            let (ours, mixer) = (h.engine.audio.material_voices(), output.mixer().active());
            assert!(ours <= MATERIAL_VOICES && mixer <= MATERIAL_VOICES, "{ours} material voices, {mixer} in the mixer");
            most = most.max(mixer);
        }
        assert!(crossed > MATERIAL_VOICES, "more splashes than voices in one tick: {crossed}");
        most
    };
    assert_eq!(drop_crowd(0), MATERIAL_VOICES, "with no gap the budget is what holds them back");
    assert_eq!(drop_crowd(2), 1, "with the engine's gap a crowd is one splash");
}

#[test]
fn the_made_sounds_include_a_splash_and_the_default_has_none() {
    let made = MaterialSounds::made();
    let splash = made.splash().expect("made() sets a splash sound");
    assert!(splash.sound.frames() > 0);
    assert!(MaterialSounds::default().splash().is_none());
}

fn tone(hz: f32) -> Sound {
    Sound::from_samples(RATE, 1, (0..RATE).map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin()).collect()).unwrap()
}

fn tone_amount(samples: &[f32], hz: f32) -> f32 {
    let w = hz * std::f32::consts::TAU / RATE as f32;
    let (re, im) = samples.iter().enumerate().fold((0.0f64, 0.0f64), |(re, im), (i, &x)| (re + (x * (w * i as f32).cos()) as f64, im + (x * (w * i as f32).sin()) as f64));
    (2.0 * (re * re + im * im).sqrt() / samples.len().max(1) as f64) as f32
}

fn rendered(scene: Scene, hearer: Vec2, sounds: impl FnOnce(&mut MaterialSounds)) -> Vec<f32> {
    let (mut h, mut output) = game(scene, hearer, sounds);
    let mut heard = Vec::new();
    for t in 0..100 {
        let frames = tick(&mut h, &mut output);
        if t >= 20 {
            heard.extend(frames.iter().map(|f| f[0] + f[1]));
        }
    }
    heard
}

fn marked_flows(ms: &mut MaterialSounds) {
    *ms = MaterialSounds::default().with(MaterialEvent::Flowed, tone(1800.0)).with((MaterialEvent::Flowed, Material::Lava), tone(300.0));
    ms.pitch_spread = 0.0;
}

#[test]
fn moving_lava_and_water_play_their_own_sounds() {
    let hearer = Vec2::new(250.0, 60.0);
    let lava = rendered(Scene::LavaRiver, hearer, marked_flows);
    let water = rendered(Scene::WaterRiver, hearer, marked_flows);
    let both = rendered(Scene::Rivers, hearer, marked_flows);
    let at = |samples: &[f32]| (tone_amount(samples, 300.0), tone_amount(samples, 1800.0));
    let (lava_low, lava_high) = at(&lava);
    let (water_low, water_high) = at(&water);
    let (both_low, both_high) = at(&both);
    eprintln!("lava {lava_low:.4} {lava_high:.4}; water {water_low:.4} {water_high:.4}; both {both_low:.4} {both_high:.4}");
    assert!(lava_low > 0.003 && lava_high < lava_low * 0.1, "lava plays its own sound only: {lava_low} {lava_high}");
    assert!(water_high > 0.003 && water_low < water_high * 0.1, "water plays the kind's sound only: {water_low} {water_high}");
    assert!(both_low > 0.003 && both_high > 0.003, "both are heard at once: {both_low} {both_high}");

}

fn frames_of(sound: &Sound) -> Vec<f32> {
    let mut mixer = Mixer::new(sound.rate());
    mixer.play(Play::new(sound));
    let mut out = vec![0.0; sound.frames() * 2];
    mixer.render(&mut out);
    out.chunks(2).map(|lr| lr[0]).collect()
}

fn flows_heard(scene: Scene) -> (Vec<Vec<f32>>, Vec<Vec<(u64, f64)>>) {
    let (mut h, mut output) = game(scene, Vec2::new(250.0, 60.0), |ms| {
        for kind in MaterialEvent::ALL.into_iter().filter(|&k| k != MaterialEvent::Flowed) {
            ms.remove(kind);
        }
        ms.remove_splash();
        ms.pitch_spread = 0.0;
    });
    let (mut heard, mut voices) = (Vec::new(), Vec::new());
    for _ in 0..100 {
        heard.push(tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]).collect());
        voices.push((1..2000).filter_map(|id| output.mixer().position(VoiceId(id)).map(|pos| (id, pos))).collect());
    }
    (heard, voices)
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn least_squares_gains(streams: &[Vec<f64>], target: &[f64]) -> Vec<f64> {
    match streams {
        [] => vec![],
        [a] => vec![dot(a, target) / dot(a, a)],
        [a, b] => {
            let (aa, ab, bb, at, bt) = (dot(a, a), dot(a, b), dot(b, b), dot(a, target), dot(b, target));
            let d = aa * bb - ab * ab;
            vec![(at * bb - bt * ab) / d, (bt * aa - at * ab) / d]
        }
        _ => panic!("more voices than the two loops of a kind"),
    }
}

fn share_left_after_fitting(heard: &[Vec<f32>], voices: &[Vec<(u64, f64)>], samples: &[f32]) -> f64 {
    let len = samples.len() as f64;
    let (mut left, mut energy) = (0.0f64, 0.0f64);
    for t in 20..heard.len() {
        let streams: Vec<Vec<f64>> = voices[t]
            .iter()
            .map(|&(id, end)| {
                let start = voices[t - 1].iter().find(|v| v.0 == id).map_or(0.0, |v| v.1);
                let step = (end - start).rem_euclid(len) / TICK as f64;
                (0..TICK)
                    .map(|i| {
                        let at = (start + step * i as f64).rem_euclid(len);
                        let (a, mix) = (at as usize, at.fract());
                        let (x, y) = (samples[a] as f64, samples[(a + 1) % samples.len()] as f64);
                        x + (y - x) * mix
                    })
                    .collect()
            })
            .collect();
        let target: Vec<f64> = heard[t].iter().map(|&x| x as f64).collect();
        energy += target.iter().map(|x| x * x).sum::<f64>();
        let gains = least_squares_gains(&streams, &target);
        left += (0..TICK).map(|i| (target[i] - streams.iter().zip(&gains).map(|(s, g)| s[i] * g).sum::<f64>()).powi(2)).sum::<f64>();
    }
    left / energy
}

#[test]
fn each_flowing_loop_is_its_made_sound_read_at_the_loops_pitch() {
    let made = MaterialSounds::made();
    let lava_glug = frames_of(&made.get((MaterialEvent::Flowed, Material::Lava)).unwrap().sound);
    let water_babble = frames_of(&made.get(MaterialEvent::Flowed).unwrap().sound);
    let (lava, lava_voices) = flows_heard(Scene::LavaRiver);
    let (water, water_voices) = flows_heard(Scene::WaterRiver);
    assert!(!lava_voices[50].is_empty() && !water_voices[50].is_empty(), "both flows are heard");
    let (lava_as_lava, lava_as_water) = (share_left_after_fitting(&lava, &lava_voices, &lava_glug), share_left_after_fitting(&lava, &lava_voices, &water_babble));
    let (water_as_water, water_as_lava) = (share_left_after_fitting(&water, &water_voices, &water_babble), share_left_after_fitting(&water, &water_voices, &lava_glug));
    eprintln!("left unexplained: lava as lava {lava_as_lava:.6}, as water {lava_as_water:.6}; water as water {water_as_water:.6}, as lava {water_as_lava:.6}");
    assert!(lava_as_lava < 0.01 && lava_as_water > 0.5, "lava's loop is the made lava flow: {lava_as_lava} against {lava_as_water}");
    assert!(water_as_water < 0.01 && water_as_lava > 0.5, "water's loop is the made water flow: {water_as_water} against {water_as_lava}");
}

fn marked_splashes(ms: &mut MaterialSounds) {
    *ms = MaterialSounds::default().with_splash(tone(400.0)).with_splash_in(Material::Lava, tone(120.0));
    ms.pitch_spread = 0.0;
    ms.splash_mut().unwrap().gap = 0;
    ms.splash_in_mut(Material::Lava).unwrap().gap = 0;
}

fn plunged(x: f32) -> (f32, f32) {
    let (mut h, mut output) = game(Scene::TwoPools, Vec2::new(x, 60.0), marked_splashes);
    h.engine.actors.spawn(faller(x, 40.0)).unwrap();
    let mut heard = Vec::new();
    let mut splashes = 0;
    for _ in 0..120 {
        heard.extend(tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]));
        splashes += h.engine.actors.splashes().len();
    }
    assert!(splashes >= 1, "the actor crossed the surface");
    (tone_amount(&heard, 400.0), tone_amount(&heard, 120.0))
}

#[test]
fn a_splash_in_lava_is_not_a_splash_in_water() {
    let (water_any, water_lava) = plunged(200.0);
    let (lava_any, lava_lava) = plunged(440.0);
    eprintln!("into water: {water_any:.4} {water_lava:.4}; into lava: {lava_any:.4} {lava_lava:.4}");
    assert!(water_any > 0.002 && water_lava < water_any * 0.1, "water plays the splash for any liquid: {water_any} {water_lava}");
    assert!(lava_lava > 0.002 && lava_any < lava_lava * 0.1, "lava plays its own: {lava_any} {lava_lava}");

    let made = MaterialSounds::made();
    let (heavy, plain) = (made.splash_in(Material::Lava).expect("made lava splash"), made.splash().unwrap());
    assert!(heavy.sound.frames() != plain.sound.frames() || heavy.volume != plain.volume);
    assert!(made.splash_heard_as(Material::Water).unwrap().sound.frames() == plain.sound.frames());
}

#[test]
fn a_loop_whose_group_changes_sound_falls_away_while_the_new_one_plays() {
    const CHANGE: usize = 50;
    const MOST_TICKS_FALLING: usize = 10;
    const FADE_TICKS: usize = 3;
    let hearer = Vec2::new(250.0, 60.0);
    let (mut h, mut output) = game(Scene::LavaRiver, hearer, marked_flows);
    let mut ticks = Vec::new();
    for t in 0..80 {
        if t == CHANGE {
            h.engine.audio.materials.remove((MaterialEvent::Flowed, Material::Lava));
        }
        let mono: Vec<f32> = tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]).collect();
        ticks.push((tone_amount(&mono, 300.0), tone_amount(&mono, 1800.0), h.engine.audio.material_voices()));
        assert!(h.engine.audio.material_voices() <= MATERIAL_VOICES);
    }
    for (t, (old, new, voices)) in ticks.iter().enumerate().skip(46).take(18) {
        eprintln!("tick {t}: lava's sound {old:.4}, the kind's {new:.4}, voices {voices}");
    }
    let steady = ticks[CHANGE - 1].0;
    assert!(steady > 0.1 && ticks[CHANGE - 1].1 < 0.001, "before the change only lava's sound plays: {:?}", ticks[CHANGE - 1]);
    for t in CHANGE..80 {
        assert!(ticks[t].1 > steady * 0.5, "tick {t}: the kind's sound plays from the change on: {:?}", ticks[t]);
        assert!(ticks[t].0 <= ticks[t - 1].0 + 1e-4, "tick {t}: lava's sound only falls: {:?}", ticks[t]);
    }
    let overlap = CHANGE + 4;
    assert!(ticks[overlap].0 > steady * 0.2 && ticks[overlap].2 == 2, "four ticks on, the lava loop still falls beside the new one: {:?}", ticks[overlap]);
    let gone = CHANGE + MOST_TICKS_FALLING + FADE_TICKS;
    assert!(ticks[gone].0 < 1e-4, "it is gone once it has fallen and faded: {:?}", ticks[gone]);
    assert_eq!(ticks[70].2, 1, "one loop is left");
}

#[test]
fn the_made_sounds_are_909560_bytes_of_samples_and_turning_them_on_and_off_is_idempotent() {
    let made = MaterialSounds::made();
    let kinds: usize = MaterialEvent::ALL.iter().map(|&k| made.get(k).map_or(0, |s| s.sound.frames())).sum();
    let by_material = made.get((MaterialEvent::Flowed, Material::Lava)).unwrap().sound.frames();
    let splashes = made.splash().unwrap().sound.frames() + made.splash_in(Material::Lava).unwrap().sound.frames();
    assert_eq!((kinds + by_material + splashes) * 4, 909_560);

    let mut ms = MaterialSounds::made();
    ms.set_made(true);
    assert_eq!(ms.get(MaterialEvent::Burning).map(|s| s.sound.frames()), made.get(MaterialEvent::Burning).map(|s| s.sound.frames()));
    let own = tone(500.0);
    ms.set(MaterialEvent::Burning, own);
    ms.set_made(true);
    assert_eq!(ms.get(MaterialEvent::Burning).unwrap().sound.frames(), RATE as usize, "a sound the game set is not replaced");
    ms.set_made(false);
    ms.set_made(false);
    assert!(ms.get(MaterialEvent::Flowed).is_none() && ms.get((MaterialEvent::Flowed, Material::Lava)).is_none() && ms.splash().is_none());
    assert_eq!(ms.get(MaterialEvent::Burning).unwrap().sound.frames(), RATE as usize, "and is kept when the made ones go");
}

fn lava_heard(sounds: impl FnOnce(&mut MaterialSounds)) -> (Vec<f32>, usize) {
    let (mut h, mut output) = game(Scene::LavaPourAndPool, Vec2::new(250.0, 60.0), sounds);
    h.engine.actors.spawn(faller(440.0, 40.0)).unwrap();
    let (mut heard, mut most, mut splashes) = (Vec::new(), 0, 0);
    for _ in 0..120 {
        heard.extend(tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]));
        splashes += h.engine.actors.splashes().len();
        most = most.max(h.engine.audio.material_voices());
    }
    assert!(splashes >= 1, "the actor crossed the lava's surface");
    (heard, most)
}

#[test]
fn removing_every_kind_and_the_splash_from_the_made_sounds_silences_lava_too() {
    let (heard, most) = lava_heard(|ms| {
        for kind in MaterialEvent::ALL {
            ms.remove(kind);
        }
        ms.remove_splash();
    });
    assert_eq!(most, 0, "no material voice is held");
    assert!(heard.iter().all(|&x| x == 0.0), "nothing is heard: {}", loudness(heard.iter().copied()));
}

#[test]
fn a_flow_and_splash_sound_set_by_kind_over_the_made_sounds_is_what_lava_plays() {
    let (heard, _) = lava_heard(|ms| {
        ms.set(MaterialEvent::Flowed, tone(1800.0));
        ms.set_splash(tone(900.0));
        ms.pitch_spread = 0.0;
    });
    let (flow, splash) = (tone_amount(&heard, 1800.0), tone_amount(&heard, 900.0));
    assert!(flow > 0.05, "flowing lava plays the game's flow sound: {flow}");
    assert!(splash > 0.002, "the splash into lava plays the game's splash sound: {splash}");
}

#[test]
fn a_kind_level_change_replaces_the_made_sound_of_a_material_and_keeps_the_games_own() {
    let mut ms = MaterialSounds::made();
    ms.get_mut(MaterialEvent::Flowed).unwrap().volume = 0.0;
    ms.splash_mut().unwrap().volume = 0.0;
    assert_eq!(ms.heard_as(MaterialEvent::Flowed, Material::Lava).unwrap().volume, 0.0, "lava flows as the kind now does");
    assert_eq!(ms.splash_heard_as(Material::Lava).unwrap().volume, 0.0, "a splash in lava is the splash now set");

    let mut ms = MaterialSounds::made();
    ms.set(MaterialEvent::Flowed, tone(1800.0));
    ms.set_made(true);
    assert_eq!(ms.heard_as(MaterialEvent::Flowed, Material::Lava).unwrap().sound.frames(), RATE as usize, "turning the made sounds on again does not bring lava's back over the game's");

    let mut ms = MaterialSounds::made();
    ms.set((MaterialEvent::Flowed, Material::Lava), tone(300.0));
    ms.get_mut((MaterialEvent::Flowed, Material::Lava)).unwrap().volume = 0.33;
    ms.remove(MaterialEvent::Flowed);
    ms.set(MaterialEvent::Flowed, tone(1800.0));
    assert_eq!(ms.heard_as(MaterialEvent::Flowed, Material::Lava).unwrap().volume, 0.33, "a sound the game gave a material stays");
}

#[test]
fn a_kind_sound_changed_through_get_mut_stays_the_games_when_the_made_sounds_are_turned_on_or_off() {
    let tuned = |ms: &mut MaterialSounds| {
        ms.get_mut(MaterialEvent::Flowed).unwrap().volume = 0.0;
        ms.splash_mut().unwrap().volume = 0.0;
    };
    let (alone, _) = lava_heard(tuned);
    let (on, _) = lava_heard(|ms| {
        tuned(ms);
        ms.set_made(true);
    });
    let (off_on, _) = lava_heard(|ms| {
        tuned(ms);
        ms.set_made(false);
        ms.set_made(true);
    });
    assert!(on == alone, "turning the made sounds on brings back no lava sound: {} against {}", loudness(on.iter().copied()), loudness(alone.iter().copied()));
    assert!(off_on == alone, "turning them off and on keeps the changed kind: {} against {}", loudness(off_on.iter().copied()), loudness(alone.iter().copied()));

    let mut ms = MaterialSounds::made();
    tuned(&mut ms);
    ms.set_made(false);
    assert_eq!((ms.get(MaterialEvent::Flowed).map(|s| s.volume), ms.splash().map(|s| s.volume)), (Some(0.0), Some(0.0)), "turning them off keeps the changed kind");
    assert!(ms.get(MaterialEvent::Burning).is_none(), "and takes the rest away");
}

struct FlowTick {
    voices_started: u64,
    voices_held: usize,
    lava: f32,
    nearest: Option<Material>,
}

fn flows_tick_by_tick(scene: Scene, hearer: Vec2) -> Vec<FlowTick> {
    let (mut h, mut output) = game(scene, hearer, marked_flows);
    let silent = Sound::from_samples(RATE, 1, vec![0.0; 16]).unwrap();
    let mut last = h.engine.audio.play(Play::new(&silent).volume(0.0)).0;
    let mut rows = Vec::new();
    for _ in 0..150 {
        let mono: Vec<f32> = tick(&mut h, &mut output).iter().map(|f| f[0] + f[1]).collect();
        let probe = h.engine.audio.play(Play::new(&silent).volume(0.0)).0;
        let groups = h.engine.world.terrain.as_ref().unwrap().events().groups(MaterialEvent::Flowed);
        let nearest = groups.iter().min_by(|a, b| a.middle.distance(hearer).total_cmp(&b.middle.distance(hearer))).map(|g| g.material);
        rows.push(FlowTick { voices_started: probe - last - 1, voices_held: h.engine.audio.material_voices(), lava: tone_amount(&mono, 300.0), nearest });
        last = probe;
    }
    rows
}

#[test]
fn a_group_whose_material_flips_beside_another_flow_keeps_its_loop() {
    let hearer = Vec2::new(150.0, 60.0);
    let alone = flows_tick_by_tick(Scene::SideBySide, hearer);
    let beside = flows_tick_by_tick(Scene::SideBySideAndFar, hearer);
    let flips = beside.windows(2).filter(|w| w[0].nearest.is_some() && w[1].nearest.is_some() && w[0].nearest != w[1].nearest).count();
    let summary = |rows: &[FlowTick]| (rows.iter().map(|r| r.voices_started).sum::<u64>(), rows.iter().map(|r| r.voices_held).max().unwrap(), rows.iter().map(|r| r.lava).fold(0.0f32, f32::max));
    let ((starts_alone, most_alone, lava_alone), (starts, most, lava)) = (summary(&alone), summary(&beside));
    eprintln!("alone: {starts_alone} loops started, at most {most_alone} voices, lava up to {lava_alone:.4}; beside a far flow: {starts}, {most}, {lava:.4}; the near group's material flips {flips} times");
    assert!(flips >= 30, "the near group's material flips from tick to tick: {flips}");
    assert!(starts <= starts_alone + 2, "the far flow's loop and at most one change of the near loop start: {starts} against {starts_alone}");
    assert!(most <= 3, "no loops pile up: {most} voices");
    assert!(lava <= lava_alone * 1.01, "lava's sound is no louder than one loop of it: {lava} against {lava_alone}");
}
