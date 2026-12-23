//! Moving Solids (SPEC.md section 15.3): shapes that block like terrain, move in whole
//! pixels, carry the actors standing on them, push the actors in their way and report a
//! Crush for an actor they cannot push. Only the test that runs a real engine needs a GPU.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::sim::actors::{ActorTime, Actors, MAX_SPEED};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::world::solids::{Blocker, Crush, MAX_CRUSHES, MAX_MOVING_SOLIDS, MAX_SOLID_PIXELS, Obstacle, SolidError, SolidPixel};

const ROCK: [u8; 4] = [90, 80, 70, 255];

/// One tick of a world driven by hand, in the engine's order: solids, then actors.
fn tick(world: &mut World, actors: &mut Actors) {
    world.step_solids(actors);
    actors.step(world, &[], 1000.0 / 60.0);
}

/// A world 240 pixels wide with a rock floor whose top is y = 100.
fn floored() -> World {
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 100).then_some((ROCK, Material::Rock)));
    world
}

fn solid(world: &World, id: SolidId) -> MovingSolid {
    world.solids.get(id).unwrap()
}

fn inside_a_solid(world: &World, actors: &Actors, id: ActorId) -> bool {
    let (min, max) = actors.get(id).unwrap().bounds();
    world.solids.overlaps(min, max)
}

#[test]
fn a_box_and_a_sprites_opaque_pixels_become_moving_solids_that_move_by_their_velocity() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let slab = world.solids.add_box(IVec2::new(10, 20), UVec2::new(16, 4)).unwrap();
    assert_eq!((solid(&world, slab).pos, solid(&world, slab).size, solid(&world, slab).pixels), (IVec2::new(10, 20), UVec2::new(16, 4), 0));
    assert!(world.solids.set_velocity(slab, Vec2::new(1.0, -2.0)));
    for _ in 0..5 {
        tick(&mut world, &mut actors);
    }
    assert_eq!(solid(&world, slab).pos, IVec2::new(15, 10));
    assert_eq!(solid(&world, slab).vel, Vec2::new(1.0, -2.0));

    // A quarter of a pixel a tick is one whole pixel every fourth tick, the same both ways.
    world.solids.set_velocity(slab, Vec2::new(0.25, -0.25));
    let seen: Vec<IVec2> = (0..8)
        .map(|_| {
            tick(&mut world, &mut actors);
            solid(&world, slab).pos
        })
        .collect();
    assert_eq!(seen[2], IVec2::new(15, 10));
    assert_eq!((seen[3], seen[7]), (IVec2::new(16, 9), IVec2::new(17, 8)));

    // Each axis is held to the actors' speed limit, and a velocity that is no number is none.
    world.solids.set_velocity(slab, Vec2::new(1000.0, f32::NAN));
    tick(&mut world, &mut actors);
    assert_eq!(solid(&world, slab).pos, IVec2::new(17 + MAX_SPEED as i32, 8));
    world.solids.set_velocity(slab, Vec2::ZERO);

    // A 4 by 3 image: an L of opaque pixels. Alpha below 128 is no part of the shape.
    let (o, t, f) = ([200, 60, 40, 255], [0, 0, 0, 0], [9, 9, 9, 127]);
    let image: Vec<u8> = [o, t, t, t, o, f, t, t, o, o, o, [1, 2, 3, 128]].concat();
    let ell = world.solids.add_pixels(IVec2::new(100, 50), 4, 3, &image).unwrap();
    assert_eq!((solid(&world, ell).size, solid(&world, ell).pixels), (UVec2::new(4, 3), 6));
    let at = |world: &World, x: f32, y: f32| world.solid_point(Vec2::new(x + 0.5, y + 0.5));
    assert!(at(&world, 100.0, 50.0) && at(&world, 100.0, 51.0) && at(&world, 103.0, 52.0));
    assert!(!at(&world, 101.0, 50.0) && !at(&world, 101.0, 51.0), "a transparent pixel of the image is not solid");
    let kept: Vec<(UVec2, SolidPixel)> = world.solids.pixels(ell).collect();
    assert_eq!(kept.len(), 6);
    assert_eq!(kept[0], (UVec2::new(0, 0), SolidPixel { rgba: o, material: Material::Rock }));
    assert_eq!(kept[5], (UVec2::new(3, 2), SolidPixel { rgba: [1, 2, 3, 128], material: Material::Rock }));

    world.solids.set_velocity(ell, Vec2::new(-3.0, 1.0));
    for _ in 0..4 {
        tick(&mut world, &mut actors);
    }
    assert_eq!(solid(&world, ell).pos, IVec2::new(88, 54));
    assert!(at(&world, 88.0, 54.0) && !at(&world, 89.0, 54.0) && !at(&world, 100.0, 50.0), "its pixels moved with it");
    assert_eq!(world.solids.len(), 2);
    assert_eq!(world.solids.iter().map(|(id, _)| id).collect::<Vec<_>>(), vec![slab, ell]);
}

#[test]
fn an_actor_standing_on_a_sideways_moving_platform_moves_with_it_and_stays_standing() {
    let mut world = floored();
    let mut actors = Actors::new(4);
    let platform = world.solids.add_box(IVec2::new(40, 60), UVec2::new(48, 6)).unwrap();
    let rider = actors.spawn(Actor::at(Vec2::new(60.0, 60.0))).unwrap();
    tick(&mut world, &mut actors);
    assert!(actors.get(rider).unwrap().on_ground, "it stands on the platform as on ground");

    for (vel, ticks) in [(Vec2::new(1.5, 0.0), 40), (Vec2::new(-2.0, 0.0), 30), (Vec2::new(0.3, 0.0), 40)] {
        world.solids.set_velocity(platform, vel);
        for _ in 0..ticks {
            tick(&mut world, &mut actors);
            let (a, p) = (*actors.get(rider).unwrap(), solid(&world, platform));
            assert_eq!(a.pos, Vec2::new(p.pos.x as f32 + 20.0, 60.0), "the rider keeps its place on the platform");
            assert!(a.on_ground);
            assert_eq!(a.vel, Vec2::ZERO, "carrying moves it and gives it no speed of its own");
        }
    }
    assert_eq!(solid(&world, platform).pos, IVec2::new(40 + 60 - 60 + 12, 60));
    assert!(world.solids.crushes().is_empty());
}

