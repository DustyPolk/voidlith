#![cfg(all(feature = "save", feature = "rewind", feature = "sim-world", feature = "sim-actors", feature = "sim-weather", feature = "tiled"))]

use glam::{IVec2, UVec2, Vec2};
use voidlith_sim::actors::{Actor, ActorId};
use voidlith_sim::assets::{Anim, SheetId};
use voidlith_sim::bubbles::BubbleShape;
use voidlith_sim::color::Color;
use voidlith_sim::level::stream::{Rect, STREAM_MARGIN, Stream, StreamMap};
use voidlith_sim::level::{LevelMapSave, LevelSave, MapSolid, MapSpawn, MountedMap, StreamSave};
use voidlith_sim::sim::{SimState, StateHash};
use voidlith_sim::solids::SolidId;
use voidlith_sim::step_sim::{forward_tick, step_sim};
use voidlith_sim::types::{Light, Sprite};
use voidlith_sim::view::View;
use voidlith_sim::weather::{Climate, WeatherState};
use voidlith_sim::world::fields::Field;
use voidlith_sim::world::materials::Material;
use voidlith_sim::world::terrain::FragmentSettings;
use voidlith_sim::world::thrown::{MAX_BLASTS, WaitingBlastSave};
use voidlith_sim::world::tilemap::{LayerDesc, Tilemap, encode_cell};
use voidlith_sim::world::walk::WalkKind;
use voidlith_sim::world::{World, WorldStateSave, WorldSnapshot};
use std::path::PathBuf;

fn world_hash(world: &World) -> u64 {
    let mut h = StateHash::new();
    world.hash_into(&mut h);
    h.finish()
}

fn make_stream(focus: Vec2) -> Stream {
    let maps = vec![
        StreamMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            rect: Rect { min: Vec2::ZERO, max: Vec2::new(32.0, 32.0) },
        },
        StreamMap {
            path: PathBuf::from("rooms/b.tmj"),
            origin: Vec2::new(32.0, 0.0),
            rect: Rect { min: Vec2::new(32.0, 0.0), max: Vec2::new(64.0, 32.0) },
        },
    ];
    Stream::new(maps, Vec::new(), focus, STREAM_MARGIN)
}

