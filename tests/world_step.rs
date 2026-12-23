//! The order of a tick of the world (SPEC.md section 13): the engine's live tick
//! moves a world exactly as its steps do when a test calls them one by one, in the order
//! SPEC gives. `step_world` is the one list both the live tick and Foresight's film run.
//!
//! The comparison is between two worlds on the same machine, tick for tick, not against a
//! stored hash: the weather's and the shake's `sin` and `cos` are the platform's, and a
//! stored hash would not hold on another.

#![cfg(feature = "sim-world")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::{ActorsSlot, StateHash};
use voidlith::world::fields::Field;
use voidlith::world::tilemap::{LayerDesc, TileAnimation, TileFrame, encode_cell};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const LAVA: [u8; 4] = [240, 90, 20, 255];

/// A floor of rock with a sand bank, a pool, a wooden post beside a pit of lava, a block of
/// rock that hangs from the top edge by a stem, and sand on a shelf of tiles.
fn scene(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 88..) => Some((ROCK, Material::Rock)),
        (0..40, 50..88) => Some((SAND, Material::Sand)),
        (40..100, 70..88) => Some((WATER, Material::Water)),
        (110..130, 60..88) => Some((WOOD, Material::Wood)),
        (130..170, 80..88) => Some((LAVA, Material::Lava)),
        (84..88, 0..20) | (76..96, 20..30) => Some((ROCK, Material::Rock)),
        // Sand that lies on the tile map's row of tiles.
        (152..180, 26..32) => Some((SAND, Material::Sand)),
        _ => None,
    }
}