#[test]
fn an_actor_on_a_lift_stays_on_it_going_up_and_down_at_the_speed_limit() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let lift = world.solids.add_box(IVec2::new(0, 0), UVec2::new(32, 4)).unwrap();
    let rider = actors.spawn(Actor::at(Vec2::new(16.0, 0.0))).unwrap();
    tick(&mut world, &mut actors);

    // Faster than `MAX_SPEED` is asked for; the lift goes at the limit, 16 pixels a tick,
    // which is more than twice as fast as an actor falls.
    for (vel, ticks, step) in [(Vec2::new(0.0, -99.0), 10, -16), (Vec2::new(0.0, 99.0), 20, 16), (Vec2::new(0.0, -0.5), 20, 0), (Vec2::new(3.0, 16.0), 6, 16)] {
        world.solids.set_velocity(lift, vel);
        let from = solid(&world, lift).pos.y;
        for n in 1..=ticks {
            tick(&mut world, &mut actors);
            let (a, l) = (*actors.get(rider).unwrap(), solid(&world, lift));
            if step != 0 {
                assert_eq!(l.pos.y, from + step * n, "the lift moves at the speed limit");
            }
            assert_eq!(a.pos.y, l.pos.y as f32, "the rider's feet are on the lift");
            assert_eq!(a.pos.x, l.pos.x as f32 + 16.0);
            assert!(a.on_ground);
            assert!(!inside_a_solid(&world, &actors, rider));
        }
    }
    assert!(world.solids.crushes().is_empty());
}

#[test]
fn a_moving_solid_pushes_an_actor_out_of_its_way_and_the_actor_is_never_inside_it() {
    // From each side, at a speed above one pixel a tick, an actor that floats in the open at
    // a place that is no whole pixel.
    for d in [IVec2::X, -IVec2::X, IVec2::Y, -IVec2::Y] {
        let mut world = World::new();
        let mut actors = Actors::new(4);
        let start = Vec2::new(0.4, 4.3) + d.as_vec2() * 30.0;
        let floater = actors.spawn(Actor { gravity: 0.0, ..Actor::at(start) }).unwrap();
        let ram = world.solids.add_box(IVec2::new(-5, -5), UVec2::new(10, 10)).unwrap();
        world.solids.set_velocity(ram, d.as_vec2() * 3.0);
        for _ in 0..30 {
            tick(&mut world, &mut actors);
            assert!(!inside_a_solid(&world, &actors, floater), "pushed along {d}, the actor is inside the solid");
        }
        let moved = actors.get(floater).unwrap().pos - start;
        assert!(moved.dot(d.as_vec2()) > 40.0, "it was pushed along {d}: moved {moved}");
        assert_eq!(moved.dot(d.as_vec2().perp()), 0.0, "and not sideways");
        assert_eq!(moved, moved.round(), "a push is whole pixels");
        assert_eq!(solid(&world, ram).pos, IVec2::new(-5, -5) + d * 90, "an actor it can push does not slow it");
        assert!(world.solids.crushes().is_empty());
    }

    // A shape of pixels with a notch pushes with every pixel of it, and an actor on the
    // ground is pushed along the ground.
    let mut world = floored();
    let mut actors = Actors::new(4);
    let walker = actors.spawn(Actor::at(Vec2::new(120.0, 100.0))).unwrap();
    let px = SolidPixel { rgba: ROCK, material: Material::Rock };
    let comb = world.solids.add_pixels_with(IVec2::new(60, 80), UVec2::new(12, 20), |x, y| (x < 4 || y % 6 < 3).then_some(px)).unwrap();
    world.solids.set_velocity(comb, Vec2::new(2.5, 0.0));
    for _ in 0..40 {
        tick(&mut world, &mut actors);
        assert!(!inside_a_solid(&world, &actors, walker));
    }
    let a = actors.get(walker).unwrap();
    assert_eq!((a.pos, a.on_ground), (Vec2::new(60.0 + 100.0 + 12.0 + 3.0, 100.0), true));
}

/// What a crush test sets up: the world, the actors, the solid that presses and the actor.
struct Press {
    world: World,
    actors: Actors,
    crusher: SolidId,
    victim: ActorId,
    dir: IVec2,
    against: Obstacle,
}

/// Runs a press until the actor is pinned and checks the Crush and everything round it.
fn check_crush(mut p: Press) {
    let mut pinned = 0;
    for _ in 0..80 {
        let mut before = *p.actors.get(p.victim).unwrap();
        p.world.step_solids(&mut p.actors);
        let crushes = p.world.solids.crushes();
        if !crushes.is_empty() {
            pinned += 1;
            assert_eq!(crushes, [Crush { solid: p.crusher, actor: p.victim, dir: p.dir, against: p.against }], "one Crush for one pinning");
            // In the tick it is first pinned, a fast solid may have pushed it the last
            // pixels to where it is pinned. Nothing else about it changes, then or later.
            let after = *p.actors.get(p.victim).unwrap();
            let pushed = after.pos - before.pos;
            assert!(pushed == Vec2::ZERO || (pinned == 1 && pushed == p.dir.as_vec2() * pushed.length()), "pushed {pushed} in pinning tick {pinned}");
            before.pos += pushed;
            before.prev += pushed;
            assert_eq!(format!("{after:?}"), format!("{before:?}"), "the engine does nothing to a crushed actor");
            assert_eq!(solid(&p.world, p.crusher).blocked(), Some(Blocker::Actor(p.victim)), "the solid is stopped by the actor");
        }
        assert!(!inside_a_solid(&p.world, &p.actors, p.victim), "the actor is never inside a solid");
        p.actors.step(&p.world, &[], 1000.0 / 60.0);
        if pinned == 4 {
            break;
        }
    }
    assert_eq!(pinned, 4, "it is reported in each tick the solid presses");
    assert_eq!(p.world.solids.dropped_crushes(), 0);

    // The game decides: here it takes the actor away, and the solid goes on.
    let held_at = solid(&p.world, p.crusher).pos;
    p.actors.despawn(p.victim);
    tick(&mut p.world, &mut p.actors);
    assert!(p.world.solids.crushes().is_empty());
    assert_ne!(solid(&p.world, p.crusher).pos, held_at);
}

