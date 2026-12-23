//! Pure-CPU tests for `SimState`, `SimSnapshot`, and `TimeSnapshot` (no GPU or Renderer).

use voidlith::prelude::*;
use voidlith::sim::{Rewind, SimSnapshot, SimState};
use voidlith::sim::bubbles::BubbleShape;
use voidlith::sim::weather::{Climate, WeatherState};
use voidlith::world::fields::Field;
use voidlith::world::terrain::FragmentSettings;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn sim_state_snapshots_restores_and_hashes_all_cpu_subsystems_without_a_gpu() {
    let mut sim = SimState::new(60, 7, 64);
    sim.time.tick = 42;
    sim.time.set_scale(0.5);
    sim.time.hitstop(3);
    sim.time.pause_world(true);
    sim.time.bubble(1, BubbleShape::circle(Vec2::new(10.0, 20.0), 12.0), 0.25);
    let _ = sim.rng.next_u32();
    sim.weather.set_climate(Climate::stormy());
    sim.weather.force(WeatherState::Storm, 15);
    sim.weather.step(60);
    let hero = sim.actors.spawn(Actor::at(Vec2::new(12.0, 34.0))).unwrap();
    let torch = sim.lights.place(Light::point(Vec2::new(5.0, 6.0), 30.0)).unwrap();
    sim.fx.shockwave(Vec2::new(10.0, 10.0), 20.0, 3.0, 12);
    sim.fx.shake(2.0, 10).unscaled();

    let saved: SimSnapshot = sim.snapshot();
    assert_eq!(saved.tick(), 42);
    let hash_before = sim.state_hash();
    let rng_before = sim.rng.state();
    let weather_before = sim.weather.readings();

    // Mutate every CPU subsystem away from the snapshot.
    sim.time.tick = 100;
    sim.time.set_scale(2.0);
    sim.time.pause_world(false);
    sim.time.pop_bubble(1);
    let _ = sim.rng.next_u32();
    for _ in 0..20 {
        sim.weather.step(60);
    }
    sim.actors.despawn(hero);
    let late_actor = sim.actors.spawn(Actor::at(Vec2::new(99.0, 99.0))).unwrap();
    sim.lights.remove(torch);
    let late_light = sim.lights.place(Light::point(Vec2::new(80.0, 80.0), 10.0)).unwrap();
    sim.fx.flash(Vec2::ZERO, 40.0, Color::WHITE, 2.0, 8);
    assert_ne!(sim.state_hash(), hash_before);

    sim.restore(&saved).unwrap();
    assert_eq!(sim.state_hash(), hash_before);
    assert_eq!(sim.time.tick, 42);
    assert_eq!(sim.time.scale(), 0.5);
    assert!(sim.time.world_paused());
    assert_eq!(sim.time.rate_at(Vec2::new(10.0, 20.0)), 0.25);
    assert_eq!(sim.rng.state(), rng_before);
    assert_eq!(sim.weather.readings(), weather_before);
    assert!(sim.actors.alive(hero));
    assert!(!sim.actors.alive(late_actor));
    assert!(sim.lights.get(torch).is_some());
    assert!(sim.lights.get(late_light).is_none());
    assert_eq!(sim.fx.active(), 2);
}

#[test]
fn sim_state_restore_rewind_keeps_rewinding_controls_while_restoring_world_state() {
    let mut sim = SimState::new(60, 11, 32);
    sim.time.tick = 15;
    let a = sim.actors.spawn(Actor::at(Vec2::new(3.0, 4.0))).unwrap();
    let snap = sim.snapshot();
    let hash_at_15 = sim.state_hash();

    sim.time.tick = 30;
    sim.time.rewinding(true);
    sim.time.set_rewind_speed(3);
    sim.actors.get_mut(a).unwrap().pos = Vec2::new(50.0, 60.0);
    let _ = sim.rng.next_u32();

    sim.restore_rewind(&snap).unwrap();
    assert_eq!(sim.time.tick, 15);
    assert_eq!(sim.actors.get(a).unwrap().pos, Vec2::new(3.0, 4.0));
    assert!(sim.time.is_rewinding());
    assert_eq!(sim.time.rewind_speed(), 3);

    sim.time.rewinding(false);
    sim.time.set_rewind_speed(1);
    assert_eq!(sim.state_hash(), hash_at_15);
}

