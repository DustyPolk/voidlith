//! What a burning actor looks like and does (SPEC.md section 15.4): fire
//! passing to the actors it touches, the ground under it catching, flames and smoke, its
//! light, its sprite's tint and the charred look after, and the crackle event.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::assets::SpriteSheet;
use voidlith::gfx::Gi;
use voidlith::sim::actors::{Sensed, SensedEvent};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const GRASS: [u8; 4] = [60, 140, 50, 255];

#[derive(Clone, Default)]
struct Look {
    seen: Vec<SensedEvent>,
}

impl Look {
    fn init(_: &mut Ctx) -> Self {
        Look::default()
    }
}

impl Game for Look {
    fn update(&mut self, ctx: &mut Ctx) {
        self.seen.extend_from_slice(ctx.actors.sensed());
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

impl Look {
    fn count(&self, actor: ActorId, what: Sensed) -> usize {
        self.seen.iter().filter(|e| e.actor == actor && e.what == what).count()
    }
}

fn game() -> HeadlessGame<Look> {
    let mut cfg = Config::new("burning look");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 1024, max_particles: 8192, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Look::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    h
}

/// A cave: rock all round a tunnel from row 30 to row 70, a floor of grass four rows deep
/// whose top is row 66, and a dark back wall.
fn cave(h: &mut HeadlessGame<Look>) {
    let t = h.engine.world.create_terrain(160, 90, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (4..156, 30..66) => None,
        (4..156, 66..70) => Some((GRASS, Material::Grass)),
        _ => Some((ROCK, Material::Rock)),
    });
    h.engine.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([70, 64, 60]));
}

fn held(x: f32, y: f32, flammability: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, flammability, ..Actor::at(Vec2::new(x, y)) }
}

fn burning(h: &HeadlessGame<Look>, a: ActorId) -> bool {
    h.engine.actors.get(a).unwrap().burn.burning()
}

#[test]
fn fire_passes_to_an_actor_that_touches_a_burning_one_and_not_to_flammability_zero() {
    let mut h = game();
    let torch = h.engine.actors.spawn(held(40.0, 20.0, 1.0)).unwrap();
    let touching = h.engine.actors.spawn(held(46.0, 20.0, 0.3)).unwrap();
    let fireproof = h.engine.actors.spawn(held(34.0, 20.0, 0.0)).unwrap();
    let apart = h.engine.actors.spawn(held(70.0, 20.0, 1.0)).unwrap();
    h.engine.actors.burn_look.spread_every = 0;
    h.engine.actors.ignite(torch, 1000);
    let mut caught = None;
    for tick in 0..120 {
        h.step();
        if caught.is_none() && burning(&h, touching) {
            caught = Some(tick);
        }
    }
    assert!(caught.is_some(), "the actor overlapping the burning one caught");
    assert!(!burning(&h, fireproof) && !burning(&h, apart), "not the fireproof one, nor the one that does not touch");
    assert_eq!(h.engine.game.count(touching, Sensed::Ignited), 1);
    // And on from it: the second sets alight a third that touches only it.
    let third = h.engine.actors.spawn(held(52.0, 20.0, 1.0)).unwrap();
    for _ in 0..10 {
        h.step();
    }
    assert!(burning(&h, third));
}

