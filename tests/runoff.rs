//! Run-off, steam and debris (SPEC.md section 15.5).

use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::sim::fx::FxPool;
use voidlith::sim::weather::{Readings, STEAM_HEAT, WeatherSim};
use voidlith::world::weather_look::{BREEZE, MAX_EFFECTS};

const ROCK: [u8; 4] = [100, 92, 84, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 4096, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// One tick as the engine runs it: probes, the look, then a frame drawn with `steps`
/// particle steps (0 to see where things were spawned).
fn tick(h: &mut Headless, weather: &mut WeatherSim, r: &Readings, n: u64, steps: u32) {
    (h.renderer.settings.wind, h.renderer.settings.gust) = (r.wind, r.gust);
    weather.set(*r);
    let view_w = h.renderer.virtual_size().x;
    weather.rain_probes(&mut h.world, r, Vec2::new(80.0, 45.0), view_w, n);
    h.renderer.present_weather(&mut h.world, weather, n, &mut FxPool::new());
    h.renderer.sim_steps = steps;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    h.render();
}

/// A floor at row 80 and a slab of roof from x 50 to 110, rows 40 to 46: two eaves.
fn roofed(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    ((y >= 80) || ((50..110).contains(&x) && (40..46).contains(&y))).then_some((ROCK, Material::Rock))
}

fn drips_over(wetness: f32, rain: f32) -> u32 {
    let mut h = renderer(160, 90);
    let mut weather = WeatherSim::new(1);
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(roofed);
    let r = Readings { cover: 1.0, rain, wetness, ..Default::default() };
    // Only drips: no wind for debris, and rain drops are not effects.
    (0..120).map(|n| {
        tick(&mut h, &mut weather, &r, n, 1);
        h.renderer.effects_spawned()
    }).sum()
}

#[test]
fn an_eave_drips_while_wet_even_after_the_rain_has_stopped_and_not_when_dry() {
    let downpour = drips_over(1.0, 1.0);
    let after = drips_over(0.4, 0.0);
    let dry = drips_over(0.0, 0.0);
    assert!(after > 10, "the eaves still drip after the rain: {after} drips");
    assert!(downpour > after, "a steady stream in a downpour: {downpour} against {after}");
    assert_eq!(dry, 0, "and not when dry");
}

#[test]
fn drips_fall_from_the_eaves() {
    let mut h = renderer(160, 90);
    let mut weather = WeatherSim::new(1);
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(roofed);
    let r = Readings { cover: 1.0, wetness: 1.0, ..Default::default() };
    for n in 0..40 {
        tick(&mut h, &mut weather, &r, n, 0);
    }
    let kind = h.renderer.weather_look.drip_kind;
    let drips: Vec<Vec2> = h.renderer.read_particles().iter().filter(|p| p.kind == kind).map(|p| p.pos).collect();
    assert!(!drips.is_empty());
    for p in &drips {
        assert!((p.x - 49.5).abs() < 0.01 || (p.x - 110.5).abs() < 0.01, "beside an edge of the roof: {p}");
        assert!((p.y - 40.5).abs() < 0.01, "at the roof's top: {p}");
    }
}

/// How many pixels of steam the terrain holds after rain falls on a floor heated to `heat`.
fn steam_after_rain(heat: u8) -> usize {
    let mut h = renderer(160, 90);
    let mut weather = WeatherSim::new(1);
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 80).then_some((ROCK, Material::Rock)));
    let r = Readings { cover: 1.0, rain: 1.0, ..Default::default() };
    let view_w = h.renderer.virtual_size().x;
    for n in 0..30 {
        if heat > 0 {
            let t = h.world.terrain.as_mut().unwrap();
            for x in (0..160).step_by(4) {
                t.heat_circle(Vec2::new(x as f32 + 0.5, 81.0), 3.0, heat);
            }
        }
        weather.rain_probes(&mut h.world, &r, Vec2::new(80.0, 45.0), view_w, n);
        h.renderer.simulate_materials_with_effects(&mut h.world, n, &Bubbles::EMPTY);
    }
    let t = h.world.terrain.as_ref().unwrap();
    (0..90).flat_map(|y| (0..160).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Steam)).count()
}

#[test]
fn rain_on_hot_terrain_makes_steam_and_on_plain_rock_does_not() {
    let hot = steam_after_rain(120);
    let plain = steam_after_rain(0);
    assert!(hot > 20, "rain on hot rock rises as steam: {hot} pixels");
    assert_eq!(plain, 0, "rain on plain rock makes none");
    // Rock warm but not hot enough to boil water makes none either.
    assert_eq!(steam_after_rain(STEAM_HEAT - 4), 0);
}

