//! Pure-CPU integration tests for `World` (no GPU, no `Headless`).

use voidlith::world::tilemap::{LayerDesc, MapObject, Prop, encode_cell};
use voidlith::prelude::*;
use voidlith::audio::{Audio, WeatherSounds};
use voidlith::sim::actors::{Actors, Sensed};
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::fx::FxPool;
use voidlith::sim::lights::{LightSources, Lights};
use voidlith::sim::noise::DEFAULT_HEARING;
use voidlith::sim::weather::{Readings, WeatherSim};
use voidlith::world::sky::Eave;
use voidlith::world::walk::WalkKind;
use voidlith::world::weather_look::{WeatherLook, effective_sky};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 1];

#[test]
fn world_owns_terrain_and_tilemaps_and_answers_spatial_queries_without_gpu() {
    let mut world = World::new();
    assert!(world.terrain.is_none());
    assert!(world.tilemaps.is_empty());
    assert!(!world.solid_point(Vec2::new(10.0, 10.0)));
    assert!(!world.solid_box(Vec2::ZERO, Vec2::splat(16.0)));
    assert_eq!(world.solid_between(Vec2::ZERO, Vec2::new(40.0, 0.0)), 0.0);
    assert!(world.clear_between(Vec2::ZERO, Vec2::new(40.0, 0.0)));
    assert_eq!(world.solid_ahead(Vec2::ZERO, Vec2::X, 40.0), None);

    // Enable undo tracking before creating terrain and tilemaps: keep_edits propagates.
    world.keep_edits(4096);

    // Terrain: a 10px-thick vertical rock wall at x = 20..30, y = 0..64, plus water at x = 40..50.
    world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|x, _y| match x {
        20..30 => Some((ROCK, Material::Rock)),
        40..50 => Some((WATER, Material::Water)),
        _ => None,
    });

    assert!(world.solid_point(Vec2::new(25.0, 32.0)));
    assert!(!world.solid_point(Vec2::new(10.0, 32.0)));
    assert!(!world.solid_point(Vec2::new(45.0, 32.0)), "liquids are not solid");
    assert!(world.solid_box(Vec2::new(18.0, 30.0), Vec2::new(22.0, 34.0)));
    assert!(!world.solid_box(Vec2::new(41.0, 30.0), Vec2::new(48.0, 34.0)));

    let thick = world.solid_between(Vec2::new(0.0, 32.0), Vec2::new(60.0, 32.0));
    assert!((thick - 10.0).abs() <= 2.0, "expected ~10px wall, got {thick}");
    assert!(!world.clear_between(Vec2::new(0.0, 32.0), Vec2::new(60.0, 32.0)));
    assert!(world.clear_between(Vec2::new(31.0, 32.0), Vec2::new(60.0, 32.0)));

    let hit = world.solid_ahead(Vec2::new(10.0, 32.0), Vec2::X, 30.0).expect("should hit wall");
    assert!((hit - 10.0).abs() <= 2.0, "expected hit ~10px ahead, got {hit}");
    assert_eq!(world.solid_ahead(Vec2::new(35.0, 32.0), Vec2::X, 20.0), None);

    // Carve a hole through the wall, verify queries reflect it, then undo back to solid.
    let mark = world.terrain.as_ref().unwrap().edit_mark();
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(25.0, 32.0), 8.0, |_| {});
    assert!(!world.solid_point(Vec2::new(25.0, 32.0)));
    assert!(world.clear_between(Vec2::new(0.0, 32.0), Vec2::new(60.0, 32.0)));
    assert!(world.terrain.as_ref().unwrap().can_undo_edits(mark));
    world.terrain.as_mut().unwrap().undo_edits(mark);
    assert!(world.solid_point(Vec2::new(25.0, 32.0)));

    // Tilemap: solid block at x = 48..56, y = 24..32 (tile (6, 3) of 8x8 tiles).
    let mut cells = vec![0u32; 8 * 8];
    cells[3 * 8 + 6] = encode_cell(Some(Sprite::WHITE), 0, true);
    let idx = world.add_tilemap(
        Vec2::ZERO,
        (8, 8),
        (8, 8),
        vec![LayerDesc { name: "walls".into(), layer: 12, cells, ..Default::default() }],
        Vec::new(),
    );
    assert_eq!(idx, 0);
    assert!(world.solid_point(Vec2::new(52.0, 28.0)));
    assert!(!world.clear_between(Vec2::new(35.0, 28.0), Vec2::new(62.0, 28.0)));

    // Replace keeps index and user-overridden visibility.
    world.tilemaps[idx].layers[0].visible = false;
    world.replace_tilemap(
        idx,
        Vec2::ZERO,
        (8, 8),
        (8, 8),
        vec![LayerDesc { name: "walls".into(), layer: 12, cells: vec![0; 64], ..Default::default() }],
        Vec::new(),
    );
    assert!(!world.tilemaps[idx].layers[0].visible, "user-toggled visibility preserved across replace");
    assert!(!world.solid_point(Vec2::new(52.0, 28.0)));

    // Unload leaves slot reusable; next add reuses index 0.
    assert!(world.unload_tilemap(idx).is_some());
    assert!(world.unload_tilemap(idx).is_none());
    assert!(!world.tilemaps[idx].is_loaded());
    let reused = world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "a".into(), layer: 12, cells: vec![0; 16], ..Default::default() }], Vec::new());
    assert_eq!(reused, 0);
}

