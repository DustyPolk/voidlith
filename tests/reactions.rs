//! Oil, acid and reactions (SPEC.md section 13.3).

use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::sim::StateHash;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::materials::{MaterialDef, Phase, Reaction};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const OIL: [u8; 4] = [70, 52, 28, 255];
const ACID: [u8; 4] = [140, 230, 60, 255];
const DIRT: [u8; 4] = [110, 80, 55, 255];
const GLASS: [u8; 4] = [180, 220, 215, 255];
const METAL: [u8; 4] = [160, 160, 170, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

const ALL: (i32, i32, i32, i32) = (0, 0, 96, 64);

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// A basin of rock from x 20 to 76, down to row 52.
fn basin(x: u32, y: u32) -> bool {
    y >= 52 || ((x <= 19 || x >= 77) && y >= 24)
}

#[test]
fn oil_floats_on_water() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Oil at the bottom of the basin, water on top of it.
    t.generate_materials(|x, y| match (x, y) {
        _ if basin(x, y) => Some((ROCK, Material::Rock)),
        (20..77, 46..52) => Some((OIL, Material::Oil)),
        (20..77, 34..46) => Some((WATER, Material::Water)),
        _ => None,
    });
    let (oil, water) = (count(t, Material::Oil, ALL), count(t, Material::Water, ALL));
    for tick in 0..2000 {
        t.simulate(tick);
    }
    assert_eq!((count(t, Material::Oil, ALL), count(t, Material::Water, ALL)), (oil, water), "none lost");
    // In every column the oil lies above all the water.
    for x in 20..77 {
        let lowest_oil = (24..52).rev().find(|&y| t.material_at(x, y) == Some(Material::Oil));
        let highest_water = (24..52).find(|&y| t.material_at(x, y) == Some(Material::Water));
        if let (Some(o), Some(w)) = (lowest_oil, highest_water) {
            assert!(o < w, "column {x}: oil at row {o}, water from row {w}");
        }
    }
}

/// Water in the basin with a layer of oil on it.
fn oily_pool(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        _ if basin(x, y) => Some((ROCK, Material::Rock)),
        (20..77, 42..44) => Some((OIL, Material::Oil)),
        (20..77, 44..52) => Some((WATER, Material::Water)),
        _ => None,
    }
}

#[test]
fn lit_oil_burns_on_the_water_and_water_poured_on_it_sinks_under_it() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(oily_pool);
    assert!(t.ignite_circle(Vec2::new(48.0, 42.5), 3.0) > 0, "oil can be lit");
    for tick in 0..30 {
        t.simulate(tick);
    }
    let burning = count(t, Material::BurningOil, ALL);
    assert!(burning > 20, "the oil burns: {burning} pixels alight");
    // On the water's surface: the pool's surface is the first row more than half water,
    // and nearly all the flames are above it.
    let surface = |t: &Terrain| (24..52).find(|&y| count(t, Material::Water, (20, y, 77, y + 1)) > 28).unwrap();
    let top = surface(t);
    let under = count(t, Material::BurningOil, (20, top, 77, 52));
    assert!(under * 20 <= burning, "{under} of {burning} flames are under the surface at row {top}");
    // Water poured on the burning oil sinks under it and does not put it out: the water
    // above the surface is back to what it was (a few drops of condensed steam) soon after.
    let drops = count(t, Material::Water, (20, 24, 77, top));
    t.paint_material(Vec2::new(48.0, 36.0), 3.0, WATER, Material::Water);
    assert!(count(t, Material::Water, (20, 24, 77, top)) > drops + 20);
    for tick in 30..45 {
        t.simulate(tick);
    }
    assert!(count(t, Material::BurningOil, ALL) > 0, "still burning");
    let now = count(t, Material::Water, (20, 24, 77, surface(t)));
    assert!(now <= drops + 3, "the poured water sank under the flames: {now} pixels above the surface against {drops} before");
}

#[test]
fn acid_eats_rock_and_dirt_by_their_hardness_gives_off_fumes_is_used_up_and_leaves_glass_and_bedrock_alone() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Two pits side by side, one in dirt and one in rock, each with acid in it; and a cup
    // of glass on bedrock with acid in it too.
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Bedrock)),
        (4..40, 30..56) => Some(if (10..34).contains(&x) && (30..40).contains(&y) { (ACID, Material::Acid) } else { (DIRT, Material::Dirt) }),
        (44..80, 30..56) => Some(if (50..74).contains(&x) && (30..40).contains(&y) { (ACID, Material::Acid) } else { (ROCK, Material::Rock) }),
        (84..94, 40..56) => Some(if (85..93).contains(&x) && (40..55).contains(&y) { (ACID, Material::Acid) } else { (GLASS, Material::Glass) }),
        _ => None,
    });
    let (dirt, rock, glass, bedrock) = (count(t, Material::Dirt, ALL), count(t, Material::Rock, ALL), count(t, Material::Glass, ALL), count(t, Material::Bedrock, ALL));
    let acid = count(t, Material::Acid, ALL);
    let mut fumes = false;
    for tick in 0..600 {
        t.simulate(tick);
        fumes |= count(t, Material::Fumes, ALL) > 0;
    }
    let (dirt_eaten, rock_eaten) = (dirt - count(t, Material::Dirt, ALL), rock - count(t, Material::Rock, ALL));
    assert!(rock_eaten > 0 && dirt_eaten > rock_eaten, "dirt, softer, is eaten faster: {dirt_eaten} of dirt and {rock_eaten} of rock");
    assert!(fumes, "it gave off fumes");
    assert!(count(t, Material::Acid, ALL) < acid, "acid was used up");
    assert_eq!(count(t, Material::Glass, ALL), glass, "glass is untouched");
    assert_eq!(count(t, Material::Bedrock, ALL), bedrock, "bedrock is untouched");
    assert_eq!(count(t, Material::Acid, (84, 0, 96, 64)), 8 * 15, "the acid in the glass cup is all still there");
}

