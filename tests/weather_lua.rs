//! The weather in Lua (SPEC.md sections 14.2 and 15.5): the read-only
//! `weather` table, its questions about a point, and the `lightning` hook.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::actors::{Hook, HookArg};
use voidlith::sim::weather::{Climate, Readings, WeatherEvent, WeatherState};

const ROCK: [u8; 4] = [100, 92, 84, 255];

/// A floor at row 80 and a roof from x 50 to 110, rows 40 to 46.
fn world(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    ((y >= 80) || ((50..110).contains(&x) && (40..46).contains(&y))).then_some((ROCK, Material::Rock))
}

/// The weather on, in a gusty storm. Each tick `update` broadcasts what Rust reads, for the
/// probe script to compare with what Lua reads, and the points it asks about with Rust's
/// answers.
#[derive(Clone)]
struct Stormy {
    hooks: [Hook; 3],
}

const POINTS: [Vec2; 6] = [
    Vec2::new(20.0, 70.0),  // open ground, above the floor
    Vec2::new(80.0, 30.0),  // above the roof
    Vec2::new(80.0, 60.0),  // under the roof
    Vec2::new(80.0, 85.0),  // in the floor
    Vec2::new(140.0, 79.5), // just above the floor
    Vec2::new(-30.0, 90.0), // outside the world
];

impl Stormy {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(world);
        ctx.weather.set_climate(Climate::temperate());
        ctx.weather.force(WeatherState::Storm, 60);
        ctx.weather.hold(true);
        ctx.weather.set_focus(Vec2::new(80.0, 45.0));
        Stormy { hooks: [ctx.actors.hook("expect_numbers"), ctx.actors.hook("expect_rest"), ctx.actors.hook("ask")] }
    }
}

impl Game for Stormy {
    fn update(&mut self, ctx: &mut Ctx) {
        let r = ctx.weather.readings();
        let n = |v: f32| HookArg::Number(v as f64);
        ctx.actors.broadcast(self.hooks[0], &[n(r.rain), n(r.cover), n(r.storm), n(r.wetness)]);
        let state = HookArg::Number(ctx.weather.state() as u8 as f64);
        ctx.actors.broadcast(self.hooks[1], &[n(r.gust), HookArg::Vector(r.wind), state]);
        let p = POINTS[(ctx.time.tick % POINTS.len() as u64) as usize];
        let exposed = HookArg::Number(ctx.world.exposed(p) as u8 as f64);
        let wind = HookArg::Vector(ctx.weather.wind_at(p.x, ctx.time.tick));
        ctx.actors.broadcast(self.hooks[2], &[HookArg::Vector(p), exposed, wind]);
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

fn game<G: Game>(init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> HeadlessGame<G> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, init).unwrap();
    h.engine.hot_reload.enabled = false;
    h
}

fn floating(x: f32, y: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, ignores_liquid: true, ..Actor::at(Vec2::new(x, y)) }
}

/// Reads every field of `weather` and fails, by an error, on any that differs from Rust.
/// Counts the checks that passed in `layer`, and the questions in `height`.
const PROBE: &str = r#"
local STATES = { clear = 0, cloudy = 1, rain = 2, storm = 3 }
local function same(what, lua, rust)
    if lua ~= rust then error(what .. ": Lua reads " .. tostring(lua) .. ", Rust " .. tostring(rust)) end
end
return {
    spawn = function(self)
        self.layer = 0
        self:tag("probe")
    end,
    expect_numbers = function(self, rain, cover, storm, wetness)
        same("rain", weather.rain, rain)
        same("cover", weather.cover, cover)
        same("storm", weather.storm, storm)
        same("wetness", weather.wetness, wetness)
        self.layer = (self.layer + 1) % 200
    end,
    expect_rest = function(self, gust, wind, state)
        same("gust", weather.gust, gust)
        same("wind", weather.wind, wind)
        same("state", STATES[weather.state], state)
        self.vars.seen_rain = self.vars.seen_rain or weather.rain > 0.5
        self.vars.seen_storm = self.vars.seen_storm or weather.state == "storm"
    end,
    ask = function(self, p, exposed, wind)
        same("exposed at " .. tostring(p), weather.exposed(p), exposed == 1)
        same("wind_at " .. tostring(p), weather.wind_at(p), wind)
        self.vars.asked = (self.vars.asked or 0) + 1
        if exposed == 1 then self.vars.open = (self.vars.open or 0) + 1 end
    end,
    -- Writing to the table is an error.
    update = function(self)
        if self.vars.tried == nil then
            self.vars.tried = true
            local ok = pcall(function() weather.rain = 1 end)
            self.vars.read_only = not ok
        end
    end,
}
"#;

