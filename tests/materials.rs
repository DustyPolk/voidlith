//! Materials that move (SPEC.md section 13.3): sand, water
//! and fire on the terrain's own pixels, simulated on the CPU once a tick.

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::{BufferView, Gi};
use voidlith::gfx::particles::ParticleKind;
use voidlith::sim::StateHash;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::fields::Field;
use voidlith::world::materials::{MaterialDef, Phase};

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Empty::init).unwrap()
}

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const FLAME: [u8; 4] = [255, 128, 32, 64];

/// A terrain of `w` by `h` pixels drawn with letters, one row a string: `#` is rock, `s`
/// is sand, `w` is water, anything else is empty. Rows left out at the bottom are empty.
fn terrain<'a>(world: &'a mut World, w: u32, height: u32, rows: &[&str]) -> &'a mut Terrain {
    let terrain = world.create_terrain(w, height, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| match rows.get(y as usize).and_then(|row| row.as_bytes().get(x as usize)) {
        Some(b'#') => Some((ROCK, Material::Rock)),
        Some(b's') => Some((SAND, Material::Sand)),
        Some(b'w') => Some((WATER, Material::Water)),
        Some(b't') => Some((WOOD, Material::Wood)),
        Some(b'f') => Some((FLAME, Material::Fire)),
        Some(b'B') => Some((ROCK, Material::Bedrock)),
        _ => None,
    });
    terrain
}

/// The terrain as letters again, cut to the rows and columns asked for.
fn picture(terrain: &Terrain, w: i32, h: i32) -> Vec<String> {
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| match terrain.material_at(x, y) {
                    Some(Material::Rock) => '#',
                    Some(Material::Sand) => 's',
                    Some(Material::Water) => 'w',
                    Some(Material::Wood) => 't',
                    Some(Material::Fire) => 'f',
                    Some(Material::Bedrock) => 'B',
                    Some(_) => '?',
                    None => '.',
                })
                .collect()
        })
        .collect()
}

/// One number for the whole terrain: every pixel and what it is made of.
fn terrain_hash(world: &World) -> u64 {
    let mut hash = StateHash::new();
    world.terrain.as_ref().unwrap().hash_into(&mut hash);
    hash.finish()
}

/// Runs the simulation until nothing is awake, and returns how many ticks that took.
fn settle(terrain: &mut Terrain) -> u64 {
    for tick in 0..10_000 {
        if terrain.awake_regions() == 0 {
            return tick;
        }
        terrain.simulate(tick);
    }
    panic!("the sand never came to rest");
}

#[test]
fn a_grain_of_sand_falls_a_pixel_a_tick_and_rests_on_what_is_below() {
    let mut world = World::new();
    let t = terrain(&mut world, 32, 32, &["", "..s.....s", "", "", "", "", ".......###", "", "", ""]);
    // Two grains: one over a rock five pixels down, one over nothing but the terrain's floor.
    assert_eq!((t.material_at(2, 1), t.material_at(8, 6), t.material_at(5, 5)), (Some(Material::Sand), Some(Material::Rock), None));
    for tick in 0..4 {
        assert_eq!(t.simulate(tick), 2, "both grains move in tick {tick}");
        assert_eq!((t.material_at(2, 2 + tick as i32), t.material_at(8, 2 + tick as i32)), (Some(Material::Sand), Some(Material::Sand)));
        assert!(t.material_at(2, 1 + tick as i32).is_none(), "a grain leaves nothing behind");
    }
    // The one over the rock has landed. It is solid ground now, in its own colour.
    assert_eq!(t.simulate(4), 1);
    assert_eq!((t.material_at(8, 5), t.pixel(8, 5), t.solid_at(8, 5)), (Some(Material::Sand), Some(SAND), true));
    // The other falls to the last row of the terrain, and then nothing is left to do.
    let ticks = settle(t);
    assert_eq!((t.material_at(2, 31), ticks, t.awake_regions()), (Some(Material::Sand), 26, 0));
    assert_eq!(t.simulate(1000), 0);

    // Faster sand: three pixels a tick.
    let t = terrain(&mut world, 32, 32, &["", "..s"]);
    t.material_steps = 3;
    assert_eq!((t.simulate(0), t.material_at(2, 4)), (3, Some(Material::Sand)));
    // Rock never moves, and a terrain of rock alone is never looked at.
    let t = terrain(&mut world, 32, 32, &["..#", "", "#####"]);
    assert_eq!((t.awake_regions(), t.simulate(0), t.material_at(2, 0)), (0, 0, Some(Material::Rock)));
}

#[test]
fn sand_piles_up_no_steeper_than_one_in_one() {
    let mut world = World::new();
    // A column of sand four wide and fifty high, standing in the air over a floor.
    let rows: Vec<String> = (0..64).map(|y| if y < 50 { format!("{}ssss", ".".repeat(46)) } else if y == 63 { "#".repeat(96) } else { String::new() }).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let t = terrain(&mut world, 96, 64, &rows);
    settle(t);
    let grains = |t: &Terrain| (0..64).flat_map(|y| (0..96).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Sand)).count();
    assert_eq!(grains(t), 200, "no grain is lost and none is made");
    // How high the pile stands in each column.
    let heights: Vec<i32> = (0..96).map(|x| (0..63).filter(|&y| t.material_at(x, y).is_some()).count() as i32).collect();
    assert!(heights.windows(2).all(|pair| (pair[0] - pair[1]).abs() <= 1), "a step of more than one pixel: {heights:?}");
    // No grain hangs in the air, and no hole is left inside the pile.
    for x in 0..96 {
        assert!((0..63).all(|y| t.material_at(x, y).is_none() || t.material_at(x, y + 1).is_some()), "a gap in column {x}");
    }
    // The pile is a hill under where the column stood, as wide to one side as to the other, give or take a grain.
    let (left, right) = (heights.iter().position(|&height| height > 0).unwrap() as i32, heights.iter().rposition(|&height| height > 0).unwrap() as i32);
    let peak = *heights.iter().max().unwrap();
    assert!((12..=16).contains(&peak), "a pile of 200 grains is about 14 high: {peak}");
    assert!(((47.5 - left as f32) - (right as f32 - 47.5)).abs() <= 3.0, "from {left} to {right}");
}

