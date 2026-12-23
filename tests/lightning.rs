//! Ground strikes (SPEC.md section 15.5): where lightning lands, and what
//! it does to the terrain.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::sim::weather::{Readings, WeatherEvent, WeatherSim};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w.min(320), h.min(180)), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// A world 640 wide: hills, a stone tower, a hut with an overhanging roof, a sealed
/// cave in a mound, and a pool. `HUT` and `CAVE` are the boxes no strike may reach.
fn world(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let ground = 160 + ((x as f32 * 0.05).sin() * 8.0) as u32;
    match (x, y) {
        (300..304, 60..) => Some((ROCK, Material::Rock)), // the tower
        // The hut: painted as wood but made of rock, so that strikes cannot burn it away.
        (100..160, 100..106) => Some((WOOD, Material::Rock)), // the roof, overhanging
        (110..114 | 146..150, 106..) if y < ground => Some((WOOD, Material::Rock)),
        (420..520, 120..) if y < ground => {
            if (440..500).contains(&x) && (135..ground - 4).contains(&y) { None } else { Some((ROCK, Material::Rock)) }
        }
        (560..600, _) if y >= ground - 6 && y < ground => Some((WATER, Material::Water)),
        _ => (y >= ground).then_some((ROCK, Material::Rock)),
    }
}
const HUT: (f32, f32, f32, f32) = (100.0, 106.0, 160.0, 180.0);
const CAVE: (f32, f32, f32, f32) = (440.0, 135.0, 500.0, 170.0);

fn inside(p: Vec2, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> bool {
    p.x >= x0 && p.x < x1 && p.y >= y0 && p.y < y1
}

#[test]
fn over_a_thousand_strikes_none_lands_under_cover() {
    let mut h = renderer(640, 200);
    h.world.create_terrain(640, 200, Vec2::ZERO, 10).generate_materials(world);
    let weather = WeatherSim::new(1);
    let mut seed = 12_345u32;
    let mut landed = 0;
    for n in 0..1200 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let at = Vec2::new((seed >> 8) as f32 / 16_777_216.0 * 700.0 - 30.0, 0.0);
        let Some(hit) = weather.ground_strike(&mut h.world, at) else { continue };
        landed += 1;
        // Nothing solid above the point struck, and something there to strike.
        let sky = h.world.sky_y(hit.x);
        assert!(hit.y <= sky, "strike {n} at {hit} is under cover: the sky ends at {sky}");
        let t = h.world.terrain.as_ref().unwrap();
        assert!(t.material_at(hit.x as i32, hit.y as i32).is_some(), "strike {n} at {hit} hit nothing");
        assert!(!inside(hit, HUT) && !inside(hit, CAVE), "strike {n} at {hit}");
        assert!((hit.x - at.x).abs() <= 48.5, "strike {n}: fell at {} and landed at {}", at.x, hit.x);
        // Now and then the world moves on: fires burn, sand falls, the sky line follows.
        if n % 20 == 19 {
            for tick in 0..5 {
                h.renderer.simulate_materials_with_effects(&mut h.world, n as u64 * 10 + tick, &Bubbles::EMPTY);
            }
        }
    }
    assert!(landed >= 1000, "{landed} strikes landed");
}

#[test]
fn a_strike_seeks_the_highest_ground_within_reach() {
    let mut h = renderer(640, 200);
    h.world.create_terrain(640, 200, Vec2::ZERO, 10).generate_materials(world);
    let weather = WeatherSim::new(1);
    // 30 pixels from the tower: it lands on top of it.
    assert_eq!(weather.ground_strike(&mut h.world, Vec2::new(272.0, 0.0)), Some(Vec2::new(300.5, 60.0)));
    // 60 pixels away is out of reach: it lands on the hills.
    let far = weather.ground_strike(&mut h.world, Vec2::new(240.0, 0.0)).unwrap();
    assert!(far.y > 140.0, "{far}");
    // Nothing to strike, open sky all the way down: a sky flash.
    assert_eq!(weather.ground_strike(&mut h.world, Vec2::new(-200.0, 0.0)), None);
}

/// A terrain 96 wide with one thing on a floor of rock, out in the open: what a strike at
/// its middle leaves after `ticks` ticks.
fn strike_on(what: Material, colour: [u8; 4], ticks: u64) -> (Headless, Vec2) {
    let mut h = renderer(96, 64);
    h.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (40..56, 48..56) => Some((colour, what)),
        _ => None,
    });
    let hit = WeatherSim::new(1).ground_strike(&mut h.world, Vec2::new(48.0, 0.0)).expect("it lands");
    for tick in 0..ticks {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
    }
    (h, hit)
}

#[test]
fn a_strike_on_water_makes_it_live() {
    let (h, hit) = strike_on(Material::Water, WATER, 0);
    assert_eq!(hit, Vec2::new(48.5, 48.0), "on the water's surface");
    let t = h.world.terrain.as_ref().unwrap();
    let live = (40..56).flat_map(|x| (48..56).map(move |y| (x, y))).filter(|&(x, y)| t.charge_at(x, y) > 0).count();
    assert!(live > 100, "{live} of 128 pixels of water live");
}

