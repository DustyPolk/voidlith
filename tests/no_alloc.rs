//! Rule R4: recording a frame must not touch the heap once buffers are warm.
//! This covers the engine's own recording path. Submitting to the GPU goes
//! through wgpu, which allocates internally and is not counted here.
//!
//! Disabled under `dynamic-linking`: rustc resolves `#[global_allocator]` locally
//! inside the test binary while `libvoidlith_dylib` calls `libstd`'s default
//! allocator directly, so allocation counts inside engine crates would be missed.
#![cfg(not(feature = "dynamic-linking"))]

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::audio::{Audio, Bus, Fade, Mixer, VoiceId};
use voidlith::gfx::custom_material::MaterialId;
use voidlith::assets::pack_aux_alpha;
use voidlith::engine::tuning::TuneValue;
use voidlith::gfx::{DitherAnchor, DitherPattern, Feedback, Gi, ScreenFilters};
use voidlith::gfx::batch::StaticBatch;
use voidlith::gfx::custom::{Buf, PassId, Stage};
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::fog::{FogSettings, FogViewer};
use voidlith::gfx::font::{Align, FontId};
use voidlith::gfx::paint::{Paint, PaintMode};
use voidlith::gfx::particles::{Burst, BurstShape, ParticleKind, ParticleRamp, ParticleRampStop, Spawn};
use voidlith::gfx::primitives::RibbonPoint;
use voidlith::gfx::raster::{RasterPreset, RasterRow};
use voidlith::gfx::rich_text::RichTextStyle;
use voidlith::gfx::translucent::Blend;
use voidlith::input::InputLog;
use voidlith::sim::{FogMap, FrameArena, Pool, PushField, Rewind, Rope, RopeDraw, RopeStyle, StateHash, WaterSurface};
use voidlith::sim::actors::{Actors, MAX_SPLASHES};
use voidlith::sim::bubbles::{BubbleShape, BubbleVisual, Bubbles};
use voidlith::sim::fx::{BurstFx, FxPool};
use voidlith::sim::lights::{Lights, MAX_PLACED_LIGHTS};
use voidlith::sim::tween::tween;
use voidlith::sim::weather::{Climate, Readings, WeatherSim, WeatherState};
use voidlith::world::fields::Field;
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::world::solids::{MAX_CRUSHES, MAX_MOVING_SOLIDS, SolidPixel};
use voidlith::world::terrain::FragmentSettings;
use voidlith::world::tilemap::{MapObject, TileAnimation, TileFrame};
use voidlith::world::walk::WalkKind;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    /// Memory given back, for code that must not free either: the audio thread.
    static FREES: Cell<u64> = const { Cell::new(0) };
    /// Bytes taken and not given back, for a feature that must hold no memory once it is
    /// turned off again.
    static HELD: Cell<i64> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
        let _ = HELD.try_with(|c| c.set(c.get() + layout.size() as i64));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = FREES.try_with(|c| c.set(c.get() + 1));
        let _ = HELD.try_with(|c| c.set(c.get() - layout.size() as i64));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn recording_a_frame_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { max_sprites: 20_000, ..Default::default() }, 1).unwrap();
    let record = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(10.5, 20.25));
        for i in 0..10_000 {
            let p = Vec2::new((i % 300) as f32, (i / 300) as f32);
            let s = f.sprite(Sprite::WHITE, p).layer((i % 200) as u8).flip_x(i % 2 == 0).tint(Color::rgb8(200, 100, 50)).flash(Color::WHITE, 0.5);
            // A quarter of them in the translucent pass (SPEC 8.7), within its capacity.
            if i % 4 == 0 {
                s.translucent(Blend::Additive);
            }
        }
        for i in 0..40 {
            f.light(Light::point(Vec2::new(i as f32 * 8.0, 50.0), 40.0));
        }
        f.distort_ring(Vec2::ZERO, 20.0, 5.0, 3.0);
        f.text(Vec2::new(5.0, 5.0), "NO ALLOCATIONS HERE", Color::WHITE, 50);
        f.ui_text(Vec2::new(5.0, 5.0), "OR HERE", Color::WHITE);
    };
    record(&mut h.renderer); // warm-up
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..5 {
        record(&mut h.renderer);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "frame recording allocated {} times", after - before);
}

/// Paint stamps (SPEC.md section 13.2) go into a queue of fixed size; past it they are dropped.
#[test]
fn queuing_paint_stamps_does_not_allocate() {
    let mut h = Headless::new(GfxConfig::default(), 1).unwrap();
    h.renderer.paint(1, Paint::sprite(Sprite::WHITE, Vec2::ZERO));
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..5_000 {
        h.renderer.paint(1 + (i % 4) as u8, Paint::sprite(Sprite::WHITE, Vec2::new(i as f32, 0.0)).mode(PaintMode::Darken).flip_x(true));
    }
    h.renderer.clear_paint(2);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "queuing paint allocated {} times", after - before);
}

/// The simulation kit (SPEC.md section 15) takes its memory when it is made and none afterwards.
#[test]
fn the_simulation_kit_does_not_allocate_once_warm() {
    let mut pool: Pool<[f32; 4]> = Pool::new(256);
    let mut arena = FrameArena::new(4096);
    let mut ring: Rewind<Pool<[f32; 4]>> = Rewind::new(8);
    // One round of work, repeated below under the counter. The first rounds fill the ring.
    let mut round = |tick: u64| {
        let handles = arena.alloc_from_iter(64, (0..64).filter_map(|i| pool.insert([i as f32; 4]))).unwrap();
        let total: f32 = pool.iter().map(|(_, v)| v[0]).sum();
        for &h in handles.iter().step_by(2) {
            pool.remove(h);
        }
        ring.record(tick, &pool);
        if tick % 5 == 4 {
            ring.restore(tick - 2, &mut pool);
        }
        pool.retain(|_, v| v[0] < 32.0);
        let mut hash = StateHash::new();
        pool.hash_into(&mut hash);
        arena.reset();
        (total, hash.finish())
    };
    for tick in 0..20 {
        round(tick);
    }

    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 20..120 {
        round(tick);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "the simulation kit allocated {} times", after - before);
}

/// Materials that move (SPEC.md section 13.3), built in and defined by the game, move
/// without touching the heap.
#[test]
fn moving_materials_do_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(128, 96, Vec2::ZERO, 10);
    let oil = t.define_material(MaterialDef::new("oil", Phase::Liquid, 80)).unwrap();
    let grit = t.define_material(MaterialDef::new("grit", Phase::Powder, 150)).unwrap();
    t.fire.sparks = 0.5;
    t.generate_materials(|x, y| match (x, y) {
        (_, 95) => Some(([90, 80, 70, 255], Material::Rock)),
        (0..=30, 0..=40) => Some(([220, 190, 110, 255], Material::Sand)),
        (31..=60, 0..=40) => Some(([40, 110, 220, 255], Material::Water)),
        (61..=80, 0..=40) => Some(([60, 50, 30, 255], oil)),
        (81..=100, 0..=40) => Some(([150, 150, 150, 255], grit)),
        (101..=127, 60..=94) => Some(([120, 84, 50, 255], if x < 104 { Material::Fire } else { Material::Wood })),
        _ => None,
    });
    for tick in 0..10 {
        t.simulate(tick);
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 10..200 {
        t.simulate(tick);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "moving materials allocated {} times", after - before);
}

/// The sums of where the liquid went (SPEC 13.3), which push the fluid, are kept in the
/// table the terrain made with itself.
#[test]
fn flow_sums_do_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(256, 96, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 95) => Some(([90, 80, 70, 255], Material::Rock)),
        (0..=40, 20..) => Some(([40, 110, 220, 255], Material::Water)),
        (200.., 0..=10) => Some(([40, 110, 220, 255], Material::Water)),
        _ => None,
    });
    for tick in 0..10 {
        t.simulate(tick);
    }
    let before = ALLOCATIONS.with(|c| c.get());
    let mut pushed = 0i64;
    for tick in 10..120 {
        t.simulate(tick);
        pushed += t.events().flow().iter().map(|f| f.moves as i64).sum::<i64>();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(pushed > 0, "the water flowed");
    assert_eq!(after - before, 0, "the flow sums allocated {} times", after - before);
}

/// Pure-CPU terrain edits, undo, and repeated back-wall staging touch no memory once warm.
#[test]
fn cpu_terrain_edits_and_back_wall_restaging_do_not_allocate_once_warm() {
    let mut t = Terrain::new(96, 64, Vec2::ZERO, 10);
    t.keep_edits(1 << 14);
    t.generate_materials(|x, y| match (x, y) {
        (_, 48..) => Some(([100, 90, 80, 255], Material::Rock)),
        (20..=40, 10..=20) => Some(([220, 190, 110, 255], Material::Sand)),
        _ => None,
    });
    t.generate_back(|_, y| (y >= 20).then_some([60, 70, 80]));

    let round = |t: &mut Terrain, tick: u64| {
        let mark = t.edit_mark();
        t.carve_circle(Vec2::new(48.0, 52.0), 4.0, |_| {});
        t.paint_circle(Vec2::new(48.0, 52.0), 3.0, [110, 100, 90, 255]);
        t.scorch_circle(Vec2::new(48.0, 52.0), 3.0, 0.3);
        t.generate_back(|_, y| (y >= 20 + (tick as u32 % 8)).then_some([60, 70, 80]));
        t.simulate(tick);
        assert!(t.undo_edits(mark));
    };
    round(&mut t, 0);

    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 1..40 {
        round(&mut t, tick);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "pure-CPU terrain edits allocated {} times", after - before);
}

/// Heat, moisture and charge (SPEC.md section 13.3) take chunks from a pool made with the
/// terrain: taking, giving back and being refused touch no memory.
#[test]
fn heat_moisture_and_charge_do_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(256, 128, Vec2::ZERO, 10);
    t.set_field_capacity(40);
    let round = |t: &mut Terrain, n: i32| {
        // Values in 64 regions, more than the pool holds, then all back to rest.
        for i in 0..64 {
            let (x, y) = ((i % 16) * 16 + n % 16, (i / 16) * 16 + n % 7);
            t.fields.set(Field::Heat, x, y, 100);
            t.fields.set(Field::Charge, x, y, 3);
        }
        for i in 0..64 {
            let (x, y) = ((i % 16) * 16 + n % 16, (i / 16) * 16 + n % 7);
            t.fields.set(Field::Heat, x, y, 7);
            t.fields.set(Field::Charge, x, y, 0);
        }
    };
    round(t, 0);
    let before = ALLOCATIONS.with(|c| c.get());
    for n in 1..50 {
        round(t, n);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "heat and charge allocated {} times", after - before);
    assert!(t.fields.refused() > 0, "the pool was too small on purpose");
    assert_eq!(t.fields.regions_in_use(), 0);
}

/// Heat flowing (SPEC.md section 13.3) through rock and air, spreading into new chunks and
/// giving them back, touches no memory.
#[test]
fn heat_flowing_does_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(256, 128, Vec2::ZERO, 10);
    t.generate(|_, y| (y > 64).then_some([90, 80, 70, 255]));
    let mut tick = 0;
    let mut run = |t: &mut Terrain, ticks: u64| {
        for _ in 0..ticks {
            t.fields.set(Field::Heat, 128, 64, 250);
            t.simulate(tick);
            tick += 1;
        }
    };
    run(t, 20);
    let before = ALLOCATIONS.with(|c| c.get());
    run(t, 300);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "heat allocated {} times", after - before);
    assert!(t.fields.regions_in_use() > 2, "the heat spread into new chunks");
}

/// Heat flowing on several threads (SPEC.md section 13.3): a heat step with chunks enough to
/// hand some to other threads touches no memory on the thread that calls it. Whether helpers
/// take chunks here depends on the machine and on the tests beside it, which share the
/// process's helpers; `tests/heat_threads.rs`, alone in its binary, proves that they do and
/// counts their allocations too.
#[test]
fn heat_on_several_threads_does_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(1024, 512, Vec2::ZERO, 10);
    t.generate(|_, y| (y > 256).then_some([90, 80, 70, 255]));
    let mut tick = 0;
    let mut run = |t: &mut Terrain, ticks: u64| {
        for _ in 0..ticks {
            for x in (8..1024).step_by(16) {
                t.fields.set(Field::Heat, x, 256, 250);
            }
            t.simulate(tick);
            tick += 1;
        }
    };
    run(t, 20);
    let before = ALLOCATIONS.with(|c| c.get());
    run(t, 300);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "heat on several threads allocated {} times", after - before);
    assert!(t.fields.regions_in_use() > 128, "{} chunks in use", t.fields.regions_in_use());
}

#[test]
fn split_recording_does_not_allocate() {
    use std::sync::atomic::{AtomicU64, Ordering};
    thread_local! {
        static SEEN: Cell<Option<u64>> = const { Cell::new(None) };
    }
    static ON_HELPERS: AtomicU64 = AtomicU64::new(0);
    let mut h = Headless::new(GfxConfig { max_sprites: 60_000, record_threads: 8, ..Default::default() }, 1).unwrap();
    let caller = std::thread::current().id();
    let record = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.split_sprites(40_000, 1, |i, w| {
            if std::thread::current().id() != caller {
                let now = ALLOCATIONS.with(|c| c.get());
                if let Some(then) = SEEN.with(|s| s.replace(Some(now))) {
                    ON_HELPERS.fetch_add(now - then, Ordering::Relaxed);
                }
            }
            let s = w.sprite(Sprite::WHITE, Vec2::new((i % 300) as f32, (i / 300) as f32)).layer((i % 200) as u8);
            let s = if i % 3 == 0 { s.tint(Color::rgb8(200, 100, 50)) } else { s };
            let s = if i % 101 == 0 { s.silhouette(Color::WHITE) } else { s };
            if i % 4 == 0 {
                s.translucent(Blend::Additive);
            }
        });
    };
    record(&mut h.renderer);
    h.render();
    record(&mut h.renderer);
    let (before, helpers) = (ALLOCATIONS.with(|c| c.get()), ON_HELPERS.load(Ordering::Relaxed));
    for _ in 0..20 {
        record(&mut h.renderer);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "split recording allocated {} times on the calling thread", after - before);
    assert_eq!(ON_HELPERS.load(Ordering::Relaxed) - helpers, 0, "split recording allocated on a helper");
}

/// Heat that moves with matter, and the changes heat brings (SPEC.md section 13.3, item): hot sand falling through cold water, the water boiling to steam that rises and
/// condenses, touch no memory.
#[test]
fn heat_moving_with_matter_and_changing_it_does_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(128, 128, Vec2::ZERO, 10);
    let pour = |t: &mut Terrain| {
        t.generate_materials(|x, y| match (x, y) {
            (_, 120..) | (0 | 127, _) => Some(([90, 80, 70, 255], Material::Rock)),
            (40..80, 20..40) => Some(([220, 190, 110, 255], Material::Sand)),
            (1..127, 90..120) => Some(([40, 110, 220, 255], Material::Water)),
            _ => None,
        });
        for y in 20..40 {
            for x in 40..80 {
                t.fields.set(Field::Heat, x, y, 120);
            }
        }
    };
    pour(t);
    for tick in 0..300 {
        t.simulate(tick);
    }
    pour(t);
    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 0..300 {
        t.simulate(tick);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "heat moving with matter allocated {} times", after - before);
}

/// A discharge into a pool, its charge fading and the arcs it gives off (SPEC.md section
/// 13.3), touch no memory.
#[test]
fn discharging_does_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(256, 128, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 120..) | (0 | 255, _) => Some(([90, 80, 70, 255], Material::Rock)),
        (1..255, 80..120) => Some(([40, 110, 220, 255], Material::Water)),
        _ => None,
    });
    t.current.arcs = 0.5;
    let run = |t: &mut Terrain, from: u64| {
        for tick in from..from + 100 {
            if tick % 10 == 0 {
                t.discharge(Vec2::new(20.5, 90.5), 255);
            }
            t.simulate(tick);
        }
    };
    run(t, 0);
    let before = ALLOCATIONS.with(|c| c.get());
    run(t, 100);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "discharging allocated {} times", after - before);
}

/// Blasts, the pixels they throw flying and landing, and a chain of powder going off
/// (SPEC.md section 13.3), touch no memory.
#[test]
fn explosions_and_thrown_matter_do_not_allocate() {
    let mut world = World::new();
    let t = world.create_terrain(256, 128, Vec2::ZERO, 10);
    let ground = |x: u32, y: u32| match (x, y) {
        (_, 120..) => Some(([90, 80, 70, 255], Material::Rock)),
        (0..120, 80..120) => Some(([220, 190, 110, 255], Material::Sand)),
        (120..250, 100..120) => Some(([40, 110, 220, 255], Material::Water)),
        (0..250, 79) => Some(([58, 56, 62, 255], Material::Powder)),
        _ => None,
    };
    t.generate_materials(ground);
    let run = |t: &mut Terrain, from: u64| {
        let (mut thrown, mut blasts) = (0, 0);
        for tick in from..from + 150 {
            if tick % 50 == 0 {
                thrown += t.explode(Vec2::new(60.5 + (tick % 100) as f32, 82.5), 8.0, 80, |_| {});
                t.ignite_circle(Vec2::new(1.0, 79.5), 2.0);
            }
            t.simulate(tick);
            blasts += t.blasts().len();
        }
        (thrown, blasts)
    };
    run(t, 0);
    t.generate_materials(ground);
    let before = ALLOCATIONS.with(|c| c.get());
    let (thrown, blasts) = run(t, 150);
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(thrown > 100 && blasts > 10, "blasts threw {thrown} pixels and powder went off {blasts} times");
    assert_eq!(after - before, 0, "blasts allocated {} times", after - before);
}

/// The weather driver (SPEC.md section 15.5), off and through storms with lightning and
/// thunder, touches no memory.
#[test]
fn the_weather_does_not_allocate() {
    let mut w = WeatherSim::new(3);
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..10_000 {
        w.step(60);
    }
    w.set_climate(Climate::stormy());
    w.force(WeatherState::Storm, 60);
    let mut events = 0;
    for _ in 0..100_000 {
        w.step(60);
        events += w.events().len();
    }
    w.strike(Vec2::new(1.0, 2.0));
    w.advance(1000, 60);
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(events > 50, "the storm raised events: {events}");
    assert_eq!(after - before, 0, "the weather allocated {} times", after - before);
}