#[test]
fn sim_state_snapshots_restores_and_hashes_world_terrain_tilemaps_solids_fragments_and_wind_without_gpu() {
    use voidlith::world::tilemap::{LayerDesc, encode_cell};

    let rock = [90, 80, 70, 255];
    let sand = [210, 185, 110, 255];
    let mut sim = SimState::new(60, 42, 64);
    sim.world.keep_edits(16_384);
    sim.wind = Vec2::new(1.25, -0.25);

    // Terrain with a rock bridge attached to the left wall (so carving its stem detaches a Fragment),
    // plus a floor and a pile of sand.
    let terrain = sim.world.create_terrain(96, 64, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((rock, Material::Rock)),
        (0..28, 20..28) => Some((rock, Material::Rock)),
        (40..44, 12..16) => Some((sand, Material::Sand)),
        _ => None,
    });
    terrain.set_fragments(Some(FragmentSettings::default()));

    // Tilemap with one solid cell.
    let mut cells = vec![0u32; 8 * 8];
    cells[2 * 8 + 5] = encode_cell(Some(Sprite::WHITE), 0, true);
    let map = sim.world.add_tilemap(
        Vec2::ZERO,
        (8, 8),
        (8, 8),
        vec![LayerDesc { name: "walls".into(), layer: 12, cells, ..Default::default() }],
        Vec::new(),
    );

    // Moving Solid box moving right.
    let solid = sim.world.solids.add_box(IVec2::new(60, 30), UVec2::new(8, 8)).unwrap();
    sim.world.solids.set_velocity(solid, Vec2::new(1.0, 0.0));

    // Step a couple ticks before snapshotting.
    for tick in 0..3u64 {
        sim.time.tick = tick;
        sim.world.simulate_materials(tick, sim.wind.x, sim.time.bubbles());
        sim.world.step_solids(&mut sim.actors);
    }

    let snap = sim.snapshot();
    let hash_at_snap = sim.state_hash();
    let solid_pos_at_snap = sim.world.solids.get(solid).unwrap().pos;
    let solid_count_at_snap = sim.world.solids.len();
    assert!(sim.can_restore(&snap));

    // Mutate everything in World + wind: cut the bridge stem so a Fragment detaches, edit a tile,
    // heat fields, blast pixels, change wind, and step simulation.
    sim.wind = Vec2::new(-2.0, 0.5);
    sim.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(10.0, 24.0), 6.0, |_| {});
    sim.world.terrain.as_mut().unwrap().explode(Vec2::new(42.0, 14.0), 4.0, 200, |_| {});
    sim.world.terrain.as_mut().unwrap().fields.set(Field::Heat, 42, 14, 120);
    sim.world.tilemaps[map].set_cell(0, 5, 2, 0);
    for tick in 3..12u64 {
        sim.time.tick = tick;
        sim.world.simulate_materials(tick, sim.wind.x, sim.time.bubbles());
        sim.world.step_solids(&mut sim.actors);
    }

    assert!(sim.world.solids.len() > solid_count_at_snap, "carving bridge stem should detach a Fragment Moving Solid");
    assert_ne!(sim.world.solids.get(solid).unwrap().pos, solid_pos_at_snap);
    assert_eq!(sim.world.tilemaps[map].cell(0, 5, 2), 0);
    assert_ne!(sim.state_hash(), hash_at_snap);
    assert!(sim.can_restore(&snap));

    // Restore puts back terrain, fields, thrown pixels, fragments, tilemaps, solids, and wind bit-identically.
    sim.restore(&snap).unwrap();
    assert_eq!(sim.state_hash(), hash_at_snap);
    assert_eq!(sim.wind, Vec2::new(1.25, -0.25));
    assert_eq!(sim.world.solids.len(), solid_count_at_snap);
    assert_eq!(sim.world.solids.get(solid).unwrap().pos, solid_pos_at_snap);
    assert_ne!(sim.world.tilemaps[map].cell(0, 5, 2), 0);
    assert!(sim.world.solid_point(Vec2::new(10.0, 24.0)), "carved bridge stem restored");
}

