//! Pure-CPU and engine-integration tests for `World::waves` (`WaveField`).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::WorldSave;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::{Rewind, SimSnapshot, SimState};
use voidlith::world::waves::{MAX_WAVES, WaveField, WaveImpulse};

#[test]
fn sim_state_snapshot_rewind_hash_and_leave_level_cover_world_waves() {
    let mut sim = SimState::new(60, 138, 16);
    sim.time.bubble(1, BubbleShape::circle(Vec2::new(20.0, 40.0), 8.0), 0.0);
    sim.time.bubble(2, BubbleShape::circle(Vec2::new(60.0, 40.0), 8.0), 0.25);
    sim.time.bubble(3, BubbleShape::circle(Vec2::new(100.0, 40.0), 8.0), 4.0);

    sim.world.wave(Vec2::new(20.0, 40.0), 2.0, 24.0);
    sim.world.wave(Vec2::new(60.0, 40.0), 2.0, 24.0);
    sim.world.wave(Vec2::new(100.0, 40.0), 2.0, 24.0);
    assert_eq!(sim.world.waves.len(), 3);

    let snap_t0 = sim.snapshot();
    let hash_t0 = sim.state_hash();

    let mut ring: Rewind<SimSnapshot> = Rewind::new(16);
    ring.record_with(0, || sim.snapshot(), |s| sim.save(s));

    for tick in 1..=8u64 {
        sim.time.tick = tick;
        sim.world.waves.tick(sim.time.bubbles());
        ring.record_with(tick, || sim.snapshot(), |s| sim.save(s));
    }

    let hash_t8 = sim.state_hash();
    assert_ne!(hash_t8, hash_t0);
    let ages: Vec<f32> = sim.world.waves.iter().map(|w| w.age).collect();
    assert_eq!(ages, vec![0.0, 2.0, 32.0]);

    // Gameplay rewind restores waves bit-identically and replays identically.
    sim.time.rewinding(true);
    sim.restore_rewind(&snap_t0).unwrap();
    assert!(sim.time.is_rewinding());
    sim.time.rewinding(false);
    assert_eq!(sim.state_hash(), hash_t0);
    assert_eq!(sim.world.waves.iter().map(|w| w.age).collect::<Vec<_>>(), vec![0.0, 0.0, 0.0]);

    for tick in 1..=8u64 {
        sim.time.tick = tick;
        sim.world.waves.tick(sim.time.bubbles());
    }
    assert_eq!(sim.state_hash(), hash_t8);

    // Pure-CPU SimSave round-trip preserves active waves bit-identically.
    let save = sim.to_save(|_| None).unwrap();
    assert_eq!(save.world.waves.impulses.len(), 3);
    let mut restored = SimState::new(60, 999, 16);
    restored.load_save(&save, |_| None).unwrap();
    assert_eq!(restored.state_hash(), hash_t8);
    assert_eq!(restored.world.waves, sim.world.waves);

    // World::leave_level and SimState::leave_level clear active waves automatically.
    let _ = sim.leave_level();
    assert!(sim.world.waves.is_empty());
    assert_eq!(sim.world.waves.len(), 0);
}

#[test]
fn wave_field_capacity_eviction_and_expiry_are_deterministic() {
    let mut world = World::new();
    for i in 0..MAX_WAVES {
        world.waves.push(WaveImpulse {
            pos: Vec2::new(i as f32 * 4.0, 32.0),
            amplitude: 1.0 + (i % 5) as f32 * 0.25,
            speed: 1.2,
            wavelength: 10.0,
            radius: 20.0,
            age: 0.0,
            decay_ticks: 10.0,
            material: Material::Water.id(),
        });
    }
    assert_eq!(world.waves.len(), MAX_WAVES);
    assert_eq!(world.waves.dropped(), 0);

    // Pushing 5 more evicts 5 weakest/oldest entries deterministically.
    for j in 0..5 {
        world.wave(Vec2::new(500.0 + j as f32, 32.0), 3.0, 30.0);
    }
    assert_eq!(world.waves.len(), MAX_WAVES);
    assert_eq!(world.waves.dropped(), 5);

    // Tick 10 times: all 10-tick impulses expire, leaving only the 5 default-decay impulses.
    let bubbles = Bubbles::default();
    for _ in 0..10 {
        world.waves.tick(&bubbles);
    }
    assert_eq!(world.waves.len(), 5);
    assert!(world.waves.iter().all(|w| w.pos.x >= 500.0));

    // Leaving the level clears the remaining impulses without resetting the monotonic drop count.
    let _ = world.leave_level();
    assert!(world.waves.is_empty());
    assert_eq!(world.waves.dropped(), 5);
}

#[derive(Clone)]
struct WaveTicker {
    emit_on_tick: Option<u64>,
}

impl Game for WaveTicker {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.emit_on_tick == Some(ctx.time.tick) {
            ctx.world.wave(Vec2::new(24.0, 32.0), 2.5, 28.0);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

#[test]
fn engine_ticks_waves_before_update_freezes_on_pause_and_hitstop_and_round_trips_world_save() {
    let mut cfg = Config::new("wave-ticker");
    cfg.seed = 7;
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 32, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |_| WaveTicker { emit_on_tick: Some(0) }).unwrap();