#[test]
fn an_actor_pushed_against_a_wall_is_one_crush() {
    // A wall of solid tiles at x = 160..168, standing on the floor.
    let mut world = floored();
    world.add_tilemap(Vec2::new(160.0, 36.0), (1, 8), (8, 8), vec![LayerDesc { name: "wall".into(), layer: 12, cells: vec![encode_cell(Some(Sprite::WHITE), 0, true); 8], ..Default::default() }], Vec::new());
    let mut actors = Actors::new(4);
    let victim = actors.spawn(Actor::at(Vec2::new(150.0, 100.0))).unwrap();
    let crusher = world.solids.add_box(IVec2::new(100, 80), UVec2::new(10, 20)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(2.0, 0.0));
    check_crush(Press { world, actors, crusher, victim, dir: IVec2::X, against: Obstacle::World });
}

#[test]
fn an_actor_pushed_into_the_floor_is_one_crush() {
    let mut world = floored();
    let mut actors = Actors::new(4);
    let victim = actors.spawn(Actor::at(Vec2::new(60.0, 100.0))).unwrap();
    let crusher = world.solids.add_box(IVec2::new(50, 60), UVec2::new(20, 10)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(0.0, 0.75));
    check_crush(Press { world, actors, crusher, victim, dir: IVec2::Y, against: Obstacle::World });
}

#[test]
fn an_actor_pushed_into_terrain_is_one_crush() {
    // Destructible terrain: the floor, and a rock face on the left with a low overhang.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, y| (y >= 100 || x < 30 || (x < 60 && y < 70)).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    let victim = actors.spawn(Actor::at(Vec2::new(50.0, 100.0))).unwrap();
    let crusher = world.solids.add_box(IVec2::new(100, 80), UVec2::new(10, 20)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(-16.0, 0.0));
    check_crush(Press { world, actors, crusher, victim, dir: -IVec2::X, against: Obstacle::World });

    // And up into the overhang, by a lift under its feet.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|_, y| (y < 40).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    let victim = actors.spawn(Actor::at(Vec2::new(50.0, 90.0))).unwrap();
    let crusher = world.solids.add_box(IVec2::new(30, 90), UVec2::new(40, 6)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(0.0, -5.0));
    check_crush(Press { world, actors, crusher, victim, dir: -IVec2::Y, against: Obstacle::World });
}

#[test]
fn an_actor_pushed_against_another_moving_solid_is_one_crush() {
    let mut world = floored();
    let mut actors = Actors::new(4);
    let victim = actors.spawn(Actor::at(Vec2::new(110.0, 100.0))).unwrap();
    let post = world.solids.add_box(IVec2::new(120, 60), UVec2::new(10, 40)).unwrap();
    let crusher = world.solids.add_box(IVec2::new(70, 80), UVec2::new(10, 20)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(1.0, 0.0));
    check_crush(Press { world, actors, crusher, victim, dir: IVec2::X, against: Obstacle::Solid(post) });
}

#[test]
fn a_solid_that_pins_several_actors_reports_each_and_moves_none() {
    let mut world = floored();
    let mut actors = Actors::new(8);
    // Three stand under it on the floor; a fourth floats beside them over a pit it could be
    // pushed into, and is not moved either, since the solid does not move.
    let stood: Vec<ActorId> = (0..3).map(|i| actors.spawn(Actor::at(Vec2::new(50.0 + 10.0 * i as f32, 100.0))).unwrap()).collect();
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(90.0, 104.0), 6.0, |_| {});
    let floats = actors.spawn(Actor { gravity: 0.0, ..Actor::at(Vec2::new(90.0, 100.0)) }).unwrap();
    assert!(!world.solid_box(Vec2::new(87.0, 93.0), Vec2::new(93.0, 101.0)), "there is room below it");
    let crusher = world.solids.add_box(IVec2::new(40, 70), UVec2::new(60, 10)).unwrap();
    world.solids.set_velocity(crusher, Vec2::new(0.0, 1.0));
    for _ in 0..40 {
        tick(&mut world, &mut actors);
    }
    let crushed: Vec<ActorId> = world.solids.crushes().iter().map(|c| c.actor).collect();
    assert_eq!(crushed, stood);
    assert_eq!(solid(&world, crusher).pos.y, 82, "it stopped on their heads");
    assert_eq!(actors.get(floats).unwrap().pos, Vec2::new(90.0, 100.0));
}

#[test]
fn two_moving_solids_moving_into_each_other_both_stop_and_report_blocked_and_neither_carries_the_other() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let left = world.solids.add_box(IVec2::new(0, 0), UVec2::new(10, 10)).unwrap();
    let right = world.solids.add_box(IVec2::new(41, 0), UVec2::new(10, 10)).unwrap();
    world.solids.set_velocity(left, Vec2::new(1.0, 0.0));
    world.solids.set_velocity(right, Vec2::new(-1.0, 0.0));
    for _ in 0..30 {
        tick(&mut world, &mut actors);
    }
    let met = (solid(&world, left).pos, solid(&world, right).pos);
    assert_eq!(met.0.x + 10, met.1.x, "they stop touching, not overlapping");
    for _ in 0..5 {
        tick(&mut world, &mut actors);
        assert_eq!((solid(&world, left).pos, solid(&world, right).pos), met);
        assert_eq!(solid(&world, left).blocked_x, Some(Blocker::Solid(right)));
        assert_eq!(solid(&world, right).blocked_x, Some(Blocker::Solid(left)));
        assert_eq!(solid(&world, left).blocked(), Some(Blocker::Solid(right)));
    }

    // One resting on another is not carried sideways or down, and blocks it going up.
    let mut world = World::new();
    let platform = world.solids.add_box(IVec2::new(0, 50), UVec2::new(40, 6)).unwrap();
    let crate_ = world.solids.add_box(IVec2::new(25, 40), UVec2::new(10, 10)).unwrap();
    // Sideways, down, and then up again until it meets the crate from below.
    for (vel, ticks, to) in [(Vec2::new(1.0, 0.0), 20, IVec2::new(20, 50)), (Vec2::new(0.0, 1.0), 10, IVec2::new(20, 60)), (Vec2::new(0.0, -1.0), 20, IVec2::new(20, 50))] {
        world.solids.set_velocity(platform, vel);
        for _ in 0..ticks {
            tick(&mut world, &mut actors);
            assert_eq!(solid(&world, crate_).pos, IVec2::new(25, 40), "a Moving Solid is never carried or pushed by another");
        }
        assert_eq!(solid(&world, platform).pos, to);
    }
    assert_eq!(solid(&world, platform).blocked_y, Some(Blocker::Solid(crate_)));
    assert_eq!(solid(&world, crate_).blocked(), None, "one that does not move is not blocked");
}

