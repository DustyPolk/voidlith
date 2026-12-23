//! A world seen from above (SPEC.md sections 7, 15.3, 15.4 and 15.6): actors walk
//! a floor in eight directions with no gravity, stop at walls on either axis, wade through
//! liquids and lying snow, and keep the way they face. No test here needs a GPU but the two
//! at the end, which read and write a World Save through the engine.
#![cfg(all(feature = "sim-world", feature = "sim-actors"))]

use voidlith::headless::HeadlessSim;
use voidlith::prelude::*;
use voidlith::sim::View;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::actors::{Actors, Facing};
use voidlith::world::solids::Obstacle;
use voidlith::world::walk::WalkKind;

const SIZE: u32 = 96;
const MID: Vec2 = Vec2::splat(48.0);
const ROCK: [u8; 4] = [92, 84, 78, 255];
const SAND: [u8; 4] = [214, 186, 112, 255];
const SNOW: [u8; 4] = [236, 240, 248, 255];
const WATER: [u8; 4] = [40, 90, 200, 255];

/// A world in `view` with a terrain of `SIZE` pixels square made by `ground`.
fn world(view: View, ground: impl FnMut(u32, u32) -> Option<([u8; 4], Material)>) -> World {
    let mut world = World::in_view(view);
    world.create_terrain(SIZE, SIZE, Vec2::ZERO, 0).generate_materials(ground);
    world
}

/// A yard with a rock wall eight pixels thick all round.
fn walled(view: View) -> World {
    world(view, |x, y| (x < 8 || y < 8 || x >= 88 || y >= 88).then_some((ROCK, Material::Rock)))
}

fn step(actors: &mut Actors, world: &World) {
    actors.step(world, &[], 1000.0 / 60.0);
}

#[test]
fn walks_in_eight_directions() {
    let world = world(View::TopDown, |_, _| None);
    for facing in Facing::ALL {
        let mut actors = Actors::new(4);
        // `Actor::at`, as a side-view game spawns one: its default gravity pulls it nowhere here.
        let id = actors.spawn(Actor { vel: facing.dir() * 1.5, ..Actor::at(MID) }).unwrap();
        for _ in 0..20 {
            step(&mut actors, &world);
            assert!(actors.get(id).unwrap().on_ground, "{facing:?}: an actor seen from above stands on the floor");
        }
        let (went, way) = (actors.get(id).unwrap().pos - MID, facing.step().as_vec2());
        assert!((went.length() - 30.0).abs() < 0.01, "{facing:?}: went {went}");
        assert!(went.perp_dot(way).abs() < 0.01 && went.dot(way) > 0.0, "{facing:?}: went {went}, not along {way}");
        if way.x == 0.0 || way.y == 0.0 {
            assert_eq!(went * way.perp(), Vec2::ZERO, "{facing:?}: drifted off its axis");
        }
        assert_eq!(actors.facing(id), Some(facing));
    }
}

#[test]
fn keeps_its_facing_when_it_stops() {
    let (world, mut actors) = (world(View::TopDown, |_, _| None), Actors::new(4));
    let id = actors.spawn(Actor { vel: Vec2::new(-1.0, 0.0), ..Actor::at(MID) }).unwrap();
    assert_eq!(actors.facing(id), Some(Facing::South), "a new actor faces south");
    for _ in 0..5 {
        step(&mut actors, &world);
    }
    actors.get_mut(id).unwrap().vel = Vec2::ZERO;
    for _ in 0..5 {
        step(&mut actors, &world);
    }
    assert_eq!((actors.facing(id), actors.get(id).unwrap().pos), (Some(Facing::West), MID - Vec2::new(5.0, 0.0)));
    // A slot used again starts facing south, whatever the actor before it faced.
    actors.despawn(id);
    assert_eq!(actors.facing(id), None);
    let next = actors.spawn(Actor::at(MID)).unwrap();
    assert_eq!((next.index(), actors.facing(next)), (id.index(), Some(Facing::South)));
}

