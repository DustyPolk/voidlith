//! Rain on the world (SPEC.md section 15.5): rain adds water within a
//! budget, the water it added evaporates in clear weather, it wets grass so that grass
//! catches late, it puts out exposed fire, and all of it rewinds.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::weather::{Climate, Readings, WeatherState};

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

const ROCK: [u8; 4] = [100, 92, 84, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];

/// A game seen at 160 by 90, its weather's focus the middle of the view, with a terrain
/// made by `world`.
fn game(world: impl FnMut(u32, u32) -> Option<([u8; 4], Material)>) -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(world);
    h.engine.weather.set_focus(Vec2::new(80.0, 45.0));
    h
}

fn count(h: &HeadlessGame<Empty>, m: Material) -> usize {
    let t = h.engine.world.terrain.as_ref().unwrap();
    (0..90).flat_map(|y| (0..160).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

const DOWNPOUR: Readings = Readings { cover: 1.0, rain: 1.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 1.0, cold: 0.0 };
const CLEAR: Readings = Readings { cover: 0.0, rain: 0.0, wind: Vec2::ZERO, gust: 0.0, storm: 0.0, wetness: 0.0, cold: 0.0 };

/// A hollow of rock: walls at both ends, a floor at row 80.
fn hollow(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    (y >= 80 || (y >= 30 && !(8..152).contains(&x))).then_some((ROCK, Material::Rock))
}

#[test]
fn rain_fills_a_hollow_up_to_its_budget_and_clear_weather_dries_it() {
    let mut h = game(hollow);
    h.engine.weather.rainfall.max_rain_cells = 400;
    h.engine.weather.set(DOWNPOUR);
    let mut full_at = None;
    for t in 0..900 {
        h.step();
        if full_at.is_none() && h.engine.weather.rain_water() == 400 {
            full_at = Some(t);
        }
    }
    let full_at = full_at.expect("the budget is reached");
    std::fs::create_dir_all("target/shots/47").unwrap();
    h.save_final("target/shots/47/hollow_filled.png").unwrap();
    // It stops at the budget: every pixel the rain added is still there, in the hollow.
    let water = count(&h, Material::Water);
    assert_eq!(h.engine.weather.rain_water(), 400);
    assert_eq!(water, 400, "filled at tick {full_at}, then no more");
    let t = h.engine.world.terrain.as_ref().unwrap();
    assert!((0..80).all(|y| (0..8).chain(152..160).all(|x| t.material_at(x, y) != Some(Material::Water))), "all of it in the hollow");
    // Its surface is level: the water lies in the bottom rows.
    assert!((0..74).all(|y| (8..152).all(|x| t.material_at(x, y) != Some(Material::Water))));

    // In clear weather it evaporates, and the count with it.
    h.engine.weather.set(CLEAR);
    let mut dried = Vec::new();
    for t in 0..1200 {
        h.step();
        if t % 300 == 299 {
            dried.push((count(&h, Material::Water), h.engine.weather.rain_water()));
        }
    }
    assert!(dried.windows(2).all(|w| w[1].0 <= w[0].0), "{dried:?}");
    let last = *dried.last().unwrap();
    assert!(dried[0].0 < 400 && last.0 < 5, "evaporated: {dried:?}");
    // The count follows the water down: here nothing else took any.
    assert!(dried.iter().all(|&(water, count)| water == count as usize), "{dried:?}");
}

#[test]
fn clouds_without_rain_dry_it_more_slowly() {
    let left_after = |sky: Readings| {
        let mut h = game(hollow);
        h.engine.weather.rainfall.max_rain_cells = 400;
        h.engine.weather.set(DOWNPOUR);
        while h.engine.weather.rain_water() < 400 {
            h.step();
        }
        h.engine.weather.set(sky);
        for _ in 0..300 {
            h.step();
        }
        count(&h, Material::Water)
    };
    let clear = left_after(CLEAR);
    let cloudy = left_after(Readings { cover: 0.7, ..CLEAR });
    assert!(clear < cloudy, "clear {clear}, cloudy {cloudy}");
}

/// Grass two pixels deep on a floor, one strip in the open (x 10 to 70) and one under a
/// roof (x 90 to 150) that reaches the right edge. A ridge under the roof's left end keeps
/// the rain's water, from the open and off the roof, from running in to it.
fn fields(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let grass = (78..80).contains(&y) && ((10..70).contains(&x) || (90..150).contains(&x));
    if grass {
        Some((GRASS, Material::Grass))
    } else {
        let roof = x >= 76 && (50..54).contains(&y);
        let ridge = (84..86).contains(&x) && y >= 60;
        (y >= 80 || roof || ridge).then_some((ROCK, Material::Rock))
    }
}

/// How much of each strip has burned (no longer grass) `ticks` after its left end is lit,
/// following `before` ticks of `sky`.
fn burned_after(sky: Readings, before: u32, ticks: u32) -> (usize, usize) {
    let mut h = game(fields);
    h.engine.weather.set(sky);
    for _ in 0..before {
        h.step();
    }
    h.engine.weather.set(CLEAR);
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.ignite_circle(Vec2::new(11.0, 79.0), 1.5);
    t.ignite_circle(Vec2::new(91.0, 79.0), 1.5);
    for _ in 0..ticks {
        h.step();
    }
    let t = h.engine.world.terrain.as_ref().unwrap();
    let burned = |x0: i32| (x0..x0 + 60).flat_map(|x| (78..80).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) != Some(Material::Grass)).count();
    (burned(10), burned(90))
}

#[test]
fn soaked_grass_catches_later_and_sheltered_grass_as_before() {
    let dry = burned_after(CLEAR, 600, 240);
    let soaked = burned_after(DOWNPOUR, 600, 240);
    assert!(dry.0 > 60, "dry grass burns along: {dry:?}");
    assert!(soaked.0 * 2 < dry.0, "soaked grass catches late: {soaked:?} against {dry:?}");
    assert_eq!(soaked.1, dry.1, "under the roof, as before: {soaked:?} against {dry:?}");
}

#[test]
fn exposed_fire_dies_in_rain_and_sheltered_fire_does_not() {
    let mut h = game(fields);
    h.engine.weather.set(DOWNPOUR);
    h.step();
    let t = h.engine.world.terrain.as_mut().unwrap();
    t.ignite_circle(Vec2::new(11.0, 79.0), 1.5);
    t.ignite_circle(Vec2::new(91.0, 79.0), 1.5);
    let burning = |h: &HeadlessGame<Empty>, x0: i32| {
        let t = h.engine.world.terrain.as_ref().unwrap();
        (x0..x0 + 60).flat_map(|x| (76..80).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Fire)).count()
    };
    let mut out_at = None;
    for t in 0..600 {
        h.step();
        if out_at.is_none() && burning(&h, 10) == 0 {
            out_at = Some(t);
        }
    }
    let out_at = out_at.expect("the fire in the open goes out in the rain");
    std::fs::create_dir_all("target/shots/47").unwrap();
    h.save_final("target/shots/47/fire_in_rain.png").unwrap();
    let t = h.engine.world.terrain.as_ref().unwrap();
    let left = |x0: i32| (x0..x0 + 60).flat_map(|x| (78..80).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Grass)).count();
    assert!(left(10) > 60, "most of the open grass is left: {} pixels, out at tick {out_at}", left(10));
    assert!(left(90) <= 4, "the sheltered grass burned through: {} pixels left", left(90));
}

#[test]
fn a_rewind_across_a_storm_that_added_water_replays_to_the_same_state() {
    let mut h = game(|x, y| fields(x, y).or_else(|| hollow(x, y)));
    h.engine.world.keep_edits(1 << 20);
    h.engine.weather.set_climate(Climate::stormy());
    h.engine.weather.force(WeatherState::Storm, 1);
    h.engine.weather.hold(true);
    for _ in 0..120 {
        h.step();
    }
    let saved = h.engine.snapshot();
    let water_before = h.engine.weather.rain_water();
    let mut hashes = Vec::new();
    for _ in 0..240 {
        h.step();
        hashes.push(h.engine.state_hash());
    }
    assert!(h.engine.weather.rain_water() > water_before + 20, "the storm added water: {water_before} to {}", h.engine.weather.rain_water());
    assert_eq!(h.engine.restore(&saved), Ok(()));
    assert_eq!(h.engine.weather.rain_water(), water_before);
    for (i, &want) in hashes.iter().enumerate() {
        h.step();
        assert_eq!(h.engine.state_hash(), want, "tick {} after the rewind", i + 1);
    }
}