#[test]
fn sand_runs_through_a_hole_but_not_through_a_corner() {
    let mut world = World::new();
    let t = terrain(
        &mut world,
        32,
        32,
        &[
            "#sss#....#sss#",
            "#sss#....#sss#",
            "#sss#....#sss#",
            "##.##....###.#",
            ".........##.##",
            "",
            "",
            "################",
        ],
    );
    settle(t);
    let seen = picture(t, 14, 8);
    // On the left a hopper with a hole one pixel wide in its floor: all nine grains ran
    // out through it and lie on the ground below.
    assert!(seen[..4].iter().all(|row| !row[..5].contains('s')), "{seen:#?}");
    assert_eq!(seen[4..7].iter().map(|row| row[..9].matches('s').count()).sum::<usize>(), 9, "{seen:#?}");
    // On the right the hole leads only to a gap between two rocks that touch at a
    // corner. Sand does not squeeze through there: one grain sits in the hole and the
    // rest stay in the hopper.
    assert_eq!(seen[..4].iter().map(|row| row[9..].matches('s').count()).sum::<usize>(), 9, "{seen:#?}");
    assert_eq!(&seen[3][9..], "###s#", "{seen:#?}");
}

#[test]
fn sand_falls_when_what_holds_it_is_dug_away_and_rock_can_be_loosened() {
    let mut world = World::new();
    let t = terrain(&mut world, 48, 32, &["", "", "...#ssssssss#", "...##########", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "####################"]);
    // At rest in its tray: after one look, nothing is awake.
    assert_eq!((settle(t), picture(t, 14, 3)[2].as_str()), (1, "...#ssssssss#."));
    // A hole dug in the shelf under it: the sand above the hole falls, and the sand
    // beside the hole slides in after it. The rock that is left stays in the air.
    t.carve_circle(Vec2::new(8.0, 4.0), 1.2, |_| {});
    assert!(t.awake_regions() > 0, "digging wakes what is above");
    settle(t);
    let seen = picture(t, 14, 21);
    assert!(seen[19].contains('s') && !seen[2].contains("ssssssss"), "{seen:#?}");
    assert!(seen[3].starts_with("...###") && seen[3].ends_with("###."), "the rest of the tray did not fall: {seen:#?}");
    let fallen = seen[4..20].iter().map(|row| row.matches('s').count()).sum::<usize>();
    assert!(fallen >= 3 && fallen + seen[..4].iter().map(|row| row.matches('s').count()).sum::<usize>() == 8, "{seen:#?}");

    // `loosen_circle` turns rock into sand where it is, and it falls: the whole shelf.
    let loosened = t.loosen_circle(Vec2::new(8.0, 3.5), 10.0);
    assert!(loosened >= 4, "{loosened}");
    settle(t);
    let seen = picture(t, 14, 21);
    assert!(seen[..4].iter().all(|row| !row.contains(['s', '#'])), "nothing is left up there: {seen:#?}");
    // `paint_material` pours sand into empty space.
    t.paint_material(Vec2::new(30.0, 5.0), 3.0, SAND, Material::Sand);
    assert_eq!(t.material_at(30, 5), Some(Material::Sand));
    settle(t);
    // It falls past the end of the ground to the last row of the terrain.
    assert!(t.material_at(30, 5).is_none() && t.material_at(30, 31) == Some(Material::Sand));
}

#[test]
fn the_same_terrain_moves_the_same_way_whichever_regions_are_awake() {
    // The same heap of sand in two games. In one, every region is looked at every tick;
    // in the other, only those the simulation keeps awake. What happens must not differ.
    let rows: Vec<String> = (0..80).map(|y| if y < 40 { (0..120).map(|x| if (x * 7 + y * 13) % 5 < 2 { 's' } else { '.' }).collect() } else if y == 60 { "###########.......####....#####".repeat(4) } else { String::new() }).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let (mut lazy, mut eager) = (World::new(), World::new());
    terrain(&mut lazy, 128, 96, &rows);
    terrain(&mut eager, 128, 96, &rows);
    for tick in 0..200 {
        let (a, b) = (lazy.terrain.as_mut().unwrap(), eager.terrain.as_mut().unwrap());
        b.wake_materials();
        assert_eq!(a.simulate(tick), b.simulate(tick), "tick {tick}");
        assert_eq!(terrain_hash(&lazy), terrain_hash(&eager), "tick {tick}");
    }
    let t = lazy.terrain.as_mut().unwrap();
    assert_eq!(t.awake_regions(), 0, "it has all come to rest");
    // The engine's own tick does the same thing, and a second run is the same again.
    let mut again = game();
    terrain(&mut again.engine.world, 128, 96, &rows);
    for _ in 0..200 {
        again.engine.tick();
    }
    assert_eq!(terrain_hash(&again.engine.world), terrain_hash(&lazy));
}

