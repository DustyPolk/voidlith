//! Pure-CPU `HeadlessSim` integration tests: zero GPU initialization, must pass under `VOIDLITH_NO_GPU=1`.

use voidlith::headless::HeadlessSim;
use voidlith::prelude::*;

#[test]
fn headless_sim_constructs_steps_and_hashes_deterministically_without_gpu() {
    let mut a = HeadlessSim::new(60, 42, 64);
    let mut b = HeadlessSim::new(60, 42, 64);
    let mut c = HeadlessSim::new(60, 99, 64);

    assert_eq!(a.time.tick, 0);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_ne!(a.state_hash(), c.state_hash());

    a.step();
    b.step();
    c.step();
    assert_eq!(a.time.tick, 1);
    assert_eq!(a.time.played(), 1);
    assert_eq!(a.state_hash(), b.state_hash());
    assert_ne!(a.state_hash(), c.state_hash());

    a.step_ticks(19);
    b.step_ticks(19);
    assert_eq!(a.time.tick, 20);
    assert_eq!(a.state_hash(), b.state_hash());

    let reached = a.step_until(50, |s| s.time.tick == 35);
    assert!(reached);
    assert_eq!(a.time.tick, 35);

    let timed_out = a.step_until(5, |s| s.time.tick == 100);
    assert!(!timed_out);
    assert_eq!(a.time.tick, 40);

    // Already-satisfied predicate returns true without stepping.
    assert!(a.step_until(10, |s| s.time.tick == 40));
    assert_eq!(a.time.tick, 40);

    // `from_config` mirrors tick_rate, seed, and max_actors without touching the GPU.
    let mut cfg = Config::new("pure-cpu");
    cfg.tick_rate = 60;
    cfg.seed = 42;
    cfg.max_actors = 64;
    let mut d = HeadlessSim::from_config(&cfg);
    d.step_ticks(20);
    assert_eq!(d.state_hash(), b.state_hash());
}

#[cfg(all(feature = "sim-world", feature = "sim-actors"))]
#[test]
fn headless_sim_steps_world_terrain_actors_solids_and_world_ctx() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const SAND: [u8; 4] = [210, 185, 110, 255];

    let build = || {
        let mut sim = HeadlessSim::new(60, 17, 64);
        sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
            (_, 40..) => Some((ROCK, Material::Rock)),
            (10..14, 10..14) => Some((SAND, Material::Sand)),
            _ => None,
        });
        let hero = sim.actors.spawn(Actor::at(Vec2::new(32.0, 12.0))).unwrap();
        let solid = sim.world.solids.add_box(IVec2::new(44, 20), UVec2::new(6, 4)).unwrap();
        sim.world.solids.set_velocity(solid, Vec2::new(1.0, 0.0));
        sim.lights.place(Light::point(Vec2::new(24.0, 24.0), 32.0).color(Color::hex(0xffcc88)).intensity(2.0)).unwrap();
        (sim, hero, solid)
    };

    let (mut sim, hero, solid) = build();
    assert!(sim.world.solid_point(Vec2::new(12.5, 12.5)), "sand starts at y=12");

    let landed = sim.step_until(120, |s| s.actors.get(hero).unwrap().on_ground);
    assert!(landed, "actor should fall under gravity and land on rock floor");
    let hero_y = sim.actors.get(hero).unwrap().pos.y;
    assert!((hero_y - 40.0).abs() <= 1.0, "expected hero feet on y=40 rock, got {hero_y}");
    assert!(!sim.world.solid_point(Vec2::new(12.5, 12.5)), "sand should have fallen from y=12");
    assert!(sim.world.solids.get(solid).unwrap().pos.x > 44, "moving solid should advance");

    // Direct `world_ctx()` exposes `gfx: None` and all shared gameplay operations.
    let ticks_before = sim.time.tick;
    let carved = {
        let mut wctx = sim.world_ctx();
        assert!(wctx.gfx.is_none());
        let lit = wctx.light_at(Vec2::new(26.0, 24.0));
        assert!(lit.r > Settings::default().ambient.r, "light_at reads placed lights without GPU: {lit:?}");
        assert!(wctx.noise(Vec2::new(16.0, 16.0), 2.0));
        wctx.burst(Vec2::new(32.0, 20.0), 12, 2.0, [255, 128, 32], 1, 30.0);
        assert_eq!(
            wctx.impact(Impact {
                hitstop: 0,
                ..Impact::at(Vec2::new(32.0, 32.0))
            }),
            0
        );
        wctx.carve(Vec2::new(32.0, 44.0), 8.0, Some(1))
    };
    assert!(carved > 0, "carve should remove solid rock pixels");
    assert!(sim.fx.active() > 0, "impact should register deterministic fx");

    sim.step_ticks(20);
    assert!(sim.actors.get(hero).unwrap().pos.y > hero_y + 2.0, "actor should drop into carved hole");

    // A second identically seeded run produces the exact same state hash.
    let (mut sim2, _, _) = build();
    sim2.step_ticks(ticks_before as u32);
    {
        let mut wctx = sim2.world_ctx();
        let _ = wctx.noise(Vec2::new(16.0, 16.0), 2.0);
        wctx.burst(Vec2::new(32.0, 20.0), 12, 2.0, [255, 128, 32], 1, 30.0);
        let _ = wctx.impact(Impact {
            hitstop: 0,
            ..Impact::at(Vec2::new(32.0, 32.0))
        });
        let _ = wctx.carve(Vec2::new(32.0, 44.0), 8.0, Some(1));
    }
    sim2.step_ticks(20);
    assert_eq!(sim.state_hash(), sim2.state_hash());
}