#[test]
fn a_burning_actor_sets_the_grass_under_it_alight_and_crackles() {
    let mut h = game();
    cave(&mut h);
    let a = h.engine.actors.spawn(held(40.0, 66.0, 1.0)).unwrap();
    h.engine.actors.ignite(a, 1000);
    let burning_grass = |h: &HeadlessGame<Look>| (30..50).filter(|&x| h.engine.world.terrain.as_ref().unwrap().material_at(x, 66) == Some(Material::BurningGrass)).count();
    assert_eq!(burning_grass(&h), 0);
    for _ in 0..16 {
        h.step();
    }
    assert!(burning_grass(&h) > 0, "the grass under its feet caught within a quarter of a second");
    for _ in 0..44 {
        h.step();
    }
    // Sixty ticks of fire: a crackle every twenty.
    assert_eq!(h.engine.game.count(a, Sensed::Crackled), 2, "events seen by the update of tick 60");
    // With the spreading and the crackle turned off, neither.
    let mut h = game();
    cave(&mut h);
    h.engine.actors.burn_look.spread_every = 0;
    h.engine.actors.burn_look.crackle_every = 0;
    let a = h.engine.actors.spawn(held(40.0, 66.0, 1.0)).unwrap();
    h.engine.actors.ignite(a, 1000);
    for _ in 0..60 {
        h.step();
    }
    assert_eq!((burning_grass(&h), h.engine.game.count(a, Sensed::Crackled)), (0, 0));
    // With a spread heat, the ground under its feet is heated too: here bare rock.
    let mut h = game();
    h.engine.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 66).then_some((ROCK, Material::Rock)));
    h.engine.actors.burn_look.spread_heat = 60;
    let a = h.engine.actors.spawn(held(40.0, 66.0, 1.0)).unwrap();
    let heat = |h: &HeadlessGame<Look>| h.engine.world.terrain.as_ref().unwrap().contact(Vec2::new(38.0, 66.0), Vec2::new(42.0, 68.0)).heat;
    let cold = heat(&h);
    h.engine.actors.ignite(a, 1000);
    for _ in 0..16 {
        h.step();
    }
    assert!(heat(&h) > cold + 20, "heated from {cold} to {}", heat(&h));
}

#[test]
fn flames_and_smoke_rise_from_a_burning_actor_and_none_from_others() {
    let mut h = game();
    let a = h.engine.actors.spawn(held(40.0, 50.0, 1.0)).unwrap();
    h.engine.actors.spawn(held(100.0, 50.0, 1.0)).unwrap();
    for _ in 0..10 {
        h.step();
    }
    assert!(h.engine.renderer.read_particles().is_empty(), "nothing burns, so nothing is spawned");
    h.engine.actors.ignite(a, 1000);
    for _ in 0..30 {
        h.step();
    }
    let ps = h.engine.renderer.read_particles();
    let (flames, smoke) = (ps.iter().filter(|p| p.kind == 24).count(), ps.iter().filter(|p| p.kind == 25).count());
    assert!(flames > 5 && smoke > 2, "{flames} flames and {smoke} smoke");
    // They come from round its box, not from the actor that does not burn.
    assert!(ps.iter().all(|p| p.pos.x < 70.0), "all near the burning actor");
    assert!(ps.iter().filter(|p| p.kind == 24).all(|p| p.vel.y < 0.0), "flames rise");
    // Turned off, none.
    h.engine.actors.burn_look.flames = false;
    for _ in 0..120 {
        h.step();
    }
    assert!(h.engine.renderer.read_particles().is_empty());
}

/// The final image's brightness summed over a box.
fn brightness(img: &(u32, u32, Vec<u8>), x0: u32, y0: u32, x1: u32, y1: u32) -> u64 {
    let mut sum = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * img.0 + x) * 4) as usize;
            sum += img.2[i] as u64 + img.2[i + 1] as u64 + img.2[i + 2] as u64;
        }
    }
    sum
}

#[test]
fn a_burning_actor_lights_a_dark_cave_and_goes_charred_after() {
    let mut h = game();
    cave(&mut h);
    h.engine.renderer.settings.lighting = true;
    h.engine.renderer.settings.ambient = Color::linear(0.01, 0.01, 0.012);
    h.engine.renderer.settings.sky_top = Color::BLACK;
    h.engine.renderer.settings.sky_bottom = Color::BLACK;
    h.engine.actors.burn_look.spread_every = 0;
    h.engine.actors.burn_look.flames = false;
    let a = h.engine.actors.spawn(held(80.0, 66.0, 1.0)).unwrap();
    h.step();
    h.render();
    let dark = brightness(&h.engine.renderer.read_final(), 50, 32, 110, 66);
    h.engine.actors.ignite(a, 40);
    h.step();
    h.render();
    let lit = brightness(&h.engine.renderer.read_final(), 50, 32, 110, 66);
    assert!(lit > dark * 3 + 1000, "the cave round it is lit: {dark} dark, {lit} lit");
    // Turned off, no light of its own.
    h.engine.actors.burn_look.light = false;
    h.step();
    h.render();
    assert!(brightness(&h.engine.renderer.read_final(), 50, 32, 110, 66) < dark * 2 + 1000);
    // After it goes out it is charred for a while, then not.
    for _ in 0..40 {
        h.step();
    }
    let burn = h.engine.actors.get(a).unwrap().burn;
    assert!(!burn.burning() && burn.charred > 0, "{burn:?}");
    for _ in 0..300 {
        h.step();
    }
    assert_eq!(h.engine.actors.get(a).unwrap().burn.charred, 0);
}