    // Tick 0 emits during `update`: immediately visible at `age == 0.0` at the end of tick 0!
    h.step();
    assert_eq!(h.engine.world.waves.len(), 1);
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 0.0);

    // Tick 1 advances the wave before `update` -> `age == 1.0`.
    h.step();
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 1.0);

    // Pause freezes waves cleanly.
    h.engine.time.pause_world(true);
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 1.0, "waves must freeze while paused");
    h.engine.time.pause_world(false);

    // Hit-stop freezes waves cleanly.
    h.engine.time.hitstop(3);
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 1.0, "waves must freeze during hit-stop");

    // Resume: next tick advances wave to `age == 2.0`.
    h.step();
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 2.0);

    // WorldSave + `.vlsave` container round-trip preserves waves and rejects corrupt saves atomically.
    let save = h.engine.save_world_cpu().unwrap();
    assert_eq!(save.cpu.world.waves.impulses.len(), 1);
    let bytes = save.to_bytes().unwrap();
    let decoded = WorldSave::from_bytes(&bytes).unwrap();
    assert_eq!(decoded.cpu.world.waves, save.cpu.world.waves);

    let mut fresh = HeadlessGame::new(&cfg, 1, |_| WaveTicker { emit_on_tick: None }).unwrap();
    fresh.engine.load_world(&decoded).unwrap();
    assert_eq!(fresh.engine.state_hash(), h.engine.state_hash());
    assert_eq!(fresh.engine.world.waves, h.engine.world.waves);

    // Corrupt wave payload is rejected atomically without mutating live state.
    let before = fresh.engine.state_hash();
    let mut bad = decoded.clone();
    bad.cpu.world.waves.impulses[0].decay_ticks = 0.0;
    assert!(fresh.engine.load_world(&bad).is_err());
    assert_eq!(fresh.engine.state_hash(), before);

    // Stepping both engines forward stays bit-identical.
    for _ in 0..10 {
        h.step();
        fresh.step();
        assert_eq!(fresh.engine.state_hash(), h.engine.state_hash());
    }
    assert_eq!(h.engine.world.waves.as_slice()[0].age, 12.0);
    let _ = WaveField::new();
}

/// Builds a pure-CPU world with a rock-lined water basin from `x in 16..80`, `y in 36..58`,
/// rock floor at `y >= 58`, and rock walls at `14..16` and `80..82`.
fn water_basin_world() -> World {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 4);
    t.generate_materials(|x, y| {
        if y >= 58 || ((14..16).contains(&x) || (80..82).contains(&x)) && y >= 32 {
            Some(([90, 90, 100, 255], Material::Rock))
        } else if (16..80).contains(&x) && (36..58).contains(&y) {
            Some(([40, 110, 200, 1], Material::Water))
        } else {
            None
        }
    });
    world
}

#[test]
fn actor_splashes_emit_wave_impulses_scaled_by_speed_and_width() {
    let run_drop = |vel_y: f32, half_width: f32, ignores_liquid: bool| -> Vec<WaveImpulse> {
        let mut sim = SimState::new(60, 140, 8);
        sim.world = water_basin_world();
        let id = sim.actors.spawn(Actor {
            pos: Vec2::new(48.0, 35.0),
            prev: Vec2::new(48.0, 35.0),
            vel: Vec2::new(0.0, vel_y),
            half_width,
            height: 12.0,
            gravity: 0.0,
            collides: true,
            ignores_liquid,
            ..Actor::at(Vec2::new(48.0, 35.0))
        });
        let _ = id;
        // Tick 0: actor is above water (y = 34), senses dry, then steps into water (y = 34 + vel_y).
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, 0);
        assert!(sim.world.waves.is_empty(), "above water should not splash yet");

        // Tick 1: actor is now in water, senses Entered splash!
        sim.actors.clear_splashes();
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, 1);
        sim.world.waves.as_slice().to_vec()
    };

    let slow = run_drop(2.5, 4.0, false);
    let fast = run_drop(5.5, 4.0, false);
    let wide = run_drop(2.5, 9.0, false);
    let ignored = run_drop(5.5, 4.0, true);

    assert_eq!(slow.len(), 1, "entry splash must emit one wave impulse");
    assert_eq!(fast.len(), 1);
    assert_eq!(wide.len(), 1);
    assert!(ignored.is_empty(), "ignores_liquid actor must not emit splash waves");

    assert_eq!(slow[0].material, Material::Water.id());
    assert!((slow[0].pos.y - 36.0).abs() <= 2.5, "splash wave anchored near water surface: {:?}", slow[0].pos);
    assert!(fast[0].amplitude > slow[0].amplitude, "faster plunge ({}) must exceed slower ({})", fast[0].amplitude, slow[0].amplitude);
    assert!(fast[0].amplitude <= 3.5 && slow[0].amplitude >= 0.8);
    assert!(wide[0].radius > slow[0].radius, "wider actor ({}) must have larger wave radius than narrow ({})", wide[0].radius, slow[0].radius);

    // Exit splash: actor rises out of water and emits an exit Wave Impulse.
    let mut sim = SimState::new(60, 141, 8);
    sim.world = water_basin_world();
    let id = sim
        .actors
        .spawn(Actor {
            pos: Vec2::new(48.0, 40.0),
            prev: Vec2::new(48.0, 40.0),
            vel: Vec2::ZERO,
            half_width: 4.0,
            height: 12.0,
            gravity: 0.0,
            collides: true,
            ..Actor::at(Vec2::new(48.0, 40.0))
        })
        .unwrap();
    sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
    sim.world.waves.clear();
    sim.actors.clear_splashes();

    // Jump straight out of the pool (feet move from 40 to 33, completely above surface y=36).
    sim.actors.get_mut(id).unwrap().vel = Vec2::new(0.0, -7.0);
    sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
    sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
    assert_eq!(sim.actors.splashes().len(), 1, "leaving liquid reports a Splash");
    sim.world.emit_actor_waves(&sim.actors, 2);
    assert_eq!(sim.world.waves.len(), 1, "exit splash must emit a wave impulse");
    let exit_wave = sim.world.waves.as_slice()[0];
    assert_eq!(exit_wave.material, Material::Water.id());
    assert!(exit_wave.amplitude >= 0.85 && exit_wave.amplitude <= 3.5);
}

