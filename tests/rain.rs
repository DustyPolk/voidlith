//! Rain and sky (SPEC.md section 15.5): rain in three depths, emitted only
//! where the sky is open and thicker under gusts, far and near drops that never fall below
//! the sky line, and a sky and ambient light that darken with cloud cover.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::weather::{GUST_LENGTH, GUST_SPEED, Readings, wind_at};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 8192, max_streaks: 8192, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn rain(rain: f32, wind: f32, gust: f32) -> Readings {
    Readings { cover: 1.0, rain, wind: Vec2::new(wind, 0.0), gust, ..Default::default() }
}

/// One tick as the engine runs it: the weather's wind to the particles, its look applied,
/// and a frame drawn with one simulation step.
fn tick(h: &mut Headless, r: &Readings, n: u64, camera: Vec2) {
    (h.renderer.settings.wind, h.renderer.settings.gust) = (r.wind, r.gust);
    h.renderer.apply_weather(&mut h.world, Some(r), n);
    h.renderer.sim_steps = 1;
    let mut f = h.renderer.begin_frame();
    f.camera(camera);
    h.render();
}

/// The rain kinds: far, middle, near.
fn depths(h: &Headless) -> [u8; 3] {
    h.renderer.weather_look.rain.kinds
}

/// A hut on the left, roof 8 pixels thick and walls to the floor, and a hill on the right with
/// a sealed cave in it, over a floor of rock, in a world 160 by 90.
fn hut_and_cave(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let rock = Some((ROCK, Material::Rock));
    match (x, y) {
        (_, 80..) => rock,
        (36..84, 40..48) => Some((WOOD, Material::Rock)),
        (36..40 | 80..84, 48..80) => Some((WOOD, Material::Rock)),
        (110..130, 52..76) => None, // the cave
        (100..140, 20..80) => rock,
        _ => None,
    }
}
const HUT: (f32, f32, f32, f32) = (40.0, 48.0, 80.0, 80.0);
const CAVE: (f32, f32, f32, f32) = (110.0, 52.0, 130.0, 76.0);

