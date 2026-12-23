//! Feature-seam contract tests (`sim-world`, `sim-actors`, `sim-weather`).
//!
//! Designed to compile and pass under every valid feature combination:
//! - minimal (none of `sim-world`, `sim-actors`, `sim-weather`)
//! - `sim-world` alone
//! - `sim-actors` alone (implies `sim-world`)
//! - `sim-weather` alone
//! - default features (all enabled)

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::{PushField, SimState};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static ALLOC_BYTES: Cell<usize> = const { Cell::new(0) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

struct CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOC_BYTES.try_with(|b| b.set(b.get().saturating_add(layout.size())));
        let _ = ALLOC_COUNT.try_with(|c| c.set(c.get().saturating_add(1)));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn small_cfg(title: &str) -> Config {
    let mut cfg = Config::new(title).virtual_size(64, 36);
    cfg.gfx.max_sprites = 64;
    cfg.gfx.max_particles = 64;
    cfg
}

#[cfg_attr(feature = "rewind", derive(Clone))]
struct LeanSimGame {
    pos: Vec2,
    pushes: PushField,
    ticks: u64,
    impacted: bool,
    sprite: Sprite,
}

impl LeanSimGame {
    fn new(ctx: &mut Ctx) -> Self {
        let px = [240u8, 160, 80, 255].repeat(4 * 4);
        let sprite = ctx.gfx.sprite_from_rgba(4, 4, &px, (2, 2));
        LeanSimGame {
            pos: Vec2::new(16.0, 18.0),
            pushes: PushField::new(),
            ticks: 0,
            impacted: false,
            sprite,
        }
    }
}

impl Game for LeanSimGame {
    fn update(&mut self, ctx: &mut Ctx) {
        self.ticks += 1;
        if ctx.input.key_down(Key::D) {
            self.pos.x += 1.0;
        }
        let jitter = ctx.rng.range(-0.5, 0.5);
        self.pos.y = (18.0 + jitter).clamp(4.0, 32.0);
        self.pushes.tick(ctx.time.bubbles());
        self.pushes.blast(self.pos, 4.0, 12.0, 10.0);
        if self.ticks == 2 {
            ctx.impact(Impact::at(self.pos).power(0.5).color(Color::WHITE).shake(1.5).hitstop(2));
            self.impacted = true;
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.push_field(&self.pushes);
        frame.sprite(self.sprite, self.pos).tint(Color::rgb8(255, 220, 180)).unlit();
    }
}

#[test]
fn core_primitives_and_impact_work_without_optional_sim_subsystems() {
    let mut h = HeadlessGame::new(&small_cfg("lean-sim"), 1, LeanSimGame::new).unwrap();
    h.engine.input.set_key(Key::D, true);
    for _ in 0..6 {
        h.step();
    }
    // 6 steps with 2 ticks of hitstop from Impact::hitstop(2) => 4 gameplay update ticks.
    assert_eq!(h.engine.game.ticks, 4);
    assert!(h.engine.game.pos.x > 16.0);
    assert!(h.engine.game.impacted);
    assert_eq!(h.engine.time.tick, 4);
    assert!(h.engine.game.pushes.len() > 0);
    let (w, ht, rgba) = h.read_output();
    assert_eq!((w, ht, rgba.len()), (64, 36, 64 * 36 * 4));
}

#[test]
fn disabled_sim_adapters_are_zero_sized_and_allocate_no_actor_slots() {
    #[cfg(not(feature = "sim-world"))]
    assert_eq!(std::mem::size_of::<voidlith::sim::WorldSlot>(), 0);
    #[cfg(not(feature = "sim-actors"))]
    assert_eq!(std::mem::size_of::<voidlith::sim::ActorsSlot>(), 0);
    #[cfg(not(feature = "sim-weather"))]
    assert_eq!(std::mem::size_of::<voidlith::sim::WeatherSlot>(), 0);

    #[cfg(not(feature = "sim-actors"))]
    {
        let before_count = ALLOC_COUNT.with(|c| c.get());
        let before_bytes = ALLOC_BYTES.with(|b| b.get());
        let actors = voidlith::sim::ActorsSlot::new(4096);
        let after_count = ALLOC_COUNT.with(|c| c.get());
        let after_bytes = ALLOC_BYTES.with(|b| b.get());
        std::hint::black_box(&actors);
        assert_eq!(after_count - before_count, 0, "ActorsSlot::new(4096) must allocate zero heap blocks when sim-actors is off");
        assert_eq!(after_bytes - before_bytes, 0, "ActorsSlot::new(4096) must allocate zero bytes when sim-actors is off");

        // Requesting 4,096 actor slots via SimState::new must allocate identical bytes to 0 slots.
        let b0 = ALLOC_BYTES.with(|b| b.get());
        let sim0 = SimState::new(60, 7, 0);
        let bytes_0 = ALLOC_BYTES.with(|b| b.get()) - b0;
        let b4096 = ALLOC_BYTES.with(|b| b.get());
        let sim4096 = SimState::new(60, 7, 4096);
        let bytes_4096 = ALLOC_BYTES.with(|b| b.get()) - b4096;
        std::hint::black_box((&sim0, &sim4096));
        assert_eq!(bytes_4096, bytes_0, "SimState::new(.., 4096) must not allocate actor or Noises buffers when sim-actors is off");
    }
}

#[cfg(feature = "sim-world")]
#[test]
fn sim_world_feature_enables_terrain_and_solids() {
    let mut sim = SimState::new(60, 1, 0);
    let t = sim.world.create_terrain(16, 16, Vec2::ZERO, 10);
    t.generate_materials(|_, y| (y >= 12).then_some(([120, 110, 100, 255], Material::Rock)));
    assert!(sim.world.solid_point(Vec2::new(8.0, 14.0)));
    let solid = sim.world.solids.add_box(IVec2::new(2, 2), UVec2::new(4, 4)).unwrap();
    assert!(sim.world.solids.get(solid).is_some());
}

#[cfg(feature = "sim-actors")]
#[test]
fn sim_actors_feature_spawns_and_steps_actors() {
    let mut sim = SimState::new(60, 1, 16);
    let id = sim.actors.spawn(Actor::at(Vec2::new(8.0, 8.0))).unwrap();
    assert!(sim.actors.alive(id));
    sim.actors.clock(sim.time.bubbles());
    sim.actors.step(&sim.world, &[], 1000.0 / 60.0);
    assert!(sim.actors.get(id).unwrap().pos.y >= 8.0);
}

#[cfg(feature = "sim-weather")]
#[test]
fn sim_weather_feature_steps_climate_and_readings() {
    let mut sim = SimState::new(60, 42, 0);
    sim.weather.set_climate(voidlith::sim::weather::Climate::stormy());
    sim.weather.force(voidlith::sim::weather::WeatherState::Rain, 10);
    sim.weather.step(60);
    assert!(sim.weather.is_on());
    assert!(sim.weather.readings().cover > 0.0);
}