#[test]
fn solid_between_capped_matches_below_limit_and_caps_thick_walls() {
    let mut world = World::new();
    // 6px thin wall at x = 10..16, and 40px thick wall at x = 30..70.
    world.create_terrain(96, 32, Vec2::ZERO, 10).generate_materials(|x, _| match x {
        10..16 | 30..70 => Some((ROCK, Material::Rock)),
        _ => None,
    });

    // Open air and degenerate segments.
    assert_eq!(world.solid_between_capped(Vec2::new(0.0, 16.0), Vec2::new(8.0, 16.0), 16.0), 0.0);
    assert_eq!(world.solid_between_capped(Vec2::new(5.0, 16.0), Vec2::new(5.0, 16.0), 16.0), 0.0);
    assert_eq!(world.solid_between_capped(Vec2::new(0.0, 16.0), Vec2::new(90.0, 16.0), 0.0), 0.0);
    assert_eq!(world.solid_between_capped(Vec2::new(0.0, 16.0), Vec2::new(90.0, 16.0), -5.0), 0.0);

    // Thin wall (6px) below limit (16px): matches uncapped solid_between.
    let uncapped_thin = world.solid_between(Vec2::new(2.0, 16.0), Vec2::new(24.0, 16.0));
    let capped_thin = world.solid_between_capped(Vec2::new(2.0, 16.0), Vec2::new(24.0, 16.0), 16.0);
    assert!((uncapped_thin - 6.0).abs() <= 2.0, "expected ~6px thin wall, got {uncapped_thin}");
    assert!((capped_thin - uncapped_thin).abs() < 1e-4, "capped ({capped_thin}) should match uncapped ({uncapped_thin}) below limit");

    // Thick wall (40px) above limit (16px): capped exactly at 16.0.
    let uncapped_thick = world.solid_between(Vec2::new(24.0, 16.0), Vec2::new(80.0, 16.0));
    assert!(uncapped_thick >= 38.0, "expected ~40px thick wall, got {uncapped_thick}");
    let capped_thick = world.solid_between_capped(Vec2::new(24.0, 16.0), Vec2::new(80.0, 16.0), 16.0);
    assert_eq!(capped_thick, 16.0);

    // Solid tilemap block adds to capped thickness too.
    let mut cells = vec![0u32; 12 * 4];
    cells[2 * 12 + 10] = encode_cell(Some(Sprite::WHITE), 0, true); // x = 80..88, y = 16..24
    world.add_tilemap(Vec2::ZERO, (12, 4), (8, 8), vec![LayerDesc { name: "t".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    let tile_thick = world.solid_between_capped(Vec2::new(72.0, 20.0), Vec2::new(94.0, 20.0), 16.0);
    assert!((tile_thick - 8.0).abs() <= 2.0, "expected ~8px tile wall, got {tile_thick}");
    let tile_capped = world.solid_between_capped(Vec2::new(72.0, 20.0), Vec2::new(94.0, 20.0), 4.0);
    assert_eq!(tile_capped, 4.0);
}

#[test]
fn world_glow_and_map_lights_work_without_gpu() {
    let mut world = World::new();
    // Glowing lava/emissive patch on the left (alpha = 10 => strong emissive),
    // opaque rock wall down the middle at x = 32..36.
    let glow_px = [255, 160, 40, 10];
    world.create_terrain(64, 32, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (8..16, 12..20) => Some((glow_px, Material::Rock)),
        (32..36, 0..32) => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let open = world.terrain_glow_at(Vec2::new(22.0, 16.0), 1.0, 1.0);
    let shaded = world.terrain_glow_at(Vec2::new(44.0, 16.0), 1.0, 1.0);
    assert!(open.luma() > 0.01, "open point near glowing terrain should be lit, got {open:?}");
    assert_eq!(shaded.luma(), 0.0, "point behind rock wall should receive no glow, got {shaded:?}");

    // Carving away the glowing pixels invalidates the glow cache.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(12.0, 16.0), 10.0, |_| {});
    let after_carve = world.terrain_glow_at(Vec2::new(22.0, 16.0), 1.0, 1.0);
    assert_eq!(after_carve.luma(), 0.0, "glow cache should clear after carving glowing pixels");

    // Map light objects are enumerated by each_map_light when drawn.
    let mut obj = MapObject {
        id: 1,
        name: "lantern".into(),
        class: "light".into(),
        pos: Vec2::new(16.0, 16.0),
        size: Vec2::ZERO,
        rotation: 0.0,
        tile: None,
        flip_x: false,
        flip_y: false,
        layer: 12,
        opacity: 1.0,
        tint: [1.0; 4],
        drawn: true,
        picture: None,
        points: Vec::new(),
        closed: false,
        props: vec![
            ("radius".into(), Prop::Number(48.0)),
            ("intensity".into(), Prop::Number(1.5)),
            ("color".into(), Prop::Color([255, 200, 100, 255])),
        ],
    };
    obj.drawn = true;
    let map = world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), Vec::new(), vec![obj]);
    let mut lights = Vec::new();
    world.each_map_light(|l| lights.push(l));
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].pos, Vec2::new(16.0, 16.0));
    assert_eq!(lights[0].radius, 48.0);

    world.tilemaps[map].objects[0].drawn = false;
    lights.clear();
    world.each_map_light(|l| lights.push(l));
    assert!(lights.is_empty(), "hidden map light should not be emitted");
}