#[test]
fn sim_state_restore_fails_atomically_when_world_cannot_be_rewound() {
    let mut sim = SimState::new(60, 9, 16);
    sim.world.keep_edits(4);
    sim.world.create_terrain(32, 32, Vec2::ZERO, 10).generate_materials(|x, y| (y >= 16 && x < 32).then_some(([100, 100, 100, 255], Material::Rock)));
    sim.time.tick = 10;
    sim.wind = Vec2::new(0.5, 0.0);
    let snap = sim.snapshot();

    // Carve far more than 4 pixels so the edit log overflows.
    sim.time.tick = 20;
    sim.wind = Vec2::new(2.0, 0.0);
    sim.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(16.0, 24.0), 8.0, |_| {});
    let hash_after_overflow = sim.state_hash();

    assert!(!sim.can_restore(&snap));
    assert!(sim.restore(&snap).is_err());
    // Atomic failure: live state must be completely untouched.
    assert_eq!(sim.time.tick, 20);
    assert_eq!(sim.wind, Vec2::new(2.0, 0.0));
    assert_eq!(sim.state_hash(), hash_after_overflow);
}

#[test]
fn sim_state_save_restore_and_clone_from_allocate_nothing_once_warm() {
    use voidlith::world::tilemap::{LayerDesc, encode_cell};

    let mut sim = SimState::new(60, 19, 64);
    sim.world.keep_edits(16_384);
    sim.wind = Vec2::new(0.5, 0.0);
    let terrain = sim.world.create_terrain(64, 64, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| (y >= 48 || (x == 20 && y == 20)).then_some(([90, 80, 70, 255], Material::Rock)));
    terrain.set_fragments(Some(FragmentSettings::default()));
    let mut cells = vec![0u32; 8 * 8];
    cells[1] = encode_cell(Some(Sprite::WHITE), 0, true);
    let map = sim.world.add_tilemap(Vec2::ZERO, (8, 8), (8, 8), vec![LayerDesc { name: "g".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    let solid = sim.world.solids.add_box(IVec2::new(8, 8), UVec2::new(8, 8)).unwrap();

    sim.weather.set_climate(Climate::stormy());
    let mut actors = Vec::new();
    for i in 0..16 {
        actors.push(sim.actors.spawn(Actor::at(Vec2::new(i as f32 * 4.0, 10.0))).unwrap());
    }
    let mut lights = Vec::new();
    for i in 0..16 {
        lights.push(sim.lights.place(Light::point(Vec2::new(i as f32 * 5.0, 0.0), 24.0)).unwrap());
    }
    sim.fx.shockwave(Vec2::ZERO, 16.0, 2.0, 30);
    sim.time.bubble(1, BubbleShape::circle(Vec2::ZERO, 10.0), 0.5);

    // Warm up two snapshots and a rewind ring (with active fields, tile edits, solids, waves, and restore).
    sim.world.terrain.as_mut().unwrap().fields.set(Field::Heat, 10, 50, 50);
    sim.world.wave(Vec2::new(16.0, 48.0), 2.0, 24.0);
    let mut slot = sim.snapshot();
    let mut copy = sim.snapshot();
    let mut ring: Rewind<SimSnapshot> = Rewind::new(8);
    for tick in 0..16u64 {
        sim.time.tick = tick;
        sim.weather.step(60);
        sim.world.solids.set_velocity(solid, Vec2::new(if tick % 2 == 0 { 1.0 } else { -1.0 }, 0.0));
        sim.world.step_solids(&mut sim.actors);
        sim.world.tilemaps[map].set_cell(0, 1, 0, encode_cell(Some(Sprite::WHITE), 0, tick % 2 == 0));
        sim.save(&mut slot);
        copy.clone_from(&slot);
        ring.record_with(tick, || sim.snapshot(), |s| sim.save(s));
    }
    sim.restore(&copy).unwrap();

    let before = ALLOCATIONS.with(|c| c.get());
    for round in 16..116u64 {
        sim.time.tick = round;
        sim.wind.x = (round % 5) as f32 * 0.25;
        sim.weather.step(60);
        sim.actors.get_mut(actors[(round % 16) as usize]).unwrap().pos.x += 1.0;
        sim.lights.move_to(lights[(round % 16) as usize], Vec2::splat(round as f32));
        sim.world.solids.set_velocity(solid, Vec2::new(if round % 2 == 0 { 1.0 } else { -1.0 }, 0.0));
        sim.world.step_solids(&mut sim.actors);
        sim.world.waves.tick(sim.time.bubbles());
        sim.world.wave(Vec2::new((round % 64) as f32, 48.0), 1.5, 20.0);
        sim.world.tilemaps[map].set_cell(0, 1, 0, encode_cell(Some(Sprite::WHITE), 0, round % 2 == 0));
        assert!(sim.can_restore(&copy));
        sim.save(&mut slot);
        copy.clone_from(&slot);
        ring.record_with(round, || sim.snapshot(), |s| sim.save(s));
        if round % 7 == 0 {
            sim.restore(&copy).unwrap();
        }
        let _ = sim.state_hash();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "SimState save/restore/clone_from allocated {} times", after - before);
}

#[test]
fn sim_state_leave_level_cleans_level_owned_subsystems_and_keeps_game_state_without_gpu() {
    use voidlith::sim::fx::{ScriptPrim, ScriptPrimKind};
    use voidlith::sim::transition::Transition;
    use voidlith::world::tilemap::{LayerDesc, encode_cell};

    let mut sim = SimState::new(60, 77, 64);
    sim.time.tick = 123;
    sim.time.bubble(1, BubbleShape::circle(Vec2::new(4.0, 4.0), 8.0), 0.5);
    sim.weather.set_climate(Climate::stormy());
    sim.weather.force(WeatherState::Storm, 10);
    sim.weather.step(60);
    sim.wind = Vec2::new(1.5, -0.5);

    // Populate every level-owned CPU subsystem:
    // 1. Tilemaps (two maps, so we verify unloaded indices and slot preservation).
    let mut cells = vec![0u32; 4 * 4];
    cells[0] = encode_cell(Some(Sprite::WHITE), 0, true);
    let map0 = sim.world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "g0".into(), layer: 10, cells: cells.clone(), ..Default::default() }], Vec::new());
    let map1 = sim.world.add_tilemap(Vec2::new(32.0, 0.0), (4, 4), (8, 8), vec![LayerDesc { name: "g1".into(), layer: 10, cells, ..Default::default() }], Vec::new());
    // 2. Terrain.
    sim.world.create_terrain(32, 32, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 24).then_some(([90, 90, 90, 255], Material::Rock)));
    // 3. Moving Solids and Wave Field.
    let solid = sim.world.solids.add_box(IVec2::new(8, 8), UVec2::new(8, 8)).unwrap();
    sim.world.wave(Vec2::new(16.0, 24.0), 2.0, 20.0);
    // 4. Actors: one regular, one `survives_level`, plus a pending broadcast.
    let regular = sim.actors.spawn(Actor::at(Vec2::new(10.0, 10.0))).unwrap();
    let hero = sim.actors.spawn(Actor { survives_level: true, ..Actor::at(Vec2::new(20.0, 10.0)) }).unwrap();
    let alarm = sim.actors.hook("alarm");
    sim.actors.broadcast(alarm, &[]);
    assert!(!sim.actors.broadcasts().is_empty());
    // 5. Placed lights.
    let torch = sim.lights.place(Light::point(Vec2::new(12.0, 12.0), 24.0)).unwrap();
    // 6. Timed effects + script-queued primitives + a running screen transition.
    sim.fx.shockwave(Vec2::new(8.0, 8.0), 16.0, 2.0, 15);
    sim.fx.flash(Vec2::new(8.0, 8.0), 20.0, Color::WHITE, 1.5, 10);
    sim.fx.push_prim(ScriptPrim {
        kind: ScriptPrimKind::Line,
        a: Vec2::ZERO,
        b: Vec2::new(4.0, 4.0),
        width: 1.0,
        color: Color::WHITE,
        layer: 10,
        emissive: 0.0,
        gloss: 0.0,
        opacity: 1.0,
        unlit: false,
        casts_shadow: false,
        age: 0,
        duration: 5,
    });
    sim.fx.transition(Transition::fade(10));

    let weather_before = sim.weather.readings();
    let unloaded = sim.leave_level();

    // Unloaded tilemaps returned in ascending index order; slots kept as unloaded.
    let unloaded_indices: Vec<usize> = unloaded.iter().map(|(i, _)| *i).collect();
    assert_eq!(unloaded_indices, vec![map0, map1]);
    assert!(!sim.world.tilemaps[map0].is_loaded());
    assert!(!sim.world.tilemaps[map1].is_loaded());
    assert!(sim.world.level().is_none());
    assert!(sim.world.terrain.is_none());
    assert!(sim.world.solids.is_empty());
    assert!(sim.world.solids.get(solid).is_none());
    assert!(sim.world.waves.is_empty());

    // Non-surviving actors & pending broadcasts cleared; `survives_level` actor survives.
    assert!(!sim.actors.alive(regular));
    assert!(sim.actors.alive(hero));
    assert_eq!(sim.actors.len(), 1);
    assert!(sim.actors.broadcasts().is_empty());

    // Placed lights cleared.
    assert!(sim.lights.get(torch).is_none());

    // Timed effects & script prims cleared, while the screen transition keeps running.
    assert_eq!(sim.fx.active(), 0);
    assert_eq!(sim.fx.active_prims(), 0);
    assert!(sim.fx.transition_running());

    // Game-owned state untouched.
    assert_eq!(sim.time.tick, 123);
    assert_eq!(sim.time.rate_at(Vec2::new(4.0, 4.0)), 0.5);
    assert_eq!(sim.weather.readings(), weather_before);
    assert_eq!(sim.wind, Vec2::new(1.5, -0.5));
}