/// What the weather does to the renderer each tick (SPEC.md section 15.5): the rain
/// probes with steam on hot ground and the water and wet they leave, the look with rain,
/// drips and debris, and ground strikes
/// with their bolt and flash, touch no memory once warm.
#[test]
fn the_weather_in_the_renderer_does_not_allocate_once_warm() {
    let mut h = Headless::new(GfxConfig { virtual_size: (320, 180), max_particles: 16_384, ..Default::default() }, 1).unwrap();
    let t = h.world.create_terrain(960, 256, Vec2::new(-320.0, 0.0), 10);
    // A floor, part of it hot, and a comb of roofs with eaves.
    t.generate_materials(|x, y| ((y >= 200) || (x % 40 < 24 && (120..124).contains(&y))).then_some(([100, 92, 84, 255], Material::Rock)));
    for x in (0..960).step_by(8) {
        t.heat_circle(Vec2::new(x as f32 - 320.0, 201.0), 3.0, 150);
    }
    let storm = Readings { cover: 1.0, rain: 1.0, storm: 1.0, wind: Vec2::new(2.5, 0.0), gust: 1.0, wetness: 1.0, cold: 0.0 };
    let focus = Vec2::new(160.0, 90.0);
    let mut weather = WeatherSim::new(1);
    weather.set(storm);
    let view_w = h.renderer.virtual_size().x;
    let mut fx = FxPool::new();
    let mut tick = |r: &mut Renderer, world: &mut World, w: &mut WeatherSim, n: u64| {
        (r.settings.wind, r.settings.gust) = (storm.wind, storm.gust);
        w.rain_probes(world, &storm, focus, view_w, n);
        w.rain_on_world(world, &storm, focus, view_w, n);
        std::hint::black_box(w.rain_water());
        if n.is_multiple_of(60) {
            let at = w.ground_strike(world, Vec2::new(100.0 + (n % 7) as f32 * 30.0, 0.0));
            if let Some(at) = at {
                r.lightning(at, true, n);
            }
        }
        r.present_weather(world, w, n, &mut fx);
    };
    for n in 0..240 {
        tick(&mut h.renderer, &mut h.world, &mut weather, n);
        let mut f = h.renderer.begin_frame();
        f.camera(focus);
        h.render();
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for n in 240..600 {
        tick(&mut h.renderer, &mut h.world, &mut weather, n);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(h.renderer.effects_spawned() > 0 || h.renderer.weather_look.spawned() > 0);
    assert_eq!(after - before, 0, "the weather allocated {} times in the renderer", after - before);
}

/// Pure-CPU `WeatherLook` presentation behind `ParticleSink` (SPEC.md section 15.5)
/// allocates nothing once warm, with zero GPU initialization.
#[test]
fn weather_look_does_not_allocate_once_warm_without_gpu() {
    use voidlith::gfx::particles::{ParticleKind, Spawn};
    use voidlith::world::weather_look::{WeatherLook, WeatherView};
    use voidlith_sim::types::ParticleSink;

    struct CountingSink(u32);
    impl ParticleSink for CountingSink {
        fn set_kind(&mut self, _id: u8, _kind: ParticleKind) {}
        fn spawn(&mut self, _s: Spawn) {
            self.0 += 1;
        }
    }

    let mut world = World::new();
    let t = world.create_terrain(960, 256, Vec2::new(-320.0, 0.0), 10);
    t.generate_materials(|x, y| ((y >= 200) || (x % 40 < 24 && (120..124).contains(&y))).then_some(([100, 92, 84, 255], Material::Rock)));
    for x in (0..960).step_by(8) {
        t.heat_circle(Vec2::new(x as f32 - 320.0, 201.0), 3.0, 150);
    }
    let storm = Readings { cover: 1.0, rain: 1.0, storm: 1.0, wind: Vec2::new(2.5, 0.0), gust: 1.0, wetness: 1.0, cold: 0.0 };
    let focus = Vec2::new(160.0, 90.0);
    let view = WeatherView::from_camera(focus, (320, 180), 8, 60.0);
    let mut settings = Settings::default();
    (settings.wind, settings.gust) = (storm.wind, storm.gust);
    let mut weather = WeatherSim::new(1);
    weather.set(storm);
    let mut look = WeatherLook::default();
    let mut sink = CountingSink(0);

    let step = |look: &mut WeatherLook, world: &mut World, weather: &mut WeatherSim, sink: &mut CountingSink, n: u64| {
        weather.rain_probes(world, &storm, focus, 320.0, n);
        weather.rain_on_world(world, &storm, focus, 320.0, n);
        if n.is_multiple_of(60)
            && let Some(at) = weather.ground_strike(world, Vec2::new(100.0 + (n % 7) as f32 * 30.0, 0.0))
        {
            look.lightning(at, true, n, view, &settings, sink);
        }
        look.present(world, weather, n, view, &settings, sink);
    };

    for n in 0..120 {
        step(&mut look, &mut world, &mut weather, &mut sink, n);
    }
    let spawns_before = sink.0;
    let before = ALLOCATIONS.with(|c| c.get());
    for n in 120..480 {
        step(&mut look, &mut world, &mut weather, &mut sink, n);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(sink.0 > spawns_before, "expected weather particles to spawn in steady state");
    assert_eq!(after - before, 0, "WeatherLook allocated {} times in steady state", after - before);
}

/// Recording input keeps to the room it was given (SPEC.md section 16.1).
#[test]
fn recording_input_does_not_allocate_within_its_capacity() {
    let mut log = InputLog::with_capacity(1024);
    let frame = Input::default().frame();
    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 0..1024 {
        log.record(tick, 1, frame);
    }
    // Turning back and going on reuses the same memory.
    for tick in 500..1024 {
        log.record(tick, 1, frame);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!((after - before, log.len()), (0, 1024), "the input log allocated {} times", after - before);
}

/// Steady-state ticks with no typed text allocate nothing across `Input`, `InputLog`,
/// replay, and `TextField` (Rule R4/R9, SPEC.md section 16.1).
#[test]
fn idle_typed_text_and_text_field_do_not_allocate() {
    use voidlith::input::TextField;
    let mut input = Input::default();
    let mut log = InputLog::with_capacity(512);
    let mut field = TextField::with_max_chars(32);
    field.set_text("Ünï 名前");
    for tick in 0..16u64 {
        input.begin_tick();
        let _ = field.update(&input);
        log.record(tick, 1, input.frame());
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for tick in 16..512u64 {
        input.begin_tick();
        assert!(!field.update(&input));
        assert_eq!(input.text(), "");
        assert_eq!(input.composing(), None);
        log.record(tick, 1, input.frame());
        if !input.text().is_empty() {
            log.record_text(tick, input.text());
        }
    }
    let mut replay = Input::default();
    for tick in 0..512u64 {
        let frame = log.get(tick).unwrap();
        replay.set_frame_with_text(frame, log.text_at(tick));
        assert!(!field.update(&replay));
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "idle typed text path allocated {} times", after - before);
}

fn streamed_sounds() -> Vec<Sound> {
    let files = if cfg!(feature = "ogg") { &["chord.ogg", "sides.ogg"][..] } else { &[] };
    files.iter().map(|file| Sound::load_stream(format!("{}/tests/assets/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()).collect()
}

/// The mixer runs on the audio thread, where taking or giving back memory can make sound
/// stutter (SPEC.md section 16.2). Starting sounds, stopping them, pausing them, running
/// out of voices, sounds ending and rendering must do neither, for sounds from samples,
/// streamed sounds, chip voices and songs alike, a song's seeks included.
#[test]
fn the_mixer_neither_allocates_nor_frees_while_it_plays() {
    use voidlith::audio::{Command, Envelope, Feeder, MAX_VOICES, Tone};
    let mut sounds: Vec<Sound> = [50usize, 700, 40_000].iter().map(|&n| Sound::from_samples(44_100, 1 + n % 2, vec![0.25; n * 2]).unwrap()).collect();
    sounds.extend(streamed_sounds());
    let tones = [Tone::pulse(0.25), Tone::triangle(), Tone::noise(9_000.0), Tone::short_noise(2_000.0)].map(Sound::tone);
    let envelope = Envelope { attack: 0.002, decay: 0.01, sustain: 0.6, release: 0.03 };
    let song = voidlith::audio::Song::parse(include_str!("../examples/assets/tunes/caves.tune"), &voidlith::audio::Audio::silent()).unwrap();
    let mut mixer = Mixer::new(48_000);
    let mut feeder = Feeder::new();
    let mut out = vec![0.0f32; 1024];
    // What the game thread does with ended sounds: take them and let go of them. The game
    // still holds each sound, so letting go frees nothing.
    let (mut handed_back, mut most, mut streams) = (0, 0, 0);

    let (mut allocations, mut frees) = (0, 0);
    for round in 0..400u64 {
        // Four new sounds a round: more than end, so voices run out and the oldest are replaced.
        let plays = [0, 1, 2, 3].map(|n| {
            let mut play = Play::new(&sounds[((round + n) % sounds.len() as u64) as usize]).volume(0.3).pan(-0.5).pitch(1.5).looped(round % 9 == 0).reverb(n as f32 * 0.5 - 0.5);
            // Now and then a sound with a loop point that fades in, as music does.
            if round % 7 == 3 {
                play = play.loop_between(10, 40).fade_in(0.01);
            }
            if round % 11 == 5 && n == 2 {
                play = play.fade_in(0.02).fade_curve(Fade::EqualPower);
            }
            feeder.play(VoiceId(round * 4 + n), play)
        });
        let chip = VoiceId(1_000_000 + round);
        let mut note = Play::new(&tones[(round % 4) as usize]).volume(0.2).note(40.0 + (round % 50) as f32);
        note = if round % 2 == 0 { note.hold(0.01) } else { note.looped(true).envelope(envelope) };
        let sample = (round % 3 == 0).then(|| Play::new(&sounds[2]).note(67.0).envelope(envelope).hold(0.02));
        let sung = VoiceId(3_000_000 + round / 20);
        let song_play = (round % 20 == 0).then(|| Play::new(song.sound()).bus(Bus::Music));
        feeder.fill();
        streams += plays.iter().filter(|play| matches!(play, Command::Play { play, .. } if play.is_streamed())).count();

        let before = (ALLOCATIONS.with(|c| c.get()), FREES.with(|c| c.get()));
        for play in plays {
            mixer.apply(play);
        }
        mixer.apply(Command::play(chip, note).unwrap());
        if let Some(play) = sample {
            mixer.apply(Command::play(VoiceId(2_000_000 + round), play).unwrap());
        }
        if let Some(play) = song_play {
            mixer.apply(Command::Stop { id: VoiceId(sung.0 - 1) });
            mixer.apply(Command::play(sung, play).unwrap());
        }
        mixer.apply(Command::Seek { id: sung, frame: round * 7_919 % 2_000_000 });
        mixer.apply(Command::Pause { id: sung, on: round % 6 == 5 });
        mixer.apply(Command::SetPitch { id: chip, pitch: 1.0 + (round % 5) as f32 * 0.25 });
        mixer.apply(Command::Stop { id: VoiceId(1_000_000 + round.saturating_sub(3)) });
        mixer.apply(Command::Stop { id: VoiceId(1_000_000 + round.saturating_sub(4)) });
        mixer.apply(Command::FadeOut { id: VoiceId(round * 4 + 3), seconds: 5.0, curve: if round % 2 == 0 { Fade::Linear } else { Fade::EqualPower } });
        mixer.apply(Command::Stop { id: VoiceId(round * 4) });
        mixer.apply(Command::SetVolume { id: VoiceId(round * 4 + 1), volume: 0.1 });
        mixer.apply(Command::SetPitch { id: VoiceId(round * 4 + 2), pitch: 0.7 });
        mixer.apply(Command::SetLowpass { id: VoiceId(round * 4 + 1), cutoff: 300.0 + (round % 7) as f32 * 900.0 });
        mixer.apply(Command::BusVolume { bus: Bus::Effects, volume: 0.5 + (round % 2) as f32 * 0.5 });
        mixer.apply(Command::SetReverbSend { id: VoiceId(round * 4 + 1), send: (round % 5) as f32 * 0.5 - 1.0 });
        mixer.apply(Command::SetReverbSend { id: VoiceId(round * 4 + 2), send: (round % 3) as f32 - 1.0 });
        mixer.apply(Command::BusReverb { bus: Bus::Music, send: (round % 4) as f32 * 0.3 });
        // Pausing comes and goes: one voice, the bus, and everything.
        mixer.apply(Command::Pause { id: VoiceId(round * 4 + 2), on: round % 3 == 0 });
        mixer.apply(Command::PauseBus { bus: Bus::Effects, on: round % 5 < 2 });
        mixer.apply(Command::PauseAll { on: round % 40 >= 30 });
        // The reverb comes and goes, and changes its length.
        mixer.apply(Command::Reverb { amount: if round % 60 < 40 { 0.3 } else { 0.0 }, seconds: 0.4 + (round % 5) as f32 * 0.3 });
        if round % 50 == 49 {
            mixer.apply(Command::StopBus { bus: Bus::Effects });
        }
        most = most.max(mixer.active());
        mixer.render(&mut out);
        handed_back += mixer.take_retired().count();
        allocations += ALLOCATIONS.with(|c| c.get()) - before.0;
        frees += FREES.with(|c| c.get()) - before.1;
    }
    assert_eq!((allocations, frees), (0, 0), "the mixer allocated {allocations} times and freed {frees} times");
    assert!(most == MAX_VOICES && handed_back > 1000, "at most {most} voices, {handed_back} sounds handed back");
    assert!(out.iter().any(|&s| s != 0.0));
    if cfg!(feature = "ogg") {
        assert!(streams >= 600 && feeder.streams() > 0 && mixer.underruns() == 0, "{streams} streamed voices, {} underruns", mixer.underruns());
    }
}

/// The same for the whole audio side of a running game: commands arriving through the
/// queue, mixing, and ended sounds handed back through the other queue.
#[test]
fn the_audio_thread_side_neither_allocates_nor_frees() {
    let sounds: Vec<Sound> = [60usize, 900].iter().map(|&n| Sound::from_samples(44_100, 1, vec![0.25; n]).unwrap()).collect();
    let streamed = streamed_sounds();
    let (mut audio, mut output) = Audio::offline(48_000);
    let mut out = vec![0.0f32; 1024];
    let (mut heard, mut most_streams) = (false, 0);
    for round in 0..300u64 {
        // The game thread's part: not counted. It may allocate; the audio thread may not.
        let voice = audio.play(Play::new(&sounds[(round % 2) as usize]).volume(0.4).looped(round % 11 == 0));
        audio.play(&sounds[0]);
        audio.set_pitch(voice, 1.3);
        audio.set_reverb_send(voice, (round % 3) as f32 - 1.0);
        if round % 7 == 0 {
            audio.stop(voice);
        }
        if let Some(sound) = streamed.get((round % 2) as usize) {
            if round % 20 == 0 {
                audio.play_music(Play::new(sound).loop_between(500, 6_000 - round as usize * 10), 0.05);
            }
            if round % 13 == 5 {
                let once = audio.play(Play::new(sound).pitch(3.0));
                if round % 2 == 0 {
                    audio.fade_out(once, 0.01);
                }
            }
            match round % 16 {
                6 => audio.pause_bus(Bus::Music),
                9 => audio.resume_bus(Bus::Music),
                _ => {}
            }
        }
        audio.update();
        most_streams = most_streams.max(audio.streams());

        let (allocations, frees) = (ALLOCATIONS.with(|c| c.get()), FREES.with(|c| c.get()));
        output.render(&mut out);
        let (allocations, frees) = (ALLOCATIONS.with(|c| c.get()) - allocations, FREES.with(|c| c.get()) - frees);
        assert_eq!((allocations, frees), (0, 0), "round {round}: the audio side allocated {allocations} times and freed {frees} times");
        heard |= out.iter().any(|&s| s != 0.0);
    }
    assert!(heard && audio.dropped_commands() == 0);
    if cfg!(feature = "ogg") {
        assert!(most_streams >= 2 && output.mixer().underruns() == 0, "{most_streams} streams at once, {} underruns", output.mixer().underruns());
    }
}

/// Setting actors alight and putting them out queues events in memory set aside at the
/// start (SPEC.md section 15.4).
#[test]
fn setting_actors_alight_and_putting_them_out_does_not_allocate() {
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    let ids: Vec<ActorId> = (0..100).map(|i| h.engine.actors.spawn(Actor { flammability: 0.5, ..Actor::at(Vec2::new(i as f32, 0.0)) }).unwrap()).collect();
    let before = ALLOCATIONS.with(|c| c.get());
    for round in 0..4u32 {
        for &id in &ids {
            h.engine.actors.ignite(id, 100 + round);
        }
        let burning = h.engine.actors.burning().count();
        for &id in &ids {
            h.engine.actors.extinguish(id);
        }
        assert_eq!(burning, 100);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "allocated {} times", after - before);
}

/// Hearing (SPEC 15.4): a tick's 64 noises heard by 100 actors through a wall, the
/// events queued, allocates nothing once the queue has held as many.
#[test]
fn hearing_noises_does_not_allocate() {
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.world.create_terrain(256, 64, Vec2::ZERO, 10).generate(|x, _| (120..136).contains(&x).then_some([90, 80, 70, 255]));
    for i in 0..100 {
        h.engine.actors.spawn(Actor { hearing: 0.1, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(i as f32 * 2.5, 40.0)) }).unwrap();
    }
    let hear = |h: &mut voidlith::headless::HeadlessGame<Empty>| {
        for i in 0..64 {
            assert!(h.engine.actors.noises.make(Vec2::new(i as f32 * 4.0, 30.0), 5.0));
        }
        let sim = &mut h.engine.sim;
        sim.actors.hear(&sim.world, 0.2, [0.8].into_iter(), 60);
    };
    hear(&mut h);
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..8 {
        hear(&mut h);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(!h.engine.actors.sensed().is_empty());
    assert_eq!(after - before, 0, "allocated {} times", after - before);
}

/// Splashes (SPEC 15.4): 100 actors that cross a liquid surface every tick, more than the list
/// holds, allocate nothing once the list has held as many.
#[test]
fn reporting_splashes_does_not_allocate() {
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 40).then_some(([40, 110, 220, 255], Material::Water)));
    let ids: Vec<ActorId> = (0..100).map(|_| h.engine.actors.spawn(Actor { gravity: 0.0, collides: false, half_width: 2.0, height: 6.0, ..Actor::at(Vec2::new(48.0, 20.0)) }).unwrap()).collect();
    let cross = |h: &mut voidlith::headless::HeadlessGame<Empty>, y: f32| {
        for &id in &ids {
            h.engine.actors.get_mut(id).unwrap().pos.y = y;
        }
        let sim = &mut h.engine.sim;
        sim.actors.clear_splashes();
        sim.actors.sense(&sim.world, 0.0, &mut sim.rng);
    };
    cross(&mut h, 20.0);
    cross(&mut h, 50.0);
    cross(&mut h, 20.0);
    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..16 {
        cross(&mut h, if i % 2 == 0 { 50.0 } else { 20.0 });
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(h.engine.actors.splashes().len(), MAX_SPLASHES);
    assert!(h.engine.actors.dropped_splashes() > 0);
    assert_eq!(after - before, 0, "allocated {} times", after - before);
}

/// Paths (SPEC 15.6): a search, and flow fields made anew and read, allocate
/// nothing once the first of each has sized their memory.
#[test]
fn finding_paths_does_not_allocate() {
    let mut h = Headless::new(GfxConfig::default(), 1).unwrap();
    h.world.create_terrain(256, 128, Vec2::ZERO, 10).generate(|x, y| ((120..128).contains(&x) && y > 24).then_some([90, 80, 70, 255]));
    h.world.enable_walk_map(&[WalkKind::new(8.0, 8.0)]);
    let run = |world: &World, i: u32| {
        let paths = world.paths().unwrap();
        assert!(paths.find(0, Vec2::new(40.0, 100.0), Vec2::new(200.0, 100.0)).is_some());
        // Eight targets in turn, more than the four fields kept: each is made anew.
        let flow = paths.toward(0, Vec2::new(200.0 + (i % 8) as f32 * 4.0, 100.0)).unwrap();
        assert!(flow.next(Vec2::new(40.0, 100.0)).is_some());
    };
    for i in 0..8 {
        run(&h.world, i);
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..16 {
        run(&h.world, i);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "allocated {} times", after - before);
}

/// The tuning panel (SPEC 18.4) open and warm, with its groups unfolded and the mouse moving
/// over it and dragging a slider, allocates nothing. `Engine::advance`, where it takes its
/// input, allocates nothing at all. A whole frame through `HeadlessGame::step` allocates in
/// wgpu as it submits the passes, which this counter sees too, and no more often with the panel
/// open than closed. wgpu now and then allocates more while other tests use the GPU, so runs of
/// 60 frames open and closed take turns and the least of each is compared. The game draws one
/// rectangle on the debug layer so that the debug pass runs in both, and with Lua an actor
/// reads a tuned value every tick (SPEC 18.4).
#[cfg(feature = "debug-overlay")]
#[test]
fn the_tuning_panel_open_and_warm_does_not_allocate() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Marked;
    impl Marked {
        fn init(_ctx: &mut Ctx) -> Self {
            #[cfg(feature = "lua")]
            {
                _ctx.scripts.load_source("tuned", "return { update = function(self) self.height = tune('marked.height', 4, 1, 8) end }").unwrap();
                _ctx.spawn_scripted("tuned", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
            }
            Marked
        }
    }

    impl Game for Marked {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.debug_rect(Vec2::ZERO, Vec2::splat(4.0), Color::WHITE);
        }
    }
    fn counted(h: &mut HeadlessGame<Marked>) -> (u64, u64) {
        let (mut frame, mut advance) = (0, 0);
        for i in 0..90 {
            let at = h.engine.tune_widget_rect("debug_speed").map_or(Vec2::new(1000.0, 100.0), |b| b.centre() - Vec2::new((i % 30) as f32, 0.0));
            h.engine.input.mouse_window = at;
            h.engine.input.set_mouse_button(MouseButton::Left, i % 30 < 20);
            let before = ALLOCATIONS.with(|c| c.get());
            h.engine.advance(1.0 / 60.0);
            let ticked = ALLOCATIONS.with(|c| c.get());
            h.render();
            if i >= 30 {
                (frame, advance) = (frame + ALLOCATIONS.with(|c| c.get()) - before, advance + ticked - before);
            }
        }
        (frame, advance)
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Marked::init).unwrap();
    h.engine.set_tune_panel(true);
    h.step();
    for group in ["view", "debug"] {
        let heading = h.engine.tune_widget_rect(group).unwrap().centre();
        h.engine.input.mouse_window = heading;
        h.engine.input.set_mouse_button(MouseButton::Left, true);
        h.step();
        h.engine.input.set_mouse_button(MouseButton::Left, false);
        h.step();
    }
    for _ in 0..180 {
        h.step();
    }
    let (mut closed, mut open) = ((u64::MAX, 0), (u64::MAX, 0));
    for _ in 0..4 {
        for (shown, least) in [(false, &mut closed), (true, &mut open)] {
            h.engine.set_tune_panel(shown);
            let (frame, advance) = counted(&mut h);
            *least = (least.0.min(frame), least.1.max(advance));
        }
    }
    eprintln!("allocations in 60 frames (all, in advance): closed {closed:?}, open {open:?}");
    assert!(h.engine.timeline.controls.speed < 1.0, "the slider was dragged");
    #[cfg(feature = "lua")]
    assert_eq!(h.engine.tuning.get("marked.height"), Some(TuneValue::Number(4.0)), "the actor read its tuned value");
    assert_eq!((closed.1, open.1), (0, 0), "advance allocated");
    assert!(open.0 <= closed.0, "opening the panel added {} allocations in 60 frames", open.0 - closed.0);
}

/// The stats overlay's graph and error panel (SPEC 18) record their rectangles and text into a
/// frame, warm, without touching the heap: the 240 columns of both series, copied out of their
/// rings, and eight lines of errors read from the four sinks past their marks, the rest counted.
#[cfg(feature = "debug-overlay")]
#[test]
fn recording_a_frame_with_the_graph_and_panel_does_not_allocate() {
    use voidlith::engine::debug_panels::{ErrorPanel, GraphSeries, Lines, draw_frame_graph};
    use voidlith::engine::TimeRing;
    use voidlith_sim::error_sink::{ErrorSink, Overflow};
    let mut h = Headless::new(GfxConfig { max_debug: 8_192, ..Default::default() }, 1).unwrap();
    let font = h.renderer.small_font();
    let (mut cpu, mut gpu) = (TimeRing::default(), TimeRing::default());
    for i in 0..400 {
        cpu.push(8.0 + (i % 37) as f32);
        gpu.push((i % 11) as f32 * 0.5);
    }
    let mut sinks: [ErrorSink; 4] = std::array::from_fn(|_| ErrorSink::new(64, Overflow::DropNew));
    for (n, sink) in sinks.iter_mut().enumerate() {
        for i in 0..5 {
            sink.push(format!("source {n} failed on file number {i}: a message long enough to show in a row of the panel"));
        }
    }
    let mut panel = ErrorPanel::default();
    let mut lines = Lines::new();
    let record = |r: &mut Renderer, panel: &mut ErrorPanel, lines: &mut Lines| {
        let mut f = r.begin_frame();
        f.camera(Vec2::ZERO);
        let series = GraphSeries::collect(&cpu, &gpu);
        let below = draw_frame_graph(&mut f, font, Vec2::new(8.0, 200.0), &series);
        panel.gather([&sinks[0], &sinks[1], &sinks[2], &sinks[3]], lines);
        panel.draw(&mut f, font, Vec2::new(8.0, below + 4.0), lines);
    };
    record(&mut h.renderer, &mut panel, &mut lines);
    h.render();
    assert!(panel.button.is_some(), "twenty errors, so the panel is drawn");

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..5 {
        record(&mut h.renderer, &mut panel, &mut lines);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "recording the graph and the panel allocated {} times", after - before);
    assert_eq!(h.renderer.dropped(), 0);
}

/// The Object Editor's tab (SPEC 18.7) open and warm over a level, picking and dragging an
/// object that comes to rest where it was, so that nothing is written, allocates nothing: a
/// frame no more often than with the panel closed, `advance` never (rule R4). Closed, the tab
/// costs nothing (rule R9): it is not looked at. Measured as the panel above is.
#[cfg(all(feature = "debug-overlay", feature = "tiled"))]
#[test]
fn the_object_editor_tab_open_and_warm_does_not_allocate() {
    use voidlith::engine::tuning::TuneTab;
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct InCave;
    impl InCave {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = false;
            ctx.enter_level("tests/assets/tiled/levels/cave.tmj", "").unwrap();
            InCave
        }
    }
    impl Game for InCave {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(64.0, 48.0));
            frame.debug_rect(Vec2::ZERO, Vec2::splat(4.0), Color::WHITE);
        }
    }
    let window_of = |h: &HeadlessGame<InCave>, at: Vec2| {
        let origin = h.engine.renderer.window_to_world(Vec2::ZERO);
        (at - origin) / (h.engine.renderer.window_to_world(Vec2::ONE) - origin)
    };
    // 60 frames of gestures on the lamp, a point light at (64, 16) on the 8-pixel grid: a press,
    // a drag of up to 3 pixels away and back, and a release where it was.
    let counted = |h: &mut HeadlessGame<InCave>| {
        let (mut frame, mut advance) = (0, 0);
        let lamp = window_of(h, Vec2::new(64.0, 16.0));
        for i in 0..90 {
            let away = (i % 15).min(15 - i % 15) as f32;
            h.engine.input.mouse_window = lamp + Vec2::new(away, away * 0.5) * 4.0;
            h.engine.input.set_mouse_button(MouseButton::Left, i % 15 != 0);
            let before = ALLOCATIONS.with(|c| c.get());
            h.engine.advance(1.0 / 60.0);
            let ticked = ALLOCATIONS.with(|c| c.get());
            h.render();
            if i >= 30 {
                (frame, advance) = (frame + ALLOCATIONS.with(|c| c.get()) - before, advance + ticked - before);
            }
        }
        (frame, advance)
    };
    let mut cfg = Config::new("no alloc objects");
    cfg.gfx = GfxConfig { virtual_size: (192, 96), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, InCave::init).unwrap();
    h.engine.set_tune_tab(TuneTab::Objects);
    h.engine.set_tune_panel(true);
    for _ in 0..180 {
        h.step();
    }
    let (mut closed, mut open) = ((u64::MAX, 0), (u64::MAX, 0));
    for _ in 0..4 {
        for (shown, least) in [(false, &mut closed), (true, &mut open)] {
            h.engine.set_tune_panel(shown);
            let (frame, advance) = counted(&mut h);
            *least = (least.0.min(frame), least.1.max(advance));
        }
    }
    eprintln!("allocations in 60 frames (all, in advance): closed {closed:?}, open {open:?}");
    assert_eq!(h.engine.tune_object().map(|(_, id)| id), Some(5), "the lamp was picked");
    assert_eq!(h.engine.world.tilemaps[0].objects.iter().find(|o| o.id == 5).unwrap().pos, Vec2::new(64.0, 16.0), "and left where it was");
    assert_eq!((closed.1, open.1), (0, 0), "advance allocated");
    assert!(open.0 <= closed.0, "opening the tab added {} allocations in 60 frames", open.0 - closed.0);
}

/// A tuned value changed before every tick, as while it is dragged in the panel: Lua reads
/// the new value in that tick, and asking the engine for it again allocates nothing (SPEC 18.4).
#[cfg(feature = "lua")]
#[test]
fn lua_reads_a_tuned_value_changed_every_tick_without_allocating() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Tuned(ActorId);
    impl Tuned {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.scripts.load_source("tuned", "return { update = function(self) self.height = tune('tuned.height', 4, 1, 8) end }").unwrap();
            Tuned(ctx.spawn_scripted("tuned", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap())
        }
    }

    impl Game for Tuned {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Tuned::init).unwrap();
    for _ in 0..120 {
        h.step();
    }
    let mut allocations = 0;
    for i in 0..60 {
        let height = 5.0 + (i % 3) as f32;
        h.engine.tuning.set("tuned.height", TuneValue::Number(height)).unwrap();
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        assert_eq!(h.engine.actors.get(h.engine.game.0).unwrap().height, height, "read in the tick after the change");
        h.render();
    }
    assert_eq!(allocations, 0, "60 ticks, each after a change, allocated");
}

/// The inspector (SPEC 18.4) with a scripted actor selected and the game paused: a frame with
/// the mouse moving over its rows allocates no more often than with the panel closed, and calls
/// no Lua, which reads the actor's vars only when the selection or the tick changes. What one
/// `Scripts::inspect` and one committed edit allocate is printed: neither is on the frame path.
/// The game draws one rectangle on the debug layer so that the debug pass runs in both.
#[cfg(all(feature = "debug-overlay", feature = "lua"))]
#[test]
fn the_inspector_paused_with_an_actor_selected_does_not_allocate() {
    use voidlith::headless::HeadlessGame;
    use voidlith::engine::tuning::{VarValue, VarsView};
    #[derive(Clone)]
    struct Selected(ActorId);
    impl Selected {
        fn init(ctx: &mut Ctx) -> Self {
            let walker = "return { spawn = function(self) self.vars.speed = 1; self.vars.armed = false; self.vars.aim = vec2(1, 2) end }";
            ctx.scripts.load_source("walker", walker).unwrap();
            Selected(ctx.spawn_scripted("walker", Actor { gravity: 0.0, collides: false, half_width: 4.0, height: 8.0, ..Actor::at(Vec2::new(-60.0, 40.0)) }).unwrap())
        }
    }

    impl Game for Selected {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.debug_rect(Vec2::ZERO, Vec2::splat(4.0), Color::WHITE);
        }
    }
    fn counted(h: &mut HeadlessGame<Selected>, over: Vec2) -> u64 {
        let mut n = 0;
        for i in 0..60 {
            h.engine.input.mouse_window = over + Vec2::new(0.0, (i % 12) as f32 * 4.0);
            let before = ALLOCATIONS.with(|c| c.get());
            h.step();
            n += ALLOCATIONS.with(|c| c.get()) - before;
        }
        n
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Selected::init).unwrap();
    h.engine.enable_time_controls(120);
    h.engine.set_tune_panel(true);
    for _ in 0..30 {
        h.step();
    }
    let id = h.engine.game.0;
    let at = Vec2::new(100.0 * 4.0, 125.0 * 4.0);
    assert_eq!(h.engine.actors.pick(h.engine.renderer.window_to_world(at)), Some(id), "the mouse is over the actor");
    h.engine.pause();
    for down in [true, false] {
        h.engine.input.mouse_window = at;
        h.engine.input.set_mouse_button(MouseButton::Left, down);
        h.step();
    }
    assert_eq!(h.engine.tune_selection(), Some(id));
    let over = h.engine.tune_widget_rect("actor.pos.x").unwrap().centre();
    for _ in 0..120 {
        h.step();
    }
    let (mut closed, mut open) = (u64::MAX, u64::MAX);
    for _ in 0..4 {
        h.engine.set_tune_panel(false);
        closed = closed.min(counted(&mut h, over));
        h.engine.set_tune_panel(true);
        open = open.min(counted(&mut h, over));
    }
    assert_eq!(h.engine.tune_selection(), Some(id), "still selected");

    let mut view = VarsView::default();
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..100 {
        h.engine.scripts.inspect(id, &mut view);
    }
    let inspect = ALLOCATIONS.with(|c| c.get()) - before;
    assert_eq!(view.get("aim"), Some(VarValue::Vector([1.0, 2.0, 0.0])));

    let bar = h.engine.tune_widget_rect("actor.light_radius").unwrap();
    let before = ALLOCATIONS.with(|c| c.get());
    for (dx, down) in [(0.0, true), (30.0, true), (30.0, false)] {
        h.engine.input.mouse_window = bar.centre() + Vec2::new(dx, 0.0);
        h.engine.input.set_mouse_button(MouseButton::Left, down);
        h.step();
    }
    let edit = ALLOCATIONS.with(|c| c.get()) - before;
    assert!(h.engine.actors.get(id).unwrap().light_radius > 0.0, "the drag changed the light");
    eprintln!("allocations in 60 paused frames: closed {closed}, open with an actor selected {open}; 100 inspects {inspect}; one dragged and committed edit, 3 frames, {edit}");
    assert!(open <= closed, "the inspector added {} allocations in 60 frames", open - closed);
}

/// Time held going back (SPEC 15.2) allocates nothing once warm: each
/// tick steps the world back through the game's ring, actors, dug terrain and, with Lua, a
/// scripted actor's vars included, and hands the game to `Game::rewound`.
#[test]
fn holding_time_back_does_not_allocate_once_warm() {
    struct Diggers {
        ids: Vec<ActorId>,
        steps: u32,
    }
    // A derived `clone_from` makes a new copy; this one reuses the memory, as a game that
    // wants no allocation in a rewind writes it (SPEC 15.2).
    impl Clone for Diggers {
        fn clone(&self) -> Self {
            Diggers { ids: self.ids.clone(), steps: self.steps }
        }
        fn clone_from(&mut self, from: &Self) {
            self.ids.clone_from(&from.ids);
            self.steps = from.steps;
        }
    }
    impl Diggers {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
            ctx.world.keep_edits(1 << 14);
            let ids = (0..16).map(|i| ctx.actors.spawn(Actor::at(Vec2::new(4.0 + i as f32 * 7.0, 20.0))).unwrap()).collect();
            Diggers { ids, steps: 0 }
        }
    }

    impl Game for Diggers {
        fn update(&mut self, ctx: &mut Ctx) {
            for &id in &self.ids {
                let hop = Vec2::new(ctx.rng.range(-1.0, 1.0), -ctx.rng.range(1.0, 2.5));
                if let Some(a) = ctx.actors.get_mut(id).filter(|a| a.on_ground) {
                    a.vel = hop;
                }
            }
            if self.steps % 10 == 3 {
                let at = Vec2::new(ctx.rng.range(8.0, 120.0), 41.0);
                ctx.world.terrain.as_mut().unwrap().carve_circle(at, 3.0, |_| {});
            }
            self.steps += 1;
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Diggers::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
        h.engine.scripts.load_source("counter", "return { update = function(self) self.vars.n = (self.vars.n or 0) + 1; self.vars.half = self.vars.n / 2 end }").unwrap();
        h.engine.ctx().spawn_scripted("counter", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
    }
    h.engine.keep_rewind(1000);
    // Fill the ring, hold time back once and play on: every slot and copy is made.
    let hold = |h: &mut voidlith::headless::HeadlessGame<Diggers>, ticks: u32| {
        h.engine.time.set_rewind_speed(2);
        h.engine.time.rewinding(true);
        for _ in 0..ticks {
            h.engine.tick();
        }
        h.engine.time.rewinding(false);
    };
    for _ in 0..400 {
        h.engine.tick();
    }
    hold(&mut h, 40);
    for _ in 0..1000 {
        h.engine.tick();
    }
    let tick = h.engine.time.tick;
    let before = ALLOCATIONS.with(|c| c.get());
    hold(&mut h, 450);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(h.engine.time.tick, tick - 900, "it went back");
    assert_eq!(after - before, 0, "holding time back allocated {} times", after - before);
}

#[test]
fn echoes_do_not_allocate_once_warm() {
    #[derive(Clone)]
    struct Echoes {
        echo: ActorId,
    }
    impl Echoes {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.input.bind_axis("move", Key::A, Key::D);
            ctx.input.keep_history(120);
            let echo = ctx.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
            Echoes { echo }
        }
    }

    impl Game for Echoes {
        fn update(&mut self, ctx: &mut Ctx) {
            // A Rust echo reads its frame through the bindings, as the hero would.
            if let Some(frame) = ctx.sim.actors.input(self.echo) {
                let actors = &mut ctx.sim.actors;
                let echo = self.echo;
                ctx.input.with_frame(&frame, |input| actors.get_mut(echo).unwrap().vel.x = input.value("move"));
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Echoes::init).unwrap();
    h.engine.keep_rewind(200);
    for t in 0..100 {
        h.engine.input.set_key(Key::D, t % 7 < 3);
        h.engine.tick();
    }
    let track = h.engine.input.track(0, 100).looped(true);
    let echo = h.engine.game.echo;
    h.engine.actors.set_input(echo, track.clone());
    // A Lua echo too: its hooks are bracketed by the swap of its frame for the live input.
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
        h.engine.scripts.load_source("still", "return { update = function(self) self.vars.e = self.echo end }").unwrap();
        let id = h.engine.ctx().spawn_scripted("still", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        h.engine.actors.set_input(id, track);
    }
    // Fill the rewind ring, whose snapshots each hold the echoes.
    for _ in 0..400 {
        h.engine.tick();
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..300 {
        h.engine.tick();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(h.engine.actors.get(echo).unwrap().pos.x > 0.0, "the echo walked");
    assert_eq!(after - before, 0, "echoes allocated {} times", after - before);
}

/// Time bubbles (SPEC 15.4): actors in slow, fast and still time, scripted ones whose hooks
/// and coroutine run once a step, and bubbles that move every tick, with a rewind ring whose
/// snapshots hold them, and the frames drawn.
#[test]
fn time_bubbles_do_not_allocate_once_warm() {
    #[derive(Clone)]
    struct Bubbly;
    impl Bubbly {
        fn init(ctx: &mut Ctx) -> Self {
            for i in 0..12 {
                ctx.actors.spawn(Actor { gravity: 0.0, collides: false, vel: Vec2::new(0.25, 0.0), ..Actor::at(Vec2::new(i as f32 * 5.0, 10.0 + (i % 3) as f32 * 10.0)) }).unwrap();
            }
            ctx.gfx.particles.set_kind(1, ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() });
            Bubbly
        }
    }

    impl Game for Bubbly {
        fn update(&mut self, ctx: &mut Ctx) {
            let x = (ctx.time.tick % 60) as f32;
            ctx.time.bubble(1, BubbleShape::rect(Vec2::new(x, 0.0), Vec2::new(x + 20.0, 12.0)), 0.5);
            ctx.time.bubble(2, BubbleShape::circle(Vec2::new(30.0, 16.0), 8.0), 2.0);
            ctx.time.bubble(3, BubbleShape::circle(Vec2::new(10.0, 26.0), 6.0), 0.0);
            if ctx.time.tick % 20 == 0 {
                ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(0.0, 6.0), vel: Vec2::new(1.0, 0.0), rgb: [255, 255, 255], life: 60.0, kind: 1 });
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Bubbly::init).unwrap();
    h.engine.keep_rewind(200);
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
        let source = "return { update = function(self) self.health += 1 end, run = function(self) while true do wait(3) end end }";
        h.engine.scripts.load_source("ticker", source).unwrap();
        for y in [6.0, 20.0, 30.0] {
            h.engine.ctx().spawn_scripted("ticker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(30.0, y)) }).unwrap();
        }
    }
    for _ in 0..400 {
        h.step();
    }
    let mut allocations = 0;
    for _ in 0..300 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        h.render();
    }
    assert!(h.engine.actors.iter().any(|(_, a)| a.time.steps == 2), "an actor ran fast");
    assert_eq!(allocations, 0, "time bubbles allocated {allocations} times in 300 ticks");
}

/// Placed lights (SPEC 9.4): once the pool and a snapshot have held as many,
/// placing, moving, removing, saving and restoring allocate nothing.
#[test]
fn placed_lights_do_not_allocate_once_warm() {
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }

    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    let mut ids = [None; MAX_PLACED_LIGHTS];
    for (i, id) in ids.iter_mut().enumerate() {
        *id = h.engine.lights.place(Light::point(Vec2::splat(i as f32), 20.0));
    }
    let saved_ids = ids;
    let mut snapshot = h.engine.snapshot();
    let before = ALLOCATIONS.with(|c| c.get());
    for round in 0..4 {
        for id in ids.iter().flatten() {
            h.engine.lights.move_to(*id, Vec2::splat(round as f32));
        }
        h.engine.save(&mut snapshot);
        for id in ids.iter_mut().take(100) {
            h.engine.lights.remove(id.unwrap());
            *id = h.engine.lights.place(Light::point(Vec2::ZERO, 10.0));
        }
        // The handles of the snapshot are good again; those made since are stale.
        h.engine.restore(&snapshot).unwrap();
        ids = saved_ids;
        h.engine.save(&mut snapshot);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "allocated {} times", after - before);
}


/// Host calls that take a name, made by eight scripted actors every tick (`self:play`,
/// `self:has_tag`, `world.nearest`, `input.down`), allocate nothing once warm (SPEC 19.2): the
/// name is borrowed from Lua. `world.find` returns a new table, whose memory Lua takes now and
/// then for its garbage, as it does for the same table made in the script: the host adds none.
#[cfg(feature = "lua")]
#[test]
fn host_calls_that_take_a_name_do_not_allocate_once_warm() {
    use voidlith::headless::HeadlessGame;
    thread_local! {
        static UPDATE: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    }
    #[derive(Clone)]
    struct Named(ActorId);
    impl Named {
        fn init(ctx: &mut Ctx) -> Self {
            let sheet = ctx.assets.load_sheet(ctx.gfx, "player", "assets/player.aseprite", Pivot::BottomCenter).unwrap();
            let update = UPDATE.with(|u| u.get());
            ctx.scripts.load_source("named", &format!("return {{ spawn = function(self) self:tag('enemy') end, update = function(self) {update} end }}")).unwrap();
            let anim = ctx.assets.sheet(sheet).all();
            let actor = |i: usize| Actor { gravity: 0.0, collides: false, sheet: Some(sheet), anim, ..Actor::at(Vec2::new(i as f32 * 4.0, 20.0)) };
            let first = ctx.spawn_scripted("named", actor(0)).unwrap();
            for i in 1..8 {
                ctx.spawn_scripted("named", actor(i)).unwrap();
            }
            Named(first)
        }
    }

    impl Game for Named {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    // Runs `update` on every actor for 1,200 ticks after 120 to warm up, checking the first
    // actor after each tick, and returns how often those ticks allocated.
    fn allocations(update: &'static str, check: impl Fn(&Actor)) -> u64 {
        UPDATE.with(|u| u.set(update));
        let mut cfg = Config::new("no alloc");
        cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
        let mut h = HeadlessGame::new(&cfg, 1, Named::init).unwrap();
        for _ in 0..120 {
            h.step();
        }
        let mut allocations = 0;
        for _ in 0..1200 {
            let before = ALLOCATIONS.with(|c| c.get());
            h.engine.advance(1.0 / 60.0);
            allocations += ALLOCATIONS.with(|c| c.get()) - before;
            check(h.engine.actors.get(h.engine.game.0).unwrap());
            h.render();
        }
        assert!(h.engine.scripts.take_errors().is_empty());
        allocations
    }
    let shown = Cell::new(None);
    let named = allocations(
        "self:play(if time.tick() % 2 == 0 then 'walk' else 'idle')
        local near = world.nearest(self.pos, 'enemy', 64, self)
        self.height = (self:has_tag('enemy') and 1 or 0) + (input.down('left') and 2 or 0) + (near and 4 or 0)",
        |a| {
            assert_eq!(a.height, 5.0, "its own tag, no key held, a neighbour near");
            assert_ne!(shown.replace(Some(a.anim.tag)), Some(a.anim.tag), "the tag played changes every tick");
        },
    );
    assert_eq!(named, 0, "1,200 ticks of named calls allocated");
    let found = allocations("self.height = #world.find('enemy')", |a| assert_eq!(a.height, 8.0, "all 8 found"));
    let made = allocations("local t = {} for i = 1, 8 do t[i] = self end self.height = #t", |a| assert_eq!(a.height, 8.0));
    assert!(found <= made, "world.find allocated {found} times in 1,200 ticks, a table made in the script {made}");
}

#[cfg(feature = "lua")]
#[test]
fn nearness_queries_do_not_allocate() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Crowd;
    impl Crowd {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.scripts
                .load_source(
                    "crowd",
                    "return {
                        spawn = function(self) self:tag('mob') self.vars.n = 0 end,
                        update = function(self)
                            self.pos = self.pos + vec2(0.5, 0)
                            for i = 1, 3 do
                                local t = world.nearest(self.pos, 'mob', 40, self)
                                self.vars.n = (t and 1 or 0) + self.vars.n % 7
                            end
                        end,
                    }",
                )
                .unwrap();
            for i in 0..40 {
                let actor = Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new((i % 8) as f32 * 30.0, (i / 8) as f32 * 30.0)) };
                ctx.spawn_scripted("crowd", actor).unwrap();
            }
            Crowd
        }
    }
    impl Game for Crowd {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Crowd::init).unwrap();
    h.engine.scripts.budget = u64::MAX;
    for _ in 0..120 {
        h.step();
    }
    let builds = h.engine.scripts.grid().builds();
    let mut allocations = 0;
    for _ in 0..600 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
    }
    assert!(h.engine.scripts.grid().builds() > builds + 500, "the grid was built every tick");
    assert!(h.engine.scripts.take_errors().is_empty());
    assert_eq!(allocations, 0, "600 ticks of queries allocated");
}