#[test]
fn world_save_two_phase_validation_and_restore_round_trips_and_hashes_identically() {
    let mut src = World::in_view(View::Side);
    src.enable_sky_line();
    src.enable_walk_map(&[WalkKind::new(8.0, 8.0)]);

    let terrain = src.create_terrain(48, 32, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| match (x, y) {
        (_, 24..) => Some(([90, 80, 70, 255], Material::Rock)),
        (18..22, 8..12) => Some(([210, 185, 110, 255], Material::Sand)),
        _ => None,
    });
    terrain.set_fragments(Some(FragmentSettings::default()));
    terrain.fields.set(Field::Heat, 20, 10, 88);

    let mut cells = vec![0u32; 4 * 4];
    cells[5] = encode_cell(Some(Sprite::WHITE), 0, true);
    let slot0 = src.begin_level(
        PathBuf::from("rooms/world.world"),
        "west".into(),
        Some(make_stream(Vec2::new(12.0, 16.0))),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: Tilemap::new(
                Vec2::ZERO,
                (4, 4),
                (8, 8),
                vec![LayerDesc { name: "walls".into(), layer: 12, cells: cells.clone(), ..Default::default() }],
                Vec::new(),
            ),
        }],
    )[0];
    src.set_tile_clock(400);

    let solid_id = src.solids.add_box(IVec2::new(28, 12), UVec2::new(6, 6)).unwrap();
    src.solids.set_velocity(solid_id, Vec2::new(0.5, 0.0));
    src.wave(Vec2::new(16.0, 24.0), 2.5, 28.0);
    src.update_sky_line();

    assert!(src.set_level_map_spawns(
        slot0,
        vec![MapSpawn { object: 7, actor: ActorId::from_parts(0, 1) }],
        vec![MapSolid { object: 9, solid: solid_id }],
    ));

    let expected_hash = world_hash(&src);
    let expected_sky = src.sky_y(20.0);
    let save: WorldStateSave = src.to_save();
    assert!(save.approx_bytes() > std::mem::size_of::<WorldStateSave>());
    assert_eq!(
        save.level,
        Some(LevelSave {
            path: "rooms/world.world".into(),
            entry: "west".into(),
            stream: Some(StreamSave { focus: [12.0, 16.0], current: Some(0) }),
            maps: vec![LevelMapSave {
                slot: slot0,
                spawned: vec![(7, [0, 1])],
                solids: vec![(9, [solid_id.index() as u32, solid_id.generation()])],
            }],
        })
    );

    // Phase 1 passes before the level/tilemaps are mounted; phase 2 fails atomically.
    let mut dst = World::in_view(View::Side);
    dst.enable_sky_line();
    dst.enable_walk_map(&[WalkKind::new(8.0, 8.0)]);
    let empty_hash = world_hash(&dst);
    dst.check_save_core(&save).expect("core save validation must pass before tilemaps are mounted");
    assert!(dst.check_tilemaps(&save).is_err(), "tilemap validation must fail before tilemaps are mounted");
    assert!(dst.load_save(&save, 400).is_err(), "full load must fail when tilemaps are missing");
    assert_eq!(world_hash(&dst), empty_hash, "failed load must not mutate destination world");

    // Mount the streamed level skeleton with different focus, spawns, and tile cells.
    dst.begin_level(
        PathBuf::from("rooms/world.world"),
        "west".into(),
        Some(make_stream(Vec2::new(48.0, 16.0))),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: Tilemap::new(
                Vec2::ZERO,
                (4, 4),
                (8, 8),
                vec![LayerDesc { name: "walls".into(), layer: 12, cells: vec![0u32; 16], ..Default::default() }],
                Vec::new(),
            ),
        }],
    );
    dst.set_tile_clock(50);
    dst.update_sky_line();

    let pre_load_snap = dst.snapshot();
    let before_invalid = world_hash(&dst);
    let epoch_before = dst.epoch();

    // Invalid core mutations are rejected atomically without mutating dst.
    let mut wrong_view = save.clone();
    wrong_view.view = View::TopDown;
    assert!(dst.check_save_core(&wrong_view).is_err());
    assert!(dst.load_save(&wrong_view, 400).is_err());
    assert_eq!(world_hash(&dst), before_invalid);

    let mut bad_focus = save.clone();
    bad_focus.level.as_mut().unwrap().stream.as_mut().unwrap().focus = [f32::NAN, 0.0];
    assert!(dst.check_save_core(&bad_focus).is_err());
    assert!(dst.load_save(&bad_focus, 400).is_err());
    assert_eq!(world_hash(&dst), before_invalid);

    let mut bad_waves = save.clone();
    bad_waves.waves.impulses[0].radius = -2.0;
    assert!(dst.check_save_core(&bad_waves).is_err());
    assert!(dst.load_save(&bad_waves, 400).is_err());
    assert_eq!(world_hash(&dst), before_invalid);

    // Valid save passes both phases and restores everything, including spatial caches and level metadata.
    dst.check_save_core(&save).unwrap();
    dst.check_tilemaps(&save).unwrap();
    dst.load_save(&save, 400).unwrap();

    assert_eq!(world_hash(&dst), expected_hash);
    assert_eq!(dst.tile_clock(), Some(400));
    assert_eq!(dst.sky_y(20.0), expected_sky);
    assert_ne!(dst.epoch(), epoch_before, "load_save must bump world epoch");
    assert!(dst.walk_map().is_some());
    assert_eq!(dst.level_stream().unwrap().focus(), Vec2::new(12.0, 16.0));
    assert_eq!(dst.level_stream().unwrap().current().map(|c| c.slot()), Some(0));
    let restored_map = &dst.level().unwrap().maps[0];
    assert_eq!(restored_map.spawned, vec![MapSpawn { object: 7, actor: ActorId::from_parts(0, 1) }]);
    assert_eq!(restored_map.solids, vec![MapSolid { object: 9, solid: SolidId::from_parts(solid_id.index(), solid_id.generation()) }]);
    assert!(dst.restore_blocker(&pre_load_snap).is_some(), "cannot rewind a snapshot taken before load_save");

    // Subsequent deterministic simulation ticks stay bit-identical.
    let mut actors_src = voidlith_sim::actors::Actors::new(4);
    let mut actors_dst = voidlith_sim::actors::Actors::new(4);
    let bubbles = voidlith_sim::bubbles::Bubbles::default();
    for tick in 0..10u64 {
        src.simulate_materials(tick, 0.5, &bubbles);
        src.step_solids(&mut actors_src);
        src.waves.tick(&bubbles);

        dst.simulate_materials(tick, 0.5, &bubbles);
        dst.step_solids(&mut actors_dst);
        dst.waves.tick(&bubbles);

        assert_eq!(world_hash(&dst), world_hash(&src), "diverged at tick {tick}");
    }
}