#[test]
fn world_sky_line_updates_incrementally_and_tracks_eaves_and_tilemaps() {
    let mut world = World::new();
    // Floor at y = 56..64, roof at x = 30..60, y = 20..24.
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (30..60, 20..24) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    let under = Vec2::new(45.5, 40.5);
    let open = Vec2::new(10.5, 40.5);

    // Before enable_sky_line, queries scan on demand and eaves is empty.
    assert!(!world.exposed(under) && world.exposed(open));
    assert_eq!((world.sky_y(45.5), world.sky_y(10.5)), (20.0, 56.0));
    assert!(world.eaves(0.0, 96.0).is_empty());

    // Enabling scans all 96 columns and detects the two roof eaves.
    world.enable_sky_line();
    assert_eq!(world.sky_scanned(), 96);
    let eaves = world.eaves(0.0, 96.0);
    assert_eq!(eaves, &[Eave { pos: Vec2::new(30.0, 20.0), side: -1 }, Eave { pos: Vec2::new(60.0, 20.0), side: 1 }]);

    // Carving a hole in the roof and calling update_sky_line rescans only those columns.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(45.5, 22.0), 4.0, |_| {});
    world.update_sky_line();
    assert!(world.exposed(under));
    assert_eq!(world.sky_y(45.5), 56.0);
    assert!(world.sky_scanned() > 0 && world.sky_scanned() <= 10);

    // No edits -> 0 columns scanned; edit wholly below the sky line -> 0 columns scanned.
    world.update_sky_line();
    assert_eq!(world.sky_scanned(), 0);
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(45.5, 60.0), 2.0, |_| {});
    world.update_sky_line();
    assert_eq!(world.sky_scanned(), 0);

    // Adding a solid tilemap cell over `open` shelters it; unloading re-exposes it.
    let map = world.add_tilemap(Vec2::ZERO, (12, 8), (8, 8), vec![LayerDesc { name: "t".into(), layer: 12, cells: vec![0; 96], ..Default::default() }], Vec::new());
    world.update_sky_line();
    assert!(world.exposed(open));
    world.tilemaps[map].set_cell(0, 1, 1, encode_cell(Some(Sprite::WHITE), 0, true));
    world.update_sky_line();
    assert!(!world.exposed(open));
    assert_eq!(world.sky_y(10.5), 8.0);
    assert_eq!(world.sky_scanned(), 8);

    assert!(world.unload_tilemap(map).is_some());
    world.update_sky_line();
    assert!(world.exposed(open));
    assert_eq!(world.sky_y(10.5), 56.0);

    // Falling sand simulated through World::simulate_materials updates the sky line automatically.
    let sand = [210, 185, 110, 255];
    world.terrain.as_mut().unwrap().paint_material(Vec2::new(10.5, 20.5), 1.0, sand, Material::Sand);
    let bubbles = Bubbles::default();
    world.simulate_materials(0, 0.0, &bubbles);
    let initial_y = world.sky_y(10.5);
    assert!(initial_y < 30.0, "sand should start near y = 20, got {initial_y}");
    for tick in 1..40 {
        world.simulate_materials(tick, 0.0, &bubbles);
    }
    assert!(world.sky_y(10.5) > 50.0, "sand should have fallen onto the floor at y = 56, got {}", world.sky_y(10.5));
}

