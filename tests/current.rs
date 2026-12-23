//! Electricity (SPEC.md section 13.3): a discharge walks through what
//! conducts, charges and heats it, charge fades, and live surfaces give off arcs.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::Gi;
use voidlith::gfx::particles::ParticleKind;
use voidlith::sim::Rewind;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::current::MAX_DISCHARGE;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const METAL: [u8; 4] = [160, 160, 170, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w, h), guard: 8, max_sprites: 256, max_particles: 2048, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn cells(x0: i32, y0: i32, x1: i32, y1: i32) -> impl Iterator<Item = (i32, i32)> {
    (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)))
}

fn count(t: &Terrain, material: Material) -> usize {
    let (w, h) = t.size();
    cells(0, 0, w as i32, h as i32).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

fn charged(t: &Terrain) -> usize {
    let (w, h) = t.size();
    cells(0, 0, w as i32, h as i32).filter(|&(x, y)| t.charge_at(x, y) > 0).count()
}

/// A pool from x 10 to 50, a second pool two pixels beyond it, a third behind a wall of
/// rock, and a metal rail dipped in the first that runs out over the rock to x 80.
fn pools(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 52..) | (..=9, 30..) | (51 | 52, 30..) | (65..=67, 30..) => Some((ROCK, Material::Rock)),
        (10..51, 40..52) => Some((WATER, Material::Water)),
        (53..65, 40..52) => Some((WATER, Material::Water)),
        (68..90, 40..52) => Some((WATER, Material::Water)),
        _ => None,
    }
}

#[test]
fn a_discharge_into_a_pool_makes_all_of_it_live_strongest_near_the_entry() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (51 | 52, ..=29) => None,
        _ => pools(x, y),
    });
    let reached = t.discharge(Vec2::new(10.5, 40.5), 255);
    assert_eq!(reached, 41 * 12, "every pixel of the first pool");
    assert!(cells(10, 40, 51, 52).all(|(x, y)| t.charge_at(x, y) > 0), "all of it is live");
    assert!(t.charge_at(10, 40) > t.charge_at(50, 51), "strongest near the entry: {} against {}", t.charge_at(10, 40), t.charge_at(50, 51));
    // The pool two pixels off, beyond a wall of rock, and the one behind rock, are dead.
    assert_eq!(cells(53, 40, 90, 52).filter(|&(x, y)| t.charge_at(x, y) > 0).count(), 0);
}

#[test]
fn a_metal_rail_dipped_in_the_pool_carries_the_charge_to_its_far_end() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // The rail dips into the pool at x 40 and runs up and out over the rock to x 80.
    t.generate_materials(|x, y| match (x, y) {
        (40, 30..44) | (40..81, 30) => Some((METAL, Material::Metal)),
        _ => pools(x, y),
    });
    t.discharge(Vec2::new(12.5, 48.5), 200);
    assert!(t.charge_at(80, 30) > 0, "the far end of the rail is live: {}", t.charge_at(80, 30));
    assert!(t.charge_at(40, 31) > t.charge_at(80, 30), "less charge further along");
    // The rail does not touch the third pool's water, which stays dead.
    assert_eq!(cells(68, 40, 90, 52).filter(|&(x, y)| t.charge_at(x, y) > 0).count(), 0);
}

#[test]
fn the_charge_is_gone_30_ticks_after_the_last_discharge() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(pools);
    for tick in 0..60 {
        if tick % 10 == 0 {
            t.discharge(Vec2::new(30.5, 45.5), 255);
        }
        t.simulate(tick);
        assert!(charged(t) > 0, "kept live by discharges, tick {tick}");
    }
    // The last discharge was at tick 50.
    for tick in 60..80 {
        t.simulate(tick);
    }
    assert_eq!(charged(t), 0, "dead 30 ticks after the last discharge");
}

#[test]
fn a_discharge_into_wet_wood_sets_it_alight_and_one_into_dry_rock_does_nothing() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) => Some((ROCK, Material::Rock)),
        (20..40, 44..52) => Some((WOOD, Material::Wood)),
        (60..80, 44..52) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    for (x, y) in cells(20, 44, 40, 52) {
        t.fields.set(Field::Moisture, x, y, 255);
    }
    assert!(t.discharge(Vec2::new(30.5, 44.5), 255) > 0, "wet wood carries current");
    // A trap that fires every five ticks: the heat dries the wood, then sets it alight.
    let mut alight = None;
    for tick in 0..60 {
        if tick % 5 == 4 {
            t.discharge(Vec2::new(30.5, 44.5), 255);
        }
        t.simulate(tick);
        if count(t, Material::Fire) > 0 {
            alight = Some(tick);
            break;
        }
    }
    let alight = alight.expect("the wet wood dried and caught");
    assert!(alight >= 4, "it took more than one discharge: caught at tick {alight}");
    // Dry rock: no current, no charge, nothing changes but a little warmth where it struck.
    let rock = count(t, Material::Rock);
    assert_eq!(t.discharge(Vec2::new(70.5, 44.5), 100), 0);
    assert_eq!(cells(55, 0, 96, 64).filter(|&(x, y)| t.charge_at(x, y) > 0).count(), 0);
    for tick in 20..40 {
        t.simulate(tick);
    }
    assert!(count(t, Material::Rock) >= rock && cells(60, 44, 80, 52).all(|(x, y)| t.material_at(x, y) == Some(Material::Rock)));
}

