//! Time bubbles over the terrain's materials (SPEC.md section 13.3): each
//! region of 16 by 16 pixels takes as many steps of its own in a tick as the rate at its
//! middle gives, so sand falls slowly and fire burns slowly in a slow bubble, and nothing
//! moves, burns or warms in a frozen one.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::bubbles::BubbleShape;
use voidlith::world::fields::Field;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const FLAME: [u8; 4] = [255, 128, 32, 64];

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 512, max_particles: 2048, ..Default::default() };
    cfg
}

/// A terrain drawn with letters, one row a string: `#` rock, `s` sand, `w` water, `t` wood,
/// `f` fire; anything else is empty.
fn letters<'a>(world: &'a mut World, w: u32, h: u32, rows: &[String]) -> &'a mut Terrain {
    let terrain = world.create_terrain(w, h, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| match rows.get(y as usize).and_then(|row| row.as_bytes().get(x as usize)) {
        Some(b'#') => Some((ROCK, Material::Rock)),
        Some(b's') => Some((SAND, Material::Sand)),
        Some(b'w') => Some((WATER, Material::Water)),
        Some(b't') => Some((WOOD, Material::Wood)),
        Some(b'f') => Some((FLAME, Material::Fire)),
        _ => None,
    });
    terrain
}

fn count(t: &Terrain, m: Material, x0: i32, x1: i32, h: i32) -> usize {
    (0..h).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

fn t<G: Game>(h: &HeadlessGame<G>) -> &Terrain {
    h.engine.world.terrain.as_ref().unwrap()
}

/// The lowest row holding sand in columns `x0..x1`, and the highest.
fn sand_rows(t: &Terrain, x0: i32, x1: i32, h: i32) -> (i32, i32) {
    let rows: Vec<i32> = (0..h).filter(|&y| (x0..x1).any(|x| t.material_at(x, y) == Some(Material::Sand))).collect();
    (*rows.last().unwrap(), rows[0])
}

/// Two shafts of rock 16 pixels wide, each with a block of sand at the top: the left one in
/// the open, the right one inside a bubble at 0.25.
#[derive(Clone)]
struct Shafts;

const SHAFT_H: u32 = 96;

impl Shafts {
    fn init(ctx: &mut Ctx) -> Self {
        let rows: Vec<String> = (0..SHAFT_H)
            .map(|y| {
                (0..64)
                    .map(|x| match (x, y) {
                        (_, y) if y + 1 == SHAFT_H => '#',
                        (16..=31, _) | (48..=63, _) => '#',
                        (4..=11, 0..=7) | (36..=43, 0..=7) => 's',
                        _ => '.',
                    })
                    .collect()
            })
            .collect();
        letters(&mut ctx.sim.world, 64, SHAFT_H, &rows);
        assert!(ctx.time.bubble(1, BubbleShape::rect(Vec2::new(32.0, 0.0), Vec2::new(48.0, SHAFT_H as f32)), 0.25));
        Shafts
    }
}

impl Game for Shafts {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn sand_falls_and_piles_four_times_slower_in_a_quarter_bubble() {
    let mut h = HeadlessGame::new(&config(), 1, Shafts::init).unwrap();
    for _ in 0..40 {
        h.engine.tick();
    }
    let (open, slow) = (sand_rows(t(&h), 0, 16, SHAFT_H as i32), sand_rows(t(&h), 32, 48, SHAFT_H as i32));
    // The block began on rows 0 to 7. In 40 ticks the open one fell 40 pixels, the slow one 10.
    assert_eq!((open, slow), ((47, 40), (17, 10)), "lowest and highest row of sand, open and slow");
    assert_eq!(count(t(&h), Material::Sand, 32, 48, SHAFT_H as i32), 64, "nothing is lost");
    // The tick at which each pile last changed.
    let (mut open_rest, mut slow_rest) = (0, 0);
    let mut last = (Vec::new(), Vec::new());
    for tick in 40..2000 {
        h.engine.tick();
        let now = |x0| (0..SHAFT_H as i32).flat_map(|y| (x0..x0 + 16).map(move |x| (x, y))).filter(|&(x, y)| t(&h).material_at(x, y) == Some(Material::Sand)).collect::<Vec<_>>();
        let (a, b) = (now(0), now(32));
        if a != last.0 {
            open_rest = tick;
        }
        if b != last.1 {
            slow_rest = tick;
        }
        last = (a, b);
    }
    let ratio = (slow_rest + 1) as f32 / (open_rest + 1) as f32;
    println!("the open pile rested at tick {open_rest}, the slow one at {slow_rest}");
    assert!((3.6..=4.4).contains(&ratio), "the open pile came to rest at tick {open_rest}, the slow one at {slow_rest}");
    assert_eq!(sand_rows(t(&h), 32, 48, SHAFT_H as i32).0, SHAFT_H as i32 - 2, "it lies on the floor");
}

/// A strip of wood alight at its left end, once in the open and once in a frozen bubble.
#[derive(Clone)]
struct Strips;

impl Strips {
    fn init(ctx: &mut Ctx) -> Self {
        let rows: Vec<String> = (0..48)
            .map(|y| {
                (0..96)
                    .map(|x| match (x, y) {
                        (_, 40..) => '#',
                        (8..=9, 32..=39) | (56..=57, 32..=39) => 'f',
                        (10..=40, 32..=39) | (58..=88, 32..=39) => 't',
                        _ => '.',
                    })
                    .collect()
            })
            .collect();
        letters(&mut ctx.sim.world, 96, 48, &rows);
        assert!(ctx.time.bubble(1, BubbleShape::rect(Vec2::new(48.0, 0.0), Vec2::new(96.0, 48.0)), 0.0));
        Strips
    }
}

impl Game for Strips {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn fire_in_a_frozen_bubble_neither_spreads_nor_burns_out() {
    let mut h = HeadlessGame::new(&config(), 1, Strips::init).unwrap();
    let still = |h: &HeadlessGame<Strips>| (0..48).flat_map(|y| (48..96).map(move |x| (x, y))).map(|(x, y)| (t(h).material_at(x, y), t(h).fields.get(Field::Heat, x, y))).collect::<Vec<_>>();
    let before = still(&h);
    assert_eq!((count(t(&h), Material::Fire, 48, 96, 48), count(t(&h), Material::Wood, 48, 96, 48)), (16, 248));
    for _ in 0..600 {
        h.engine.tick();
    }
    // In the open the fire ran along the wood and burnt it away.
    let (fire, wood) = (count(t(&h), Material::Fire, 0, 48, 48), count(t(&h), Material::Wood, 0, 48, 48));
    assert!(wood < 200 && fire + wood < 240, "the open strip burns: {fire} flames, {wood} wood");
    // In the frozen bubble every pixel and its heat is as it was.
    assert!(still(&h) == before, "nothing in the frozen bubble changed");
    // When the bubble goes, the fire there takes hold.
    assert!(h.engine.time.pop_bubble(1));
    for _ in 0..300 {
        h.engine.tick();
    }
    assert!(count(t(&h), Material::Wood, 48, 96, 48) < 248, "the strip burns once time runs again");
}

/// Sand, water and a fire on wood, under a slow rectangle, a fast circle and a frozen one,
/// with a bubble that moves: for the replay test.
#[derive(Clone)]
struct Mixed {
    tick: u32,
}

impl Mixed {
    fn init(ctx: &mut Ctx) -> Self {
        let rows: Vec<String> = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| match (x, y) {
                        (_, 60..) | (0..=1, _) | (126.., _) => '#',
                        (10..=30, 2..=12) | (70..=84, 0..=10) => 's',
                        (40..=60, 4..=14) | (96..=120, 2..=8) => 'w',
                        (20..=50, 50..=59) => 't',
                        (18..=19, 50..=59) => 'f',
                        (60..=80, 40..=41) => '#',
                        _ => '.',
                    })
                    .collect()
            })
            .collect();
        letters(&mut ctx.sim.world, 128, 64, &rows);
        ctx.world.keep_edits(400_000);
        ctx.world.terrain.as_mut().unwrap().fire.smoke = 0.05;
        ctx.time.bubble(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(48.0, 64.0)), 0.5);
        ctx.time.bubble(2, BubbleShape::circle(Vec2::new(100.0, 30.0), 24.0), 2.7);
        Mixed { tick: 0 }
    }
}