#[test]
fn falling_sand_is_undone_by_a_rewind_and_falls_the_same_way_again() {
    let mut h = game();
    h.engine.world.keep_edits(1 << 16);
    let rows: Vec<String> = (0..40).map(|y| if y < 20 { (0..64).map(|x| if (x + y) % 3 == 0 { 's' } else { '.' }).collect() } else if y == 39 { "#".repeat(64) } else { String::new() }).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    terrain(&mut h.engine.world, 64, 48, &rows);
    // The engine moves the sand, a pixel a tick.
    let start = h.engine.state_hash();
    for _ in 0..10 {
        h.engine.tick();
    }
    assert_ne!(h.engine.state_hash(), start);
    let (saved, at_ten) = (h.engine.snapshot(), h.engine.state_hash());
    let mut seen = Vec::new();
    for _ in 0..60 {
        h.engine.tick();
        seen.push(h.engine.state_hash());
    }
    assert!(seen.windows(2).take(15).all(|pair| pair[0] != pair[1]), "the sand is still falling");
    // Back to tick ten: every grain is where it was.
    h.engine.restore(&saved).unwrap();
    assert_eq!((h.engine.time.tick, h.engine.state_hash()), (10, at_ten));
    // And forward again: the same fall, tick for tick.
    for (tick, &hash) in seen.iter().enumerate() {
        h.engine.tick();
        assert_eq!(h.engine.state_hash(), hash, "tick {}", 11 + tick);
    }
    assert_eq!(h.engine.world.terrain.as_ref().unwrap().awake_regions(), 0);

    // With too small a log the fall cannot be taken back, and the engine says so.
    h.engine.world.keep_edits(64);
    terrain(&mut h.engine.world, 64, 48, &rows);
    let saved = h.engine.snapshot();
    for _ in 0..10 {
        h.engine.tick();
    }
    assert!(h.engine.restore(&saved).unwrap_err().contains("keep_edits"));
}

#[test]
fn a_hundred_thousand_grains_can_be_falling_at_once() {
    // Every other pixel of the top 400 rows of a terrain 512 wide is a grain: 102,400 of
    // them, with 600 empty rows to fall through.
    let mut world = World::new();
    let t = world.create_terrain(512, 1024, Vec2::ZERO, 10);
    t.generate_materials(|x, y| (y < 400 && (x + y) % 2 == 0).then_some((SAND, Material::Sand)));
    for tick in 0..100 {
        assert_eq!(t.simulate(tick), 102_400, "tick {tick}");
    }
    assert_eq!(t.material_at(0, 100), Some(Material::Sand));
    assert!(t.material_at(0, 98).is_none() && t.awake_regions() > 0);
}

/// How many pixels of a kind a picture holds.
fn count(seen: &[String], letter: char) -> usize {
    seen.iter().map(|row| row.matches(letter).count()).sum()
}

#[test]
fn water_falls_spreads_and_comes_to_rest_with_a_level_surface() {
    let mut world = World::new();
    // A basin 40 wide with a rock in it, and a block of water held up at its left end.
    let mut rows: Vec<String> = (0..24).map(|y| format!("#{}#", if y < 12 { "wwwwwwww................................" } else { "........................................" })).collect();
    rows[23] = "#".repeat(42);
    rows[22] = format!("#{}###{}#", ".".repeat(20), ".".repeat(17));
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let t = terrain(&mut world, 48, 24, &rows);
    assert_eq!(count(&picture(t, 42, 24), 'w'), 96);
    // The first tick: the bottom of the block spreads out, the rest comes down behind it.
    assert!(t.simulate(0) > 0);
    let ticks = settle(t);
    let seen = picture(t, 42, 24);
    assert_eq!((count(&seen, 'w'), count(&seen, '#')), (96, 42 + 3 + 2 * 23), "no water is lost and no rock moved: {seen:#?}");
    // Level: 96 pixels of water in a basin 40 wide, less the 3 the rock takes up, fill
    // two rows and most of a third. No column of water stands more than a pixel higher
    // than any other, and no pixel of water has air under it.
    let depths: Vec<usize> = (1..41).map(|x| seen.iter().filter(|row| row.as_bytes()[x] == b'w').count()).collect();
    let (least, most) = (*depths[..20].iter().chain(&depths[23..]).min().unwrap(), *depths.iter().max().unwrap());
    assert!(most - least <= 1 && most == 3, "depths {depths:?}");
    assert_eq!(seen[20].matches('w').count() + seen[21].matches('w').count() + seen[22].matches('w').count(), 96, "{seen:#?}");
    assert!(seen[21][1..41].chars().all(|c| c == 'w') && seen[22].matches('w').count() == 37, "the lower rows are full: {seen:#?}");
    assert!(ticks < 400 && t.awake_regions() == 0, "it came to rest after {ticks} ticks");
    assert_eq!(t.simulate(9999), 0);
}

#[test]
fn water_runs_through_a_gap_and_stops_where_it_can_fall_no_further() {
    let mut world = World::new();
    let t = terrain(
        &mut world,
        32,
        16,
        &[
            "#wwwwwwww#",
            "#wwwwwwww#",
            "#wwwwwwww#",
            "####.#####",
            "",
            "",
            "#........#....#",
            "#........#....#",
            "#........ ....#",
            "###############",
        ],
    );
    settle(t);
    let seen = picture(t, 16, 10);
    // A tank with a hole one pixel wide in its floor: all 24 pixels ran out through it.
    assert_eq!(count(&seen[..4], 'w'), 0, "{seen:#?}");
    // Below, a trough with a wall across it and a gap at the wall's foot. The water lies
    // on both sides of the wall: it ran through the gap along the floor.
    assert_eq!(count(&seen, 'w'), 24, "{seen:#?}");
    assert!(seen[8][1..14].chars().all(|c| c == 'w'), "the floor of both sides is covered: {seen:#?}");
    assert!(seen[8][10..14].matches('w').count() == 4 && seen[7][1..9].matches('w').count() == 8, "{seen:#?}");
    // It does not climb: beyond the gap it rises no higher than the gap. Water here has
    // no pressure, so two vessels joined at the bottom do not come to one level.
    assert_eq!(count(&seen[..8], 'w') - seen[..8].iter().map(|row| row[..9].matches('w').count()).sum::<usize>(), 0, "{seen:#?}");
}

