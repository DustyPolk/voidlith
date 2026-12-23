//! Luau scripts run against a `WorldCtx` over a bare `World`: pure CPU, no GPU, no
//! `HeadlessGame`. Also checks that the operations Rust and Luau share (`light_at`, `noise`,
//! `impact`, `carve`, `burst`) do the same thing from either side.

#![cfg(feature = "lua")]

use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::audio::Audio;
use voidlith::engine::tuning::Tuning;
use voidlith::engine::world_ctx::WorldCtx;
use voidlith::sim::SimState;
use voidlith::sim::bubbles::BubbleShape;
use voidlith::script::Scripts;

const ROCK: [u8; 4] = [90, 80, 70, 255];

/// Everything a `WorldCtx` borrows, owned in one place.
struct Rig {
    sim: SimState,
    scripts: Scripts,
    input: Input,
    assets: Assets,
    audio: Audio,
    tuning: Tuning,
}

impl Rig {
    /// A 64 by 64 world, solid rock below y = 32.
    fn new() -> Rig {
        let mut sim = SimState::new(60, 7, 64);
        sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 32).then_some((ROCK, Material::Rock)));
        Rig {
            sim,
            scripts: Scripts::new(64).expect("Lua host"),
            input: Input::default(),
            assets: Assets::default(),
            audio: Audio::silent(),
            tuning: Tuning::default(),
        }
    }

    /// The scripts, and the context they and Rust act through.
    fn split(&mut self) -> (&mut Scripts, WorldCtx<'_>) {
        let Rig { sim, scripts, input, assets, audio, tuning } = self;
        let ctx = WorldCtx { sim, gfx: None, assets, input, audio, tuning };
        (scripts, ctx)
    }

    fn spawn_scripted(&mut self, behaviour: &str, at: Vec2) -> ActorId {
        let id = self.sim.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(at) }).unwrap();
        let (scripts, mut ctx) = self.split();
        scripts.attach(&mut ctx, id, behaviour);
        id
    }

    fn tick(&mut self) {
        let (scripts, mut ctx) = self.split();
        scripts.tick(&mut ctx);
        self.sim.time.tick += 1;
    }

    /// How many of the terrain's pixels are solid.
    fn solid_pixels(&self) -> usize {
        (0..64).flat_map(|y| (0..64).map(move |x| Vec2::new(x as f32 + 0.5, y as f32 + 0.5))).filter(|&p| self.sim.world.solid_point(p)).count()
    }

    fn errors(&mut self) -> Vec<String> {
        self.scripts.take_errors()
    }
}

#[test]
fn scripts_move_actors_and_change_a_bare_world() {
    let mut rig = Rig::new();
    let src = "return {
        spawn = function(self)
            assert(world.solid(vec2(10, 40)), 'rock below 32')
            assert(not world.solid(vec2(10, 10)), 'air above')
            self.vars.removed = world.carve(vec2(20, 32), 6)
            assert(self.vars.removed > 0, 'carving removes pixels')
            assert(world.noise(self.pos, 2), 'a noise is queued')
        end,
        update = function(self) self.pos = self.pos + vec2(1, 0) end,
    }";
    rig.scripts.load_source("digger", src).unwrap();
    let before = rig.solid_pixels();
    let id = rig.spawn_scripted("digger", Vec2::new(5.0, 10.0));
    assert!(rig.errors().is_empty());
    assert!(rig.solid_pixels() < before, "the spawn hook carved the world");
    assert!(!rig.sim.world.solid_point(Vec2::new(20.5, 33.5)), "the hole is where the script dug it");
    assert_eq!(rig.sim.actors.noises.waiting().len(), 1);

    for _ in 0..3 {
        rig.tick();
    }
    assert!(rig.errors().is_empty());
    assert_eq!(rig.sim.actors.get(id).unwrap().pos, Vec2::new(8.0, 10.0));
    assert_eq!(rig.scripts.scripted_actors(), 1);
}

/// The script does through Luau what `rust_side` does through `WorldCtx`.
const SHARED_OPS: &str = "return {
    spawn = function(self)
        world.carve(vec2(30, 34), 5, 1)
        fx.burst(vec2(30, 20), { count = 40, speed = 3, color = 0xff8020, kind = 2, life = 50 })
        fx.impact(vec2(30, 30), { ticks = 0 })
        world.noise(vec2(12, 12), 1.5)
    end,
}";

