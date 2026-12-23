//! Cold weather (SPEC.md sections 13.3 and 15.5): a climate has a
//! temperature, colder at night; the weather reads it as `cold` and gives the terrain's
//! materials its ambient heat, so still water freezes from its surface on a cold night; and
//! where it is cold enough, snow falls in place of rain, slowly, fluttering.

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::weather::{Climate, Readings, WeatherSim, WeatherState, cold_of, snow_share};

const ROCK: [u8; 4] = [100, 92, 84, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const DAY: u32 = 4 * 60 * 60;

/// A weather that runs the climate's clear sky, held, with a day of four minutes from `time`.
fn clear_days(climate: Climate, time: f32) -> WeatherSim {
    let mut w = WeatherSim::new(7);
    w.set_climate(climate);
    w.force(WeatherState::Clear, 1);
    w.hold(true);
    w.set_day(time, DAY);
    w
}

/// `cold` and the ambient heat at the end of each of the 24 hours of the second day: the
/// first is at 1 o'clock, the last at midnight.
fn hours(climate: Climate) -> Vec<(f32, u8)> {
    let mut w = clear_days(climate, 0.0);
    for _ in 0..DAY {
        w.step(60);
    }
    (0..24)
        .map(|_| {
            for _ in 0..DAY / 24 {
                w.step(60);
            }
            (w.readings().cold, w.ambient_heat().unwrap())
        })
        .collect()
}

/// The hour (1 to 24) at which `cold` is highest, and the one at which it is lowest.
fn coldest_and_warmest(hours: &[(f32, u8)]) -> (usize, usize) {
    let by = |a: &(usize, &(f32, u8)), b: &(usize, &(f32, u8))| a.1.0.total_cmp(&b.1.0);
    (hours.iter().enumerate().max_by(by).unwrap().0 + 1, hours.iter().enumerate().min_by(by).unwrap().0 + 1)
}

#[test]
fn cold_rises_at_night_and_the_ambient_heat_follows_it() {
    let winter = hours(Climate::wintry());
    let (coldest, warmest) = coldest_and_warmest(&winter);
    // The air follows the sun a little late: coldest after midnight, warmest after noon.
    assert!((1..=4).contains(&coldest) && (12..=16).contains(&warmest), "coldest at {coldest}, warmest at {warmest}: {winter:?}");
    let (night, day) = (winter[coldest - 1], winter[warmest - 1]);
    assert!(night.0 > day.0 + 0.2, "colder at night: {winter:?}");
    assert!(winter[23].0 > winter[11].0, "colder at midnight than at noon");
    // In winter still water freezes at night (heat 4 and below) and not in the afternoon.
    assert!(night.1 <= 4 && day.1 >= 5, "{winter:?}");
    // A temperate clear day keeps the default ambient heat, 7 (about 16 °C), all day.
    let temperate = hours(Climate::temperate());
    assert!(temperate.iter().all(|&(cold, heat)| heat == 7 && cold < 0.2), "{temperate:?}");
    assert!(temperate[23].0 > temperate[11].0, "a temperate night is colder too");
}

#[test]
fn readings_set_by_hand_carry_their_cold_and_rain_cools_the_air() {
    let mut w = WeatherSim::new(1);
    w.set(Readings { cold: 0.75, ..Default::default() });
    w.step(60);
    assert_eq!(w.readings().cold, 0.75);
    assert!((w.temperature() - -8.0).abs() < 1e-4, "cold 0.75 is -8 °C");
    assert_eq!(w.ambient_heat(), Some(4));
    // Without a day clock the air is the climate's; rain makes it colder.
    let mut w = WeatherSim::new(1);
    w.set_climate(Climate::temperate());
    w.force(WeatherState::Clear, 1);
    w.hold(true);
    for _ in 0..3600 {
        w.step(60);
    }
    let dry = w.temperature();
    assert!((dry - 16.0).abs() < 0.1, "{dry}");
    w.force(WeatherState::Storm, 1);
    w.hold(true);
    for _ in 0..3600 {
        w.step(60);
    }
    assert!(w.temperature() < dry - 1.5, "{} in a storm", w.temperature());
    w.off();
    assert_eq!((w.readings().cold, w.ambient_heat()), (0.0, None));
}

#[test]
fn rain_turns_to_sleet_and_then_snow_as_it_gets_colder() {
    assert_eq!(snow_share(cold_of(5.0)), 0.0);
    assert_eq!(snow_share(cold_of(0.0)), 1.0);
    assert!((snow_share(cold_of(0.8)) - 0.5).abs() < 0.01, "sleet half way, at 0.8 °C");
}

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 16384, max_streaks: 8192, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 84).then_some((ROCK, Material::Rock)));
    h
}