/// What the game does to the world in the tick its clock reads `world_tick`: blasts, a
/// wave, a cut that frees the hanging block as a Fragment, and a fire.
fn act(world: &mut World, world_tick: u64) {
    let Some(t) = world.terrain.as_mut() else { return };
    match world_tick {
        20 => {
            t.explode(Vec2::new(38.0, 70.0), 8.0, 60, |_| {});
            t.explode(Vec2::new(128.0, 82.0), 6.0, 120, |_| {});
        }
        40 => {
            t.explode(Vec2::new(60.0, 90.0), 10.0, 60, |_| {});
            world.wave(Vec2::new(70.0, 70.0), 2.0, 20.0);
        }
        60 => t.carve_circle(Vec2::new(86.0, 10.0), 5.0, |_| {}),
        90 => {
            for x in 112..128 {
                t.fields.set(Field::Heat, x, 61, 255);
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
struct Plain;

impl Game for Plain {
    fn update(&mut self, ctx: &mut Ctx) {
        let world_tick = ctx.time.world_ticks();
        act(&mut ctx.world, world_tick);
    }
    fn draw(&self, _: &mut Frame) {}
}

/// A game with everything of the world that moves by itself, and nothing beside the world
/// that changes it: no actors, no weather and no scripts.
fn game() -> HeadlessGame<Plain> {
    let mut cfg = Config::new("world step");
    cfg.gfx = GfxConfig { virtual_size: (192, 96), guard: 8, ..Default::default() };
    HeadlessGame::new(&cfg, 1, |ctx| {
        ctx.world.create_terrain(192, 96, Vec2::ZERO, 10).generate_materials(scene);
        ctx.world.terrain.as_mut().unwrap().set_fragments(Some(Default::default()));
        let lift = ctx.world.solids.add_box(IVec2::new(60, 30), UVec2::new(10, 4)).unwrap();
        ctx.world.solids.set_velocity(lift, Vec2::new(0.4, 0.3));
        let (a, b) = (ctx.gfx.sprite_from_rgba(4, 4, &[200u8; 64], (0, 0)), ctx.gfx.sprite_from_rgba(4, 4, &[[30u8, 200, 60, 255]; 16].concat(), (0, 0)));
        // A row of tiles that is solid for 250 ms in every 400, with sand lying on it.
        let cells = (0..8 * 4).map(|i| if i / 8 == 3 { encode_cell(Some(a), 0, false) } else { 0 }).collect();
        let map = ctx.world.add_tilemap(Vec2::new(150.0, 20.0), (8, 4), (4, 4), vec![LayerDesc { name: "shelf".into(), layer: 10, cells, ..Default::default() }], vec![]);
        ctx.world.animate_tiles(map, &[TileAnimation { tile: a, frames: vec![TileFrame { sprite: a, ms: 250, solid: true }, TileFrame { sprite: b, ms: 150, solid: false }] }]);
        ctx.time.bubble(1, BubbleShape::circle(Vec2::new(60.0, 70.0), 30.0), 0.25);
        ctx.time.bubble(2, BubbleShape::rect(Vec2::new(120.0, 0.0), Vec2::new(192.0, 96.0)), 2.0);
        Plain
    })
    .unwrap()
}

fn world_hash(w: &World) -> u64 {
    let mut hash = StateHash::new();
    if let Some(t) = &w.terrain {
        t.hash_into(&mut hash);
    }
    for map in &w.tilemaps {
        map.hash_into(&mut hash);
    }
    w.solids.hash_into(&mut hash);
    w.waves.hash_into(&mut hash);
    hash.finish()
}

/// The order in which a tick's steps are called.
#[derive(Copy, Clone, PartialEq)]
enum Order {
    /// SPEC 13: the kept sky line, the Wave Field, `update`, the Moving Solids' clocks, the
    /// materials, the game's blasts dropped, the animated tiles' clock, the Moving Solids and
    /// Fragments.
    Spec,
    /// The Moving Solids and Fragments before the materials.
    SolidsFirst,
    /// `update` after the materials.
    UpdateLate,
}

/// One tick of `world`, each step called by name.
fn tick_by_hand(world: &mut World, actors: &mut ActorsSlot, order: Order, bubbles: &Bubbles, world_tick: u64, tick_rate: u32, wind_x: f32) {
    world.update_sky_line();
    world.waves.tick(bubbles);
    if order != Order::UpdateLate {
        act(world, world_tick);
    }
    world.solids.clock(bubbles);
    if order == Order::SolidsFirst {
        world.step_solids(actors);
    }
    world.simulate_materials(world_tick, wind_x, bubbles);
    if order == Order::UpdateLate {
        act(world, world_tick);
    }
    if let Some(terrain) = &mut world.terrain {
        terrain.clear_explosions();
    }
    world.set_tile_clock_ticks(world_tick, tick_rate);
    if order != Order::SolidsFirst {
        world.step_solids(actors);
    }
}

/// The first of `ticks` ticks after which the engine's world is not the one moved by hand in
/// `order`, with what the session held: Fragments made, and pixels that changed in all.
fn first_difference(order: Order, ticks: u64) -> (Option<u64>, usize, u64) {
    let mut h = game();
    let (mut by_hand, mut actors) = (h.engine.world.clone(), ActorsSlot::new(0));
    let (mut most_solids, mut changes, mut before) = (0, 0, world_hash(&h.engine.world));
    for tick in 0..ticks {
        let (bubbles, world_tick, tick_rate, wind_x) = (*h.engine.time.bubbles(), h.engine.time.world_ticks(), h.engine.time.tick_rate, h.engine.renderer.settings.wind.x);
        assert_eq!(world_tick, tick, "the world's clock is the tick: the session never holds the world");
        tick_by_hand(&mut by_hand, &mut actors, order, &bubbles, world_tick, tick_rate, wind_x);
        h.step();
        let now = world_hash(&h.engine.world);
        changes += u64::from(now != before);
        before = now;
        most_solids = most_solids.max(h.engine.world.solids.len());
        if now != world_hash(&by_hand) {
            return (Some(tick), most_solids, changes);
        }
    }
    (None, most_solids, changes)
}

#[test]
fn the_live_tick_moves_the_world_as_its_steps_do_in_specs_order() {
    let (differs, most_solids, changes) = first_difference(Order::Spec, 400);
    println!("400 ticks: the world changed in {changes} of them, with up to {most_solids} Moving Solids and Fragments");
    assert_eq!(differs, None, "the first tick after which the engine's world is not the one moved by hand");
    assert!(most_solids >= 2 && changes > 300, "the session had a Fragment in flight and a world that kept moving");
}

/// The comparison has teeth: a world moved by the same steps in another order is another world.
#[test]
fn another_order_of_the_steps_is_another_world() {
    for (name, order) in [("the Moving Solids before the materials", Order::SolidsFirst), ("`update` after the materials", Order::UpdateLate)] {
        let (differs, ..) = first_difference(order, 400);
        println!("{name}: differs after tick {differs:?}");
        assert!(differs.is_some(), "{name}: the engine's world is still the one moved by hand");
    }
}