#[test]
fn world_snapshot_save_restore_and_rewind_barriers_are_atomic_and_cache_safe() {
    let mut world = World::in_view(View::Side);
    world.keep_edits(4096);
    world.enable_sky_line();
    world.create_terrain(32, 32, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 16).then_some(([100, 100, 100, 255], Material::Rock)));
    let mut cells = vec![0u32; 4 * 4];
    cells[1] = encode_cell(Some(Sprite::WHITE), 0, true);
    let map = world.begin_level(
        PathBuf::from("rooms/world.world"),
        "west".into(),
        Some(make_stream(Vec2::new(10.0, 10.0))),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: Tilemap::new(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "g".into(), layer: 12, cells, ..Default::default() }], Vec::new()),
        }],
    )[0];
    world.set_tile_clock(120);
    world.update_sky_line();

    let solid = world.solids.add_box(IVec2::new(8, 4), UVec2::new(4, 4)).unwrap();
    world.wave(Vec2::new(10.0, 16.0), 1.5, 16.0);

    let mut snap: WorldSnapshot = world.snapshot();
    world.save_snapshot(&mut snap);
    let expected_hash = world_hash(&world);
    let expected_sky = world.sky_y(16.0);

    // Mutate world state and advance tile clock.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(16.0, 18.0), 5.0, |_| {});
    world.tilemaps[map].set_cell(0, 1, 0, 0);
    world.solids.set_velocity(solid, Vec2::new(2.0, 0.0));
    let mut actors = voidlith_sim::actors::Actors::new(0);
    world.step_solids(&mut actors);
    world.waves.clear();
    world.set_level_focus(Vec2::new(48.0, 10.0));
    world.set_tile_clock(999);
    world.update_sky_line();
    assert_ne!(world_hash(&world), expected_hash);

    let epoch_before = world.epoch();
    assert_eq!(world.restore_blocker(&snap), None);
    world.restore_snapshot(&snap, 120).unwrap();
    assert_eq!(world_hash(&world), expected_hash);
    assert_eq!(world.sky_y(16.0), expected_sky);
    assert_eq!(world.tile_clock(), Some(120));
    assert_eq!(world.level_stream().unwrap().focus(), Vec2::new(10.0, 10.0));
    assert_ne!(world.epoch(), epoch_before, "restore_snapshot must bump world epoch");

    // Rewind barrier: leaving/entering a level blocks restore atomically without mutating world.
    let _ = world.leave_level();
    world.set_tile_clock(777);
    let blocked_hash = world_hash(&world);
    assert!(world.restore_blocker(&snap).is_some());
    assert!(world.restore_snapshot(&snap, 120).is_err());
    assert_eq!(world_hash(&world), blocked_hash);
}