/// One tick as the engine runs it: the weather's wind to the particles, its look applied,
/// and a frame drawn with one simulation step.
fn tick(h: &mut Headless, r: &Readings, n: u64) {
    (h.renderer.settings.wind, h.renderer.settings.gust) = (r.wind, r.gust);
    h.renderer.apply_weather(&mut h.world, Some(r), n);
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    h.render();
}

/// Runs `ticks` ticks of the readings and returns the drops and the flakes spawned.
fn fall(h: &mut Headless, r: &Readings, from: u64, ticks: u64) -> (u32, u32) {
    let (mut drops, mut flakes) = (0, 0);
    for n in from..from + ticks {
        tick(h, r, n);
        drops += h.renderer.weather_look.spawned();
        flakes += h.renderer.weather_look.flakes_spawned();
    }
    (drops, flakes)
}

#[test]
fn snowflakes_fall_in_place_of_rain_slowly_and_fluttering() {
    let rain = Readings { cover: 1.0, rain: 1.0, ..Default::default() };
    let snow = Readings { cold: 0.7, ..rain };
    let sleet = Readings { cold: (snow_share_at(0.5)), ..rain };
    let mut h = renderer();
    let (drops, flakes) = fall(&mut h, &rain, 0, 60);
    assert!(drops > 100 && flakes == 0, "rain: {drops} drops, {flakes} flakes");
    let mut h = renderer();
    let (drops, flakes) = fall(&mut h, &snow, 0, 60);
    assert!(drops == 0 && flakes > 30, "snow: {drops} drops, {flakes} flakes");
    let mut h = renderer();
    let (drops, flakes) = fall(&mut h, &sleet, 0, 60);
    assert!(drops > 30 && flakes > 10, "sleet: {drops} drops, {flakes} flakes");

    // The flakes are snow's kinds, and in still air fall at their own slow pace.
    let mut h = renderer();
    fall(&mut h, &snow, 0, 120);
    let kinds = h.renderer.weather_look.snow.kinds;
    let before = h.renderer.read_particles();
    assert!(!before.is_empty() && before.iter().all(|p| kinds.contains(&p.kind)), "only flakes");
    let middle: Vec<_> = before.iter().filter(|p| p.kind == kinds[1] && p.vel.y > 0.0).collect();
    let mean = middle.iter().map(|p| p.vel.y).sum::<f32>() / middle.len() as f32;
    assert!((mean - 0.6).abs() < 0.05, "middle flakes fall 0.6 pixels a tick, not {mean}");
    // In still air a drop of rain goes straight down; a flake sways to the sides.
    fall(&mut h, &snow, 120, 40);
    let after = h.renderer.read_particles();
    let swayed = before
        .iter()
        .filter(|p| p.kind == kinds[1] && p.vel.y > 0.0)
        .filter_map(|p| after.iter().find(|q| q.slot == p.slot && q.pos.y > p.pos.y).map(|q| (q.pos.x - p.pos.x).abs()))
        .collect::<Vec<_>>();
    assert!(swayed.len() > 10, "{} flakes followed", swayed.len());
    let moved = swayed.iter().filter(|&&dx| dx > 0.25).count();
    assert!(moved * 4 >= swayed.len() * 3, "most flakes moved sideways in still air: {swayed:?}");
    assert!(swayed.iter().all(|&dx| dx <= 2.0 * 1.0 + 0.01), "by no more than twice their flutter: {swayed:?}");
}