#[test]
fn a_strike_on_wood_or_grass_sets_it_alight() {
    let burning = |h: &Headless, m: Material| {
        let t = h.world.terrain.as_ref().unwrap();
        (0..96).flat_map(|x| (0..64).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
    };
    let (h, hit) = strike_on(Material::Wood, WOOD, 4);
    assert_eq!(hit, Vec2::new(48.5, 48.0));
    assert!(burning(&h, Material::Fire) > 0, "the wood burns");
    let (h, _) = strike_on(Material::Grass, GRASS, 4);
    assert!(burning(&h, Material::BurningGrass) > 0, "the grass burns");
}

#[test]
fn a_strike_on_sand_leaves_glass() {
    let (h, hit) = strike_on(Material::Sand, SAND, 4);
    let t = h.world.terrain.as_ref().unwrap();
    assert_eq!(t.material_at(hit.x as i32, hit.y as i32), Some(Material::Glass), "glass where it struck");
}

/// A storm over a world of hills and towers, recording every strike with its tick.
#[derive(Clone)]
struct Storm {
    strikes: Vec<(u64, Vec2, bool)>,
}

impl Storm {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(640, 200, Vec2::ZERO, 10).generate_materials(world);
        ctx.weather.set(Readings { cover: 1.0, rain: 1.0, storm: 1.0, wind: Vec2::new(0.8, 0.0), gust: 0.5, ..Default::default() });
        ctx.weather.set_focus(Vec2::new(320.0, 100.0));
        Storm { strikes: Vec::new() }
    }
}

impl Game for Storm {
    fn update(&mut self, ctx: &mut Ctx) {
        for e in ctx.weather.events() {
            if let WeatherEvent::Lightning { pos, ground } = *e {
                self.strikes.push((ctx.time.tick, pos, ground));
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(320.0, 100.0));
    }
}

/// The strikes of the first `seconds` of a storm, drawn at `fps` frames a second.
fn storm_at(fps: f64, seconds: f64) -> Vec<(u64, Vec2, bool)> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 256, max_particles: 4096, max_streaks: 4096, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Storm::init).unwrap();
    for _ in 0..(seconds * fps) as u32 {
        h.engine.advance(1.0 / fps);
        h.render();
    }
    let ticks = (seconds * 60.0) as u64 - 2;
    h.engine.game.strikes.iter().filter(|s| s.0 < ticks).cloned().collect()
}

#[test]
fn the_same_strikes_land_in_the_same_places_at_any_frame_rate() {
    let slow = storm_at(24.0, 40.0);
    let fast = storm_at(144.0, 40.0);
    let grounded = slow.iter().filter(|s| s.2).count();
    assert!(grounded >= 8, "{} strikes, {grounded} on the ground", slow.len());
    assert_eq!(slow, fast);
    // Every ground strike landed on open ground near the focus.
    assert!(slow.iter().filter(|s| s.2).all(|s| s.1.y <= 160.0 + 9.0 && !inside(s.1, HUT) && !inside(s.1, CAVE)), "{slow:?}");
}

#[test]
fn strikes_in_pictures() {
    // On a flat floor, far enough apart that each is the highest ground in its strike's
    // reach: grass, a heap of sand, a block of wood, a pool level with the floor, and a
    // stone post that draws the last strike from 48 pixels away.
    let mut h = renderer(320, 120);
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.5, 0.5, 0.55);
    let t = h.world.create_terrain(320, 120, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (20..60, 97..100) => Some((GRASS, Material::Grass)),
        (110..130, 90..100) => Some((SAND, Material::Sand)),
        (180..196, 80..100) => Some((WOOD, Material::Wood)),
        (240..270, 100..106) => Some((WATER, Material::Water)),
        (310..313, 60..100) => Some((ROCK, Material::Rock)),
        _ => (y >= 100).then_some((ROCK, Material::Rock)),
    });
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([150, 165, 185]));
    let weather = WeatherSim::new(1);
    let mut hits = Vec::new();
    for at in [40.0, 120.0, 188.0, 255.0, 262.0] {
        hits.push(weather.ground_strike(&mut h.world, Vec2::new(at, 0.0)).unwrap());
    }
    assert_eq!(hits[3], Vec2::new(255.5, 100.0), "the pool, level with the floor, is struck at its surface");
    let t = h.world.terrain.as_ref().unwrap();
    assert!(t.charge_at(255, 100) > 0, "the pool is live");
    assert_eq!(hits[4].x, 310.5, "the post draws the last strike, 48 pixels away: {:?}", hits[4]);
    std::fs::create_dir_all("target/shots/41a").unwrap();
    for tick in 0..=40 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if tick == 2 || tick == 40 {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(160.0, 60.0));
            h.render();
            h.save_final(format!("target/shots/41a/strikes_{tick:02}.png")).unwrap();
        }
    }
    let t = h.world.terrain.as_ref().unwrap();
    assert_eq!(t.material_at(hits[1].x as i32, hits[1].y as i32), Some(Material::Glass), "glass in the sand");
}
