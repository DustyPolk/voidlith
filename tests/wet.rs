//! Rain probes and wet ground (SPEC.md section 15.5).

mod common;

use common::assert_golden;
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use voidlith::sim::weather::{Climate, MAX_PROBES, Readings, WeatherSim, WeatherState};

const ROCK: [u8; 4] = [120, 110, 100, 255];
const WOOD: [u8; 4] = [150, 110, 70, 255];

#[test]
fn wetness_rises_in_rain_and_falls_after_it() {
    let mut w = WeatherSim::new(1);
    w.set_climate(Climate::temperate());
    w.force(WeatherState::Rain, 60);
    w.hold(true);
    let start = w.readings().wetness;
    for _ in 0..60 * 30 {
        w.step(60);
    }
    let wet = w.readings().wetness;
    assert!(wet > start + 0.5, "wetter in rain: {start} to {wet}");
    w.force(WeatherState::Clear, 60);
    for _ in 0..60 * 60 {
        w.step(60);
    }
    let dry = w.readings().wetness;
    assert!(dry < wet - 0.5, "drier after it: {wet} to {dry}");
}

/// A world 160 by 90: a floor, a hut with a roof 6 thick and walls, and a ledge.
fn hut(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 80..) => Some((ROCK, Material::Rock)),
        (60..110, 50..56) => Some((WOOD, Material::Rock)),
        (60..64 | 106..110, 56..80) => Some((WOOD, Material::Rock)),
        _ => None,
    }
}
/// Inside the hut, under its roof.
const UNDER: (f32, f32, f32, f32) = (64.0, 56.0, 106.0, 81.0);

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(hut);
    h
}

#[test]
fn no_probe_hits_under_a_roof_when_the_wind_is_still() {
    let mut h = renderer();
    let mut weather = WeatherSim::new(1);
    let r = Readings { cover: 1.0, rain: 1.0, wetness: 0.5, ..Default::default() };
    let view_w = h.renderer.virtual_size().x;
    let mut hits = 0;
    for tick in 0..300 {
        weather.rain_probes(&mut h.world, &r, Vec2::new(80.0, 45.0), view_w, tick);
        for hit in weather.rain_hits() {
            let p = hit.pos;
            assert!(!(p.x >= UNDER.0 && p.x < UNDER.2 && p.y >= UNDER.1 && p.y < UNDER.3), "tick {tick}: a probe under the roof at {p}");
            let sky = h.world.sky_y(p.x);
            assert!(p.y >= sky && p.y < sky + 2.0, "tick {tick}: {p} is not on the sky line, {sky}");
            hits += 1;
        }
        assert!(weather.rain_hits().len() <= MAX_PROBES);
    }
    // 32 a tick, at columns across three screens, a third of which hold ground.
    assert!(hits > 2000, "{hits} hits");
    // No rain, no probes.
    weather.rain_probes(&mut h.world, &Readings::default(), Vec2::new(80.0, 45.0), view_w, 300);
    assert!(weather.rain_hits().is_empty());
}

#[test]
fn a_probe_into_a_pool_hits_water() {
    let cfg = GfxConfig { virtual_size: (32, 18), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    let mut h = Headless::new(cfg, 1).unwrap();
    // Three screens of 32 round the focus, all a pool on a floor.
    h.world.create_terrain(160, 40, Vec2::new(-80.0, 0.0), 10).generate_materials(|_, y| match y {
        36.. => Some((ROCK, Material::Rock)),
        28..36 => Some(([40, 110, 220, 255], Material::Water)),
        _ => None,
    });
    let mut weather = WeatherSim::new(1);
    let view_w = h.renderer.virtual_size().x;
    weather.rain_probes(&mut h.world, &Readings { rain: 1.0, ..Default::default() }, Vec2::ZERO, view_w, 1);
    let hits = weather.rain_hits();
    assert_eq!(hits.len(), MAX_PROBES);
    assert!(hits.iter().all(|h| h.water && h.pos.y >= 28.0 && h.pos.y < 30.0), "{hits:?}");
}

/// The scene with wet ground at `wetness`, without the mirror, lit flatly, and a figure standing on the floor with
/// its feet sunk 3 pixels into the wet skin.
fn wet_scene(wetness: f32) -> (u32, u32, Vec<u8>) {
    let mut h = renderer();
    let r = &mut h.renderer;
    r.settings.sky_top = Color::hex(0x2d3350);
    r.settings.sky_bottom = Color::hex(0x6d7a99);
    let figure = r.sprite_from_rows(&["FFF"; 10], &[('F', 0xe0c080)], (1, 10));
    // Below `detail` 0.5 there is no mirror (tests/wet_mirror.rs): the darkening alone.
    r.weather_look.rain.detail = 0.4;
    r.apply_weather(&mut h.world, Some(&Readings { cover: 0.0, wetness, ..Default::default() }), 0);
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(80.0, 45.0));
    f.sprite(figure, Vec2::new(30.0, 83.0)).layer(20);
    h.render();
    h.renderer.read_final()
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

#[test]
fn golden_open_ground_is_darkened_and_ground_under_a_roof_is_not() {
    let dry = wet_scene(0.0);
    let wet = wet_scene(1.0);
    std::fs::create_dir_all("target/shots/42a").unwrap();
    save_png("target/shots/42a/wet_ground.png", wet.0, wet.1, &wet.2).unwrap();
    save_png("target/shots/42a/dry_ground.png", dry.0, dry.1, &dry.2).unwrap();
    // The floor in the open (x 20, 1 below its top) and under the roof (x 80); the roof's top.
    let (open, under, roof) = ((20, 81), (80, 81), (80, 51));
    assert_eq!(px(&dry, open.0, open.1), px(&dry, under.0, under.1), "dry, the floor is one colour");
    assert!(px(&wet, open.0, open.1)[0] < px(&dry, open.0, open.1)[0], "open floor darkened");
    assert_eq!(px(&wet, under.0, under.1), px(&dry, under.0, under.1), "floor under the roof not");
    assert!(px(&wet, roof.0, roof.1)[0] < px(&dry, roof.0, roof.1)[0], "the roof's top darkened");
    // Only the skin: 4 pixels deep, so the floor at 6 below its top is as dry.
    assert_eq!(px(&wet, open.0, 86), px(&dry, open.0, 86));
    assert_golden("tests/golden/wet_ground.png", wet.0, wet.1, &wet.2);
}

#[test]
fn an_actor_standing_on_wet_ground_is_not_darkened() {
    let (dry, wet) = (wet_scene(0.0), wet_scene(1.0));
    // The figure's feet, sunk into the wet skin at x 29 to 31, rows 80 to 82.
    for y in 80..83 {
        for x in 29..32 {
            assert_eq!(px(&wet, x, y), px(&dry, x, y), "the figure at {x},{y}");
        }
    }
    // And the floor beside it is darkened.
    assert!(px(&wet, 34, 81)[0] < px(&dry, 34, 81)[0]);
}

#[test]
fn the_darkening_does_not_run_at_wetness_0() {
    // Weather on with no wetness draws exactly what no weather does.
    let none = {
        let mut h = renderer();
        let figure = h.renderer.sprite_from_rows(&["FFF"; 10], &[('F', 0xe0c080)], (1, 10));
        h.renderer.settings.sky_top = Color::hex(0x2d3350);
        h.renderer.settings.sky_bottom = Color::hex(0x6d7a99);
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        f.sprite(figure, Vec2::new(30.0, 83.0)).layer(20);
        h.render();
        h.renderer.read_final()
    };
    assert_eq!(wet_scene(0.0).2, none.2);
    assert_ne!(wet_scene(0.5).2, none.2);
}
