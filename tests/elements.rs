//! Actors and the elements (SPEC.md section 15.4): what an actor's box
//! touches in the terrain, the events an actor that senses gets, floating in a liquid, and
//! `world.contact` in Lua.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::OLDEST_SAVE_FORMAT_VERSION;
use voidlith::sim::{Rewind, WaterSurface};
use voidlith::sim::actors::{HookArg, MAX_SPLASHES, Sensed, SensedEvent, Splash, SplashKind};
use voidlith::sim::bubbles::BubbleShape;
use voidlith::world::contact::Contact;
use voidlith::world::materials::{MaterialDef, Phase};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const OIL: [u8; 4] = [70, 52, 28, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];

/// The speed up of a swimmer's stroke, and of a jump out of the water.
const SWIM_STROKE: f32 = -1.5;
const JUMP: f32 = -4.0;

/// A game that discharges into the terrain every `every` ticks at `at`, if set, and counts
/// what each actor sensed, as Rust sees it in `update`.
#[derive(Clone, Default)]
struct Feel {
    every: u64,
    at: Vec2,
    discharges: u32,
    seen: Vec<SensedEvent>,
    /// Every splash `update` was shown.
    splashes: Vec<Splash>,
    /// A wave surface the game feeds from the splashes it is shown, if set.
    surface: Option<WaterSurface>,
    /// Boxes to draw, for pictures.
    boxes: Vec<(Vec2, Vec2)>,
    /// Actors a player is swimming up with the jump key held, and whether the game lets a jump
    /// out of the water only at the surface.
    swimmers: Vec<(ActorId, bool)>,
}

impl Feel {
    fn init(_: &mut Ctx) -> Self {
        Feel::default()
    }
}

impl Game for Feel {
    fn update(&mut self, ctx: &mut Ctx) {
        self.seen.extend_from_slice(ctx.actors.sensed());
        self.splashes.extend_from_slice(ctx.actors.splashes());
        if let Some(surface) = &mut self.surface {
            for s in ctx.actors.splashes() {
                surface.splash(s.pos.x, s.vel.y, 6.0);
            }
        }
        for &(id, only_at_surface) in &self.swimmers {
            let Some(a) = ctx.actors.get_mut(id) else { continue };
            if a.contact.depth == 0 {
                continue;
            }
            a.vel.y = if only_at_surface && a.contact.depth as f32 >= a.height { SWIM_STROKE } else { JUMP };
        }
        if self.every > 0 && ctx.time.tick % self.every == 5 {
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.discharge(self.at, 200);
                self.discharges += 1;
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        if self.boxes.is_empty() {
            return;
        }
        f.camera(Vec2::new(48.0, 32.0));
        for &(min, max) in &self.boxes {
            let (x0, y0, x1, y1) = (min.x as i32, min.y as i32, max.x as i32, max.y as i32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let edge = x == x0 || x == x1 - 1 || y == y0 || y == y1 - 1;
                    f.sprite(Sprite::WHITE, Vec2::new(x as f32, y as f32)).tint(if edge { Color::rgb8(40, 20, 20) } else { Color::rgb8(230, 120, 60) }).layer(200);
                }
            }
        }
    }
}

impl Feel {
    fn count(&self, actor: ActorId, what: fn(Sensed) -> bool) -> usize {
        self.seen.iter().filter(|e| e.actor == actor && what(e.what)).count()
    }

    fn splashes_of(&self, actor: ActorId, kind: SplashKind) -> Vec<Splash> {
        self.splashes.iter().copied().filter(|s| s.actor == actor && s.kind == kind).collect()
    }
}

fn game() -> HeadlessGame<Feel> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 2048, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Feel::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    h
}

/// A floor of rock at row 56, with a pool of water from x 40 to 80 sunk into it, 20 deep.
fn pool(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (40..80, 36..56) => Some((WATER, Material::Water)),
        (_, 36..) if !(40..80).contains(&x) => Some((ROCK, Material::Rock)),
        (_, 56..) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

fn senser(x: f32, y: f32) -> Actor {
    Actor { senses: true, ignores_liquid: true, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, y)) }
}

#[test]
fn an_actor_in_live_water_is_shocked_once_per_discharge_and_one_on_dry_rock_beside_it_is_not() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let wet = h.engine.actors.spawn(senser(60.0, 50.0)).unwrap();
    let dry = h.engine.actors.spawn(senser(30.0, 30.0)).unwrap();
    h.engine.game.every = 20;
    h.engine.game.at = Vec2::new(70.5, 40.5);
    for _ in 0..106 {
        h.step();
    }
    let g = &h.engine.game;
    assert_eq!(g.discharges, 6);
    let shocked = |s: Sensed| matches!(s, Sensed::Shocked(_));
    assert_eq!(g.count(wet, shocked), 5, "once for each discharge it has been told of so far");
    assert_eq!(g.count(dry, shocked), 0, "the actor on dry rock felt nothing");
    // It sank to the bottom of the pool, and is in water.
    let a = h.engine.actors.get(wet).unwrap();
    assert!(a.on_ground && a.pos.y == 56.0 && a.contact.liquid == 1.0, "{:?} at {}", a.contact, a.pos);
    assert_eq!(a.contact.liquid_material, Some(Material::Water));
    assert!(h.engine.actors.get(dry).unwrap().contact.liquid == 0.0);
}

#[test]
fn entered_liquid_and_left_liquid_come_once_on_contact_not_every_tick() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    // Dropped from above the pool: it falls in and sinks to the bottom.
    let a = h.engine.actors.spawn(Actor { ignores_liquid: false, ..senser(60.0, 10.0) }).unwrap();
    for _ in 0..120 {
        h.step();
    }
    let entered = |s: Sensed| s == Sensed::EnteredLiquid(Material::Water);
    let left = |s: Sensed| s == Sensed::LeftLiquid;
    assert_eq!((h.engine.game.count(a, entered), h.engine.game.count(a, left)), (1, 0));
    // Lifted out and set down on the rock beside the pool.
    h.engine.actors.get_mut(a).unwrap().pos = Vec2::new(20.0, 30.0);
    for _ in 0..60 {
        h.step();
    }
    assert_eq!((h.engine.game.count(a, entered), h.engine.game.count(a, left)), (1, 1));
    assert_eq!(h.engine.game.seen.iter().filter(|e| e.actor == a).count(), 2, "nothing else");
}