#[test]
fn wading_actor_emits_throttled_wakes_while_moving_and_none_when_still_or_frozen() {
    let mut sim = SimState::new(60, 142, 8);
    sim.world = water_basin_world();
    let id = sim
        .actors
        .spawn(Actor {
            pos: Vec2::new(28.0, 42.0), // 6 px submerged in surface at y=36, height 12 -> head above water
            prev: Vec2::new(28.0, 42.0),
            vel: Vec2::ZERO,
            half_width: 4.0,
            height: 12.0,
            gravity: 0.0,
            collides: true,
            ..Actor::at(Vec2::new(28.0, 42.0))
        })
        .unwrap();
    // Initial sense registers actor in water; clear initial spawn splash.
    sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
    sim.actors.clear_splashes();

    // Standing still for 18 ticks must emit ZERO wading impulses.
    for tick in 0..18u64 {
        sim.actors.clear_splashes();
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, tick);
    }
    assert!(sim.world.waves.is_empty(), "stationary actor in water must not emit wading waves");

    // Wading horizontally across the pool for 18 ticks emits throttled gentler wake impulses.
    for tick in 18..36u64 {
        sim.actors.clear_splashes();
        sim.actors.get_mut(id).unwrap().vel = Vec2::new(1.5, 0.0);
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, tick);
    }
    let count = sim.world.waves.len();
    assert!((2..=5).contains(&count), "expected throttled wading wakes over 18 ticks, got {count}");
    for w in sim.world.waves.iter() {
        assert_eq!(w.material, Material::Water.id());
        assert!((0.5..=1.2).contains(&w.amplitude), "wading wake amplitude should be gentle: {}", w.amplitude);
        assert!((w.pos.y - 36.0).abs() <= 1.5, "wading wake anchored on surface: {:?}", w.pos);
    }

    // Frozen actor inside a 0.0 Time Bubble emits ZERO wading waves.
    sim.world.waves.clear();
    let actor_pos = sim.actors.get(id).unwrap().pos;
    sim.time.bubble(1, BubbleShape::circle(actor_pos, 24.0), 0.0);
    for tick in 36..54u64 {
        sim.actors.clock(sim.time.bubbles());
        sim.actors.clear_splashes();
        sim.actors.get_mut(id).unwrap().vel = Vec2::new(1.5, 0.0);
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, tick);
    }
    assert!(sim.world.waves.is_empty(), "actor frozen in 0.0 Time Bubble must not emit wading waves");
}

