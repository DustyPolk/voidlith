//! Heat, moisture and charge (SPEC.md section 13.3): kept in chunks of 16
//! by 16 pixels only where they differ from rest, saved in engine snapshots and hashed.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::{Rewind, StateHash};
use voidlith::world::fields::{Field, Fields};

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

fn game() -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Empty::init).unwrap()
}

#[test]
fn a_chunk_is_taken_when_a_value_leaves_rest_and_given_back_when_all_return() {
    let mut world = World::new();
    let t = world.create_terrain(128, 64, Vec2::ZERO, 10);
    let f = &mut t.fields;
    assert_eq!((f.regions_in_use(), f.capacity(), f.ambient_heat()), (0, 4096, 7));
    // Everything reads as rest, inside the terrain and out.
    assert_eq!((f.get(Field::Heat, 5, 5), f.get(Field::Moisture, 5, 5), f.get(Field::Charge, 5, 5)), (7, 0, 0));
    assert_eq!(f.get(Field::Heat, -1, 500), 7);
    // Setting a value to rest where there is no chunk takes none.
    assert!(f.set(Field::Heat, 5, 5, 7) && f.set(Field::Charge, 5, 5, 0));
    assert_eq!(f.regions_in_use(), 0);

    // Heat in one region, moisture in another: two chunks. The rest of a chunk is at rest.
    assert!(f.set(Field::Heat, 5, 5, 120));
    assert!(f.set(Field::Moisture, 40, 20, 200));
    assert_eq!(f.regions_in_use(), 2);
    assert_eq!((f.get(Field::Heat, 5, 5), f.get(Field::Heat, 6, 5), f.get(Field::Moisture, 5, 5)), (120, 7, 0));
    assert_eq!(f.get(Field::Moisture, 40, 20), 200);
    // A second value in the same region takes no second chunk.
    assert!(f.set(Field::Charge, 15, 15, 9));
    assert_eq!(f.regions_in_use(), 2);
    // Outside the terrain nothing can be set.
    assert!(!f.set(Field::Heat, 128, 0, 50));

    // The heat cools back to rest, but charge is still there: the chunk stays.
    f.set(Field::Heat, 5, 5, 7);
    assert_eq!(t.fields.regions_in_use(), 2);
    // Now all of that region is at rest: its chunk is given back at once.
    t.fields.set(Field::Charge, 15, 15, 0);
    assert_eq!(t.fields.regions_in_use(), 1);
    t.fields.set(Field::Moisture, 40, 20, 0);
    assert_eq!(t.fields.regions_in_use(), 0);
    // A new ambient heat is rest from then on: pixels without a chunk read it at once,
    // and a pixel set to it needs no chunk.
    t.fields.set_ambient_heat(30);
    assert_eq!(t.fields.get(Field::Heat, 0, 0), 30);
    assert!(t.fields.set(Field::Heat, 70, 50, 30));
    assert_eq!(t.fields.regions_in_use(), 0);
    // A chunk taken before the change keeps the heat its pixels had, so it stays until
    // they come to the new ambient heat.
    t.fields.set(Field::Heat, 70, 50, 40);
    t.fields.set_ambient_heat(7);
    t.fields.set(Field::Heat, 70, 50, 7);
    assert_eq!(t.fields.regions_in_use(), 1, "the chunk's other pixels are still at 30");
    t.fields.set_ambient_heat(30);
    t.fields.set(Field::Heat, 70, 50, 30);
    assert_eq!(t.fields.regions_in_use(), 0);
    // Making the terrain anew gives every chunk back.
    t.fields.set(Field::Charge, 1, 1, 5);
    t.generate(|_, _| None);
    assert_eq!((t.fields.regions_in_use(), t.fields.get(Field::Charge, 1, 1)), (0, 0));
}

#[test]
fn a_full_pool_refuses_and_counts_and_a_freed_chunk_can_be_taken_again() {
    let mut world = World::new();
    let t = world.create_terrain(128, 64, Vec2::ZERO, 10);
    t.set_field_capacity(2);
    assert_eq!(t.fields.capacity(), 2);
    assert!(t.fields.set(Field::Heat, 0, 0, 50));
    assert!(t.fields.set(Field::Heat, 20, 0, 50));
    // A third region finds no chunk: refused, counted, nothing changed.
    assert!(!t.fields.set(Field::Heat, 40, 0, 50));
    assert_eq!((t.fields.refused(), t.fields.regions_in_use(), t.fields.get(Field::Heat, 40, 0)), (1, 2, 7));
    // A region that has a chunk can still be written.
    assert!(t.fields.set(Field::Heat, 1, 1, 60));
    // Once one comes back to rest and is given back, the third region can have it.
    t.fields.set(Field::Heat, 20, 0, 7);
    assert!(t.fields.set(Field::Heat, 40, 0, 50));
    assert_eq!((t.fields.refused(), t.fields.regions_in_use()), (1, 2));
}

