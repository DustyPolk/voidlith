//! Pure-CPU integration tests for `sim::FogMap` (ADR-0003).
//!
//! Runs with zero GPU dependency: verifies layout/Copy/Default/PartialEq, coordinate mapping,
//! sanitization, `reveal_circle`, `clear`, `reveal_all`, `reveal_los` and `reveal_cone_los`
//! against terrain and tilemap occluders (including wall-face retention), `generation` dirty
//! tracking, and `Rewind` + `StateHash` bit-exact determinism.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::prelude::*;
use voidlith::sim::{FOG_MAP_SIZE, FogMap, Rewind, StateHash};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const TOTAL_CELLS: u32 = (FOG_MAP_SIZE * FOG_MAP_SIZE) as u32;

fn fog_hash(fog: &FogMap) -> u64 {
    let mut h = StateHash::new();
    fog.hash_into(&mut h);
    h.finish()
}

#[test]
fn layout_defaults_sanitization_circle_clear_and_reveal_all() {
    assert_eq!(FOG_MAP_SIZE, 128);
    assert!(std::mem::size_of::<FogMap>() <= 2080, "FogMap should stay compact (~2 KB), got {} bytes", std::mem::size_of::<FogMap>());

    let def = FogMap::default();
    assert_eq!(def.origin(), Vec2::ZERO);
    assert_eq!(def.cell_size(), 8.0);
    assert_eq!(def.explored_count(), 0);
    assert_eq!(def.explored_ratio(), 0.0);

    // Plain Copy semantics.
    let copy: FogMap = def;
    assert_eq!(copy, def);

    // Sanitization in FogMap::new.
    let bad_origin = FogMap::new(Vec2::new(f32::NAN, 12.0), 4.0);
    assert_eq!(bad_origin.origin(), Vec2::ZERO);
    assert_eq!(bad_origin.cell_size(), 4.0);

    let inf_origin = FogMap::new(Vec2::new(0.0, f32::INFINITY), -2.0);
    assert_eq!(inf_origin.origin(), Vec2::ZERO);
    assert_eq!(inf_origin.cell_size(), 8.0);

    assert_eq!(FogMap::new(Vec2::ZERO, f32::NAN).cell_size(), 8.0);
    assert_eq!(FogMap::new(Vec2::ZERO, f32::INFINITY).cell_size(), 8.0);
    assert_eq!(FogMap::new(Vec2::ZERO, 0.0).cell_size(), 8.0);
    assert_eq!(FogMap::new(Vec2::ZERO, -10.0).cell_size(), 8.0);
    assert_eq!(FogMap::new(Vec2::ZERO, 0.25).cell_size(), 1.0);
    assert_eq!(FogMap::new(Vec2::new(-0.0, -0.0), 1.0).origin(), Vec2::ZERO);

    // Non-zero origin & reveal_circle.
    let mut fog = FogMap::new(Vec2::new(-64.0, 32.0), 8.0);
    let gen0 = fog.generation();

    // Out-of-bounds and non-finite queries always return false.
    assert!(!fog.is_explored(Vec2::new(-65.0, 36.0)));
    assert!(!fog.is_explored(Vec2::new(-64.0 + 128.0 * 8.0, 36.0)));
    assert!(!fog.is_explored(Vec2::new(f32::NAN, 36.0)));
    assert!(!fog.is_explored(Vec2::new(0.0, f32::NEG_INFINITY)));

    // Non-finite or non-positive radius reveal_circle is a no-op.
    fog.reveal_circle(Vec2::new(0.0, 64.0), 0.0);
    fog.reveal_circle(Vec2::new(0.0, 64.0), -10.0);
    fog.reveal_circle(Vec2::new(0.0, 64.0), f32::NAN);
    fog.reveal_circle(Vec2::new(0.0, 64.0), f32::INFINITY);
    fog.reveal_circle(Vec2::new(f32::NAN, 64.0), 20.0);
    assert_eq!(fog.explored_count(), 0);
    assert_eq!(fog.generation(), gen0);

    // Reveal a circle of radius 16 around cell (8, 4) center = (-64 + 68, 32 + 36) = (4, 68).
    let center = Vec2::new(4.0, 68.0);
    fog.reveal_circle(center, 16.0);
    assert!(fog.explored_count() > 0);
    assert!(fog.is_explored(center));
    assert!(fog.is_explored(center + Vec2::new(16.0, 0.0)));
    assert!(fog.is_explored(center - Vec2::new(0.0, 16.0)));
    assert!(!fog.is_explored(center + Vec2::new(24.0, 0.0)));
    assert!((fog.explored_ratio() - fog.explored_count() as f32 / TOTAL_CELLS as f32).abs() < 1e-7);

    // reveal_all sets every in-bounds cell and keeps out-of-bounds false.
    fog.reveal_all();
    assert_eq!(fog.explored_count(), TOTAL_CELLS);
    assert_eq!(fog.explored_ratio(), 1.0);
    assert!(fog.is_explored(Vec2::new(-64.0, 32.0)));
    assert!(fog.is_explored(Vec2::new(-64.0 + 127.0 * 8.0 + 7.9, 32.0 + 127.0 * 8.0 + 7.9)));
    assert!(!fog.is_explored(Vec2::new(-64.0 - 0.1, 32.0)));
    assert!(!fog.is_explored(Vec2::new(-64.0 + 128.0 * 8.0, 32.0)));

    // clear resets everything back to 0.
    fog.clear();
    assert_eq!(fog.explored_count(), 0);
    assert_eq!(fog.explored_ratio(), 0.0);
    assert!(!fog.is_explored(center));
}