#[test]
fn falling_fragments_emit_wave_impulses_on_entry_and_landing_scaled_by_size_and_speed() {
    use voidlith::world::terrain::FragmentSettings;

    let drop_fragment = |slab_w: u32, slab_h: u32, with_water: bool| -> Vec<WaveImpulse> {
        let mut world = World::new();
        let t = world.create_terrain(96, 96, Vec2::ZERO, 4);
        let x0 = 48 - slab_w / 2;
        let x1 = x0 + slab_w;
        let stem_x = 48;
        t.generate_materials(|x, y| {
            // Slab at y in 14..(14+slab_h) held by a stem at x=48, y in 0..14.
            if (x0..x1).contains(&x) && (14..14 + slab_h).contains(&y) {
                Some(([140, 120, 100, 255], Material::Rock))
            } else if x == stem_x && y < 14 {
                Some(([140, 120, 100, 255], Material::Rock))
            } else if y >= 86 || ((12..14).contains(&x) || (82..84).contains(&x)) && y >= 42 {
                Some(([90, 90, 100, 255], Material::Rock))
            } else if with_water && (14..82).contains(&x) && (46..86).contains(&y) {
                Some(([40, 110, 200, 1], Material::Water))
            } else {
                None
            }
        });
        let mut fs = FragmentSettings::default();
        fs.min_pixels = 8;
        t.set_fragments(Some(fs));

        let mut actors = voidlith::sim::actors::Actors::new(4);
        // Cut stem so the slab breaks off as a falling Fragment.
        world.terrain.as_mut().unwrap().carve_circle(Vec2::new(stem_x as f32 + 0.5, 8.0), 2.0, |_| {});
        let mut emitted = Vec::new();
        for tick in 0..120u64 {
            world.waves.clear();
            world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
            world.step_solids(&mut actors);
            emitted.extend_from_slice(world.waves.as_slice());
            if tick > 2 && world.solids.is_empty() {
                break;
            }
        }
        assert!(world.solids.is_empty(), "fragment should have landed");
        emitted
    };

    let dry = drop_fragment(12, 6, false);
    assert!(dry.is_empty(), "fragment falling onto dry rock must emit zero waves");

    let small = drop_fragment(6, 4, true);
    let large = drop_fragment(20, 8, true);

    assert!(small.len() >= 2, "small fragment entering and landing in water must emit entry + landing/plunge waves, got {}", small.len());
    assert!(large.len() >= 2, "large fragment entering and landing in water must emit waves, got {}", large.len());

    // First impulse is entry at the water surface (y ~ 46).
    assert_eq!(small[0].material, Material::Water.id());
    assert_eq!(large[0].material, Material::Water.id());
    assert!((small[0].pos.y - 46.5).abs() <= 2.0, "entry wave anchored on surface: {:?}", small[0].pos);
    assert!(
        large[0].amplitude > small[0].amplitude,
        "larger fragment entry amplitude ({}) must exceed smaller ({})",
        large[0].amplitude,
        small[0].amplitude
    );
    assert!(
        large[0].radius > small[0].radius,
        "larger fragment entry radius ({}) must exceed smaller ({})",
        large[0].radius,
        small[0].radius
    );
}

#[test]
fn moving_solids_emit_wave_impulses_on_entry_sweep_and_exit_and_none_when_still() {
    let mut world = water_basin_world();
    let mut actors = voidlith::sim::actors::Actors::new(4);

    // 1. Stationary solid partially in water emits zero waves.
    let still = world.solids.add_box(IVec2::new(24, 34), UVec2::new(10, 8)).unwrap();
    for _ in 0..10 {
        world.step_solids(&mut actors);
    }
    assert!(world.waves.is_empty(), "stationary Moving Solid in water must emit zero waves");
    world.solids.remove(still);

    // 2. Moving Solid moving in dry air above the pool emits zero waves.
    let dry_mover = world.solids.add_box(IVec2::new(24, 10), UVec2::new(10, 6)).unwrap();
    world.solids.set_velocity(dry_mover, Vec2::new(2.0, 0.0));
    for _ in 0..10 {
        world.step_solids(&mut actors);
    }
    assert!(world.waves.is_empty(), "Moving Solid moving in dry air must emit zero waves");
    world.solids.remove(dry_mover);

    // 3. Descending Moving Solid entering water emits an entry impulse.
    let plunger = world.solids.add_box(IVec2::new(42, 26), UVec2::new(12, 8)).unwrap();
    world.solids.set_velocity(plunger, Vec2::new(0.0, 3.0));
    let mut entry_wave = None;
    for _ in 0..6 {
        world.waves.clear();
        world.step_solids(&mut actors);
        if !world.waves.is_empty() && entry_wave.is_none() {
            entry_wave = Some(world.waves.as_slice()[0]);
        }
    }
    let entry = entry_wave.expect("descending Moving Solid entering water must emit a wave impulse");
    assert_eq!(entry.material, Material::Water.id());
    assert!((entry.pos.y - 36.5).abs() <= 2.0, "entry wave anchored near surface: {:?}", entry.pos);

    // 4. Sweeping horizontally across the water surface emits throttled wake waves.
    world.waves.clear();
    world.solids.set_velocity(plunger, Vec2::new(2.0, 0.0));
    let mut sweep_count = 0usize;
    for _ in 0..12 {
        world.waves.clear();
        world.step_solids(&mut actors);
        sweep_count += world.waves.len();
    }
    assert!(sweep_count >= 2 && sweep_count <= 8, "sweeping Moving Solid must emit throttled wake waves, got {sweep_count}");

    // 5. Rising back out of the water emits an exit wave.
    world.solids.set_velocity(plunger, Vec2::new(0.0, -3.0));
    let mut saw_exit = false;
    for _ in 0..10 {
        world.waves.clear();
        world.step_solids(&mut actors);
        let s = world.solids.get(plunger).unwrap();
        if s.pos.y + s.size.y as i32 <= 36 && !world.waves.is_empty() {
            saw_exit = true;
            break;
        }
    }
    assert!(saw_exit, "Moving Solid exiting water surface must emit an exit wave impulse");
}