/// CPU tilemap cell edits, undo, animation clock stepping, collision and light queries do
/// not allocate once warm (Rule R4).
#[test]
fn cpu_tilemap_edits_and_queries_do_not_allocate_once_warm() {
    use voidlith::world::tilemap::{LayerDesc, encode_cell};

    let tile_a = Sprite(1);
    let tile_b = Sprite(2);
    let mut cells = vec![0u32; 32 * 16];
    cells[0] = encode_cell(Some(tile_a), 0, false);
    cells[1] = encode_cell(Some(tile_b), 0, true);
    let lamp = MapObject { id: 1, name: "lamp".into(), class: "light".into(), pos: Vec2::new(16.0, 16.0), drawn: true, ..Default::default() };
    let mut map = Tilemap::new(Vec2::ZERO, (32, 16), (8, 8), vec![LayerDesc { name: "ground".into(), layer: 10, cells, ..Default::default() }], vec![lamp]);
    map.keep_edits(64);
    map.set_animations(&[TileAnimation {
        tile: tile_a,
        frames: vec![TileFrame { sprite: tile_a, ms: 100, solid: true }, TileFrame { sprite: tile_b, ms: 100, solid: false }],
    }]);

    // Warm up dirty_chunks and edit log capacity.
    let cell_a = encode_cell(Some(tile_a), 0, false);
    let cell_b = encode_cell(Some(tile_b), 0, true);
    let mut round = |t: u64| {
        let mark = map.edit_mark();
        map.set_cell(0, 5, 5, if t % 2 == 0 { cell_a } else { cell_b });
        map.set_cell(0, 6, 5, if t % 2 == 0 { cell_b } else { cell_a });
        map.set_anim_clock(t * 50);
        let _ = map.solid_at(0, 0);
        let _ = map.solid(Vec2::new(4.0, 4.0));
        let _ = map.overlaps(Vec2::ZERO, Vec2::new(12.0, 12.0));
        let mut lights = 0usize;
        map.each_light(|_| lights += 1);
        assert_eq!(lights, 1);
        let mut h = StateHash::new();
        map.hash_into(&mut h);
        assert!(map.undo_edits(mark));
        h.finish()
    };
    for t in 0..8 {
        round(t);
    }

    let before = ALLOCATIONS.with(|c| c.get());
    for t in 8..108 {
        round(t);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "warm CPU tilemap edits/queries allocated {} times", after - before);
}

/// Actors walking on tiles that collide by their drawn shape, up a ramp, down it and under a
/// half-height block, ask the masks and allocate nothing once warm (Rule R4).
#[test]
fn walking_on_sloped_tiles_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }, 1).unwrap();
    voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, "tests/assets/tiled/shapes/shapes.tmj", Vec2::ZERO, 10).unwrap();
    let mut actors = Actors::new(32);
    let ids: Vec<ActorId> = (0..16).map(|i| actors.spawn(Actor { pos: Vec2::new(24.0 + 12.0 * i as f32, 144.0), ..Actor::default() }).unwrap()).collect();
    let mut tick = 0u32;
    let mut round = || {
        tick += 1;
        for (i, id) in ids.iter().enumerate() {
            actors.get_mut(*id).unwrap().vel.x = if (tick / 100 + i as u32) % 2 == 0 { 1.0 } else { -1.0 };
        }
        actors.step(&h.world, &[], 1000.0 / 60.0);
    };
    for _ in 0..200 {
        round();
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..300 {
        round();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "300 ticks of 16 walkers on sloped tiles allocated {} times", after - before);
    assert!(ids.iter().any(|id| actors.get(*id).unwrap().pos.y < 144.0), "some walkers are on the ramp or the plateau");
}