fn rust_side(ctx: &mut WorldCtx) {
    assert!(ctx.carve(Vec2::new(30.0, 34.0), 5.0, Some(1)) > 0);
    ctx.burst(Vec2::new(30.0, 20.0), 40, 3.0, [0xff, 0x80, 0x20], 2, 50.0);
    assert_eq!(ctx.impact(Impact { ticks: 0, ..Impact::at(Vec2::new(30.0, 30.0)) }), 0);
    assert!(ctx.noise(Vec2::new(12.0, 12.0), 1.5));
}

#[test]
fn rust_and_luau_shared_operations_leave_the_same_state() {
    let mut lua = Rig::new();
    lua.scripts.load_source("ops", SHARED_OPS).unwrap();
    lua.spawn_scripted("ops", Vec2::new(5.0, 5.0));
    assert!(lua.errors().is_empty());

    // The same behaviour name with no hooks, so both rigs hash the same Lua state.
    let mut rust = Rig::new();
    rust.scripts.load_source("ops", "return {}").unwrap();
    rust.spawn_scripted("ops", Vec2::new(5.0, 5.0));
    rust_side(&mut rust.split().1);

    assert!(lua.solid_pixels() < Rig::new().solid_pixels(), "the terrain was carved");
    assert_eq!(lua.solid_pixels(), rust.solid_pixels(), "the same hole");
    assert_eq!(lua.sim.fx.active(), rust.sim.fx.active(), "the same effects");
    assert_eq!(lua.sim.actors.noises.waiting().len(), rust.sim.actors.noises.waiting().len());
    // Random draws (debris and burst particles, made or not), effects, hit-stop and actors.
    assert_eq!(lua.sim.state_hash(), rust.sim.state_hash());
    assert_eq!(lua.sim.rng.f32(), rust.sim.rng.f32());
}

#[test]
fn light_at_reads_the_same_from_luau_and_rust() {
    let mut rig = Rig::new();
    rig.sim.lights.place(Light::point(Vec2::new(20.0, 20.0), 40.0).color(Color::hex(0xffc080)).intensity(2.0)).unwrap();
    // The reading comes back through the actor's position, which Rust reads.
    let src = "return { spawn = function(self)
        local c = world.light_at(vec2(24, 22))
        self.pos = vec2(c.r * 1000, c.g * 1000)
    end }";
    rig.scripts.load_source("meter", src).unwrap();
    let id = rig.spawn_scripted("meter", Vec2::ZERO);
    assert!(rig.errors().is_empty());

    let c = rig.split().1.light_at(Vec2::new(24.0, 22.0));
    let ambient = Settings::default().ambient;
    assert!(c.r > ambient.r && c.g > ambient.g, "the lamp lights the point: {c:?}");
    let shown = Vec2::new((c.r as f64 * 1000.0) as f32, (c.g as f64 * 1000.0) as f32);
    assert_eq!(rig.sim.actors.get(id).unwrap().pos, shown);
}

#[test]
fn a_script_that_runs_too_long_is_stopped_and_the_next_tick_runs() {
    let mut rig = Rig::new();
    rig.scripts.budget = 100_000;
    rig.scripts.load_source("stuck", "return { update = function(self) while true do end end }").unwrap();
    rig.scripts.load_source("mover", "return { update = function(self) self.pos = self.pos + vec2(1, 0) end }").unwrap();
    rig.spawn_scripted("stuck", Vec2::ZERO);
    let mover = rig.spawn_scripted("mover", Vec2::ZERO);

    rig.tick();
    let errors = rig.errors();
    assert!(errors.iter().any(|e| e.contains("ran too long")), "{errors:?}");
    rig.tick();
    assert!(rig.sim.actors.get(mover).unwrap().pos.x >= 1.0, "scripts still run after one was stopped");
}