#[test]
fn sand_sinks_in_water_and_water_is_not_solid() {
    let mut h = game();
    let t = terrain(&mut h.engine.world, 32, 16, &["#...ss...#", "#...ss...#", "#...ss...#", "#........#", "#wwwwwwww#", "#wwwwwwww#", "#wwwwwwww#", "#wwwwwwww#", "##########", "##########", "##########"]);
    // Water is drawn and can be asked about, but nothing stands on it.
    assert_eq!((t.material_at(3, 5), t.liquid_at(3, 5), t.solid_at(3, 5), t.pixel(3, 5)), (Some(Material::Water), true, false, Some([40, 110, 220, 1])));
    assert!(t.liquid(Vec2::new(3.5, 5.5)) && !t.liquid(Vec2::new(3.5, 3.5)) && !t.liquid(Vec2::new(0.5, 5.5)));
    assert!(!t.overlaps(Vec2::new(2.0, 4.0), Vec2::new(8.0, 8.0)) && t.raycast(Vec2::new(4.5, 0.5), Vec2::new(4.5, 7.5)) == Some(Vec2::new(4.5, 0.5)));
    assert!(t.solid_at(4, 0) && t.solid_at(0, 5));
    settle(t);
    let seen = picture(t, 10, 9);
    // The six grains lie on the bottom, in a heap, and the water they pushed aside is above them.
    assert_eq!((count(&seen, 's'), count(&seen, 'w')), (6, 32), "{seen:#?}");
    assert!(count(&seen[6..8], 's') == 6 && count(&seen[..3], 'w') == 0, "{seen:#?}");
    assert!(seen[3].contains('.') && seen[4..8].iter().all(|row| !row.contains('.')), "the water stands higher by the room the sand took: {seen:#?}");

    // Digging leaves water alone, and it runs into the hole, which here does not go
    // through the floor. Scorching does not touch it.
    let mut dug = 0;
    t.carve_circle(Vec2::new(5.0, 8.5), 1.2, |_| dug += 1);
    assert!(dug > 0 && count(&picture(t, 10, 9), 'w') == 32);
    t.scorch_circle(Vec2::new(5.0, 5.0), 3.0, 1.0);
    assert_eq!(t.pixel(1, 4).unwrap()[..3], WATER[..3]);
    settle(t);
    let after = picture(t, 10, 9);
    assert!(after[8].contains(['w', 's']), "something ran into the hole: {after:#?}");
    // Poured water is water whatever solidity it was asked for with.
    t.paint_material(Vec2::new(20.0, 3.0), 2.0, WATER, Material::Water);
    assert_eq!(t.pixel(20, 3), Some([40, 110, 220, 1]));

    // An actor falls through water and lands on the rock under it.
    let mut h = game();
    terrain(&mut h.engine.world, 32, 16, &["", "", "", "", "#wwwwwwww#", "#wwwwwwww#", "#wwwwwwww#", "#wwwwwwww#", "##########"]);
    let actor = h.engine.actors.spawn(Actor { half_width: 1.0, height: 2.0, ignores_liquid: true, ..Actor::at(Vec2::new(5.0, 2.0)) }).unwrap();
    for _ in 0..90 {
        h.engine.tick();
    }
    let at = h.engine.actors.get(actor).unwrap();
    assert!(at.on_ground && (at.pos.y - 8.0).abs() < 0.01, "it stands on the bottom, at {}", at.pos.y);
    assert!(!h.engine.world.solid_point(Vec2::new(5.5, 6.5)) && h.engine.world.solid_point(Vec2::new(5.5, 8.5)));
}

#[test]
fn water_and_sand_together_move_the_same_way_whichever_regions_are_awake_and_rewind() {
    // Sand and water raining into a row of basins with holes in them.
    let rows: Vec<String> = (0..96)
        .map(|y| match y {
            0..30 => (0..256).map(|x| match (x * 7 + y * 13) % 11 { 0..3 => 'w', 3 => 's', _ => '.' }).collect(),
            60 => "####....######.########...#####.".repeat(8),
            80..82 => "#..............................#".repeat(8),
            82 => "################.###############".repeat(8),
            95 => "#".repeat(256),
            _ => String::new(),
        })
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let (mut lazy, mut eager) = (game(), game());
    lazy.engine.world.keep_edits(1 << 20);
    terrain(&mut lazy.engine.world, 256, 96, &rows);
    terrain(&mut eager.engine.world, 256, 96, &rows);
    let saved = lazy.engine.snapshot();
    let mut seen = Vec::new();
    for tick in 0..300 {
        eager.engine.world.terrain.as_mut().unwrap().wake_materials();
        eager.engine.tick();
        lazy.engine.tick();
        assert_eq!(terrain_hash(&lazy.engine.world), terrain_hash(&eager.engine.world), "tick {tick}");
        seen.push(terrain_hash(&lazy.engine.world));
    }
    assert!(seen[..100].windows(2).all(|pair| pair[0] != pair[1]), "it is on the move for a good while");
    // Back to the start, and the same again.
    lazy.engine.restore(&saved).unwrap();
    for (tick, &hash) in seen.iter().enumerate() {
        lazy.engine.tick();
        assert_eq!(terrain_hash(&lazy.engine.world), hash, "tick {tick} of the second time");
    }
}