#[test]
fn touched_fire_comes_once_when_an_actor_walks_onto_burning_ground() {
    let mut h = game();
    let t = h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Fire that does not burn away, on a strip of wood in a floor of rock.
    let fire = *t.material_def(Material::Fire);
    t.redefine_material(Material::Fire, MaterialDef { burn: 0.0, ..fire });
    t.generate_materials(|x, y| match (x, y) {
        (44..52, 50) => Some((WOOD, Material::Wood)),
        (_, 50..) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    t.ignite_circle(Vec2::new(48.0, 50.5), 6.0);
    let a = h.engine.actors.spawn(Actor { vel: Vec2::new(0.5, 0.0), ..senser(20.0, 50.0) }).unwrap();
    let mut first = None;
    for tick in 0..130 {
        h.engine.actors.get_mut(a).unwrap().vel.x = 0.5;
        h.step();
        if first.is_none() && h.engine.game.count(a, |s| s == Sensed::TouchedFire) > 0 {
            first = Some(tick);
        }
    }
    let x = h.engine.actors.get(a).unwrap().pos.x;
    assert!(x > 70.0, "it walked across: x {x}");
    assert_eq!(h.engine.game.count(a, |s| s == Sensed::TouchedFire), 1, "once, though it stood on fire for many ticks");
    assert!(first.is_some_and(|t| t > 30), "when it reached the fire, not before: tick {first:?}");
}

/// A pool of `liquid`, 30 deep, from row 26 to the floor at 56.
fn basin(liquid: Material, colour: [u8; 4]) -> impl Fn(u32, u32) -> Option<([u8; 4], Material)> {
    move |x, y| match (x, y) {
        (_, 56..) | (0..4 | 92.., _) => Some((ROCK, Material::Rock)),
        (_, 26..56) => Some((colour, liquid)),
        _ => None,
    }
}

/// Where a swimmer dropped into a pool of `liquid` comes to rest: how deep its feet are
/// below the surface, and its speed then.
fn float_in(liquid: Material, colour: [u8; 4]) -> (f32, f32, f32) {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(basin(liquid, colour));
    let swimmer = h.engine.actors.spawn(Actor { half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(48.0, 20.0)) }).unwrap();
    let sinker = h.engine.actors.spawn(Actor { ignores_liquid: true, half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(24.0, 20.0)) }).unwrap();
    for _ in 0..600 {
        h.step();
    }
    let s = h.engine.actors.get(swimmer).unwrap();
    assert!(h.engine.actors.get(sinker).unwrap().on_ground, "one that ignores liquid falls through it to the bottom");
    (s.pos.y - 26.0, s.vel.length(), s.contact.liquid)
}

#[test]
fn a_default_actor_floats_in_water_and_floats_lower_in_oil() {
    let (in_water, speed, share) = float_in(Material::Water, WATER);
    assert!(speed < 0.05, "it came to rest: speed {speed}");
    // Density 60 against water's 100: three fifths under.
    assert!((share - 0.6).abs() <= 0.05 && (in_water - 14.4).abs() <= 1.5, "in water: {in_water} deep, {share} under");
    let (in_oil, speed, share) = float_in(Material::Oil, OIL);
    assert!(speed < 0.05, "it came to rest in oil: speed {speed}");
    // Against oil's 80: three quarters under.
    assert!((share - 0.75).abs() <= 0.05 && in_oil > in_water + 2.5, "in oil: {in_oil} deep, {share} under, against {in_water} in water");
}

/// The same floor and walls as `basin`, with no liquid.
fn dry_basin(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 56..) | (0..4 | 92.., _) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

/// A game on a 96 by 64 world holding `basin`'s terrain, a pool of `liquid` or none.
fn basin_game(liquid: Option<(Material, [u8; 4])>) -> HeadlessGame<Feel> {
    let mut h = game();
    let terrain = h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10);
    match liquid {
        Some((m, colour)) => terrain.generate_materials(basin(m, colour)),
        None => terrain.generate_materials(dry_basin),
    };
    h
}

fn stone(x: f32, y: f32) -> Actor {
    Actor { density: 300.0, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, y)) }
}

/// Ticks until `id` stands on something, and the greatest speed it fell at on the way.
fn fall_to_the_floor(h: &mut HeadlessGame<Feel>, id: ActorId) -> (u32, f32) {
    let mut fastest = 0.0f32;
    for tick in 1..=600 {
        h.step();
        let a = h.engine.actors.get(id).unwrap();
        fastest = fastest.max(a.vel.y);
        if a.on_ground {
            return (tick, fastest);
        }
    }
    panic!("it never landed: {:?}", h.engine.actors.get(id).unwrap().pos);
}

#[test]
fn an_actor_denser_than_the_liquid_sinks_more_slowly_than_in_air_and_stands_on_the_bottom() {
    let mut wet = basin_game(Some((Material::Water, WATER)));
    let mut dry = basin_game(None);
    let in_water = wet.engine.actors.spawn(stone(48.0, 40.0)).unwrap();
    let in_air = dry.engine.actors.spawn(stone(48.0, 40.0)).unwrap();
    let (slow_ticks, slow_speed) = fall_to_the_floor(&mut wet, in_water);
    let (fast_ticks, fast_speed) = fall_to_the_floor(&mut dry, in_air);
    assert!(slow_speed < fast_speed * 0.5, "it sank at {slow_speed}, it falls at {fast_speed} in air");
    assert!(slow_ticks > fast_ticks + 5, "it took {slow_ticks} ticks, against {fast_ticks} in air");
    let a = wet.engine.actors.get(in_water).unwrap();
    assert!(a.on_ground && a.pos.y == 56.0 && a.contact.liquid == 1.0, "it stands on the bottom, in the water: {:?} at {}", a.contact, a.pos);
}

#[test]
fn an_actor_that_ignores_liquid_falls_through_it_exactly_as_through_air() {
    let mut wet = basin_game(Some((Material::Water, WATER)));
    let mut dry = basin_game(None);
    let ignoring = |h: &mut HeadlessGame<Feel>| h.engine.actors.spawn(Actor { ignores_liquid: true, ..stone(48.0, 10.0) }).unwrap();
    let (a, b) = (ignoring(&mut wet), ignoring(&mut dry));
    let mut was_wet = false;
    for tick in 0..80 {
        wet.step();
        dry.step();
        let (w, d) = (wet.engine.actors.get(a).unwrap(), dry.engine.actors.get(b).unwrap());
        assert_eq!((w.pos, w.vel, w.on_ground), (d.pos, d.vel, d.on_ground), "at tick {tick}");
        was_wet |= wet.engine.world.terrain.as_ref().unwrap().contact(w.bounds().0, w.bounds().1).liquid > 0.0;
    }
    assert!(was_wet, "it passed through the water");
    let w = wet.engine.actors.get(a).unwrap();
    assert!(w.on_ground && w.pos.y == 56.0);
    assert_eq!(w.contact, Contact::default(), "its box is not even looked at");
}

