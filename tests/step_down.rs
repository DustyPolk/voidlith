//! An actor that stands steps down as it steps up (SPEC.md section 15.3).
#![cfg(all(feature = "sim-world", feature = "sim-actors"))]

use voidlith::headless::HeadlessSim;
use voidlith::prelude::*;

const ROCK: [u8; 4] = [90, 80, 70, 255];

fn top(x: u32) -> u32 {
    match x {
        ..24 => 40,
        24..32 => 42,
        32..40 => 44,
        _ => 47,
    }
}

fn walk_the_stairs(step_up: u8) -> Vec<Actor> {
    let mut sim = HeadlessSim::new(60, 1, 8);
    sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|x, y| (y >= top(x)).then_some((ROCK, Material::Rock)));
    let id = sim.actors.spawn(Actor { step_up, ..Actor::at(Vec2::new(12.0, 40.0)) }).unwrap();
    sim.step_ticks(5);
    (0..40)
        .map(|_| {
            sim.actors.get_mut(id).unwrap().vel.x = 1.0;
            sim.step();
            *sim.actors.get(id).unwrap()
        })
        .collect()
}

#[test]
fn an_actor_follows_a_drop_of_its_step_up_and_walks_off_a_deeper_one() {
    let trail = walk_the_stairs(2);
    let left = |a: &Actor| (a.pos.x - a.half_width) as u32;
    let (before, after): (Vec<&Actor>, Vec<&Actor>) = trail.iter().partition(|a| left(a) < 40);
    for a in &before {
        assert!(a.on_ground && a.pos.y == top(left(a)) as f32, "down the 2 pixel steps it stands on each: feet at {}, on the ground {}", a.pos, a.on_ground);
    }
    assert!(!after[0].on_ground && after[0].pos.y < 47.0, "it walks off the 3 pixel drop and falls: feet at {}", after[0].pos);
    let end = trail.last().unwrap();
    assert_eq!((end.pos.y, end.on_ground), (47.0, true), "it lands on the bottom step: {}", end.pos);
}

#[test]
fn an_actor_that_climbs_nothing_steps_down_nothing() {
    let trail = walk_the_stairs(0);
    let first_drop = trail.iter().find(|a| a.pos.x - a.half_width >= 24.0).unwrap();
    assert!(!first_drop.on_ground, "with `step_up` 0 it falls down a 2 pixel step: feet at {}", first_drop.pos);
}