#[test]
fn the_sprite_flickers_toward_the_fire_tint_and_is_darker_when_charred() {
    let mut h = game();
    h.engine.renderer.settings.lighting = false;
    h.engine.renderer.settings.sky_top = Color::BLACK;
    h.engine.renderer.settings.sky_bottom = Color::BLACK;
    let gfx = &mut h.engine.renderer;
    let block = gfx.sprite_from_rows(&["WWWWWWWW"; 10], &[('W', 0xe0e0e0)], (4, 10));
    let sheet = h.engine.assets.add_sheet("block", SpriteSheet { frames: vec![block], durations_ms: vec![100], size: (8, 10), ..Default::default() });
    let look = h.engine.actors.burn_look;
    h.engine.actors.burn_look.flames = false;
    h.engine.actors.burn_look.light = false;
    let a = h.engine.actors.spawn(Actor { sheet: Some(sheet), ..held(80.0, 50.0, 1.0) }).unwrap();
    let pixel = |h: &mut HeadlessGame<Look>| {
        h.render();
        let img = h.engine.renderer.read_final();
        let i = ((45 * img.0 + 80) * 4) as usize;
        [img.2[i], img.2[i + 1], img.2[i + 2]]
    };
    h.step();
    let plain = pixel(&mut h);
    h.engine.actors.ignite(a, 30);
    let mut tints = std::collections::HashSet::new();
    for _ in 0..10 {
        h.step();
        let c = pixel(&mut h);
        assert!(c[0] >= c[2] + 40, "warmer while it burns: {c:?} against {plain:?}");
        tints.insert(c);
    }
    assert!(tints.len() > 1, "it flickers");
    for _ in 0..25 {
        h.step();
    }
    let charred = pixel(&mut h);
    assert!((charred[1] as u32) < plain[1] as u32 * 2 / 3 && (charred[0] as u32) < plain[0] as u32 * 2 / 3, "charred: {charred:?} against {plain:?}");
    for _ in 0..look.charred_ticks {
        h.step();
    }
    assert_eq!(pixel(&mut h), plain, "and back to itself");
}

/// Screenshots: a burning hero walking through a dark cave, lighting it and
/// leaving a trail of burning grass, with global illumination from the flames.
#[test]
fn a_burning_actor_in_a_dark_cave_in_pictures() {
    let mut h = game();
    cave(&mut h);
    let r = &mut h.engine.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.01, 0.01, 0.012);
    r.settings.sky_top = Color::BLACK;
    r.settings.sky_bottom = Color::BLACK;
    r.settings.gi = Gi::radiance_cascades();
    let gfx = &mut h.engine.renderer;
    h.engine.assets.load_sheet(gfx, "player", "assets/player.aseprite", Pivot::BottomCenter).unwrap();
    let sheet = h.engine.assets.find("player").unwrap();
    let anim = h.engine.assets.sheet(sheet).all();
    let a = h.engine.actors.spawn(Actor { sheet: Some(sheet), anim, flammability: 1.0, burn_ticks: 100_000, ..Actor::at(Vec2::new(14.0, 66.0)) }).unwrap();
    std::fs::create_dir_all("target/shots/57b").unwrap();
    // The cave before: the hero does not burn yet.
    h.step();
    h.render();
    h.save_final("target/shots/57b/cave_dark.png").unwrap();
    h.engine.actors.ignite(a, 100_000);
    for frame in 0..=100 {
        h.engine.actors.get_mut(a).unwrap().vel.x = 0.6;
        h.step();
        if [30, 60, 100].contains(&frame) {
            h.render();
            h.save_final(format!("target/shots/57b/cave_{frame}.png")).unwrap();
        }
    }
    let trail = (10..80).filter(|&x| h.engine.world.terrain.as_ref().unwrap().material_at(x, 66) != Some(Material::Grass)).count();
    assert!(trail > 20, "a trail of burnt or burning grass behind it: {trail} pixels");
}