fn inside(p: Vec2, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> bool {
    p.x >= x0 && p.x < x1 && p.y >= y0 && p.y < y1
}

#[test]
fn rain_falls_outside_and_not_under_the_roof_or_in_the_cave_in_all_three_depths() {
    let mut h = renderer(160, 90);
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(hut_and_cave);
    let r = rain(1.0, 1.0, 0.5);
    let kinds = depths(&h);
    let mut seen = [0usize; 3];
    for n in 0..240 {
        tick(&mut h, &r, n, Vec2::new(80.0, 45.0));
        if n >= 60 && n % 10 == 0 {
            // Rain only: the wind also lifts debris, which is not rain.
            for p in h.renderer.read_particles().into_iter().filter(|p| p.kind != h.renderer.weather_look.debris_kind) {
                let d = kinds.iter().position(|&k| k == p.kind).expect("only rain");
                assert!(!inside(p.pos, HUT), "a drop of depth {d} under the roof at {}", p.pos);
                assert!(!inside(p.pos, CAVE), "a drop of depth {d} in the cave at {}", p.pos);
                seen[d] += 1;
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 20), "rain outside at every depth: {seen:?}");
    std::fs::create_dir_all("target/shots/39").unwrap();
    h.save_final("target/shots/39/rain_hut_and_cave.png").unwrap();
}

#[test]
fn far_and_near_drops_never_fall_below_the_sky_line_of_their_column_in_strong_gusts() {
    let mut h = renderer(160, 90);
    // Roofs at many heights, so that a drop that drifts with a gust can reach a lower sky.
    h.world.create_terrain(200, 90, Vec2::new(-20.0, 0.0), 10).generate_materials(|x, y| {
        let roof = 20 + ((x / 12) * 37 % 50);
        (y >= 84 || ((x / 12) % 2 == 0 && y >= roof && y < roof + 6)).then_some((ROCK, Material::Rock))
    });
    let r = rain(1.0, 2.5, 1.0);
    let [far, _, near] = depths(&h);
    let mut checked = 0;
    for n in 0..300 {
        tick(&mut h, &r, n, Vec2::new(80.0, 45.0));
        for p in h.renderer.read_particles().into_iter().filter(|p| p.kind == far || p.kind == near) {
            let sky = h.world.sky_y(p.pos.x);
            assert!(p.pos.y < sky, "tick {n}: a drop at {} below the sky line {sky} of its column", p.pos);
            checked += 1;
        }
    }
    assert!(checked > 1000, "{checked} drops checked");
}

#[test]
fn with_the_camera_in_the_cave_no_rain_is_spawned() {
    let mut h = renderer(160, 90);
    // A wide roof of rock over everything the wind could bring rain from, and a cave under it.
    h.world.create_terrain(600, 300, Vec2::new(-220.0, 0.0), 10).generate_materials(|_, y| (y < 40 || y >= 280).then_some((ROCK, Material::Rock)));
    let r = rain(1.0, 1.0, 0.5);
    let camera = Vec2::new(80.0, 200.0);
    // The first frame sets where the view is.
    tick(&mut h, &rain(0.0, 1.0, 0.5), 0, camera);
    for n in 1..120 {
        tick(&mut h, &r, n, camera);
        assert_eq!(h.renderer.weather_look.spawned(), 0, "tick {n}");
    }
    assert!(h.renderer.read_particles().is_empty());
    // Out in the open above the roof, it rains.
    tick(&mut h, &r, 200, Vec2::new(80.0, -100.0));
    tick(&mut h, &r, 201, Vec2::new(80.0, -100.0));
    assert!(h.renderer.weather_look.spawned() > 10);
}

#[test]
fn rain_is_denser_under_a_gust_crest_than_between_crests() {
    let mut h = renderer(320, 180);
    let r = rain(1.0, 1.0, 1.0);
    h.renderer.weather_look.rain.density = 60.0;
    (h.renderer.settings.wind, h.renderer.settings.gust) = (r.wind, r.gust);
    // Many emissions at one tick, so that the gusts stand still, then drawn without moving.
    for _ in 0..40 {
        h.renderer.apply_weather(&mut h.world, Some(&r), 0);
    }
    h.renderer.sim_steps = 0;
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(160.0, 90.0));
    h.render();
    let xs: Vec<f32> = h.renderer.read_particles().iter().map(|p| p.pos.x).collect();
    assert!(xs.len() > 2000, "{} drops", xs.len());
    let crest = |x: f32| wind_at(x, 0.0, r.wind, r.gust, GUST_LENGTH, GUST_SPEED).x > r.wind.x;
    let (lo, hi) = (xs.iter().cloned().fold(f32::INFINITY, f32::min), xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
    let columns_crest = (lo as i32..hi as i32).filter(|&x| crest(x as f32 + 0.5)).count() as f32;
    let columns_trough = (hi - lo) - columns_crest;
    let under = xs.iter().filter(|&&x| crest(x)).count() as f32 / columns_crest;
    let between = xs.iter().filter(|&&x| !crest(x)).count() as f32 / columns_trough;
    assert!(under > between * 1.5, "{under:.2} drops a column under crests, {between:.2} between");
}

#[test]
fn at_night_rain_shows_in_a_lamps_light_and_hardly_outside_it() {
    let mut h = renderer(160, 90);
    let s = &mut h.renderer.settings;
    s.lighting = true;
    s.ambient = Color::linear(0.01, 0.01, 0.015);
    s.sky_top = Color::BLACK;
    s.sky_bottom = Color::BLACK;
    h.world.create_terrain(160, 90, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 82).then_some((ROCK, Material::Rock)));
    let r = Readings { cover: 0.0, ..rain(1.0, 0.4, 0.3) };
    let lamp = Vec2::new(60.0, 50.0);
    for n in 0..120 {
        (h.renderer.settings.wind, h.renderer.settings.gust) = (r.wind, r.gust);
        h.renderer.apply_weather(&mut h.world, Some(&r), n);
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(80.0, 45.0));
        f.light(Light::point(lamp, 34.0).color(Color::hex(0xffd9a0)).intensity(1.6));
        h.render();
    }
    std::fs::create_dir_all("target/shots/39").unwrap();
    h.save_final("target/shots/39/night_lamp.png").unwrap();
    let (w, hgt, px) = h.renderer.read_final();
    // Bright pixels above the floor, inside the lamp's reach and well outside it.
    let (mut lit_in, mut area_in, mut lit_out, mut area_out) = (0.0, 0.0, 0.0, 0.0);
    for y in 0..80 {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let bright = px[i] as u32 + px[i + 1] as u32 + px[i + 2] as u32 > 150;
            let d = (Vec2::new(x as f32, y as f32) - lamp).length();
            if d < 20.0 {
                (lit_in, area_in) = (lit_in + bright as u32 as f32, area_in + 1.0);
            } else if d > 45.0 {
                (lit_out, area_out) = (lit_out + bright as u32 as f32, area_out + 1.0);
            }
        }
    }
    let (inner, outer) = (lit_in / area_in, lit_out / area_out);
    assert!(hgt == 90 && inner > 0.02, "rain shows in the light: {inner:.3} of its pixels");
    assert!(outer < inner / 10.0, "and hardly outside it: {outer:.4} against {inner:.3}");
}