#[test]
fn an_actor_with_no_gravity_is_slowed_by_liquid_and_not_lifted() {
    let mut h = basin_game(Some((Material::Water, WATER)));
    let held = |x: f32, vy: f32| Actor { gravity: 0.0, collides: false, vel: Vec2::new(0.0, vy), half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, 40.0)) };
    let diving = h.engine.actors.spawn(held(60.0, 2.0)).unwrap();
    let hanging = h.engine.actors.spawn(held(24.0, 0.0)).unwrap();
    let mut last = 2.0;
    for tick in 0..20 {
        h.step();
        let v = h.engine.actors.get(diving).unwrap().vel.y;
        assert!(v >= 0.0 && v < last, "it slows without turning round: {v} after {last}, at tick {tick}");
        last = v;
    }
    assert!(last < 0.25, "it was slowed to {last}");
    let a = h.engine.actors.get(hanging).unwrap();
    assert_eq!((a.pos, a.vel), (Vec2::new(24.0, 40.0), Vec2::ZERO), "nothing lifts it");
    assert_eq!(a.contact.liquid, 1.0);
}

#[test]
fn an_actor_in_a_time_bubble_floats_and_sinks_at_the_bubbles_rate() {
    // The left half of the pool is in a bubble at half rate: after twice the ticks, an actor
    // there is where its twin outside has got to in half of them.
    let mut h = basin_game(Some((Material::Water, WATER)));
    assert!(h.engine.ctx().time.bubble(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(46.0, 64.0)), 0.5));
    let mut at = |x: f32| [h.engine.actors.spawn(stone(x, 30.0)).unwrap(), h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, 54.0)) }).unwrap()];
    let (left, right) = (at(24.0), at(72.0));
    let (mut slow, mut free) = (Vec::new(), Vec::new());
    for _ in 0..40 {
        h.step();
        slow.push(left.map(|id| h.engine.actors.get(id).unwrap().pos.y));
        free.push(right.map(|id| h.engine.actors.get(id).unwrap().pos.y));
    }
    for (what, k) in [("sinks", 0), ("floats", 1)] {
        for ticks in [8usize, 12, 16] {
            let (bubble, outside) = (slow[2 * ticks - 1][k], free[ticks - 1][k]);
            let step = (free[ticks][k] - free[ticks - 1][k]).abs();
            assert!((bubble - outside).abs() <= step + 0.01, "it {what}: {bubble} after {} ticks in the bubble, {outside} after {ticks} outside", 2 * ticks);
        }
    }
    assert!(slow[15][0] > 30.0 && slow[15][0] < free[15][0], "the sinking was slower in the bubble");
}

/// A pool from row 26 to the floor at 56, oil above and water below the row `boundary`.
fn oil_on_water(boundary: u32) -> impl Fn(u32, u32) -> Option<([u8; 4], Material)> {
    move |x, y| match (x, y) {
        (_, 56..) | (0..4 | 92.., _) => Some((ROCK, Material::Rock)),
        (_, 26..) if y < boundary => Some((OIL, Material::Oil)),
        (_, 26..) => Some((WATER, Material::Water)),
        _ => None,
    }
}

/// Where a default actor of 16 by 24 dropped into the terrain `generate` makes comes to
/// rest: the y of its feet.
fn rest_in(generate: impl Fn(u32, u32) -> Option<([u8; 4], Material)>) -> f32 {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(generate);
    let id = h.engine.actors.spawn(Actor { half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(48.0, 20.0)) }).unwrap();
    for _ in 0..600 {
        h.step();
    }
    let a = h.engine.actors.get(id).unwrap();
    assert!(a.vel.length() < 0.05, "it came to rest: speed {}", a.vel.length());
    a.pos.y
}

#[test]
fn an_actor_across_oil_on_water_rests_between_the_two_and_moves_smoothly_with_the_layer() {
    let in_oil = rest_in(basin(Material::Oil, OIL));
    let in_water = rest_in(basin(Material::Water, WATER));
    assert!(in_oil > in_water + 2.5, "oil lets it sink further: {in_oil} against {in_water}");
    let rests: Vec<f32> = (28..=54).map(|boundary| rest_in(oil_on_water(boundary))).collect();
    for (boundary, &y) in (28..=54).zip(&rests) {
        assert!(y > in_water - 0.5 && y < in_oil + 0.5, "layer at {boundary}: it rests at {y}, between {in_water} in water and {in_oil} in oil");
    }
    assert!(rests.iter().any(|&y| y > in_water + 0.5 && y < in_oil - 0.5), "somewhere strictly between: {rests:?}");
    // The rule that took the majority liquid's density whole jumped by about 2 pixels where
    // the majority changed hands; adding up every pixel moves it by under 1.
    let biggest = rests.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(biggest <= 1.0, "the layer moved one pixel and it moved {biggest}: {rests:?}");
}

/// A no-gravity actor given a sideways speed of 2 in the pool `h` holds: the share of its
/// speed it keeps from one tick to the next, once its contact is settled.
fn speed_kept_in(h: &mut HeadlessGame<Feel>) -> f32 {
    let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, vel: Vec2::new(2.0, 0.0), half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(30.0, 40.0)) }).unwrap();
    let mut speeds = Vec::new();
    for _ in 0..8 {
        h.step();
        speeds.push(h.engine.actors.get(id).unwrap().vel.x);
    }
    let kept = speeds[7] / speeds[6];
    assert!((speeds[6] / speeds[5] - kept).abs() < 1e-4, "the same share every tick: {speeds:?}");
    kept
}

#[test]
fn with_the_same_input_an_actor_moves_more_slowly_through_oil_and_lava_than_through_water() {
    let kept = |liquid, colour| speed_kept_in(&mut basin_game(Some((liquid, colour))));
    let (water, oil, lava) = (kept(Material::Water, WATER), kept(Material::Oil, OIL), kept(Material::Lava, [240, 100, 30, 255]));
    assert!((water - 0.88).abs() < 1e-4, "water slows it as it always did: it keeps {water}");
    assert!(oil < water - 0.05 && lava < oil - 0.05, "it keeps {water} in water, {oil} in oil, {lava} in lava");
}

