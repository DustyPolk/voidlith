//! Moisture, dirt and mud (SPEC.md section 13.3): water soaks into what
//! absorbs, the wet spreads down faster than sideways and dries, dirt turns to mud and
//! back, and wet things steam before they catch fire.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::world::materials::MaterialDef;
use voidlith::sim::{Rewind, StateHash};
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const DIRT: [u8; 4] = [110, 80, 55, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];
const FLAME: [u8; 4] = [255, 128, 32, 64];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// How many pixels of a material lie in the box from (x0, y0) up to (x1, y1).
fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

const ALL: (i32, i32, i32, i32) = (0, 0, 96, 64);

fn wet(t: &Terrain, x: i32, y: i32) -> u8 {
    t.fields.get(Field::Moisture, x, y)
}

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// A bed of dirt 80 wide from row 30 down to the rock floor at row 60.
fn dirt_bed(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 60..) | (..=7 | 88.., _) => Some((ROCK, Material::Rock)),
        (8..88, 30..60) => Some((DIRT, Material::Dirt)),
        _ => None,
    }
}

#[test]
fn water_poured_on_dirt_soaks_in_and_spreads_down_and_sideways() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A well one pixel wide, walled with rock, standing on the dirt at x 48, so the water
    // meets the dirt at one pixel only.
    t.generate_materials(|x, y| match (x, y) {
        (47 | 49, 20..30) => Some((ROCK, Material::Rock)),
        _ => dirt_bed(x, y),
    });
    for y in 20..30 {
        t.paint_material(Vec2::new(48.5, y as f32 + 0.5), 0.4, WATER, Material::Water);
    }
    assert_eq!(count(t, Material::Water, ALL), 10);
    for tick in 0..120 {
        t.simulate(tick);
    }
    assert_eq!(count(t, Material::Water, ALL), 0, "all the water soaked in");
    // From where it went in, the wet went down further than it went sideways: how far it
    // is more than 10 (of 255) soaked.
    let down = (30..60).take_while(|&y| wet(t, 48, y) > 10).count();
    let side = (48..88).take_while(|&x| wet(t, x, 30) > 10).count();
    assert!(down >= 6 && side >= 2, "it spread {down} pixels down and {side} sideways");
    assert!(down > side, "down faster than sideways: {down} against {side}");
}

#[test]
fn soaked_dirt_turns_to_mud_that_slumps_and_dries_back_to_dirt() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A column of dirt 6 wide and 16 high on a rock floor, soaked through.
    t.generate_materials(|x, y| match (x, y) {
        (_, 60..) => Some((ROCK, Material::Rock)),
        (45..51, 44..60) => Some((DIRT, Material::Dirt)),
        _ => None,
    });
    for y in 44..60 {
        for x in 45..51 {
            t.fields.set(Field::Moisture, x, y, 255);
        }
    }
    let column = count(t, Material::Dirt, ALL);
    let mut slumped = false;
    let mut dry = None;
    for tick in 0..30_000 {
        t.simulate(tick);
        // Mud wider than the column was: it slumped.
        slumped |= count(t, Material::Mud, (0, 0, 45, 64)) + count(t, Material::Mud, (51, 0, 96, 64)) > 0;
        if tick > 10 && count(t, Material::Mud, ALL) == 0 {
            dry = Some(tick);
            break;
        }
    }
    assert!(slumped, "the mud slumped out past where the column stood");
    let dry = dry.expect("all the mud dried back to dirt");
    assert!(dry > 300, "it took a while to dry: {dry} ticks");
    // All dirt again, none lost, though grass may have grown on some of it while it was
    // damp.
    assert_eq!(count(t, Material::Dirt, ALL) + count(t, Material::Grass, ALL), column, "it is all dirt again, none lost");
    assert_eq!(count(t, Material::Dirt, (45, 44, 51, 50)), 0, "and no longer stands as a column");
}

/// A wall of fire that never burns out, at x 20 from row 20 down to the rock floor at row
/// 40, and grass on the floor from a pixel beyond it, wet or dry.
fn grass_by_fire(wet: bool) -> (Option<u64>, bool) {
    let mut world = World::new();
    let t = world.create_terrain(96, 48, Vec2::ZERO, 10);
    t.redefine_material(Material::Fire, MaterialDef { burn: 0.0, ..*t.material_def(Material::Fire) });
    t.generate_materials(|x, y| match (x, y) {
        (_, 40..) => Some((ROCK, Material::Rock)),
        (20, 20..40) => Some((FLAME, Material::Fire)),
        (22..42, 39) => Some((GRASS, Material::Grass)),
        _ => None,
    });
    if wet {
        for x in 22..42 {
            t.fields.set(Field::Moisture, x, 39, 255);
        }
    }
    let mut steamed_first = false;
    for tick in 0..600 {
        t.simulate(tick);
        let caught = count(t, Material::BurningGrass, ALL) > 0 || count(t, Material::Grass, ALL) < 20;
        if caught {
            return (Some(tick), steamed_first);
        }
        steamed_first |= count(t, Material::Steam, ALL) > 0;
    }
    (None, steamed_first)
}