/// Recording volumetric lights and fluid splats with GI and volumetrics active allocates nothing
/// once warm (rule R4).
#[test]
fn recording_volumetric_lights_and_fluid_splats_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.gi = Gi::radiance_cascades();
    h.renderer.settings.fluid = Some(FluidSettings { look: FluidLook::fire(), ..Default::default() });
    let record = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(Sprite::WHITE, Vec2::new(10.0, 10.0)).layer(10).casts_shadow();
        f.fluid_emit(Vec2::new(40.0, 32.0), [1.0, 1.0, 0.0, 0.0], 8.0);
        f.fluid_impulse(Vec2::new(40.0, 32.0), Vec2::new(0.5, -0.5), 8.0);
        for i in 0..8 {
            f.light(Light::point(Vec2::new(16.0 + i as f32 * 8.0, 32.0), 40.0).volumetric(1.0));
        }
        f.light(Light::directional(Vec2::Y).volumetric(1.2));
    };
    record(&mut h.renderer);
    h.render();
    record(&mut h.renderer);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..10 {
        record(&mut h.renderer);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "recording volumetric lights and fluid splats allocated {} times", after - before);
}

/// Recording glossy, rotated sprites with specular, rim lighting and wet ground active allocates
/// nothing once warm (rule R4).
#[test]
fn recording_glossy_rotated_sprites_with_specular_and_rim_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.specular_strength = 1.4;
    h.renderer.settings.specular_shininess = 28.0;
    h.renderer.settings.rim_strength = 1.2;
    h.renderer.settings.wet_gloss = 0.7;
    let px = [120u8, 120, 130, 255].repeat(8 * 8);
    let aux = [200u8, 128, 0, pack_aux_alpha(true, 0.85)].repeat(8 * 8);
    let blade = h.renderer.add_sprite(8, 8, &px, Some(&aux), (4, 4)).unwrap();
    let record = |r: &mut Renderer, step: u32| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        for i in 0..16 {
            f.sprite(blade, Vec2::new(12.0 + i as f32 * 4.5, 32.0))
                .layer(10)
                .rotate(step as f32 * 0.1 + i as f32 * 0.2)
                .gloss(0.9)
                .crop(8, 8);
        }
        f.light(Light::point(Vec2::new(48.0, 20.0), 80.0).height(16.0).color(Color::hex(0xffe0a0)).intensity(1.2));
    };
    record(&mut h.renderer, 0);
    h.render();
    record(&mut h.renderer, 1);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for step in 2..12 {
        record(&mut h.renderer, step);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "recording glossy rotated sprites allocated {} times", after - before);
}

/// Recording opaque/translucent primitives, ribbons, `Rope::tick`/`draw`, analytic palette regions,
/// sprite palette masks, and `BubbleVisual` updates/hashes allocates nothing once warm (rule R4).
#[test]
fn recording_primitives_ropes_and_palette_regions_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() }, 1).unwrap();
    let warm = Palette::from_hex(&[0x300808, 0xc03020, 0xf8b060]);
    let cool = Palette::from_hex(&[0x081030, 0x2050c0, 0x70d8ff]);
    let green = Palette::from_hex(&[0x083010, 0x20a040, 0x90f080]);
    h.renderer.set_palette(Some(warm));
    let cool_id = h.renderer.register_palette(cool).unwrap();
    let green_id = h.renderer.register_palette(green).unwrap();

    let px = [255u8, 255, 255, 255].repeat(8 * 8);
    let mask_spr = h.renderer.add_sprite(8, 8, &px, None, (4, 4)).unwrap();

    let mut world = World::new();
    world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 56).then_some(([80, 80, 90, 255], Material::Rock)));
    let mut rope = Rope::hanging(Vec2::new(40.0, 8.0), 12, 4.0);
    rope.wind_scale = 0.25;

    let mut time = Time::new(60);
    assert!(time.bubble(1, BubbleShape::circle(Vec2::new(32.0, 32.0), 14.0), 0.5));
    assert!(time.bubble_visual(1, BubbleVisual { palette: Some(cool_id), rim: Some(Color::hex(0x00ffff)), feather: 3.0 }));
    assert!(time.bubble(2, BubbleShape::rect(Vec2::new(56.0, 12.0), Vec2::new(80.0, 48.0)), 2.0));
    assert!(time.bubble_palette(2, green_id));

    let record = |r: &mut Renderer, time: &mut Time, rope: &mut Rope, step: u32| {
        rope.tick(Some(&world), time.bubbles(), Vec2::new(0.4, 0.0), 0.5, 160.0, 0.01, step as u64);
        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(Sprite::WHITE, Vec2::new(20.0, 20.0)).unlit();
        f.line(Vec2::new(4.0, 4.0), Vec2::new(80.0, 24.0), Color::WHITE).width(2.0).emissive(0.8);
        f.rect(Vec2::new(8.0, 36.0), Vec2::new(14.0, 10.0), Color::hex(0xf8b060)).casts_shadow();
        f.rect_outline(Vec2::new(26.0, 36.0), Vec2::new(14.0, 10.0), 1.0, Color::WHITE);
        f.circle(Vec2::new(48.0, 16.0), 6.0, Color::hex(0x70d8ff)).translucent(Blend::Alpha);
        f.ring(Vec2::new(64.0, 16.0), 7.0, 2.0, Color::WHITE).translucent(Blend::Additive);
        let poly = [Vec2::new(10.0, 10.0), Vec2::new(24.0, 10.0), Vec2::new(20.0, 16.0), Vec2::new(24.0, 22.0), Vec2::new(10.0, 22.0)];
        f.polygon(&poly, Color::hex(0xc03020));
        let rpts = [
            RibbonPoint { pos: Vec2::new(12.0, 48.0), width: 4.0, color: Color::WHITE, u: 0.0 },
            RibbonPoint { pos: Vec2::new(36.0, 44.0), width: 6.0, color: Color::hex(0xf8b060), u: 0.5 },
            RibbonPoint { pos: Vec2::new(60.0, 50.0), width: 3.0, color: Color::hex(0x70d8ff), u: 1.0 },
        ];
        f.ribbon(&rpts).sprite(mask_spr).translucent(Blend::Additive);
        rope.draw(&mut f, 0.5, RopeStyle::Line { width: 1.0, color: Color::WHITE, layer: 12, unlit: true, emissive: 0.0, casts_shadow: false });
        rope.draw(&mut f, 0.5, RopeStyle::Ribbon { width: 3.0, sprite: Some(mask_spr), color: Color::WHITE, layer: 13, unlit: true, emissive: 0.0, casts_shadow: false });
        rope.draw(&mut f, 0.5, RopeStyle::Chain { sprite: mask_spr, spacing: 5.0, layer: 14, unlit: true, emissive: 0.0, casts_shadow: false });
        for i in 0..8 {
            let x = 10.0 + ((step + i) % 60) as f32;
            f.palette_circle(Vec2::new(x, 24.0), 8.0, cool_id).feather(4.0).rim(Color::WHITE);
            f.palette_rect(Vec2::new(x, 40.0), Vec2::new(x + 12.0, 52.0), green_id).feather(2.0);
        }
        for i in 0..32 {
            f.palette_mask(mask_spr, Vec2::new(8.0 + (i % 8) as f32 * 10.0, 12.0 + (i / 8) as f32 * 12.0), cool_id)
                .flip_x(i % 2 == 0)
                .flip_y(i % 3 == 0)
                .layer(0)
                .rotate(step as f32 * 0.1 + i as f32 * 0.25)
                .scale(1.5, 1.0);
        }
        let cx = 24.0 + (step % 40) as f32;
        time.bubble(1, BubbleShape::circle(Vec2::new(cx, 32.0), 14.0), 0.5);
        time.bubble_visual(1, BubbleVisual { palette: Some(cool_id), rim: Some(Color::hex(0x00ffff)), feather: 3.0 });
        time.bubble_palette(2, green_id);
        let snap = time.save();
        let mut hash = StateHash::new();
        time.hash_into(&mut hash);
        rope.hash_into(&mut hash);
        std::hint::black_box(hash.finish());
        time.restore(&snap);
    };

    record(&mut h.renderer, &mut time, &mut rope, 0);
    h.render_with_bubbles(time.bubbles());
    record(&mut h.renderer, &mut time, &mut rope, 1);
    h.render_with_bubbles(time.bubbles());

    let before = ALLOCATIONS.with(|c| c.get());
    for step in 2..22 {
        record(&mut h.renderer, &mut time, &mut rope, step);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "recording primitives, ropes, palette regions, masks and BubbleVisual allocated {} times", after - before);
}

#[test]
fn delayed_effects_do_not_allocate() {
    use voidlith::gfx::particles::Shatter;
    use voidlith::sim::fx::EFFECTS_PER_CLOCK;
    use voidlith::sim::transition::Transition;

    let mut h = Headless::new(GfxConfig::default(), 1).unwrap();
    let mut fx = FxPool::new();
    let mut snap = FxPool::new();
    let round = |h: &mut Headless, fx: &mut FxPool, snap: &mut FxPool| {
        fx.set_in_tick(true);
        for i in 0..EFFECTS_PER_CLOCK {
            let at = Vec2::new(i as f32, 8.0);
            match i % 5 {
                0 => drop(fx.flash(at, 20.0, Color::WHITE, 2.0, 6).after(3)),
                1 => drop(fx.shockwave(at, 20.0, 2.0, 6).after(4).unscaled()),
                2 => drop(fx.shake(2.0, 6).unscaled().after(2)),
                3 => drop(fx.spawn(BurstFx::new(tween(at, at + Vec2::X, 4), Burst::new(at, 4))).after(3)),
                _ => drop(fx.spawn(Shatter::sprite(Sprite::WHITE, at)).after(2)),
            }
        }
        drop(fx.transition(Transition::fade(4)).after(3));
        fx.set_in_tick(false);
        for _ in 0..8 {
            fx.tick(false);
            fx.tick(true);
            fx.save(snap);
            let mut hash = StateHash::new();
            fx.hash_into(&mut hash);
            std::hint::black_box(hash.finish());
            let mut f = h.renderer.begin_frame();
            f.draw_fx(fx, 0.0);
        }
    };
    round(&mut h, &mut fx, &mut snap);
    round(&mut h, &mut fx, &mut snap);

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..5 {
        round(&mut h, &mut fx, &mut snap);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "waiting effects allocated {} times", after - before);
}

#[test]
fn ripple_haze_and_trail_do_not_allocate() {
    use voidlith::sim::fx::{EFFECTS_PER_CLOCK, HeatHaze, Ripple, Trail};
    use voidlith::sim::tween::Tween;

    let mut h = Headless::new(GfxConfig::default(), 1).unwrap();
    let mut fx = FxPool::new();
    let mut snap = FxPool::new();
    let round = |h: &mut Headless, fx: &mut FxPool, snap: &mut FxPool| {
        fx.set_in_tick(true);
        for i in 0..EFFECTS_PER_CLOCK {
            let at = Vec2::new(i as f32, 8.0);
            let after = (i % 4) as u32;
            match i % 3 {
                0 => drop(fx.spawn(Ripple::new(at, tween(0.0, 20.0, 6), tween(3.0, 0.0, 6))).after(after)),
                1 => drop(fx.spawn(HeatHaze::new(Sprite::WHITE, at, Tween::hold(2.0, 6))).after(after).unscaled()),
                _ => drop(fx.spawn(Trail::new(Sprite::WHITE, tween(at, at + Vec2::X * 8.0, 6), 1.0)).after(after)),
            }
        }
        fx.set_in_tick(false);
        for _ in 0..10 {
            fx.tick(false);
            fx.tick(true);
            fx.save(snap);
            let mut hash = StateHash::new();
            fx.hash_into(&mut hash);
            std::hint::black_box(hash.finish());
            let mut f = h.renderer.begin_frame();
            f.draw_fx(fx, 0.0);
        }
    };
    round(&mut h, &mut fx, &mut snap);
    round(&mut h, &mut fx, &mut snap);

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..5 {
        round(&mut h, &mut fx, &mut snap);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "ripples, heat haze and trails allocated {} times", after - before);
}

/// Scripted Lua `draw.*` calls (`draw.line`, `draw.circle`, `draw.ring`, `draw.rect`) allocate
/// nothing in steady-state engine ticks once warm (rule R4).
#[cfg(feature = "lua")]
#[test]
fn lua_draw_primitives_do_not_allocate() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Drawer;
    impl Drawer {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.scripts
                .load_source(
                    "drawer",
                    r#"
local LINE_OPTS = { color = 0xff4040, width = 2, ticks = 1 }
local CIRCLE_OPTS = { color = 0x40ff40, unlit = true, ticks = 1 }
local RING_OPTS = { color = 0x4080ff, emissive = 1.0, ticks = 1 }
return {
    update = function(self)
        draw.line(vec2(4, 4), vec2(20, 12), LINE_OPTS)
        draw.circle(vec2(30, 16), 5, CIRCLE_OPTS)
        draw.ring(vec2(48, 16), 6, 2, RING_OPTS)
        draw.rect(vec2(10, 20), vec2(8, 6))
    end,
}
"#,
                )
                .unwrap();
            ctx.spawn_scripted("drawer", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(16.0, 16.0)) }).unwrap();
            Drawer
        }
    }

    impl Game for Drawer {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc lua draw");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Drawer::init).unwrap();
    for _ in 0..30 {
        h.step();
    }
    let mut allocations = 0;
    for _ in 0..60 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        assert_eq!(h.engine.fx.active_prims(), 4, "all 4 Lua draw.* primitives active after tick");
        h.render();
    }
    assert_eq!(allocations, 0, "60 ticks with Lua draw.* allocated {allocations} times");
}

#[cfg(feature = "lua")]
#[test]
fn lua_tween_at_does_not_allocate() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Slider;
    impl Slider {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.scripts
                .load_source(
                    "slider",
                    r#"
local NUMBER = tween.new(0, 100, 90, ease.out_cubic)
local POINT = tween.new(vec2(0, 0), vec2(40, 8), 90, ease.steps(4))
return {
    spawn = function(self) self.vars.age = 0 end,
    update = function(self)
        local age = self.vars.age
        self.height = NUMBER:at(age)
        self.pos = POINT:at(age)
        self.vars.age = age + 1
        if NUMBER:done(age) then self.vars.age = 0 end
    end,
}
"#,
                )
                .unwrap();
            ctx.spawn_scripted("slider", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
            Slider
        }
    }

    impl Game for Slider {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc lua tween");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Slider::init).unwrap();
    for _ in 0..30 {
        h.step();
    }
    let mut allocations = 0;
    for _ in 0..180 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        h.render();
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    assert!(h.engine.actors.iter().any(|(_, a)| a.height > 0.0 && a.pos.x > 0.0), "the tweens moved the actor");
    assert_eq!(allocations, 0, "180 ticks of Lua tween:at allocated {allocations} times");
}

#[cfg(feature = "lua")]
#[test]
fn lua_material_uniforms_do_not_allocate() {
    use voidlith::assets::SpriteSheet;
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Glower;
    impl Glower {
        fn init(ctx: &mut Ctx) -> Self {
            let block = ctx.gfx.sprite_from_rows(&["WWWWWWWW"; 10], &[('W', 0xe0e0e0)], (4, 10));
            let sheet = ctx.assets.add_sheet("block", SpriteSheet { frames: vec![block], durations_ms: vec![100], size: (8, 10), ..Default::default() });
            ctx.scripts
                .load_source(
                    "glower",
                    r#"
local SHADER = [[
struct Params { tint: vec4f };
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.albedo = mix(out.albedo, params.tint.rgb, params.tint.a);
    return out;
}]]
return {
    spawn = function(self)
        self.vars.slot = material.wgsl("glow", SHADER)
        self.material = self.vars.slot
    end,
    update = function(self)
        material.wgsl("glow", SHADER)
        material.load("assets/shaders/lua_pulse.wgsl")
        local k = 0.5 + 0.5 * math.sin(time.tick() * 0.2)
        material.set(self.vars.slot, 0, 1, 0.1, 0.1, k)
        material.set(self.vars.slot, 8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
    end,
}
"#,
                )
                .unwrap();
            let anim = ctx.assets.sheet(sheet).all();
            ctx.spawn_scripted("glower", Actor { sheet: Some(sheet), anim, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(16.0, 20.0)) }).unwrap();
            Glower
        }
    }
    impl Game for Glower {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(32.0, 18.0));
        }
    }
    let mut cfg = Config::new("no alloc lua material");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Glower::init).unwrap();
    for _ in 0..30 {
        h.step();
    }
    assert_eq!(h.engine.actors.script_materials.len(), 2);
    let mut allocations = 0;
    for _ in 0..60 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        let ids = h.engine.renderer.script_material_ids(&h.engine.sim.actors.script_materials, h.engine.sim.actors.material_slots_in_use());
        {
            let mut f = h.engine.renderer.begin_frame();
            h.engine.game.draw(&mut f);
            f.draw_actors(&h.engine.sim.actors, h.engine.assets.sheets(), &ids);
        }
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        h.render();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "{:?}", h.engine.renderer.shader_errors());
    assert_eq!(allocations, 0, "60 ticks with a Lua material's uniforms written and drawn allocated {allocations} times");
}

/// Recording a world with script materials into a warm rewind ring and rewinding it allocates
/// nothing (rule R4).
#[cfg(all(feature = "lua", feature = "rewind"))]
#[test]
fn recording_and_rewinding_script_materials_do_not_allocate() {
    use voidlith::headless::HeadlessGame;
    use voidlith::sim::Rewind;
    #[derive(Clone)]
    struct Maker;
    impl Maker {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.scripts
                .load_source(
                    "maker",
                    "return { spawn = function(self)
                        self.gravity = 0
                        for i = 1, 5 do material.wgsl('m' .. i, 'fn material(in: MaterialIn) -> MaterialOut { return standard(in); }') end
                    end,
                    update = function(self) material.set(3, 0, 1, 2, 3, 4) end }",
                )
                .unwrap();
            ctx.spawn_scripted("maker", Actor::at(Vec2::new(16.0, 20.0))).unwrap();
            Maker
        }
    }
    impl Game for Maker {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc lua material ring");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::without_gpu(&cfg, 1, Maker::init).unwrap();
    let mut ring = Rewind::new(8);
    for _ in 0..24 {
        h.engine.record(&mut ring);
        h.step();
    }
    assert_eq!(h.engine.actors.script_materials.len(), 5);
    let mut allocations = 0;
    for _ in 0..30 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.record(&mut ring);
        let now = h.engine.sim.time.tick;
        h.engine.rewind(&mut ring, now).unwrap();
        allocations += ALLOCATIONS.with(|c| c.get()) - before;
        h.step();
    }
    assert_eq!(allocations, 0, "recording and rewinding five script materials allocated {allocations} times");
}

/// Switching `dither_pattern` and `dither_anchor` while recording frames allocates nothing
/// (rule R4).
#[test]
fn switching_dither_pattern_and_anchor_does_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x181820, 0x808490, 0xd8dce8])));
    let patterns = [DitherPattern::Bayer2, DitherPattern::Bayer4, DitherPattern::Bayer8, DitherPattern::BlueNoise, DitherPattern::Custom];
    let anchors = [DitherAnchor::World, DitherAnchor::Screen];

    let record = |r: &mut Renderer, i: usize| {
        r.settings.dither_pattern = patterns[i % patterns.len()];
        r.settings.dither_anchor = anchors[i % anchors.len()];
        let mut f = r.begin_frame();
        f.camera(Vec2::new(i as f32, 0.0));
        f.sprite(Sprite::WHITE, Vec2::ZERO).unlit();
    };
    record(&mut h.renderer, 0);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 1..50 {
        record(&mut h.renderer, i);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "switching dither pattern/anchor allocated {} times", after - before);
}

/// Recording frames and ticking simulation with many features active at once —
/// `DitherPattern::BlueNoise`, `DitherAnchor::{World, Screen}`, `Frame::raster` +
/// `Frame::raster_row`, `sim::WaterSurface::tick` + `splash` (under Time Bubbles), `Frame::water`
/// with `.surface(&water)`, and `Settings::screen_filters` — allocates nothing once warm
/// (rule R4).
#[test]
fn bundle4_dither_raster_water_and_screen_filters_do_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }, 4).unwrap();
    let px = [80u8, 130, 180, 255].repeat(8 * 8);
    let ruin = h.renderer.add_sprite(8, 8, &px, None, (4, 4)).unwrap();
    h.renderer.set_palette_from_assets(32).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
    h.renderer.settings.dither_anchor = DitherAnchor::World;
    h.renderer.settings.screen_filters = ScreenFilters {
        crt_scanlines: 0.35,
        crt_mask: 0.25,
        crt_curvature: 0.15,
        chromatic_aberration: 0.2,
        vignette: 0.25,
        affect_ui: true,
    };

    let mut water = WaterSurface::new(8.0, 88.0, 38.0, 48);
    let mut time = Time::new(60);
    assert!(time.bubble(1, BubbleShape::rect(Vec2::new(52.0, 20.0), Vec2::new(92.0, 60.0)), 0.0));
    assert!(time.bubble(2, BubbleShape::circle(Vec2::new(28.0, 38.0), 12.0), 0.5));

    let presets = [
        RasterPreset::wave(1.5, 12.0, 1.0),
        RasterPreset::heat_shimmer(1.0),
        RasterPreset::waterline(52),
    ];

    let record = |r: &mut Renderer, water: &mut WaterSurface, bubbles: &Bubbles, step: u64| {
        r.settings.dither_pattern = if step % 2 == 0 { DitherPattern::BlueNoise } else { DitherPattern::Bayer8 };
        r.settings.dither_anchor = if step % 3 == 0 { DitherAnchor::Screen } else { DitherAnchor::World };
        r.settings.screen_filters.affect_ui = step % 2 == 0;

        if step % 5 == 0 {
            water.splash(24.0 + (step % 32) as f32, 3.5, 6.0);
        }
        water.tick(bubbles, 0.8, 0.4, 64.0, 0.02, step);
        let y_mid = water.surface_y_at(48.0);
        let y_interp = water.surface_y_interpolated(48.0, 0.5);
        assert!(y_mid.is_finite() && y_interp.is_finite());

        let mut hash = StateHash::new();
        water.hash_into(&mut hash);
        std::hint::black_box(hash.finish());

        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(ruin, Vec2::new(32.0, 46.0)).layer(10).casts_shadow();
        f.sprite(ruin, Vec2::new(64.0, 44.0)).layer(30).casts_shadow();
        f.light(Light::point(Vec2::new(48.0, 16.0), 70.0).color(Color::hex(0xffd088)).intensity(1.2));
        f.water(Vec2::new(8.0, 38.0), Vec2::new(80.0, 24.0))
            .surface(water)
            .shallow(Color::hex(0x2890a8))
            .deep(Color::hex(0x0a2038))
            .opacity(0.6)
            .reflection(0.5)
            .refraction(2.0)
            .caustics(0.4)
            .caustics_scale(14.0)
            .foam(3.0, Color::hex(0xd8f4ff))
            .surface_highlight(Color::hex(0xe8fbff))
            .layer(20);
        f.raster(presets[(step as usize) % presets.len()]);
        f.raster_row(4, 1.0, Color::linear(1.0, 0.95, 0.9));
        f.set_raster_row(5, RasterRow::new(-1.0, Color::WHITE));
        f.raster_rows(|vy, row| {
            if vy == 6 {
                row.shift_x += 1.0;
            }
        });
        f.ui_text(Vec2::new(2.0, 2.0), "BUNDLE 4", Color::WHITE);
    };

    record(&mut h.renderer, &mut water, time.bubbles(), 0);
    h.render_with_bubbles(time.bubbles());
    record(&mut h.renderer, &mut water, time.bubbles(), 1);
    h.render_with_bubbles(time.bubbles());

    let before = ALLOCATIONS.with(|c| c.get());
    for step in 2..22 {
        record(&mut h.renderer, &mut water, time.bubbles(), step);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "combined recording + simulation allocated {} times", after - before);
}