#[test]
fn world_walk_map_invalidation_and_pathfinding_work_without_gpu() {
    let mut world = World::new();
    assert!(world.walk_map().is_none());
    assert!(world.paths().is_none());

    world.keep_edits(4096);
    // 128x96 room with a rock wall at x = 60..68, y = 20..96 (open gap above at y = 0..20).
    world.create_terrain(128, 96, Vec2::ZERO, 10).generate_materials(|x, y| {
        ((60..68).contains(&x) && y >= 20).then_some((ROCK, Material::Rock))
    });

    let kind = WalkKind::new(4.0, 4.0);
    world.enable_walk_map(&[kind]);
    let start = Vec2::new(20.0, 72.0);
    let goal = Vec2::new(108.0, 72.0);

    // Path must detour up and over the wall at y < 20.
    let detour_cost = {
        let paths = world.paths().expect("walk map enabled");
        let path = paths.find(0, start, goal).expect("should find path over wall");
        assert!(path.complete());
        assert!(path.points().iter().any(|p| p.y < 24.0), "detour should pass over wall: {:?}", path.points());
        // Flow field also reaches start and steers upward toward the gap.
        let flow = paths.toward(0, goal).expect("flow field should exist");
        let step = flow.next(start).expect("start should be reached by flow field");
        assert!(step.y <= start.y, "flow should head up over wall, got {step:?}");
        path.cost()
    };

    // Carve a straight doorway at y = 60..80 through the wall: walk map refreshes only touched regions,
    // and both A* and the cached flow field invalidate and take the shorter direct route!
    let rebuilt_before = world.walk_map().unwrap().regions_rebuilt();
    assert_eq!(rebuilt_before, 12, "128x96 has 4x3 = 12 walk regions");
    let mark = world.terrain.as_ref().unwrap().edit_mark();
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(64.0, 70.0), 10.0, |_| {});
    let direct_cost = {
        let map = world.walk_map().expect("walk map still enabled");
        let delta = map.regions_rebuilt() - rebuilt_before;
        assert!(delta > 0 && delta < 12, "incremental rebuild: {delta} of 12 regions");
        drop(map);

        let paths = world.paths().unwrap();
        let path = paths.find(0, start, goal).expect("should find direct path");
        assert!(path.complete());
        assert!(path.cost() + 10.0 < detour_cost, "direct ({}) should be much shorter than detour ({detour_cost})", path.cost());
        let flow = paths.toward(0, goal).unwrap();
        let flow_cost = flow.cost(start).expect("flow should reach start");
        assert!(flow_cost + 10.0 < detour_cost, "flow field should invalidate and use doorway ({flow_cost} vs {detour_cost})");
        path.cost()
    };

    // Blocking the doorway with a solid tilemap forces the detour back; undoing terrain edit also blocks it.
    let mut cells = vec![0u32; 16 * 12];
    for ty in 7..=10 {
        cells[ty * 16 + 7] = encode_cell(Some(Sprite::WHITE), 0, true);
        cells[ty * 16 + 8] = encode_cell(Some(Sprite::WHITE), 0, true);
    }
    let map_idx = world.add_tilemap(Vec2::ZERO, (16, 12), (8, 8), vec![LayerDesc { name: "gate".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    {
        let paths = world.paths().unwrap();
        let blocked = paths.find(0, start, goal).expect("still reachable over top");
        assert!(blocked.cost() > direct_cost + 10.0, "tilemap gate should block doorway");
    }
    assert!(world.unload_tilemap(map_idx).is_some());
    {
        let paths = world.paths().unwrap();
        let reopened = paths.find(0, start, goal).unwrap();
        assert!((reopened.cost() - direct_cost).abs() < 1.0, "unloading gate reopens doorway");
    }

    // Undo the terrain carve: doorway closes again.
    world.terrain.as_mut().unwrap().undo_edits(mark);
    {
        let paths = world.paths().unwrap();
        let restored = paths.find(0, start, goal).unwrap();
        assert!((restored.cost() - detour_cost).abs() < 1.0, "undoing carve should restore original detour cost");
    }

    // Turning the walk map off disables both walk_map() and paths().
    world.enable_walk_map(&[]);
    assert!(world.walk_map().is_none());
    assert!(world.paths().is_none());
}

#[test]
fn actors_step_sense_burn_and_hear_against_world_without_gpu() {
    let mut world = World::new();
    // Floor at y = 80..100, a 16px rock wall at x = 96..112, and a water pool at x = 20..44, y = 72..80.
    // Plus a dry wood strip on the floor at x = 140..170, y = 80..86.
    world.create_terrain(200, 100, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (140..170, 80..86) => Some(([120, 84, 50, 255], Material::Wood)),
        (_, 80..) => Some((ROCK, Material::Rock)),
        (96..112, _) => Some((ROCK, Material::Rock)),
        (20..44, 72..80) => Some((WATER, Material::Water)),
        _ => None,
    });
    world.enable_sky_line();

    let mut actors = Actors::new(16);
    let mut rng = Rng::new(42);
    let bubbles = Bubbles::default();

    // 1. Stepping: an actor above the floor falls under gravity and lands on y = 80;
    //    walking into the rock wall at x = 96 stops and sets `hit_wall`.
    let walker = actors
        .spawn(Actor { gravity: 0.5, collides: true, half_width: 4.0, height: 12.0, senses: true, ..Actor::at(Vec2::new(70.0, 68.0)) })
        .unwrap();
    for _ in 0..20 {
        actors.clock(&bubbles);
        actors.step(&world, &[], 1000.0 / 60.0);
    }
    let w = actors.get(walker).unwrap();
    assert!(w.on_ground, "walker should land on floor: pos={:?}", w.pos);
    assert!((w.pos.y - 80.0).abs() <= 0.5, "feet on floor y=80, got {}", w.pos.y);

    actors.get_mut(walker).unwrap().vel.x = 2.0;
    for _ in 0..20 {
        actors.get_mut(walker).unwrap().vel.x = 2.0;
        actors.clock(&bubbles);
        actors.step(&world, &[], 1000.0 / 60.0);
    }
    let w = actors.get(walker).unwrap();
    assert!(w.hit_wall, "walker should hit the rock wall at x=96");
    assert!(w.pos.x <= 92.5, "walker should stop before x=96 wall, got {}", w.pos.x);

    // 2. Sensing liquid contact and fire/burn_world without Renderer or Particles.
    let swimmer = actors
        .spawn(Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 12.0, senses: true, ..Actor::at(Vec2::new(32.0, 80.0)) })
        .unwrap();
    let burner = actors
        .spawn(Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 12.0, senses: true, flammability: 1.0, ..Actor::at(Vec2::new(155.0, 80.0)) })
        .unwrap();
    assert!(actors.ignite(burner, 120));
    actors.sense(&world, 0.0, &mut rng);
    assert!(
        actors.sensed().iter().any(|e| e.actor == swimmer && matches!(e.what, Sensed::EnteredLiquid(Material::Water))),
        "swimmer should sense entering water: {:?}",
        actors.sensed()
    );
    assert!(
        actors.sensed().iter().any(|e| e.actor == burner && e.what == Sensed::Ignited),
        "burner should queue Ignited"
    );

    // Burning actor ignites dry wood beneath its feet via burn_world with particles = None.
    let mut ignited = false;
    for tick in 0..30u64 {
        actors.sense(&world, 0.0, &mut rng);
        actors.burn_world(&mut world, None, tick, 0.0, &mut rng);
        if world.terrain.as_ref().unwrap().material_at(155, 81) == Some(Material::Fire) {
            ignited = true;
            break;
        }
    }
    assert!(ignited, "burn_world should ignite wood under burning actor without GPU particles");

    // 3. Hearing through World::solid_between_capped: loud noise heard behind 16px rock wall,
    //    soft noise muffled below threshold until a hole is carved.
    let behind = actors
        .spawn(Actor { gravity: 0.0, collides: false, height: 16.0, hearing: DEFAULT_HEARING, ..Actor::at(Vec2::new(130.0, 80.0)) })
        .unwrap();
    let beside = actors
        .spawn(Actor { gravity: 0.0, collides: false, height: 16.0, hearing: DEFAULT_HEARING, ..Actor::at(Vec2::new(80.0, 80.0)) })
        .unwrap();
    let source = Vec2::new(66.0, 72.0);

    actors.clear_sensed();
    assert!(actors.noises.make(source, 4.0));
    actors.hear(&world, 0.0, std::iter::empty(), 60);
    let heard_of = |a: &Actors, id: ActorId| {
        a.sensed().iter().find_map(|e| match e.what {
            Sensed::Heard { pos, loudness } if e.actor == id => Some((pos, loudness)),
            _ => None,
        })
    };
    let (from, loud) = heard_of(&actors, behind).expect("loud noise heard through 16px wall");
    assert_eq!(from, source);
    assert!((loud - 3.0 * 0.3).abs() < 0.02, "expected ~0.9 behind wall, got {loud}");
    let (_, near) = heard_of(&actors, beside).expect("heard in the open");
    assert!((near - (4.0 - 14.0 / 64.0)).abs() < 1e-3, "open loudness: {near}");

    actors.clear_sensed();
    assert!(actors.noises.make(source, 1.5));
    actors.hear(&world, 0.0, std::iter::empty(), 60);
    assert!(heard_of(&actors, behind).is_none(), "soft noise blocked by wall");
    assert!(heard_of(&actors, beside).is_some(), "soft noise heard in the open");

    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(104.0, 72.0), 10.0, |_| {});
    actors.clear_sensed();
    assert!(actors.noises.make(source, 1.5));
    actors.hear(&world, 0.0, std::iter::empty(), 60);
    let (_, open) = heard_of(&actors, behind).expect("soft noise heard after carving wall");
    assert!((open - 0.5).abs() < 1e-3, "open loudness after carve: {open}");
}