/// The three colours the weather tints.
struct Sky {
    ambient: Color,
    sky_top: Color,
    sky_bottom: Color,
}

#[derive(Clone)]
struct Still;

impl Still {
    fn init(_: &mut Ctx) -> Self {
        Still
    }
}

impl Game for Still {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_ambient_light_and_the_sky_follow_cover() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Still::init).unwrap();
    let base = Color::linear(0.6, 0.5, 0.4);
    let s = &mut h.engine.renderer.settings;
    (s.ambient, s.sky_top, s.sky_bottom) = (base, Color::linear(0.3, 0.5, 0.9), Color::linear(0.7, 0.8, 0.9));
    let tint = h.engine.renderer.weather_look.cover_tint;
    let times = |c: Color, t: Color| Color::linear(c.r * t.r, c.g * t.g, c.b * t.b);
    let close = |a: Color, b: Color| (a.r - b.r).abs() < 1e-5 && (a.g - b.g).abs() < 1e-5 && (a.b - b.b).abs() < 1e-5;
    let at = |h: &mut HeadlessGame<Still>, cover: f32| {
        h.engine.weather.set(Readings { cover, ..Default::default() });
        h.step();
        let [ambient, sky_top, sky_bottom] = h.engine.renderer.effective_sky();
        Sky { ambient, sky_top, sky_bottom }
    };
    // Clear: as the game set it.
    let s = at(&mut h, 0.0);
    assert!(close(s.ambient, base) && close(s.sky_top, Color::linear(0.3, 0.5, 0.9)));
    assert_eq!(h.engine.renderer.settings.ambient, base, "Settings stays untinted");
    // Overcast: darkened by the tint, the sky with it, while Settings stays untinted.
    let s = at(&mut h, 1.0);
    assert!(close(s.ambient, times(base, tint)), "{:?}", s.ambient);
    assert!(close(s.sky_bottom, times(Color::linear(0.7, 0.8, 0.9), tint)));
    assert_eq!(h.engine.renderer.settings.ambient, base, "Settings::ambient is not mutated by cover");
    assert_eq!(h.engine.renderer.settings.sky_bottom, Color::linear(0.7, 0.8, 0.9), "Settings::sky_bottom is not mutated by cover");
    // Half: half way.
    let s = at(&mut h, 0.5);
    assert!(close(s.ambient, times(base, Color::WHITE.lerp(tint, 0.5))));
    // The game sets a new ambient light, for night: the weather tints that from then on.
    let night = Color::linear(0.1, 0.1, 0.2);
    h.engine.renderer.settings.ambient = night;
    let s = at(&mut h, 1.0);
    assert!(close(s.ambient, times(night, tint)), "{:?}", s.ambient);
    assert_eq!(h.engine.renderer.settings.ambient, night);
    // The weather off: effective_sky returns the game's unmodified colours.
    h.engine.weather.off();
    h.step();
    let [ambient, sky_top, _] = h.engine.renderer.effective_sky();
    assert!(close(ambient, night) && close(sky_top, Color::linear(0.3, 0.5, 0.9)));
    assert_eq!(h.engine.renderer.settings.ambient, night);
}