#[test]
fn blasts_and_explode_near_water_emit_strong_wave_impulses() {
    // 1. Powder blast ignited above a water pool emits a strong Wave Impulse via simulate_materials.
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 4);
    t.generate_materials(|x, y| {
        if y >= 58 || ((14..16).contains(&x) || (80..82).contains(&x)) && y >= 32 {
            Some(([90, 90, 100, 255], Material::Rock))
        } else if (44..52).contains(&x) && (30..33).contains(&y) {
            Some(([60, 55, 50, 255], Material::Powder))
        } else if (43..53).contains(&x) && y == 33 {
            Some(([90, 90, 100, 255], Material::Rock))
        } else if (16..80).contains(&x) && (36..58).contains(&y) {
            Some(([40, 110, 200, 1], Material::Water))
        } else {
            None
        }
    });
    world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(48.0, 31.0), 3.0);
    let mut saw_powder_blast_wave = false;
    for tick in 0..8u64 {
        world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
        if !world.waves.is_empty() {
            let w = world.waves.as_slice()[0];
            assert_eq!(w.material, Material::Water.id());
            assert!((2.0..=4.0).contains(&w.amplitude), "powder blast wave should be strong (2..=4 px), got {}", w.amplitude);
            assert!((w.pos.y - 36.5).abs() <= 2.5, "blast wave anchored on water surface: {:?}", w.pos);
            saw_powder_blast_wave = true;
            break;
        }
    }
    assert!(saw_powder_blast_wave, "ignited powder blast near water must emit a strong wave impulse");

    // 2. Direct Terrain::explode near water emits a strong Wave Impulse on simulate_materials.
    let mut world2 = water_basin_world();
    world2.terrain.as_mut().unwrap().explode(Vec2::new(48.0, 34.0), 8.0, 120, |_| {});
    world2.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert_eq!(world2.waves.len(), 1, "direct Terrain::explode near water must emit a wave impulse");
    let w2 = world2.waves.as_slice()[0];
    assert_eq!(w2.material, Material::Water.id());
    assert!((2.0..=4.0).contains(&w2.amplitude), "explode wave should be strong (2..=4 px), got {}", w2.amplitude);

    // 3. Direct Terrain::explode on dry rock with no liquid nearby emits ZERO waves.
    let mut dry = World::new();
    dry.create_terrain(96, 64, Vec2::ZERO, 4).generate_materials(|_, y| (y >= 32).then_some(([90, 90, 100, 255], Material::Rock)));
    dry.terrain.as_mut().unwrap().explode(Vec2::new(48.0, 34.0), 8.0, 120, |_| {});
    dry.simulate_materials(0, 0.0, &Bubbles::EMPTY);
    assert!(dry.waves.is_empty(), "blast in dry world with no liquid must emit zero waves");
}

#[test]
fn world_ctx_carve_and_impact_near_water_emit_scaled_wave_impulses() {
    use voidlith::assets::Assets;
    use voidlith::audio::Audio;
    use voidlith::engine::tuning::Tuning;
    use voidlith::engine::world_ctx::WorldCtx;

    let mut sim = SimState::new(60, 143, 8);
    sim.world = water_basin_world();
    let assets = Assets::default();
    let mut input = Input::default();
    let mut audio = Audio::silent();
    let mut tuning = Tuning::default();

    let mut ctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };

    // Carve far from water (in upper-left air/wall corner far from x=16..80, y=36..58) -> none.
    ctx.carve(Vec2::new(2.0, 2.0), 3.0, None);
    assert!(ctx.sim.world.waves.is_empty(), "carve far from liquid must emit zero waves");

    // Small carve vs large carve right beside the water basin wall at x=15, y=38.
    ctx.carve(Vec2::new(15.0, 38.0), 3.0, None);
    assert_eq!(ctx.sim.world.waves.len(), 1, "carve near water must emit a wave impulse");
    let small_carve = ctx.sim.world.waves.as_slice()[0];
    assert_eq!(small_carve.material, Material::Water.id());
    assert!((small_carve.pos.y - 36.5).abs() <= 2.0);

    ctx.sim.world.waves.clear();
    ctx.carve(Vec2::new(81.0, 38.0), 12.0, None);
    assert_eq!(ctx.sim.world.waves.len(), 1);
    let large_carve = ctx.sim.world.waves.as_slice()[0];
    assert!(large_carve.amplitude > small_carve.amplitude, "larger carve ({}) must exceed smaller ({})", large_carve.amplitude, small_carve.amplitude);
    assert!(large_carve.radius > small_carve.radius);

    // Impact far from water (dry terrain) -> zero waves.
    ctx.sim.world.waves.clear();
    let mut dry_sim = SimState::new(60, 144, 8);
    dry_sim.world.create_terrain(96, 64, Vec2::ZERO, 4).generate_materials(|_, y| (y >= 32).then_some(([90, 90, 100, 255], Material::Rock)));
    {
        let mut dry_ctx = WorldCtx { sim: &mut dry_sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
        dry_ctx.impact(Impact::at(Vec2::new(48.0, 32.0)));
        assert!(dry_ctx.sim.world.waves.is_empty(), "impact in dry world must emit zero waves");
    }

    // Light tap vs heavy Impact near water -> scaled strong wave impulses.
    let mut ctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
    ctx.impact(Impact::at(Vec2::new(48.0, 34.0)).power(0.4));
    assert_eq!(ctx.sim.world.waves.len(), 1, "impact near water must emit a wave impulse");
    let light_impact = ctx.sim.world.waves.as_slice()[0];
    assert_eq!(light_impact.material, Material::Water.id());

    ctx.sim.world.waves.clear();
    ctx.impact(Impact::at(Vec2::new(48.0, 34.0)));
    assert_eq!(ctx.sim.world.waves.len(), 1);
    let heavy_impact = ctx.sim.world.waves.as_slice()[0];
    assert!(heavy_impact.amplitude > light_impact.amplitude, "stronger impact ({}) must exceed lighter ({})", heavy_impact.amplitude, light_impact.amplitude);
    assert!(heavy_impact.amplitude >= 2.0 && heavy_impact.amplitude <= 4.0);
}

