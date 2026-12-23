//! Gases (SPEC.md section 13.3): smoke and steam that rise, gather, spill
//! out and thin away; heavy gases that sink and pool; fire that needs air.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use voidlith::sim::{Rewind, StateHash};
use voidlith::world::materials::{MaterialDef, Phase};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const SMOKE: [u8; 4] = [70, 66, 64, 255];
const HEAVY: [u8; 4] = [120, 200, 60, 255];

fn renderer() -> Headless {
    let cfg = GfxConfig { virtual_size: (96, 64), guard: 8, max_sprites: 256, max_particles: 4096, ..Default::default() };
    Headless::new(cfg, 1).unwrap()
}

/// Counts the pixels of a material in a box of terrain coordinates, the far corner excluded.
fn count(t: &Terrain, m: Material, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> usize {
    (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

fn terrain_hash(t: &Terrain) -> u64 {
    let mut hash = StateHash::new();
    t.hash_into(&mut hash);
    hash.finish()
}

/// A room 80 wide with a rock floor at row 60, walls at columns 4 and 84, a ceiling at row
/// 20 with a gap at columns 60 to 63, and a log of wood on the floor.
fn smoky_room(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let (x, y) = (x as i32, y as i32);
    let wall = (x == 4 || x == 84) && y >= 20;
    let ceiling = y == 20 && (4..=84).contains(&x) && !(60..64).contains(&x);
    if y >= 60 || wall || ceiling {
        return Some((ROCK, Material::Rock));
    }
    if (20..36).contains(&x) && (54..60).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    None
}

#[test]
fn smoke_from_a_fire_rises_gathers_under_a_ceiling_and_spills_out_of_a_gap() {
    let mut h = renderer();
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(smoky_room);
    t.fire.smoke = 0.3;
    t.ignite_circle(Vec2::new(28.0, 54.0), 3.0);
    let mut most_under = 0;
    let mut out = 0;
    for tick in 0..900 {
        t.simulate(tick);
        most_under = most_under.max(count(t, Material::Smoke, (5, 21, 84, 26)));
        out = out.max(count(t, Material::Smoke, (0, 0, 96, 20)));
    }
    // Smoke gathered in the rows under the ceiling, and some went out through the gap.
    assert!(most_under > 60, "smoke under the ceiling: {most_under}");
    assert!(out > 10, "smoke above the ceiling: {out}");
    // None ever got into the rock.
    assert_eq!(t.material_at(30, 20), Some(Material::Rock));

    // A picture of it, with the room lit by the fire.
    let mut h = renderer();
    let r = &mut h.renderer;
    r.settings.ambient = Color::linear(0.6, 0.6, 0.6);
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(smoky_room);
    t.fire.smoke = 0.3;
    t.ignite_circle(Vec2::new(28.0, 54.0), 3.0);
    for tick in 0..150 {
        t.simulate(tick);
    }
    h.world.terrain.as_mut().unwrap().generate_back(|_, y| (y > 20).then_some([150, 140, 120]));
    let mut f = r.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    h.render();
    std::fs::create_dir_all("target/shots/25").unwrap();
    h.save_final("target/shots/25/smoke_under_a_ceiling.png").unwrap();
}

#[test]
fn smoke_thins_away_within_its_life_and_steam_bubbles_up_through_water() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    // A cloud of smoke in a closed box, so none can leave: it can only thin away.
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        if x == 0 || x == 95 || y == 0 || y == 63 {
            Some((ROCK, Material::Rock))
        } else if (10..40).contains(&x) && (30..50).contains(&y) {
            Some((SMOKE, Material::Smoke))
        } else if (73..77).contains(&x) && (60..63).contains(&y) {
            Some(([240, 240, 240, 255], Material::Steam))
        } else if (60..90).contains(&x) && (40..63).contains(&y) {
            Some((WATER, Material::Water))
        } else {
            None
        }
    });
    let start = count(t, Material::Smoke, (0, 0, 96, 64));
    assert_eq!(start, 600);
    // Steam at the bottom of the water.
    let water = count(t, Material::Water, (0, 0, 96, 64));
    assert_eq!((count(t, Material::Steam, (0, 0, 96, 64)), water), (12, 30 * 23 - 12));
    let mut seen_above_water = false;
    let mut halfway = 0;
    // Smoke fades with the chance 0.004 a step: half of it is gone in about 170 steps,
    // and ten times its mean life of 250 steps is enough for all of it.
    for tick in 0..2500 {
        t.simulate(tick);
        if tick == 170 {
            halfway = count(t, Material::Smoke, (0, 0, 96, 64));
        }
        seen_above_water |= count(t, Material::Steam, (60, 1, 90, 40)) > 0;
    }
    assert!((200..400).contains(&halfway), "about half left after 170 steps: {halfway}");
    assert_eq!(count(t, Material::Smoke, (0, 0, 96, 64)), 0, "all of it thinned away");
    assert!(seen_above_water, "steam rose out of the water");
    // The water the steam rose through is all still there, and the steam, which does not
    // fade, cooled and condensed back into water.
    assert_eq!(count(t, Material::Steam, (0, 0, 96, 64)), 0);
    assert_eq!(count(t, Material::Water, (0, 0, 96, 64)), water + 12);
}