#[cfg(feature = "sim-actors")]
#[test]
fn headless_sim_step_with_respects_pause_world_and_hitstop() {
    let mut sim = HeadlessSim::new(60, 5, 32);
    let actor = sim
        .actors
        .spawn(Actor {
            gravity: 0.0,
            collides: false,
            vel: Vec2::new(2.0, 0.0),
            ..Actor::at(Vec2::ZERO)
        })
        .unwrap();

    let mut calls = 0u32;
    sim.step_with(|ctx| {
        assert!(ctx.gfx.is_none());
        calls += 1;
        let _ = ctx.rng.next_u32();
    });
    assert_eq!(calls, 1);
    assert_eq!(sim.time.tick, 1);
    assert_eq!(sim.time.world_ticks(), 1);
    assert_eq!(sim.actors.get(actor).unwrap().pos.x, 2.0);

    // Held world: `step_with` callback still runs and `tick` advances, but world/actors stay frozen.
    sim.time.pause_world(true);
    sim.step_with(|_| calls += 1);
    assert_eq!(calls, 2);
    assert_eq!(sim.time.tick, 2);
    assert_eq!(sim.time.world_ticks(), 1);
    assert_eq!(sim.actors.get(actor).unwrap().pos.x, 2.0);
    sim.time.pause_world(false);

    // Hit-stop: callback and tick counter stand still while hitstop ticks down.
    sim.time.hitstop(2);
    sim.step_with(|_| calls += 1);
    sim.step_with(|_| calls += 1);
    assert_eq!(calls, 2);
    assert_eq!(sim.time.tick, 2);
    sim.step_with(|_| calls += 1);
    assert_eq!(calls, 3);
    assert_eq!(sim.time.tick, 3);
    assert_eq!(sim.actors.get(actor).unwrap().pos.x, 4.0);
}