#[test]
fn debris_lifts_only_from_exposed_ground_and_only_above_a_breeze() {
    let mut h = renderer(160, 90);
    let mut weather = WeatherSim::new(1);
    // A long roof over the right half: the ground under it is sheltered.
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|x, y| ((y >= 80) || (x >= 80 && (30..34).contains(&y))).then_some((ROCK, Material::Rock)));
    let kind = h.renderer.weather_look.debris_kind;
    let windy = Readings { cover: 0.5, wind: Vec2::new(1.4, 0.0), gust: 0.8, ..Default::default() };
    let mut spawned = 0;
    for n in 0..300 {
        tick(&mut h, &mut weather, &windy, n, 0);
        spawned += h.renderer.effects_spawned();
    }
    let debris: Vec<Vec2> = h.renderer.read_particles().iter().filter(|p| p.kind == kind).map(|p| p.pos).collect();
    assert!(debris.len() > 20 && debris.len() as u32 == spawned, "{} pieces, {spawned} spawned", debris.len());
    for p in &debris {
        let sky = h.world.sky_y(p.x);
        assert!(p.y < sky && p.y > sky - 3.0, "lifted from open ground at {p}, the sky ends at {sky}");
        assert!(p.x < 80.0 || p.y < 30.0, "never under the roof: {p}");
    }
    // At a breeze or less, none.
    let mut calm = renderer(160, 90);
    let mut calm_weather = WeatherSim::new(1);
    calm.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 80).then_some((ROCK, Material::Rock)));
    let breeze = Readings { wind: Vec2::new(BREEZE, 0.0), gust: 0.8, ..Default::default() };
    for n in 0..300 {
        tick(&mut calm, &mut calm_weather, &breeze, n, 0);
        assert_eq!(calm.renderer.effects_spawned(), 0);
    }
}

#[test]
fn spawns_never_exceed_32_in_a_tick() {
    let mut h = renderer(320, 180);
    let mut weather = WeatherSim::new(1);
    // A comb of roofs, each with two eaves, over a hot floor, in a storm.
    h.world.create_terrain(320, 180, Vec2::new(-80.0, 0.0), 10).generate_materials(|x, y| ((y >= 170) || (x % 8 < 4 && (100..104).contains(&y))).then_some((ROCK, Material::Rock)));
    let storm = Readings { cover: 1.0, rain: 1.0, wetness: 1.0, wind: Vec2::new(2.5, 0.0), gust: 1.0, ..Default::default() };
    weather.set(storm);
    let view_w = h.renderer.virtual_size().x;
    let mut most = 0;
    std::fs::create_dir_all("target/shots/43").unwrap();
    for n in 0..120 {
        let t = h.world.terrain.as_mut().unwrap();
        for x in (0..320).step_by(4) {
            t.heat_circle(Vec2::new(x as f32 - 79.5, 171.0), 3.0, 150);
        }
        (h.renderer.settings.wind, h.renderer.settings.gust) = (storm.wind, storm.gust);
        weather.rain_probes(&mut h.world, &storm, Vec2::new(80.0, 90.0), view_w, n);
        h.renderer.simulate_materials_with_effects(&mut h.world, n, &Bubbles::EMPTY);
        h.renderer.present_weather(&mut h.world, &weather, n, &mut FxPool::new());
        let spawned = h.renderer.effects_spawned();
        assert!(spawned <= MAX_EFFECTS, "tick {n}: {spawned} spawns");
        most = most.max(spawned);
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 90.0));
        h.render();
        if n == 119 {
            let (w, hgt, px) = h.renderer.read_final();
            save_png("target/shots/43/storm_effects.png", w, hgt, &px).unwrap();
        }
    }
    assert_eq!(most, MAX_EFFECTS, "the budget is reached");
    // At detail 0.5, half.
    h.renderer.weather_look.rain.detail = 0.5;
    weather.rain_probes(&mut h.world, &storm, Vec2::new(80.0, 90.0), view_w, 200);
    h.renderer.present_weather(&mut h.world, &weather, 200, &mut FxPool::new());
    assert!(h.renderer.effects_spawned() <= MAX_EFFECTS / 2);
}

#[test]
fn run_off_steam_and_debris_in_pictures() {
    let mut h = renderer(160, 90);
    let mut weather = WeatherSim::new(1);
    let r = &mut h.renderer;
    r.settings.sky_top = Color::hex(0x1a2030);
    r.settings.sky_bottom = Color::hex(0x3a4560);
    // A hut whose roof drips on the left, hot rock in the middle, open ground on the right.
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 80..) => Some(if (70..95).contains(&x) && y < 83 { ([200, 90, 40, 255], Material::Rock) } else { (ROCK, Material::Rock) }),
        (10..50, 50..55) => Some(([120, 84, 50, 255], Material::Rock)),
        (14..18 | 42..46, 55..80) => Some(([120, 84, 50, 255], Material::Rock)),
        _ => None,
    });
    let after_rain = Readings { cover: 0.8, rain: 0.15, wetness: 0.8, wind: Vec2::new(1.0, 0.0), gust: 0.9, ..Default::default() };
    std::fs::create_dir_all("target/shots/43").unwrap();
    for n in 0..150 {
        let t = h.world.terrain.as_mut().unwrap();
        for x in (70..95).step_by(3) {
            t.heat_circle(Vec2::new(x as f32 + 0.5, 81.0), 2.0, 150);
        }
        tick(&mut h, &mut weather, &after_rain, n, 1);
        h.renderer.simulate_materials_with_effects(&mut h.world, n, &Bubbles::EMPTY);
    }
    h.save_final("target/shots/43/effects.png").unwrap();
}