#[test]
fn water_is_drawn_and_lets_light_through() {
    // A lamp on the left of a room with a back wall, and a column in the middle of it:
    // of rock the first time, of water the second.
    let room = |column: Material| {
        let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
        let mut h = Headless::new(cfg, 1).unwrap();
        let r = &mut h.renderer;
        r.settings.lighting = true;
        r.settings.liquid_waves = 0.0;
        r.settings.ambient = Color::linear(0.02, 0.02, 0.02);
        let t = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            (30..34, 8..28) if column == Material::Water => Some((WATER, column)),
            (30..34, 8..28) => Some((ROCK, column)),
            // A pool with sand in it, to be looked at.
            (40..60, 32..35) => Some((WATER, Material::Water)),
            (46..52, 30..32) => Some((SAND, Material::Sand)),
            (_, 35..) | (39 | 60, 31..) => Some((ROCK, Material::Rock)),
            _ => None,
        });
        t.back_dim = 1.0;
        h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([200, 200, 200]));
        let mut f = r.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.light(Light::point(Vec2::new(16.0, 18.0), 60.0).shadow(Shadow::Hard));
        h.render();
        h
    };
    let px = |img: &(u32, u32, Vec<u8>), x: u32, y: u32| {
        let i = ((y * img.0 + x) * 4) as usize;
        [img.2[i] as u32, img.2[i + 1] as u32, img.2[i + 2] as u32]
    };
    let (rock, water) = (room(Material::Rock), room(Material::Water));
    let (dark, lit) = (rock.renderer.read_final(), water.renderer.read_final());
    std::fs::create_dir_all("target/shots/19b").unwrap();
    rock.save_final("target/shots/19b/column_of_rock.png").unwrap();
    water.save_final("target/shots/19b/column_of_water.png").unwrap();

    // Straight behind the column: rock leaves it dark, water does not.
    let behind = |img| px(img, 44, 18).iter().sum::<u32>();
    assert!(behind(&lit) > behind(&dark) * 4, "behind water {} and behind rock {}", behind(&lit), behind(&dark));
    // The water itself is drawn, blue over the wall behind it, and is no occluder: the
    // material buffer's green is what casts shadows.
    let r = &water.renderer;
    let colour = px(&r.read_buffer(BufferView::Albedo), 32, 18);
    assert!(colour[2] > colour[0] + 40 && colour[2] > 100, "{colour:?}");
    assert_eq!(px(&r.read_buffer(BufferView::Material), 32, 18)[1], 0);
    assert_eq!(px(&rock.renderer.read_buffer(BufferView::Material), 32, 18)[1], 255);
    // Its top row is lighter than the rows under it, so that a surface can be seen.
    let albedo = r.read_buffer(BufferView::Albedo);
    assert!(px(&albedo, 45, 32).iter().sum::<u32>() > px(&albedo, 45, 33).iter().sum::<u32>() + 30);
    assert_eq!(px(&albedo, 45, 33), px(&albedo, 45, 34));
}

#[test]
fn deep_water_runs_out_faster_than_shallow_and_falls_by_the_edge() {
    // Two tanks 20 wide on a long floor, each with a gap one pixel high at the foot of
    // its wall: the water in one is 4 deep, in the other 24.
    let run_out = |deep: usize| {
        let mut world = World::new();
        let rows: Vec<String> = (0..32).map(|y| if y == 31 { "#".repeat(200) } else { format!("#{}{}", if y >= 31 - deep { "w".repeat(20) } else { ".".repeat(20) }, if y < 30 { "#" } else { "." }) }).collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let t = terrain(&mut world, 200, 32, &rows);
        for tick in 0..20 {
            t.simulate(tick);
        }
        picture(t, 200, 32)[30][21..].matches('w').count()
    };
    let (shallow, deep) = (run_out(4), run_out(24));
    assert!(shallow >= 10 && deep >= shallow * 3, "{shallow} pixels ran out of the shallow tank and {deep} out of the deep one");

    // Water let go on a shelf comes down by the shelf's edge: it does not shoot out level.
    let mut world = World::new();
    let rows: Vec<String> = (0..48).map(|y| match y { 0..12 => format!("#{}", "w".repeat(30)), 12 => "#".repeat(31), 47 => "#".repeat(120), _ => "#".to_string() }).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let t = terrain(&mut world, 120, 48, &rows);
    for tick in 0..30 {
        t.simulate(tick);
        let seen = picture(t, 120, 47);
        let furthest = seen.iter().filter_map(|row| row.rfind('w')).max().unwrap();
        assert!(furthest < 31 + 16, "tick {tick}: water as far out as column {furthest}: {seen:#?}");
    }
    assert!(count(&picture(t, 120, 47)[13..], 'w') > 60, "it is coming down");
    settle(t);
    let seen = picture(t, 120, 48);
    // All of it lies on the floor, 119 pixels wide: three rows full and three pixels over.
    assert_eq!((count(&seen, 'w'), count(&seen[44..47], 'w'), count(&seen[43..44], 'w')), (360, 357, 3), "{seen:#?}");
}

#[test]
fn fire_spreads_over_wood_burns_it_away_and_leaves_rock_alone() {
    let mut world = World::new();
    // A beam of wood 40 long and 3 thick on a rock floor, with a second beam two empty
    // pixels beyond its end.
    let beam = format!("#{}..{}#", "t".repeat(40), "t".repeat(8));
    let floor = "#".repeat(52);
    let t = terrain(&mut world, 64, 16, &["", "", "", "", &beam, &beam, &beam, &floor]);
    // Nothing burns until something is lit, and a terrain of rock and wood comes to rest.
    assert_eq!((settle(t), count(&picture(t, 52, 8), 't')), (1, 144));

    // Rock does not catch fire. Wood does: the lit pixels are fire, solid, and glow.
    assert_eq!(t.ignite_circle(Vec2::new(10.0, 7.5), 0.6), 0);
    let lit = t.ignite_circle(Vec2::new(1.5, 5.5), 2.0);
    assert!(lit >= 6 && count(&picture(t, 52, 8), 'f') == lit as usize, "{lit} pixels lit");
    let pixel = t.pixel(1, 5).unwrap();
    assert!(t.material_at(1, 5) == Some(Material::Fire) && t.solid_at(1, 5) && pixel[3] == 63 && t.fire.colours.contains(&[pixel[0], pixel[1], pixel[2]]), "{pixel:?}");

    // It moves along the beam, a band of fire with burnt-out space behind it.
    let mut front = Vec::new();
    for tick in 0..120 {
        t.simulate(tick);
        front.push(picture(t, 52, 8).iter().filter_map(|row| row[..41].rfind('f')).max().unwrap_or(0));
    }
    assert!(front.windows(2).all(|pair| pair[1] + 1 >= pair[0]), "the front does not fall back: {front:?}");
    assert!(front[119] > front[20] + 8 && front[20] > 3, "{front:?}");
    let seen = picture(t, 52, 8);
    assert!(seen[5].starts_with("#.") && count(&seen, 'f') > 6 && count(&seen, 't') < 130, "{seen:#?}");

    // In the end the whole beam is gone, the rock is as it was, and the beam across the
    // gap never caught: fire does not cross empty pixels.
    let ticks = settle(t);
    let seen = picture(t, 52, 8);
    assert_eq!((count(&seen, 'f'), count(&seen, 't'), count(&seen, '#')), (0, 24, 52 + 6), "{seen:#?}");
    assert!(seen[4..7].iter().all(|row| row[1..43] == ".".repeat(42) && row[43..51] == *"tttttttt"), "{seen:#?}");
    assert!((200..3000).contains(&ticks) && t.awake_regions() == 0, "it burnt for {ticks} more ticks");
    assert_eq!(t.simulate(99_999), 0);
}

