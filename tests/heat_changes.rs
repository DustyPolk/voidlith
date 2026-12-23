//! Changes with heat (SPEC.md section 13.3): materials turn into others
//! above or below a heat, heat moves with the matter that carries it, and water that puts
//! out fire is used up as steam.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::sim::{Rewind, StateHash};
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const ICE: [u8; 4] = [190, 220, 240, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// How many pixels of a material lie in the box from (x0, y0) up to (x1, y1).
fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

fn flames(t: &Terrain) -> usize {
    count(t, Material::Fire, (0, 0, 96, 64))
}

/// A room of rock 96 by 64 with a ceiling at row 8, and a log of wood on its floor.
fn room(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, ..=8) | (_, 56..) | (0 | 95, _) => Some((ROCK, Material::Rock)),
        (36..60, 50..56) => Some((WOOD, Material::Wood)),
        _ => None,
    }
}

#[test]
fn water_poured_on_fire_puts_it_out_is_used_up_and_comes_back_down_from_the_ceiling() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(room);
    assert!(t.ignite_circle(Vec2::new(48.0, 52.0), 14.0) > 100);
    for tick in 0..10 {
        t.simulate(tick);
    }
    assert!(flames(t) > 100, "the log is burning");
    // A bucket of water thrown on it.
    t.paint_material(Vec2::new(48.0, 44.0), 5.0, WATER, Material::Water);
    let poured = count(t, Material::Water, (0, 0, 96, 64));
    let (mut least_water, mut most_steam, mut steam_at_ceiling, mut drops) = (poured, 0, false, false);
    for tick in 10..1500 {
        t.simulate(tick);
        let water = count(t, Material::Water, (0, 0, 96, 64));
        least_water = least_water.min(water);
        most_steam = most_steam.max(count(t, Material::Steam, (0, 0, 96, 64)));
        steam_at_ceiling |= count(t, Material::Steam, (1, 9, 95, 12)) > 0;
        // Water high in the room, far above where it was poured: steam that condensed.
        drops |= count(t, Material::Water, (1, 9, 95, 20)) > 0;
    }
    assert_eq!(flames(t), 0, "the fire is out");
    assert!(least_water < poured, "water was used up putting it out: {least_water} of {poured} at the least");
    assert!(most_steam > 0, "it made steam");
    assert!(steam_at_ceiling, "the steam rose to the ceiling");
    assert!(drops, "steam condensed into water high in the room, which fell");
}

#[test]
fn water_at_an_ambient_heat_below_five_freezes_from_the_top_down() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A pool 40 wide and 12 deep in a basin of rock.
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=20 | 61.., 30..) => Some((ROCK, Material::Rock)),
        (21..61, 40..52) => Some((WATER, Material::Water)),
        _ => None,
    });
    let pool = count(t, Material::Water, (0, 0, 96, 64));
    assert_eq!(pool, 40 * 12);
    t.set_ambient_heat(2);
    // Nothing froze at once: the water keeps the heat it had and cools.
    t.simulate(0);
    assert_eq!(count(t, Material::Ice, (0, 0, 96, 64)), 0);
    let mut part_frozen = false;
    // The tick at which each pixel of the pool first froze.
    let mut first = [[u64::MAX; 12]; 40];
    for tick in 1..8000 {
        t.simulate(tick);
        for (x, column) in first.iter_mut().enumerate() {
            for (y, at) in column.iter_mut().enumerate() {
                if *at == u64::MAX && t.material_at(21 + x as i32, 40 + y as i32) == Some(Material::Ice) {
                    *at = tick;
                }
            }
        }
        let ice = count(t, Material::Ice, (0, 0, 96, 64));
        part_frozen |= ice > 0 && ice < pool;
        if ice == pool {
            break;
        }
    }
    assert!(part_frozen, "it froze a layer at a time");
    // Each pixel first froze no sooner than the pixel above it: from the top down.
    for (x, column) in first.iter().enumerate() {
        for y in 1..12 {
            assert!(column[y] >= column[y - 1], "column {}: row {} froze at tick {} before row {} at {}", 21 + x, 40 + y, column[y], 39 + y, column[y - 1]);
        }
    }
    assert_eq!(count(t, Material::Ice, (0, 0, 96, 64)), pool, "all of it froze");
}