#[test]
fn face_turns_it_until_it_moves() {
    let (world, mut actors) = (world(View::TopDown, |_, _| None), Actors::new(4));
    let id = actors.spawn(Actor::at(MID)).unwrap();
    actors.face(id, Facing::North);
    step(&mut actors, &world);
    assert_eq!(actors.facing(id), Some(Facing::North), "standing still, it keeps the way it was turned");
    actors.get_mut(id).unwrap().vel = Vec2::new(1.0, 0.0);
    step(&mut actors, &world);
    assert_eq!(actors.facing(id), Some(Facing::East));

    // In a side view no movement turns it: `flip` is the side view's facing.
    let (side, mut actors) = (World::new(), Actors::new(4));
    let id = actors.spawn(Actor { vel: Vec2::new(1.0, 0.0), gravity: 0.0, ..Actor::at(MID) }).unwrap();
    actors.face(id, Facing::West);
    step(&mut actors, &side);
    assert_eq!((actors.facing(id), actors.get(id).unwrap().pos), (Some(Facing::West), MID + Vec2::new(1.0, 0.0)));
}

#[test]
fn stops_at_a_wall_on_either_axis() {
    let world = walled(View::TopDown);
    for facing in [Facing::East, Facing::West, Facing::South, Facing::North] {
        let mut actors = Actors::new(4);
        let id = actors.spawn(Actor { vel: facing.dir() * 2.3, ..Actor::at(MID) }).unwrap();
        let mut ticks = 0;
        while !actors.get(id).unwrap().hit_wall {
            step(&mut actors, &world);
            ticks += 1;
            assert!(ticks < 60, "{facing:?}: it never met the wall");
        }
        let a = actors.get(id).unwrap();
        let (min, max) = a.bounds();
        let flush = match facing {
            Facing::East => max.x == 88.0,
            Facing::West => min.x == 8.0,
            Facing::South => max.y == 88.0,
            _ => min.y == 8.0,
        };
        assert!(flush, "{facing:?}: its box, {min} to {max}, does not rest against the wall");
        assert_eq!(a.vel, Vec2::ZERO, "{facing:?}: the wall takes the speed toward it");
        assert_eq!((a.pos - MID) * facing.step().as_vec2().perp(), Vec2::ZERO, "{facing:?}: it left its line");
    }
}

#[test]
fn slides_along_a_wall_on_a_diagonal() {
    let world = walled(View::TopDown);
    let mut actors = Actors::new(4);
    // A stick held south-east: the game sets the velocity again every tick.
    let id = actors.spawn(Actor::at(Vec2::new(70.0, 30.0))).unwrap();
    let mut slid = 0;
    for _ in 0..30 {
        let before = actors.get(id).unwrap().pos;
        actors.get_mut(id).unwrap().vel = Facing::SouthEast.dir() * 1.5;
        step(&mut actors, &world);
        let a = actors.get(id).unwrap();
        if a.hit_wall {
            assert_eq!((a.vel.x, a.pos.x + a.half_width), (0.0, 88.0), "the east wall stops it going east");
            assert!(a.vel.y > 1.0 && a.pos.y > before.y, "and leaves it going south");
            slid += 1;
        }
        assert_eq!(actors.facing(id), Some(Facing::SouthEast), "it faces the way it is told to go, wall or no wall");
    }
    assert!(slid > 10, "it slid along the wall for {slid} ticks");

    // Walked into a corner once and left alone, it meets both walls in one tick, stops on
    // both axes and still faces the corner.
    let id = actors.spawn(Actor { vel: Facing::SouthEast.dir() * 1.5, ..Actor::at(Vec2::new(70.0, 73.0)) }).unwrap();
    for _ in 0..40 {
        step(&mut actors, &world);
    }
    let a = actors.get(id).unwrap();
    assert_eq!((a.vel, a.pos, actors.facing(id)), (Vec2::ZERO, Vec2::new(85.0, 88.0), Some(Facing::SouthEast)));
}