/// Recording frames with many features active at once — SDF Cavity AO
/// (`ao_strength`, `ao_radius`, `ao_bias`), Contact Shadows (`Frame::contact_shadow` +
/// `SpriteBuilder::contact_shadow`), atlas-backed Light Cookies (Point + Spot + Directional
/// direct + volumetric + `Lights` / `ctx.lights`), and Clean Rotation (`Settings::clean_rotation`
/// + `SpriteBuilder::clean_rotation`) — allocates nothing once warm (rule R4).
#[test]
fn bundle5_cavity_ao_contact_shadows_cookies_and_clean_rotation_do_not_allocate() {
    let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() }, 2).unwrap();
    let prop_px = [140u8, 150, 170, 255].repeat(12 * 12);
    let prop = h.renderer.add_sprite(12, 12, &prop_px, None, (6, 12)).unwrap();
    let cookie_px = [255u8, 180, 96, 255].repeat(16 * 16);
    let cookie = h.renderer.add_sprite(16, 16, &cookie_px, None, (8, 8)).unwrap();

    h.renderer.set_palette(Some(Palette::from_hex(&[0x080c14, 0x243048, 0x5c6e8c, 0xa8b8d4, 0xf8c86c, 0xfff4d0])));
    h.renderer.settings.lighting = true;
    h.renderer.settings.volumetrics.enabled = true;
    h.renderer.settings.ao_strength = 0.65;
    h.renderer.settings.ao_radius = 10.0;
    h.renderer.settings.ao_bias = Vec2::new(0.0, -4.0);
    h.renderer.settings.clean_rotation = true;

    let mut placed = Lights::default();
    let placed_spot = placed
        .place(
            Light::spot(Vec2::new(32.0, 8.0), 80.0, Vec2::new(0.2, 0.98), 0.45)
                .color(Color::hex(0xffb070))
                .intensity(1.2)
                .volumetric(0.9)
                .cookie(cookie)
                .cookie_scale(1.0),
        )
        .unwrap();
    let placed_dir = placed
        .place(
            Light::directional(Vec2::new(0.3, 0.95))
                .color(Color::hex(0xc8e0ff))
                .intensity(0.6)
                .volumetric(0.6)
                .cookie(cookie)
                .cookie_scale(48.0),
        )
        .unwrap();
    let mut placed_snap = placed.clone();

    let record = |r: &mut Renderer, placed: &mut Lights, placed_snap: &mut Lights, step: u64| {
        let t = step as f32 * 0.1;
        r.settings.ao_strength = if step % 4 == 0 { 0.0 } else { 0.65 };
        r.settings.ao_radius = 8.0 + (step % 5) as f32;
        r.settings.ao_bias = Vec2::new((step % 3) as f32 - 1.0, -4.0);
        r.settings.clean_rotation = step % 2 == 0;

        placed.move_to(placed_spot, Vec2::new(30.0 + (step % 5) as f32, 8.0));
        assert!(placed.set(
            placed_dir,
            Light::directional(Vec2::new(0.3, 0.95))
                .color(Color::hex(0xc8e0ff))
                .intensity(0.6)
                .volumetric(0.6)
                .cookie(cookie)
                .cookie_scale(48.0)
                .cookie_offset(Vec2::new(t * 4.0, 0.0))
                .cookie_angle(0.1),
        ));
        placed_snap.clone_from(placed);

        let mut f = r.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        // Sprites with Clean Rotation overrides & sprite-attached Contact Shadows.
        f.sprite(prop, Vec2::new(24.0, 48.0)).layer(20).casts_shadow().contact_shadow(0.6).rotate(t).clean_rotation(true);
        f.sprite(prop, Vec2::new(52.0, 48.0)).layer(20).contact_shadow(0.55).rotate(-t).clean_rotation(false);
        f.sprite(prop, Vec2::new(76.0, 48.0)).layer(20).rotate(t * 0.7);
        // Standalone Contact Shadow builder.
        f.contact_shadow(Vec2::new(48.0, 50.0), Vec2::new(10.0, 3.0)).strength(0.5).softness(0.4).layer(18);
        assert_eq!(f.contact_shadow_count(), 3);
        // Placed lights (Spot + Directional cookies + volumetrics) + per-frame Point cookie.
        for (_, l) in placed.iter() {
            f.light(*l);
        }
        f.light(
            Light::point(Vec2::new(64.0, 28.0), 64.0)
                .color(Color::hex(0xffe098))
                .intensity(1.1)
                .volumetric(0.5)
                .cookie(cookie)
                .cookie_angle(t)
                .cookie_scale(1.1)
                .cookie_offset(Vec2::new(0.05, -0.05)),
        );
        f.ui_text(Vec2::new(2.0, 2.0), "BUNDLE 5", Color::WHITE);
    };

    record(&mut h.renderer, &mut placed, &mut placed_snap, 0);
    h.render();
    record(&mut h.renderer, &mut placed, &mut placed_snap, 1);
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    for step in 2..22 {
        record(&mut h.renderer, &mut placed, &mut placed_snap, step);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "combined recording allocated {} times", after - before);
}

/// Recording and advancing frames with many features active at once — Particle
/// Ramps (`ParticleRamp`), additive Pass 9 particles (`ParticleKind::additive`), GPU Particle
/// Bursts (`Frame::burst`, `BurstFx` / `FxPool::burst`), deterministic CPU Push Fields
/// (`sim::PushField`, `Rope::tick_with_pushes`, `Frame::push_field`, `.sway()` foliage), built-in
/// HDR Feedback (`Feedback::bright_trails` / `Feedback::echo`), and a `Stage::BeforeQuantize`
/// custom pass reading `Buf::History` (`history_at`) — allocates nothing once warm (rule R4).
#[test]
fn bundle6_living_particles_push_field_and_frame_history_do_not_allocate() {
    use voidlith::headless::HeadlessGame;

    #[derive(Clone)]
    struct Bundle6Game {
        tick: u64,
        grass: Sprite,
        history_pass: PassId,
        pushes: PushField,
        rope: Rope,
    }

    impl Bundle6Game {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.gfx.set_palette(Some(Palette::from_hex(&[0x080c14, 0x243448, 0x3c744c, 0xa8b8d4, 0xf89434, 0xffe484, 0xfffce8])));
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.wind = Vec2::new(0.6, 0.0);
            ctx.gfx.settings.gust = 0.4;
            ctx.gfx.settings.fluid = Some(FluidSettings { half: true, iterations: 8, ..Default::default() });
            ctx.gfx.settings.feedback = Feedback::bright_trails(0.5, 0.8);

            let ramp = ParticleRamp::four(
                ParticleRampStop::new(Color::hex(0xfffce8), 0.0).emissive(2.5),
                ParticleRampStop::new(Color::hex(0xffc444), 0.3).emissive(1.6),
                ParticleRampStop::new(Color::hex(0xe85018), 0.7).emissive(0.7),
                ParticleRampStop::new(Color::hex(0x280c08), 1.0).emissive(0.0),
            );
            ctx.gfx.particles.set_kind(
                1,
                ParticleKind {
                    gravity: 0.06,
                    drag: 0.02,
                    bounce: 0.5,
                    collide: true,
                    layer: 26,
                    wind: 0.25,
                    fluid: 0.5,
                    streak: 2.0,
                    ramp: Some(ramp),
                    additive: true,
                    ..Default::default()
                },
            );
            ctx.gfx.particles.set_kind(
                2,
                ParticleKind {
                    gravity: -0.02,
                    drag: 0.02,
                    collide: false,
                    layer: 24,
                    wind: 0.3,
                    fluid: 0.4,
                    ramp: Some(ParticleRamp::two(
                        ParticleRampStop::new(Color::hex(0xffa438), 0.0).emissive(1.0),
                        ParticleRampStop::new(Color::hex(0x3a4052), 1.0).emissive(0.0),
                    )),
                    additive: false,
                    ..Default::default()
                },
            );

            let grass_px = [72u8, 152, 86, 255].repeat(6 * 14);
            let grass = ctx.gfx.add_sprite(6, 14, &grass_px, None, (3, 14)).unwrap();

            let shader = "
struct Params { strength: f32, _p0: f32, _p1: f32, _p2: f32 };
fn custom(in: PassIn) -> vec4f {
    let prev = history_at(vec2i(in.scene)).rgb;
    let raw = history_raw_at(vec2i(in.scene)).rgb;
    let mix_rgb = max(in.color.rgb, (prev + raw) * (0.25 * params.strength * pass_info.history_valid));
    return vec4f(mix_rgb, in.color.a);
}
";
            let history_pass = ctx.gfx.custom_pass_wgsl("b6_hist.wgsl", shader, Stage::BeforeQuantize, &[Buf::History]).unwrap();

            let mut rope = Rope::hanging(Vec2::new(48.0, 12.0), 8, 4.0);
            rope.wind_scale = 0.5;
            Bundle6Game { tick: 0, grass, history_pass, pushes: PushField::new(), rope }
        }
    }

    impl Game for Bundle6Game {

        fn update(&mut self, ctx: &mut Ctx) {
            self.tick += 1;
            let x = 24.0 + (self.tick % 48) as f32;
            self.pushes.wake(Vec2::new(x, 46.0), Vec2::new(2.0, -0.2), 20.0, 12.0);
            if self.tick % 5 == 0 {
                self.pushes.blast(Vec2::new(48.0, 40.0), 4.0, 36.0, 16.0);
            }
            if self.tick % 7 == 0 {
                self.pushes.gust(Vec2::new(64.0, 44.0), Vec2::new(-1.5, 0.0), 32.0, 14.0);
            }
            let _ = std::hint::black_box(self.pushes.sample(Vec2::new(48.0, 40.0)));
            self.pushes.tick(ctx.time.bubbles());
            let mut h = StateHash::new();
            self.pushes.hash_into(&mut h);
            std::hint::black_box(h.finish());

            let s = &ctx.gfx.settings;
            self.rope.tick_with_pushes(Some(&ctx.world), ctx.time.bubbles(), s.wind, s.gust, s.gust_length, s.gust_speed, self.tick, &self.pushes);

            // One-shot FxPool::burst + repeating Effect::Burst (BurstFx).
            ctx.fx.burst(
                Burst::new(Vec2::new(x, 36.0), 12)
                    .kind(1)
                    .shape(BurstShape::Ring { radius: 6.0 })
                    .speed(0.8, 2.2)
                    .life(12.0, 24.0)
                    .color(Color::WHITE)
                    .seed(self.tick as u32)
                    .fluid_push(1.5)
                    .distortion(1.0),
            );
            if self.tick % 6 == 1 {
                let tpl = Burst::new(Vec2::ZERO, 8).kind(2).shape(BurstShape::Cone { angle: -1.5, spread: 1.0 }).speed(0.5, 1.5).life(14.0, 22.0);
                ctx.fx.spawn(BurstFx::new(tween(Vec2::new(20.0, 40.0), Vec2::new(60.0, 40.0), 8), tpl).every_ticks(3).duration(8).seed(self.tick as u32 + 99));
            }
            ctx.gfx.settings.feedback = if self.tick % 2 == 0 { Feedback::bright_trails(0.5, 0.8) } else { Feedback::echo(0.5) };
        }

        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(48.0, 32.0));
            frame.push_field(&self.pushes);
            frame.push_wake(Vec2::new(32.0, 48.0), Vec2::new(1.5, 0.0), 16.0);
            frame.push_blast(Vec2::new(64.0, 44.0), 3.0, 24.0);
            frame.fluid_emit(Vec2::new(32.0, 44.0), [1.0, 0.8, 0.0, 0.0], 6.0);
            for i in 0..8u32 {
                frame.sprite(self.grass, Vec2::new(16.0 + i as f32 * 9.0, 56.0)).layer(20).sway(3.0);
            }
            self.rope.draw(frame, frame.alpha(), RopeStyle::Line { width: 2.0, color: Color::hex(0xf89434), layer: 22, unlit: false, emissive: 0.0, casts_shadow: false });
            frame.burst(
                Burst::new(Vec2::new(48.0, 32.0), 16)
                    .kind(1)
                    .shape(BurstShape::Box { half: Vec2::new(6.0, 3.0) })
                    .speed(0.5, 2.0)
                    .life(15.0, 30.0)
                    .rgb([255, 255, 255])
                    .seed(self.tick as u32 + 500)
                    .fluid_push(1.2)
                    .distortion(0.8),
            );
            frame.light(Light::point(Vec2::new(48.0, 28.0), 64.0).color(Color::hex(0xffc864)).intensity(1.2));
            frame.feedback(if self.tick % 2 == 0 { Feedback::bright_trails(0.45, 0.78) } else { Feedback::echo(0.45) });
            frame.pass(self.history_pass).uniform([0.4f32, 0.0, 0.0, 0.0]);
            frame.ui_text(Vec2::new(2.0, 2.0), "BUNDLE 6", Color::WHITE);
        }
    }

    let mut cfg = Config::new("no alloc bundle6");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles: 2048, max_streaks: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Bundle6Game::init).unwrap();

    // Warm up simulation, FxPool, GPU targets, Fluid, Frame History, Feedback, and custom pass.
    for _ in 0..6 {
        h.step();
    }
    assert!(h.engine.renderer.particles.additive_drawn(), "Pass 9 additive particles must have drawn during warmup");

    let mut allocs = 0u64;
    for _ in 0..20 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        {
            let mut f = h.engine.renderer.begin_frame();
            h.engine.game.draw(&mut f);
        }
        allocs += ALLOCATIONS.with(|c| c.get()) - before;
        // Submit the frame outside the CPU counter so wgpu's internal submit allocations are excluded,
        // while still draining FxPool pending bursts and advancing Frame History ping-pong cleanly.
        h.render();
    }
    assert_eq!(allocs, 0, "combined advance + recording allocated {allocs} times");
    assert!(h.engine.renderer.particles.additive_drawn(), "Pass 9 additive particles remained active");
}

/// Recording and advancing frames with many features active at once — **Rich Text**
/// (`Frame::rich_text_box` & `Frame::ui_rich_text_box` with `{color}`, `{wave}`, `{shake}`,
/// registered `{icon:...}`, and typewriter `.reveal`), nested hardware **UI Clip**
/// (`Frame::with_ui_clip`), deterministic CPU `sim::FogMap` (`reveal_los`, `reveal_cone_los`,
/// `hash_into`) + GPU SDF **Fog of War** (`Frame::fog_map`, `Frame::fog_viewer` circle & cone),
/// and `StaticBatch` custom materials driven by live per-frame **Material Uniform** updates
/// (`Frame::material_uniform`) — allocates nothing once warm (rule R4).
#[test]
fn bundle7_rich_text_ui_clips_fog_of_war_and_material_uniforms_do_not_allocate() {
    use bytemuck::{Pod, Zeroable};
    use voidlith::headless::HeadlessGame;

    #[repr(C)]
    #[derive(Copy, Clone, Pod, Zeroable)]
    struct MatParams {
        tint: [f32; 4],
        pulse: f32,
        speed: f32,
        _pad: [f32; 2],
    }

    #[derive(Clone)]
    struct Bundle7Game {
        tick: u64,
        font: FontId,
        mat: MaterialId,
        fog_map: FogMap,
    }

    const WORLD_RICH: &str = "{wave}{color:#7cd0ff}SANCTUM{/}{/} {icon:gem}";
    const UI_RICH: &str = "{icon:gem} {color:#ffe886}Torch{/} lit! {shake}{color:#ff6870}Danger{/}{/} lurks in the {wave}{color:#7cd0ff}vault{/}{/}.";

    impl Bundle7Game {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.gfx.set_palette(Some(Palette::from_hex(&[0x060810, 0x182038, 0x445278, 0x7cd0ff, 0xff6870, 0xffe886, 0xffffff])));
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.fog = FogSettings::on();

            let terrain = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
            terrain.generate_materials(|x, y| ((44..50).contains(&x) && !(24..40).contains(&y)).then_some(([70, 80, 105, 255], Material::Rock)));

            let icon_px = [124u8, 208, 255, 255].repeat(6 * 6);
            let icon = ctx.gfx.add_sprite(6, 6, &icon_px, None, (0, 0)).unwrap();
            ctx.gfx.register_icon("gem", icon).unwrap();

            let crystal_px = [92u8, 180, 248, 255].repeat(8 * 10);
            let crystal = ctx.gfx.add_sprite(8, 10, &crystal_px, None, (4, 10)).unwrap();

            let shader = "
struct Params { tint: vec4f, pulse: f32, speed: f32, _p0: f32, _p1: f32 };
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    let w = 0.5 + 0.5 * sin(in.time * params.speed + in.world.x * 0.1);
    out.albedo = mix(out.albedo, params.tint.rgb, 0.4 * w);
    out.emissive = max(out.emissive, params.pulse * (0.5 + 0.5 * w));
    return out;
}
";
            let mat = ctx.gfx.material_wgsl("b7_mat.wgsl", shader).unwrap();
            ctx.gfx.set_material_uniform(mat, MatParams { tint: [0.4, 0.85, 1.0, 1.0], pulse: 1.2, speed: 3.0, _pad: [0.0; 2] });

            let mut batch = StaticBatch::new();
            for x in [20.0f32, 34.0, 64.0, 78.0] {
                batch.sprite(crystal, Vec2::new(x, 42.0)).layer(18).casts_shadow().material(mat);
            }
            ctx.gfx.static_batch(&batch).unwrap();

            let font = ctx.gfx.small_font();
            let mut fog_map = FogMap::new(Vec2::ZERO, 4.0);
            fog_map.reveal_los(&ctx.world, Vec2::new(28.0, 32.0), 28.0);
            Bundle7Game { tick: 0, font, mat, fog_map }
        }
    }

    impl Game for Bundle7Game {

        fn update(&mut self, ctx: &mut Ctx) {
            self.tick += 1;
            let x = 24.0 + ((self.tick % 20) as f32) * 0.5;
            let pos = Vec2::new(x, 32.0);
            let ang = (self.tick as f32 * 0.12).sin() * 0.4;
            let dir = Vec2::new(ang.cos(), ang.sin());
            self.fog_map.reveal_los(&ctx.world, pos, 28.0);
            self.fog_map.reveal_cone_los(&ctx.world, pos, 56.0, dir, 0.5);
            let mut h = StateHash::new();
            self.fog_map.hash_into(&mut h);
            std::hint::black_box((h.finish(), self.fog_map.is_explored(pos), self.fog_map.explored_ratio()));
        }

        fn draw(&self, frame: &mut Frame) {
            let t = self.tick as f32 / 60.0;
            let x = 24.0 + ((self.tick % 20) as f32) * 0.5;
            let pos = Vec2::new(x, 32.0);
            let ang = (self.tick as f32 * 0.12).sin() * 0.4;
            let dir = Vec2::new(ang.cos(), ang.sin());

            frame.camera(Vec2::new(48.0, 32.0));
            frame.material_uniform(self.mat, MatParams { tint: [0.4, 0.85, 1.0, 1.0], pulse: 1.0 + 0.4 * t.sin(), speed: 3.0, _pad: [0.0; 2] });
            frame.fog_map(&self.fog_map);
            frame.fog_viewer(FogViewer::circle(pos, 28.0).soft_edge(4.0));
            frame.fog_viewer(FogViewer::cone(pos, 56.0, dir, 0.5).soft_edge(6.0));
            assert_eq!(frame.fog_viewer_count(), 2);

            frame.light(Light::point(pos, 60.0).color(Color::hex(0xffd888)).intensity(1.2));
            frame.rich_text_box(
                self.font,
                Vec2::new(10.0, 10.0),
                76.0,
                Align::Center,
                WORLD_RICH,
                RichTextStyle::new().layer(24).unlit().outline(Color::hex(0x060810)).reveal(4 + (self.tick as usize % 12)),
            );
            frame.with_ui_clip(Vec2::new(2.0, 40.0), Vec2::new(92.0, 22.0), |outer| {
                outer.with_ui_clip(Vec2::new(4.0, 42.0), Vec2::new(88.0, 18.0), |inner| {
                    inner.ui_rich_text_box(
                        self.font,
                        Vec2::new(6.0, 43.0),
                        84.0,
                        Align::Left,
                        UI_RICH,
                        RichTextStyle::new().color(Color::WHITE).outline(Color::hex(0x060810)).reveal(8 + (self.tick as usize % 40)),
                    );
                });
            });
        }
    }

    let mut cfg = Config::new("no alloc bundle7");
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 512, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Bundle7Game::init).unwrap();

    // Warm up GPU targets, FogMap upload, Rich Text icon/font layout, UI Clips, and Material Uniforms.
    for _ in 0..6 {
        h.step();
    }
    assert!(h.engine.renderer.fog_map_uploads() >= 1, "FogMap must have uploaded to the GPU during warmup");

    let mut allocs = 0u64;
    for _ in 0..20 {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        {
            let mut f = h.engine.renderer.begin_frame();
            h.engine.game.draw(&mut f);
        }
        allocs += ALLOCATIONS.with(|c| c.get()) - before;
        // Submit outside the CPU allocation counter so wgpu's internal submit allocations are excluded.
        h.render();
    }
    assert_eq!(allocs, 0, "combined advance + recording allocated {allocs} times");
}