#[test]
fn wet_grass_steams_before_it_catches_and_catches_later_than_dry_grass() {
    let (dry, dry_steamed) = grass_by_fire(false);
    let (wet, wet_steamed) = grass_by_fire(true);
    let (dry, wet) = (dry.expect("dry grass caught"), wet.expect("wet grass caught"));
    assert!(!dry_steamed, "dry grass gave off no steam");
    assert!(wet_steamed, "wet grass steamed before it caught");
    assert!(wet > dry + 5, "wet grass caught at tick {wet}, dry at {dry}");
}

/// A pool against a bank of dirt 30 wide.
fn pool_and_bank(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 56..) | (..=7, _) => Some((ROCK, Material::Rock)),
        (8..40, 40..56) => Some((WATER, Material::Water)),
        (40..70, 36..56) => Some((DIRT, Material::Dirt)),
        _ => None,
    }
}

#[test]
fn a_dirt_bank_next_to_a_pool_stays_damp() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(pool_and_bank);
    let pool = count(t, Material::Water, ALL);
    for tick in 0..3000 {
        t.simulate(tick);
    }
    // Where it touches the water it is damp, and the damp has spread into the bank.
    for y in 41..56 {
        assert!(wet(t, 40, y) >= 90, "the bank by the water is damp at row {y}: {}", wet(t, 40, y));
    }
    assert!(wet(t, 44, 50) > 0, "the damp spread into the bank");
    // Damp, not soaked: it is still dirt, and the pool is still there.
    assert_eq!(count(t, Material::Mud, ALL), 0, "no mud");
    assert_eq!(count(t, Material::Water, ALL), pool, "the pool is not drunk from the side");
}

#[test]
fn soaking_and_drying_are_alike_whichever_regions_are_awake() {
    let (mut a, mut b) = (renderer(96, 64), renderer(96, 64));
    for r in [&mut a, &mut b] {
        let t = r.world.create_terrain(96, 64, Vec2::ZERO, 10);
        t.generate_materials(dirt_bed);
        t.paint_material(Vec2::new(30.0, 24.0), 4.0, WATER, Material::Water);
        t.paint_material(Vec2::new(60.0, 24.0), 4.0, WATER, Material::Water);
    }
    let (ta, tb) = (a.world.terrain.as_mut().unwrap(), b.world.terrain.as_mut().unwrap());
    let mut mud = false;
    for tick in 0..800 {
        tb.wake_materials();
        ta.simulate(tick);
        tb.simulate(tick);
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "at tick {tick}");
        mud |= count(ta, Material::Mud, ALL) > 0;
    }
    assert!(mud, "some of it turned to mud on the way");
}

#[derive(Clone)]
struct Muddy;

impl Muddy {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(200_000);
        let t = ctx.world.create_terrain(96, 64, Vec2::ZERO, 10);
        t.generate_materials(dirt_bed);
        Muddy
    }
}

impl Game for Muddy {
    fn update(&mut self, ctx: &mut Ctx) {
        // A trickle of water onto the dirt, now and then.
        if ctx.time.tick % 20 == 0 {
            let x = 20.0 + (ctx.time.tick % 300) as f32 / 5.0;
            ctx.world.terrain.as_mut().unwrap().paint_material(Vec2::new(x, 20.0), 2.0, WATER, Material::Water);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_across_soaking_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Muddy::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert!(count(h.engine.world.terrain.as_ref().unwrap(), Material::Mud, ALL) > 0, "it made mud");
    assert_eq!(h.engine.rewind(&mut ring, 150), Ok(150));
    assert_eq!(h.engine.state_hash(), seen[150]);
    for (tick, expected) in seen.iter().enumerate().skip(151) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
}

#[test]
fn mud_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.5, 0.5, 0.55);
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(pool_and_bank);
    t.paint_material(Vec2::new(60.0, 30.0), 4.0, WATER, Material::Water);
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([120, 130, 150]));
    std::fs::create_dir_all("target/shots/27").unwrap();
    for tick in 0..=600 {
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 30, 120, 600].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/27/mud_{tick:03}.png")).unwrap();
        }
    }
}

#[test]
fn moisture_spreading_through_buried_dirt_is_neither_made_nor_lost() {
    // Dirt sealed in rock, touching neither air nor water, with one soaked patch: the wet
    // only moves about, so the moisture added up over the terrain never changes.
    let (w, h) = (160u32, 96u32);
    let mut hd = World::new();
    let t = hd.create_terrain(w, h, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (8..152, 8..88) => Some((DIRT, Material::Dirt)),
        _ => Some((ROCK, Material::Rock)),
    });
    for y in 40..48 {
        for x in 76..84 {
            t.fields.set(Field::Moisture, x, y, 255);
        }
    }
    let total = |t: &Terrain| (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| wet(t, x, y) as u64).sum::<u64>();
    let before = total(t);
    assert_eq!(before, 64 * 255);
    for tick in 0..4000 {
        t.simulate(tick);
        if tick % 100 == 99 {
            assert_eq!(total(t), before, "after tick {tick}");
        }
    }
    assert_eq!(t.fields.refused(), 0);
}