#[test]
fn a_game_adds_a_reaction_and_it_happens() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    let rust = t.define_material(MaterialDef { colour: [160, 80, 40], ..MaterialDef::new("rust", Phase::Static, 200) }).unwrap();
    // Water touching metal turns it to rust; the water stays.
    assert!(t.add_reaction(Reaction { a: Material::Water, b: Material::Metal, chance: 0.02, a_becomes: Some(Material::Water), b_becomes: Some(rust) }));
    t.generate_materials(|x, y| match (x, y) {
        _ if basin(x, y) => Some((ROCK, Material::Rock)),
        (20..77, 50..52) => Some((METAL, Material::Metal)),
        (20..77, 44..50) => Some((WATER, Material::Water)),
        _ => None,
    });
    for tick in 0..400 {
        t.simulate(tick);
    }
    let rusted = count(t, rust, ALL);
    assert!(rusted > 10, "the metal under the water rusted: {rusted} pixels");
    assert_eq!(count(t, Material::Metal, (20, 51, 77, 52)), 57, "the row the water cannot reach is still metal");
    // The table holds 16 reactions; acid's five are built in.
    for _ in 0..10 {
        assert!(t.add_reaction(Reaction { a: Material::Water, b: Material::Glass, chance: 0.0, a_becomes: None, b_becomes: None }));
    }
    assert!(!t.add_reaction(Reaction { a: Material::Water, b: Material::Glass, chance: 0.0, a_becomes: None, b_becomes: None }), "a 17th is refused");
}

/// Acid poured into a pit of dirt and rock beside an oily pool that burns.
fn busy(t: &mut Terrain) {
    t.generate_materials(|x, y| match (x, y) {
        (4..20, 30..56) => Some(if (8..16).contains(&x) && (30..40).contains(&y) { (ACID, Material::Acid) } else { (DIRT, Material::Dirt) }),
        _ => oily_pool(x, y),
    });
    t.ignite_circle(Vec2::new(48.0, 42.5), 3.0);
}

#[test]
fn reactions_are_alike_whichever_regions_are_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    busy(a.create_terrain(96, 64, Vec2::ZERO, 10));
    busy(b.create_terrain(96, 64, Vec2::ZERO, 10));
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    for tick in 0..500 {
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
    }
}

#[test]
fn oil_and_acid_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.12, 0.12, 0.15);
    r.settings.gi = Gi::radiance_cascades();
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    busy(t);
    t.fire.smoke = 0.05;
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([110, 115, 130]));
    std::fs::create_dir_all("target/shots/30").unwrap();
    for tick in 0..=300 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 40, 300].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/30/oil_and_acid_{tick:03}.png")).unwrap();
        }
    }
}

#[test]
fn a_reaction_with_smoke_happens_when_the_only_smoke_comes_from_fire() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A low tunnel: burning wood at its left end, and a pool dammed off to the right that
    // the wind blows the smoke over. Water that touches smoke turns to sand.
    t.generate_materials(|x, y| match (x, y) {
        (12..16, 30..34) => Some(([120, 84, 50, 255], Material::Wood)),
        (38..40, 31..34) => Some((ROCK, Material::Rock)),
        (40..86, 31..34) => Some((WATER, Material::Water)),
        (10..86, 30..34) => None,
        _ => Some((ROCK, Material::Rock)),
    });
    assert!(t.add_reaction(Reaction { a: Material::Water, b: Material::Smoke, chance: 0.5, a_becomes: Some(Material::Sand), b_becomes: None }));
    t.fire.smoke = 0.5;
    t.wind = 1.0;
    assert!(t.ignite_circle(Vec2::new(14.0, 30.0), 2.0) > 0);
    let mut smoked = false;
    for tick in 0..600 {
        t.simulate(tick);
        smoked |= count(t, Material::Smoke, ALL) > 0;
    }
    assert!(smoked, "the fire gave off smoke");
    assert!(count(t, Material::Sand, ALL) > 0, "the smoke reached the water and reacted with it");
}

#[test]
fn dirt_made_by_a_reaction_soaks_up_water_and_turns_to_mud() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Water on sand in a basin, and nothing that soaks until water turns sand into dirt.
    t.generate_materials(|x, y| match (x, y) {
        _ if basin(x, y) => Some((ROCK, Material::Rock)),
        (20..77, 48..52) => Some(([220, 190, 110, 255], Material::Sand)),
        (20..77, 40..48) => Some((WATER, Material::Water)),
        _ => None,
    });
    assert!(t.add_reaction(Reaction { a: Material::Water, b: Material::Sand, chance: 0.05, a_becomes: Some(Material::Water), b_becomes: Some(Material::Dirt) }));
    for tick in 0..300 {
        t.simulate(tick);
    }
    assert!(count(t, Material::Mud, ALL) > 0, "the dirt drank the water on it and turned to mud");
}
