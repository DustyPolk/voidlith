//! Fire by heat (SPEC.md section 13.3): a flame keeps itself hot and heats
//! what is round it, and what burns catches when its heat reaches its `ignite_at`. Grass is
//! built in: it catches at a low heat and burns fast.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::world::materials::MaterialDef;
use voidlith::gfx::Gi;
use voidlith::sim::{Rewind, StateHash};
use voidlith::sim::bubbles::Bubbles;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const FLAME: [u8; 4] = [255, 128, 32, 64];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn count(t: &Terrain, material: Material) -> usize {
    let (w, h) = t.size();
    (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// How many ticks fire lit at the left end of a strip of `material`, 2 pixels thick and 60
/// long on a rock floor, takes to reach 50 pixels along it.
fn crossing(material: Material, colour: [u8; 4]) -> u64 {
    let mut world = World::new();
    let t = world.create_terrain(96, 32, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 22..) => Some((ROCK, Material::Rock)),
        (10..70, 20..22) => Some((colour, material)),
        _ => None,
    });
    assert!(t.ignite_circle(Vec2::new(10.5, 21.0), 1.2) > 0);
    for tick in 0..5000 {
        t.simulate(tick);
        if (20..22).any(|y| t.material_at(60, y) != Some(material)) {
            return tick;
        }
    }
    panic!("the fire never crossed the {material:?}");
}

#[test]
fn grass_burns_across_a_strip_at_least_four_times_faster_than_wood() {
    assert_eq!(count_rows(), (33, 48));
    let (grass, wood) = (crossing(Material::Grass, GRASS), crossing(Material::Wood, WOOD));
    eprintln!("50 pixels: grass {grass} ticks, wood {wood} ticks");
    assert!(wood >= 4 * grass, "grass took {grass} ticks, wood {wood}");
}

/// The heats at which grass and wood catch, from the table.
fn count_rows() -> (u8, u8) {
    let mut world = World::new();
    let t = world.create_terrain(32, 32, Vec2::ZERO, 10);
    assert_eq!(t.material_def(Material::Grass).burns_as, Material::BurningGrass);
    assert!(t.material_def(Material::BurningGrass).burn > t.material_def(Material::Fire).burn, "grass burns out faster");
    (t.material_def(Material::Grass).ignite_at, t.material_def(Material::Wood).ignite_at)
}

/// A wall of fire that never burns out, 20 pixels high at x 20, on a rock floor, with a
/// strip of grass on the floor beginning `gap` pixels from it.
fn wall_and_grass(gap: i32) -> usize {
    let mut world = World::new();
    let t = world.create_terrain(96, 48, Vec2::ZERO, 10);
    t.redefine_material(Material::Fire, MaterialDef { burn: 0.0, ..*t.material_def(Material::Fire) });
    let start = 21 + gap;
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        match (x, y) {
            (_, 40..) => Some((ROCK, Material::Rock)),
            (20, 20..40) => Some((FLAME, Material::Fire)),
            _ if y == 39 && (start..start + 20).contains(&x) => Some((GRASS, Material::Grass)),
            _ => None,
        }
    });
    let grass = count(t, Material::Grass);
    for tick in 0..600 {
        t.simulate(tick);
    }
    assert_eq!(count(t, Material::Fire), 20, "the wall still burns");
    grass - count(t, Material::Grass)
}

#[test]
fn a_burning_wall_lights_grass_one_pixel_away_and_not_ten() {
    assert_eq!(wall_and_grass(1), 20, "the grass a pixel from the wall all burnt");
    assert_eq!(wall_and_grass(10), 0, "the grass ten pixels off never caught");
}

/// A grass field with a wooden hut on it, sand on its roof, and a burning wall at its left.
fn field(t: &mut Terrain) {
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        match (x, y) {
            (_, 52..) => Some((ROCK, Material::Rock)),
            (4, 30..52) => Some((FLAME, Material::Fire)),
            (6.., 50..52) => Some((GRASS, Material::Grass)),
            (60..62 | 84..86, 34..50) | (58..88, 32..34) => Some((WOOD, Material::Wood)),
            (64..80, 28..32) => Some((SAND, Material::Sand)),
            _ => None,
        }
    });
}

#[test]
fn fire_burns_the_same_way_whichever_regions_are_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    field(a.create_terrain(128, 64, Vec2::ZERO, 10));
    field(b.create_terrain(128, 64, Vec2::ZERO, 10));
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    let grass = count(ta, Material::Grass);
    for tick in 0..600 {
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
    }
    assert!(count(ta, Material::Grass) < grass / 4, "the field burnt: {} of {grass} left", count(ta, Material::Grass));
    assert!(count(ta, Material::Wood) < 90, "the hut caught and burnt: {} wood left", count(ta, Material::Wood));
}

#[derive(Clone)]
struct Burning;

impl Burning {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(200_000);
        field(ctx.world.create_terrain(128, 64, Vec2::ZERO, 10));
        Burning
    }
}

impl Game for Burning {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn fire_rewinds_and_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Burning::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 150), Ok(150));
    assert_eq!(h.engine.state_hash(), seen[150]);
    for (tick, expected) in seen.iter().enumerate().skip(151) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
}

#[test]
fn a_grass_fire_in_pictures() {
    let mut h = renderer(128, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.12, 0.12, 0.16);
    r.settings.gi = Gi::radiance_cascades();
    let t = h.world.create_terrain(128, 64, Vec2::ZERO, 10);
    field(t);
    t.fire.smoke = 0.05;
    t.back_dim = 0.6;
    h.world.terrain.as_mut().unwrap().generate_back(|_, y| (y < 52).then_some([120, 130, 150]));
    std::fs::create_dir_all("target/shots/26b").unwrap();
    for tick in 0..=240 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 20, 60, 120, 240].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(64.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/26b/grass_fire_{tick:03}.png")).unwrap();
        }
    }
}