#[test]
fn fire_climbs_faster_than_it_goes_down_and_drops_what_rests_on_it() {
    let mut world = World::new();
    // A post of wood 3 wide and 81 high, lit in the middle.
    let rows: Vec<String> = (0..96).map(|y| if y < 81 { "...ttt".to_string() } else { "#########".to_string() }).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let t = terrain(&mut world, 16, 96, &rows);
    assert!(t.ignite_circle(Vec2::new(4.5, 40.5), 1.6) > 0);
    for tick in 0..40 {
        t.simulate(tick);
    }
    let seen = picture(t, 9, 81);
    let burnt = |row: &String| row.contains('f') || !row.contains('t');
    let (top, bottom) = (seen.iter().position(burnt).unwrap(), seen.iter().rposition(burnt).unwrap());
    assert!(40 - top >= bottom - 40 + 5, "after 40 ticks fire is {} rows up and {} rows down", 40 - top, bottom - 40);

    // Sand on a wooden shelf comes down when the shelf has burnt away.
    let mut world = World::new();
    let t = terrain(&mut world, 16, 16, &["#..ssss..#", "#..ssss..#", "#tttttttt#", "#tttttttt#", "#........#", "#........#", "##########"]);
    settle(t);
    assert_eq!(count(&picture(t, 10, 7)[..2], 's'), 8);
    t.ignite_circle(Vec2::new(1.5, 3.0), 1.2);
    settle(t);
    let seen = picture(t, 10, 7);
    assert_eq!((count(&seen, 't'), count(&seen, 'f'), count(&seen[4..6], 's')), (0, 0, 8), "{seen:#?}");
}

#[test]
fn water_puts_fire_out_and_leaves_char() {
    let mut world = World::new();
    // A plank under a rock roof, with water standing against its far end.
    let t = terrain(&mut world, 16, 8, &["#########w#", "#ttttttttw#", "###########"]);
    t.ignite_circle(Vec2::new(1.5, 1.5), 0.6);
    assert_eq!(t.material_at(1, 1), Some(Material::Fire));
    settle(t);
    // The plank burnt up to where the water had soaked it (wood soaks, and water
    // beside it keeps it damp): the damp wood by the water never dried enough to catch,
    // and the water is all still there.
    let seen = picture(t, 11, 3);
    assert_eq!(seen[1], "#......ttw#", "{seen:#?}");
    assert!(t.fields.get(Field::Moisture, 8, 1) >= 90, "the wood by the water is damp");
    assert_eq!(count(&seen, 'w'), 2, "{seen:#?}");

    // Water poured on a fire puts out what it touches, and char does not catch again.
    let mut world = World::new();
    let t = terrain(&mut world, 16, 8, &["", "", "#tttttttt#", "#tttttttt#", "##########"]);
    t.ignite_circle(Vec2::new(5.0, 2.5), 0.8);
    let lit = count(&picture(t, 10, 5), 'f');
    assert!(lit >= 2);
    t.paint_material(Vec2::new(5.0, 1.0), 1.5, WATER, Material::Water);
    t.simulate(0);
    let seen = picture(t, 10, 5);
    assert!(seen[2][4..6] == *"##" && t.pixel(4, 2).unwrap()[..3] == [38, 32, 30], "what the water lies on is out: {seen:#?}");
    assert_eq!(t.ignite_circle(Vec2::new(5.0, 2.5), 0.8), 0, "char is not wood");
}

#[test]
fn fire_moves_the_same_way_whichever_regions_are_awake_and_rewinds() {
    const TICKS: u64 = 700;
    // A wooden frame with sand and water on it, lit at one corner.
    let rows: Vec<String> = (0..64)
        .map(|y| match y {
            10..14 => (0..128).map(|x| match x % 16 { 2..8 => 's', 10..14 => 'w', _ => '.' }).collect(),
            14..18 => "t".repeat(128),
            18..50 => (0..128).map(|x| if x % 8 < 2 { 't' } else { '.' }).collect(),
            50..52 => "t".repeat(128),
            63 => "#".repeat(128),
            _ => String::new(),
        })
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let (mut lazy, mut eager) = (game(), game());
    lazy.engine.world.keep_edits(1 << 20);
    for h in [&mut lazy, &mut eager] {
        terrain(&mut h.engine.world, 128, 64, &rows).ignite_circle(Vec2::new(1.0, 51.0), 2.0);
    }
    let saved = lazy.engine.snapshot();
    let mut seen = Vec::new();
    for tick in 0..TICKS {
        eager.engine.world.terrain.as_mut().unwrap().wake_materials();
        eager.engine.tick();
        lazy.engine.tick();
        assert_eq!(terrain_hash(&lazy.engine.world), terrain_hash(&eager.engine.world), "tick {tick}");
        seen.push(terrain_hash(&lazy.engine.world));
    }
    let burnt = picture(lazy.engine.world.terrain.as_ref().unwrap(), 128, 64);
    assert!(count(&burnt, 't') < 600 && count(&burnt[52..], 's') > 0, "most of the 1,792 pixels of wood burnt, and sand came down: {} left", count(&burnt, 't'));
    // Back to the start, and the same again.
    lazy.engine.restore(&saved).unwrap();
    for (tick, &hash) in seen.iter().enumerate() {
        lazy.engine.tick();
        assert_eq!(terrain_hash(&lazy.engine.world), hash, "tick {tick} of the second time");
    }
}