#[test]
fn headless_sim_input_helpers_drive_keys_mouse_and_actions() {
    let mut sim = HeadlessSim::new(60, 1, 16);
    sim.input.bind("jump", [Key::Space]);
    sim.input.bind_axis("move", Key::A, Key::D);

    // `tap_key` presses for exactly one tick and releases afterward.
    sim.tap_key(Key::Space);
    assert_eq!(sim.time.tick, 1);
    assert!(sim.input.key_pressed(Key::Space));
    assert!(sim.input.key_down(Key::Space));
    assert!(sim.input.pressed("jump"));
    sim.step();
    assert!(!sim.input.key_down(Key::Space));
    assert!(sim.input.key_released(Key::Space));
    assert!(sim.input.released("jump"));

    // `hold_key` with 0 ticks does nothing.
    let tick_before = sim.time.tick;
    sim.hold_key(Key::D, 0);
    assert_eq!(sim.time.tick, tick_before);
    assert!(!sim.input.key_down(Key::D));

    // `hold_key` holds for N ticks then releases on the next tick.
    sim.hold_key(Key::D, 4);
    assert_eq!(sim.time.tick, tick_before + 4);
    assert!(sim.input.key_down(Key::D));
    assert!(!sim.input.key_pressed(Key::D));
    assert_eq!(sim.input.value("move"), 1.0);
    sim.step();
    assert!(!sim.input.key_down(Key::D));
    assert!(sim.input.key_released(Key::D));
    assert_eq!(sim.input.value("move"), 0.0);

    // `set_key`, `set_mouse_button`, and `mouse_virtual` drive `step_with` callbacks cleanly.
    sim.mouse_virtual(Vec2::new(42.0, 18.0));
    sim.set_key(Key::A, true);
    sim.set_mouse_button(MouseButton::Left, true);
    sim.step_with(|ctx| {
        assert_eq!(ctx.input.mouse_window, Vec2::new(42.0, 18.0));
        assert_eq!(ctx.input.mouse_world, Vec2::new(42.0, 18.0));
        assert!(ctx.input.key_pressed(Key::A));
        assert_eq!(ctx.input.value("move"), -1.0);
        assert!(ctx.input.mouse_pressed(MouseButton::Left));
        assert!(ctx.input.mouse_down(MouseButton::Left));
    });
    sim.set_key(Key::A, false);
    sim.set_mouse_button(MouseButton::Left, false);
    sim.step_with(|ctx| {
        assert!(ctx.input.key_released(Key::A));
        assert!(!ctx.input.key_down(Key::A));
        assert!(ctx.input.mouse_released(MouseButton::Left));
        assert!(!ctx.input.mouse_down(MouseButton::Left));
    });
}

#[cfg(all(feature = "aseprite", feature = "sim-actors"))]
#[test]
fn headless_sim_loads_cpu_sheet_metadata_tuning_and_silent_audio() {
    use voidlith::assets::LoadOpts;

    let mut sim = HeadlessSim::default();
    assert!(!sim.audio.connected(), "audio starts silent");

    let sheet_id = sim
        .load_sheet_metadata("player", "assets/player.aseprite", LoadOpts::new(Pivot::BottomCenter))
        .expect("load player.aseprite metadata without GPU");
    assert_eq!(sim.assets.find("player"), Some(sheet_id));
    let sheet = sim.assets.sheet(sheet_id);
    assert!(!sheet.frames.is_empty());

    let mut actor = Actor {
        gravity: 0.0,
        collides: false,
        ..Actor::at(Vec2::new(10.0, 10.0))
    };
    actor.sheet = Some(sheet_id);
    actor.anim = sheet.all();
    let id = sim.actors.spawn(actor).unwrap();

    sim.step_ticks(15);
    assert!(sim.actors.alive(id));

    let speed = sim.tuning.tune("hero.speed", 3.5, 0.0..=10.0);
    assert_eq!(speed, 3.5);

    let beep = Sound::from_samples(22_050, 1, vec![0.0; 256]).unwrap();
    let _voice = sim.audio.play(&beep);
}