#[test]
fn faces_the_diagonal_against_a_wall_at_any_rate() {
    // In a fast bubble an actor takes two steps in a tick, and the first one's wall takes an
    // axis of its velocity away; it still faces the way the game sent it, as at rate 1.
    let world = walled(View::TopDown);
    for rate in [2.0, 0.5] {
        let mut bubbles = Bubbles::default();
        assert!(bubbles.set(1, BubbleShape::rect(Vec2::ZERO, Vec2::splat(SIZE as f32)), rate));
        let mut actors = Actors::new(4);
        let id = actors.spawn(Actor::at(Vec2::new(80.0, 30.0))).unwrap();
        let mut steps = 0;
        for _ in 0..20 {
            actors.clock(&bubbles);
            actors.get_mut(id).unwrap().vel = Facing::SouthEast.dir() * 1.5;
            steps += actors.get(id).unwrap().time.steps as u32;
            step(&mut actors, &world);
        }
        let a = actors.get(id).unwrap();
        assert_eq!((steps, a.pos.x + a.half_width), ((20.0 * rate) as u32, 88.0), "rate {rate}: it walks against the east wall");
        assert_eq!(actors.facing(id), Some(Facing::SouthEast), "rate {rate}: it faces the way it is told to go");
    }
}

#[test]
fn does_not_step_up() {
    // A floor for the side view to stand on, and one pixel of rock on it in the way.
    let ground = |x: u32, y: u32| (y >= 50 || (x == 60 && y == 49)).then_some((ROCK, Material::Rock));
    let walk = |view: View| {
        let (world, mut actors) = (world(view, ground), Actors::new(4));
        let id = actors.spawn(Actor::at(Vec2::new(40.0, 50.0))).unwrap();
        for _ in 0..40 {
            actors.get_mut(id).unwrap().vel.x = 1.0;
            step(&mut actors, &world);
        }
        *actors.get(id).unwrap()
    };
    let (above, side) = (walk(View::TopDown), walk(View::Side));
    assert_eq!((above.pos, above.hit_wall), (Vec2::new(57.0, 50.0), true), "seen from above a pixel of rock is a wall");
    assert!(side.pos.x > 70.0 && !side.hit_wall, "from the side it is a ledge to climb: {}", side.pos);
}

#[test]
fn walks_through_water_and_lying_snow() {
    let ground = |x: u32, _: u32| match x {
        30..40 => Some((WATER, Material::Water)),
        50..60 => Some((SNOW, Material::Snow)),
        70..80 => Some((SAND, Material::Sand)),
        _ => None,
    };
    let walk = |view: View, actor: Actor| {
        let (world, mut actors, mut rng) = (world(view, ground), Actors::new(4), Rng::new(1));
        let id = actors.spawn(actor).unwrap();
        let mut strides = Vec::new();
        for _ in 0..90 {
            let before = actors.get(id).unwrap().pos;
            actors.get_mut(id).unwrap().vel = Vec2::new(1.0, 0.0);
            actors.sense(&world, 0.0, &mut rng);
            step(&mut actors, &world);
            strides.push((before.x, actors.get(id).unwrap().pos.x - before.x));
        }
        (*actors.get(id).unwrap(), strides)
    };

    let (a, strides) = walk(View::TopDown, Actor::at(Vec2::new(20.0, 48.0)));
    assert_eq!((a.pos, a.hit_wall), (Vec2::new(67.0, 48.0), true), "it crosses the water and the snow, and the sand stops it");
    let stride_at = |x: f32| strides.iter().find(|(from, _)| *from >= x).unwrap().1;
    assert_eq!(stride_at(22.0), 1.0, "on dry floor it takes the pixel it asks for");
    assert!((0.5..0.95).contains(&stride_at(34.0)), "water slows it: a stride of {}", stride_at(34.0));
    assert_eq!(stride_at(53.0), 1.0, "lying snow does not slow it");

    // From the side the same snow is ground like any other.
    let (a, _) = walk(View::Side, Actor { gravity: 0.0, step_up: 0, ..Actor::at(Vec2::new(20.0, 48.0)) });
    assert!(a.hit_wall && (46.0..=47.0).contains(&a.pos.x), "the side view walks through the water and stops at the snow: {}", a.pos);
}

#[test]
fn is_pushed_free_of_ground_painted_over_it() {
    let run = |radius: f32| {
        let (mut world, mut actors) = (world(View::TopDown, |_, _| None), Actors::new(4));
        let id = actors.spawn(Actor::at(MID)).unwrap();
        world.terrain.as_mut().unwrap().paint_circle(MID - Vec2::new(0.0, 4.0), radius, ROCK);
        step(&mut actors, &world);
        let (min, max) = actors.get(id).unwrap().bounds();
        (actors.get(id).unwrap().pos, world.blocks_walker(min, max))
    };
    let (pos, still_inside) = run(5.0);
    assert!(!still_inside && pos != MID, "it is out of the rock, at {pos}");
    assert!((pos - MID).abs().max_element() <= 8.0, "no further than the larger side of its box: {pos}");
    assert_eq!(run(5.0).0, pos, "the same place on every run");
    // Rock on every side further than it can reach: it stays, and nothing breaks.
    assert_eq!(run(40.0), (MID, true));
}