#[test]
fn open_sky_rain_emits_transient_wave_impulses_on_exposed_water_and_respects_roofs_and_eviction() {
    use voidlith::sim::weather::{Readings, WeatherSim};

    let make_roofed_pools = || -> World {
        let mut world = World::new();
        let t = world.create_terrain(96, 64, Vec2::ZERO, 4);
        t.generate_materials(|x, y| {
            // Solid floor & basin dividers.
            if y >= 58 || ((14..16).contains(&x) || (46..52).contains(&x) || (82..84).contains(&x)) && y >= 36 {
                Some(([90, 90, 100, 255], Material::Rock))
            // Solid roof/eave completely covering the right pool (x in 52..82).
            } else if (48..88).contains(&x) && (18..22).contains(&y) {
                Some(([90, 90, 100, 255], Material::Rock))
            // Left pool: open sky (x in 16..46, y in 40..58).
            } else if (16..46).contains(&x) && (40..58).contains(&y) {
                Some(([40, 110, 200, 1], Material::Water))
            // Right pool: sheltered under roof (x in 52..82, y in 40..58).
            } else if (52..82).contains(&x) && (40..58).contains(&y) {
                Some(([40, 110, 200, 1], Material::Water))
            } else {
                None
            }
        });
        world
    };

    // 1. Dry weather (rain == 0.0) emits ZERO waves.
    let mut world = make_roofed_pools();
    let mut weather = WeatherSim::new(140);
    weather.set_focus(Vec2::new(48.0, 32.0));
    weather.set(Readings { cover: 0.2, rain: 0.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.0, cold: 0.0 });
    for tick in 0..20u64 {
        weather.before_update(&mut world, tick, 60, 96.0);
    }
    assert!(world.waves.is_empty(), "rain == 0 must emit zero wave impulses");

    // 2. Pure snow (rain == 1.0, cold == 1.0) emits ZERO waves.
    let mut world = make_roofed_pools();
    weather.set(Readings { cover: 1.0, rain: 1.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.0, cold: 1.0 });
    for tick in 0..20u64 {
        weather.before_update(&mut world, tick, 60, 96.0);
    }
    assert!(world.waves.is_empty(), "pure snow (cold == 1.0) must emit zero raindrop waves");

    // 3. Open-sky rain (rain == 1.0, cold == 0.0, wind == 0) emits subtle transient waves on
    // exposed pool ONLY, never under the solid roof.
    let mut world = make_roofed_pools();
    weather.set(Readings { cover: 1.0, rain: 1.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.5, cold: 0.0 });
    // Prevent rainfall from adding water cells on top of the roof so only pool surfaces count.
    weather.rainfall.max_rain_cells = 0;
    let mut seen = Vec::new();
    for tick in 0..30u64 {
        world.waves.tick(&Bubbles::EMPTY);
        let before_len = world.waves.len();
        weather.before_update(&mut world, tick, 60, 96.0);
        for w in &world.waves.as_slice()[before_len..] {
            seen.push(*w);
        }
    }
    assert!(seen.len() >= 3, "open-sky rain over exposed pool must emit raindrop waves, got {}", seen.len());
    for w in &seen {
        assert_eq!(w.material, Material::Water.id());
        assert!((16.0..=46.5).contains(&w.pos.x), "raindrop wave must hit exposed left pool only, not roofed right pool: {:?}", w.pos);
        assert!((w.pos.y - 40.5).abs() <= 2.0, "raindrop wave anchored on water surface: {:?}", w.pos);
        assert!((0.4..=0.7).contains(&w.amplitude), "raindrop wave amplitude must be subtle (0.4..=0.7), got {}", w.amplitude);
        assert!((10.0..=14.0).contains(&w.radius), "raindrop wave radius must be small (10..=14), got {}", w.radius);
        assert!(w.decay_ticks <= 20.0, "raindrop wave must decay quickly, got {}", w.decay_ticks);
    }

    // 4. Eviction safety: strong splashes survive while weak raindrops get evicted first.
    let mut world = make_roofed_pools();
    // Fill field with 63 weak rain-like entries plus 1 strong splash.
    world.waves.push(WaveImpulse { pos: Vec2::new(30.0, 40.5), amplitude: 3.0, speed: 1.25, wavelength: 12.0, radius: 32.0, age: 0.0, decay_ticks: 60.0, material: Material::Water.id() });
    for i in 0..(MAX_WAVES - 1) {
        world.waves.push(WaveImpulse { pos: Vec2::new(20.0 + (i % 20) as f32, 40.5), amplitude: 0.45, speed: 1.05, wavelength: 8.0, radius: 11.0, age: 0.0, decay_ticks: 18.0, material: Material::Water.id() });
    }
    for tick in 0..10u64 {
        weather.before_update(&mut world, tick, 60, 96.0);
    }
    assert!(
        world.waves.iter().any(|w| (w.amplitude - 3.0).abs() < 1e-6 && w.pos.x == 30.0),
        "raindrop waves must never starve/evict a strong splash"
    );
}

