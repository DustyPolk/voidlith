//! The elements in the wind (SPEC.md section 13.3): gases and thrown
//! matter drift with the wind (`Settings::wind`, which the engine hands to `World::simulate_materials`), and flames heat more downwind, so fire runs with it.

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const DIRT: [u8; 4] = [110, 80, 55, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];
const SMOKE: [u8; 4] = [70, 66, 64, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w.min(320), h.min(180)), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// The mean x of a material's pixels, and how many there are.
fn centre(t: &Terrain, m: Material) -> (f32, usize) {
    let (w, h) = t.size();
    let xs: Vec<i32> = (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).map(|(x, _)| x).collect();
    (xs.iter().sum::<i32>() as f32 / xs.len().max(1) as f32, xs.len())
}

/// A chimney at x 96 puffing smoke into an open sky for `ticks` ticks, in a wind.
fn chimney(wind: f32, ticks: u64) -> (f32, usize) {
    let world = &mut World::new();
    world.create_terrain(192, 128, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 120).then_some((ROCK, Material::Rock)));
    for tick in 0..ticks {
        world.terrain.as_mut().unwrap().paint_material(Vec2::new(96.5, 110.5), 1.5, SMOKE, Material::Smoke);
        world.simulate_materials(tick, wind, &Bubbles::EMPTY);
    }
    centre(world.terrain.as_ref().unwrap(), Material::Smoke)
}

#[test]
fn smoke_leans_downwind() {
    let (still, n) = chimney(0.0, 150);
    let (right, _) = chimney(1.0, 150);
    let (left, _) = chimney(-1.0, 150);
    assert!(n > 100, "the chimney smokes: {n} pixels");
    assert!((still - 96.5).abs() < 3.0, "in still air it rises straight: mean x {still}");
    assert!(right > still + 15.0 && left < still - 15.0, "it leans with the wind: {left} {still} {right}");
}

/// A strip of grass 2 deep on dirt across a terrain 256 wide, lit in the middle, in a wind:
/// how far it has burnt to the right and to the left of the middle after `ticks` ticks.
fn grass_fire(wind: f32, ticks: u64) -> (i32, i32) {
    let world = &mut World::new();
    world.create_terrain(256, 64, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((DIRT, Material::Dirt)),
        (4..252, 54..56) => Some((GRASS, Material::Grass)),
        _ => None,
    });
    world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(128.0, 55.0), 2.0);
    for tick in 0..ticks {
        world.simulate_materials(tick, wind, &Bubbles::EMPTY);
    }
    let t = world.terrain.as_ref().unwrap();
    let grass = |x: i32| t.material_at(x, 55) == Some(Material::Grass) || t.material_at(x, 54) == Some(Material::Grass);
    let right = (128..252).find(|&x| grass(x)).unwrap_or(252) - 128;
    let left = 128 - (4..128).rev().find(|&x| grass(x)).unwrap_or(3);
    (right, left)
}

#[test]
fn a_grass_fire_runs_faster_downwind_than_upwind() {
    // In still air it spreads both ways, if not evenly: the dice decide.
    let (right, left) = grass_fire(0.0, 80);
    assert!(right > 10 && left > 10, "in still air it burns both ways: {right} right, {left} left");
    // In a wind it runs about twice as fast downwind as upwind, whichever way it blows.
    let (down, up) = grass_fire(1.0, 80);
    assert!(down >= up * 3 / 2 && down > right, "a wind to the right: downwind {down}, upwind {up}, against {right} in still air");
    let (up, down) = grass_fire(-1.0, 80);
    assert!(down >= up * 3 / 2 && down > left, "a wind to the left: downwind {down}, upwind {up}, against {left} in still air");
}

#[test]
fn thrown_sand_drifts_downwind() {
    let blast = |wind: f32| {
        let world = &mut World::new();
        world.create_terrain(256, 128, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
            (_, 120..) => Some((ROCK, Material::Rock)),
            (110..146, 100..120) => Some((SAND, Material::Sand)),
            _ => None,
        });
        world.terrain.as_mut().unwrap().explode(Vec2::new(128.0, 104.0), 8.0, 0, |_| {});
        let mut tick = 0;
        while !world.terrain.as_ref().unwrap().flying().is_empty() {
            world.simulate_materials(tick, wind, &Bubbles::EMPTY);
            tick += 1;
        }
        centre(world.terrain.as_ref().unwrap(), Material::Sand).0
    };
    let (still, right) = (blast(0.0), blast(1.5));
    assert!(right > still + 1.0, "the sand landed further downwind: {right} against {still}");
}

#[test]
fn the_elements_in_the_wind_in_pictures() {
    let mut h = renderer(256, 96);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.5, 0.5, 0.55);
    let t = h.world.create_terrain(256, 96, Vec2::ZERO, 10);
    t.fire.smoke = 0.08;
    t.generate_materials(|x, y| match (x, y) {
        (_, 88..) => Some((DIRT, Material::Dirt)),
        (4..252, 86..88) => Some((GRASS, Material::Grass)),
        (60..64, 70..86) => Some(([120, 84, 50, 255], Material::Wood)),
        _ => None,
    });
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([150, 165, 185]));
    r.settings.wind = Vec2::new(1.0, 0.0);
    h.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(62.0, 78.0), 3.0);
    std::fs::create_dir_all("target/shots/37b").unwrap();
    for tick in 0..=90 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if tick == 30 || tick == 90 {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(128.0, 48.0));
            h.render();
            h.save_final(format!("target/shots/37b/wind_fire_{tick:02}.png")).unwrap();
        }
    }
}