#[test]
fn a_moving_solid_pushes_it_and_never_carries_it() {
    // Snow lies in the top rows of the actor's box, north of the solid's own rows: lying snow
    // stops a Moving Solid as any ground does, and not the actor it pushes.
    let ground = |x: u32, y: u32| match (x, y) {
        (50..56, ..44) => Some((SNOW, Material::Snow)),
        (80.., _) => Some((ROCK, Material::Rock)),
        _ => None,
    };
    let (mut world, mut actors) = (world(View::TopDown, ground), Actors::new(4));
    let id = actors.spawn(Actor::at(Vec2::new(30.0, 50.0))).unwrap();
    let pusher = world.solids.add_box(IVec2::new(20, 44), UVec2::new(6, 4)).unwrap();
    world.solids.set_velocity(pusher, Vec2::new(1.0, 0.0));
    let mut crushed = Vec::new();
    for _ in 0..80 {
        world.step_solids(&mut actors);
        crushed.extend(world.solids.crushes().iter().map(|c| (c.actor, c.dir, c.against)));
        step(&mut actors, &world);
    }
    let a = actors.get(id).unwrap();
    assert_eq!(a.pos, Vec2::new(77.0, 50.0), "pushed east through the snow until the rock");
    assert_eq!(world.solids.get(pusher).unwrap().pos.x, 68, "and the solid stops behind it");
    assert_eq!(crushed.first(), Some(&(id, IVec2::new(1, 0), Obstacle::World)), "which is a Crush against the rock");

    // A solid with a pixel in the row under an actor's feet carries it in a side view. Seen
    // from above the floor carries everything, and a solid passing south of it moves nothing.
    let ridden = |view: View| {
        let (mut world, mut actors) = (World::in_view(view), Actors::new(4));
        let id = actors.spawn(Actor::at(Vec2::new(40.0, 30.0))).unwrap();
        let raft = world.solids.add_box(IVec2::new(34, 30), UVec2::new(12, 4)).unwrap();
        world.solids.set_velocity(raft, Vec2::new(1.0, 0.0));
        for _ in 0..10 {
            world.step_solids(&mut actors);
        }
        actors.get(id).unwrap().pos
    };
    assert_eq!((ridden(View::TopDown), ridden(View::Side)), (Vec2::new(40.0, 30.0), Vec2::new(50.0, 30.0)));
}

#[test]
fn a_moving_solid_pushes_it_up_no_ledge() {
    // Two rows of rock across the south of the actor's box, open floor north of them: in a
    // side view a ledge it is shoved up, seen from above a wall it is pressed against.
    for rows in [1, 2] {
        let ground = move |x: u32, y: u32| (x >= 60 && (50 - rows..50).contains(&y)).then_some((ROCK, Material::Rock));
        let (mut world, mut actors) = (world(View::TopDown, ground), Actors::new(4));
        let id = actors.spawn(Actor::at(Vec2::new(30.0, 50.0))).unwrap();
        let pusher = world.solids.add_box(IVec2::new(20, 42), UVec2::new(6, 8)).unwrap();
        world.solids.set_velocity(pusher, Vec2::new(1.0, 0.0));
        let mut crushed = Vec::new();
        for _ in 0..60 {
            world.step_solids(&mut actors);
            crushed.extend(world.solids.crushes().iter().map(|c| (c.actor, c.against)));
            step(&mut actors, &world);
        }
        assert_eq!(actors.get(id).unwrap().pos, Vec2::new(57.0, 50.0), "{rows} rows: pushed east to the rock and no further north");
        assert_eq!(crushed.first(), Some(&(id, Obstacle::World)), "{rows} rows: a Crush against the rock");
    }
}