#[test]
fn all_six_automatic_wave_triggers_rewind_and_replay_deterministically_on_pure_cpu() {
    use voidlith::assets::Assets;
    use voidlith::audio::Audio;
    use voidlith::engine::tuning::Tuning;
    use voidlith::engine::world_ctx::WorldCtx;
    use voidlith::sim::weather::Readings;
    use voidlith::world::terrain::FragmentSettings;

    let mut sim = SimState::new(60, 1400, 16);
    sim.world.keep_edits(20_000);
    {
        let t = sim.world.create_terrain(96, 80, Vec2::ZERO, 4);
        t.generate_materials(|x, y| {
            // Hanging rock slab over water so cutting its stem drops a Fragment.
            if (44..52).contains(&x) && (14..20).contains(&y) {
                Some(([140, 120, 100, 255], Material::Rock))
            } else if x == 48 && y < 14 {
                Some(([140, 120, 100, 255], Material::Rock))
            } else if y >= 72 || ((10..12).contains(&x) || (84..86).contains(&x)) && y >= 36 {
                Some(([90, 90, 100, 255], Material::Rock))
            } else if (12..84).contains(&x) && (42..72).contains(&y) {
                Some(([40, 110, 200, 1], Material::Water))
            } else {
                None
            }
        });
        let mut fs = FragmentSettings::default();
        fs.min_pixels = 8;
        t.set_fragments(Some(fs));
    }
    sim.weather.set_focus(Vec2::new(48.0, 40.0));
    sim.weather.set(Readings { cover: 1.0, rain: 0.85, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.4, cold: 0.0 });
    sim.weather.rainfall.max_rain_cells = 0;

    // Actor 1: dives into pool (Trigger 1 splash).
    let _diver = sim
        .actors
        .spawn(Actor {
            pos: Vec2::new(26.0, 38.0),
            prev: Vec2::new(26.0, 38.0),
            vel: Vec2::new(0.0, 3.5),
            half_width: 4.0,
            height: 12.0,
            gravity: 0.0,
            collides: true,
            ..Actor::at(Vec2::new(26.0, 38.0))
        })
        .unwrap();
    // Actor 2: wades across pool surface (Trigger 2 wading).
    let wader = sim
        .actors
        .spawn(Actor {
            pos: Vec2::new(34.0, 48.0),
            prev: Vec2::new(34.0, 48.0),
            vel: Vec2::new(1.4, 0.0),
            half_width: 4.0,
            height: 12.0,
            gravity: 0.0,
            collides: true,
            ..Actor::at(Vec2::new(34.0, 48.0))
        })
        .unwrap();
    // Moving Solid sweeping across the surface (Trigger 4).
    let sweeper = sim.world.solids.add_box(IVec2::new(56, 39), UVec2::new(10, 6)).unwrap();
    sim.world.solids.set_velocity(sweeper, Vec2::new(1.2, 0.0));

    let assets = Assets::default();
    let mut input = Input::default();
    let mut audio = Audio::silent();
    let mut tuning = Tuning::default();

    let step_tick = |sim: &mut SimState, tick: u64, input: &mut Input, audio: &mut Audio, tuning: &mut Tuning| {
        sim.time.tick = tick;
        sim.world.waves.tick(sim.time.bubbles());
        sim.weather.before_update(&mut sim.world, tick, 60, 96.0);
        sim.actors.clear_splashes();

        if tick == 2 {
            // Trigger 3: cut stem to drop Fragment into pool.
            sim.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(48.5, 8.0), 2.0, |_| {});
        }
        if tick == 6 {
            // Trigger 5a/b: WorldCtx::carve + WorldCtx::impact near pool.
            let mut ctx = WorldCtx { sim, gfx: None, assets: &assets, input, audio, tuning };
            ctx.carve(Vec2::new(11.0, 44.0), 4.0, None);
            ctx.impact(Impact::at(Vec2::new(72.0, 40.0)).power(0.6));
        }
        if tick == 10 {
            // Trigger 5c: direct Terrain::explode near pool.
            sim.world.terrain.as_mut().unwrap().explode(Vec2::new(66.0, 40.0), 6.0, 120, |_| {});
        }
        if let Some(a) = sim.actors.get_mut(wader) {
            a.vel.x = 1.4;
        }
        sim.actors.sense(&sim.world, sim.weather.readings().rain, &mut sim.rng);
        sim.world.simulate_materials(tick, 0.0, sim.time.bubbles());
        sim.world.step_solids(&mut sim.actors);
        sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
        sim.world.emit_actor_waves(&sim.actors, tick);
    };

    let snap_t0 = sim.snapshot();
    let hash_t0 = sim.state_hash();

    let mut hashes_first = Vec::new();
    let mut peak_waves = 0usize;
    for tick in 0..32u64 {
        step_tick(&mut sim, tick, &mut input, &mut audio, &mut tuning);
        peak_waves = peak_waves.max(sim.world.waves.len());
        hashes_first.push(sim.state_hash());
    }
    assert!(peak_waves >= 5, "combined triggers should populate multiple active waves, peaked at {peak_waves}");
    let end_waves = sim.world.waves;

    // Rewind to tick 0 and replay all 32 ticks — every tick's StateHash and final WaveField
    // must match bit-identically.
    sim.restore(&snap_t0).unwrap();
    assert_eq!(sim.state_hash(), hash_t0);
    assert!(sim.world.waves.is_empty());

    for (i, tick) in (0..32u64).enumerate() {
        step_tick(&mut sim, tick, &mut input, &mut audio, &mut tuning);
        assert_eq!(sim.state_hash(), hashes_first[i], "replay diverged at tick {tick}");
    }
    assert_eq!(sim.world.waves, end_waves, "replayed WaveField must match bit-identically");
}