#[cfg(feature = "lua")]
#[test]
fn headless_sim_runs_luau_scripts_with_input_helpers_and_hashes_vars() {
    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const HERO_SCRIPT: &str = "return {
        spawn = function(self)
            self.vars.jumps = 0
        end,
        update = function(self)
            local step = tune('hero.step', 2, 0, 10)
            if input.down('d') then
                self.pos = self.pos + vec2(step, 0)
            end
            if input.pressed('space') then
                self.vars.jumps += 1
                world.carve(vec2(30, 36), 4)
            end
        end,
    }";
    const SOLID_SCRIPT: &str = "return {
        spawn = function(self)
            self.vel = vec2(self.props.vx or 1, 0)
        end,
    }";

    let run = |do_jump: bool| {
        let mut sim = HeadlessSim::new(60, 77, 32);
        sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 32).then_some((ROCK, Material::Rock)));
        sim.scripts.load_source("hero", HERO_SCRIPT).unwrap();
        sim.scripts.load_source("mover_solid", SOLID_SCRIPT).unwrap();

        let hero = sim
            .spawn_scripted(
                "hero",
                Actor {
                    gravity: 0.0,
                    collides: false,
                    ..Actor::at(Vec2::new(10.0, 10.0))
                },
            )
            .unwrap();
        let solid = sim.world.solids.add_box(IVec2::new(4, 4), UVec2::new(6, 4)).unwrap();
        sim.attach_solid_script(solid, "mover_solid", &[("vx".into(), voidlith::world::tilemap::Prop::Number(2.0))]);

        sim.mouse_virtual(Vec2::new(30.0, 36.0));
        sim.hold_key(Key::D, 5);
        if do_jump {
            sim.tap_key(Key::Space);
        } else {
            sim.step();
        }
        assert!(sim.scripts.take_errors().is_empty());
        (sim, hero, solid)
    };

    let (mut a, hero_a, solid_a) = run(true);
    let (b, _, _) = run(true);
    let (c, _, _) = run(false);

    assert_eq!(a.actors.get(hero_a).unwrap().pos, Vec2::new(20.0, 10.0));
    assert!(!a.world.solid_point(Vec2::new(30.5, 36.5)), "Lua jump carved terrain at mouse_world");
    assert_eq!(a.world.solids.get(solid_a).unwrap().pos.x, 4 + 6 * 2, "scripted moving solid advanced every tick");
    assert_eq!(a.state_hash(), b.state_hash(), "identical scripted runs must match state_hash");
    assert_ne!(a.state_hash(), c.state_hash(), "different Lua vars and terrain must produce different state_hash");

    // Verify `attach_script` and `with_scripts` helpers.
    let extra = a
        .actors
        .spawn(Actor {
            gravity: 0.0,
            collides: false,
            ..Actor::at(Vec2::ZERO)
        })
        .unwrap();
    a.attach_script(extra, "hero");
    let count = a.with_scripts(|scripts, _ctx| scripts.scripted_actors());
    assert_eq!(count, 2);
    assert!(a.scripts.take_errors().is_empty());
}

#[cfg(all(feature = "sim-weather", feature = "sim-world"))]
#[test]
fn headless_sim_steps_weather_deterministically_without_gpu() {
    use voidlith::sim::weather::{Climate, WeatherState};

    let run = || {
        let mut sim = HeadlessSim::new(60, 123, 16);
        sim.world
            .create_terrain(64, 64, Vec2::ZERO, 10)
            .generate_materials(|_, y| (y >= 48).then_some(([90, 80, 70, 255], Material::Rock)));
        sim.weather.set_climate(Climate::stormy());
        sim.weather.force(WeatherState::Storm, 10);
        sim.step_ticks(30);
        sim
    };

    let a = run();
    let b = run();
    assert!(a.weather.is_on());
    assert!(a.weather.readings().rain > 0.0);
    assert_eq!(a.state_hash(), b.state_hash());
}