#[test]
fn light_sources_reads_point_spot_sun_fx_map_and_glow_against_world_without_gpu() {
    let mut world = World::new();
    // 160x96 room: floor y >= 80, vertical wall at x = 76..84, overhead slab at x >= 110, y = 26..30.
    // Also a glowing lava/emissive patch at x = 12..18, y = 40..46 (alpha = 10 => strong emissive).
    let glow_px = [255, 160, 40, 10];
    world.create_terrain(160, 96, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (12..18, 40..46) => Some((glow_px, Material::Rock)),
        (76..84, _) | (_, 80..) => Some((ROCK, Material::Rock)),
        (110..150, 26..30) => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let mut lights = Lights::default();
    let lamp = Vec2::new(66.0, 40.0);
    lights.place(Light::point(lamp, 60.0).color(Color::hex(0xffd890)).intensity(1.5)).unwrap();

    let mut actors = Actors::new(8);
    let mut fx = FxPool::new();
    let mut weather = WeatherSim::new(1);

    let base_ambient = Color::linear(0.02, 0.02, 0.03);
    let settings = Settings { ambient: base_ambient, ..Settings::default() };
    let look = WeatherLook::default();

    let read = |world: &World, lights: &Lights, actors: &Actors, fx: &FxPool, weather: &WeatherSim, at: Vec2| {
        let readings = weather.is_on().then(|| weather.readings());
        let day = weather.day_look();
        let ambient = effective_sky(&settings, &look, readings.as_ref(), day.map(|d| d.sky), 0.0)[0];
        LightSources { world, lights, actors, fx, weather, ambient, gi_strength: 1.0, emissive_scale: 1.0 }.light_at(at)
    };

    // 1. Point light lit on lamp side, shaded to pure ambient behind wall at x = 76..84.
    let near = lamp - Vec2::new(20.0, 0.0);
    let behind = lamp + Vec2::new(20.0, 0.0);
    let lit = read(&world, &lights, &actors, &fx, &weather, near);
    let shaded = read(&world, &lights, &actors, &fx, &weather, behind);
    assert!(lit.luma() > 0.5, "lamp side should be lit: {lit:?}");
    assert!((shaded.luma() - base_ambient.luma()).abs() < 1e-4, "behind wall should be ambient only: {shaded:?}");

    // 2. Glowing terrain patch lights nearby point on the left, blocked by wall on the right.
    let by_glow = read(&world, &Lights::default(), &actors, &fx, &weather, Vec2::new(24.0, 43.0));
    assert!(by_glow.luma() > base_ambient.luma() + 0.01, "terrain glow should add light: {by_glow:?}");

    // 3. Actor carried spot light + FxPool flash + tilemap light object.
    let guard = actors
        .spawn(Actor {
            gravity: 0.0,
            collides: false,
            height: 16.0,
            light_radius: 50.0,
            light_color: Color::WHITE,
            light_intensity: 1.5,
            light_angle: 0.35,
            light_dir: Vec2::X,
            ..Actor::at(Vec2::new(100.0, 76.0))
        })
        .unwrap();
    let spot_ahead = Vec2::new(120.0, 66.0);
    let spot_behind = Vec2::new(88.0, 66.0);
    assert!(read(&world, &Lights::default(), &actors, &fx, &weather, spot_ahead).luma() > 0.4);
    assert!((read(&world, &Lights::default(), &actors, &fx, &weather, spot_behind).luma() - base_ambient.luma()).abs() < 1e-4);
    actors.despawn(guard);

    fx.flash(Vec2::new(120.0, 66.0), 30.0, Color::WHITE, 2.0, 10);
    assert!(read(&world, &Lights::default(), &actors, &fx, &weather, Vec2::new(126.0, 66.0)).luma() > 1.0);
    fx = FxPool::new();

    let map_obj = MapObject {
        id: 1,
        name: "torch".into(),
        class: "light".into(),
        pos: Vec2::new(120.0, 66.0),
        size: Vec2::ZERO,
        rotation: 0.0,
        tile: None,
        flip_x: false,
        flip_y: false,
        layer: 12,
        opacity: 1.0,
        tint: [1.0; 4],
        drawn: true,
        picture: None,
        points: Vec::new(),
        closed: false,
        props: vec![("radius".into(), Prop::Number(40.0)), ("intensity".into(), Prop::Number(1.5))],
    };
    let map = world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), Vec::new(), vec![map_obj]);
    assert!(read(&world, &Lights::default(), &actors, &fx, &weather, Vec2::new(125.0, 66.0)).luma() > 0.5);
    assert!(world.unload_tilemap(map).is_some());

    // 4. Noon sun casts directional light open above slab (y=16) and shaded below slab (y=50).
    weather.set_day(0.5, 0);
    let open_sun = read(&world, &Lights::default(), &actors, &fx, &weather, Vec2::new(130.0, 16.0));
    let under_slab = read(&world, &Lights::default(), &actors, &fx, &weather, Vec2::new(130.0, 50.0));
    let sun = weather.day_look().unwrap().sun;
    assert!((open_sun.luma() - under_slab.luma() - sun.color.luma() * sun.strength).abs() < 1e-3, "sun share: {open_sun:?} vs {under_slab:?}");
}