#[test]
fn reveal_los_reveals_open_room_and_front_wall_while_hiding_behind_wall() {
    let mut world = World::new();
    // 2-cell-thick vertical rock wall at x = 48..64 (cells cx = 6 and cx = 7 for cell_size = 8).
    world.create_terrain(128, 128, Vec2::ZERO, 10).generate_materials(|x, _y| match x {
        48..64 => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let mut fog = FogMap::new(Vec2::ZERO, 8.0);
    let observer = Vec2::new(20.0, 44.0); // cell (2, 5), center = (20, 44)
    fog.reveal_los(&world, observer, 64.0);

    // Observer cell and open cells in front of the wall are explored.
    assert!(fog.is_explored(observer));
    assert!(fog.is_explored(Vec2::new(36.0, 44.0)), "open cell before wall");
    assert!(fog.is_explored(Vec2::new(44.0, 44.0)), "open cell directly adjacent to wall");

    // Front-facing wall cells (cx = 6, x = 48..56) stay visible in explored memory — both
    // directly ahead and along the wall face at steeper corridor angles.
    assert!(fog.is_explored(Vec2::new(52.0, 44.0)), "wall cell directly facing observer");
    assert!(fog.is_explored(Vec2::new(52.0, 20.0)), "wall cell visible at an angle along the wall");

    // Second layer of the thick wall (cx = 7, x = 56..64) and open space behind the wall (x >= 64)
    // remain unexplored.
    assert!(!fog.is_explored(Vec2::new(60.0, 44.0)), "interior rear layer of thick wall stays hidden");
    assert!(!fog.is_explored(Vec2::new(68.0, 44.0)), "open cell immediately behind wall stays hidden");
    assert!(!fog.is_explored(Vec2::new(76.0, 44.0)), "far open cell behind wall stays hidden");

    // Carve a doorway through the wall at y = 44: a subsequent reveal_los now sees behind it.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(56.0, 44.0), 10.0, |_| {});
    fog.reveal_los(&world, observer, 64.0);
    assert!(fog.is_explored(Vec2::new(68.0, 44.0)), "open cell behind carved doorway becomes explored");
    assert!(fog.is_explored(Vec2::new(76.0, 44.0)));

    // Solid tilemap wall also occludes reveal_los identically.
    let mut tile_world = World::new();
    let mut cells = vec![0u32; 16 * 16];
    for ty in 0..16 {
        cells[ty * 16 + 5] = encode_cell(Some(Sprite::WHITE), 0, true); // x = 40..48
    }
    tile_world.add_tilemap(
        Vec2::ZERO,
        (16, 16),
        (8, 8),
        vec![LayerDesc {
            name: "walls".into(),
            layer: 12,
            cells,
            ..Default::default()
        }],
        Vec::new(),
    );
    let mut tile_fog = FogMap::new(Vec2::ZERO, 8.0);
    tile_fog.reveal_los(&tile_world, Vec2::new(20.0, 44.0), 56.0);
    assert!(tile_fog.is_explored(Vec2::new(36.0, 44.0)), "open cell before tile wall");
    assert!(tile_fog.is_explored(Vec2::new(44.0, 44.0)), "front-facing tile wall cell");
    assert!(!tile_fog.is_explored(Vec2::new(52.0, 44.0)), "open cell behind tile wall");
}

#[test]
fn reveal_cone_los_restricts_angle_and_respects_walls() {
    let mut world = World::new();
    // Solid wall block to the east at x = 64..72, y = 32..64.
    world.create_terrain(128, 128, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (64..72, 32..64) => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let origin = Vec2::new(44.0, 44.0); // cell (5, 5)
    let mut fog = FogMap::new(Vec2::ZERO, 8.0);
    let gen0 = fog.generation();

    // Invalid / degenerate cones are no-ops.
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::ZERO, 0.6);
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::X, 0.0);
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::X, -0.5);
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::new(f32::NAN, 0.0), 0.6);
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::X, f32::NAN);
    assert_eq!(fog.explored_count(), 0);
    assert_eq!(fog.generation(), gen0);

    // Narrow 45° half-angle cone pointing east (+X).
    fog.reveal_cone_los(&world, origin, 48.0, Vec2::new(2.0, 0.0), std::f32::consts::FRAC_PI_4);

    // Origin and cells ahead inside the cone (up to and including the wall face) are explored.
    assert!(fog.is_explored(origin));
    assert!(fog.is_explored(Vec2::new(52.0, 44.0)), "ahead in cone");
    assert!(fog.is_explored(Vec2::new(60.0, 44.0)), "just before wall in cone");
    assert!(fog.is_explored(Vec2::new(68.0, 44.0)), "wall face inside cone");

    // Behind the wall inside the cone stays hidden.
    assert!(!fog.is_explored(Vec2::new(76.0, 44.0)), "behind wall inside cone");

    // Behind, above, and below the observer (outside the 45° cone) stay hidden.
    assert!(!fog.is_explored(Vec2::new(28.0, 44.0)), "behind cone");
    assert!(!fog.is_explored(Vec2::new(44.0, 20.0)), "north outside cone");
    assert!(!fog.is_explored(Vec2::new(44.0, 68.0)), "south outside cone");

    // half_angle >= PI delegates to full 360° reveal_los.
    let mut full_cone = FogMap::new(Vec2::ZERO, 8.0);
    full_cone.reveal_cone_los(&world, origin, 48.0, Vec2::Y, std::f32::consts::PI);
    let mut full_los = FogMap::new(Vec2::ZERO, 8.0);
    full_los.reveal_los(&world, origin, 48.0);
    assert_eq!(full_cone, full_los);
    assert_eq!(fog_hash(&full_cone), fog_hash(&full_los));
}