#[cfg(all(feature = "sim-weather", feature = "sim-world", feature = "sim-actors", feature = "wgpu-wgsl"))]
#[test]
fn headless_sim_matches_engine_state_hash_bit_for_bit_across_storm_solids_and_hitstop() {
    use voidlith::headless::HeadlessGame;
    use voidlith::sim::fx::Effect;
    use voidlith::sim::weather::{Climate, WeatherState};

    const ROCK: [u8; 4] = [90, 80, 70, 255];
    const WATER: [u8; 4] = [40, 110, 220, 255];
    const WOOD: [u8; 4] = [124, 86, 52, 255];

    fn build_world(sim: &mut voidlith::sim::SimState) {
        sim.world
            .create_terrain(160, 96, Vec2::ZERO, 10)
            .generate_materials(|x, y| match (x, y) {
                (_, 82..) => Some((ROCK, Material::Rock)),
                (30..55, 72..82) => Some((WOOD, Material::Wood)),
                (90..130, 76..82) => Some((WATER, Material::Water)),
                _ => None,
            });
        let solid = sim.world.solids.add_box(IVec2::new(20, 40), UVec2::new(14, 4)).unwrap();
        sim.world.solids.set_velocity(solid, Vec2::new(0.5, 0.0));
        let mut walker = Actor::at(Vec2::new(26.0, 40.0));
        walker.hearing = 0.05;
        let _ = sim.actors.spawn(walker).unwrap();
        let _ = sim.actors.spawn(Actor::at(Vec2::new(110.0, 66.0))).unwrap();
        sim.weather.set_climate(Climate::stormy());
        sim.weather.force(WeatherState::Storm, 15);
        sim.weather.hold(true);
        sim.weather.set_focus(Vec2::new(80.0, 45.0));
    }

    #[derive(Clone)]
    struct StormGame;
    impl Game for StormGame {
        fn update(&mut self, ctx: &mut Ctx) {
            if ctx.time.tick == 20 {
                ctx.weather.strike(Vec2::new(42.0, 0.0));
            }
            if ctx.time.tick == 40 {
                ctx.time.hitstop(3);
            }
            if ctx.time.tick == 60 {
                ctx.weather.strike(Vec2::new(110.0, 0.0));
            }
        }
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(80.0, 45.0));
        }
    }

    let mut cfg = Config::new("storm-parity");
    cfg.tick_rate = 60;
    cfg.seed = 321;
    cfg.max_actors = 32;
    cfg.gfx = GfxConfig::headless_test((160, 90));

    let mut game = HeadlessGame::without_gpu(&cfg, 1, |ctx| {
        build_world(ctx.sim);
        StormGame
    })
    .unwrap();

    let mut cpu = HeadlessSim::from_config(&cfg);
    build_world(&mut cpu.sim);
    assert_eq!(cpu.state_hash(), game.engine.state_hash(), "initial state_hash must match");

    let mut saw_flash = false;
    let mut saw_shockwave = false;
    let mut saw_shake = false;
    for step in 0..160 {
        game.step();
        cpu.step_with(|ctx| {
            if ctx.time.tick == 20 {
                ctx.weather.strike(Vec2::new(42.0, 0.0));
            }
            if ctx.time.tick == 40 {
                ctx.time.hitstop(3);
            }
            if ctx.time.tick == 60 {
                ctx.weather.strike(Vec2::new(110.0, 0.0));
            }
        });
        for eff in cpu.fx.effects() {
            match eff {
                Effect::Flash(_) => saw_flash = true,
                Effect::Shockwave(_) => saw_shockwave = true,
                Effect::Shake(_) => saw_shake = true,
                _ => {}
            }
        }
        assert_eq!(
            cpu.state_hash(),
            game.engine.state_hash(),
            "HeadlessSim and Engine state_hash diverged at step {step} (tick={})",
            cpu.time.tick
        );
    }
    assert!(saw_flash && saw_shockwave && saw_shake, "test must exercise lightning flash ({saw_flash}), thunder shockwave ({saw_shockwave}), and thunder shake ({saw_shake})");
}