#[test]
fn ice_near_a_hot_block_melts_while_ice_far_off_does_not_yet() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 50..) => Some((ROCK, Material::Rock)),
        (20..26, 44..50) => Some((ROCK, Material::Rock)),
        (26..32, 44..50) | (70..76, 44..50) => Some((ICE, Material::Ice)),
        _ => None,
    });
    assert_eq!(t.fields.get(Field::Heat, 28, 46), 3, "ice is made cold");
    // Until most of the ice by the hot block has melted.
    let mut ticks = None;
    for tick in 0..2000 {
        for y in 44..50 {
            for x in 20..26 {
                t.fields.set(Field::Heat, x, y, 120);
            }
        }
        t.simulate(tick);
        if count(t, Material::Ice, (26, 0, 32, 64)) < 18 {
            ticks = Some(tick);
            break;
        }
    }
    let ticks = ticks.expect("the ice by the hot block melted");
    let far = count(t, Material::Ice, (70, 0, 76, 64));
    assert!(far > 30, "after {ticks} ticks the ice far off is still ice: {far} of 36");
    assert!(count(t, Material::Water, (0, 0, 96, 64)) > 0, "it melted into water");
}

#[test]
fn sand_heated_above_215_becomes_glass() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 50..) => Some((ROCK, Material::Rock)),
        (10..86, 40..50) => Some((SAND, Material::Sand)),
        _ => None,
    });
    // One spot held at 240, another at 200.
    for tick in 0..300 {
        for (cx, heat) in [(30, 240), (66, 200)] {
            for y in 44..47 {
                for x in cx..cx + 3 {
                    t.fields.set(Field::Heat, x, y, heat);
                }
            }
        }
        t.simulate(tick);
    }
    assert!(count(t, Material::Glass, (25, 38, 38, 50)) >= 9, "the sand held at 240 became glass");
    assert_eq!(count(t, Material::Glass, (0, 0, 96, 64)), count(t, Material::Glass, (25, 38, 38, 50)), "nowhere else");
    assert_eq!(count(t, Material::Glass, (60, 38, 74, 50)), 0, "200 is not hot enough");
}

/// A cold world (ambient heat 2) with a pool, one end of which sits on a hot plate: it
/// boils at that end and freezes at the other.
fn kettle(t: &mut Terrain) {
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) | (..=4 | 91.., _) | (_, ..=6) => Some((ROCK, Material::Rock)),
        (5..91, 44..52) => Some((WATER, Material::Water)),
        _ => None,
    });
    t.set_ambient_heat(2);
}

fn heat_plate(t: &mut Terrain) {
    for x in 5..25 {
        t.fields.set(Field::Heat, x, 52, 160);
    }
}

#[test]
fn boiling_and_freezing_are_alike_whichever_regions_are_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    kettle(a.create_terrain(96, 64, Vec2::ZERO, 10));
    kettle(b.create_terrain(96, 64, Vec2::ZERO, 10));
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    let (mut boiled, mut froze) = (false, false);
    for tick in 0..1500 {
        heat_plate(ta);
        heat_plate(tb);
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
        boiled |= count(ta, Material::Steam, (0, 0, 96, 64)) > 0;
        froze |= count(ta, Material::Ice, (0, 0, 96, 64)) > 0;
    }
    assert!(boiled && froze, "it boiled at one end and froze at the other");
}

#[derive(Clone)]
struct Kettle;

impl Kettle {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(200_000);
        kettle(ctx.world.create_terrain(96, 64, Vec2::ZERO, 10));
        Kettle
    }
}

impl Game for Kettle {
    fn update(&mut self, ctx: &mut Ctx) {
        heat_plate(ctx.world.terrain.as_mut().unwrap());
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_across_boiling_and_freezing_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Kettle::init).unwrap();
    // On to where it is boiling and freezing both.
    for _ in 0..600 {
        h.step();
    }
    let t = h.engine.world.terrain.as_ref().unwrap();
    assert!(count(t, Material::Steam, (0, 0, 96, 64)) > 0 || count(t, Material::Ice, (0, 0, 96, 64)) > 0);
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 750), Ok(750));
    assert_eq!(h.engine.state_hash(), seen[150]);
    for (i, expected) in seen.iter().enumerate().skip(151) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {}", 600 + i);
    }
}

#[test]
fn steam_and_ice_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.15, 0.15, 0.2);
    r.settings.gi = Gi::radiance_cascades();
    kettle(h.world.create_terrain(96, 64, Vec2::ZERO, 10));
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([110, 120, 140]));
    std::fs::create_dir_all("target/shots/26c").unwrap();
    for tick in 0..=1200 {
        heat_plate(h.world.terrain.as_mut().unwrap());
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 300, 600, 1200].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/26c/kettle_{tick:04}.png")).unwrap();
        }
    }
}