#[test]
fn an_actor_half_in_oil_and_half_in_water_is_slowed_by_each_in_proportion_to_its_pixels() {
    // Oil down to row 40, water below; the box runs from row 28 to 52: half of it in each.
    let mut h = basin_game(None);
    h.engine.world.terrain.as_mut().unwrap().generate_materials(oil_on_water(40));
    let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, vel: Vec2::new(2.0, 0.0), half_width: 4.0, height: 24.0, ..Actor::at(Vec2::new(30.0, 52.0)) }).unwrap();
    let mut speeds = Vec::new();
    for _ in 0..8 {
        h.step();
        speeds.push(h.engine.actors.get(id).unwrap().vel.x);
    }
    let kept = speeds[7] / speeds[6];
    assert!((kept - (1.0 - (0.12 + 0.25) / 2.0)).abs() < 1e-4, "half oil, half water: it keeps {kept}");
}

#[test]
fn a_liquid_of_a_games_own_is_as_thick_as_the_drag_its_row_gives_it() {
    let thick = |drag: Option<f32>| {
        let mut h = game();
        let t = h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10);
        let def = MaterialDef::new("tar", Phase::Liquid, 100);
        let tar = t.define_material(MaterialDef { drag: drag.unwrap_or(def.drag), ..def }).unwrap();
        t.generate_materials(basin(tar, [20, 20, 24, 255]));
        speed_kept_in(&mut h)
    };
    assert!((thick(None) - 0.88).abs() < 1e-4, "a liquid is water's thickness unless its row says more");
    assert!((thick(Some(0.4)) - 0.6).abs() < 1e-4, "a drag of 0.4 keeps 0.6");
    assert!((thick(Some(0.0)) - 1.0).abs() < 1e-4, "a drag of 0 does not slow it");
}

#[test]
fn a_drag_outside_0_to_1_slows_an_actor_to_a_stop_or_not_at_all_and_never_reverses_it() {
    let sideways_speeds = |drag: f32| {
        let mut h = game();
        let t = h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10);
        let def = MaterialDef::new("tar", Phase::Liquid, 100);
        let tar = t.define_material(MaterialDef { drag, ..def }).unwrap();
        t.generate_materials(basin(tar, [20, 20, 24, 255]));
        let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, vel: Vec2::new(2.0, 0.0), half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(30.0, 40.0)) }).unwrap();
        (0..6).map(|_| { h.step(); h.engine.actors.get(id).unwrap().vel.x }).collect::<Vec<_>>()
    };
    let too_thick = sideways_speeds(2.0);
    assert!(too_thick.iter().all(|&v| v == 0.0), "a drag of 2 stops it and holds it still: {too_thick:?}");
    let negative = sideways_speeds(-0.5);
    assert!(negative.iter().all(|&v| (v - 2.0).abs() < 1e-4), "a drag below 0 does not speed it up: {negative:?}");
}

#[test]
fn a_contact_across_two_liquids_names_the_majority_one_and_adds_up_both() {
    let mut r = World::new();
    let t = r.create_terrain(100, 100, Vec2::ZERO, 10);
    // A quarter oil above three quarters water.
    t.generate_materials(|_, y| if y < 25 { Some((OIL, Material::Oil)) } else { Some((WATER, Material::Water)) });
    let c = t.contact(Vec2::ZERO, Vec2::new(100.0, 100.0));
    assert_eq!((c.liquid, c.liquid_material, c.liquid_density), (1.0, Some(Material::Water), 100));
    assert!((c.displaced_density - (0.25 * 80.0 + 0.75 * 100.0)).abs() < 1e-3, "{}", c.displaced_density);
    assert!((c.liquid_drag - (0.25 * 0.25 + 0.75 * 0.12)).abs() < 1e-5, "{}", c.liquid_drag);
    // Over dry ground half of the box adds up to half of the water's numbers.
    t.generate_materials(|_, y| (y >= 50).then_some((WATER, Material::Water)));
    let c = t.contact(Vec2::ZERO, Vec2::new(100.0, 100.0));
    assert!((c.displaced_density - 50.0).abs() < 1e-3 && (c.liquid_drag - 0.06).abs() < 1e-5, "{c:?}");
}

#[test]
fn a_world_save_restores_floating_and_sinking_actors_and_refuses_a_format_older_than_the_oldest_it_reads() {
    let mut h = basin_game(Some((Material::Water, WATER)));
    let float = h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(24.0, 54.0)) }).unwrap();
    let sink = h.engine.actors.spawn(stone(48.0, 30.0)).unwrap();
    let ghost = h.engine.actors.spawn(Actor { ignores_liquid: true, ..stone(72.0, 30.0) }).unwrap();
    for _ in 0..12 {
        h.step();
    }
    let save = h.engine.save_world_cpu().unwrap();
    let mut restored = game();
    restored.engine.load_world(&save).unwrap();
    assert_eq!(restored.engine.state_hash(), h.engine.state_hash());
    assert!(restored.engine.actors.get(ghost).unwrap().ignores_liquid);
    let (was, now) = (h.engine.actors.get(float).unwrap().contact, restored.engine.actors.get(float).unwrap().contact);
    assert!(was.depth > 0 && now == was, "the depth a floating actor had comes back: {was:?}, {now:?}");
    assert!(!restored.engine.actors.get(float).unwrap().ignores_liquid && !restored.engine.actors.get(sink).unwrap().ignores_liquid);
    for tick in 0..120 {
        h.step();
        restored.step();
        for id in [float, sink, ghost] {
            let (a, b) = (h.engine.actors.get(id).unwrap(), restored.engine.actors.get(id).unwrap());
            assert_eq!((a.pos, a.vel, a.on_ground), (b.pos, b.vel, b.on_ground), "{id:?} at tick {tick} after the load");
        }
    }
    assert!(restored.engine.actors.get(sink).unwrap().on_ground, "it sank on after the load");
    let mut old = save.clone();
    old.format_version = OLDEST_SAVE_FORMAT_VERSION - 1;
    let refused = restored.engine.load_world(&old).unwrap_err();
    assert!(refused.contains("unsupported world save format version"), "{refused}");
}

