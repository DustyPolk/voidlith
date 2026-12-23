//! The `topdown` example, played with no window through its own keys: a walk
//! round the yard that takes all eight directions, wades into the pond, crosses the drift of
//! snow and meets all four walls. It writes the picture `target/shots/69a/yard.png`.
#![cfg(all(feature = "sim-world", feature = "sim-actors"))]

#[path = "../examples/topdown/main.rs"]
#[allow(dead_code)]
mod topdown;

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::View;
use voidlith::sim::actors::Facing;
use topdown::{DRIFT, POND, ROUND, YARD, Yard};

fn player(h: &HeadlessGame<Yard>) -> (Actor, Facing) {
    let id = h.engine.game.player;
    (*h.engine.actors.get(id).unwrap(), h.engine.actors.facing(id).unwrap())
}

/// The facing a set of held keys asks for.
fn asked(keys: &[Key]) -> Facing {
    let held = |key| keys.contains(&key) as i32 as f32;
    Facing::of(Vec2::new(held(Key::D) - held(Key::A), held(Key::S) - held(Key::W))).unwrap()
}

#[test]
fn a_walk_round_the_yard_goes_eight_ways_through_the_pond_and_the_drift_and_stops_at_every_wall() {
    let mut h = topdown::headless().unwrap();
    assert_eq!(h.engine.world.view(), View::TopDown);
    assert_eq!(player(&h).1, Facing::North, "it starts at the gate, looking into the yard");

    // Which walls it rested against, how deep it stood in water and in snow, and the ways it faced.
    let (mut walls, mut wet, mut in_snow, mut slowed) = ([false; 4], 0.0f32, false, false);
    let mut faced = std::collections::HashSet::new();
    let mut before = player(&h).0.pos;
    topdown::walk_round(
        &mut h,
        |h, leg| {
            let (a, facing) = player(h);
            let (min, max) = a.bounds();
            assert!(a.on_ground && !h.engine.world.blocks_walker(min, max), "leg {leg}: at {} it stands in a wall", a.pos);
            assert_eq!(facing, asked(ROUND[leg].0), "leg {leg}: it faces the way the keys point, even against a wall");
            if a.hit_wall {
                walls[0] |= min.x == YARD.0.x;
                walls[1] |= max.x == YARD.1.x;
                walls[2] |= min.y == YARD.0.y;
                walls[3] |= max.y == YARD.1.y;
            }
            wet = wet.max(a.contact.liquid);
            slowed |= a.contact.liquid > 0.9 && (0.5..1.1).contains(&a.pos.distance(before));
            in_snow |= h.engine.world.solid_box(min, max);
            before = a.pos;
        },
        |h, _| {
            faced.insert(player(h).1);
        },
    );
    assert_eq!(faced.len(), 8, "it walked {faced:?}");
    assert_eq!(walls, [true; 4], "west, east, north, south: it rested against each wall");
    assert!(wet > 0.9 && slowed, "it waded into the pond ({wet} of its box in water) and the water slowed it");
    assert!(in_snow, "it walked into the drift");

    // The pond and the drift are where they were made: the walk moved neither.
    let terrain = h.engine.world.terrain.as_ref().unwrap();
    assert!(terrain.liquid(POND.0 + Vec2::new(0.0, 10.0)) && terrain.solid(DRIFT.0 - Vec2::new(0.0, 6.0)));
    let (a, facing) = player(&h);
    assert_eq!(facing, Facing::South);
    assert!((a.pos.x - topdown::GATE.x).abs() < 4.0 && a.pos.y > 80.0 && a.pos.y < 100.0, "it ends on the path in the middle of the yard: {}", a.pos);

    std::fs::create_dir_all("target/shots/69a").unwrap();
    h.save_final("target/shots/69a/yard.png").unwrap();
}

#[test]
fn the_walk_is_the_same_on_every_run() {
    let (mut a, mut b) = (topdown::headless().unwrap(), topdown::headless().unwrap());
    topdown::walk_round(&mut a, |_, _| {}, |_, _| {});
    let mut ticks = 0;
    topdown::walk_round(&mut b, |_, _| ticks += 1, |_, _| {});
    assert_eq!(ticks, ROUND.iter().map(|(_, ticks)| ticks).sum::<u32>());
    assert_eq!(a.engine.state_hash(), b.engine.state_hash());
    assert_eq!(player(&a).0.pos, player(&b).0.pos);
}
