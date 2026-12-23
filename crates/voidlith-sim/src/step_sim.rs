//! Canonical deterministic CPU simulation tick (`step_sim`) layered over `step_world`.
//!
//! `step_world` (`crate::world_step`) stays strictly world-only for Foresight (ADR-0012).
//! `step_sim` sits above it and owns the single deterministic CPU ordering across `World`,
//! `WeatherSim`, `Actors`, `WaveField`, and `FxPool` — shared by both live `Engine` and
//! pure-CPU `HeadlessSim` so their `SimState::state_hash()` stays bit-for-bit identical,
//! including during storms with lightning and thunder.

#[cfg(all(feature = "sim-weather", feature = "sim-actors"))]
use crate::actors::HookArg;
#[cfg(feature = "sim-actors")]
use crate::assets::SpriteSheet;
use crate::sim_state::SimState;
#[cfg(feature = "sim-actors")]
use crate::types::ParticleSink;
#[cfg(all(feature = "sim-weather", feature = "sim-actors"))]
use crate::weather::WeatherEvent;
use crate::world_step::{WorldParts, WorldTick, step_world};
use glam::Vec2;

/// Host hooks invoked at the exact points of [`step_sim`] where external host subsystems
/// (game update, Luau scripts, sprite sheets, particle sink, audio, and renderer visuals)
/// interact with the deterministic simulation.
///
/// Every method has a no-op default, and `()` implements `SimHost` for pure-CPU simulation
/// ticks with no external host.
pub trait SimHost {
    /// Called during `after_waves` when `WeatherSim` updates the wind and gust.
    /// Live hosts mirror these onto renderer settings; headless hosts ignore them.
    #[cfg(feature = "sim-weather")]
    fn on_weather_wind(&mut self, _wind: Vec2, _gust: f32) {}

    /// Runs the host's per-tick update (`Game::update` or `HeadlessSim::step_with` callback)
    /// at the exact `update` point of the tick.
    ///
    /// `step_sim` clears `sim.fx` transition events immediately after this returns.
    /// Live hosts reconcile `sim.wind` with renderer settings before returning.
    fn update(&mut self, _sim: &mut SimState) {}

    /// Storm `FxPool` strengths used for thunder shockwaves, thunder shake, and ground-strike
    /// point flashes. Live hosts supply `Renderer::storm_fx` (honouring `Settings::reduce_flashes`
    /// and `WeatherLook`'s thunder/flash settings); pure-CPU hosts use [`crate::weather::StormFx::default`].
    #[cfg(feature = "sim-weather")]
    fn storm_fx(&self) -> crate::weather::StormFx {
        crate::weather::StormFx::default()
    }

    /// Runs scripts for this tick before actor sensing and material simulation.
    ///
    /// Return `true` if the host ran scripts (which consume and clear actor broadcasts and
    /// sensed events); return `false` (default) to let `step_sim` clear them itself.
    fn tick_scripts(&mut self, _sim: &mut SimState) -> bool {
        false
    }

    /// Optional visual-only particle sink for CPU simulation particles (e.g. burning actors).
    #[cfg(feature = "sim-actors")]
    fn particle_sink(&mut self) -> Option<&mut dyn ParticleSink> {
        None
    }

    /// Called immediately after `World::simulate_materials`, while terrain blasts, sparks,
    /// and arcs are still listed, before `step_world` clears explosions. Must not mutate
    /// simulation state.
    #[cfg(feature = "sim-world")]
    fn after_materials(&mut self, _sim: &mut SimState) {}

    /// Sprite sheets used to advance actor animations and emit frame events.
    #[cfg(feature = "sim-actors")]
    fn sheets(&self) -> &[SpriteSheet] {
        &[]
    }

    /// Called at the end of `after_solids`, after actors stepped, actor waves emitted,
    /// actors heard noises, and deterministic storm FX were queued into `sim.fx`.
    fn after_solids(&mut self, _sim: &mut SimState) {}
}

impl SimHost for () {}