#[test]
fn a_contact_report_sees_liquid_fire_heat_charge_and_gas() {
    let mut r = World::new();
    let t = r.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (0..16, 40..64) => Some((WATER, Material::Water)),
        (16..32, 40..64) => Some((OIL, Material::Oil)),
        (32..48, 20..40) => Some(([70, 66, 64, 255], Material::Smoke)),
        (48..56, 39) => Some((WOOD, Material::Wood)),
        (_, 40..) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    // A box half in water, half above it.
    let c = t.contact(Vec2::new(0.0, 28.0), Vec2::new(16.0, 52.0));
    assert_eq!((c.liquid, c.liquid_material, c.liquid_density), (0.5, Some(Material::Water), 100));
    assert!(!c.burning && c.gas.is_none() && c.charge == 0 && c.struck == 0);
    // Across water and oil: more of it in oil.
    let c = t.contact(Vec2::new(4.0, 40.0), Vec2::new(32.0, 48.0));
    assert_eq!((c.liquid, c.liquid_material, c.liquid_density), (1.0, Some(Material::Oil), 80));
    // In smoke.
    assert_eq!(t.contact(Vec2::new(36.0, 24.0), Vec2::new(44.0, 36.0)).gas, Some(Material::Smoke));
    // Standing on wood that burns: touching fire, though the box is all air.
    t.ignite_circle(Vec2::new(52.0, 39.5), 4.0);
    t.simulate(0);
    let c = t.contact(Vec2::new(48.0, 15.0), Vec2::new(56.0, 39.0));
    assert!(c.burning && c.liquid == 0.0, "{c:?}");
    // A box down to the wood holds the flames, and their heat.
    let c = t.contact(Vec2::new(48.0, 15.0), Vec2::new(56.0, 40.0));
    assert!(c.burning && c.heat > 50, "{c:?}");
    // A box well away from it feels none of it.
    assert!(!t.contact(Vec2::new(70.0, 15.0), Vec2::new(78.0, 39.0)).burning);
    // A discharge into the water: charged, and struck until the terrain moves on.
    t.discharge(Vec2::new(8.5, 50.5), 200);
    let c = t.contact(Vec2::new(0.0, 40.0), Vec2::new(16.0, 64.0));
    assert!(c.charge > 100 && c.struck == c.charge, "{c:?}");
    t.simulate(1);
    let c = t.contact(Vec2::new(0.0, 40.0), Vec2::new(16.0, 64.0));
    assert!(c.charge > 0 && c.struck == 0, "charged still, but no longer struck: {c:?}");
}

#[test]
fn sensed_events_are_in_the_snapshot_and_a_rewind_replays_them() {
    let mut h = game();
    h.engine.world.keep_edits(100_000);
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let a = h.engine.actors.spawn(Actor { ignores_liquid: false, ..senser(60.0, 10.0) }).unwrap();
    h.engine.game.every = 15;
    h.engine.game.at = Vec2::new(70.5, 40.5);
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..150 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.actors.sensed().len()));
        h.step();
    }
    assert!(h.engine.game.count(a, |s| matches!(s, Sensed::Shocked(_))) >= 5);
    // Back to a tick with an event waiting, and on again.
    let back = (60..150).find(|&i| seen[i].1 > 0).unwrap();
    assert_eq!(h.engine.rewind(&mut ring, back as u64), Ok(back as u64));
    assert_eq!(h.engine.state_hash(), seen[back].0);
    assert_eq!(h.engine.actors.sensed().len(), seen[back].1);
    for (i, expected) in seen.iter().enumerate().skip(back + 1) {
        h.step();
        assert_eq!(h.engine.state_hash(), expected.0, "at tick {i}");
    }
}

#[test]
fn an_actor_that_enters_a_liquid_and_leaves_it_reports_one_splash_each_way() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let a = h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 10.0)) }).unwrap();
    for _ in 0..120 {
        h.step();
    }
    let g = &h.engine.game;
    let entered = g.splashes_of(a, SplashKind::Entered);
    assert_eq!(entered.len(), 1, "{:?}", g.splashes);
    let s = entered[0];
    assert_eq!(s.liquid, Material::Water);
    assert_eq!(s.pos.x, 60.0);
    assert!((36.0..=46.0).contains(&s.pos.y), "its feet were at the surface, which is at row 36: {}", s.pos.y);
    assert!(s.vel.y > 2.0, "it fell in fast: {:?}", s.vel);
    assert!(g.splashes_of(a, SplashKind::Left).is_empty());
    // Lifted out and set on the rock beside the pool, moving.
    {
        let actor = h.engine.actors.get_mut(a).unwrap();
        actor.pos = Vec2::new(20.0, 30.0);
        actor.vel = Vec2::new(0.0, -3.0);
    }
    for _ in 0..60 {
        h.step();
    }
    let g = &h.engine.game;
    let left = g.splashes_of(a, SplashKind::Left);
    assert_eq!(left.len(), 1, "{:?}", g.splashes);
    assert_eq!((left[0].liquid, left[0].pos, left[0].vel), (Material::Water, Vec2::new(20.0, 30.0), Vec2::new(0.0, -3.0)));
    assert_eq!(g.splashes.iter().filter(|s| s.actor == a).count(), 2, "nothing else");
}

#[test]
fn an_actor_bobbing_at_the_surface_reports_no_more_splashes() {
    let mut h = basin_game(Some((Material::Water, WATER)));
    let a = h.engine.actors.spawn(Actor { half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(48.0, 20.0)) }).unwrap();
    for _ in 0..600 {
        h.step();
    }
    assert!(h.engine.actors.get(a).unwrap().contact.liquid > 0.0);
    let g = &h.engine.game;
    assert_eq!(g.splashes.len(), 1, "one on the way in and none after: {:?}", g.splashes);
    assert_eq!(g.splashes[0].kind, SplashKind::Entered);
}

