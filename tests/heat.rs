//! Heat flows (SPEC.md section 13.3): between neighbouring pixels by how
//! well their materials carry it, upward through air, and back to the ambient heat.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::{Rewind, StateHash};
use voidlith::world::fields::{Field, MAX_HEAT_FLOW};
use voidlith::world::materials::{MaterialDef, Phase};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const METAL: [u8; 4] = [160, 160, 170, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

#[test]
fn a_metal_bar_carries_heat_far_further_than_a_rock_bar() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    let metal = t.define_material(MaterialDef { heat_flow: MAX_HEAT_FLOW, ..MaterialDef::new("metal", Phase::Static, 250) }).unwrap();
    assert_eq!(t.material_def(metal).heat_flow, 255);
    assert_eq!(t.material_def(Material::Rock).heat_flow, 24);
    // Two bars 30 pixels long and 2 thick, in air: metal above, rock below.
    t.generate_materials(|x, y| match (x, y) {
        (10..40, 20..22) => Some((METAL, metal)),
        (10..40, 40..42) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    // Each held at 200 at its left end.
    for tick in 0..2000 {
        for y in [20, 21, 40, 41] {
            t.fields.set(Field::Heat, 10, y, 200);
        }
        t.simulate(tick);
    }
    let along = |y: i32, x: i32| t.fields.get(Field::Heat, x, y) as i32;
    let (metal_far, rock_far) = (along(20, 25), along(40, 25));
    assert!(metal_far > 30, "the metal is hot 15 pixels along: {metal_far}");
    assert!(rock_far < 10, "the rock is close to the ambient 7 there: {rock_far}");
    // Along each bar the heat falls away from the hot end.
    assert!(along(20, 15) > along(20, 20) && along(20, 20) > along(20, 25));
}

#[test]
fn heat_over_a_hot_spot_rises_through_the_air() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate(|_, _| None);
    for tick in 0..300 {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            t.fields.set(Field::Heat, 48 + dx, 40 + dy, 200);
        }
        t.simulate(tick);
    }
    let column = |dy: i32| t.fields.get(Field::Heat, 48, 40 + dy) as i32;
    let (above, below) = (column(-8), column(9));
    assert!(above > below + 5, "8 pixels above {above}, 8 below {below}");
}

#[test]
fn a_hot_spot_left_alone_comes_back_to_the_ambient_heat_and_gives_back_its_chunks() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A block of rock standing in the air on a rock floor.
    t.generate(|x, y| (y > 50 || ((40..50).contains(&x) && (34..44).contains(&y))).then_some(ROCK));
    for y in 34..44 {
        for x in 40..50 {
            t.fields.set(Field::Heat, x, y, 220);
        }
    }
    let mut most = 0;
    let mut ticks = None;
    for tick in 0..20_000 {
        t.simulate(tick);
        most = most.max(t.fields.regions_in_use());
        if t.fields.regions_in_use() == 0 {
            ticks = Some(tick);
            break;
        }
    }
    assert!(most > 1, "the heat spread over more than one chunk on the way");
    let ticks = ticks.expect("every chunk was given back");
    assert!(ticks > 300, "it took a while to cool: {ticks} ticks");
    assert_eq!(t.fields.get(Field::Heat, 45, 39), 7);
}

/// A wall of heat in a busy terrain: hot rock, sand falling past it, water below.
fn busy(t: &mut Terrain) {
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        if y >= 60 || x == 30 {
            Some((ROCK, Material::Rock))
        } else if (40..60).contains(&x) && y < 20 {
            Some((SAND, Material::Sand))
        } else if (40..90).contains(&x) && (50..60).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });
    for y in 10..60 {
        t.fields.set(Field::Heat, 30, y, 180);
    }
}

#[test]
fn heat_gives_the_same_result_with_every_region_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    busy(a.create_terrain(96, 64, Vec2::ZERO, 10));
    busy(b.create_terrain(96, 64, Vec2::ZERO, 10));
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    for tick in 0..400 {
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
    }
    assert!(ta.fields.regions_in_use() > 0, "there was still heat");
}

#[derive(Clone)]
struct Hot;

impl Hot {
    fn init(ctx: &mut Ctx) -> Self {
        // Water by the moving flame boils and its steam condenses again, over and over
        // and every change is an edit.
        ctx.world.keep_edits(1_000_000);
        busy(ctx.world.create_terrain(96, 64, Vec2::ZERO, 10));
        Hot
    }
}

impl Game for Hot {
    fn update(&mut self, ctx: &mut Ctx) {
        // A flame that moves along the floor and heats the rock under it.
        let x = (ctx.time.tick % 90) as i32 + 3;
        ctx.world.terrain.as_mut().unwrap().fields.set(Field::Heat, x, 60, 230);
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn heat_rewinds_and_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Hot::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 120), Ok(120));
    assert_eq!(h.engine.state_hash(), seen[120]);
    for (tick, expected) in seen.iter().enumerate().skip(121) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
}