/// Moves a whole [`SimState`] forward by one deterministic world tick, layered over
/// [`step_world`] (which stays world-only for Foresight, ADR-0012).
///
/// `view_size` is the deterministic virtual viewport size in world pixels (e.g. `(320.0, 180.0)`),
/// used for weather rain-probe bounds and deterministic thunder shockwave geometry so live
/// `Engine` and pure-CPU `HeadlessSim` produce identical `SimState::state_hash()`.
pub fn step_sim<H: SimHost>(sim: &mut SimState, view_size: Vec2, host: &mut H) {
    struct SimTick<'a, H: SimHost> {
        sim: &'a mut SimState,
        #[cfg_attr(not(feature = "sim-weather"), allow(dead_code))]
        view_size: Vec2,
        host: &'a mut H,
        #[cfg(feature = "sim-actors")]
        rain: f32,
    }

    impl<H: SimHost> WorldTick for SimTick<'_, H> {
        fn parts(&mut self) -> WorldParts<'_> {
            let sim = &mut *self.sim;
            WorldParts {
                world: &mut sim.world,
                actors: &mut sim.actors,
                bubbles: sim.time.bubbles(),
                world_tick: sim.time.world_ticks(),
                tick_rate: sim.time.tick_rate,
                wind_x: sim.wind.x,
            }
        }

        fn after_waves(&mut self) {
            #[cfg(feature = "sim-weather")]
            {
                let sim = &mut *self.sim;
                #[cfg(feature = "sim-world")]
                let weather_wind = sim.weather.before_update(&mut sim.world, sim.time.world_ticks(), sim.time.tick_rate, self.view_size.x);
                #[cfg(not(feature = "sim-world"))]
                let weather_wind = sim.weather.before_update_no_world(sim.time.tick_rate);
                if let Some((wind, gust)) = weather_wind {
                    sim.wind = wind;
                    self.host.on_weather_wind(wind, gust);
                }
            }
            self.host.update(self.sim);
            self.sim.fx.clear_transition_events();

            #[cfg(all(feature = "sim-weather", feature = "sim-world"))]
            self.sim.weather.after_update(&mut self.sim.world);

            #[cfg(all(feature = "sim-weather", feature = "sim-actors"))]
            for event in self.sim.weather.events() {
                if let WeatherEvent::Lightning { pos, ground: true } = *event {
                    let hook = self.sim.actors.hook("lightning");
                    self.sim.actors.broadcast(hook, &[HookArg::Vector(pos)]);
                }
            }

            #[cfg(feature = "sim-actors")]
            self.sim.actors.clock(self.sim.time.bubbles());
        }

        fn before_materials(&mut self) {
            #[cfg(feature = "sim-actors")]
            self.sim.actors.clear_splashes();

            let ran_scripts = self.host.tick_scripts(self.sim);
            #[cfg(feature = "sim-actors")]
            if !ran_scripts {
                self.sim.actors.clear_broadcasts();
                self.sim.actors.clear_sensed();
            }
            #[cfg(not(feature = "sim-actors"))]
            let _ = ran_scripts;

            #[cfg(feature = "sim-actors")]
            {
                let sim = &mut *self.sim;
                #[cfg(feature = "sim-weather")]
                {
                    self.rain = if sim.weather.is_on() { sim.weather.readings().rain } else { 0.0 };
                }
                sim.actors.sense(&sim.world, self.rain, &mut sim.rng);
                let particles = self.host.particle_sink();
                sim.actors.burn_world(&mut sim.world, particles, sim.time.world_ticks(), self.rain, &mut sim.rng);
                sim.actors.press_snow(&mut sim.world);
            }
        }

        fn after_materials(&mut self) {
            #[cfg(feature = "sim-world")]
            self.host.after_materials(self.sim);
        }

        fn after_solids(&mut self) {
            #[cfg(feature = "sim-actors")]
            {
                let sim = &mut *self.sim;
                sim.actors.step(&sim.world, self.host.sheets(), 1000.0 / sim.time.tick_rate as f32);
                sim.world.emit_actor_waves(&sim.actors, sim.time.world_ticks());
                #[cfg(feature = "sim-weather")]
                let thunder = sim.weather.events().iter().filter_map(|e| match *e {
                    WeatherEvent::Thunder { loudness, .. } => Some(loudness),
                    _ => None,
                });
                #[cfg(not(feature = "sim-weather"))]
                let thunder = std::iter::empty::<f32>();
                sim.actors.hear(&sim.world, self.rain, thunder, sim.time.tick_rate);
            }
            #[cfg(feature = "sim-weather")]
            {
                let storm = self.host.storm_fx();
                crate::weather::emit_storm_fx_with(&self.sim.weather, self.sim.weather.focus(), self.view_size * 0.5, storm, &mut self.sim.fx);
            }

            self.host.after_solids(self.sim);
        }
    }

    let mut tick = SimTick {
        sim,
        view_size,
        host,
        #[cfg(feature = "sim-actors")]
        rain: 0.0,
    };
    step_world(&mut tick);
}