#[test]
fn the_worlds_solid_queries_treat_moving_solids_as_solid() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let (a, b) = (Vec2::new(0.0, 32.0), Vec2::new(60.0, 32.0));
    assert!(world.clear_between(a, b));

    // A wall ten pixels thick at x = 20..30.
    let wall = world.solids.add_box(IVec2::new(20, 0), UVec2::new(10, 64)).unwrap();
    assert!(world.solid_point(Vec2::new(25.0, 32.0)) && world.solid_point(Vec2::new(20.0, 0.0)) && world.solid_point(Vec2::new(29.9, 63.9)));
    assert!(!world.solid_point(Vec2::new(19.9, 32.0)) && !world.solid_point(Vec2::new(30.0, 32.0)) && !world.solid_point(Vec2::new(25.0, 64.0)));
    assert!(world.solid_box(Vec2::new(18.0, 30.0), Vec2::new(22.0, 34.0)));
    assert!(!world.solid_box(Vec2::new(10.0, 30.0), Vec2::new(20.0, 34.0)), "a box that only touches it does not overlap it");
    assert!(!world.solid_box(Vec2::new(30.0, 30.0), Vec2::new(40.0, 34.0)));
    assert_eq!(world.solid_between(a, b), 10.0, "the line of sight goes through ten pixels of it");
    assert_eq!(world.solid_between_capped(a, b, 4.0), 4.0);
    assert!(!world.clear_between(a, b));
    assert_eq!(world.solid_ahead(a, Vec2::X, 40.0), Some(21.0));
    assert_eq!(world.solid_ahead(Vec2::new(35.0, 32.0), Vec2::X, 20.0), None);

    // The queries follow it as it moves.
    world.solids.set_velocity(wall, Vec2::new(4.0, 0.0));
    for _ in 0..5 {
        tick(&mut world, &mut actors);
    }
    assert!(!world.solid_point(Vec2::new(25.0, 32.0)) && world.solid_point(Vec2::new(45.0, 32.0)));
    assert_eq!(world.solid_ahead(a, Vec2::X, 60.0), Some(41.0));
    assert_eq!(world.solid_between(a, b), 10.0);

    // A shape of pixels is solid where its pixels are: this one has a window.
    let px = SolidPixel { rgba: ROCK, material: Material::Rock };
    let frame = world.solids.add_pixels_with(IVec2::new(100, 0), UVec2::new(10, 64), |_, y| (!(28..36).contains(&y)).then_some(px)).unwrap();
    let (c, d) = (Vec2::new(90.0, 32.0), Vec2::new(120.0, 32.0));
    assert!(world.clear_between(c, d), "the line goes through the window");
    assert_eq!(world.solid_between(c + Vec2::new(0.0, 10.0), d + Vec2::new(0.0, 10.0)), 10.0);
    assert!(world.solid_box(Vec2::new(98.0, 20.0), Vec2::new(102.0, 30.0)) && !world.solid_box(Vec2::new(98.0, 28.0), Vec2::new(112.0, 36.0)));

    // Removed, they are gone from every query.
    assert!(world.solids.remove(wall) && world.solids.remove(frame));
    assert!(!world.solids.remove(wall), "it was removed already");
    assert!(world.clear_between(a, d) && !world.solid_box(Vec2::ZERO, Vec2::splat(200.0)));
    assert_eq!((world.solids.get(wall), world.solids.set_velocity(wall, Vec2::X), world.solids.len()), (None, false, 0));
}

#[test]
fn a_full_store_refuses_a_new_solid_and_says_why() {
    let mut world = World::new();
    let ids: Vec<SolidId> = (0..MAX_MOVING_SOLIDS as i32).map(|i| world.solids.add_box(IVec2::new(i * 20, 0), UVec2::new(10, 10)).unwrap()).collect();
    assert_eq!(world.solids.add_box(IVec2::new(0, 100), UVec2::new(10, 10)), Err(SolidError::Full));
    assert_eq!(world.solids.add_pixels(IVec2::new(0, 100), 1, 1, &[255; 4]), Err(SolidError::Full));
    assert_eq!(world.solids.len(), MAX_MOVING_SOLIDS);
    assert!(!world.solid_point(Vec2::new(5.0, 105.0)), "a refused solid is not in the world");
    assert_eq!(SolidError::Full.to_string(), "the Moving Solid store is full");

    // Removing one makes room, and the handle of the removed one names nothing.
    assert!(world.solids.remove(ids[7]));
    let again = world.solids.add_box(IVec2::new(0, 100), UVec2::new(10, 10)).unwrap();
    assert_ne!(again, ids[7]);
    assert_eq!(world.solids.get(ids[7]), None);
    world.solids.clear();
    assert!(world.solids.is_empty() && world.solids.get(again).is_none() && !world.solid_point(Vec2::new(5.0, 105.0)));

    // Shapes that can never fit, and shapes with nothing in them.
    assert_eq!(world.solids.add_box(IVec2::ZERO, UVec2::new(0, 5)), Err(SolidError::Empty));
    assert_eq!(world.solids.add_box(IVec2::ZERO, UVec2::new(70_000, 5)), Err(SolidError::TooLarge));
    assert_eq!(world.solids.add_pixels(IVec2::ZERO, 2, 2, &[0; 16]), Err(SolidError::Empty));
    assert_eq!(world.solids.add_pixels(IVec2::ZERO, 2, 2, &[255; 15]), Err(SolidError::BadPixels));
    assert_eq!(world.solids.add_pixels(IVec2::ZERO, 257, 257, &vec![255; 257 * 257 * 4]), Err(SolidError::TooLarge));

    // The pixels all shapes share run out: 256 by 256 opaque pixels is all of them.
    let px = SolidPixel { rgba: ROCK, material: Material::Sand };
    let big = world.solids.add_pixels_with(IVec2::ZERO, UVec2::new(256, 256), |_, _| Some(px)).unwrap();
    assert_eq!(solid(&world, big).pixels as usize, MAX_SOLID_PIXELS);
    assert_eq!(world.solids.add_pixels(IVec2::new(500, 0), 1, 1, &[255; 4]), Err(SolidError::NoPixelRoom));
    assert_eq!(world.solids.len(), 1);
    assert!(world.solids.remove(big));
    assert!(world.solids.add_pixels(IVec2::new(500, 0), 1, 1, &[255; 4]).is_ok());
}