#[test]
fn a_script_reads_every_field_as_rust_does_and_cannot_write_them() {
    let mut h = game(Stormy::init);
    h.engine.scripts.load_source("probe", PROBE).unwrap();
    let probe = h.engine.ctx().spawn_scripted("probe", floating(10.0, 10.0)).unwrap();
    for _ in 0..600 {
        h.step();
    }
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    // Every check passed in every tick: the layer counted 600 of them.
    assert_eq!(h.engine.actors.get(probe).unwrap().layer, (600 % 200) as u8);
    // The vars live in Lua: a second script reads them and fails if any is wrong.
    h.engine.scripts.load_source("judge", r#"
        return { spawn = function(self)
            local p = world.nearest(self.pos, "probe")
            local v = p.vars
            assert(v.seen_rain and v.seen_storm, "the storm was read")
            assert(v.asked == 600 and v.open == 400, "asked " .. tostring(v.asked) .. ", open " .. tostring(v.open))
            assert(v.read_only, "weather is read-only")
            self.layer = 77
        end }
    "#).unwrap();
    let judge = h.engine.ctx().spawn_scripted("judge", floating(12.0, 10.0)).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(h.engine.actors.get(judge).unwrap().layer, 77);
}

/// While the weather is off, every number reads 0 and the state "clear".
#[test]
fn with_the_weather_off_the_numbers_are_zero() {
    #[derive(Clone)]
    struct Calm;
    impl Calm {
        fn init(_: &mut Ctx) -> Self {
            Calm
        }
    }

    impl Game for Calm {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut h = game(Calm::init);
    h.engine.scripts.load_source("calm", r#"
        return { update = function(self)
            local w = weather
            assert(w.rain == 0 and w.cover == 0 and w.storm == 0 and w.wetness == 0 and w.gust == 0)
            assert(w.wind == vec2(0, 0) and w.state == "clear")
            assert(w.exposed(vec2(0, 0)), "no terrain: everywhere is open")
            self.layer = 5
        end }
    "#).unwrap();
    let a = h.engine.ctx().spawn_scripted("calm", floating(0.0, 0.0)).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(h.engine.actors.get(a).unwrap().layer, 5);
}

/// A storm over the floor, and two strikes the game calls down at tick 100.
#[derive(Clone)]
struct Strikes;

impl Strikes {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(world);
        ctx.weather.set(Readings { cover: 1.0, rain: 1.0, storm: 1.0, ..Default::default() });
        ctx.weather.set_focus(Vec2::new(80.0, 45.0));
        Strikes
    }
}

impl Game for Strikes {
    fn update(&mut self, ctx: &mut Ctx) {
        // Two strikes called down by the game, after `update`'s own reading of the events.
        if ctx.time.tick == 100 {
            ctx.weather.strike(Vec2::new(20.0, 0.0));
            ctx.weather.strike(Vec2::new(140.0, 0.0));
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

#[test]
fn a_lightning_hook_runs_once_per_ground_strike_and_others_are_not_called() {
    let mut h = game(Strikes::init);
    h.engine.scripts.load_source("hearer", r#"
        return { spawn = function(self) self.layer = 0 end, lightning = function(self, pos, distance)
            self.vars.heard = (self.vars.heard or 0) + 1
            self.layer = self.vars.heard
            self.half_width = distance
            self.vars.last = pos
        end }
    "#).unwrap();
    h.engine.scripts.load_source("deaf", "return { update = function(self) self.layer = 3 end }").unwrap();
    let hearer = h.engine.ctx().spawn_scripted("hearer", floating(30.0, 20.0)).unwrap();
    let deaf = h.engine.ctx().spawn_scripted("deaf", floating(60.0, 20.0)).unwrap();
    let mut sky = 0;
    let mut ground: Vec<Vec2> = Vec::new();
    for _ in 0..600 {
        h.step();
        let before = ground.len();
        for e in h.engine.weather.events() {
            match *e {
                WeatherEvent::Lightning { pos, ground: true } => ground.push(pos),
                WeatherEvent::Lightning { ground: false, .. } => sky += 1,
                _ => {}
            }
        }
        // Heard in the same tick, as often as the ground was struck, at its own distance.
        let a = h.engine.actors.get(hearer).unwrap();
        assert_eq!(a.layer as usize, ground.len() % 256, "tick {}", h.engine.time.tick);
        if ground.len() > before {
            let last = *ground.last().unwrap();
            assert!((a.half_width - (last - a.pos).length()).abs() < 1e-3, "distance {} to {last}", a.half_width);
        }
        assert_eq!(h.engine.actors.get(deaf).unwrap().layer, 3);
    }
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(ground.len() >= 4, "{} ground strikes, {sky} sky flashes", ground.len());
    assert!(sky > 0, "sky flashes are not heard: {sky} of them");
}