#[test]
fn fire_glows_lights_the_room_and_gives_off_sparks() {
    // A log on the floor of a dark room with a back wall, and no lamp: global
    // illumination is on, so whatever glows lights the room.
    let room = |burning: bool, sparks: f32| {
        let cfg = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
        let mut h = Headless::new(cfg, 1).unwrap();
        let r = &mut h.renderer;
        r.settings.lighting = true;
        r.settings.ambient = Color::BLACK;
        r.settings.gi = Gi::radiance_cascades();
        r.particles.set_kind(3, ParticleKind { gravity: -0.01, bounce: 0.0, emissive: 1.0, fade_ticks: 8.0, collide: false, layer: 20, ..Default::default() });
        let t = h.world.create_terrain(64, 36, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            (24..40, 26..30) => Some((WOOD, Material::Wood)),
            (_, 30..) => Some((ROCK, Material::Rock)),
            _ => None,
        });
        // Fire that never burns away, all of the log alight, so that the picture holds still.
        t.redefine_material(Material::Fire, MaterialDef { burn: 0.0, ..*t.material_def(Material::Fire) });
        (t.fire.sparks, t.fire.spark_kind) = (sparks, 3);
        if burning {
            assert_eq!(t.ignite_circle(Vec2::new(32.0, 28.0), 20.0), 64);
        }
        t.back_dim = 1.0;
        h.world.terrain.as_mut().unwrap().generate_back(|_, _| Some([200, 200, 200]));
        let mut given_off = 0;
        for tick in 0..40 {
            h.renderer.simulate_materials_with_effects(&mut h.world, tick, &Bubbles::EMPTY);
            let t = h.world.terrain.as_ref().unwrap();
            // A spark comes from a burning pixel with nothing above it: here, the log's top row.
            assert!(t.sparks().iter().all(|s| s.pos.y == 25.5 && (24.0..40.0).contains(&s.pos.x) && t.fire.colours.contains(&s.rgb) && s.lean.abs() <= 1.0));
            given_off += t.sparks().len();
            h.renderer.sim_steps = 1;
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(32.0, 18.0));
            h.render();
        }
        (h, given_off)
    };
    let px = |img: &(u32, u32, Vec<u8>), x: u32, y: u32| {
        let i = ((y * img.0 + x) * 4) as usize;
        [img.2[i] as u32, img.2[i + 1] as u32, img.2[i + 2] as u32]
    };
    let ((cold, _), (hot, none), (sparking, some)) = (room(false, 0.0), room(true, 0.0), room(true, 0.2));
    std::fs::create_dir_all("target/shots/19c").unwrap();
    hot.save_final("target/shots/19c/a_burning_log.png").unwrap();
    sparking.save_final("target/shots/19c/a_burning_log_with_sparks.png").unwrap();

    // A burning pixel glows as strongly as `fire.glow` says, and is still solid: the
    // material buffer's red is glow and its green is what casts shadows.
    let material = px(&hot.renderer.read_buffer(BufferView::Material), 32, 28);
    assert!((186..=196).contains(&material[0]) && material[1] == 255, "{material:?}");
    assert_eq!(px(&cold.renderer.read_buffer(BufferView::Material), 32, 28)[0], 0);
    // With nothing burning the room is black. The burning log lights the wall above it
    // and the floor beside it, more strongly close by, and in its own colour.
    let (dark, lit) = (cold.renderer.read_final(), hot.renderer.read_final());
    let sum = |c: [u32; 3]| c.iter().sum::<u32>();
    assert_eq!((sum(px(&dark, 32, 20)), sum(px(&dark, 20, 31))), (0, 0));
    let (near, far, floor) = (px(&lit, 32, 22), px(&lit, 6, 6), px(&lit, 20, 31));
    assert!(sum(near) > 150 && sum(near) > sum(far) * 2 && sum(floor) > 20, "near {near:?}, far {far:?}, the floor {floor:?}");
    assert!(near[0] > near[2] + 30, "firelight is warm: {near:?}");

    // No sparks unless they are asked for. Asked for, they are given off, and the engine
    // makes particles of them, which show above the log.
    assert!(none == 0 && some > 40, "{none} and {some} sparks in 40 ticks");
    let (plain, with) = (hot.renderer.read_buffer(BufferView::Albedo), sparking.renderer.read_buffer(BufferView::Albedo));
    let above = (0..26).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| px(&plain, x, y) != px(&with, x, y)).count();
    let below = (26..36).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| px(&plain, x, y) != px(&with, x, y)).count();
    assert!(above >= 5 && below == 0, "{above} pixels above the log show a spark, {below} below it");
}

#[test]
fn bedrock_cannot_be_dug_and_holds_what_rests_on_it() {
    let mut world = World::new();
    // A trough of bedrock with water in it, sand and rock on its rim, and wood beside it.
    let t = terrain(&mut world, 16, 8, &["ss......##", "BB......BB", "BBwwwwwwBB", "BBwwwwwwBBtt", "BBBBBBBBBBBB"]);
    assert_eq!((t.material_at(0, 4), t.solid_at(0, 4), t.pixel(0, 4)), (Some(Material::Bedrock), true, Some(ROCK)));
    settle(t);
    let before = picture(t, 12, 5);

    // The pick takes the rock and the sand and leaves the bedrock, and reports only what it took.
    let mut dug = 0;
    t.carve_circle(Vec2::new(5.0, 2.5), 20.0, |_| dug += 1);
    settle(t);
    let seen = picture(t, 12, 5);
    assert_eq!((dug, count(&seen, 'B'), count(&seen, 'w')), (2 + 2 + 2, 24, 12), "{seen:#?}");
    assert_eq!(seen, ["............", "BB......BB..", "BBwwwwwwBB..", "BBwwwwwwBB..", "BBBBBBBBBBBB"], "the trough and the water in it are as they were");
    assert_eq!(before[2], seen[2]);

    // It is not loosened into sand, it does not burn, and nothing is poured into it.
    assert_eq!(t.loosen_circle(Vec2::new(5.0, 2.5), 20.0), 0);
    assert_eq!(t.ignite_circle(Vec2::new(5.0, 2.5), 20.0), 0);
    t.paint_material(Vec2::new(1.0, 2.0), 1.0, WATER, Material::Water);
    assert_eq!(t.material_at(1, 2), Some(Material::Bedrock));
}