impl Game for Mixed {
    fn update(&mut self, ctx: &mut Ctx) {
        self.tick += 1;
        // A frozen bubble that drifts right across the water and sand.
        let x = 30.0 + self.tick as f32 * 0.5;
        ctx.time.bubble(3, BubbleShape::circle(Vec2::new(x, 20.0), 12.0), 0.0);
        if self.tick == 120 {
            ctx.time.pop_bubble(2);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn materials_under_bubbles_replay_exactly() {
    let run = || {
        let mut h = HeadlessGame::new(&config(), 1, Mixed::init).unwrap();
        (0..200)
            .map(|_| {
                h.engine.tick();
                h.engine.state_hash()
            })
            .collect::<Vec<_>>()
    };
    let first = run();
    assert_eq!(first, run(), "two runs from the start agree at every tick");
    // From a snapshot: back to tick 60, and on again, through the bubble moving and the fast
    // one going.
    let mut h = HeadlessGame::new(&config(), 1, Mixed::init).unwrap();
    for _ in 0..60 {
        h.engine.tick();
    }
    let snap = h.engine.snapshot();
    let ahead: Vec<u64> = (0..140)
        .map(|_| {
            h.engine.tick();
            h.engine.state_hash()
        })
        .collect();
    assert_eq!(ahead[..], first[60..], "a game that took a snapshot plays on the same");
    h.engine.restore(&snap).unwrap();
    for (i, want) in ahead.iter().enumerate() {
        h.engine.tick();
        assert_eq!(h.engine.state_hash(), *want, "after the restore, tick {}", 61 + i);
    }
}

/// Two sand falls and two fires, the right half inside a bubble at 0.25, for pictures under
/// target/shots/64e.
#[derive(Clone)]
struct Falls;

const SLOW_FROM: f32 = 80.0;

impl Falls {
    fn init(ctx: &mut Ctx) -> Self {
        let rows: Vec<String> = (0..90)
            .map(|y| {
                (0..160)
                    .map(|x| match (x, y) {
                        (_, 84..) => '#',
                        // A ledge for each fall to pour from.
                        (14..=30, 20..=21) | (94..=110, 20..=21) => '#',
                        // A pile of wood, alight at its foot.
                        (50..=66, 74..=83) | (130..=146, 74..=83) => 't',
                        (48..=49, 74..=83) | (128..=129, 74..=83) => 'f',
                        _ => '.',
                    })
                    .collect()
            })
            .collect();
        let t = letters(&mut ctx.sim.world, 160, 90, &rows);
        t.fire.smoke = 0.08;
        ctx.time.bubble(1, BubbleShape::rect(Vec2::new(SLOW_FROM, 0.0), Vec2::new(160.0, 90.0)), 0.25);
        Falls
    }
}

impl Game for Falls {
    fn update(&mut self, ctx: &mut Ctx) {
        let t = ctx.world.terrain.as_mut().unwrap();
        for x in [30.0, 110.0] {
            t.paint_material(Vec2::new(x + 1.5, 18.5), 1.0, SAND, Material::Sand);
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
        let edge = Color::rgb8(90, 110, 200);
        for y in (0..90).step_by(3) {
            f.sprite(Sprite::WHITE, Vec2::new(SLOW_FROM, y as f32)).tint(edge).unlit().layer(12);
        }
    }
}

#[test]
fn pictures_of_sand_and_smoke_slowed_in_a_bubble() {
    let mut h = HeadlessGame::new(&config(), 4, Falls::init).unwrap();
    let dir = "target/shots/64e";
    std::fs::create_dir_all(dir).unwrap();
    for frame in 1..=240 {
        h.step();
        if frame % 60 == 0 {
            h.save_output(format!("{dir}/falls_{frame:03}.png")).unwrap();
        }
    }
    let t = h.engine.world.terrain.as_ref().unwrap();
    // The open stream reached the ground long ago; the slow one, poured as fast, lags far behind.
    let pile = |x0: i32| count(t, Material::Sand, x0, x0 + 30, 84);
    let (open, slow) = (pile(18), pile(98));
    assert!(open > 0 && slow > 0, "both falls hold sand");
    let lowest = |x0| sand_rows(t, x0, x0 + 30, 84).0;
    assert!(lowest(18) == 83 && lowest(98) < 83, "the open fall lies on the ground, the slow one is still on its way: {} {}", lowest(18), lowest(98));
    // The fire in the open has burnt more of its wood than the slow one.
    let wood = |x0| count(t, Material::Wood, x0, x0 + 20, 84);
    assert!(wood(48) < wood(128), "{} {}", wood(48), wood(128));
}
