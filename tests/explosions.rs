//! Explosions, powder and thrown matter (SPEC.md section 13.3).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const POWDER: [u8; 4] = [58, 56, 62, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];

fn renderer(w: u32, h: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (w, h),
        guard: 8,
        max_sprites: 8192,
        max_particles: 1024,
        ..Default::default()
    };
    Headless::new(cfg, 1).unwrap()
}

fn count(t: &Terrain, material: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(material)).count()
}

const ALL: (i32, i32, i32, i32) = (0, 0, 96, 64);

/// Runs the terrain until nothing is in the air and nothing moves, or `ticks` have passed.
/// Returns the tick it came to rest at.
fn settle(t: &mut Terrain, from: u64, ticks: u64) -> u64 {
    for tick in from..from + ticks {
        t.simulate(tick);
        if t.flying().is_empty() && t.awake_regions() == 0 {
            return tick;
        }
    }
    panic!("still moving after {ticks} ticks: {} in the air", t.flying().len());
}

/// No pixel of the material hangs over empty space.
fn resting(t: &Terrain, material: Material) -> bool {
    (0..64).all(|y| (0..96).all(|x| t.material_at(x, y) != Some(material) || y == 63 || t.pixel(x, y + 1).is_some_and(|p| p[3] != 0)))
}

/// A bank of sand against the left edge, on a floor of rock.
fn sand_bank(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (0..40, 28..56) => Some((SAND, Material::Sand)),
        _ => None,
    }
}

#[test]
fn a_blast_in_a_sand_bank_throws_sand_that_lands_and_piles_again_and_none_goes_missing() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(sand_bank);
    let sand = count(t, Material::Sand, ALL);
    let mut debris = 0;
    let thrown = t.explode(Vec2::new(12.0, 34.0), 6.0, 0, |_| debris += 1);
    assert!(thrown > 80, "it threw the sand it carved: {thrown}");
    assert_eq!(debris, 0, "sand is thrown, not reported as debris");
    assert_eq!(t.flying().len(), thrown as usize);
    assert_eq!(count(t, Material::Sand, ALL), sand - thrown as usize, "the hole is empty");
    t.simulate(0);
    assert!(!t.flying().is_empty(), "it is in the air");
    settle(t, 1, 2000);
    let (now, lost) = (count(t, Material::Sand, ALL), t.thrown_lost() as usize);
    assert_eq!(now + lost, sand, "every grain is back in the terrain ({now}) or lost off the edge ({lost})");
    assert!(lost > 0 && lost < thrown as usize / 2, "some flew off the left edge, most landed: {lost}");
    assert!(count(t, Material::Sand, (40, 0, 96, 56)) > 5, "some landed beyond the bank");
    assert!(resting(t, Material::Sand), "and piled again: no grain hangs in the air");
}

/// Water in a basin with a low wall on its right, and ground beyond it.
fn pool(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 56..) | (0..4, _) | (44..48, 40..) => Some((ROCK, Material::Rock)),
        (4..44, 42..56) => Some((WATER, Material::Water)),
        _ => None,
    }
}

#[test]
fn water_thrown_out_of_a_pool_lands_as_water_and_flows() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(pool);
    let water = count(t, Material::Water, ALL);
    let thrown = t.explode(Vec2::new(38.0, 44.0), 5.0, 0, |_| {});
    assert!(thrown > 30, "it threw water: {thrown}");
    settle(t, 0, 4000);
    let (now, lost) = (count(t, Material::Water, ALL), t.thrown_lost() as usize);
    assert_eq!(now + lost, water, "all the water is back ({now}) or lost off the edge ({lost})");
    let outside = count(t, Material::Water, (48, 0, 96, 56));
    assert!(outside > 5, "some landed over the wall: {outside} pixels");
    assert!(resting(t, Material::Water), "the water that landed flowed down to rest");
    // It flowed: over the wall it lies one deep on the floor, not in a heap where it fell.
    let deepest = (48..96).map(|x| count(t, Material::Water, (x, 0, x + 1, 56))).max().unwrap();
    assert!(deepest <= 2, "spread out on the floor, at most {deepest} deep");
}

/// A trail of powder on a floor of rock, from x 6 to 90.
fn trail(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 50..) => Some((ROCK, Material::Rock)),
        (6..90, 48..50) => Some((POWDER, Material::Powder)),
        _ => None,
    }
}