#[test]
fn paths_cross_snow_from_above_and_not_from_the_side() {
    for view in [View::TopDown, View::Side] {
        let mut world = world(view, |x, _| (44..52).contains(&x).then_some((ROCK, Material::Rock)));
        world.enable_walk_map(&[WalkKind::new(6.0, 8.0)]);
        let (from, to) = (Vec2::new(20.0, 48.0), Vec2::new(76.0, 48.0));
        let found = |world: &World| world.paths().unwrap().find(0, from, to).is_some();
        assert!(!found(&world), "{view:?}: a rock wall parts the two");

        world.terrain.as_mut().unwrap().carve_circle(MID, 9.0, |_| {});
        assert!(found(&world), "{view:?}: a doorway joins them");
        // Snow drifts into the doorway: the walk map hears of it in both views.
        world.terrain.as_mut().unwrap().paint_material(MID, 9.0, SNOW, Material::Snow);
        assert_eq!(found(&world), view == View::TopDown, "{view:?}: only a walker seen from above crosses lying snow");
        // The doorway is walled up again where the snow lay.
        world.terrain.as_mut().unwrap().carve_circle(MID, 9.0, |_| {});
        assert!(found(&world), "{view:?}: the snow is dug out");
        world.terrain.as_mut().unwrap().paint_circle(MID, 9.0, ROCK);
        assert!(!found(&world), "{view:?}: rock in the doorway parts them again");
    }
}

fn above() -> Config {
    let mut cfg = Config::new("above").view(View::TopDown);
    (cfg.seed, cfg.max_actors) = (7, 8);
    cfg
}

/// A top-down game with one actor that has walked north-east for ten ticks.
fn walked_north_east() -> (HeadlessSim, ActorId) {
    let mut sim = HeadlessSim::from_config(&above());
    assert_eq!((sim.view(), sim.world.view()), (View::TopDown, View::TopDown), "`Config::view` reaches the world");
    sim.world.create_terrain(SIZE, SIZE, Vec2::ZERO, 0);
    let id = sim.actors.spawn(Actor { vel: Facing::NorthEast.dir(), ..Actor::at(MID) }).unwrap();
    sim.step_ticks(10);
    assert_eq!(sim.actors.facing(id), Some(Facing::NorthEast));
    (sim, id)
}

#[test]
fn the_facing_is_in_the_state_hash_only_when_it_is_not_the_default() {
    let mut sim = HeadlessSim::new(60, 7, 8);
    let id = sim.actors.spawn(Actor::at(MID)).unwrap();
    let before = sim.state_hash();
    sim.actors.face(id, Facing::South);
    assert_eq!(sim.state_hash(), before, "south is what every actor faced before there were facings");
    sim.actors.face(id, Facing::West);
    assert_ne!(sim.state_hash(), before);
    // The view is a setting, as the tick rate is: two empty games hash alike in either.
    assert_eq!(HeadlessSim::from_config(&above()).state_hash(), HeadlessSim::new(60, 7, 8).state_hash());
}