#[test]
fn generation_tracks_real_bit_changes_and_is_ignored_by_eq_and_state_hash() {
    let world = World::new();
    let mut a = FogMap::new(Vec2::ZERO, 8.0);
    let g0 = a.generation();

    // Clearing an already-empty map does not bump generation.
    a.clear();
    assert_eq!(a.generation(), g0);

    // Out-of-bounds reveal does not bump generation.
    a.reveal_circle(Vec2::new(-200.0, -200.0), 32.0);
    assert_eq!(a.generation(), g0);

    // First real reveal bumps generation once.
    a.reveal_circle(Vec2::new(64.0, 64.0), 24.0);
    let g1 = a.generation();
    assert_eq!(g1, g0 + 1);

    // Re-revealing the exact same region (circle, LOS, or cone) is idempotent: generation unchanged.
    a.reveal_circle(Vec2::new(64.0, 64.0), 24.0);
    a.reveal_los(&world, Vec2::new(64.0, 64.0), 16.0);
    a.reveal_cone_los(&world, Vec2::new(64.0, 64.0), 16.0, Vec2::X, 1.0);
    assert_eq!(a.generation(), g1, "idempotent re-reveals must not bump generation");

    // Clear and re-reveal the same circle: higher generation, identical explored bits.
    a.clear();
    assert_eq!(a.generation(), g1 + 1);
    a.reveal_circle(Vec2::new(64.0, 64.0), 24.0);
    assert_eq!(a.generation(), g1 + 2);

    let mut b = FogMap::new(Vec2::ZERO, 8.0);
    b.reveal_circle(Vec2::new(64.0, 64.0), 24.0);
    assert_ne!(a.generation(), b.generation());
    assert_eq!(a, b, "PartialEq must ignore generation");
    assert_eq!(fog_hash(&a), fog_hash(&b), "StateHash must ignore generation");

    // reveal_all bumps once; calling it again when full does not bump.
    a.reveal_all();
    let g_full = a.generation();
    a.reveal_all();
    assert_eq!(a.generation(), g_full, "reveal_all on already-full map must not bump generation");

    // Changing one cell changes the hash.
    let mut c = b;
    c.reveal_circle(Vec2::new(200.0, 200.0), 8.0);
    assert_ne!(b, c);
    assert_ne!(fog_hash(&b), fog_hash(&c));
}