#[test]
fn pixel_shapes_keep_each_pixels_colour_and_material_while_others_come_and_go() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    // Three shapes of terrain pixels, as a Fragment would be: a triangle each, of its own
    // colour, sand on its top row and rock below.
    let pixel = |n: u8| move |x: u32, y: u32| (x <= y).then_some(SolidPixel { rgba: [n, x as u8, y as u8, 255], material: if y == 0 { Material::Sand } else { Material::Rock } });
    let ids: Vec<SolidId> = (0..3u8).map(|n| world.solids.add_pixels_with(IVec2::new(n as i32 * 100, 0), UVec2::new(70 + n as u32, 70), pixel(n)).unwrap()).collect();
    let read = |world: &World, id: SolidId| world.solids.pixels(id).collect::<Vec<_>>();
    let expected = |n: u8| (0..70u32).flat_map(move |y| (0..=y.min(69 + n as u32)).map(move |x| (UVec2::new(x, y), pixel(n)(x, y).unwrap()))).collect::<Vec<_>>();
    for n in 0..3u8 {
        assert_eq!(read(&world, ids[n as usize]), expected(n));
    }

    // The middle one goes, the others move, and a new one takes the room.
    assert!(world.solids.remove(ids[1]));
    world.solids.set_velocity(ids[2], Vec2::new(-1.0, 2.0));
    for _ in 0..10 {
        tick(&mut world, &mut actors);
    }
    let late = world.solids.add_pixels_with(IVec2::new(0, 300), UVec2::new(9, 70), pixel(9)).unwrap();
    assert_eq!(read(&world, ids[0]), expected(0));
    assert_eq!(read(&world, ids[2]), expected(2));
    assert_eq!(read(&world, late).len(), (1..=9).sum::<usize>() + 61 * 9);
    assert!(read(&world, ids[1]).is_empty());
    assert_eq!(solid(&world, ids[2]).pos, IVec2::new(190, 20));
    assert!(world.solid_point(Vec2::new(190.5, 89.5)) && !world.solid_point(Vec2::new(259.5, 20.5)), "its mask moved down the pool with it");
}

#[test]
fn carrying_leaves_behind_what_cannot_follow_and_does_not_drag_what_does_not_stand() {
    // A rider that a wall holds back slides off; that is no Crush.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, y| ((70..80).contains(&x) && y < 59).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    let platform = world.solids.add_box(IVec2::new(40, 60), UVec2::new(30, 6)).unwrap();
    let rider = actors.spawn(Actor::at(Vec2::new(55.0, 60.0))).unwrap();
    world.solids.set_velocity(platform, Vec2::new(1.0, 0.0));
    for _ in 0..25 {
        tick(&mut world, &mut actors);
        assert!(world.solids.crushes().is_empty());
    }
    assert_eq!((actors.get(rider).unwrap().pos, solid(&world, platform).pos.x), (Vec2::new(67.0, 60.0), 65));
    assert_eq!(solid(&world, platform).blocked(), None);

    // One that stands across two platforms moving together is carried once, not twice.
    let mut world = World::new();
    let pair = [world.solids.add_box(IVec2::new(0, 0), UVec2::new(20, 6)).unwrap(), world.solids.add_box(IVec2::new(20, 0), UVec2::new(20, 6)).unwrap()];
    let astride = actors.spawn(Actor::at(Vec2::new(20.0, 0.0))).unwrap();
    for id in pair {
        world.solids.set_velocity(id, Vec2::new(-1.0, 0.5));
    }
    for _ in 0..20 {
        tick(&mut world, &mut actors);
    }
    assert_eq!((actors.get(astride).unwrap().pos, solid(&world, pair[1]).pos), (Vec2::new(0.0, 10.0), IVec2::new(0, 10)));
    actors.despawn(astride);

    // An actor that does not fall (a flier, or one in a game seen from above) is not carried.
    let mut world = World::new();
    let platform = world.solids.add_box(IVec2::new(0, 0), UVec2::new(40, 6)).unwrap();
    let flier = actors.spawn(Actor { gravity: 0.0, ..Actor::at(Vec2::new(20.0, 0.0)) }).unwrap();
    // One that jumps off a sinking lift leaves it.
    let lift = world.solids.add_box(IVec2::new(100, 0), UVec2::new(40, 6)).unwrap();
    let jumper = actors.spawn(Actor::at(Vec2::new(120.0, 0.0))).unwrap();
    // One that does not collide is neither carried nor pushed.
    let ghost = actors.spawn(Actor { collides: false, gravity: 0.0, ..Actor::at(Vec2::new(30.0, 0.0)) }).unwrap();
    tick(&mut world, &mut actors);
    world.solids.set_velocity(platform, Vec2::new(2.0, -1.0));
    world.solids.set_velocity(lift, Vec2::new(0.0, 4.0));
    actors.get_mut(jumper).unwrap().vel.y = -3.0;
    tick(&mut world, &mut actors);
    assert_eq!(actors.get(flier).unwrap().pos, Vec2::new(20.0, -1.0), "pushed up by the platform under it, not carried along");
    assert!(actors.get(jumper).unwrap().pos.y < -2.0 && solid(&world, lift).pos.y == 4);
    assert_eq!(actors.get(ghost).unwrap().pos, Vec2::new(30.0, 0.0));
}

#[test]
fn a_pushed_actor_climbs_small_ledges_as_it_does_walking() {
    // A step one pixel high in the floor, from x = 80 on.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, y| (y >= 100 || (x >= 80 && y == 99)).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    let walker = actors.spawn(Actor::at(Vec2::new(70.0, 100.0))).unwrap();
    let ram = world.solids.add_box(IVec2::new(40, 80), UVec2::new(10, 18)).unwrap();
    world.solids.set_velocity(ram, Vec2::new(1.0, 0.0));
    for _ in 0..50 {
        tick(&mut world, &mut actors);
        assert!(world.solids.crushes().is_empty(), "a ledge it can climb is nothing to be crushed against");
    }
    let a = actors.get(walker).unwrap();
    assert_eq!((a.pos, a.on_ground), (Vec2::new(103.0, 99.0), true));
}