/// Rule R9: with `keep_clips(0)` and `keep_bugs(0)` (default
/// off), stepping ticks and recording frames through `Engine` — including `BugKeys` polling,
/// `ClipKeys` polling, idle `CheckpointRing` checks, deferred save/load/bug drain checks, and
/// idle `GpuReadback` checks — performs zero heap allocations and allocates zero GPU staging
/// buffers once warm.
#[test]
fn bundle8_world_save_clips_and_bugs_off_allocate_nothing() {
    use voidlith::headless::HeadlessGame;

    #[derive(Clone)]
    struct Bundle8OffGame {
        tick: u64,
        hero: ActorId,
        sprite: Sprite,
    }

    impl Bundle8OffGame {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.gfx.settings.lighting = true;
            let terrain = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
            terrain.generate_materials(|_, y| (y >= 48).then_some(([90, 84, 78, 255], Material::Rock)));
            let px = [200u8, 180, 120, 255].repeat(8 * 8);
            let sprite = ctx.gfx.add_sprite(8, 8, &px, None, (4, 8)).unwrap();
            let hero = ctx.actors.spawn(Actor { half_width: 4.0, height: 8.0, ..Actor::at(Vec2::new(48.0, 40.0)) }).unwrap();
            Bundle8OffGame { tick: 0, hero, sprite }
        }
    }

    impl Game for Bundle8OffGame {

        fn update(&mut self, ctx: &mut Ctx) {
            self.tick += 1;
            if let Some(a) = ctx.actors.get_mut(self.hero) {
                a.vel.x = if (self.tick / 30) % 2 == 0 { 0.4 } else { -0.4 };
            }
            ctx.gfx.particles.spawn(Spawn {
                pos: Vec2::new(48.0, 36.0),
                vel: Vec2::new(0.2, -0.5),
                rgb: [255, 190, 80],
                life: 20.0,
                kind: 0,
            });
            std::hint::black_box(ctx.last_save_result().is_some());
        }

        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(48.0, 32.0));
            frame.sprite(self.sprite, Vec2::new(48.0, 40.0)).layer(20);
            frame.light(Light::point(Vec2::new(48.0, 28.0), 48.0).color(Color::hex(0xffd890)).intensity(1.1));
            frame.ui_text(Vec2::new(2.0, 2.0), "BUNDLE 8 OFF", Color::WHITE);
        }

        fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
            voidlith::save::to_json(&self.tick).map(Some)
        }

        fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
            self.tick = voidlith::save::from_json(bytes)?;
            Ok(())
        }
    }

    let mut cfg = Config::new("no alloc bundle8 off");
    cfg.save_version = "1".into();
    cfg.gfx = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 128, max_particles: 256, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Bundle8OffGame::init).unwrap();

    // Default off, and explicitly toggling 0 leaves everything inactive with no allocations.
    assert!(!h.engine.clips_kept());
    assert_eq!(h.engine.bugs_kept(), 0);
    h.engine.keep_clips(0);
    h.engine.keep_bugs(0);
    assert!(!h.engine.clips_kept());
    assert_eq!(h.engine.bugs_kept(), 0);
    assert_eq!(h.engine.checkpoint_count(), 0);
    assert_eq!(h.engine.input_log_len(), 0);
    assert!(!h.engine.renderer.has_pending_gpu_save());
    assert!(!h.engine.renderer.has_gpu_save_staging());

    // Warm up simulation, particles, and GPU targets.
    for _ in 0..8 {
        h.step();
    }

    let mut allocs = 0u64;
    for i in 0..30 {
        // Exercise BugKeys::save (F4) polling while keep_bugs(0) is inactive: must be a zero-alloc no-op.
        h.engine.input.set_key(Key::F4, i % 10 == 5);
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        {
            let mut f = h.engine.renderer.begin_frame();
            h.engine.game.draw(&mut f);
        }
        allocs += ALLOCATIONS.with(|c| c.get()) - before;
        // Submit outside the CPU allocation counter so wgpu's internal submit allocations are excluded;
        // also runs Engine::step_checkpoints_after_render idle check.
        h.render();
    }

    assert_eq!(allocs, 0, "off-path advance + recording allocated {allocs} times");
    assert_eq!(h.engine.checkpoint_count(), 0);
    assert_eq!(h.engine.input_log_len(), 0);
    assert!(!h.engine.renderer.has_pending_gpu_save());
    assert!(!h.engine.renderer.has_gpu_save_staging());
    assert!(h.engine.last_save_result().is_none());
    assert!(h.engine.last_bug_report().is_none());
}

/// A rewind ring whose oldest snapshots are past the edit log (SPEC 15.2): working out how
/// far back a rewind reaches, each tick recorded and each tick held, allocates nothing.
#[test]
fn a_rewind_ring_past_the_edit_log_reaches_back_without_allocating() {
    #[derive(Clone)]
    struct Digger {
        steps: u32,
    }
    impl Digger {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
            // Far shorter than the holes dug in the ticks the ring keeps.
            ctx.world.keep_edits(200);
            Digger { steps: 0 }
        }
    }

    impl Game for Digger {
        fn update(&mut self, ctx: &mut Ctx) {
            // A hole dug and filled again in turn, so the edits never run out.
            let terrain = ctx.world.terrain.as_mut().unwrap();
            match self.steps % 10 {
                0 => terrain.carve_circle(Vec2::new(64.0, 44.0), 3.0, |_| {}),
                5 => terrain.paint_circle(Vec2::new(64.0, 44.0), 3.0, [120, 90, 60, 255]),
                _ => {}
            }
            self.steps += 1;
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Digger::init).unwrap();
    h.engine.keep_rewind(300);
    let hold = |h: &mut voidlith::headless::HeadlessGame<Digger>, ticks: u32| {
        h.engine.time.rewinding(true);
        for _ in 0..ticks {
            h.engine.tick();
        }
        h.engine.time.rewinding(false);
    };
    for _ in 0..400 {
        h.engine.tick();
    }
    hold(&mut h, 20);
    for _ in 0..400 {
        h.engine.tick();
    }
    let reach = h.engine.time.rewind_range();
    assert!(reach > 0 && reach < 300, "the oldest snapshots are past the edit log: reach {reach}");

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..100 {
        h.engine.tick();
    }
    hold(&mut h, 300);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "reaching back past the edit log allocated {} times", after - before);
}

/// Levels (SPEC 8.8): a game inside a level, with hot reload on, pays
/// for the level when it is entered and nothing after: ticks and frames allocate nothing.
/// (A game that never enters one is `bundle8_world_save_clips_and_bugs_off_allocate_nothing`.)
#[test]
fn a_level_once_entered_costs_no_allocation_in_later_ticks() {
    use voidlith::headless::HeadlessGame;
    use voidlith::engine::hot_reload::POLL_INTERVAL_FRAMES;

    #[derive(Clone)]
    struct Inside {
        entered: u32,
    }
    impl Inside {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            ctx.actors.spawn(Actor { survives_level: true, ..Actor::at(Vec2::new(8.0, 8.0)) }).unwrap();
            ctx.enter_level("tests/assets/tiled/levels/halls.world", "west").unwrap();
            Inside { entered: 0 }
        }
    }

    impl Game for Inside {
        fn update(&mut self, ctx: &mut Ctx) {
            std::hint::black_box(ctx.world.level_bounds());
        }
        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(128.0, 64.0));
        }
        fn level_entered(&mut self, _: &mut Ctx) {
            self.entered += 1;
        }
    }

    let mut cfg = Config::new("no alloc level");
    cfg.gfx = GfxConfig { virtual_size: (256, 128), guard: 8, max_sprites: 128, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Inside::init).unwrap();
    assert_eq!((h.engine.game.entered, h.engine.actors.len()), (1, 3));
    // The warm-up and the counted frames each hold a poll of the level's watched files.
    for _ in 0..=POLL_INTERVAL_FRAMES {
        h.step();
    }

    let mut allocs = 0u64;
    for _ in 0..=POLL_INTERVAL_FRAMES {
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.advance(1.0 / 60.0);
        {
            let mut f = h.engine.renderer.begin_frame();
            h.engine.game.draw(&mut f);
        }
        allocs += ALLOCATIONS.with(|c| c.get()) - before;
        h.render();
    }
    assert_eq!(allocs, 0, "ticks and frames inside a level allocated {allocs} times");
    assert_eq!(h.engine.game.entered, 1);
}

/// Rule R9 for Moving Solids (SPEC 15.3): a world that has none takes no memory for them,
/// not even the memory a first use takes, and a tick and the solid queries allocate nothing.
#[test]
fn a_world_without_moving_solids_pays_nothing_for_them() {
    let mut actors = Actors::new(64);
    for i in 0..32 {
        actors.spawn(Actor::at(Vec2::new(i as f32 * 8.0, 40.0))).unwrap();
    }
    let before = ALLOCATIONS.with(|c| c.get());
    let mut world = World::new();
    let mut solid = 0;
    for i in 0..200 {
        world.step_solids(&mut actors);
        let p = Vec2::new(i as f32, 40.0);
        solid += world.solid_point(p) as u32 + world.solid_box(p, p + Vec2::splat(8.0)) as u32 + !world.clear_between(Vec2::ZERO, p) as u32;
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(world.solids.is_empty() && world.solids.crushes().is_empty() && solid == 0);
    assert_eq!(after - before, 0, "a world with no Moving Solids allocated {} times for them", after - before);
}

/// Rule R4 for Moving Solids: making, moving and removing them, carrying, pushing and
/// crushing actors, a full store and a full Crush list allocate nothing once warm.
#[test]
fn moving_solids_do_not_allocate_once_warm() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    let mut world = World::new();
    world.create_terrain(800, 200, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 150).then_some((ROCK, Material::Rock)));
    let mut actors = Actors::new(128);
    // A row of actors on the floor under a press, more than the Crush list holds, and riders
    // on platforms.
    for i in 0..80 {
        actors.spawn(Actor::at(Vec2::new(10.0 + i as f32 * 8.0, 150.0))).unwrap();
    }
    let press = world.solids.add_box(IVec2::new(0, 100), UVec2::new(700, 10)).unwrap();
    world.solids.set_velocity(press, Vec2::new(0.0, 1.5));
    let platforms: Vec<SolidId> = (0..6).map(|i| world.solids.add_box(IVec2::new(i * 60, 40 + i * 4), UVec2::new(40, 4)).unwrap()).collect();
    for (i, &p) in platforms.iter().enumerate() {
        actors.spawn(Actor::at(Vec2::new(i as f32 * 60.0 + 20.0, 40.0 + i as f32 * 4.0))).unwrap();
        world.solids.set_velocity(p, Vec2::new(1.25, if i % 2 == 0 { -0.5 } else { 0.5 }));
    }
    let image: Vec<u8> = (0..32 * 16).flat_map(|i| [200, 100, 50, if i % 3 == 0 { 0 } else { 255 }]).collect();
    let pixel = |x: u32, y: u32| (x + y > 6).then_some(SolidPixel { rgba: ROCK, material: Material::Sand });
    let mut shapes = [world.solids.add_pixels(IVec2::new(400, -100), 32, 16, &image).unwrap(), world.solids.add_pixels_with(IVec2::new(500, -300), UVec2::new(120, 100), pixel).unwrap()];
    let tick = |world: &mut World, actors: &mut Actors| {
        world.step_solids(actors);
        actors.step(world, &[], 1000.0 / 60.0);
    };
    for _ in 0..40 {
        tick(&mut world, &mut actors);
    }

    let before = ALLOCATIONS.with(|c| c.get());
    let (mut most, mut pixels, mut refused) = (0, 0, 0);
    for n in 0..300i32 {
        for (i, &p) in platforms.iter().enumerate() {
            if n % 40 == 0 {
                let way = if (n as usize / 40 + i) % 2 == 0 { 1.0 } else { -1.0 };
                world.solids.set_velocity(p, Vec2::new(1.25 * way, 0.5 * way));
            }
        }
        if n % 7 == 0 {
            // Shapes come and go, and the store is filled to the brim and one past it.
            for id in shapes {
                assert!(world.solids.remove(id));
            }
            shapes = [world.solids.add_pixels(IVec2::new(400 + n % 50, -100), 32, 16, &image).unwrap(), world.solids.add_pixels_with(IVec2::new(500, -300 + n % 30), UVec2::new(120, 100), pixel).unwrap()];
            let room = MAX_MOVING_SOLIDS - world.solids.len();
            for i in 0..room as i32 {
                world.solids.add_box(IVec2::new(i * 3, -500), UVec2::new(2, 2)).unwrap();
            }
            refused += world.solids.add_box(IVec2::new(0, -600), UVec2::new(2, 2)).is_err() as u32;
            refused += world.solids.add_pixels(IVec2::new(0, -600), 32, 16, &image).is_err() as u32;
            let extra: [Option<SolidId>; MAX_MOVING_SOLIDS] = {
                let mut ids = [None; MAX_MOVING_SOLIDS];
                for (slot, (id, s)) in ids.iter_mut().zip(world.solids.iter()) {
                    *slot = (s.pos.y == -500).then_some(id);
                }
                ids
            };
            for id in extra.into_iter().flatten() {
                world.solids.remove(id);
            }
        }
        tick(&mut world, &mut actors);
        most = most.max(world.solids.crushes().len());
        pixels += world.solids.pixels(shapes[1]).filter(|(_, px)| px.material == Material::Sand).count();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "Moving Solids allocated {} times once warm", after - before);
    assert_eq!(most, MAX_CRUSHES, "the press pins more actors than the Crush list holds");
    assert!(world.solids.dropped_crushes() > 0 && refused == 2 * 43 && pixels > 0);
}

#[test]
fn solids_on_paths_cost_no_allocation() {
    use voidlith::sim::StateHash;
    use voidlith::world::solids::{PathMode, SolidPath, SolidsSnapshot};
    let mut world = World::new();
    world.create_terrain(800, 200, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 190).then_some(([90, 80, 70, 255], Material::Rock)));
    let mut actors = Actors::new(32);
    let modes = [PathMode::BackAndForth, PathMode::Loop, PathMode::Once];
    for i in 0..16i32 {
        let at = IVec2::new(i * 40, 20 + i * 8);
        let id = world.solids.add_box(at, UVec2::new(24, 4)).unwrap();
        let points = [at, at + IVec2::new(30, 0), at + IVec2::new(30, 12), at + IVec2::new(0, 12)];
        let path = SolidPath::new(&points, 65_536 * (1 + i % 3) / 2, modes[i as usize % 3], (i % 4) as u16 * 3).unwrap();
        assert!(world.solids.set_path(id, path));
        actors.spawn(Actor::at(Vec2::new(at.x as f32 + 12.0, at.y as f32))).unwrap();
    }
    let mut ring: Vec<SolidsSnapshot> = (0..8).map(|_| SolidsSnapshot::default()).collect();
    let mut run = |world: &mut World, actors: &mut Actors, ticks: std::ops::Range<usize>| {
        let mut sum = 0u64;
        for n in ticks {
            world.solids.save(&mut ring[n % 8]);
            world.step_solids(actors);
            actors.step(world, &[], 1000.0 / 60.0);
            let mut hash = StateHash::new();
            world.solids.hash_into(&mut hash);
            sum = sum.wrapping_add(hash.finish());
            if n % 5 == 4 {
                let back = &ring[(n - 3) % 8];
                assert!(world.solids.can_restore(back));
                world.solids.restore(back);
            }
        }
        sum
    };
    run(&mut world, &mut actors, 8..120);
    let before = ALLOCATIONS.with(|c| c.get());
    let sum = run(&mut world, &mut actors, 120..900);
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "Moving Solids on paths allocated {} times once warm", after - before);
    assert_ne!(sum, 0);
    assert!(world.solids.iter().all(|(id, _)| world.solids.path(id).is_some()));
}

/// Rule R4 for drawing Moving Solids (SPEC 15.3): once warm, the work a frame does to pick the
/// solids it draws, and the tick that moves them, allocate nothing, for one solid or for nine. The
/// count leaves out `render` itself, whose wgpu allocations vary from run to run with what else
/// the machine runs; the solids' upload and draw are wgpu calls on buffers made once.
#[test]
fn drawing_moving_solids_allocates_nothing_once_warm() {
    let frames = |many: bool| {
        let mut h = Headless::new(GfxConfig { virtual_size: (96, 64), ..Default::default() }, 1).unwrap();
        let mut actors = Actors::new(1);
        let world = &mut h.world;
        let one = world.solids.add_box(IVec2::new(0, 10), UVec2::new(8, 4)).unwrap();
        world.solids.set_velocity(one, Vec2::new(0.5, 0.25));
        if many {
            for i in 1..8 {
                let id = world.solids.add_box(IVec2::new(i * 10, 10), UVec2::new(8, 4)).unwrap();
                world.solids.set_velocity(id, Vec2::new(0.5, 0.25));
            }
            let pixel = |x: u32, y: u32| ((x + y) % 3 != 0).then_some(SolidPixel { rgba: [200, 90, 40, 255], material: Material::Rock });
            let id = world.solids.add_pixels_with(IVec2::new(10, 30), UVec2::new(70, 20), pixel).unwrap();
            world.solids.set_velocity(id, Vec2::new(0.5, 0.0));
        }
        let frame = |h: &mut Headless, actors: &mut Actors| {
            h.world.step_solids(actors);
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            drop(f);
            h.render();
        };
        for _ in 0..4 {
            frame(&mut h, &mut actors);
        }
        let (mut allocated, mut shown) = (0, 0);
        for _ in 0..20 {
            frame(&mut h, &mut actors);
            let before = ALLOCATIONS.with(|c| c.get());
            h.world.step_solids(&mut actors);
            shown = h.renderer.moving_solids_in_view(&h.world);
            allocated += ALLOCATIONS.with(|c| c.get()) - before;
        }
        (allocated, shown)
    };
    let ((many, shown_many), (one, shown_one)) = (frames(true), frames(false));
    assert_eq!((shown_many, shown_one), (9, 1), "the frames did not show the solids this test measures");
    assert_eq!((many, one), (0, 0), "20 frames allocated {many} times for nine Moving Solids and {one} for one");
}

/// Rule R4 for Tiled image layers, world staging, and `FramePlan::build` (SPEC 8.8):
/// staging three repeated pictures (one with parallax) and building a `FramePlan` over a moving
/// view allocates nothing once warm, runs purely on CPU, and records pieces covering the view.
#[test]
fn drawing_repeated_image_layers_does_not_allocate() {
    use voidlith::gfx::frame::FrameData;
    use voidlith::gfx::frame_plan::{CompiledFeatures, CustomPassSummary, FilmMode, FramePlan, FramePlanInput, StageWorldInput, stage_world};
    use voidlith::sim::bubbles::Bubbles;
    use voidlith::sim::transition::TransitionLook;
    use voidlith::world::tilemap::MapImage;

    let sprite = Sprite(10);
    let image = |layer: u8, parallax: Vec2| MapImage { sprite, pos: Vec2::new(3.0, 5.0), size: Vec2::splat(32.0), layer, parallax, repeat: (true, true), opacity: 0.75, visible: true };
    let mut world = World::new();
    let index = world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), Vec::new(), Vec::new());
    world.tilemaps[index].set_images(vec![image(8, Vec2::ONE), image(9, Vec2::splat(0.5)), image(10, Vec2::ONE)]);

    let mut data = FrameData::new(4096, 64, 256, 64, 16, 16, 16, 256, 64, 64, 192);
    let layers = vec![[1.0, 1.0, 0.0, 0.0]; 256];
    let settings = Settings::default();
    let (mut allocated, mut recorded) = (0, 0);
    for k in 0..40 {
        let at = Vec2::new(k as f32 * 7.0 - 100.0, k as f32 * 3.0 - 60.0);
        data.clear();
        data.camera = at + Vec2::new(160.0, 90.0);
        let before = ALLOCATIONS.with(|c| c.get());
        let report = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (384, 244),
                origin: at,
                tile_ms: k as u64 * 16,
                pixel_snap: settings.pixel_snap,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        let plan = FramePlan::build(&FramePlanInput {
            settings: &settings,
            virtual_size: (320, 180),
            guard: 32,
            internal: (384, 244),
            out_size: (640, 360),
            camera: data.camera,
            camera_zoom: data.camera_zoom,
            shake: data.shake,
            tick: k as u64,
            world_tick: k as u64,
            tile_ms: k as u64 * 16,
            alpha: 0.0,
            tick_rate: 60.0,
            effective_sky: [settings.ambient, settings.sky_top, settings.sky_bottom],
            wet: [0.0; 4],
            impact: 0.0,
            any_palette: false,
            film: FilmMode::Off,
            atlas_page_size: 2048,
            transition: TransitionLook::NONE,
            has_distort_rings: false,
            has_distort_sprites: false,
            has_palette_regions: report.bubble_regions_staged > 0,
            has_palette_masks: false,
            has_vol_lights: !data.vol_lights.is_empty(),
            has_water: false,
            raster_active: false,
            frame_feedback: None,
            has_silhouettes: !data.silhouettes.is_empty(),
            batches_has_silhouettes: false,
            has_overlay: !data.overlay.is_empty(),
            overlay_clear: true,
            sim_steps: 0,
            particles_any_live: false,
            custom: CustomPassSummary::default(),
            features: CompiledFeatures::CURRENT,
        });
        std::hint::black_box(plan);
        if k >= 8 {
            allocated += ALLOCATIONS.with(|c| c.get()) - before;
        }
        recorded = report.map_images_staged;
    }
    assert!((3 * 60..=3 * 130).contains(&recorded), "{recorded} pieces recorded for three layers");
    assert_eq!(allocated, 0, "32 frames of stage_world + FramePlan::build allocated {allocated} times");
}