#[test]
fn actor_despawned_in_update_skips_suspended_run_on_same_tick() {
    let mut rig = Rig::new();
    let src = "return {
        spawn = function(self) self.health = 2 end,
        update = function(self)
            self.health -= 1
            if self.health <= 0 then self:despawn() end
        end,
        run = function(self)
            self:move_to(vec2(100, 0), 1)
            world.noise(vec2(10, 10), 1)
            local _ = self.pos
        end,
    }";
    rig.scripts.load_source("bat", src).unwrap();
    let id = rig.spawn_scripted("bat", Vec2::new(10.0, 10.0));
    assert!(rig.errors().is_empty());

    // Tick 0: update decrements health to 1; run enters move_to and yields.
    rig.tick();
    assert!(rig.errors().is_empty());
    assert!(rig.sim.actors.alive(id));
    assert_eq!(rig.scripts.scripted_actors(), 1);

    // Tick 1: update despawns the actor; run must not resume on this tick.
    rig.tick();
    assert!(rig.errors().is_empty(), "despawning in update must not resume run or raise stale-actor errors");
    assert!(!rig.sim.actors.alive(id));
    assert!(rig.sim.actors.noises.waiting().is_empty(), "run must not continue after move_to when update despawned the actor");
    assert_eq!(rig.scripts.scripted_actors(), 0, "despawned actor compacts out of scripted actors on the same tick");
}

#[test]
fn actors_despawning_on_step_zero_in_fast_bubble_skip_remaining_hooks_and_steps() {
    let mut rig = Rig::new();
    assert!(rig.sim.time.bubble(1, BubbleShape::circle(Vec2::ZERO, 64.0), 2.0));

    let dies_in_update_src = "return {
        update = function(self)
            local _ = self.pos
            world.noise(vec2(1, 0), 1)
            self:despawn()
        end,
        run = function(self)
            world.noise(vec2(2, 0), 1)
            local _ = self.pos
        end,
    }";
    let dies_in_run_src = "return {
        update = function(self)
            local _ = self.pos
            world.noise(vec2(3, 0), 1)
        end,
        run = function(self)
            world.noise(vec2(4, 0), 1)
            self:despawn()
            wait(1)
            world.noise(vec2(5, 0), 1)
            local _ = self.pos
        end,
    }";
    let neighbour_src = "return {
        spawn = function(self) self.health = 0; self.density = 0 end,
        update = function(self) self.health += 1 end,
        run = function(self)
            while true do
                self.density += 1
                wait(1)
            end
        end,
    }";
    rig.scripts.load_source("dies_in_update", dies_in_update_src).unwrap();
    rig.scripts.load_source("dies_in_run", dies_in_run_src).unwrap();
    rig.scripts.load_source("neighbour", neighbour_src).unwrap();

    let dead_u = rig.spawn_scripted("dies_in_update", Vec2::new(10.0, 10.0));
    let dead_r = rig.spawn_scripted("dies_in_run", Vec2::new(10.0, 10.0));
    let alive = rig.spawn_scripted("neighbour", Vec2::new(10.0, 10.0));
    assert!(rig.errors().is_empty());

    rig.sim.actors.clock(rig.sim.time.bubbles());
    assert_eq!(rig.sim.actors.get(dead_u).unwrap().time.steps, 2);
    assert_eq!(rig.sim.actors.get(dead_r).unwrap().time.steps, 2);
    assert_eq!(rig.sim.actors.get(alive).unwrap().time.steps, 2);
    rig.tick();

    let errors = rig.errors();
    assert!(errors.is_empty(), "expected no errors on fast-bubble mid-tick despawn, got: {errors:?}");
    assert!(!rig.sim.actors.alive(dead_u));
    assert!(!rig.sim.actors.alive(dead_r));
    assert!(rig.sim.actors.alive(alive));
    assert_eq!(rig.scripts.scripted_actors(), 1);

    let count_tag = |x: f32| rig.sim.actors.noises.waiting().iter().filter(|n| n.pos.x == x).count();
    assert_eq!(count_tag(1.0), 1, "dies_in_update.update runs only on step 0");
    assert_eq!(count_tag(2.0), 0, "dies_in_update.run never runs");
    assert_eq!(count_tag(3.0), 1, "dies_in_run.update runs only on step 0");
    assert_eq!(count_tag(4.0), 1, "dies_in_run.run runs only on step 0");
    assert_eq!(count_tag(5.0), 0, "dies_in_run.run never resumes on step 1");

    let living = rig.sim.actors.get(alive).unwrap();
    assert_eq!(living.health, 2.0, "living neighbour completes both update steps");
    assert_eq!(living.density, 2.0, "living neighbour completes both run steps");
}