#[test]
fn a_blocked_solid_stays_blocked_while_it_presses_and_frees_itself_when_it_can() {
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, _| (x >= 12).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    let slow = world.solids.add_box(IVec2::new(0, 10), UVec2::new(10, 10)).unwrap();
    world.solids.set_velocity(slow, Vec2::new(0.25, 0.0));
    for _ in 0..12 {
        tick(&mut world, &mut actors);
    }
    // However slowly it presses, it reads as blocked in every tick, not one in four.
    for _ in 0..9 {
        tick(&mut world, &mut actors);
        assert_eq!((solid(&world, slow).pos.x, solid(&world, slow).blocked_x), (2, Some(Blocker::World)));
        assert_eq!(solid(&world, slow).vel, Vec2::new(0.25, 0.0), "the engine leaves its velocity alone");
    }
    // Turned round it is free at once, and has saved up nothing while it waited.
    world.solids.set_velocity(slow, Vec2::new(-0.25, 0.0));
    let seen: Vec<i32> = (0..4)
        .map(|_| {
            tick(&mut world, &mut actors);
            assert_eq!(solid(&world, slow).blocked(), None);
            solid(&world, slow).pos.x
        })
        .collect();
    assert_eq!(seen, [2, 2, 2, 1]);

    // Solid ground that comes to rest inside a solid (the materials do not see Moving
    // Solids) does not lock it: it is blocked only by what it would newly cover.
    let mut world = floored();
    let buried = world.solids.add_box(IVec2::new(50, 50), UVec2::new(10, 10)).unwrap();
    world.terrain.as_mut().unwrap().paint_material(Vec2::new(55.0, 55.0), 3.0, ROCK, Material::Sand);
    world.solids.set_velocity(buried, Vec2::new(1.0, 0.0));
    for _ in 0..5 {
        tick(&mut world, &mut actors);
    }
    assert_eq!((solid(&world, buried).pos.x, solid(&world, buried).blocked()), (55, None));
}

#[test]
fn queries_and_actors_far_outside_the_world_and_boxes_turned_inside_out_meet_no_solid() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let slab = world.solids.add_box(IVec2::ZERO, UVec2::new(10, 10)).unwrap();
    world.solids.set_velocity(slab, Vec2::new(1.0, 0.0));
    for p in [Vec2::new(3.0e9, 0.0), Vec2::new(-3.0e9, 5.0), Vec2::new(f32::INFINITY, 0.0), Vec2::new(5.0, f32::NEG_INFINITY)] {
        assert!(!world.solid_point(p), "{p} is in no solid");
        assert!(!world.solid_box(p, p + Vec2::ONE));
    }
    assert!(world.solid_box(Vec2::ZERO, Vec2::new(3.0e9, 1.0)), "a box as long as the numbers still meets it");
    // As for terrain, a box whose far corner is before its near one covers nothing.
    assert!(!world.solid_box(Vec2::new(5.0, 5.0), Vec2::new(3.0, 3.0)) && !world.solid_box(Vec2::new(5.0, 5.0), Vec2::new(5.0, 5.0)));
    // Actors at places that are no place, and one as wide as the numbers, are stepped as before.
    for pos in [Vec2::new(f32::INFINITY, 0.0), Vec2::new(3.0e9, 0.0), Vec2::new(f32::NAN, 0.0)] {
        actors.spawn(Actor { gravity: 0.0, ..Actor::at(pos) }).unwrap();
    }
    let wide = actors.spawn(Actor { gravity: 0.0, half_width: 3.0e9, ..Actor::at(Vec2::new(0.0, 50.0)) }).unwrap();
    for _ in 0..5 {
        tick(&mut world, &mut actors);
    }
    assert_eq!((solid(&world, slab).pos.x, actors.get(wide).unwrap().pos), (5, Vec2::new(0.0, 50.0)));
}

#[test]
fn a_solid_is_not_made_or_moved_past_the_end_of_the_world() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let edge = 1 << 30;
    assert_eq!(world.solids.add_box(IVec2::new(i32::MAX, 0), UVec2::new(4, 4)), Err(SolidError::OutOfWorld));
    assert_eq!(world.solids.add_box(IVec2::new(0, -edge - 1), UVec2::new(4, 4)), Err(SolidError::OutOfWorld));
    assert_eq!(world.solids.add_pixels(IVec2::new(i32::MIN, 0), 1, 1, &[255; 4]), Err(SolidError::OutOfWorld));
    assert_eq!(world.solids.add_pixels(IVec2::ZERO, u32::MAX, u32::MAX, &[]), Err(SolidError::BadPixels));
    assert!(world.solids.is_empty());

    // At the edge a solid stops as at a wall.
    let runner = world.solids.add_box(IVec2::new(edge - 20, -edge), UVec2::new(65_536, 65_536)).unwrap();
    world.solids.set_velocity(runner, Vec2::new(16.0, -16.0));
    for _ in 0..4 {
        tick(&mut world, &mut actors);
    }
    let r = solid(&world, runner);
    assert_eq!((r.pos, r.blocked_x, r.blocked_y), (IVec2::new(edge, -edge), Some(Blocker::World), Some(Blocker::World)));
}

#[test]
fn solids_that_move_together_are_not_one_body() {
    // The limit SPEC 15.3 states: solids move one after another, so a floor and a ceiling
    // made as two solids crush a rider that only just fits between them, and one made as
    // one shape of pixels does not.
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let floor = world.solids.add_box(IVec2::new(0, 50), UVec2::new(20, 4)).unwrap();
    let ceiling = world.solids.add_box(IVec2::new(0, 34), UVec2::new(20, 4)).unwrap();
    let rider = actors.spawn(Actor { height: 12.0, ..Actor::at(Vec2::new(10.0, 50.0)) }).unwrap();
    for id in [floor, ceiling] {
        world.solids.set_velocity(id, Vec2::new(0.0, -1.0));
    }
    tick(&mut world, &mut actors);
    assert_eq!(world.solids.crushes(), [Crush { solid: floor, actor: rider, dir: -IVec2::Y, against: Obstacle::Solid(ceiling) }]);

    let mut world = World::new();
    let px = SolidPixel { rgba: ROCK, material: Material::Rock };
    let car = world.solids.add_pixels_with(IVec2::new(100, 34), UVec2::new(20, 20), |_, y| (!(4..16).contains(&y)).then_some(px)).unwrap();
    let rider = actors.spawn(Actor { height: 12.0, ..Actor::at(Vec2::new(110.0, 50.0)) }).unwrap();
    for vel in [Vec2::new(0.0, -16.0), Vec2::new(3.0, 16.0)] {
        world.solids.set_velocity(car, vel);
        for _ in 0..10 {
            tick(&mut world, &mut actors);
            assert!(world.solids.crushes().is_empty());
            assert_eq!(actors.get(rider).unwrap().pos, solid(&world, car).pos.as_vec2() + Vec2::new(10.0, 16.0), "the rider stays in the car");
        }
    }
}