/// Rule R4 for Moving Solids in snapshots and rewinds: with edits kept, box solids that Crush
/// actors, a pixel shape made and removed every few ticks, a snapshot into a ring every tick
/// and a rewind now and then allocate nothing once warm.
#[test]
fn recording_and_rewinding_moving_solids_does_not_allocate_once_warm() {
    #[derive(Clone)]
    struct Yard {
        shapes: [Option<SolidId>; 4],
        press: SolidId,
        platform: SolidId,
        crushes: u32,
    }
    impl Yard {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 60).then_some([120, 90, 60, 255]));
            ctx.world.keep_edits(1 << 14);
            for i in 0..6 {
                ctx.actors.spawn(Actor::at(Vec2::new(10.0 + i as f32 * 6.0, 60.0))).unwrap();
            }
            ctx.actors.spawn(Actor::at(Vec2::new(70.0, 40.0))).unwrap();
            let solids = &mut ctx.world.solids;
            let press = solids.add_box(IVec2::new(0, 20), UVec2::new(48, 4)).unwrap();
            let platform = solids.add_box(IVec2::new(60, 40), UVec2::new(24, 3)).unwrap();
            Yard { shapes: [None; 4], press, platform, crushes: 0 }
        }
    }

    impl Game for Yard {
        fn update(&mut self, ctx: &mut Ctx) {
            let sim = &mut *ctx.sim;
            let tick = sim.time.tick;
            self.crushes += sim.world.solids.crushes().len() as u32;
            let solids = &mut sim.world.solids;
            let phase = tick % 100;
            solids.set_velocity(self.press, Vec2::new(0.0, if phase < 40 { 1.0 } else if phase < 80 { -0.7 } else { 0.0 }));
            solids.set_velocity(self.platform, Vec2::new(if (tick / 40) % 2 == 0 { 0.5 } else { -0.5 }, 0.0));
            if tick % 7 == 3 {
                let slot = (tick / 7) as usize % 4;
                if let Some(old) = self.shapes[slot].take() {
                    solids.remove(old);
                }
                let (x, w) = (sim.rng.below(90) as i32, 4 + sim.rng.below(6));
                let pixel = |px: u32, py: u32| ((px + py) % 5 != 0).then_some(SolidPixel { rgba: [200, 90, 40, 255], material: Material::Rock });
                self.shapes[slot] = solids.add_pixels_with(IVec2::new(x, (slot * 4) as i32), UVec2::new(w, 3), pixel).ok();
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Yard::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut play = |h: &mut voidlith::headless::HeadlessGame<Yard>, ticks: u32| {
        for n in 0..ticks {
            h.engine.record(&mut ring);
            h.engine.tick();
            if n % 90 == 89 {
                let back = h.engine.time.tick - 60;
                assert_eq!(h.engine.rewind(&mut ring, back), Ok(back));
            }
        }
    };
    play(&mut h, 1500);
    assert!(h.engine.game.crushes > 100, "the press made {} Crushes", h.engine.game.crushes);
    let before = ALLOCATIONS.with(|c| c.get());
    play(&mut h, 900);
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(h.engine.world.solids.len() >= 5);
    assert_eq!(after - before, 0, "recording and rewinding Moving Solids allocated {} times once warm", after - before);
}

/// Rule R9 for Fragments (SPEC 13.1): a terrain that does not look for them does no work for
/// them, whatever is carved, blown up or flows, and one that looked for them and stopped
/// has given back every byte it took for it.
#[test]
fn a_terrain_without_fragment_detection_pays_nothing_for_it() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    // A slab hanging by a stem, a block of sand in the air beside it, and a floor.
    let scene = |x: u32, y: u32| match (x, y) {
        (_, 110..) | (40..80, 30..44) | (60, 0..30) => Some((ROCK, Material::Rock)),
        (110..150, 20..50) => Some(([220, 190, 110, 255], Material::Sand)),
        _ => None,
    };
    let mut world = World::new();
    world.create_terrain(192, 128, Vec2::ZERO, 10).generate_materials(scene);
    let mut actors = Actors::new(4);
    let run = |world: &mut World, actors: &mut Actors, from: u64| {
        let (mut moved, mut searched) = (0, 0);
        for tick in from..from + 150 {
            let terrain = world.terrain.as_mut().unwrap();
            match tick % 50 {
                0 => terrain.carve_circle(Vec2::new(60.5, 10.0), 2.0, |_| {}),
                10 => drop(terrain.explode(Vec2::new(84.0 + (tick % 100) as f32 * 0.1, 37.0), 6.0, 0, |_| {})),
                _ => {}
            }
            moved += world.simulate_materials(tick, 0.0, &Bubbles::EMPTY);
            world.step_solids(actors);
            searched += world.terrain.as_ref().unwrap().fragment_pixels_searched();
        }
        (moved, searched)
    };
    run(&mut world, &mut actors, 0);
    world.terrain.as_mut().unwrap().generate_materials(scene);
    let before = ALLOCATIONS.with(|c| c.get());
    let (moved, searched) = run(&mut world, &mut actors, 150);
    let after = ALLOCATIONS.with(|c| c.get());
    let terrain = world.terrain.as_mut().unwrap();
    assert!(moved > 1000, "the sand fell and the blasts threw pixels: {moved} pixels moved");
    assert!(terrain.solid_at(50, 36) && !terrain.solid_at(60, 10) && !terrain.solid_at(79, 37), "the slab was cut loose and bitten, and hangs");
    assert!(world.solids.is_empty() && searched == 0, "with detection off nothing is searched: {searched}");
    assert_eq!(after - before, 0, "a terrain with Fragment detection off allocated {} times", after - before);

    let held = HELD.with(|c| c.get());
    terrain.set_fragments(Some(FragmentSettings::default()));
    let taken = HELD.with(|c| c.get()) - held;
    assert!(taken >= 192 * 128 / 4 + 16_000 * 12, "turned on, it takes its memory at once: {taken} bytes");
    terrain.carve_circle(Vec2::new(100.5, 112.0), 3.0, |_| {});
    world.step_solids(&mut actors);
    let terrain = world.terrain.as_mut().unwrap();
    assert!(terrain.fragment_pixels_searched() > 0, "and looks into what is carved");
    terrain.set_fragments(None);
    let left = HELD.with(|c| c.get()) - held;
    assert_eq!(left, 0, "turned off again, the terrain still holds {left} of the {taken} bytes");
    world.step_solids(&mut actors);
    assert_eq!(world.terrain.as_ref().unwrap().fragment_pixels_searched(), 0);
}

/// Rule R4 for Fragments: once one slab was cut, lifted out of the terrain, fell and landed,
/// and one chip crumbled to sand, more of the same allocate nothing, with the edits kept for
/// a rewind.
#[test]
fn finding_lifting_and_landing_fragments_does_not_allocate_once_warm() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    // Five slabs of 40 by 14 pixels, each hanging by a stem, and beside each a chip of six
    // pixels on the end of a short stem of its own, over a floor. A cut at row 10 leaves
    // nothing of the short stem on the chip.
    let scene = |x: u32, y: u32| {
        let (place, lx) = (x / 70, x % 70);
        let slab = (10..50).contains(&lx) && (30..44).contains(&y) || (lx == 30 && y < 30);
        let chip = (58..61).contains(&lx) && (12..14).contains(&y) || (lx == 59 && y < 12);
        (place < 5 && (slab || chip) || y >= 110).then_some((ROCK, Material::Rock))
    };
    let mut world = World::new();
    world.keep_edits(1 << 16);
    let terrain = world.create_terrain(360, 128, Vec2::ZERO, 10);
    terrain.generate_materials(scene);
    terrain.set_fragments(Some(FragmentSettings::default()));
    let mut actors = Actors::new(8);
    actors.spawn(Actor::at(Vec2::new(200.0, 110.0))).unwrap();
    // Cuts both stems of one place and runs until its slab has landed and its chip lies
    // on the floor. Returns for how many ticks a Fragment was in flight.
    let cycle = |world: &mut World, actors: &mut Actors, place: u32| {
        let left = (place * 70) as f32;
        let terrain = world.terrain.as_mut().unwrap();
        terrain.carve_circle(Vec2::new(left + 30.5, 10.0), 2.0, |_| {});
        terrain.carve_circle(Vec2::new(left + 59.5, 10.0), 2.0, |_| {});
        let mut in_flight = 0;
        // Long enough for the chip's sand to reach the floor, a pixel a tick.
        for tick in 0..120 {
            world.simulate_materials(place as u64 * 120 + tick, 0.0, &Bubbles::EMPTY);
            world.step_solids(actors);
            actors.step(world, &[], 1000.0 / 60.0);
            in_flight += world.solids.iter().filter(|(_, solid)| solid.fragment).count();
        }
        in_flight
    };
    assert!(cycle(&mut world, &mut actors, 0) > 20);

    let before = ALLOCATIONS.with(|c| c.get());
    let mut in_flight = 0;
    for place in 1..5 {
        in_flight += cycle(&mut world, &mut actors, place);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    let terrain = world.terrain.as_ref().unwrap();
    assert!(in_flight > 4 * 20 && world.solids.is_empty(), "four more slabs fell and landed: {in_flight} ticks in flight");
    for place in 0..5 {
        let left = place * 70;
        assert!(!terrain.solid_at(left + 20, 36) && terrain.solid_at(left + 20, 105), "slab {place} lies on the floor");
        assert!(terrain.material_at(left + 59, 109) == Some(Material::Sand) && !terrain.solid_at(left + 59, 13), "chip {place} is sand on the floor");
    }
    assert_eq!(after - before, 0, "Fragments allocated {} times once warm", after - before);
}

/// Rule R4 for Fragments as simulation state (SPEC 13.1, 15.2): a ring that records every
/// tick while pieces are cut, fall and land, with rewinds across lifts and landings,
/// allocates nothing once warm.
#[test]
fn recording_and_rewinding_fragments_does_not_allocate_once_warm() {
    #[derive(Clone)]
    struct Quarry;
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    fn column(slot: u64) -> f32 {
        4.5 + 7.0 * slot as f32
    }
    impl Quarry {
        fn init(ctx: &mut Ctx) -> Self {
            let terrain = ctx.world.create_terrain(128, 64, Vec2::ZERO, 10);
            terrain.generate(|_, y| (y >= 48).then_some(ROCK));
            terrain.thrown.solids = 0.0;
            let mut fragments = FragmentSettings::default();
            fragments.min_pixels = 16;
            fragments.gravity = 0.5;
            terrain.set_fragments(Some(fragments));
            ctx.world.keep_edits(1 << 16);
            Quarry
        }
    }

    impl Game for Quarry {
        fn update(&mut self, ctx: &mut Ctx) {
            let tick = ctx.time.tick;
            let x = column((tick / 6) % 16);
            let terrain = ctx.world.terrain.as_mut().unwrap();
            match tick % 6 {
                0 => {
                    terrain.carve_circle(Vec2::new(x, 44.5), 12.0, |_| {});
                    terrain.paint_material(Vec2::new(x, 44.5), 8.0, ROCK, Material::Rock);
                    for y in 0..19 {
                        terrain.paint_material(Vec2::new(x, y as f32 + 0.5), 0.5, ROCK, Material::Rock);
                    }
                    terrain.paint_material(Vec2::new(x, 21.5), 2.0, ROCK, Material::Rock);
                }
                3 => terrain.carve_circle(Vec2::new(x, 10.5), 0.5, |_| {}),
                _ => {}
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Quarry::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut flight_ticks = 0;
    let mut play = |h: &mut voidlith::headless::HeadlessGame<Quarry>, ticks: u32| {
        for n in 0..ticks {
            h.engine.record(&mut ring);
            h.engine.tick();
            flight_ticks += h.engine.world.solids.iter().filter(|(_, s)| s.fragment).count();
            if n % 90 == 89 {
                let back = h.engine.time.tick - 60;
                assert_eq!(h.engine.rewind(&mut ring, back), Ok(back));
            }
        }
    };
    play(&mut h, 1500);
    let before = ALLOCATIONS.with(|c| c.get());
    play(&mut h, 900);
    let after = ALLOCATIONS.with(|c| c.get());
    assert!(flight_ticks > 500, "pieces were in the air on {flight_ticks} ticks");
    assert_eq!(after - before, 0, "recording and rewinding Fragments allocated {} times once warm", after - before);
}

/// Lua's own heap is not counted here, as in the other scripting tests.
#[cfg(feature = "lua")]
#[test]
fn scripted_moving_solids_and_their_crush_hooks_do_not_allocate_once_warm() {
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Press(ActorId);
    impl Press {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 60).then_some([120, 90, 60, 255]));
            let press = "return {
                spawn = function(self) self.vel = vec2(0, 1) end,
                update = function(self)
                    if self.pos.y <= 38 then self.vel = vec2(0, 1) end
                    if self.blocked_y == 'actor' then self.vel = vec2(0, -1) end
                end,
                crush = function(self, actor, dir, against) self.layer = (self.layer + 1) % 8 end,
            }";
            let victim = "return { crushed = function(self, solid, dir, against) self.health = self.health + dir.y end }";
            let maker = "return { spawn = function(self)
                local p = solids.add(vec2(60, 20), vec2(16, 3), { color = 0xff8000 })
                p.vel = vec2(0.5, 0)
                self.vars.p = p.id
            end, update = function(self)
                local p = solids.get(self.vars.p or 0)
                if p then p.vel = vec2(if p.blocked_x then -p.vel.x else p.vel.x, 0) end
            end }";
            ctx.scripts.load_source("press", press).unwrap();
            ctx.scripts.load_source("victim", victim).unwrap();
            ctx.scripts.load_source("maker", maker).unwrap();
            let id = ctx.spawn_scripted("victim", Actor::at(Vec2::new(20.0, 60.0))).unwrap();
            ctx.spawn_scripted("maker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
            let top = ctx.world.solids.add_box(IVec2::new(12, 10), UVec2::new(16, 4)).unwrap();
            ctx.attach_solid(top, "press", &[]);
            Press(id)
        }
    }

    impl Game for Press {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Press::init).unwrap();
    for _ in 0..600 {
        h.engine.tick();
    }
    let hits = h.engine.actors.get(h.engine.game.0).unwrap().health;
    assert!(hits > 20.0, "the press crushed the actor {hits} times");
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..600 {
        h.engine.tick();
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
    assert!(h.engine.actors.get(h.engine.game.0).unwrap().health > hits, "it went on pressing");
    assert_eq!(after - before, 0, "600 ticks with scripted solids allocated {} times once warm", after - before);
}

/// Rule R4 for Fragments in liquid (SPEC 13.1): once one slab has sunk into a pool and
/// landed, with the water it lay in moved out of its way, more of the same allocate
/// nothing, with the edits kept for a rewind.
#[test]
fn sinking_and_landing_fragments_in_liquid_does_not_allocate_once_warm() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    // Four slabs of 40 by 14 pixels, each hanging by a stem over a basin of its own with
    // 40 rows of water in it.
    let scene = |x: u32, y: u32| {
        let (place, lx) = (x / 70, x % 70);
        let slab = (10..50).contains(&lx) && (30..44).contains(&y) || (lx == 30 && y < 30);
        let wall = (lx < 4 || lx >= 66) && y >= 50;
        match () {
            _ if place < 4 && (slab || wall) || y >= 110 => Some((ROCK, Material::Rock)),
            _ if place < 4 && (70..110).contains(&y) => Some(([40, 90, 200, 1], Material::Water)),
            _ => None,
        }
    };
    let mut world = World::new();
    world.keep_edits(1 << 16);
    let terrain = world.create_terrain(280, 128, Vec2::ZERO, 10);
    terrain.generate_materials(scene);
    terrain.set_fragments(Some(FragmentSettings::default()));
    let mut actors = Actors::new(8);
    let water = |world: &World| (0..128).flat_map(|y| (0..280).map(move |x| (x, y))).filter(|&(x, y)| world.terrain.as_ref().unwrap().material_at(x, y) == Some(Material::Water)).count();
    let all = water(&world);
    // Cuts the stem of one place and runs until its slab lies on the bed of its pool.
    // Returns for how many ticks the Fragment was under water.
    let cycle = |world: &mut World, actors: &mut Actors, place: u32| {
        world.terrain.as_mut().unwrap().carve_circle(Vec2::new((place * 70) as f32 + 30.5, 10.0), 2.0, |_| {});
        let mut sunk = 0;
        for tick in 0..150 {
            world.simulate_materials(place as u64 * 150 + tick, 0.0, &Bubbles::EMPTY);
            world.step_solids(actors);
            actors.step(world, &[], 1000.0 / 60.0);
            sunk += world.solids.iter().filter(|(_, solid)| solid.fragment && solid.pos.y + solid.size.y as i32 > 70).count();
        }
        sunk
    };
    assert!(cycle(&mut world, &mut actors, 0) > 10);

    let before = ALLOCATIONS.with(|c| c.get());
    let mut sunk = 0;
    for place in 1..4 {
        sunk += cycle(&mut world, &mut actors, place);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    let terrain = world.terrain.as_ref().unwrap();
    assert!(sunk > 3 * 10 && world.solids.is_empty(), "three more slabs sank and landed: {sunk} ticks under water");
    for place in 0..4 {
        assert!(terrain.solid_at(place * 70 + 20, 105) && !terrain.solid_at(place * 70 + 20, 36), "slab {place} lies on the bed of its pool");
    }
    assert_eq!(water(&world), all, "and no water was lost");
    assert_eq!(after - before, 0, "Fragments in liquid allocated {} times once warm", after - before);
}

/// The Sheet Editor's tab (SPEC 18.8) open and warm, on a grid sheet whose tag plays, with the
/// cursor going over the drawn frames and pressing on them, allocates nothing: a frame no more
/// often than with the panel closed, `advance` never (rule R4). Closed, the tab costs nothing
/// (rule R9): it is not looked at. Measured as the Object Editor's tab above is.
#[cfg(all(feature = "debug-overlay", feature = "aseprite"))]
#[test]
fn the_sheet_editor_tab_open_and_warm_does_not_allocate() {
    use voidlith::assets::{Grid, LoadOpts};
    use voidlith::engine::tuning::TuneTab;
    use voidlith::headless::HeadlessGame;
    /// Draws a frame of the sheet in the world itself, so that a fixed cost of the sprite pass
    /// inside wgpu, which a frame with any world sprite pays, is evened out: it is in the
    /// frames with the panel closed too, not counted against the tab.
    #[derive(Clone)]
    struct WithSheet(Sprite);
    impl WithSheet {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = false;
            let opts = LoadOpts::new(Pivot::Center).grid(Grid::new(6, 5).margin(2).spacing(1));
            let id = ctx.assets.load_sheet_with(ctx.gfx, "grid", "tests/assets/grid.png", opts).unwrap();
            WithSheet(ctx.assets.sheet(id).frames[0])
        }
    }
    impl Game for WithSheet {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, frame: &mut Frame) {
            frame.debug_rect(Vec2::ZERO, Vec2::splat(4.0), Color::WHITE);
            frame.sprite(self.0, Vec2::new(40.0, 20.0));
        }
    }
    let mut cfg = Config::new("no alloc sheets");
    cfg.gfx = GfxConfig { virtual_size: (192, 96), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, WithSheet::init).unwrap();
    h.engine.set_tune_tab(TuneTab::Sheets);
    h.engine.set_tune_panel(true);
    for _ in 0..180 {
        h.step();
    }
    let (first, last) = (h.engine.tune_sheet_cell(0).unwrap(), h.engine.tune_sheet_cell(4).unwrap());
    // 60 frames of the cursor sweeping from frame 0's cell to frame 4's and back, a press every
    // 15 frames below the sheet, on no frame: a press on a frame sets a tag's range, an edit
    // that writes the sidecar.
    let counted = |h: &mut HeadlessGame<WithSheet>| {
        let (mut frame, mut advance) = (0, 0);
        for i in 0..90 {
            let along = (i % 30).min(30 - i % 30) as f32 / 15.0;
            let below = Vec2::new(first.centre().x, last.min.y + last.size.y * 3.0);
            h.engine.input.mouse_window = if i % 15 == 0 { below } else { first.centre().lerp(last.centre(), along) };
            h.engine.input.set_mouse_button(MouseButton::Left, i % 15 == 0);
            let before = ALLOCATIONS.with(|c| c.get());
            h.engine.advance(1.0 / 60.0);
            let ticked = ALLOCATIONS.with(|c| c.get());
            h.render();
            if i >= 30 {
                (frame, advance) = (frame + ALLOCATIONS.with(|c| c.get()) - before, advance + ticked - before);
            }
        }
        (frame, advance)
    };
    let (mut closed, mut open) = ((u64::MAX, 0), (u64::MAX, 0));
    for _ in 0..4 {
        for (shown, least) in [(false, &mut closed), (true, &mut open)] {
            h.engine.set_tune_panel(shown);
            let (frame, advance) = counted(&mut h);
            *least = (least.0.min(frame), least.1.max(advance));
        }
    }
    eprintln!("allocations in 60 frames (all, in advance): closed {closed:?}, open {open:?}");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row0"), "the tab played the grid's first tag");
    assert!(h.engine.tune_sheet_playing().is_some());
    assert_eq!((closed.1, open.1), (0, 0), "advance allocated");
    assert!(open.0 <= closed.0, "opening the tab added {} allocations in 60 frames", open.0 - closed.0);
}

/// Foresight (SPEC 6): once the film's world is warm, a new aim (a copy of the frozen
/// world and the action on it), every future tick of the film and every loop allocate
/// nothing, in a world with edit logs kept for a rewind, which the copy leaves out. Before
/// any film is asked for, Foresight has made nothing.
#[cfg(feature = "foresight")]
#[test]
fn foresight_films_do_not_allocate_once_warm() {
    use voidlith::engine::foresight::{End, Playback, Tuning};
    use voidlith::world::tilemap::{LayerDesc, Prop, encode_cell};

    const HOLD_FROM: u64 = 30;

    fn blast(world: &mut World, aim: &IVec2, _: &Tuning) {
        if let Some(t) = world.terrain.as_mut() {
            t.explode(aim.as_vec2(), 7.0, 120, |_| {});
        }
    }
    /// Cuts the bridge at its root, so that it falls as a Fragment, and takes a tile away.
    fn cut(world: &mut World, aim: &IVec2, _: &Tuning) {
        if let Some(t) = world.terrain.as_mut() {
            t.carve_circle(Vec2::new(62.0, 84.0), 6.0, |_| {});
            t.explode(aim.as_vec2(), 4.0, 200, |_| {});
        }
        if let Some(map) = world.tilemaps.first_mut() {
            map.set_cell(0, 1, 0, 0);
        }
    }

    #[derive(Clone)]
    struct Aimer;
    impl Aimer {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.keep_edits(1 << 16);
            let t = ctx.world.create_terrain(256, 160, Vec2::ZERO, 10);
            t.generate_materials(|x, y| match (x, y) {
                (_, 140..) | (0..60, 80..140) | (60..170, 80..88) => Some(([96, 84, 74, 255], Material::Rock)),
                (60..250, 126..140) => Some(([40, 110, 220, 255], Material::Water)),
                (190..250, 60..126) if y as i32 >= 60 + (x as i32 - 190) => Some(([220, 190, 110, 255], Material::Sand)),
                (100..130, 70..80) => Some(([124, 84, 48, 255], Material::Wood)),
                _ => None,
            });
            t.set_fragments(Some(FragmentSettings::default()));
            let tile = ctx.gfx.sprite_from_rgba(8, 8, &[200u8; 256], (0, 0));
            let cells = vec![encode_cell(Some(tile), 0, true); 4];
            let sign = MapObject { id: 1, name: "sign".into(), class: "note".into(), props: vec![("text".into(), Prop::Text("mind the gap".into())), ("more".into(), Prop::Class(vec![("depth".into(), Prop::Number(3.0))]))], ..Default::default() };
            let map = ctx.world.add_tilemap(Vec2::new(8.0, 40.0), (4, 1), (8, 8), vec![LayerDesc { name: "shelf".into(), layer: 10, cells, ..Default::default() }], vec![sign]);
            ctx.world.tilemaps[map].set_object_solids(vec![(Vec2::new(8.0, 30.0), Vec2::new(16.0, 38.0))]);
            let lift = ctx.world.solids.add_box(IVec2::new(200, 20), UVec2::new(12, 4)).unwrap();
            ctx.world.solids.set_velocity(lift, Vec2::new(-0.3, 0.1));
            ctx.world.enable_sky_line();
            ctx.world.enable_walk_map(&[WalkKind::new(6.0, 10.0)]);
            ctx.time.bubble(1, BubbleShape::circle(Vec2::new(120.0, 120.0), 30.0), 0.5);
            Aimer
        }
    }
    impl Game for Aimer {
        fn update(&mut self, ctx: &mut Ctx) {
            let tick = ctx.time.tick;
            if tick == 12 {
                ctx.world.terrain.as_mut().unwrap().explode(Vec2::new(210.0, 100.0), 5.0, 60, |_| {});
            }
            if tick < HOLD_FROM {
                return;
            }
            ctx.time.pause_world(true);
            let held = tick - HOLD_FROM;
            // A new aim every 11 ticks for 60 ticks, then one aim for 60, which loops; the
            // action changes with every other aim.
            let aim = IVec2::new(70 + ((held % 120).min(60) / 11 * 23) as i32, 84);
            let action = if (held / 11) % 2 == 0 { blast } else { cut };
            let mut play = Playback::ticks(45);
            (play.speed, play.rest, play.end) = (5, 1, End::Loop { hold: 2, gap: 2 });
            ctx.foresee(action, aim, play);
        }
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(100.0, 90.0));
        }
    }

    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Aimer::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    // Each tick, and what a frame of it does to tell the film's pixels from the present's,
    // without the graphics card. `marked` counts the pixels it found.
    let marked = std::cell::Cell::new(0);
    let run = |h: &mut voidlith::headless::HeadlessGame<Aimer>, ticks: u64| {
        let (before, held) = (ALLOCATIONS.with(|c| c.get()), HELD.with(|c| c.get()));
        for _ in 0..ticks {
            h.engine.tick();
            marked.set(marked.get() + h.engine.foresight_marks().unwrap_or(0));
        }
        (ALLOCATIONS.with(|c| c.get()) - before, HELD.with(|c| c.get()) - held)
    };
    // A frame, for the camera the marks are found from.
    h.render();
    // Not asked for yet: nothing is made, and a tick allocates nothing.
    run(&mut h, 20);
    let (allocations, _) = run(&mut h, HOLD_FROM - 20);
    assert_eq!(allocations, 0, "ticks with no film asked for allocated {allocations} times");
    assert_eq!(h.engine.foresight_stats().starts, 0);
    // The first films make the film's world.
    let (_, held) = run(&mut h, 240);
    let warm = h.engine.foresight_stats();
    assert!(warm.starts >= 10 && h.engine.foresight_film().is_some(), "films were shown: {}", warm.starts);
    assert!(held > 0, "the film's world is kept");
    // Warm: new aims, both actions, future ticks, loops, and the marks of each frame.
    marked.set(0);
    let (allocations, held) = run(&mut h, 480);
    assert!(marked.get() > 10_000, "the frames of the films marked {} pixels as the film's", marked.get());
    let stats = h.engine.foresight_stats();
    assert!(stats.starts - warm.starts >= 20 && stats.tick.count - warm.tick.count >= 1000, "films went on: {} starts, {} future ticks", stats.starts - warm.starts, stats.tick.count - warm.tick.count);
    assert_eq!((allocations, held), (0, 0), "films allocated {allocations} times once warm, and hold {held} bytes more");
}

