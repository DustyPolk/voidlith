//! Lava, heat across a gap, and metal that glows (SPEC.md section 13.3).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::sim::StateHash;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const LAVA: [u8; 4] = [240, 100, 30, 255];
const ICE: [u8; 4] = [190, 220, 240, 255];
const METAL: [u8; 4] = [160, 160, 170, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// How many pixels of a material lie in the box from (x0, y0) up to (x1, y1).
fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

const ALL: (i32, i32, i32, i32) = (0, 0, 96, 64);

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// A basin of rock from x 20 to 70 and down to row 52, with lava in its left part and
/// water in its right.
fn lava_and_water(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 52..) | (..=19 | 71.., 36..) => Some((ROCK, Material::Rock)),
        (20..40, 40..52) => Some((LAVA, Material::Lava)),
        (40..71, 40..52) => Some((WATER, Material::Water)),
        _ => None,
    }
}

#[test]
fn lava_beside_water_makes_steam_and_a_crust_of_rock() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(lava_and_water);
    assert_eq!(t.fields.get(Field::Heat, 30, 45), 150, "lava is made hot");
    let basin = (20, 0, 71, 52);
    assert_eq!(count(t, Material::Rock, basin), 0);
    let mut steamed = false;
    for tick in 0..600 {
        t.simulate(tick);
        steamed |= count(t, Material::Steam, ALL) > 0;
    }
    assert!(steamed, "the water boiled where the lava met it");
    let crust = count(t, Material::Rock, basin);
    assert!(crust > 5, "the lava crusted to rock where it met the water: {crust} pixels");
}

#[test]
fn a_pool_of_lava_crusts_at_its_edges_and_stays_molten_inside() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=19 | 71.., 36..) => Some((ROCK, Material::Rock)),
        (20..71, 40..52) => Some((LAVA, Material::Lava)),
        _ => None,
    });
    let pool = count(t, Material::Lava, ALL);
    for tick in 0..1200 {
        t.simulate(tick);
    }
    let left = count(t, Material::Lava, ALL);
    assert!(left > pool / 2, "most of the pool is still lava after 1,200 ticks: {left} of {pool}");
    assert!(left < pool, "some of it crusted where it touches the rock");
    assert_eq!(t.material_at(45, 46), Some(Material::Lava), "the middle is molten");
}

#[test]
fn wood_one_pixel_from_lava_catches() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A pool of lava, and a beam of wood over it with one empty row between them.
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=19 | 71.., 36..) => Some((ROCK, Material::Rock)),
        (20..71, 44..52) => Some((LAVA, Material::Lava)),
        (30..60, 42) => Some((WOOD, Material::Wood)),
        _ => None,
    });
    let mut caught = None;
    for tick in 0..300 {
        t.simulate(tick);
        if count(t, Material::Fire, ALL) > 0 {
            caught = Some(tick);
            break;
        }
    }
    let caught = caught.expect("the wood caught across the gap");
    assert!(caught < 120, "it caught after {caught} ticks");
}

#[test]
fn ice_beside_lava_melts() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=19 | 71.., 36..) => Some((ROCK, Material::Rock)),
        (20..40, 44..52) => Some((LAVA, Material::Lava)),
        (40..46, 44..52) => Some((ICE, Material::Ice)),
        _ => None,
    });
    let ice = count(t, Material::Ice, ALL);
    assert_eq!(ice, 48);
    for tick in 0..600 {
        t.simulate(tick);
    }
    let left = count(t, Material::Ice, ALL);
    assert!(left < ice / 4, "the ice beside the lava melted: {left} of {ice} left");
}

#[test]
fn a_metal_bar_heated_at_one_end_glows_at_the_other_and_a_rock_bar_does_not() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Bars 12 pixels long and 2 thick, in air: metal above, rock below.
    t.generate_materials(|x, y| match (x, y) {
        (20..32, 20..22) => Some((METAL, Material::Metal)),
        (20..32, 40..42) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    assert_eq!(t.pixel(31, 20).unwrap()[3], 255, "cold metal does not glow");
    for tick in 0..2000 {
        for y in [20, 21, 40, 41] {
            t.fields.set(Field::Heat, 20, y, 250);
        }
        t.simulate(tick);
    }
    let (metal_end, rock_end) = (t.pixel(31, 20).unwrap()[3], t.pixel(31, 40).unwrap()[3]);
    let heats = (t.fields.get(Field::Heat, 31, 20), t.fields.get(Field::Heat, 31, 40));
    assert!(metal_end < 255, "the far end of the metal glows: fourth byte {metal_end}, heats {heats:?}");
    assert_eq!(rock_end, 255, "the far end of the rock does not: heats {heats:?}");
    // The hot end glows more than the far end.
    assert!(t.pixel(21, 20).unwrap()[3] < metal_end);
    // Left to cool, it stops glowing.
    for tick in 2000..12_000 {
        t.simulate(tick);
    }
    assert_eq!(t.pixel(21, 20).unwrap()[3], 255, "cooled metal does not glow");
}

#[test]
fn lava_moves_the_same_way_whichever_regions_are_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    a.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(lava_and_water);
    b.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(lava_and_water);
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    for tick in 0..600 {
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
    }
}

#[test]
fn lava_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.08, 0.08, 0.1);
    r.settings.gi = Gi::radiance_cascades();
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Lava beside water, a beam over the lava, and a metal bar dipped in it.
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=9 | 86.., 30..) => Some((ROCK, Material::Rock)),
        (10..45, 42..52) => Some((LAVA, Material::Lava)),
        (45..86, 42..52) => Some((WATER, Material::Water)),
        (14..34, 40) => Some((WOOD, Material::Wood)),
        (38, 20..44) | (38..60, 20) => Some((METAL, Material::Metal)),
        _ => None,
    });
    t.fire.smoke = 0.05;
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([110, 110, 120]));
    std::fs::create_dir_all("target/shots/26d").unwrap();
    for tick in 0..=900 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 60, 300, 900].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/26d/lava_{tick:03}.png")).unwrap();
        }
    }
}