/// Runs either a held-world update (only `host.update(sim)` + `sim.fx.clear_transition_events()`)
/// or a full [`step_sim`] tick when `!held`.
pub fn step_sim_or_held<H: SimHost>(sim: &mut SimState, held: bool, view_size: Vec2, host: &mut H) {
    if held {
        host.update(sim);
        sim.fx.clear_transition_events();
    } else {
        step_sim(sim, view_size, host);
    }
}

/// Shared forward-tick shell used by both `TimelineCore::run_tick` and `HeadlessSim::step_with`:
/// checks `world_paused`, steps hitstop, toggles `fx.set_in_tick`, invokes `run_body(sim, held)`,
/// advances `time.tick`, `time.played`, and (when `!held`) `time.world_ticks`, and ticks
/// game-time `fx.tick(false)` when `!held`.
///
/// Returns `true` when the world clock advanced (`!hitstop && !held`).
pub fn forward_tick(sim: &mut SimState, run_body: impl FnOnce(&mut SimState, bool)) -> bool {
    let held = sim.time.world_paused();
    let mut world_stepped = false;
    if !sim.time.step_hitstop() {
        sim.fx.set_in_tick(true);
        run_body(sim, held);
        sim.fx.set_in_tick(false);
        sim.time.tick += 1;
        sim.time.advance_played();
        if !held {
            world_stepped = true;
            sim.time.advance_world();
        }
    }
    if !held {
        sim.fx.tick(false);
    }
    world_stepped
}

#[cfg(all(test, feature = "sim-world", feature = "sim-actors", feature = "sim-weather", feature = "rewind"))]
mod tests {
    use super::*;
    use crate::actors::{Actor, Sensed};
    use crate::fx::Effect;
    use crate::sim::StateHash;
    use crate::weather::{Climate, Readings, WeatherState};
    use crate::world::materials::Material;
    use glam::{IVec2, UVec2};

    const VIEW: Vec2 = Vec2::new(160.0, 90.0);
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const WATER: [u8; 4] = [40, 110, 220, 255];
    const SNOW: [u8; 4] = [235, 240, 250, 255];

    fn sim_hash(sim: &SimState) -> u64 {
        let mut h = StateHash::new();
        sim.hash_into(&mut h);
        h.finish()
    }