#[test]
fn actor_broken_by_send_skips_remaining_hooks_and_steps() {
    let mut rig = Rig::new();
    assert!(rig.sim.time.bubble(1, BubbleShape::circle(Vec2::ZERO, 64.0), 2.0));

    let src = "return {
        spawn = function(self) self.health = 0; self.density = 0 end,
        boom = function(self) error('send failed') end,
        update = function(self)
            self.health += 1
            self:send('boom')
        end,
        run = function(self)
            self.density += 1
            error('run should not execute')
        end,
    }";
    let run_src = "return {
        spawn = function(self) self.health = 0; self.density = 0 end,
        boom = function(self) error('run send failed') end,
        update = function(self) self.health += 1 end,
        run = function(self)
            while true do
                self.density += 1
                self:send('boom')
                wait(1)
            end
        end,
    }";
    rig.scripts.load_source("fragile", src).unwrap();
    rig.scripts.load_source("fragile_run", run_src).unwrap();
    let id = rig.spawn_scripted("fragile", Vec2::new(10.0, 10.0));
    let id_run = rig.spawn_scripted("fragile_run", Vec2::new(10.0, 10.0));
    assert!(rig.errors().is_empty());

    rig.sim.actors.clock(rig.sim.time.bubbles());
    assert_eq!(rig.sim.actors.get(id).unwrap().time.steps, 2);
    assert_eq!(rig.sim.actors.get(id_run).unwrap().time.steps, 2);
    rig.tick();

    let errors = rig.errors();
    assert_eq!(errors.len(), 2, "only the two send errors should be reported, got: {errors:?}");
    assert!(errors[0].contains("fragile.boom") && errors[0].contains("send failed"), "{errors:?}");
    assert!(errors[1].contains("fragile_run.boom") && errors[1].contains("run send failed"), "{errors:?}");

    let a = rig.sim.actors.get(id).unwrap();
    assert_eq!(a.health, 1.0, "step 1 update must not run after send broke the actor on step 0");
    assert_eq!(a.density, 0.0, "run must not execute after update's send broke the actor");

    let b = rig.sim.actors.get(id_run).unwrap();
    assert_eq!(b.health, 1.0, "step 1 update must not run after run's send broke the actor on step 0");
    assert_eq!(b.density, 1.0, "step 1 run must not run after run's send broke the actor on step 0");

    // Subsequent ticks keep both broken actors stopped.
    rig.sim.actors.clock(rig.sim.time.bubbles());
    rig.tick();
    assert!(rig.errors().is_empty());
    assert_eq!(rig.sim.actors.get(id).unwrap().health, 1.0);
    assert_eq!(rig.sim.actors.get(id_run).unwrap().health, 1.0);
}

#[test]
fn world_wave_emits_deterministic_wave_impulses_matching_rust() {
    let mut lua = Rig::new();
    let src = "return {
        spawn = function(self)
            world.wave(12, 28, 2.5, 36)
            world.wave(vec2(44, 28), 1.5, 20)
            world.wave(vec2(52, 28), 1.0)
        end,
    }";
    lua.scripts.load_source("splasher", src).unwrap();
    lua.spawn_scripted("splasher", Vec2::new(12.0, 28.0));
    let errs = lua.errors();
    assert!(errs.is_empty(), "world.wave errors: {errs:?}");

    let mut rust = Rig::new();
    rust.scripts.load_source("splasher", "return {}").unwrap();
    rust.spawn_scripted("splasher", Vec2::new(12.0, 28.0));
    rust.sim.world.wave(Vec2::new(12.0, 28.0), 2.5, 36.0);
    rust.sim.world.wave(Vec2::new(44.0, 28.0), 1.5, 20.0);
    rust.sim.world.wave(Vec2::new(52.0, 28.0), 1.0, 24.0);

    assert_eq!(lua.sim.world.waves.len(), 3);
    assert_eq!(lua.sim.world.waves, rust.sim.world.waves, "Luau world.wave must match Rust World::wave");
    assert_eq!(lua.sim.state_hash(), rust.sim.state_hash(), "Luau world.wave must hash identically to Rust");
}