#[derive(Clone)]
struct AutoActorWaveGame {
    actor: Option<ActorId>,
}

impl Game for AutoActorWaveGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.actor.is_none() {
            ctx.world = water_basin_world();
            self.actor = ctx.actors.spawn(Actor {
                pos: Vec2::new(48.0, 35.0),
                prev: Vec2::new(48.0, 35.0),
                vel: Vec2::new(1.5, 3.0),
                half_width: 4.0,
                height: 12.0,
                gravity: 0.0,
                collides: true,
                ..Actor::at(Vec2::new(48.0, 35.0))
            });
        } else if ctx.time.tick >= 2
            && let Some(id) = self.actor
            && let Some(a) = ctx.actors.get_mut(id)
        {
            a.vel = Vec2::new(1.5, 0.0);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(48.0, 32.0));
    }
}

#[test]
fn engine_automatically_emits_actor_splash_and_wading_waves_with_zero_game_wiring() {
    let mut cfg = Config::new("auto-actor-waves");
    cfg.seed = 140;
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 32, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, |_| AutoActorWaveGame { actor: None }).unwrap();

    // Step through entry splash and subsequent horizontal wading.
    let mut saw_splash = false;
    let mut saw_wading = false;
    for _ in 0..20 {
        h.step();
        for w in h.engine.world.waves.iter() {
            if w.age == 0.0 && w.amplitude >= 1.2 {
                saw_splash = true;
            }
            if w.age == 0.0 && w.amplitude <= 1.2 && w.decay_ticks == 30.0 {
                saw_wading = true;
            }
        }
    }
    assert!(saw_splash, "the engine's tick must emit the wave of an actor's splash as it enters the water");
    assert!(saw_wading, "the engine's tick must emit the wake of an actor that wades");
}

#[cfg(not(debug_assertions))]
mod release_cost_budget {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }

    struct CountingAlloc;

    unsafe impl GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: CountingAlloc = CountingAlloc;

    #[test]
    fn wave_field_tick_with_64_active_impulses_is_zero_alloc_and_sub_microsecond() {
        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(32.0, 28.0), 16.0), 0.5);
        bubbles.set(2, BubbleShape::circle(Vec2::new(96.0, 28.0), 16.0), 0.0);

        let mut field = WaveField::new();
        for i in 0..MAX_WAVES {
            field.push(WaveImpulse {
                pos: Vec2::new((i as f32) * 3.0, 28.0),
                amplitude: 1.0 + (i % 4) as f32 * 0.5,
                speed: 1.25,
                wavelength: 12.0,
                radius: 32.0,
                age: 0.0,
                decay_ticks: 1_000_000.0,
                material: Material::Water.id(),
            });
        }
        assert_eq!(field.len(), MAX_WAVES);

        // Warm-up.
        for _ in 0..1_000 {
            field.tick(&bubbles);
        }

        const TICKS: usize = 10_000;
        let alloc_before = ALLOCATIONS.with(|c| c.get());
        let start = std::time::Instant::now();
        for _ in 0..TICKS {
            field.tick(&bubbles);
            std::hint::black_box(field.len());
        }
        let elapsed = start.elapsed();
        let alloc_after = ALLOCATIONS.with(|c| c.get());

        assert_eq!(field.len(), MAX_WAVES, "all 64 impulses must remain active across the benchmark");
        assert_eq!(
            alloc_after - alloc_before,
            0,
            "WaveField::tick with 64 active impulses must allocate nothing (allocated {})",
            alloc_after - alloc_before
        );
        let avg_us = elapsed.as_secs_f64() * 1e6 / TICKS as f64;
        println!("WaveField::tick (64 active impulses, 2 bubbles): {avg_us:.4} µs/tick over {TICKS} ticks");
        assert!(avg_us < 5.0, "WaveField::tick exceeded release budget: {avg_us:.4} µs/tick (budget < 5.0 µs)");
    }
}