#[test]
fn splashes_and_sensed_events_each_keep_their_own_rule_for_who_gets_them() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let body = |x: f32| Actor { half_width: 3.0, height: 10.0, ..Actor::at(Vec2::new(x, 10.0)) };
    let senses = h.engine.actors.spawn(Actor { senses: true, ..body(50.0) }).unwrap();
    let silent = h.engine.actors.spawn(body(60.0)).unwrap();
    let ignores = h.engine.actors.spawn(Actor { senses: true, ignores_liquid: true, ..body(70.0) }).unwrap();
    // The one that ignores liquid falls to the bottom of the pool, in it.
    for _ in 0..120 {
        h.step();
    }
    let g = &h.engine.game;
    let entered = |s: Sensed| s == Sensed::EnteredLiquid(Material::Water);
    assert_eq!((g.count(senses, entered), g.splashes_of(senses, SplashKind::Entered).len()), (1, 1), "an actor that senses gets both");
    assert_eq!((g.count(silent, entered), g.splashes_of(silent, SplashKind::Entered).len()), (0, 1), "one that does not sense gets the splash only");
    let ignored = g.splashes.iter().filter(|s| s.actor == ignores).count();
    assert_eq!((g.count(ignores, entered), ignored), (1, 0), "one that senses and ignores liquid gets the event only");
}

#[test]
fn more_splashes_in_one_tick_than_the_list_holds_are_dropped_and_counted() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let crowd = MAX_SPLASHES + 36;
    for _ in 0..crowd {
        h.engine.actors.spawn(Actor { half_width: 3.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 10.0)) }).unwrap();
    }
    for _ in 0..60 {
        h.step();
        assert!(h.engine.actors.splashes().len() <= MAX_SPLASHES);
    }
    assert_eq!(h.engine.game.splashes.len(), MAX_SPLASHES, "they all fell in together");
    assert_eq!(h.engine.actors.dropped_splashes() as usize, crowd - MAX_SPLASHES);
}

#[test]
fn splashes_are_in_the_snapshot_and_a_rewind_replays_them() {
    let mut h = game();
    h.engine.world.keep_edits(100_000);
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    let a = h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 10.0)) }).unwrap();
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..100 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.actors.splashes().to_vec()));
        h.step();
    }
    assert_eq!(h.engine.game.splashes_of(a, SplashKind::Entered).len(), 1);
    let back = (0..100).find(|&i| !seen[i].1.is_empty()).unwrap();
    h.engine.game.splashes.clear();
    assert_eq!(h.engine.rewind(&mut ring, back as u64), Ok(back as u64));
    assert_eq!(h.engine.state_hash(), seen[back].0);
    assert_eq!(h.engine.actors.splashes(), seen[back].1.as_slice());
    for (i, expected) in seen.iter().enumerate().skip(back + 1) {
        h.step();
        assert_eq!(h.engine.state_hash(), expected.0, "at tick {i}");
    }
    assert_eq!(h.engine.game.splashes.len(), 1, "the replay shows the splash again");
}

#[test]
fn a_world_save_keeps_the_splashes_waiting() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 10.0)) }).unwrap();
    while h.engine.actors.splashes().is_empty() {
        h.step();
    }
    let save = h.engine.save_world_cpu().unwrap();
    let mut restored = game();
    restored.engine.load_world(&save).unwrap();
    assert_eq!(restored.engine.actors.splashes(), h.engine.actors.splashes());
    assert_eq!(restored.engine.state_hash(), h.engine.state_hash());
    h.step();
    restored.step();
    assert_eq!(restored.engine.game.splashes, h.engine.game.splashes, "the restored game is shown the splash");
    assert_eq!(restored.engine.game.splashes.len(), 1);
}

#[test]
fn a_game_can_feed_a_splash_into_its_own_wave_surface() {
    let mut h = game();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
    h.engine.game.surface = Some(WaterSurface::new(40.0, 80.0, 36.0, 21).idle_wave(0.0));
    h.engine.actors.spawn(Actor { half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 10.0)) }).unwrap();
    let still = |h: &HeadlessGame<Feel>| h.engine.game.surface.as_ref().unwrap().velocities().iter().all(|&v| v == 0.0);
    while h.engine.game.splashes.is_empty() {
        assert!(still(&h), "the surface moves only for a splash");
        h.step();
    }
    let surface = h.engine.game.surface.as_ref().unwrap();
    let speed_at = |x: f32| surface.velocities()[(0..surface.cols()).min_by(|&a, &b| (surface.col_x(a) - x).abs().total_cmp(&(surface.col_x(b) - x).abs())).unwrap()];
    assert!(speed_at(60.0) > 1.0, "the surface was pushed down where it went in: {}", speed_at(60.0));
    assert_eq!(speed_at(42.0), 0.0, "and not far from there");
}

#[cfg(feature = "lua")]
mod lua {
    use super::*;

    /// Counts what it senses in its vars, and checks `world.contact` against what Rust
    /// says when asked with `check`.
    const FEELER: &str = "
return {
    shocked = function(self, strength)
        self.vars.shocks = (self.vars.shocks or 0) + 1
        self.vars.strength = strength
    end,
    entered_liquid = function(self, material)
        self.vars.entered = (self.vars.entered or 0) + 1
        self.vars.material = material
    end,
    check = function(self, who, liquid, material, burning)
        if who ~= self then return end
        local c = world.contact(self)
        assert(c.liquid == liquid, `liquid {c.liquid} against {liquid}`)
        assert((c.liquid_material or -1) == material, `liquid material {c.liquid_material} against {material}`)
        assert((if c.burning then 1 else 0) == burning, `burning {c.burning}`)
        self.vars.checked = (self.vars.checked or 0) + 1
    end,
    check_depth = function(self, who, depth)
        if who ~= self then return end
        local c = world.contact(self)
        assert(c.depth == depth, `depth {c.depth} against {depth}`)
        self.vars.depths = (self.vars.depths or 0) + 1
    end,
    tally_depth = function(self, who, n)
        if who ~= self then return end
        assert(self.vars.depths == n, `checked {self.vars.depths} times, expected {n}`)
    end,
    check_fields = function(self, who, heat, charge, struck)
        if who ~= self then return end
        local c = world.contact(self)
        assert(c.heat == heat, `heat {c.heat} against {heat}`)
        assert(c.charge == charge, `charge {c.charge} against {charge}`)
        assert(c.struck == struck, `struck {c.struck} against {struck}`)
    end,
    tally = function(self, who, shocks, entered, checked)
        if who ~= self then return end
        assert(self.senses, 'a behaviour with element hooks senses')
        assert(self.vars.shocks == shocks, `shocked {self.vars.shocks} times, expected {shocks}`)
        assert(self.vars.entered == entered, `entered {self.vars.entered} times`)
        assert(self.vars.material == 2, `entered material {self.vars.material}`)
        assert(self.vars.checked == checked, `checked {self.vars.checked} times, expected {checked}`)
    end,
}";