/// A chamber of rock, 30 by 20 inside, packed with wood but for a gap of air over it; the
/// open one has no roof.
fn chamber(open: bool) -> impl Fn(u32, u32) -> Option<([u8; 4], Material)> {
    move |x, y| {
        let (x, y) = (x as i32, y as i32);
        let wall = x == 10 || x == 41 || y == 41 || (y == 20 && !open);
        if wall && (10..=41).contains(&x) && (20..=41).contains(&y) {
            return Some((ROCK, Material::Rock));
        }
        if (11..41).contains(&x) && (30..41).contains(&y) {
            return Some((WOOD, Material::Wood));
        }
        None
    }
}

fn burn_down(open: bool) -> (usize, usize) {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    t.generate_materials(chamber(open));
    t.fire.smoke = 0.3;
    t.fire.needs_air = true;
    t.ignite_circle(Vec2::new(25.0, 30.0), 2.0);
    for tick in 0..6000 {
        t.simulate(tick);
        if count(t, Material::Fire, (0, 0, 96, 64)) == 0 {
            break;
        }
    }
    (count(t, Material::Wood, (0, 0, 96, 64)), count(t, Material::Fire, (0, 0, 96, 64)))
}

#[test]
fn a_fire_in_a_sealed_chamber_goes_out_with_wood_left_and_an_open_one_burns_it_all() {
    let (sealed_wood, sealed_fire) = burn_down(false);
    let (open_wood, open_fire) = burn_down(true);
    assert_eq!((sealed_fire, open_fire), (0, 0), "both fires are out");
    assert!(sealed_wood > 50, "the sealed fire choked on its smoke and left wood: {sealed_wood}");
    assert_eq!(open_wood, 0, "the open fire burnt all the wood");
}

#[test]
fn a_heavy_gas_pours_down_a_slope_and_pools_in_the_hollow() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    let heavy = t.define_material(MaterialDef::new("heavy gas", Phase::Gas, 60)).unwrap();
    // A slope down to the right from x 10 to 70, a hollow beyond it, and a wall.
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        let ground = if x < 10 { 20 } else if x < 70 { 20 + (x - 10) / 2 } else if x < 90 { 58 } else { 0 };
        (y >= ground || x >= 90).then_some((ROCK, Material::Rock))
    });
    t.paint_material(Vec2::new(10.0, 14.0), 5.0, HEAVY, heavy);
    let poured = count(t, heavy, (0, 0, 96, 64));
    assert!(poured > 50);
    for tick in 0..3000 {
        t.simulate(tick);
    }
    // It is all down in the hollow, none left on the slope, none lost.
    assert_eq!(count(t, heavy, (0, 0, 96, 64)), poured);
    assert_eq!(count(t, heavy, (70, 0, 90, 58)), poured, "all of it in the hollow");
    // It lies at the bottom of the hollow: no gas above the lowest rows it fills.
    let rows = poured.div_ceil(20) as i32 + 1;
    assert_eq!(count(t, heavy, (70, 0, 90, 58 - rows)), 0, "it pooled at the bottom");
}