#[test]
fn a_strong_discharge_into_sand_leaves_glass_where_it_struck() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 52..) => Some((ROCK, Material::Rock)),
        (20..70, 40..52) => Some((SAND, Material::Sand)),
        _ => None,
    });
    assert_eq!(t.discharge(Vec2::new(45.5, 40.5), 255), 0, "sand does not carry current");
    for tick in 0..5 {
        t.simulate(tick);
    }
    assert_eq!(t.material_at(45, 40), Some(Material::Glass), "glass where it struck");
    assert_eq!(count(t, Material::Glass), 1);
    // A weak one does not.
    t.discharge(Vec2::new(30.5, 40.5), 100);
    for tick in 5..10 {
        t.simulate(tick);
    }
    assert_eq!(count(t, Material::Glass), 1);
}

#[test]
fn arcs_show_on_a_live_surface_and_never_more_than_64_in_a_tick() {
    let mut h = World::new();
    let t = h.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(pools);
    t.simulate(0);
    assert!(t.arcs().is_empty(), "none before anything is live");
    t.current.arcs = 1.0;
    t.discharge(Vec2::new(30.5, 45.5), 255);
    t.simulate(1);
    let arcs = t.arcs().to_vec();
    assert!(!arcs.is_empty() && arcs.len() <= 64, "{} arcs", arcs.len());
    // Each just above a live pixel of the first pool's surface.
    for a in &arcs {
        let (x, y) = (a.pos.x.floor() as i32, (a.pos.y + 0.5) as i32);
        assert!(y == 40 && (10..51).contains(&x), "an arc at {:?}", a.pos);
    }
    // A wide, live surface would give more than 64 at full chance: they stop at 64.
    let mut h = World::new();
    let t = h.create_terrain(256, 64, Vec2::ZERO, 10);
    t.generate_materials(|_, y| match y {
        52.. => Some((ROCK, Material::Rock)),
        40.. => Some((WATER, Material::Water)),
        _ => None,
    });
    t.current.arcs = 1.0;
    t.discharge(Vec2::new(5.5, 45.5), 255);
    t.simulate(0);
    assert_eq!(t.arcs().len(), 64);
}

#[test]
fn a_walk_stops_at_65536_pixels_and_is_counted() {
    let mut world = World::new();
    let t = world.create_terrain(320, 260, Vec2::ZERO, 10);
    t.set_field_capacity(1024);
    t.generate_materials(|_, y| (y >= 20).then_some((WATER, Material::Water)));
    assert!(count(t, Material::Water) > MAX_DISCHARGE);
    assert_eq!(t.cut_discharges(), 0);
    let reached = t.discharge(Vec2::new(160.5, 140.5), 255);
    assert!(reached <= MAX_DISCHARGE, "{reached} pixels");
    assert_eq!(t.cut_discharges(), 1);
}

#[derive(Clone)]
struct Trap;

impl Trap {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(200_000);
        ctx.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(pools);
        Trap
    }
}

impl Game for Trap {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.sim.time.tick % 25 == 0 {
            ctx.sim.world.terrain.as_mut().unwrap().discharge(Vec2::new(20.5 + (ctx.sim.time.tick % 7) as f32, 44.5), 255);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_across_discharges_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Trap::init).unwrap();
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 90), Ok(90));
    assert_eq!(h.engine.state_hash(), seen[90]);
    for (tick, expected) in seen.iter().enumerate().skip(91) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
}

#[test]
fn arcs_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.06, 0.06, 0.08);
    r.settings.gi = Gi::radiance_cascades();
    r.particles.set_kind(5, ParticleKind { gravity: 0.02, bounce: 0.0, emissive: 1.0, fade_ticks: 4.0, collide: false, layer: 20, ..Default::default() });
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (40, 30..44) | (40..81, 30) => Some((METAL, Material::Metal)),
        _ => pools(x, y),
    });
    (t.current.arcs, t.current.arc_kind) = (0.3, 5);
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([100, 105, 120]));
    std::fs::create_dir_all("target/shots/28").unwrap();
    for tick in 0..=40 {
        if tick % 8 == 0 {
            h.world.terrain.as_mut().unwrap().discharge(Vec2::new(14.5, 46.5), 255);
        }
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        h.renderer.sim_steps = 1;
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        h.render();
        if [1, 20, 40].contains(&tick) {
            h.save_final(format!("target/shots/28/arcs_{tick:02}.png")).unwrap();
        }
    }
}
