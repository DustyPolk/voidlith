#![cfg(all(feature = "audio", feature = "lua"))]

use voidlith::audio::{AudioOutput, MaterialSounds};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::events::MaterialEvent;

const RATE: u32 = 48_000;
const TICK: usize = 800;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 1];
const LAVA: [u8; 4] = [240, 100, 30, 1];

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

fn ground(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 90..) => Some((ROCK, Material::Rock)),
        (300..340, 87..90) => Some((WOOD, Material::Wood)),
        _ => None,
    }
}

fn game(script: &str) -> (HeadlessGame<Empty>, AudioOutput) {
    let mut cfg = Config::new("material_sound_lua");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    let output = h.engine.audio.connect_offline(RATE);
    h.engine.world.create_terrain(640, 96, Vec2::ZERO, 10).generate_materials(ground);
    h.engine.audio.set_listener(Vec2::new(250.0, 60.0));
    h.engine.scripts.load_source("driver", script).unwrap();
    h.engine.ctx().spawn_scripted("driver", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
    (h, output)
}

fn tone(hz: f32) -> Sound {
    Sound::from_samples(RATE, 1, (0..RATE).map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin()).collect()).unwrap()
}

fn tone_amount(samples: &[f32], hz: f32) -> f32 {
    let w = hz * std::f32::consts::TAU / RATE as f32;
    let (re, im) = samples.iter().enumerate().fold((0.0f64, 0.0f64), |(re, im), (i, &x)| (re + (x * (w * i as f32).cos()) as f64, im + (x * (w * i as f32).sin()) as f64));
    (2.0 * (re * re + im * im).sqrt() / samples.len().max(1) as f64) as f32
}

fn loudness(samples: &[f32]) -> f32 {
    (samples.iter().map(|&x| (x * x) as f64).sum::<f64>() / samples.len().max(1) as f64).sqrt() as f32
}

fn tick(h: &mut HeadlessGame<Empty>, output: &mut AudioOutput) -> Vec<f32> {
    h.step();
    let mut out = vec![0.0; TICK * 2];
    output.render(&mut out);
    out.chunks(2).map(|lr| lr[0] + lr[1]).collect()
}

fn pour_and_hear(h: &mut HeadlessGame<Empty>, output: &mut AudioOutput, rgba: [u8; 4], material: Material) -> Vec<f32> {
    let mut heard = Vec::new();
    for t in 0..100 {
        if t < 60 {
            h.engine.world.terrain.as_mut().unwrap().paint_material(Vec2::new(150.5, 50.0), 1.5, rgba, material);
        }
        let frames = tick(h, output);
        if t >= 20 {
            heard.extend(frames);
        }
    }
    heard
}

#[test]
fn lua_sets_a_materials_sound() {
    let script = "return { update = function(self)
        if time.tick() == 0 then
            audio.materials(true)
            audio.material_sound('flowed', 'glug', { material = 'lava' })
        end
    end }";
    let sounds = |h: &mut HeadlessGame<Empty>| {
        h.engine.audio.add("glug", tone(300.0));
        h.engine.audio.materials.pitch_spread = 0.0;
    };
    let (mut h, mut output) = game(script);
    sounds(&mut h);
    let lava = pour_and_hear(&mut h, &mut output, LAVA, Material::Lava);
    assert!(h.engine.scripts.take_errors().is_empty());
    let set = h.engine.audio.materials.get((MaterialEvent::Flowed, Material::Lava)).expect("the script set lava's flow");
    assert_eq!(set.sound.frames() as u32, RATE, "it is the script's sound, not the engine's");
    assert!(tone_amount(&lava, 300.0) > 0.003, "lava plays the script's sound: {}", tone_amount(&lava, 300.0));

    let (mut h, mut output) = game(script);
    sounds(&mut h);
    let water = pour_and_hear(&mut h, &mut output, WATER, Material::Water);
    assert!(loudness(&water) > 0.001, "water is heard");
    assert!(tone_amount(&water, 300.0) < tone_amount(&lava, 300.0) * 0.05, "water does not play the script's sound: {} against {}", tone_amount(&water, 300.0), tone_amount(&lava, 300.0));
    assert!(h.engine.audio.materials.get(MaterialEvent::Flowed).is_some(), "the made water sound is there");

    let script = "return { update = function(self)
        local t = time.tick()
        if t == 0 then
            audio.materials(true)
            audio.material_sound('flowed', 'glug', { material = 'lava', volume = 0.5, full = 90, least = 2, gap = 3 })
        elseif t == 30 then
            audio.material_sound('flowed', nil, { material = 'lava' })
        end
    end }";
    let (mut h, mut output) = game(script);
    sounds(&mut h);
    for _ in 0..10 {
        tick(&mut h, &mut output);
    }
    let set = h.engine.audio.materials.get((MaterialEvent::Flowed, Material::Lava)).unwrap();
    assert_eq!((set.volume, set.full, set.least, set.gap), (0.5, 90, 2, 3));
    for _ in 0..30 {
        tick(&mut h, &mut output);
    }
    assert!(h.engine.audio.materials.get((MaterialEvent::Flowed, Material::Lava)).is_none());
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn lua_turns_the_made_sounds_on_and_off() {
    let (mut h, mut output) = game(
        "return { update = function(self)
            local t = time.tick()
            if t == 0 then audio.materials(true) end
            if t == 90 then audio.materials(false) end
        end }",
    );
    h.engine.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(301.0, 88.0), 1.5);
    let mut on = Vec::new();
    let mut off = Vec::new();
    for t in 0..160 {
        let frames = tick(&mut h, &mut output);
        match t {
            30..90 => on.extend(frames),
            125.. => off.extend(frames),
            _ => {}
        }
        if t == 89 {
            assert!(h.engine.audio.material_voices() > 0, "the fire's loop plays while the sounds are on");
        }
    }
    assert!(loudness(&on) > 0.005, "the fire is heard while on: {}", loudness(&on));
    assert!(off.iter().all(|&x| x == 0.0), "nothing is heard after off");
    assert_eq!(h.engine.audio.material_voices(), 0);
    assert!(!MaterialSounds::made().get(MaterialEvent::Burning).is_none(), "the made set has a fire");
    assert!(h.engine.audio.materials.get(MaterialEvent::Burning).is_none(), "off took the made sounds away");
    assert!(h.engine.scripts.take_errors().is_empty());
}