#[test]
fn a_trail_of_powder_burns_as_a_chain_of_blasts() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(trail);
    let powder = count(t, Material::Powder, ALL);
    assert!(t.ignite_circle(Vec2::new(7.0, 49.0), 1.5) > 0, "powder can be lit");
    // Where the furthest blast so far was, tick by tick.
    let (mut blasts, mut front, mut reached) = (0, 0.0f32, Vec::new());
    for tick in 0..200 {
        t.simulate(tick);
        for b in t.blasts() {
            assert_eq!(b.radius, 2.5);
            blasts += 1;
            front = front.max(b.pos.x);
        }
        reached.push(front);
    }
    assert!(blasts >= 10, "a chain of blasts, not one: {blasts}");
    assert!(front > 84.0, "it ran to the far end: the last blast at x {front}");
    // It ran along the trail, not all at once.
    let when = |x: f32| reached.iter().position(|&f| f >= x).unwrap();
    assert!(
        when(10.0) < when(45.0) && when(45.0) < when(84.0),
        "in order along the trail: {} {} {}",
        when(10.0),
        when(45.0),
        when(84.0)
    );
    assert!(when(84.0) >= 5, "over several ticks");
    let left = count(t, Material::Powder, (0, 44, 96, 50));
    assert!(left * 4 < powder, "little of the trail is left: {left} of {powder}");
}

#[test]
fn a_blast_throws_a_share_of_rock_reports_the_rest_leaves_bedrock_and_lights_wood() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Bedrock)),
        (40..56, 40..56) => Some((ROCK, Material::Rock)),
        (56..62, 40..56) => Some((WOOD, Material::Wood)),
        _ => None,
    });
    let mut debris = 0;
    let thrown = t.explode(Vec2::new(48.0, 52.0), 6.0, 120, |_| debris += 1);
    assert!(thrown > 0 && debris > thrown, "some rock thrown ({thrown}), most reported ({debris})");
    assert_eq!(count(t, Material::Bedrock, ALL), 96 * 8, "bedrock stays");
    for tick in 0..20 {
        t.simulate(tick);
    }
    assert!(count(t, Material::Fire, ALL) > 0, "the wood beside the blast caught");
}

#[test]
fn thrown_lava_lands_molten() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) | (0..4, _) | (44..48, 46..) => Some((ROCK, Material::Rock)),
        (4..44, 48..56) => Some(([240, 100, 30, 255], Material::Lava)),
        _ => None,
    });
    assert!(t.explode(Vec2::new(38.0, 49.0), 4.0, 0, |_| {}) > 10);
    let mut tick = 0;
    while !t.flying().is_empty() {
        t.simulate(tick);
        tick += 1;
    }
    let landed: Vec<(i32, i32)> = (0..56).flat_map(|y| (48..96).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Lava)).collect();
    assert!(landed.len() > 2, "lava landed over the wall and is still lava: {} pixels", landed.len());
    // Hot: it cools from there, and crusts as lava does, rather than being lava at the
    // ambient heat.
    for &(x, y) in &landed {
        assert!(t.fields.get(Field::Heat, x, y) > 110, "the lava at {x}, {y} is molten: heat {}", t.fields.get(Field::Heat, x, y));
    }
}

/// A game that sets off a blast in a sand bank beside a pool, and a trail of powder.
#[derive(Clone)]
struct Quarry;

fn quarry(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 56..) => Some((ROCK, Material::Rock)),
        (0..30, 30..56) => Some((SAND, Material::Sand)),
        (30..60, 44..56) => Some((WATER, Material::Water)),
        (60..92, 54..56) => Some((POWDER, Material::Powder)),
        _ => None,
    }
}

impl Quarry {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(200_000);
        ctx.world.create_terrain(96, 64, Vec2::ZERO, 10).generate_materials(quarry);
        Quarry
    }
}

impl Game for Quarry {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 20 {
            let t = ctx.world.terrain.as_mut().unwrap();
            t.explode(Vec2::new(26.0, 33.0), 6.0, 60, |_| {});
            t.ignite_circle(Vec2::new(61.0, 55.0), 1.5);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn flying_pixels_are_in_the_snapshot_and_a_rewind_across_a_blast_replays_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig {
        virtual_size: (64, 36),
        guard: 8,
        max_sprites: 8192,
        max_particles: 1024,
        ..Default::default()
    };
    let (mut a, mut b) = (HeadlessGame::new(&cfg, 1, Quarry::init).unwrap(), HeadlessGame::new(&cfg, 1, Quarry::init).unwrap());
    let mut ring = Rewind::new(200);
    let (mut seen, mut in_air) = (Vec::new(), Vec::new());
    for _ in 0..150 {
        a.engine.record(&mut ring);
        seen.push(a.engine.state_hash());
        in_air.push(a.engine.world.terrain.as_ref().unwrap().flying().len());
        a.step();
        b.step();
        assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "two runs alike");
    }
    // Back to a tick with pixels in the air, and on again.
    let back = (25..150).find(|&i| in_air[i] > 20).expect("something in the air after the blast");
    assert_eq!(a.engine.rewind(&mut ring, back as u64), Ok(back as u64));
    assert_eq!(a.engine.state_hash(), seen[back]);
    assert_eq!(a.engine.world.terrain.as_ref().unwrap().flying().len(), in_air[back], "what was in the air came back");
    for (i, expected) in seen.iter().enumerate().skip(back + 1) {
        a.step();
        assert_eq!(a.engine.state_hash(), *expected, "at tick {i}");
    }
    // And back to before the blast.
    assert_eq!(a.engine.rewind(&mut ring, 10), Ok(10));
    assert!(a.engine.world.terrain.as_ref().unwrap().flying().is_empty());
    for (i, expected) in seen.iter().enumerate().skip(11) {
        a.step();
        assert_eq!(a.engine.state_hash(), *expected, "after the second rewind, at tick {i}");
    }
}