#[test]
fn world_ctx_with_no_gfx_runs_gameplay_ops_and_derefs_to_sim_state_without_gpu() {
    use voidlith::assets::Assets;
    use voidlith::audio::Audio;
    use voidlith::engine::tuning::Tuning;
    use voidlith::engine::world_ctx::WorldCtx;

    let mut sim = SimState::new(60, 55, 64);
    sim.world.create_terrain(40, 40, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 10).then_some(([120, 110, 100, 255], Material::Rock)));
    let assets = Assets::default();
    let mut input = Input::default();
    let mut audio = Audio::silent();
    let mut tuning = Tuning::default();

    let mut wctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };

    // Deref / DerefMut reach SimState directly.
    let lamp = wctx.lights.place(Light { color: Color::linear(1.0, 0.5, 0.25), intensity: 2.0, ..Light::point(Vec2::new(16.0, 16.0), 32.0) }).unwrap();
    assert!(wctx.lights.get(lamp).is_some());

    // `light_at` works with `gfx: None` using default Settings.
    let lit = wctx.light_at(Vec2::new(16.0, 16.0));
    assert!(lit.r > 1.0 && lit.r > lit.b, "expected warm lamp light at lamp pos, got {lit:?}");

    // `noise` records into `actors.noises`.
    assert!(wctx.noise(Vec2::new(20.0, 20.0), 18.0));
    assert_eq!(wctx.actors.noises.waiting().len(), 1);

    // `impact` runs shockwave/flash/shake/hitstop on CPU and returns 0 shattered pieces without a Renderer.
    let before_hit = wctx.sim.snapshot();
    let pieces = wctx.impact(Impact { pos: Vec2::new(16.0, 16.0), radius: 12.0, strength: 3.0, color: Color::WHITE, intensity: 1.5, ticks: 10, shake: 2.0, hitstop: 3, shatter: None });
    assert_eq!(pieces, 0);
    assert_eq!(wctx.fx.active(), 3);
    let hash_with_hitstop = wctx.sim.state_hash();
    wctx.sim.restore(&before_hit).unwrap();
    let _ = wctx.impact(Impact { pos: Vec2::new(16.0, 16.0), radius: 12.0, strength: 3.0, color: Color::WHITE, intensity: 1.5, ticks: 10, shake: 2.0, hitstop: 0, shatter: None });
    assert_ne!(wctx.sim.state_hash(), hash_with_hitstop, "hitstop should mutate Time state");

    // `carve` removes terrain pixels and advances RNG identically even with `gfx: None`.
    let rng_before_carve = wctx.rng.state();
    let removed = wctx.carve(Vec2::new(20.0, 20.0), 4.0, Some(0));
    assert!(removed > 0);
    assert_ne!(wctx.rng.state(), rng_before_carve);
    assert!(!wctx.world.solid_point(Vec2::new(20.0, 20.0)));

    // `burst` advances RNG identically without a Renderer.
    let rng_before_burst = wctx.rng.state();
    wctx.burst(Vec2::new(10.0, 10.0), 12, 2.0, [255, 200, 100], 0, 20.0);
    assert_ne!(wctx.rng.state(), rng_before_burst);
}