#[test]
fn rewind_snapshot_restore_and_replay_are_bit_exact() {
    let mut world = World::new();
    world.create_terrain(256, 128, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (80..88, 0..80) | (160..168, 48..128) => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let waypoints = [
        (Vec2::new(20.0, 60.0), Vec2::X),
        (Vec2::new(40.0, 60.0), Vec2::new(1.0, 0.3)),
        (Vec2::new(60.0, 96.0), Vec2::new(1.0, -0.2)),
        (Vec2::new(108.0, 96.0), Vec2::new(1.0, -0.5)),
        (Vec2::new(140.0, 36.0), Vec2::X),
        (Vec2::new(196.0, 36.0), Vec2::Y),
    ];

    let mut fog = FogMap::new(Vec2::ZERO, 8.0);
    let mut rewind = Rewind::new(16);
    let mut hashes = Vec::new();

    for (tick, &(pos, dir)) in waypoints.iter().enumerate() {
        fog.reveal_cone_los(&world, pos, 52.0, dir, 0.9);
        fog.reveal_circle(pos, 14.0);
        rewind.record(tick as u64, &fog);
        hashes.push(fog_hash(&fog));
    }

    // Rewind to tick 2 and verify exact state match, then replay ticks 3..6 and confirm bit-exact
    // StateHash convergence with the original run.
    let restored_tick = rewind.restore(2, &mut fog);
    assert_eq!(restored_tick, Some(2));
    assert_eq!(fog_hash(&fog), hashes[2]);
    assert!(!fog.is_explored(Vec2::new(196.0, 36.0)), "future exploration must be undone by rewind");

    for tick in 3..waypoints.len() {
        let (pos, dir) = waypoints[tick];
        fog.reveal_cone_los(&world, pos, 52.0, dir, 0.9);
        fog.reveal_circle(pos, 14.0);
        assert_eq!(fog_hash(&fog), hashes[tick], "replayed tick {tick} diverged from original run");
    }
}