#[test]
fn a_blast_in_pictures() {
    let mut h = renderer(96, 64);
    let r = &mut h.renderer;
    r.settings.lighting = true;
    r.settings.ambient = Color::linear(0.5, 0.5, 0.55);
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(quarry);
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([110, 115, 130]));
    std::fs::create_dir_all("target/shots/31").unwrap();
    for tick in 0..=300 {
        if tick == 1 {
            let t = h.world.terrain.as_mut().unwrap();
            t.explode(Vec2::new(26.0, 33.0), 6.0, 60, |_| {});
            t.ignite_circle(Vec2::new(61.0, 55.0), 1.5);
        }
        h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
        if [0, 6, 14, 300].contains(&tick) {
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            h.render();
            h.save_final(format!("target/shots/31/blast_{tick:03}.png")).unwrap();
        }
    }
}

/// A block of 64 grains of sand blown up in the air, and then, before the next tick, every
/// grain in the air buried in a disc of `filler` painted round it. Returns the sand in the
/// terrain and the grains lost after one tick.
fn buried_in_flight(filler: Material, colour: [u8; 4]) -> (usize, u64) {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Bedrock)),
        (44..52, 30..38) => Some((SAND, Material::Sand)),
        _ => None,
    });
    assert_eq!(t.explode(Vec2::new(48.0, 34.0), 6.0, 0, |_| {}), 64, "the blast threw every grain");
    let places: Vec<Vec2> = t.flying().iter().map(|p| p.pos).collect();
    for pos in places {
        t.paint_material(pos, 3.0, colour, filler);
    }
    t.simulate(0);
    assert!(t.flying().is_empty(), "every grain came down at once in what was round it");
    (count(t, Material::Sand, ALL), t.thrown_lost())
}

#[test]
fn a_thrown_grain_whose_way_is_filled_comes_up_through_water_but_never_through_rock() {
    let (sand, lost) = buried_in_flight(Material::Water, WATER);
    assert_eq!((sand, lost), (64, 0), "a grain buried in water lands above it");
    let (sand, lost) = buried_in_flight(Material::Rock, ROCK);
    assert_eq!((sand, lost), (0, 64), "a grain buried in rock is lost, not put down on the far side of the rock");
}

#[test]
fn detonating_powder_is_consumed_and_does_not_throw_itself_into_a_loop() {
    // A single pixel of powder on bedrock: once lit, it must detonate once and vanish,
    // not be thrown into the air by its own blast to land on the hot bedrock and detonate again.
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Bedrock)),
        (48, 55) => Some((POWDER, Material::Powder)),
        _ => None,
    });
    assert_eq!(t.ignite_circle(Vec2::new(48.0, 55.0), 1.5), 1);
    let mut blasts = 0;
    for tick in 0..300 {
        t.simulate(tick);
        blasts += t.blasts().len();
        if tick == 0 {
            assert!(t.flying().is_empty(), "the detonating pixel must be consumed, not thrown: {:?}", t.flying());
        }
    }
    assert_eq!(blasts, 1, "one pixel of powder must detonate once, not {blasts} times");
    assert_eq!(count(t, Material::Powder, ALL), 0, "detonated powder must be gone from the terrain");
    assert!(t.flying().is_empty(), "nothing left in the air");

    // A cluster of powder on bedrock: every grain can detonate at most once, and none stays looping.
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 56..) => Some((ROCK, Material::Bedrock)),
        (44..52, 52..56) => Some((POWDER, Material::Powder)),
        _ => None,
    });
    let initial = count(t, Material::Powder, ALL);
    assert!(t.explode(Vec2::new(48.0, 54.0), 6.0, 100, |_| {}) > 0);
    let mut total_blasts = 0;
    let mut late_blasts = 0;
    for tick in 0..600 {
        t.simulate(tick);
        total_blasts += t.blasts().len();
        if tick >= 300 {
            late_blasts += t.blasts().len();
        }
    }
    assert!(total_blasts <= initial, "at most one blast per grain ({initial}), got {total_blasts}");
    assert_eq!(late_blasts, 0, "powder blasts must stop once the grains are spent, not keep firing ({late_blasts})");
    assert!(t.flying().is_empty(), "no powder still bouncing in the air after 600 ticks");
}