#[test]
fn spatial_and_weather_audio_occlude_and_bubble_against_world_without_gpu() {
    const RATE: u32 = 48_000;
    let mut world = World::new();
    // 160x100 scene: a 16px rock wall at x = 72..88, plus a roof over x = 10..60 at y = 20..26.
    world.create_terrain(160, 100, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (72..88, _) => Some((ROCK, Material::Rock)),
        (10..60, 20..26) => Some((ROCK, Material::Rock)),
        _ => None,
    });

    let tone = Sound::from_samples(RATE, 1, (0..RATE).map(|n| (n as f32 * std::f32::consts::TAU / 100.0).sin() * 0.5).collect()).unwrap();
    let (mut audio, mut output) = Audio::offline(RATE);
    let listener = Vec2::new(40.0, 50.0);
    audio.set_listener(listener);
    let mut bubbles = Bubbles::default();

    // 1. Spatial audio wall occlusion behind the 16px wall, then clear once carved.
    let behind_pos = Vec2::new(110.0, 50.0);
    let open_pos = Vec2::new(60.0, 50.0);
    let behind = audio.play_at(Play::new(&tone).looped(true), behind_pos);
    let open = audio.play_at(Play::new(&tone).looped(true), open_pos);
    audio.hear(&world, &bubbles);
    assert!((audio.muffled(behind).unwrap() - 1.0).abs() < 1e-3, "16px wall fully muffles sound: {:?}", audio.muffled(behind));
    assert_eq!(audio.muffled(open), Some(0.0));
    assert!(audio.heard_of(behind).unwrap().cutoff < 1000.0);
    assert!(audio.heard_of(open).unwrap().cutoff.is_infinite());

    // Carve through the wall and step enough ticks for smooth unmuffling.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(80.0, 50.0), 10.0, |_| {});
    for _ in 0..12 {
        audio.hear(&world, &bubbles);
    }
    assert_eq!(audio.muffled(behind), Some(0.0), "carving wall removes occlusion");

    // 2. Time bubbles scale pitch and pause sounds directly via &Bubbles (no Renderer mirror).
    audio.stop(behind);
    audio.stop(open);
    let mut scratch = vec![0.0f32; 9600 * 2];
    output.render(&mut scratch);

    assert!(bubbles.set(1, BubbleShape::circle(open_pos, 20.0), 0.5));
    let slow = audio.play_at(Play::new(&tone).looped(true), open_pos);
    audio.hear(&world, &bubbles);
    output.render(&mut scratch);
    let left: Vec<f32> = scratch.iter().step_by(2).copied().collect();
    let hz = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * RATE as f32 / left.len() as f32;
    assert!((hz - 240.0).abs() < 10.0, "half-rate bubble should halve 480Hz to ~240Hz, got {hz}");

    assert!(bubbles.set(1, BubbleShape::circle(open_pos, 20.0), 0.0));
    audio.hear(&world, &bubbles);
    output.render(&mut scratch[..4800]);
    assert!(output.mixer().is_paused(slow), "frozen bubble holds placed sound");
    audio.stop(slow);

    // 3. Weather sound shelter against &World: sheltered under roof at (35, 50) vs open at (130, 50).
    let (mut sheltered_audio, mut sheltered_out) = Audio::offline(RATE);
    let (mut open_audio, mut open_out) = Audio::offline(RATE);
    sheltered_audio.weather = WeatherSounds::made();
    open_audio.weather = WeatherSounds::made();
    let rain = Readings { cover: 1.0, rain: 1.0, ..Default::default() };
    sheltered_audio.hear_weather(Some(&rain), Vec2::new(35.0, 50.0), 0.0, &[], &world);
    open_audio.hear_weather(Some(&rain), Vec2::new(130.0, 50.0), 0.0, &[], &world);

    let rms = |out: &mut voidlith::audio::AudioOutput| {
        let mut buf = vec![0.0f32; 4800 * 2];
        out.render(&mut buf);
        (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt()
    };
    let under_rms = rms(&mut sheltered_out);
    let open_rms = rms(&mut open_out);
    assert!(open_rms > 0.01 && under_rms < open_rms * 0.6, "roof should muffle rain: under={under_rms}, open={open_rms}");
}