    #[test]
    fn lightning_strike_broadcasts_before_scripts_and_emits_deterministic_fx_and_thunder() {
        let mut sim = SimState::new(60, 7, 16);
        sim.world
            .create_terrain(200, 96, Vec2::ZERO, 10)
            .generate_materials(|_, y| (y >= 80).then_some((ROCK, Material::Rock)));
        sim.weather.set(Readings { cover: 0.8, ..Default::default() });
        sim.weather.set_focus(Vec2::new(80.0, 45.0));

        let mut listener = Actor::at(Vec2::new(80.0, 79.0));
        listener.hearing = 0.01;
        listener.gravity = 0.0;
        let listener_id = sim.actors.spawn(listener).unwrap();

        struct Probe {
            strike_tick: Option<u64>,
            saw_lightning_broadcast: Vec<Vec2>,
        }
        impl SimHost for Probe {
            fn update(&mut self, sim: &mut SimState) {
                if self.strike_tick == Some(sim.time.tick) {
                    sim.weather.strike(Vec2::new(160.0, 0.0));
                }
            }
            fn tick_scripts(&mut self, sim: &mut SimState) -> bool {
                for b in sim.actors.broadcasts() {
                    if sim.actors.hook_name(b.hook) == "lightning"
                        && let Some(HookArg::Vector(pos)) = b.args().first().copied()
                    {
                        self.saw_lightning_broadcast.push(pos);
                    }
                }
                false
            }
        }

        let mut probe = Probe { strike_tick: Some(0), saw_lightning_broadcast: Vec::new() };
        // Before thunder arrives, a quiet noise near the listener is heard.
        sim.actors.noises.make(Vec2::new(82.0, 75.0), 0.5);
        forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut probe));

        assert_eq!(probe.saw_lightning_broadcast.len(), 1, "ground strike must broadcast to actors before scripts");
        let landed = probe.saw_lightning_broadcast[0];
        assert!((landed.y - 80.0).abs() <= 1.0, "strike landed on floor: {landed}");
        assert!(
            sim.fx.effects().any(|e| matches!(e, Effect::Flash(_))),
            "ground strike must emit deterministic point flash into SimState::fx"
        );
        assert!(
            sim.actors.sensed().iter().any(|e| e.actor == listener_id && matches!(e.what, Sensed::Heard { .. })),
            "listener hears quiet noise before thunder raises the noise floor"
        );

        let mut saw_shockwave = false;
        let mut saw_shake = false;
        let mut thunder_drowned_noise = false;
        for _ in 0..80 {
            sim.actors.noises.make(Vec2::new(82.0, 75.0), 0.5);
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut probe));
            if sim.fx.effects().any(|e| matches!(e, Effect::Shockwave(_))) {
                saw_shockwave = true;
            }
            if sim.fx.effects().any(|e| matches!(e, Effect::Shake(_))) {
                saw_shake = true;
            }
            if sim.actors.noises.floor() > 1.0 {
                let heard = sim.actors.sensed().iter().any(|e| e.actor == listener_id && matches!(e.what, Sensed::Heard { .. }));
                assert!(!heard, "thunder noise floor must mask quiet noise");
                thunder_drowned_noise = true;
            }
        }
        assert!(saw_shockwave, "arriving thunder must emit deterministic shockwave into SimState::fx");
        assert!(saw_shake, "arriving thunder must emit deterministic screen shake into SimState::fx");
        assert!(thunder_drowned_noise, "arriving thunder must raise the actor hearing noise floor in after_solids");
    }

    #[test]
    fn moving_solids_snow_pressing_and_water_waves_run_in_canonical_order() {
        let mut sim = SimState::new(60, 11, 16);
        sim.world
            .create_terrain(160, 96, Vec2::ZERO, 10)
            .generate_materials(|x, y| match (x, y) {
                (_, 84..) => Some((ROCK, Material::Rock)),
                (10..50, 78..84) => Some((SNOW, Material::Snow)),
                (70..120, 74..84) => Some((WATER, Material::Water)),
                _ => None,
            });

        // Actor walking over snow presses snow footprints.
        let mut walker = Actor::at(Vec2::new(20.0, 78.0));
        walker.vel = Vec2::new(1.5, 0.0);
        let walker_id = sim.actors.spawn(walker).unwrap();
        sim.actors.set_press(walker_id, 2);

        // Actor falling into water generates a splash and Wave Field impulse.
        let mut diver = Actor::at(Vec2::new(95.0, 68.0));
        diver.vel = Vec2::new(0.0, 3.0);
        let _diver_id = sim.actors.spawn(diver).unwrap();

        // Moving Solid carrying an actor standing on top of it.
        let lift = sim.world.solids.add_box(IVec2::new(125, 40), UVec2::new(16, 4)).unwrap();
        sim.world.solids.set_velocity(lift, Vec2::new(1.0, 0.0));
        let rider = sim.actors.spawn(Actor::at(Vec2::new(133.0, 40.0))).unwrap();

        let snow_before: usize = {
            let t = sim.world.terrain.as_ref().unwrap();
            (10..50).flat_map(|x| (76..84).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count()
        };

        let mut saw_splash = false;
        let mut saw_wave = false;
        for _ in 0..10 {
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
            if !sim.actors.splashes().is_empty() {
                saw_splash = true;
            }
            if sim.world.waves.len() > 0 {
                saw_wave = true;
            }
        }
        let snow_after: usize = {
            let t = sim.world.terrain.as_ref().unwrap();
            (10..50).flat_map(|x| (76..84).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count()
        };
        assert!(snow_after < snow_before, "walking actor should press snow during before_materials: {snow_before} -> {snow_after}");
        assert!(saw_splash, "diver entering water should report a splash");
        assert!(saw_wave, "diver moving in water should emit Wave Field impulses after stepping");
        assert!(
            sim.actors.get(rider).unwrap().pos.x > 135.0,
            "Moving Solid should carry rider before actors.step: pos={:?}",
            sim.actors.get(rider).unwrap().pos
        );
    }

    #[test]
    fn forward_tick_pause_hitstop_and_storm_rewind_replay_are_exact() {
        let mut sim = SimState::new(60, 42, 16);
        sim.world.keep_edits(1 << 18);
        sim.world
            .create_terrain(160, 96, Vec2::ZERO, 10)
            .generate_materials(|_, y| (y >= 80).then_some((ROCK, Material::Rock)));
        sim.weather.set_climate(Climate::stormy());
        sim.weather.force(WeatherState::Storm, 15);
        sim.weather.hold(true);
        sim.weather.set_focus(Vec2::new(80.0, 45.0));

        // Pause world: tick and played advance, world_ticks stays still.
        sim.time.pause_world(true);
        let stepped = forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
        assert!(!stepped);
        assert_eq!((sim.time.tick, sim.time.played(), sim.time.world_ticks()), (1, 1, 0));
        sim.time.pause_world(false);

        // Hitstop: tick, played, and world_ticks stay frozen while hitstop counts down.
        sim.time.hitstop(2);
        assert!(!forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ())));
        assert!(!forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ())));
        assert_eq!((sim.time.tick, sim.time.played(), sim.time.world_ticks()), (1, 1, 0));

        // Warm into storm, snapshot, run 90 ticks with an explicit strike, restore, replay.
        for _ in 0..30 {
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
        }
        let snap = sim.snapshot();
        let mut hashes = Vec::with_capacity(90);
        for i in 0..90 {
            if i == 10 {
                sim.weather.strike(Vec2::new(110.0, 0.0));
            }
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
            hashes.push(sim_hash(&sim));
        }

        sim.restore(&snap).unwrap();
        for (i, &want) in hashes.iter().enumerate() {
            if i == 10 {
                sim.weather.strike(Vec2::new(110.0, 0.0));
            }
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
            assert_eq!(sim_hash(&sim), want, "storm replay hash mismatch at tick offset {i}");
        }
    }

    #[test]
    fn step_sim_steady_state_allocates_zero_heap() {
        let mut sim = SimState::new(60, 99, 32);
        sim.world
            .create_terrain(160, 96, Vec2::ZERO, 10)
            .generate_materials(|x, y| match (x, y) {
                (_, 82..) => Some((ROCK, Material::Rock)),
                (60..100, 76..82) => Some((WATER, Material::Water)),
                _ => None,
            });
        sim.weather.set_climate(Climate::stormy());
        sim.weather.force(WeatherState::Storm, 10);
        sim.weather.hold(true);
        sim.weather.set_focus(Vec2::new(80.0, 45.0));
        let _ = sim.actors.spawn(Actor::at(Vec2::new(80.0, 60.0)));
        let solid = sim.world.solids.add_box(IVec2::new(20, 40), UVec2::new(12, 4)).unwrap();
        sim.world.solids.set_velocity(solid, Vec2::new(0.5, 0.0));

        // Warm up caches (sky line, rain_hits, terrain regions).
        for n in 0..60 {
            if n == 20 {
                sim.weather.strike(Vec2::new(120.0, 0.0));
            }
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
        }

        let before = crate::test_alloc::alloc_count();
        for n in 0..120 {
            if n % 30 == 0 {
                sim.weather.strike(Vec2::new(40.0 + (n as f32), 0.0));
            }
            forward_tick(&mut sim, |sim, held| step_sim_or_held(sim, held, VIEW, &mut ()));
        }
        let after = crate::test_alloc::alloc_count();
        assert_eq!(after - before, 0, "step_sim allocated {} times in steady state", after - before);
    }
}