#[cfg(feature = "save")]
#[test]
fn a_top_down_save_keeps_view_and_facing() {
    let (sim, id) = walked_north_east();
    let save = sim.to_save(|_| None).unwrap();
    assert_eq!((save.view(), save.actors.slots[id.index()].1.as_ref().unwrap().facing), (View::TopDown, Facing::NorthEast));
    assert!(serde_json::to_string(&save.actors).unwrap().contains(r#""facing":"north_east""#));

    let mut loaded = HeadlessSim::from_config(&above());
    loaded.load_save(&save, |_| None).unwrap();
    assert_eq!((loaded.actors.facing(id), loaded.state_hash()), (Some(Facing::NorthEast), sim.state_hash()));

    // A side-view game that never turns an actor writes no facing: its saves are what they were.
    let mut side = HeadlessSim::new(60, 7, 8);
    side.actors.spawn(Actor::at(MID)).unwrap();
    side.step_ticks(10);
    let save = side.to_save(|_| None).unwrap();
    assert_eq!(save.view(), View::Side);
    assert!(!serde_json::to_string(&save.actors).unwrap().contains("facing"));
}

#[cfg(feature = "save")]
#[test]
fn a_save_of_the_other_view_is_refused_and_changes_nothing() {
    let (mut above, _) = walked_north_east();
    let mut side = HeadlessSim::new(60, 7, 8);
    side.actors.spawn(Actor::at(MID)).unwrap();
    side.step_ticks(3);
    let (from_above, from_the_side) = (above.to_save(|_| None).unwrap(), side.to_save(|_| None).unwrap());
    for (into, save) in [(&mut side, from_above), (&mut above, from_the_side)] {
        let before = into.state_hash();
        let refused = into.load_save(&save, |_| None).unwrap_err();
        assert!(refused.contains("view"), "{refused}");
        assert_eq!(into.state_hash(), before, "a refused save changed the game");
    }
}

#[cfg(feature = "rewind")]
#[test]
fn rewind_brings_back_the_facing() {
    let (mut sim, id) = walked_north_east();
    let (snapshot, hash) = (sim.snapshot(), sim.state_hash());
    sim.actors.get_mut(id).unwrap().vel = Vec2::new(-1.0, 0.0);
    sim.step_ticks(5);
    assert_eq!(sim.actors.facing(id), Some(Facing::West));
    sim.restore(&snapshot).unwrap();
    assert_eq!((sim.actors.facing(id), sim.state_hash(), sim.view()), (Some(Facing::NorthEast), hash, View::TopDown));
}

#[cfg(feature = "foresight")]
#[test]
fn foresight_copy_keeps_the_view() {
    let live = world(View::TopDown, |x, _| (50..60).contains(&x).then_some((SNOW, Material::Snow)));
    let mut film = World::new();
    film.copy_from(&live);
    assert_eq!(film.view(), View::TopDown);
    let (min, max) = (Vec2::new(52.0, 40.0), Vec2::new(58.0, 48.0));
    assert!(film.solid_box(min, max) && !film.blocks_walker(min, max), "the film's walkers cross the snow the live ones cross");
}

#[test]
fn leave_level_keeps_the_view() {
    let (mut sim, _) = walked_north_east();
    sim.leave_level();
    assert!(sim.world.terrain.is_none() && sim.actors.is_empty());
    assert_eq!(sim.view(), View::TopDown);
    sim.world.create_terrain(SIZE, SIZE, Vec2::ZERO, 0);
    let id = sim.actors.spawn(Actor::at(MID)).unwrap();
    sim.step_ticks(20);
    assert_eq!(sim.actors.get(id).unwrap().pos, MID, "the next level is seen from above too: nothing falls");
}

#[cfg(feature = "lua")]
#[test]
fn lua_reads_the_facing_and_cannot_set_it() {
    const WALKER: &str = r#"
        return {
            update = function(self)
                self.vel = vec2(1, -1)
                -- `layer` and `health` carry what the script saw back to the test.
                self.layer = if self.facing == "north_east" then 7 elseif self.facing == "south" then 3 else 0
                local ok, why = pcall(function() self.facing = "west" end)
                if not ok and string.find(why, "cannot be set") then self.health = 42 end
            end,
        }
    "#;
    let mut sim = HeadlessSim::from_config(&above());
    sim.world.create_terrain(SIZE, SIZE, Vec2::ZERO, 0);
    sim.with_scripts(|scripts, _| scripts.load_source("walker", WALKER)).unwrap();
    let id = sim.spawn_scripted("walker", Actor::at(MID)).unwrap();
    sim.step();
    assert_eq!(sim.actors.get(id).unwrap().layer, 3, "before its first step it faces south");
    sim.step();
    let a = sim.actors.get(id).unwrap();
    assert_eq!((a.layer, a.health, sim.actors.facing(id)), (7, 42.0, Some(Facing::NorthEast)));
    assert!(sim.with_scripts(|scripts, _| scripts.take_errors()).is_empty());
}

#[cfg(feature = "save")]
mod world_save {
    use super::*;
    use voidlith::headless::HeadlessGame;
    use voidlith::save::WorldSave;

    #[derive(Clone)]
    struct Walk(ActorId);

    impl Game for Walk {
        fn update(&mut self, ctx: &mut Ctx) {
            ctx.actors.get_mut(self.0).unwrap().vel = Facing::NorthEast.dir();
        }

        fn draw(&self, frame: &mut Frame) {
            frame.camera(MID);
        }
    }

    fn game(view: View) -> HeadlessGame<Walk> {
        let mut cfg = Config::new("walk").view(view);
        (cfg.seed, cfg.max_actors) = (7, 8);
        cfg.gfx = GfxConfig { virtual_size: (SIZE, SIZE), guard: 8, max_sprites: 64, max_particles: 256, ..Default::default() };
        HeadlessGame::new(&cfg, 1, |ctx| {
            ctx.world.create_terrain(SIZE, SIZE, Vec2::ZERO, 10);
            Walk(ctx.actors.spawn(Actor { gravity: 0.0, ..Actor::at(MID) }).unwrap())
        })
        .unwrap()
    }

    /// The META section of a save file as text, which is where the view and the actors are.
    fn text(save: &WorldSave) -> String {
        use std::io::Read;
        let file = save.to_bytes().unwrap();
        let game_version_len = u16::from_le_bytes([file[32], file[33]]) as usize;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&file[34 + game_version_len..]).read_to_end(&mut out).unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn a_world_save_file_names_the_view_and_the_facing_only_seen_from_above() {
        let (mut above, mut side) = (game(View::TopDown), game(View::Side));
        above.step_ticks(10);
        side.step_ticks(10);
        let (saved, side_saved) = (above.engine.save_world_cpu().unwrap(), side.engine.save_world_cpu().unwrap());
        assert!(text(&saved).contains(r#""view":"top_down""#) && text(&saved).contains(r#""facing":"north_east""#));
        assert!(!text(&side_saved).contains(r#""view""#) && !text(&side_saved).contains(r#""facing""#), "a side-view file is what it was before there was a view");

        let read = WorldSave::from_bytes(&saved.to_bytes().unwrap()).unwrap();
        assert_eq!(read.cpu, saved.cpu);
        let mut again = game(View::TopDown);
        again.engine.load_world(&read).unwrap();
        assert_eq!((again.engine.actors.facing(again.engine.game.0), again.engine.state_hash()), (Some(Facing::NorthEast), above.engine.state_hash()));
    }

    #[test]
    fn the_engine_refuses_a_world_save_of_the_other_view() {
        let (mut above, mut side) = (game(View::TopDown), game(View::Side));
        above.step_ticks(10);
        side.step_ticks(4);
        let (saved, side_saved) = (above.engine.save_world_cpu().unwrap(), side.engine.save_world_cpu().unwrap());
        for (into, save) in [(&mut side, &saved), (&mut above, &side_saved)] {
            let before = into.engine.state_hash();
            let refused = into.engine.load_world(save).unwrap_err();
            assert!(refused.contains("view"), "{refused}");
            assert_eq!((into.engine.state_hash(), into.engine.time.tick), (before, if into.engine.world.view() == View::Side { 4 } else { 10 }));
        }
    }
}

/// Issue 210 seen from above: `hit_wall` is whether any step of the tick hit a wall. At rate 2
/// the first step stops the actor at the wall and the second, with no speed toward it left,
/// must not clear that.
#[test]
fn hit_wall_holds_over_every_step_of_a_tick_in_a_fast_bubble() {
    let world = walled(View::TopDown);
    let mut fast = Bubbles::default();
    assert!(fast.set(1, BubbleShape::rect(Vec2::ZERO, Vec2::splat(SIZE as f32)), 2.0));
    for (rate, bubbles) in [(1u8, Bubbles::default()), (2, fast)] {
        let mut actors = Actors::new(4);
        // Its right side one pixel short of the east wall at x = 88.
        let id = actors.spawn(Actor { half_width: 4.0, height: 8.0, ..Actor::at(Vec2::new(83.0, 48.0)) }).unwrap();
        for tick in 0..10 {
            actors.get_mut(id).unwrap().vel = Vec2::new(2.0, 0.0);
            actors.clock(&bubbles);
            step(&mut actors, &world);
            let a = actors.get(id).unwrap();
            assert_eq!(a.time.steps, rate);
            assert!(a.hit_wall, "rate {rate}, tick {tick}: pressed against the wall at {:?} but hit_wall is false", a.pos);
        }
        actors.get_mut(id).unwrap().vel = Vec2::new(-2.0, 0.0);
        actors.clock(&bubbles);
        step(&mut actors, &world);
        assert!(!actors.get(id).unwrap().hit_wall, "rate {rate}: hit_wall after walking away");
    }
}