#[test]
fn a_gas_never_passes_through_a_solid() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, Vec2::ZERO, 10);
    let lasting = t.define_material(MaterialDef::new("lasting smoke", Phase::Gas, 10)).unwrap();
    let heavy = t.define_material(MaterialDef::new("heavy", Phase::Gas, 80)).unwrap();
    // Two closed boxes of rock, one with a rising gas and one with a sinking one.
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        let in_box = |x0: i32| (x0..=x0 + 20).contains(&x) && (20..=40).contains(&y);
        let edge = |x0: i32| in_box(x0) && (x == x0 || x == x0 + 20 || y == 20 || y == 40);
        if edge(10) || edge(50) {
            Some((ROCK, Material::Rock))
        } else if in_box(10) && y > 30 {
            Some((SMOKE, lasting))
        } else if in_box(50) && y < 30 {
            Some((HEAVY, heavy))
        } else {
            None
        }
    });
    let (rising, sinking) = (count(t, lasting, (0, 0, 96, 64)), count(t, heavy, (0, 0, 96, 64)));
    for tick in 0..1500 {
        t.simulate(tick);
    }
    assert_eq!(count(t, lasting, (11, 21, 30, 40)), rising, "the rising gas stayed in its box");
    assert_eq!(count(t, heavy, (51, 21, 70, 40)), sinking, "the sinking gas stayed in its box");
    // And each went to its end of the box.
    assert_eq!(count(t, lasting, (11, 31, 30, 40)), 0);
    assert_eq!(count(t, heavy, (51, 21, 70, 30)), 0);
}

/// A busy scene: a fire making smoke under a roof, a heavy gas on a ledge, water, steam.
fn busy(t: &mut Terrain) {
    let heavy = t.define_material(MaterialDef { fade: 0.002, ..MaterialDef::new("heavy", Phase::Gas, 70) }).unwrap();
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        if y >= 60 || (y == 15 && (10..70).contains(&x)) || x == 80 {
            Some((ROCK, Material::Rock))
        } else if (20..40).contains(&x) && (52..60).contains(&y) {
            Some((WOOD, Material::Wood))
        } else if (50..78).contains(&x) && (50..60).contains(&y) {
            Some((WATER, Material::Water))
        } else if (40..60).contains(&x) && (8..14).contains(&y) {
            Some((HEAVY, heavy))
        } else if (55..60).contains(&x) && (56..60).contains(&y) {
            Some(([240, 240, 240, 255], Material::Steam))
        } else {
            None
        }
    });
    t.fire.smoke = 0.3;
    t.fire.needs_air = true;
    t.ignite_circle(Vec2::new(30.0, 52.0), 2.0);
}

#[test]
fn gases_move_the_same_way_whichever_regions_are_awake() {
    let (mut a, mut b) = (World::new(), World::new());
    busy(a.create_terrain(96, 64, Vec2::ZERO, 10));
    busy(b.create_terrain(96, 64, Vec2::ZERO, 10));
    let (ta, tb) = (a.terrain.as_mut().unwrap(), b.terrain.as_mut().unwrap());
    for tick in 0..600 {
        tb.wake_materials();
        let moved = (ta.simulate(tick), tb.simulate(tick));
        assert_eq!(moved.0, moved.1, "moves at tick {tick}");
        assert_eq!(terrain_hash(ta), terrain_hash(tb), "terrain at tick {tick}");
    }
    assert!(count(ta, Material::Smoke, (0, 0, 96, 64)) > 0, "the scene made smoke");
}

#[derive(Clone)]
struct Busy;

impl Busy {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(400_000);
        busy(ctx.world.create_terrain(96, 64, Vec2::ZERO, 10));
        Busy
    }
}

impl Game for Busy {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn gases_rewind_and_replay_to_the_same_hash() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Busy::init).unwrap();
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 150), Ok(150));
    assert_eq!(h.engine.state_hash(), seen[150]);
    for (tick, expected) in seen.iter().enumerate().skip(151) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {tick}");
    }
}