    fn no_errors(h: &mut HeadlessGame<Feel>) {
        let errors = h.engine.scripts.take_errors();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn ignores_liquid_is_a_field_in_lua_and_an_actor_that_sets_it_falls_through_water() {
        let mut h = basin_game(Some((Material::Water, WATER)));
        h.engine.scripts.load_source("ghost", "return { spawn = function(self) assert(self.ignores_liquid == false, 'off by default'); self.ignores_liquid = true; assert(self.ignores_liquid == true) end }").unwrap();
        let body = |x: f32| Actor { half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(x, 20.0)) };
        let ghost = h.engine.ctx().spawn_scripted("ghost", body(24.0)).unwrap();
        let plain = h.engine.actors.spawn(body(72.0)).unwrap();
        for _ in 0..400 {
            h.step();
        }
        no_errors(&mut h);
        assert!(h.engine.actors.get(ghost).unwrap().ignores_liquid && !h.engine.actors.get(plain).unwrap().ignores_liquid);
        let (ghost, plain) = (h.engine.actors.get(ghost).unwrap(), h.engine.actors.get(plain).unwrap());
        assert!(ghost.on_ground && ghost.pos.y == 56.0, "it fell to the bottom: {}", ghost.pos);
        assert!(!plain.on_ground && plain.pos.y < 50.0, "one that does not ignore liquid floats: {}", plain.pos);
    }

    #[test]
    fn world_contact_depth_in_lua_agrees_with_rust_in_air_in_water_and_past_the_cap() {
        let mut h = game();
        h.engine.world.create_terrain(96, 200, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 20).then_some((WATER, Material::Water)));
        h.engine.scripts.load_source("feeler", FEELER).unwrap();
        let a = h.engine.ctx().spawn_scripted("feeler", Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(48.0, 10.0)) }).unwrap();
        let check = h.engine.actors.hook("check_depth");
        let mut seen = Vec::new();
        for feet in [10.0, 20.0, 21.0, 30.0, 83.0, 84.0, 85.0, 190.0] {
            h.engine.actors.get_mut(a).unwrap().pos.y = feet;
            let (min, max) = h.engine.sim.actors.get(a).unwrap().bounds();
            let depth = h.engine.world.terrain.as_ref().unwrap().contact(min, max).depth;
            seen.push(depth);
            h.engine.actors.broadcast(check, &[HookArg::Actor(a), HookArg::Number(depth as f64)]);
            h.step();
            no_errors(&mut h);
        }
        assert_eq!(seen, [0, 0, 1, 10, 63, 64, 64, 64], "what Rust reports");
        let tally = h.engine.actors.hook("tally_depth");
        h.engine.actors.broadcast(tally, &[HookArg::Actor(a), HookArg::Number(8.0)]);
        h.step();
        no_errors(&mut h);
    }

    #[test]
    fn world_contact_in_lua_agrees_with_rust_and_the_hooks_run_once_each() {
        let mut h = game();
        h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pool);
        h.engine.scripts.load_source("feeler", FEELER).unwrap();
        // Held still in the pool, half in the water.
        let a = h.engine.ctx().spawn_scripted("feeler", Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(60.0, 41.0)) }).unwrap();
        assert!(h.engine.actors.get(a).unwrap().senses);
        let (check, fields, tally) = (h.engine.actors.hook("check"), h.engine.actors.hook("check_fields"), h.engine.actors.hook("tally"));
        let mut checked = 0;
        for tick in 0..60 {
            {
                if tick % 20 == 10 {
                    h.engine.world.terrain.as_mut().unwrap().discharge(Vec2::new(70.5, 50.5), 180);
                }
                if tick % 5 == 0 || tick % 20 == 10 {
                    // What Rust says the actor's box touches now, which is what the
                    // scripts will see when they run in this tick.
                    let (min, max) = h.engine.sim.actors.get(a).unwrap().bounds();
                    let c = h.engine.sim.world.terrain.as_ref().unwrap().contact(min, max);
                    let n = |v: f64| HookArg::Number(v);
                    h.engine.actors.broadcast(check, &[HookArg::Actor(a), n(c.liquid as f64), n(c.liquid_material.map_or(-1.0, |m| m.id() as f64)), n(c.burning as u8 as f64)]);
                    h.engine.actors.broadcast(fields, &[HookArg::Actor(a), n(c.heat as f64), n(c.charge as f64), n(c.struck as f64)]);
                    assert!(tick % 20 != 10 || c.struck > 0, "a discharge reached it at tick {tick}");
                    h.step();
                    checked += 1;
                    let c2 = h.engine.actors.get(a).unwrap().contact;
                    assert_eq!(c2, c, "the actor's own contact, taken in that tick, is the same");
                    no_errors(&mut h);
                    continue;
                }
            }
            h.step();
            no_errors(&mut h);
        }
        // Three discharges, each felt once; in the water from the first tick, entered once.
        h.engine.actors.broadcast(tally, &[HookArg::Actor(a), HookArg::Number(3.0), HookArg::Number(1.0), HookArg::Number(checked as f64)]);
        h.step();
        no_errors(&mut h);
    }
}

#[test]
fn swimmers_in_pictures() {
    let mut h = game();
    h.engine.renderer.settings.lighting = false;
    // Water on the left, oil on the right, a wall between them.
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) | (0..4 | 92.., _) | (46..50, 20..) => Some((ROCK, Material::Rock)),
        (4..46, 26..56) => Some((WATER, Material::Water)),
        (50..92, 26..56) => Some((OIL, Material::Oil)),
        _ => None,
    });
    h.engine.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([150, 170, 190]));
    let swimmer = |x: f32| Actor { half_width: 8.0, height: 24.0, ..Actor::at(Vec2::new(x, 20.0)) };
    let ids = [h.engine.actors.spawn(swimmer(25.0)).unwrap(), h.engine.actors.spawn(swimmer(71.0)).unwrap()];
    for _ in 0..600 {
        h.step();
    }
    std::fs::create_dir_all("target/shots/32").unwrap();
    h.engine.game.boxes = ids.iter().map(|&id| h.engine.actors.get(id).unwrap().bounds()).collect();
    h.render();
    h.save_final("target/shots/32/swimmers.png").unwrap();
}