#[test]
fn lua_plays_a_material_sound_at_a_place() {
    let (mut h, mut output) = game(
        "return { update = function(self)
            local t = time.tick()
            if t == 0 then audio.materials(true) end
            if t == 5 then
                local handle = audio.play_material('landed', vec2(120, 80), { material = 'sand' })
                assert(handle ~= nil, 'a landing sound was played')
            end
        end }",
    );
    h.engine.audio.materials.pitch_spread = 0.0;
    let mut heard = Vec::new();
    for t in 0..20 {
        let frames = tick(&mut h, &mut output);
        heard.push((t, loudness(&frames)));
        if t == 4 {
            assert_eq!(h.engine.audio.material_voices(), 0);
        }
        if t == 5 {
            assert_eq!(h.engine.audio.material_voices(), 1, "one voice, held once");
        }
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    assert!(heard.iter().filter(|(t, _)| *t < 5).all(|&(_, l)| l == 0.0), "silent before");
    assert!(heard.iter().any(|&(t, l)| t >= 5 && l > 0.001), "the landing is heard: {heard:?}");
    assert_eq!(heard.last().unwrap().1, 0.0, "and it plays once");
}

fn errors_of(call: &str) -> Vec<String> {
    let (mut h, mut output) = game(&format!("return {{ update = function(self) if time.tick() == 1 then {call} end end }}"));
    h.engine.audio.add("known", tone(200.0));
    for _ in 0..3 {
        tick(&mut h, &mut output);
    }
    h.engine.scripts.take_errors()
}

#[test]
fn lua_names_what_is_wrong_in_a_material_sound_call() {
    let cheese = errors_of("audio.play_material('landed', vec2(120, 80), { material = 'cheese' })");
    assert!(cheese.iter().any(|e| e.contains("no material named 'cheese'")), "{cheese:?}");
    let melted = errors_of("audio.play_material('melted', vec2(120, 80))");
    assert!(melted.iter().any(|e| e.contains("'melted'") && e.contains("caught_fire") && e.contains("splash")), "{melted:?}");
    let sound = errors_of("audio.material_sound('flowed', 'unheard-of', { material = 'lava' })");
    assert!(sound.iter().any(|e| e.contains("no sound named 'unheard-of'")), "{sound:?}");
    let kind = errors_of("audio.material_sound('melted', 'known')");
    assert!(kind.iter().any(|e| e.contains("'melted'")), "{kind:?}");
    let bad_material = errors_of("audio.material_sound('flowed', 'known', { material = 'cheese' })");
    assert!(bad_material.iter().any(|e| e.contains("'cheese'")), "{bad_material:?}");
    assert!(errors_of("audio.material_sound('flowed', 'known', { material = 'lava' })").is_empty());
}

#[test]
fn lua_nil_for_every_kind_after_the_made_sounds_silences_lava_too() {
    let (mut h, mut output) = game(
        "return { update = function(self)
            if time.tick() == 0 then
                audio.materials(true)
                for _, kind in ipairs({ 'caught_fire', 'burning', 'flowed', 'landed', 'boiled', 'froze', 'dissolved', 'blast', 'splash' }) do
                    audio.material_sound(kind, nil)
                end
            end
        end }",
    );
    let lava = pour_and_hear(&mut h, &mut output, LAVA, Material::Lava);
    assert!(h.engine.scripts.take_errors().is_empty());
    let left = &h.engine.audio.materials;
    assert!(left.heard_as(MaterialEvent::Flowed, Material::Lava).is_none() && left.splash_heard_as(Material::Lava).is_none(), "no sound is left for lava");
    assert!(lava.iter().all(|&x| x == 0.0), "flowing lava is not heard: {}", loudness(&lava));
    assert_eq!(h.engine.audio.material_voices(), 0);
}