#[cfg(all(feature = "sim-world", feature = "wgpu-wgsl"))]
#[test]
fn headless_sim_and_engine_observe_identical_wind_when_set_via_sim_or_renderer_settings() {
    use voidlith::headless::HeadlessGame;

    const SAND: [u8; 4] = [210, 185, 110, 255];
    const ROCK: [u8; 4] = [90, 80, 70, 255];

    fn make_world(world: &mut World) {
        world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
            (_, 56..) => Some((ROCK, Material::Rock)),
            (40..56, 8..20) => Some((SAND, Material::Sand)),
            _ => None,
        });
    }

    #[derive(Clone)]
    struct WindyGame;
    impl Game for WindyGame {
        fn update(&mut self, ctx: &mut Ctx) {
            if ctx.time.tick == 0 {
                ctx.gfx.settings.wind = Vec2::new(1.8, 0.0);
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }

    let mut cfg = Config::new("wind-parity");
    cfg.seed = 19;
    cfg.gfx = GfxConfig::headless_test((96, 64));

    let mut game = HeadlessGame::without_gpu(&cfg, 1, |ctx| {
        make_world(&mut ctx.world);
        WindyGame
    })
    .unwrap();

    let mut cpu = HeadlessSim::from_config(&cfg);
    make_world(&mut cpu.world);

    for step in 0..40 {
        game.step();
        cpu.step_with(|ctx| {
            if ctx.time.tick == 0 {
                ctx.sim.wind = Vec2::new(1.8, 0.0);
            }
        });
        assert_eq!(cpu.state_hash(), game.engine.state_hash(), "wind parity diverged at step {step}");
    }
}

#[cfg(all(feature = "sim-world", feature = "sim-weather", feature = "wgpu-wgsl"))]
#[test]
fn live_engine_ticks_honour_reduce_flashes_and_weather_look_thunder_settings() {
    use voidlith::headless::HeadlessGame;
    use voidlith::sim::fx::Effect;
    use voidlith::sim::weather::Climate;

    const ROCK: [u8; 4] = [90, 80, 70, 255];

    #[derive(Clone)]
    struct StrikeGame;
    impl Game for StrikeGame {
        fn update(&mut self, ctx: &mut Ctx) {
            if ctx.time.tick == 0 {
                ctx.weather.set_climate(Climate::stormy());
                ctx.weather.set_focus(Vec2::new(48.0, 32.0));
                ctx.weather.strike(Vec2::new(64.0, 56.0));
            }
        }
        fn draw(&self, _: &mut Frame) {}
    }

    let mut cfg = Config::new("storm-fx-settings");
    cfg.seed = 41;
    cfg.gfx = GfxConfig::headless_test((96, 64));

    let mut game = HeadlessGame::without_gpu(&cfg, 1, |ctx| {
        ctx.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 56).then_some((ROCK, Material::Rock)));
        ctx.gfx.settings.reduce_flashes = true;
        ctx.gfx.weather_look.thunder_ring = 5.0;
        ctx.gfx.weather_look.thunder_ticks = 30;
        ctx.gfx.weather_look.thunder_shake = 3.0;
        StrikeGame
    })
    .unwrap();

    let mut saw_reduced_flash = false;
    let mut saw_custom_shockwave = false;
    for _ in 0..40 {
        game.step();
        for effect in game.engine.fx.effects() {
            match effect {
                Effect::Flash(f) => {
                    let peak = f.intensity.at(0.0);
                    assert!((peak - 0.9).abs() < 1e-4, "reduce_flashes must halve ground-strike flash to 0.9, got {peak}");
                    saw_reduced_flash = true;
                }
                Effect::Shockwave(s) => {
                    let peak = s.strength.at(0.0);
                    assert!(peak > 2.5, "custom thunder_ring=5.0 must scale shockwave strength, got {peak}");
                    assert_eq!(s.radius.ticks, 30, "custom thunder_ticks=30 must set shockwave duration");
                    saw_custom_shockwave = true;
                }
                _ => {}
            }
        }
    }
    assert!(saw_reduced_flash && saw_custom_shockwave, "must observe both reduced flash ({saw_reduced_flash}) and custom shockwave ({saw_custom_shockwave})");
}