#[test]
fn a_contact_report_over_more_than_65535_pixels_of_one_liquid_still_names_it() {
    // 66,000 pixels of water above 24,000 of oil: water is the most of it.
    let mut r = World::new();
    let t = r.create_terrain(300, 300, Vec2::ZERO, 10);
    t.generate_materials(|_, y| if y < 220 { Some((WATER, Material::Water)) } else { Some((OIL, Material::Oil)) });
    let c = t.contact(Vec2::ZERO, Vec2::new(300.0, 300.0));
    assert_eq!((c.liquid, c.liquid_material, c.liquid_density), (1.0, Some(Material::Water), 100));
}

/// A pool of water 30 deep for a box 10 high held still at `feet` in it: what it reports.
fn held_in_the_basin(feet: f32) -> Contact {
    let mut h = basin_game(Some((Material::Water, WATER)));
    let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(48.0, feet)) }).unwrap();
    h.step();
    h.engine.actors.get(id).unwrap().contact
}

#[test]
fn depth_is_zero_out_of_liquid_and_grows_with_the_liquid_above_the_feet() {
    // The water's surface is at row 26 and the box 10 high.
    assert_eq!(held_in_the_basin(20.0).depth, 0, "in the air");
    assert_eq!(held_in_the_basin(26.0).depth, 0, "standing on the surface, feet not yet in");
    let depths: Vec<u8> = [27.0, 30.0, 35.0, 36.0, 45.0, 56.0].map(|y| held_in_the_basin(y).depth).to_vec();
    assert_eq!(depths, [1, 4, 9, 10, 19, 30], "one for each pixel of liquid above the feet");
    assert!(depths[2] < 10 && depths[3] >= 10, "the head is under from a depth of its height on");
    assert!(held_in_the_basin(56.0).liquid == 1.0 && held_in_the_basin(30.0).liquid < 1.0);
}

#[test]
fn depth_stops_at_the_cap_in_liquid_deeper_than_it() {
    let cap = Contact::MAX_DEPTH;
    let mut h = game();
    h.engine.world.create_terrain(96, 200, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 20).then_some((WATER, Material::Water)));
    let depth_at = |h: &mut HeadlessGame<Feel>, feet: f32| {
        let id = h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(48.0, feet)) }).unwrap();
        h.step();
        let depth = h.engine.actors.get(id).unwrap().contact.depth;
        h.engine.actors.despawn(id);
        depth
    };
    let cap_feet = 20.0 + cap as f32;
    assert_eq!(depth_at(&mut h, cap_feet - 1.0), cap - 1);
    assert_eq!(depth_at(&mut h, cap_feet), cap);
    assert_eq!(depth_at(&mut h, cap_feet + 1.0), cap, "one pixel past it");
    assert_eq!(depth_at(&mut h, 190.0), cap, "far past it");
    assert!(cap >= 32, "well above the tallest actor in the examples, which is 32 high");
}

#[test]
fn a_depth_across_oil_floating_on_water_counts_both_liquids() {
    let mut h = basin_game(None);
    h.engine.world.terrain.as_mut().unwrap().generate_materials(oil_on_water(40));
    let held = |feet: f32| Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(48.0, feet)) };
    let (in_oil, across, in_water) = (h.engine.actors.spawn(held(36.0)).unwrap(), h.engine.actors.spawn(held(50.0)).unwrap(), h.engine.actors.spawn(held(56.0)).unwrap());
    h.step();
    let depth = |id| h.engine.actors.get(id).unwrap().contact.depth;
    assert_eq!(depth(in_oil), 10, "oil from row 26 to the feet at 36");
    assert_eq!(depth(across), 24, "10 pixels of water, then 14 of oil, with no end at the change");
    assert_eq!(depth(in_water), 30, "all of the oil and the water below it");
}

#[test]
fn an_actor_that_ignores_liquid_reports_no_depth_where_one_that_does_not_reports_it() {
    let mut h = basin_game(Some((Material::Water, WATER)));
    let held = |x: f32, ignores_liquid: bool| Actor { ignores_liquid, gravity: 0.0, collides: false, half_width: 4.0, height: 10.0, ..Actor::at(Vec2::new(x, 50.0)) };
    let (ghost, plain) = (h.engine.actors.spawn(held(30.0, true)).unwrap(), h.engine.actors.spawn(held(60.0, false)).unwrap());
    h.step();
    assert_eq!(h.engine.actors.get(ghost).unwrap().contact.depth, 0);
    assert_eq!(h.engine.actors.get(plain).unwrap().contact.depth, 24);
}

#[test]
fn a_game_that_allows_a_jump_only_at_the_surface_keeps_a_swimmer_in_until_its_head_is_out() {
    let mut h = basin_game(Some((Material::Water, WATER)));
    // Two swimmers, denser than water, on the bottom of the pool, 24 high, with the jump key held. The game lets
    // one jump out of the water only once its head is out, and the other whenever it likes.
    let body = |x: f32| Actor { density: 150.0, half_width: 4.0, height: 24.0, ..Actor::at(Vec2::new(x, 56.0)) };
    let (careful, careless) = (h.engine.actors.spawn(body(24.0)).unwrap(), h.engine.actors.spawn(body(72.0)).unwrap());
    h.engine.game.swimmers = vec![(careful, true), (careless, false)];
    h.step();
    let (mut careful_out, mut careless_out, mut surfaced) = (None, None, None);
    for tick in 1..200 {
        let before = h.engine.actors.get(careful).unwrap().contact.depth;
        h.step();
        let (a, b) = (h.engine.actors.get(careful).unwrap(), h.engine.actors.get(careless).unwrap());
        if before >= 24 {
            assert!(a.contact.depth > 0 && a.pos.y > 26.0, "its head was under at tick {tick}, and it was still in the water after it: depth {} at {}", a.contact.depth, a.pos);
        }
        if surfaced.is_none() && a.contact.depth > 0 && a.contact.depth < 24 {
            surfaced = Some(tick);
        }
        if careful_out.is_none() && a.contact.depth == 0 {
            careful_out = Some(tick);
        }
        if careless_out.is_none() && b.contact.depth == 0 {
            careless_out = Some(tick);
        }
    }
    let (surfaced, careful_out, careless_out) = (surfaced.expect("it came up to the surface"), careful_out.expect("it got out"), careless_out.expect("the other got out"));
    assert!(surfaced < careful_out, "it surfaced at tick {surfaced} and left the water at {careful_out}");
    assert!(careless_out < careful_out, "jumping from the bottom, the other was out at tick {careless_out}, before this one at {careful_out}");
}