/// The `cold` at which `share` of the rain falls as snow.
fn snow_share_at(share: f32) -> f32 {
    voidlith::sim::weather::SNOW_FROM + share * (voidlith::sim::weather::SNOW_ALL - voidlith::sim::weather::SNOW_FROM)
}

#[derive(Clone)]
struct Pond;

/// A puddle 40 pixels wide and 4 deep in a basin of rock.
fn pond(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 64..) | (..40 | 81.., 58..) => Some((ROCK, Material::Rock)),
        (40..81, 60..64) => Some((WATER, Material::Water)),
        _ => None,
    }
}

impl Pond {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(1 << 16);
        ctx.world.create_terrain(120, 72, Vec2::ZERO, 10).generate_materials(pond);
        Pond
    }
}

impl Game for Pond {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(60.0, 36.0));
    }
}

fn pond_game() -> HeadlessGame<Pond> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (120, 72), guard: 8, max_sprites: 64, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    HeadlessGame::new(&cfg, 4, Pond::init).unwrap()
}

/// The ice in each row of the puddle, top first.
fn ice_rows(h: &HeadlessGame<Pond>) -> [usize; 4] {
    let t = h.engine.world.terrain.as_ref().unwrap();
    std::array::from_fn(|i| (40..81).filter(|&x| t.material_at(x, 60 + i as i32) == Some(Material::Ice)).count())
}

#[test]
fn a_puddle_freezes_from_its_surface_on_a_cold_night_and_the_heat_goes_back_after() {
    let mut h = pond_game();
    // A clear winter's night, held at midnight.
    let w = &mut h.engine.weather;
    w.set_climate(Climate::wintry());
    w.force(WeatherState::Clear, 1);
    w.hold(true);
    w.set_day(0.0, 0);
    let mut first = None;
    for tick in 0..6000 {
        h.step();
        let rows = ice_rows(&h);
        if first.is_none() && rows.iter().sum::<usize>() > 0 {
            first = Some((tick, rows));
        }
        if rows[0] == 41 {
            break;
        }
    }
    let heat = h.engine.world.terrain.as_ref().unwrap().fields.ambient_heat();
    assert_eq!(Some(heat), h.engine.weather.ambient_heat(), "the terrain has the weather's ambient heat");
    assert!(heat <= 4, "cold enough to freeze: {heat}");
    let (tick, rows) = first.expect("the puddle froze");
    assert!(rows[0] > 0 && rows[1..].iter().all(|&n| n == 0), "it froze at its surface first, at tick {tick}: {rows:?}");
    let rows = ice_rows(&h);
    assert_eq!(rows[0], 41, "its surface froze over: {rows:?}");
    assert!(rows[3] < 41, "with water under the ice: {rows:?}");
    std::fs::create_dir_all("target/shots/68a").unwrap();
    h.save_final("target/shots/68a/puddle_frozen.png").unwrap();
    // The weather turned off, the ambient heat is the game's again.
    h.engine.weather.off();
    h.step();
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().fields.ambient_heat(), 7);
}

#[test]
fn the_cold_is_deterministic_and_comes_back_with_a_restore() {
    let run = || {
        let mut h = pond_game();
        h.engine.weather.set_climate(Climate::wintry());
        h.engine.weather.set_day(0.6, 1200);
        h
    };
    let (mut a, mut b) = (run(), run());
    for _ in 0..300 {
        a.step();
        b.step();
    }
    assert_eq!(a.engine.state_hash(), b.engine.state_hash());
    let saved = a.engine.snapshot();
    let (cold, heat, hash) = (a.engine.weather.readings().cold, a.engine.weather.ambient_heat(), a.engine.state_hash());
    for _ in 0..900 {
        a.step();
    }
    assert_ne!(a.engine.weather.readings().cold, cold, "night came on");
    a.engine.restore(&saved).unwrap();
    assert_eq!((a.engine.weather.readings().cold, a.engine.weather.ambient_heat()), (cold, heat));
    assert_eq!(a.engine.state_hash(), hash);
    // And it plays on as it did.
    for _ in 0..900 {
        a.step();
        b.step();
    }
    assert_eq!(a.engine.state_hash(), b.engine.state_hash());
}