#[test]
fn sim_state_two_phase_save_validation_and_level_restore_round_trip() {
    let hero_sheet = SheetId(0);
    let sheet_name = |sid: SheetId| (sid == hero_sheet).then_some("hero");
    let find_sheet = |name: &str| (name == "hero").then_some(hero_sheet);

    let mut src = SimState::new(60, 42, 32);
    src.time.tick = 90;
    src.time.set_scale(0.5);
    src.time.bubble(1, BubbleShape::circle(Vec2::new(8.0, 12.0), 16.0), 0.25);
    let _ = src.rng.next_u32();
    src.weather.set_climate(Climate::stormy());
    src.weather.force(WeatherState::Storm, 10);
    src.weather.step(60);
    src.wind = Vec2::new(1.75, -0.5);

    let mut hero = Actor::at(Vec2::new(14.0, 22.0));
    hero.sheet = Some(hero_sheet);
    hero.anim = Anim::range(0, 3);
    let hero_id = src.actors.spawn(hero).unwrap();
    src.lights.place(Light::point(Vec2::new(10.0, 10.0), 28.0)).unwrap();
    src.fx.flash(Vec2::ZERO, 20.0, Color::WHITE, 1.5, 8);

    let mut cells = vec![0u32; 4 * 4];
    cells[5] = encode_cell(Some(Sprite::WHITE), 0, true);
    let slot0 = src.world.begin_level(
        PathBuf::from("rooms/world.world"),
        "west".into(),
        Some(make_stream(Vec2::new(16.0, 16.0))),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: Tilemap::new(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "walls".into(), layer: 12, cells, ..Default::default() }], Vec::new()),
        }],
    )[0];
    let solid_id = src.world.solids.add_box(IVec2::new(12, 12), UVec2::new(6, 6)).unwrap();
    assert!(src.world.set_level_map_spawns(
        slot0,
        vec![MapSpawn { object: 3, actor: hero_id }],
        vec![MapSolid { object: 4, solid: solid_id }],
    ));

    let expected_hash = src.state_hash();
    let save = src.to_save(sheet_name).unwrap();

    // Before level/tilemap is mounted on dst: core passes, tilemaps fail, load fails atomically.
    let mut dst = SimState::new(60, 999, 32);
    dst.wind = Vec2::new(-3.0, 2.0);
    let before = dst.state_hash();
    dst.check_save_core(&save, find_sheet).expect("core validation passes before mounting level");
    assert!(dst.check_tilemaps(&save).is_err(), "tilemap validation fails before mounting level");
    assert!(dst.load_save(&save, find_sheet).is_err());
    assert_eq!(dst.state_hash(), before);

    // Mount matching tilemap + streamed level skeleton with diverged focus/spawns.
    dst.world.begin_level(
        PathBuf::from("rooms/world.world"),
        "west".into(),
        Some(make_stream(Vec2::new(50.0, 16.0))),
        None,
        &[],
        vec![MountedMap {
            path: PathBuf::from("rooms/a.tmj"),
            origin: Vec2::ZERO,
            slot: Some(0),
            tilemap: Tilemap::new(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "walls".into(), layer: 12, cells: vec![0u32; 16], ..Default::default() }], Vec::new()),
        }],
    );

    // Two-phase check + load restores every subsystem including streamed level focus and spawns.
    dst.check_save_core(&save, find_sheet).unwrap();
    dst.check_tilemaps(&save).unwrap();
    dst.load_save(&save, find_sheet).unwrap();
    assert_eq!(dst.state_hash(), expected_hash);
    assert_eq!(dst.wind, Vec2::new(1.75, -0.5));
    assert_eq!(dst.world.level_stream().unwrap().focus(), Vec2::new(16.0, 16.0));
    assert_eq!(dst.world.level().unwrap().maps[0].spawned, vec![MapSpawn { object: 3, actor: hero_id }]);
    assert_eq!(dst.world.level().unwrap().maps[0].solids, vec![MapSolid { object: 4, solid: solid_id }]);
}