/// A lift the game steers from `update`, with a rider, in a real engine.
#[derive(Clone)]
struct Shaft {
    lift: SolidId,
    rider: ActorId,
    /// The Crushes `update` has read, in the tick after each was made.
    crushed: Vec<(u64, Crush)>,
}

impl Shaft {
    fn init(ctx: &mut Ctx) -> Self {
        // A ceiling 30 pixels above the rider's head.
        ctx.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y < 12).then_some((ROCK, Material::Rock)));
        let lift = ctx.world.solids.add_box(IVec2::new(40, 50), UVec2::new(32, 4)).unwrap();
        Shaft { lift, rider: ctx.actors.spawn(Actor::at(Vec2::new(56.0, 50.0))).unwrap(), crushed: Vec::new() }
    }
}

impl Game for Shaft {
    fn update(&mut self, ctx: &mut Ctx) {
        ctx.world.solids.set_velocity(self.lift, Vec2::new(0.0, -1.0));
        let tick = ctx.time.tick;
        self.crushed.extend(ctx.world.solids.crushes().iter().map(|&c| (tick, c)));
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_engine_moves_solids_before_actors_and_update_reads_the_crushes_of_the_tick_before() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Shaft::init).unwrap();
    let (lift, rider) = (h.engine.game.lift, h.engine.game.rider);
    let start = h.engine.time.tick;
    for n in 1..=30 {
        h.step();
        let (a, l) = (*h.engine.actors.get(rider).unwrap(), h.engine.world.solids.get(lift).unwrap());
        assert_eq!((l.pos.y, a.pos.y, a.on_ground), (50 - n, 50.0 - n as f32, true), "tick {n}: the lift rises a pixel and the rider stands on it");
    }
    assert!(h.engine.game.crushed.is_empty());
    // Its head is at the ceiling now (y = 12): the next tick pins it, and the `update` after
    // that reads the Crush.
    h.step();
    assert!(h.engine.game.crushed.is_empty(), "made after this tick's `update`");
    h.step();
    let expected = Crush { solid: lift, actor: rider, dir: -IVec2::Y, against: Obstacle::World };
    assert_eq!(h.engine.game.crushed, [(start + 31, expected)]);
    assert_eq!(h.engine.actors.get(rider).unwrap().pos, Vec2::new(56.0, 20.0));
    assert_eq!(h.engine.world.solids.get(lift).unwrap().blocked_y, Some(Blocker::Actor(rider)));
}

/// One tick with the clocks run first, in the engine's order: the actors', then the solids'.
fn tick_in(world: &mut World, actors: &mut Actors, bubbles: &Bubbles) {
    actors.clock(bubbles);
    world.solids.clock(bubbles);
    tick(world, actors);
}

#[test]
fn a_solid_in_a_time_bubble_moves_at_the_bubbles_rate_as_an_actor_beside_it_does() {
    let mut world = World::new();
    let mut actors = Actors::new(4);
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(-1000.0, 0.0), Vec2::new(1000.0, 20.0)), 0.5));
    assert!(bubbles.set(2, BubbleShape::rect(Vec2::new(-1000.0, 60.0), Vec2::new(1000.0, 80.0)), 2.0));
    // Three bands: half speed, no bubble, double speed. In each a box and, well clear of it,
    // an actor that floats, both drifting right at a pixel a tick with their centres level.
    let lanes = [(10, 30), (40, 60), (70, 120)].map(|(y, far)| {
        let drifting = world.solids.add_box(IVec2::new(0, y - 4), UVec2::new(8, 8)).unwrap();
        world.solids.set_velocity(drifting, Vec2::X);
        (drifting, actors.spawn(Actor { gravity: 0.0, vel: Vec2::X, ..Actor::at(Vec2::new(50.0, y as f32 + 4.0)) }).unwrap(), far)
    });
    for _ in 0..60 {
        tick_in(&mut world, &mut actors, &bubbles);
        for (drifting, actor, _) in lanes {
            assert_eq!(solid(&world, drifting).time, actors.get(actor).unwrap().time, "a solid's clock runs as an actor's does");
        }
    }
    for (drifting, actor, far) in lanes {
        assert_eq!((solid(&world, drifting).pos.x, actors.get(actor).unwrap().pos.x), (far, 50.0 + far as f32));
    }
    assert_eq!(lanes.map(|(drifting, ..)| solid(&world, drifting).time.steps), [0, 1, 2]);

    for _ in 0..10 {
        tick_in(&mut world, &mut actors, &Bubbles::default());
    }
    let after = lanes.map(|(drifting, ..)| (solid(&world, drifting).pos.x, solid(&world, drifting).time));
    assert_eq!(after, [(40, ActorTime::default()), (70, ActorTime::default()), (130, ActorTime::default())], "with the bubbles gone every solid is back to one step a tick");
}