/// A game that moves a hot spot across its terrain and lets the old one cool: each tick it
/// heats the pixel under the spot and cools every hot pixel it set a few ticks before. So
/// chunks are taken and given back as it goes.
#[derive(Clone)]
struct Heater {
    spots: Vec<(i32, i32)>,
}

impl Heater {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(10_000);
        ctx.world.create_terrain(160, 96, Vec2::ZERO, 10).generate(|_, y| (y > 80).then_some([90, 80, 70, 255]));
        Heater { spots: Vec::new() }
    }
}

impl Game for Heater {
    fn update(&mut self, ctx: &mut Ctx) {
        let sim = &mut *ctx.sim;
        let t = sim.world.terrain.as_mut().unwrap();
        let tick = sim.time.tick as i32;
        let spot = ((tick * 7) % 160, (tick * 3) % 96);
        t.fields.set(Field::Heat, spot.0, spot.1, (100.0 + sim.rng.range(0.0, 100.0)) as u8);
        t.fields.set(Field::Moisture, spot.1, spot.0 % 96, 50);
        self.spots.push(spot);
        if self.spots.len() > 6 {
            let old = self.spots.remove(0);
            t.fields.set(Field::Heat, old.0, old.1, t.fields.ambient_heat());
            t.fields.set(Field::Moisture, old.1, old.0 % 96, 0);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn heat_moisture_and_charge_rewind_exactly_and_are_in_the_state_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Heater::init).unwrap();
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    let mut in_use = Vec::new();
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        in_use.push(h.engine.world.terrain.as_ref().unwrap().fields.regions_in_use());
        h.step();
    }
    // Chunks were taken and given back along the way.
    let (most, least) = (*in_use.iter().max().unwrap(), *in_use[20..].iter().min().unwrap());
    assert!(most >= 4 && least < most, "chunks in use over time: {in_use:?}");
    // Back to tick 80: the same hash, then the same hash at every tick played again.
    assert_eq!(h.engine.rewind(&mut ring, 80), Ok(80));
    assert_eq!(h.engine.state_hash(), seen[80]);
    for (tick, expected) in seen.iter().enumerate().skip(81) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
    // One value changed is a different state.
    let before = h.engine.state_hash();
    let (x, y) = (3, 90);
    let was = fields(&mut h).get(Field::Charge, x, y);
    fields(&mut h).set(Field::Charge, x, y, was.wrapping_add(1));
    assert_ne!(h.engine.state_hash(), before);
    fields(&mut h).set(Field::Charge, x, y, was);
    assert_eq!(h.engine.state_hash(), before);
}

fn fields(h: &mut HeadlessGame<Heater>) -> &mut Fields {
    &mut h.engine.world.terrain.as_mut().unwrap().fields
}

#[test]
fn a_terrain_that_never_used_heat_hashes_and_snapshots_as_before() {
    let mut h = game();
    h.engine.world.create_terrain(64, 32, Vec2::ZERO, 10).generate(|x, _| (x > 30).then_some([90, 80, 70, 255]));
    let plain = h.engine.state_hash();
    // A value set and then put back to rest leaves no trace once its chunk is given back.
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.fields.set(Field::Heat, 2, 2, 90);
    assert_ne!(h.engine.state_hash(), plain);
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.fields.set(Field::Heat, 2, 2, 7);
    t.simulate(0);
    assert_eq!(h.engine.state_hash(), plain);
}

#[test]
fn fields_that_differ_only_in_which_chunk_came_first_hash_apart_because_they_play_out_apart() {
    // A field of sand made hot all at once turns to glass in more pixels than one tick
    // changes, and the chunks taken first change first: setting the heat top down or bottom
    // up gives two terrains with the same pixels and heat that do not stay the same.
    let make = |top_down: bool| {
        let mut world = World::new();
        world.create_terrain(160, 160, Vec2::ZERO, 128).generate_materials(|_, _| Some(([220, 190, 110, 255], Material::Sand)));
        let t = world.terrain.as_mut().unwrap();
        for row in 0..160 {
            let y = if top_down { row } else { 159 - row };
            for x in 0..160 {
                t.fields.set(Field::Heat, x, y, 240);
            }
        }
        world
    };
    let hash = |world: &World| {
        let mut hash = StateHash::new();
        world.terrain.as_ref().unwrap().hash_into(&mut hash);
        hash.finish()
    };
    let (mut a, mut b) = (make(true), make(false));
    let before = (hash(&a), hash(&b));
    a.terrain.as_mut().unwrap().simulate(0);
    b.terrain.as_mut().unwrap().simulate(0);
    assert_ne!(hash(&a), hash(&b), "the two play out differently");
    assert_ne!(before.0, before.1, "so they hash apart before");
}