#[test]
fn relocated_cpu_modules_are_accessible_via_world_and_removed_from_gfx() {
    // Every relocated public module is reachable under `voidlith::world::*`.
    let _ = std::any::TypeId::of::<voidlith::world::contact::Contact>();
    let _ = std::any::TypeId::of::<voidlith::world::current::Current>();
    let _ = std::any::TypeId::of::<voidlith::world::cycles::Cycle>();
    let _ = std::any::TypeId::of::<voidlith::world::events::MaterialEvent>();
    let _ = std::any::TypeId::of::<voidlith::world::fields::Field>();
    assert!(voidlith::world::glow::GLOW_REACH > 0.0);
    assert!(voidlith::world::growth::GROWTH_REGIONS > 0);
    let _ = std::any::TypeId::of::<voidlith::world::level::Level>();
    let _ = std::any::TypeId::of::<voidlith::world::materials::Material>();
    let _ = std::any::TypeId::of::<voidlith::world::paths::Path>();
    let _ = std::any::TypeId::of::<voidlith::world::sky::Eave>();
    let _ = std::any::TypeId::of::<voidlith::world::solids::MovingSolid>();
    let _ = std::any::TypeId::of::<voidlith::world::terrain::Terrain>();
    let _ = std::any::TypeId::of::<voidlith::world::thrown::Thrown>();
    let _ = std::any::TypeId::of::<voidlith::world::tilemap::Tilemap>();
    let _ = std::any::TypeId::of::<voidlith::world::walk::WalkMap>();
    let _ = std::any::TypeId::of::<voidlith::world::weather_look::WeatherLook>();

    // Behavioral check through `voidlith::world::*` paths directly.
    let mut terrain = voidlith::world::terrain::Terrain::new(16, 16, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| (x == 4 && y == 4).then_some((ROCK, voidlith::world::materials::Material::Rock)));
    assert!(terrain.solid(Vec2::new(4.5, 4.5)));

    let cycle = voidlith::world::cycles::Cycle::new(0, 2.0).blended();
    assert!(cycle.blend);

    let settings = Settings::default();
    let look = voidlith::world::weather_look::WeatherLook::default();
    let sky = voidlith::world::weather_look::effective_sky(&settings, &look, None, None, 0.0);
    assert_eq!(sky, [settings.ambient, settings.sky_top, settings.sky_bottom]);

    // Temporary CPU-module re-exports in `crates/voidlith-gfx/src/lib.rs` are gone.
    let gfx_mod = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/voidlith-gfx/src/lib.rs")).unwrap();
    for line in gfx_mod.lines() {
        let trimmed = line.trim_start();
        assert!(
            !trimmed.starts_with("pub use crate::world::") && !trimmed.starts_with("pub use voidlith_sim::world::"),
            "crates/voidlith-gfx/src/lib.rs must not publicly re-export CPU world modules: {line}"
        );
    }
}

