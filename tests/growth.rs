//! Growth (SPEC.md section 13.3): grass grows on damp dirt open to the
//! air and spreads along the surface, at a cost fixed per tick.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;
use voidlith::world::growth::GROWTH_REGIONS;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const DIRT: [u8; 4] = [110, 80, 55, 255];
const GRASS: [u8; 4] = [70, 150, 50, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig { virtual_size: (w.min(320), h.min(180)), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

/// Keeps the dirt from x0 to x1, rows 39 to 52, damp but short of mud: rain, as far as
/// growth is concerned.
fn water_the_ground(t: &mut Terrain, x0: i32, x1: i32) {
    for y in 39..52 {
        for x in x0..x1 {
            if t.material_at(x, y) == Some(Material::Dirt) || t.material_at(x, y) == Some(Material::Grass) {
                t.fields.set(Field::Moisture, x, y, 80);
            }
        }
    }
}

/// A bed of dirt from x 8 to 88, rows 40 to 52, on rock.
fn bed(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 52..) => Some((ROCK, Material::Rock)),
        (8..88, 40..52) => Some((DIRT, Material::Dirt)),
        _ => None,
    }
}

#[test]
fn grass_grows_on_damp_dirt_with_air_above_and_spreads_along_the_surface() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // One pixel of grass planted in the middle of the surface.
    t.generate_materials(|x, y| if (x, y) == (48, 40) { Some((GRASS, Material::Grass)) } else { bed(x, y) });
    let mut first_run = 0;
    for tick in 0..3000 {
        water_the_ground(t, 8, 88);
        t.simulate(tick);
        if tick == 299 {
            // The unbroken run of grass through the planted pixel.
            let run = |dx: i32| (1..40).take_while(|&d| t.material_at(48 + d * dx, 40) == Some(Material::Grass)).count();
            first_run = 1 + run(1) + run(-1);
        }
    }
    assert!(first_run >= 5, "it spread along the surface from the planted pixel: a run of {first_run} after 300 ticks");
    let grass = count(t, Material::Grass, (0, 0, 96, 64));
    assert!(grass >= 60, "most of the 80 pixels of surface are grass after 3,000 ticks: {grass}");
    assert_eq!(count(t, Material::Grass, (0, 41, 96, 64)), 0, "only on the surface");
}

#[test]
fn dry_dirt_and_dirt_under_a_roof_stay_bare() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // Dry dirt on the left; on the right, past a wall of rock so the wet cannot spread
    // to the left, damp dirt under a roof of rock that touches it.
    t.generate_materials(|x, y| match (x, y) {
        (50..88, 39) | (48 | 49, 39..52) => Some((ROCK, Material::Rock)),
        _ => bed(x, y),
    });
    for tick in 0..3000 {
        water_the_ground(t, 50, 88);
        t.simulate(tick);
    }
    assert_eq!(count(t, Material::Grass, (0, 0, 96, 64)), 0, "nothing grew");
}

#[test]
fn burnt_ground_grows_back_when_damp() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A field of grass on dirt.
    t.generate_materials(|x, y| match (x, y) {
        (8..88, 39) => Some((GRASS, Material::Grass)),
        _ => bed(x, y),
    });
    assert!(t.ignite_circle(Vec2::new(9.0, 39.5), 1.5) > 0);
    let mut burnt_out = None;
    for tick in 0..400 {
        t.simulate(tick);
        if count(t, Material::Grass, (0, 0, 96, 64)) + count(t, Material::BurningGrass, (0, 0, 96, 64)) == 0 {
            burnt_out = Some(tick);
            break;
        }
    }
    let burnt_out = burnt_out.expect("the field burnt away");
    // Rain on the burnt ground.
    for tick in burnt_out + 1..burnt_out + 4000 {
        water_the_ground(t, 8, 88);
        t.simulate(tick);
    }
    let regrown = count(t, Material::Grass, (0, 40, 96, 41));
    assert!(regrown >= 40, "grass grew back on the burnt ground: {regrown} of 80");
}

#[test]
fn growth_looks_at_as_many_pixels_every_tick_in_a_small_world_and_a_large_one() {
    let per_tick = GROWTH_REGIONS * 16 * 16;
    for (w, h) in [(96, 64), (1024, 1024)] {
        let mut r = World::new();
        let t = r.create_terrain(w, h, Vec2::ZERO, 10);
        t.generate_materials(|_, y| (y >= h - 12).then_some((DIRT, Material::Dirt)));
        for tick in 0..50 {
            t.simulate(tick);
            assert_eq!(t.growth_looked_at(), per_tick, "a terrain of {w} by {h}, tick {tick}");
        }
    }
    // A terrain with nothing that grows looks at nothing.
    let mut r = World::new();
    let t = r.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate(|_, y| (y >= 52).then_some(ROCK));
    t.simulate(0);
    assert_eq!(t.growth_looked_at(), 0);
}

#[derive(Clone)]
struct Meadow;

impl Meadow {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(100_000);
        ctx.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(bed);
        Meadow
    }
}

impl Game for Meadow {
    fn update(&mut self, ctx: &mut Ctx) {
        water_the_ground(ctx.world.terrain.as_mut().unwrap(), 8, 88);
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn growth_is_the_same_every_run_and_replays_after_a_rewind() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let (mut a, mut b) = (HeadlessGame::new(&cfg, 1, Meadow::init).unwrap(), HeadlessGame::new(&cfg, 1, Meadow::init).unwrap());
    for _ in 0..600 {
        a.step();
        b.step();
    }
    assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "two runs alike");
    assert!(count(a.engine.world.terrain.as_ref().unwrap(), Material::Grass, (0, 0, 96, 64)) > 0, "something grew");
    let mut ring = Rewind::new(400);
    let mut seen = Vec::new();
    for _ in 0..400 {
        a.engine.record(&mut ring);
        seen.push(a.engine.state_hash());
        a.step();
    }
    assert_eq!(a.engine.rewind(&mut ring, 800), Ok(800));
    assert_eq!(a.engine.state_hash(), seen[200]);
    for (i, expected) in seen.iter().enumerate().skip(201) {
        a.step();
        assert_eq!(a.engine.state_hash(), *expected, "at tick {}", 600 + i);
    }
}

#[test]
fn a_meadow_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.6, 0.6, 0.65);
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (50..88, 39) => Some((ROCK, Material::Rock)),
        _ => bed(x, y),
    });
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([140, 170, 200]));
    std::fs::create_dir_all("target/shots/29").unwrap();
    for tick in 0..=3000 {
        water_the_ground(h.world.terrain.as_mut().unwrap(), 8, 88);
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 1000, 3000].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/29/meadow_{tick:04}.png")).unwrap();
        }
    }
}