/// Foresight (SPEC 6): a film whose Fragment lands in the water under an overhang, so that
/// what it covers has no room in its own columns and spreads over the pool beside it,
/// allocates nothing once the film's world is warm, though no film before it spread
/// anything: the film's world takes the landing memory the live world took.
#[cfg(feature = "foresight")]
#[test]
fn a_foreseen_landing_that_spreads_over_a_pool_does_not_allocate_once_warm() {
    use voidlith::engine::foresight::{End, Playback, Tuning};
    use voidlith::world::solids::SolidPixel;

    const HOLD_FROM: u64 = 10;
    const WARM: u64 = 120;
    /// The water under the overhang, which fills it to the rock.
    const UNDER: (std::ops::Range<i32>, std::ops::Range<i32>) = (4..40, 34..56);

    /// A block of wood let go at the aim, as Fragment detection adds one.
    fn sink(world: &mut World, aim: &IVec2, _: &Tuning) {
        let wood = SolidPixel { rgba: [124, 84, 48, 255], material: Material::Wood };
        world.solids.add_fragment(*aim, UVec2::new(8, 8), Vec2::ZERO, 0, |_, _| Some(wood)).unwrap();
    }

    #[derive(Clone)]
    struct Aimer;
    impl Aimer {
        fn init(ctx: &mut Ctx) -> Self {
            let t = ctx.world.create_terrain(128, 64, Vec2::ZERO, 10);
            t.generate_materials(|x, y| match (x, y) {
                (_, 56..) | (0..4, _) | (124.., _) | (4..40, 20..34) => Some(([96, 84, 74, 255], Material::Rock)),
                (4..124, 30..56) => Some(([40, 110, 220, 255], Material::Water)),
                _ => None,
            });
            t.set_fragments(Some(FragmentSettings::default()));
            Aimer
        }
    }
    impl Game for Aimer {
        fn update(&mut self, ctx: &mut Ctx) {
            let tick = ctx.time.tick;
            if tick < HOLD_FROM {
                return;
            }
            ctx.time.pause_world(true);
            let held = tick - HOLD_FROM;
            // Warm: blocks that land in the open pool, where their own columns have room.
            // Then blocks that land under the overhang, where they have none.
            let x = if held < WARM { 60 + (held / 20 % 3) as i32 * 16 } else { 10 + ((held - WARM) / 20 % 2) as i32 * 12 };
            let mut play = Playback::ticks(40);
            (play.speed, play.rest, play.end) = (5, 1, End::Loop { hold: 2, gap: 2 });
            ctx.foresee(sink, IVec2::new(x, 44), play);
        }
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(64.0, 32.0));
        }
    }

    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Aimer::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    // The fewest water pixels a film showed under the overhang.
    let least_under = std::cell::Cell::new(usize::MAX);
    let run = |h: &mut voidlith::headless::HeadlessGame<Aimer>, ticks: u64| {
        let before = ALLOCATIONS.with(|c| c.get());
        for _ in 0..ticks {
            h.engine.tick();
            if let Some(t) = h.engine.foresight_film().and_then(|film| film.world.terrain.as_ref()) {
                let under = UNDER.1.clone().flat_map(|y| UNDER.0.clone().map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Water)).count();
                least_under.set(least_under.get().min(under));
            }
        }
        ALLOCATIONS.with(|c| c.get()) - before
    };
    run(&mut h, HOLD_FROM + WARM);
    assert!(h.engine.foresight_stats().starts >= 5, "films were shown in the open pool");
    let warm = least_under.get();
    let allocations = run(&mut h, 240);
    assert!(least_under.get() + 64 <= warm, "a block that landed under the overhang moved the 64 water pixels it covered out from under it: {warm} before, {} after", least_under.get());
    assert_eq!(allocations, 0, "films under the overhang allocated {allocations} times once warm");
}

/// A pinned film (SPEC 6): once the film's world is warm, a displayed frame of the pin and a
/// film started again by a tuned value allocate nothing, with the tuning panel open on it.
#[cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind"))]
#[test]
fn a_pinned_film_does_not_allocate_once_warm() {
    use voidlith::engine::foresight::{End, Pin, Playback, Tuning, Waits};

    fn blast(world: &mut World, aim: &IVec2, tuning: &Tuning) {
        let Some(TuneValue::Number(radius)) = tuning.get("blast.radius") else { return };
        if let Some(t) = world.terrain.as_mut() {
            t.explode(aim.as_vec2(), radius, 120, |_| {});
        }
    }

    #[derive(Clone)]
    struct Held;
    impl Game for Held {
        fn update(&mut self, ctx: &mut Ctx) {
            ctx.time.pause_world(true);
            let mut play = Playback::ticks(45);
            (play.speed, play.rest, play.end) = (5, 1, End::Loop { hold: 2, gap: 2 });
            ctx.foresee(blast, IVec2::new(120, 84), play);
        }
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(100.0, 90.0));
        }
    }

    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 2, |ctx| {
        ctx.tune("blast.radius", 7.0, 2.0..=12.0);
        ctx.world.keep_edits(1 << 16);
        let t = ctx.world.create_terrain(256, 160, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            (_, 140..) | (0..60, 80..140) | (60..170, 80..88) => Some(([96, 84, 74, 255], Material::Rock)),
            (60..250, 126..140) => Some(([40, 110, 220, 255], Material::Water)),
            (190..250, 60..126) if y as i32 >= 60 + (x as i32 - 190) => Some(([220, 190, 110, 255], Material::Sand)),
            _ => None,
        });
        t.set_fragments(Some(FragmentSettings::default()));
        Held
    })
    .unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    h.engine.enable_time_controls(120);
    h.engine.set_tune_panel(true);
    for _ in 0..40 {
        h.step();
    }
    h.engine.pin_foresight().unwrap();
    // Frames of the pin, the tuned value another every 13th: `advance` is where the film
    // moves on and starts again, and `foresight_marks` is the frame's own work on it.
    let run = |h: &mut voidlith::headless::HeadlessGame<Held>, frames: u32| {
        let (mut allocations, mut marked) = (0, 0);
        for frame in 0..frames {
            if frame % 13 == 0 {
                h.engine.tuning.set("blast.radius", TuneValue::Number(3.0 + (frame / 13 % 8) as f32)).unwrap();
            }
            let before = ALLOCATIONS.with(|c| c.get());
            h.engine.advance(1.0 / 60.0);
            marked += h.engine.foresight_marks().unwrap_or(0);
            allocations += ALLOCATIONS.with(|c| c.get()) - before;
            h.render();
        }
        (allocations, marked)
    };
    run(&mut h, 120);
    let (warm, tick) = (h.engine.foresight_stats(), h.engine.time.tick);
    let (allocations, marked) = run(&mut h, 240);
    let stats = h.engine.foresight_stats();
    assert_eq!((h.engine.foresight_pin(), h.engine.time.tick), (Pin::Pinned(Waits::Nothing), tick), "pinned throughout, and no tick ran");
    assert!(stats.starts - warm.starts >= 18 && stats.tick.count - warm.tick.count >= 400 && marked > 1000, "the pinned film went on: {} starts, {} future ticks, {marked} pixels marked", stats.starts - warm.starts, stats.tick.count - warm.tick.count);
    assert_eq!(allocations, 0, "frames of a pinned film allocated {allocations} times once warm");
}

/// Grass (SPEC.md section 8.6): asking for meadows, treaders and footprints takes no memory once
/// the buffers are warm. The renderer's own work before the draw is stack arrays and one uniform
/// write a meadow; what wgpu allocates for a frame varies from frame to frame, so it is not counted.
#[test]
fn recording_grass_does_not_allocate_once_warm() {
    use voidlith::gfx::{GrassLook, LayerCfg};
    use voidlith::sim::{Footsteps, Meadow, MeadowPlan};
    use voidlith::sim::time::Time;
    let mut h = Headless::new(GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() }, 1).unwrap();
    h.renderer.set_layer(1, LayerCfg { y_sort: true, ..Default::default() });
    let tuft = h.renderer.sprite_from_rows(&[".G.", "GGG", "GGG", "GGG"], &[('G', 0x2f9a36)], (1, 4));
    let guy = h.renderer.sprite_from_rows(&["RRRR"; 10], &[('R', 0xe02020)], (2, 10));
    let plan = MeadowPlan::new(4, IVec2::ZERO, UVec2::new(300, 200)).spacing(UVec2::new(3, 3));
    let meadow = Meadow::bake(&plan, |_, _| [30, 170, 40, 255]).unwrap();
    let id = h.renderer.add_meadow(&meadow, 1, &[tuft]).unwrap();
    let time = Time::new(60);
    let mut steps = Footsteps::new();
    for who in 0..8u32 {
        for i in 0..40 {
            steps.walk(who, Vec2::new(i as f32 * 5.0, 20.0 + who as f32 * 9.0), Vec2::new(i as f32 * 5.0 + 5.0, 20.0 + who as f32 * 9.0));
            steps.tick(&time);
        }
    }
    let record = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(100.0, 60.0));
        for who in 0..8 {
            f.sprite(guy, Vec2::new(60.0 + who as f32 * 10.0, 40.0 + who as f32 * 5.0)).layer(1).treads(4.0);
        }
        f.grass(id, GrassLook { debug: true, ..GrassLook::default() });
        f.footsteps(&steps);
    };
    record(&mut h.renderer);
    h.render();
    assert!(h.renderer.grass_stats().treaders == 8 && h.renderer.grass_stats().footprints > 20, "{:?}", h.renderer.grass_stats());

    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..5 {
        record(&mut h.renderer);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "recording grass, treaders and footprints allocated {} times", after - before);
}

#[derive(Clone)]
struct Pacer {
    hero: ActorId,
}

impl Game for Pacer {
    fn update(&mut self, ctx: &mut Ctx) {
        let to_and_fro = if ctx.time.tick % 2 == 0 { 1.0 } else { -1.0 };
        let Some(hero) = ctx.actors.get_mut(self.hero) else { return };
        hero.pos.x += to_and_fro;
        let at = hero.pos;
        ctx.world.set_level_focus(at);
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(80.0, 60.0));
    }
}

fn quiet_ticks_in(path: &str) -> (u64, usize) {
    let mut cfg = Config::new("no_alloc_stream");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let path = path.to_string();
    let mut h = voidlith::headless::HeadlessGame::without_gpu(&cfg, 1, move |ctx| {
        let hero = ctx.actors.spawn(Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 6.0)) }).unwrap();
        ctx.enter_level(&path, "start").unwrap();
        Pacer { hero }
    })
    .unwrap();
    h.step_ticks(120);
    let maps = h.engine.world.tilemaps.iter().filter(|m| m.is_loaded()).count();
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..60 {
        h.engine.tick();
    }
    (ALLOCATIONS.with(|c| c.get()) - before, maps)
}

#[test]
fn a_streamed_world_allocates_nothing_in_a_tick_that_crosses_no_map() {
    let (streamed, maps) = quiet_ticks_in("tests/assets/tiled/patterns/stream.world");
    assert_eq!(maps, 5, "the maps within half a screen diagonal of the entry");
    assert_eq!(streamed, 0, "60 ticks inside one map allocated {streamed} times");
}

#[test]
fn a_walk_across_a_streamed_world_allocates_only_in_ticks_that_load_or_unload_a_map() {
    let mut cfg = Config::new("no_alloc_stream_walk");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = voidlith::headless::HeadlessGame::without_gpu(&cfg, 1, move |ctx| {
        let hero = ctx.actors.spawn(Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 6.0)) }).unwrap();
        ctx.enter_level("tests/assets/tiled/patterns/stream.world", "start").unwrap();
        Pacer { hero }
    })
    .unwrap();
    h.step_ticks(120);
    let hero = h.engine.game.hero;
    let mut serials: Vec<u64> = h.engine.world.tilemaps.iter().map(|m| m.serial()).collect();
    let (mut moved, mut reads, mut quiet) = (0, 0, 0);
    for tick in 0..560 {
        h.engine.actors.get_mut(hero).unwrap().pos += if tick < 280 { Vec2::new(2.0, 0.0) } else { Vec2::new(0.0, 1.5) };
        let current = h.engine.world.level_stream().and_then(|s| s.current());
        let read = h.engine.stats.stream_reads;
        let before = ALLOCATIONS.with(|c| c.get());
        h.engine.tick();
        let allocated = ALLOCATIONS.with(|c| c.get()) - before;
        let loaded = h.engine.world.tilemaps.iter().zip(&serials).any(|(m, &s)| m.serial() != s);
        if loaded {
            serials.clear();
            serials.extend(h.engine.world.tilemaps.iter().map(|m| m.serial()));
            continue;
        }
        moved += usize::from(h.engine.world.level_stream().and_then(|s| s.current()) != current);
        reads += usize::from(h.engine.stats.stream_reads != read);
        quiet += 1;
        assert_eq!(allocated, 0, "tick {tick} loaded and unloaded no map and allocated {allocated} times");
    }
    assert!(moved > 0 && reads > 0, "the walk changed the current map in {moved} quiet ticks and started reads in {reads}");
    assert!(quiet > 400, "{quiet} ticks loaded no map");
}

#[test]
fn an_unchanged_window_allocates_nothing() {
    use voidlith::headless::HeadlessGame;
    use voidlith::engine::WindowMode;
    #[derive(Clone)]
    struct Asker;
    impl Game for Asker {
        fn draw(&self, _: &mut Frame) {}
        fn update(&mut self, ctx: &mut Ctx) {
            let (mode, vsync) = (ctx.window().mode(), ctx.window().vsync());
            ctx.window().set_mode(mode);
            ctx.window().set_vsync(vsync);
        }
    }
    let mut cfg = Config::new("window");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    let mut g = HeadlessGame::without_gpu(&cfg, 1, |_| Asker).unwrap();
    g.step_ticks(30);
    let mut allocated = 0;
    for _ in 0..30 {
        let before = ALLOCATIONS.with(|c| c.get());
        g.engine.advance(1.0 / 60.0);
        allocated += ALLOCATIONS.with(|c| c.get()) - before;
        g.render();
    }
    assert_eq!(g.engine.window.mode(), WindowMode::Windowed);
    assert_eq!(allocated, 0, "30 frames that ask the window for what it has allocated {allocated} times");
}

#[test]
fn input_capture_and_rebind_ticks_do_not_allocate() {
    use voidlith::input::{Button, PadButton};

    let mut input = Input::default();
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);

    // Warm up one tick.
    input.begin_tick();

    let before = ALLOCATIONS.with(|c| c.get());
    for i in 0..60 {
        input.set_key(Key::Space, i % 2 == 0);
        input.begin_tick();
        let _ = (input.down("jump"), input.pressed("jump"), input.released("jump"), input.is_capturing());
    }
    // Capture a key and a pad button, and rebind existing slots in place without conflicts.
    assert_eq!(input.capture(), None);
    input.set_key(Key::W, true);
    input.begin_tick();
    assert_eq!(input.capture(), Some(Button::Key(Key::W)));
    input.set_key(Key::W, false);
    input.begin_tick();
    assert_eq!(input.rebind("jump", 0, Key::W), Ok(()));

    assert_eq!(input.capture(), None);
    input.set_pad_button(PadButton::North, true);
    input.begin_tick();
    assert_eq!(input.capture(), Some(Button::Pad(PadButton::North)));
    input.set_pad_button(PadButton::North, false);
    input.begin_tick();
    assert_eq!(input.rebind("jump", 1, PadButton::North), Ok(()));
    assert_eq!(input.binding_slot("jump", 0), Some(Button::Key(Key::W)));
    assert_eq!(input.binding_slot("jump", 1), Some(Button::Pad(PadButton::North)));

    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "input steady-state ticks, capture(), and in-place rebind() allocated {} times", after - before);
}

/// Rule R4 (ADR-0016): navigating and drawing an active **Menu Kit** screen
/// with all 7 control types (button, toggle, slider, choice, list, key-capture row, text field)
/// plus headings, hints, separators, and inline rows allocates zero bytes per frame once warm.
#[test]
fn navigating_and_drawing_menu_kit_does_not_allocate_once_warm() {
    use voidlith::assets::Rect;
    use voidlith::gfx::menu::{Menu, MenuState, UiStyle};
    use voidlith::input::{Button, PadButton, TextField};

    let mut h = Headless::new(GfxConfig::headless_test((240, 180)), 1).unwrap();
    let small = h.renderer.small_font();
    let style = UiStyle::default().font(small).row_height(12);
    let rect = Rect { x: 10, y: 10, w: 220, h: 160 };

    let mut state = MenuState::new();
    let mut input = Input::default();
    input.bind("jump", [Button::Key(Key::Space), Button::Pad(PadButton::South)]);
    input.bind("dig", [Button::Key(Key::J), Button::Pad(PadButton::West)]);

    let mut vsync = false;
    let mut volume = 0.5f32;
    let mut diff = 0usize;
    let mut slot = 0usize;
    let mut name = TextField::with_max_chars(16);
    name.set_text("HERO");

    const DIFFS: &[&str] = &["EASY", "NORMAL", "HARD"];
    const SLOTS: &[&str] = &["SLOT 1", "SLOT 2", "SLOT 3", "SLOT 4"];

    let mut step_menu = |r: &mut Renderer, tick: usize| {
        // Drive keyboard, gamepad, and mouse navigation across every control without allocating.
        match tick % 12 {
            0 => input.set_key(Key::Down, true),
            1 => input.set_key(Key::Down, false),
            2 => input.set_key(Key::Right, true),
            3 => input.set_key(Key::Right, false),
            4 => input.set_pad_button(PadButton::DPadDown, true),
            5 => input.set_pad_button(PadButton::DPadDown, false),
            6 => input.set_pad_button(PadButton::DPadLeft, true),
            7 => input.set_pad_button(PadButton::DPadLeft, false),
            8 => input.set_mouse_screen(Vec2::new(60.0, 20.0 + ((tick % 5) * 14) as f32)),
            9 => input.set_key(Key::Up, true),
            10 => input.set_key(Key::Up, false),
            _ => {}
        }
        input.begin_tick();

        {
            let mut m = Menu::column(rect, &style, &mut state, &mut input);
            m.heading("{color:#ffd040}OPTIONS{/}");
            let _ = m.button("RESUME");
            let _ = m.toggle("VSYNC", &mut vsync);
            let _ = m.slider("MUSIC", &mut volume, 0.0, 1.0, 0.1);
            let _ = m.choice("DIFFICULTY", DIFFS, &mut diff);
            let _ = m.list("SAVES", SLOTS, 2, &mut slot);
            let _ = m.key_capture("JUMP", "jump", 0);
            let _ = m.text_field("NAME", &mut name);
            m.separator();
            m.inline_row(2, |row| {
                let _ = row.button("APPLY");
                let _ = row.button("BACK");
            });
            m.hint("{jump} JUMP  {dig} DIG");
        }

        {
            let mut frame = r.begin_frame().with_input(&input);
            let mut m = frame.menu_column(rect, &style, &state);
            m.heading("{color:#ffd040}OPTIONS{/}");
            m.button("RESUME");
            m.toggle("VSYNC", vsync);
            m.slider("MUSIC", volume, 0.0, 1.0);
            m.choice("DIFFICULTY", DIFFS, diff);
            m.list("SAVES", SLOTS, 2, slot);
            m.key_capture("JUMP", "jump", 0);
            m.text_field("NAME", &name);
            m.separator();
            m.inline_row(2, |row| {
                row.button("APPLY");
                row.button("BACK");
            });
            m.hint("{jump} JUMP  {dig} DIG");
        }
    };

    // Warm up renderer buffers and font glyphs.
    for t in 0..12 {
        step_menu(&mut h.renderer, t);
    }
    h.render();

    let before = ALLOCATIONS.with(|c| c.get());
    let held_before = HELD.with(|c| c.get());
    for t in 12..72 {
        step_menu(&mut h.renderer, t);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    let held_after = HELD.with(|c| c.get());
    assert_eq!(after - before, 0, "navigating and drawing Menu Kit allocated {} times", after - before);
    assert_eq!(held_after - held_before, 0, "Menu Kit retained {} bytes", held_after - held_before);
}

#[cfg(feature = "sim-actors")]
#[test]
fn rust_behaviours_tick_without_allocating() {
    use voidlith::sim::{Behaviour, Me, Var};
    use voidlith::headless::HeadlessGame;
    #[derive(Clone)]
    struct Empty;
    impl Empty {
        fn init(_: &mut Ctx) -> Self {
            Empty
        }
    }
    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    struct Busy;
    impl Behaviour for Busy {
        const VARS: &'static [&'static str] = &["phase", "n"];
        fn spawn(&self, me: &mut Me) {
            let phase = me.random_range(0.0, 6.28);
            me.set_var(Var::at(0), phase);
        }
        fn update(&self, me: &mut Me) {
            let t = me.tick() as f64 * 0.05 + me.number(Var::at(0));
            me.set_vel(Vec2::new((t.cos() * 0.5) as f32, (t.sin() * 0.5) as f32));
            let n = me.number(Var::at(1));
            me.set_var(Var::at(1), n + 1.0);
            if me.has_tag("seen") || me.nearest(me.pos(), "seen", 4.0).is_some() {
                me.set_health(me.health() + 1.0);
            }
        }
    }
    let mut cfg = Config::new("no alloc");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg.max_actors = 1024;
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.ctx().define_behaviour("busy", Busy).unwrap();
    for i in 0..1000 {
        let actor = Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new((i % 60) as f32, (i / 60) as f32)) };
        h.engine.ctx().spawn_scripted("busy", actor).unwrap();
    }
    for _ in 0..30 {
        h.engine.advance(1.0 / 60.0);
    }
    let before = ALLOCATIONS.with(|c| c.get());
    for _ in 0..60 {
        h.engine.advance(1.0 / 60.0);
    }
    let after = ALLOCATIONS.with(|c| c.get());
    assert_eq!(after - before, 0, "60 ticks of 1,000 Rust actors allocated {} times", after - before);
    assert!(h.engine.diagnostics().script_errors.is_empty());
    assert!(h.engine.actors.iter().all(|(_, a)| a.vel != Vec2::ZERO), "every actor ran its update");
}