#[test]
fn world_module_tree_does_not_import_wgpu_or_gpu_only_types() {
    fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_rs(&path, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/voidlith-sim/src");
    assert!(root.is_dir(), "expected crates/voidlith-sim/src directory to exist");
    let mut files = Vec::new();
    collect_rs(&root, &mut files);
    assert!(files.len() >= 40, "expected all pure-CPU sim files under crates/voidlith-sim/src, found {}", files.len());

    let forbidden = ["wgpu", "winit", "Renderer", "Atlas", "Particles", "Headless", "Gpu", "cpal", "gilrs", "mlua"];
    let strip_strings = |s: &str| -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_str = false;
        let mut esc = false;
        for ch in s.chars() {
            if in_str {
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
                out.push(' ');
            } else if ch == '"' {
                in_str = true;
                out.push(' ');
            } else {
                out.push(ch);
            }
        }
        out
    };
    for path in files {
        let src = std::fs::read_to_string(&path).unwrap();
        for (idx, line) in src.lines().enumerate() {
            let trimmed = line.trim_start();
            // Skip pure comment lines; check all code tokens (excluding string literals and trailing comments).
            if trimmed.starts_with("//") {
                continue;
            }
            let code_part = strip_strings(trimmed.split("//").next().unwrap_or(""));
            for token in forbidden {
                let hit = code_part
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|word| word == token);
                assert!(!hit, "{}:{} references forbidden GPU/host symbol `{token}`: {line}", path.display(), idx + 1);
            }
        }
    }
}

/// Issue 210: `hit_wall` is true when the actor hit a wall in any of its steps this tick. At
/// rate 2 its first step hits the wall and stops it; its second, with no speed toward the wall
/// left, must not clear that.
#[test]
fn hit_wall_holds_over_every_step_of_a_tick_in_a_fast_bubble() {
    let mut world = World::new();
    // Floor at y = 80..100, a rock wall at x = 96..112.
    world.create_terrain(200, 100, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 80..) | (96..112, _) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    let mut bubbles = Bubbles::default();
    assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(200.0, 100.0)), 2.0));
    let still = Bubbles::default();

    for (rate, bubbles) in [(1u8, &still), (2, &bubbles)] {
        let mut actors = Actors::new(4);
        // Standing on the floor with its right side one pixel short of the wall.
        let id = actors.spawn(Actor { gravity: 0.5, collides: true, half_width: 4.0, height: 12.0, ..Actor::at(Vec2::new(91.0, 80.0)) }).unwrap();
        for tick in 0..10 {
            actors.get_mut(id).unwrap().vel.x = 2.0;
            actors.clock(bubbles);
            actors.step(&world, &[], 1000.0 / 60.0);
            let a = actors.get(id).unwrap();
            assert_eq!(a.time.steps, rate);
            assert!(a.hit_wall, "rate {rate}, tick {tick}: pressed against the wall at {:?} but hit_wall is false", a.pos);
            assert!(a.pos.x <= 92.0, "rate {rate}: went into the wall at {:?}", a.pos);
        }
        // Walking away, no step hits anything.
        actors.get_mut(id).unwrap().vel.x = -2.0;
        actors.clock(bubbles);
        actors.step(&world, &[], 1000.0 / 60.0);
        assert!(!actors.get(id).unwrap().hit_wall, "rate {rate}: hit_wall after walking away");
    }
}