#[test]
fn a_gas_is_drawn_on_the_share_of_its_pixels_its_opacity_gives() {
    let mut h = renderer();
    let r = &mut h.renderer;
    let t = h.world.create_terrain(96, 64, Vec2::ZERO, 10);
    let fog = t.define_material(MaterialDef { opacity: 0.25, ..MaterialDef::new("fog", Phase::Gas, 30) }).unwrap();
    // Two blocks held still in rock boxes: smoke (opacity 0.5) and fog (0.25).
    t.generate_materials(|x, y| {
        let (x, y) = (x as i32, y as i32);
        let in_box = |x0: i32| (x0..x0 + 34).contains(&x) && (10..54).contains(&y);
        let edge = |x0: i32| in_box(x0) && (x == x0 || x == x0 + 33 || y == 10 || y == 53);
        if edge(8) || edge(52) {
            Some((ROCK, Material::Rock))
        } else if in_box(8) {
            Some((SMOKE, Material::Smoke))
        } else if in_box(52) {
            Some(([220, 220, 240, 255], fog))
        } else {
            None
        }
    });
    t.back_dim = 1.0;
    h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([30, 120, 30]));
    let mut f = r.begin_frame();
    f.camera(Vec2::new(48.0, 32.0));
    h.render();
    std::fs::create_dir_all("target/shots/25").unwrap();
    h.save_final("target/shots/25/smoke_and_fog_by_opacity.png").unwrap();
    let img = h.renderer.read_buffer(BufferView::Albedo);
    let share = |x0: u32, colour: [u8; 3]| {
        let mut n = 0;
        for y in 12..52 {
            for x in x0 + 2..x0 + 30 {
                let i = ((y * img.0 + x) * 4) as usize;
                n += usize::from([img.2[i], img.2[i + 1], img.2[i + 2]] == colour);
            }
        }
        n as f32 / (40.0 * 28.0)
    };
    // The ordered dither is 4 by 4, so the shares come out exact over whole cells.
    assert!((share(8, [SMOKE[0], SMOKE[1], SMOKE[2]]) - 0.5).abs() < 0.02, "smoke share {}", share(8, [SMOKE[0], SMOKE[1], SMOKE[2]]));
    assert!((share(52, [220, 220, 240]) - 0.25).abs() < 0.02, "fog share {}", share(52, [220, 220, 240]));
    // The rest shows the wall.
    assert!((share(8, [30, 120, 30]) - 0.5).abs() < 0.02);
}

/// One pixel of a gas that never thins, followed along its row for 150 steps in a wind of
/// `wind`: a heavy one lying on a floor at row 20, or a light one under a ceiling at row 10.
/// Returns how far it moved in each step.
fn blown_along(sinks: bool, wind: f32) -> Vec<i32> {
    let mut world = World::new();
    let t = world.create_terrain(320, 32, Vec2::ZERO, 10);
    let gas = t.define_material(MaterialDef { fade: 0.0, ..MaterialDef::new("Gas", Phase::Gas, if sinks { 60 } else { 10 }) }).unwrap();
    let row = if sinks { 19 } else { 10 };
    t.generate_materials(|_, y| if (sinks && y > row) || (!sinks && y < row) { Some((ROCK, Material::Rock)) } else { None });
    t.paint_material(Vec2::new(160.5, row as f32 + 0.5), 0.4, HEAVY, gas);
    t.wind = wind;
    let at = |t: &Terrain| (0..320).find(|&x| t.material_at(x, row as i32) == Some(gas)).expect("the gas stays in its row");
    let mut last = at(t);
    (0..150).map(|tick| {
        t.simulate(tick);
        let x = at(t);
        let moved = x - last;
        last = x;
        moved
    }).collect()
}

#[test]
fn a_gas_blown_along_its_row_moves_at_most_a_pixel_a_step_whichever_way_the_step_runs() {
    for sinks in [true, false] {
        for wind in [1.0, -1.0] {
            let moves = blown_along(sinks, wind);
            let gas = if sinks { "sinking" } else { "rising" };
            assert!(moves.iter().all(|m| m.abs() <= 1), "a {gas} gas in a wind of {wind} moved more than a pixel in a step: {moves:?}");
            let travelled: i32 = moves.iter().sum();
            assert!(travelled * wind as i32 > 40, "a {gas} gas went downwind in a wind of {wind}: {travelled}");
            // The step runs one way along the rows on even turns and the other on odd ones;
            // the wind blows it as far on both.
            let share = |parity: usize| moves.iter().skip(parity).step_by(2).filter(|&&m| m != 0).count() as f32 / 75.0;
            assert!((share(0) - share(1)).abs() < 0.2, "a {gas} gas in a wind of {wind} moved in {} of even steps and {} of odd ones", share(0), share(1));
        }
    }
}