/// Terrain that comes to rest inside an actor, as matter a blast throws does where it lands,
/// lifts the actor out to the first free place above, so that it can still move.
#[test]
fn an_actor_with_terrain_put_inside_it_is_lifted_out() {
    let mut h = game();
    terrain(&mut h.engine.world, 32, 16, &["", "", "", "", "", "", "", "", "", "", "", "", "################"]);
    let actor = h.engine.actors.spawn(Actor { half_width: 2.0, height: 4.0, ..Actor::at(Vec2::new(8.0, 12.0)) }).unwrap();
    for _ in 0..5 {
        h.engine.tick();
    }
    assert_eq!(h.engine.actors.get(actor).unwrap().pos.y, 12.0, "it stands on the floor");
    // A lump of rock two pixels high where its feet are.
    let t = h.engine.world.terrain.as_mut().unwrap();
    for x in 6..11 {
        for y in 10..12 {
            t.paint_material(Vec2::new(x as f32 + 0.5, y as f32 + 0.5), 0.5, ROCK, Material::Rock);
        }
    }
    h.engine.tick();
    let a = h.engine.actors.get(actor).unwrap();
    assert_eq!(a.pos.y, 10.0, "it stands on the lump");
    // And it can walk off it.
    h.engine.actors.get_mut(actor).unwrap().vel.x = 1.0;
    for _ in 0..8 {
        h.engine.tick();
        h.engine.actors.get_mut(actor).unwrap().vel.x = 1.0;
    }
    assert!(h.engine.actors.get(actor).unwrap().pos.x > 14.0, "it walked on, to {}", h.engine.actors.get(actor).unwrap().pos.x);
}

/// Water and a heavy gas in a wind, 12 rows of them, on a floor of bedrock or on the
/// terrain's last row. Returns what is in each pixel of those 12 rows after 300 ticks.
fn on_a_floor(bedrock: bool) -> Vec<Option<Material>> {
    let mut world = World::new();
    let t = world.create_terrain(48, if bedrock { 13 } else { 12 }, Vec2::ZERO, 10);
    let gas = t.define_material(MaterialDef { fade: 0.0, ..MaterialDef::new("Heavy", Phase::Gas, 60) }).unwrap();
    t.generate_materials(|x, y| match (x, y) {
        (_, 12) => Some((ROCK, Material::Bedrock)),
        (6..12, 8..12) => Some((WATER, Material::Water)),
        (30..34, 10..12) => Some(([120, 200, 60, 255], gas)),
        _ => None,
    });
    t.wind = 0.5;
    for tick in 0..300 {
        t.simulate(tick);
    }
    (0..12).flat_map(|y| (0..48).map(move |x| (x, y))).map(|(x, y)| t.material_at(x, y)).collect()
}

#[test]
fn the_terrains_last_row_is_a_floor_like_bedrock_and_what_lies_on_it_still_spreads_and_drifts() {
    let (on_bedrock, on_the_edge) = (on_a_floor(true), on_a_floor(false));
    let bottom = |rows: &[Option<Material>], m: Material| rows[11 * 48..].iter().filter(|&&p| p == Some(m)).count();
    assert_eq!(bottom(&on_bedrock, Material::Water), 24, "on bedrock the water spread into a layer one pixel deep");
    assert_eq!(on_the_edge, on_bedrock, "water and gas on the terrain's last row move as they do on bedrock");
}

/// A terrain of rock, ice, lava and a wet pixel, made with the table as it is.
fn lava_and_ice(lava_heat: u8) -> Terrain {
    let mut t = Terrain::new(16, 8, Vec2::ZERO, 10);
    let lava = *t.material_def(Material::Lava);
    t.redefine_material(Material::Lava, MaterialDef { heat: lava_heat, ..lava });
    t.generate_materials(|x, y| match (x, y) {
        (2..=5, 4..=7) => Some(([230, 80, 20, 255], Material::Lava)),
        (8..=11, 4..=7) => Some(([160, 200, 240, 255], Material::Ice)),
        (13, 7) => Some(([90, 60, 40, 255], Material::Mud)),
        (_, 7) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    t
}

fn hash_of(t: &Terrain) -> u64 {
    let mut h = voidlith::sim::StateHash::new();
    t.hash_into(&mut h);
    h.finish()
}

#[test]
fn making_the_lava_pixels_again_one_by_one_is_making_the_terrain_again_with_the_new_row() {
    let mut kept = lava_and_ice(150);
    let lava = *kept.material_def(Material::Lava);
    kept.redefine_material(Material::Lava, MaterialDef { heat: 0, ..lava });
    assert_ne!(hash_of(&kept), hash_of(&lava_and_ice(0)), "the lava is still hot from the first making");
    for y in 0..8 {
        for x in 0..16 {
            if kept.material_at(x, y) == Some(Material::Lava) {
                kept.remake_pixel(x as u32, y as u32, kept.pixel(x, y).map(|c| (c, Material::Lava)));
            }
        }
    }
    assert_eq!(hash_of(&kept), hash_of(&lava_and_ice(0)));
    kept.remake_pixel(99, 99, None);
    assert_eq!(hash_of(&kept), hash_of(&lava_and_ice(0)), "a pixel outside the terrain changes nothing");
    let mut other = lava_and_ice(0);
    other.remake_pixel(3, 5, None);
    assert_eq!(other.material_at(3, 5), None);
    assert!(!other.solid_at(3, 5));
    other.remake_pixel(3, 5, Some(([1, 2, 3, 255], Material::Ice)));
    assert_eq!((other.material_at(3, 5), other.pixel(3, 5)), (Some(Material::Ice), Some([1, 2, 3, 255])));
}