#[cfg(feature = "lua")]
#[test]
fn scripts_read_cold_and_temperature() {
    let mut h = pond_game();
    h.engine.hot_reload.enabled = false;
    h.engine.weather.set_climate(Climate::wintry());
    h.engine.scripts
        .load_source(
            "thermometer",
            r#"return { spawn = function(self) self:tag("thermometer") end, update = function(self)
                self.vars.cold = weather.cold
                self.vars.temperature = weather.temperature
            end }"#,
        )
        .unwrap();
    h.engine.ctx().spawn_scripted("thermometer", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(10.0, 10.0)) }).unwrap();
    for _ in 0..10 {
        h.step();
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    h.engine.scripts
        .load_source(
            "judge",
            &format!(
                r#"return {{ spawn = function(self)
                    local t = world.nearest(self.pos, "thermometer")
                    assert(math.abs(t.vars.cold - {}) < 1e-5, "cold " .. tostring(t.vars.cold))
                    assert(math.abs(t.vars.temperature - {}) < 1e-4, "temperature " .. tostring(t.vars.temperature))
                    self.layer = 77
                end }}"#,
                h.engine.sim.weather.readings().cold,
                h.engine.sim.weather.temperature()
            ),
        )
        .unwrap();
    let judge = h.engine.ctx().spawn_scripted("judge", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(11.0, 10.0)) }).unwrap();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(h.engine.actors.get(judge).unwrap().layer, 77);
    assert!(h.engine.weather.readings().cold > 0.6, "a winter's day is cold");
}

/// Snow falling in the showcase's weather exhibit, by day and by night with the hut's lamp
/// lit.
#[test]
fn snow_falls_in_the_showcase_weather_exhibit() {
    let mut h = showcase::headless_at(5).unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    assert!(h.engine.weather.is_on(), "the exhibit turned the weather on");
    // Winter comes to the exhibit, and it snows.
    h.engine.weather.set_climate(Climate::wintry());
    h.engine.weather.force(WeatherState::Rain, 1);
    h.engine.weather.hold(true);
    // A minute passes, in which the air cools from the exhibit's 16 °C.
    h.engine.weather.advance(3600, 60);
    let dir = "target/shots/68a";
    std::fs::create_dir_all(dir).unwrap();
    let (mut drops, mut flakes) = (0, 0);
    for tick in 0..900 {
        h.step();
        drops += h.engine.renderer.weather_look.spawned();
        flakes += h.engine.renderer.weather_look.flakes_spawned();
        if tick == 120 {
            h.save_output(format!("{dir}/showcase_snow_begins.png")).unwrap();
        }
    }
    let r = h.engine.weather.readings();
    assert!(r.cold >= 0.5 && r.rain > 0.5, "snowing: {r:?}");
    assert!(flakes > 1000, "{flakes} flakes");
    assert!(drops < flakes / 20, "little rain once it is cold: {drops} drops, {flakes} flakes");
    h.save_output(format!("{dir}/showcase_snow.png")).unwrap();
    // Night, in a gale: the snow drives across the lamp's light.
    h.engine.input.set_key(Key::N, true);
    h.step();
    h.engine.input.set_key(Key::N, false);
    let mut r = h.engine.weather.readings();
    r.wind = Vec2::new(1.6, 0.0);
    r.gust = 0.8;
    h.engine.weather.set(r);
    for _ in 0..400 {
        h.step();
    }
    h.save_output(format!("{dir}/showcase_snow_night_wind.png")).unwrap();
}