#[test]
fn between_tick_terrain_explode_persists_across_sim_snapshot_and_world_save() {
    const VIEW: Vec2 = Vec2::new(96.0, 64.0);
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const SAND: [u8; 4] = [210, 185, 110, 255];
    const WATER: [u8; 4] = [40, 110, 220, 255];
    const POWDER: [u8; 4] = [60, 58, 64, 255];

    let build_scene = || {
        let mut sim = SimState::new(60, 77, 16);
        sim.world.keep_edits(65_536);
        let terrain = sim.world.create_terrain(96, 64, Vec2::ZERO, 10);
        terrain.generate_materials(|x, y| match (x, y) {
            (_, 54..) | (0..4, 34..) | (92.., 34..) => Some((ROCK, Material::Rock)),
            (4..48, 42..54) => Some((WATER, Material::Water)),
            (52..72, 42..54) => Some((SAND, Material::Sand)),
            (76..84, 48..54) => Some((POWDER, Material::Powder)),
            _ => None,
        });
        sim
    };

    let step = |sim: &mut SimState| {
        forward_tick(sim, |s, _| step_sim(s, VIEW, &mut ()));
    };
    let fluid_blasts = |sim: &SimState| -> Vec<(Vec2, f32)> {
        sim.world.terrain.as_ref().unwrap().fluid_blasts().map(|b| (b.pos, b.radius)).collect()
    };

    let mut reference = build_scene();
    for _ in 0..8 {
        step(&mut reference);
    }
    let hash_before_blast = reference.state_hash();

    // Between ticks: fire an air-only blast above the water pool (moves zero pixels, waits to emit
    // a Wave Impulse on the next tick) and a blast into the sand bank (carves, throws, and waits).
    let air_blast = (Vec2::new(24.0, 36.0), 6.0);
    let sand_blast = (Vec2::new(62.0, 46.0), 5.0);
    {
        let terrain = reference.world.terrain.as_mut().unwrap();
        assert_eq!(terrain.explode(air_blast.0, air_blast.1, 0, |_| {}), 0);
    }
    assert_ne!(reference.state_hash(), hash_before_blast, "even a pixel-free waiting blast must enter state_hash");
    {
        let terrain = reference.world.terrain.as_mut().unwrap();
        assert!(terrain.explode(sand_blast.0, sand_blast.1, 80, |_| {}) > 0);
    }

    let hash_at_capture = reference.state_hash();
    let expected_blasts = fluid_blasts(&reference);
    assert_eq!(expected_blasts, vec![air_blast, sand_blast]);

    // Capture both an in-session Snapshot and a persistent pure-CPU World Save (SimSave).
    let snap = reference.snapshot();
    let save = reference.to_save(|_| None).expect("pure-CPU SimState::to_save must succeed");
    assert_eq!(
        save.world.terrain.as_ref().unwrap().meta.waiting_blasts,
        vec![
            WaitingBlastSave { pos: air_blast.0.into(), radius: air_blast.1 },
            WaitingBlastSave { pos: sand_blast.0.into(), radius: sand_blast.1 },
        ]
    );

    // Step a second copy that also detonates powder after the snapshot, so we verify rewind clears
    // stale post-snapshot powder blasts instead of leaking them into terrain.blasts()/fluid_blasts().
    let mut rewound = build_scene();
    for _ in 0..8 {
        step(&mut rewound);
    }
    rewound.world.terrain.as_mut().unwrap().explode(air_blast.0, air_blast.1, 0, |_| {});
    rewound.world.terrain.as_mut().unwrap().explode(sand_blast.0, sand_blast.1, 80, |_| {});
    let rewind_snap = rewound.snapshot();
    assert_eq!(rewound.state_hash(), hash_at_capture);
    step(&mut rewound);
    assert!(rewound.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(80.0, 51.0), 4.0) > 0);
    step(&mut rewound);
    assert!(!rewound.world.terrain.as_ref().unwrap().blasts().is_empty(), "powder should have detonated after snapshot");

    // Advance the uninterrupted reference run and record its state_hash and wave count per tick.
    let mut expected_hashes = Vec::new();
    for tick in 0..24 {
        step(&mut reference);
        if tick == 0 {
            assert!(!reference.world.waves.is_empty(), "pending between-tick blast must emit a Wave Impulse on the next tick");
        }
        expected_hashes.push(reference.state_hash());
    }
    let expected_end_waves = reference.world.waves;

    // 1. Restore Snapshot onto the stepped state with a future powder blast.
    rewound.restore(&rewind_snap).expect("SimState::restore must succeed");
    assert_eq!(rewound.state_hash(), hash_at_capture);
    assert!(rewound.world.terrain.as_ref().unwrap().blasts().is_empty(), "restore must clear post-snapshot powder blasts");
    assert_eq!(fluid_blasts(&rewound), expected_blasts);
    for (tick, &expected) in expected_hashes.iter().enumerate() {
        step(&mut rewound);
        assert_eq!(rewound.state_hash(), expected, "Snapshot restore diverged at tick {tick}");
    }
    assert_eq!(rewound.world.waves, expected_end_waves);

    // Also verify restoring snap taken directly from reference matches identically.
    reference.restore(&snap).expect("reference restore to snap must succeed");
    assert_eq!(reference.state_hash(), hash_at_capture);
    assert_eq!(fluid_blasts(&reference), expected_blasts);
    for (tick, &expected) in expected_hashes.iter().enumerate() {
        step(&mut reference);
        assert_eq!(reference.state_hash(), expected, "reference Snapshot replay diverged at tick {tick}");
    }

    // 2. Restore World Save (SimSave) into a fresh SimState; also check atomic rejection of invalid blasts.
    let mut loaded = SimState::new(60, 999, 16);
    let fresh_hash = loaded.state_hash();

    let mut too_many = save.clone();
    too_many.world.terrain.as_mut().unwrap().meta.waiting_blasts = vec![WaitingBlastSave { pos: [10.0, 10.0], radius: 4.0 }; MAX_BLASTS + 1];
    assert!(loaded.load_save(&too_many, |_| None).is_err());
    assert_eq!(loaded.state_hash(), fresh_hash);

    let mut non_finite = save.clone();
    non_finite.world.terrain.as_mut().unwrap().meta.waiting_blasts.push(WaitingBlastSave { pos: [f32::NAN, 10.0], radius: 4.0 });
    assert!(loaded.load_save(&non_finite, |_| None).is_err());
    assert_eq!(loaded.state_hash(), fresh_hash);

    loaded.load_save(&save, |_| None).expect("SimState::load_save must succeed");
    assert_eq!(loaded.state_hash(), hash_at_capture);
    assert!(loaded.world.terrain.as_ref().unwrap().blasts().is_empty());
    assert_eq!(fluid_blasts(&loaded), expected_blasts);
    for (tick, &expected) in expected_hashes.iter().enumerate() {
        step(&mut loaded);
        assert_eq!(loaded.state_hash(), expected, "World Save restore diverged at tick {tick}");
    }
    assert_eq!(loaded.world.waves, expected_end_waves);

    // 3. Regenerating terrain clears any queued between-tick or powder blasts.
    let terrain = loaded.world.terrain.as_mut().unwrap();
    terrain.explode(air_blast.0, air_blast.1, 0, |_| {});
    assert!(!terrain.fluid_blasts().next().is_none());
    terrain.generate_materials(|_, y| (y >= 54).then_some((ROCK, Material::Rock)));
    assert!(terrain.blasts().is_empty(), "generate_materials must clear powder blasts");
    assert_eq!(terrain.fluid_blasts().count(), 0, "generate_materials must clear waiting fluid blasts");
}