#[test]
fn a_solid_in_still_time_holds_still_is_still_a_floor_and_reports_no_crush() {
    let mut world = floored();
    let mut actors = Actors::new(4);
    let mut bubbles = Bubbles::default();
    let victim = actors.spawn(Actor::at(Vec2::new(60.0, 100.0))).unwrap();
    let press = world.solids.add_box(IVec2::new(50, 60), UVec2::new(20, 10)).unwrap();
    world.solids.set_velocity(press, Vec2::new(0.0, 1.0));
    for _ in 0..40 {
        tick_in(&mut world, &mut actors, &bubbles);
    }
    let pinned = Crush { solid: press, actor: victim, dir: IVec2::Y, against: Obstacle::World };
    assert_eq!((solid(&world, press).pos, solid(&world, press).blocked_y, world.solids.crushes()), (IVec2::new(50, 82), Some(Blocker::Actor(victim)), &[pinned][..]));

    // Still time round the centre of the press, and of nothing else.
    assert!(bubbles.set(1, BubbleShape::circle(Vec2::new(60.0, 87.0), 2.0), 0.0));
    let walker = actors.spawn(Actor::at(Vec2::new(55.0, 60.0))).unwrap();
    for _ in 0..30 {
        tick_in(&mut world, &mut actors, &bubbles);
        let p = solid(&world, press);
        assert_eq!((p.pos, p.time.steps), (IVec2::new(50, 82), 0), "it takes no step, so it does not move");
        assert_eq!(p.blocked_y, Some(Blocker::Actor(victim)), "what blocked it in its last step still reads");
        assert!(world.solids.crushes().is_empty(), "a solid that does not press reports no Crush");
    }
    let w = actors.get(walker).unwrap();
    assert_eq!((w.pos, w.on_ground), (Vec2::new(55.0, 82.0), true), "an actor lands on it and stands");

    assert!(bubbles.pop(1));
    tick_in(&mut world, &mut actors, &bubbles);
    assert_eq!((world.solids.crushes(), solid(&world, press).time), (&[pinned][..], ActorTime::default()), "its time runs again, and it presses again");
}

#[test]
fn an_actor_in_still_time_is_carried_pushed_and_crushed_by_a_solid_that_is_not() {
    // A wall from x = 80 on, above the level the platform runs at.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, y| (x >= 80 && y < 60).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(4);
    // Still time in a band that holds the actor's centre and the centre of neither solid.
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(-1000.0, 50.0), Vec2::new(1000.0, 59.0)), 0.0));
    let platform = world.solids.add_box(IVec2::new(0, 60), UVec2::new(100, 6)).unwrap();
    let frozen = actors.spawn(Actor::at(Vec2::new(20.0, 60.0))).unwrap();

    world.solids.set_velocity(platform, Vec2::new(1.0, 0.0));
    for n in 1..=20 {
        tick_in(&mut world, &mut actors, &bubbles);
        let a = actors.get(frozen).unwrap();
        assert_eq!((a.time.steps, solid(&world, platform).time.steps), (0, 1));
        assert_eq!((a.pos, a.prev), (Vec2::new(20.0 + n as f32, 60.0), a.pos), "the platform carries it at the platform's rate");
    }
    world.solids.set_velocity(platform, Vec2::ZERO);

    // A tall ram, its centre above the band, pushes it along the platform into the wall.
    let ram = world.solids.add_box(IVec2::new(0, 0), UVec2::new(10, 60)).unwrap();
    world.solids.set_velocity(ram, Vec2::new(2.0, 0.0));
    for _ in 0..40 {
        tick_in(&mut world, &mut actors, &bubbles);
        assert_eq!(actors.get(frozen).unwrap().time.steps, 0);
        assert!(!inside_a_solid(&world, &actors, frozen), "the actor is never inside a solid");
    }
    assert_eq!(actors.get(frozen).unwrap().pos, Vec2::new(77.0, 60.0), "pushed until its side is at the wall");
    assert_eq!(world.solids.crushes(), [Crush { solid: ram, actor: frozen, dir: IVec2::X, against: Obstacle::World }]);
    assert_eq!((solid(&world, ram).pos.x, solid(&world, ram).blocked_x), (64, Some(Blocker::Actor(frozen))));
}

#[test]
fn crushes_past_the_limit_are_counted_once_for_a_solid_and_an_actor_in_a_tick() {
    // A corner: a floor from x = 44 on and a wall from x = 50 on. Seventy actors stand in it
    // in one place, under and beside a solid shaped to fit round them.
    let mut world = World::new();
    world.create_terrain(240, 120, Vec2::ZERO, 10).generate_materials(|x, y| ((x >= 44 && y >= 88) || (x >= 50 && y >= 80)).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(128);
    let crowd: Vec<ActorId> = (0..70).map(|_| actors.spawn(Actor::at(Vec2::new(47.0, 88.0))).unwrap()).collect();
    let px = SolidPixel { rgba: ROCK, material: Material::Rock };
    let hook = world.solids.add_pixels_with(IVec2::new(40, 76), UVec2::new(10, 12), |x, y| (x < 4 || y < 4).then_some(px)).unwrap();
    // It presses right and down, four steps a tick: each actor is pinned against the wall
    // and against the floor in every step, eight times a tick.
    world.solids.set_velocity(hook, Vec2::new(1.0, 1.0));
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::circle(Vec2::new(45.0, 82.0), 1.0), 4.0));
    for n in 1..=5 {
        tick_in(&mut world, &mut actors, &bubbles);
        assert_eq!(solid(&world, hook).time.steps, 4);
        let crushes = world.solids.crushes();
        assert_eq!(crushes.len(), MAX_CRUSHES);
        for (crush, &actor) in crushes.iter().zip(&crowd) {
            assert_eq!(*crush, Crush { solid: hook, actor, dir: IVec2::X, against: Obstacle::World }, "one report for each actor");
        }
        assert_eq!(world.solids.dropped_crushes(), n * (70 - MAX_CRUSHES as u32), "tick {n}: each pair past the limit is counted once");
    }
    assert_eq!((solid(&world, hook).pos, solid(&world, hook).blocked_x, solid(&world, hook).blocked_y), (IVec2::new(40, 76), Some(Blocker::Actor(crowd[0])), Some(Blocker::Actor(crowd[0]))));
}

#[test]
fn a_solid_handle_goes_through_a_number_and_back() {
    let mut world = World::new();
    let ids: Vec<SolidId> = (0..3).map(|i| world.solids.add_box(IVec2::new(i * 20, 0), UVec2::new(10, 10)).unwrap()).collect();
    assert!(world.solids.remove(ids[1]));
    let again = world.solids.add_box(IVec2::new(0, 40), UVec2::new(10, 10)).unwrap();
    for id in ids.iter().copied().chain([again]) {
        assert_eq!(SolidId::from_number(id.to_number()), id);
    }
    assert_ne!(again.to_number(), ids[1].to_number(), "a slot used again has another generation, and so another number");
    assert_eq!(world.solids.get(SolidId::from_number(again.to_number())).map(|s| s.pos), Some(IVec2::new(0, 40)));
}
