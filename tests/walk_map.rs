//! The walk map (SPEC.md section 15.6): a grid of cells 4 pixels wide
//! over the terrain and the solid tiles that says, for up to four kinds of actor, where one
//! fits and where it can move, rebuilt only in the regions that changed.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::walk::{DIRECTIONS, WalkKind, WalkMap};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const SMOKE: [u8; 4] = [70, 66, 64, 255];

/// The level, a cell of 4 by 4 pixels a character: `#` rock, `~` water, `s` smoke, `,` one
/// pixel of rock in the cell's bottom-right corner, `.` and `T` open. A tile map puts one
/// solid tile of 8 by 8 pixels over the four `T` cells.
const LEVEL: [&str; 6] = [
    "##########", //
    "#...#,..~#",
    "#.......~#",
    "#..TT....#",
    "#..TT..s.#",
    "##########",
];

fn level() -> World {
    let mut world = World::new();
    world.create_terrain(40, 24, Vec2::ZERO, 10).generate_materials(|x, y| {
        let c = LEVEL[(y / 4) as usize].as_bytes()[(x / 4) as usize];
        match c {
            b'#' => Some((ROCK, Material::Rock)),
            b'~' => Some((WATER, Material::Water)),
            b's' => Some((SMOKE, Material::Smoke)),
            b',' if x % 4 == 3 && y % 4 == 3 => Some((ROCK, Material::Rock)),
            _ => None,
        }
    });
    let layer = vec![LayerDesc { name: "blocks".into(), layer: 12, cells: vec![encode_cell(Some(Sprite::WHITE), 0, true)], ..Default::default() }];
    world.add_tilemap(Vec2::new(12.0, 12.0), (1, 1), (8, 8), layer, Vec::new());
    world
}

/// The kind's fits as text: `o` fits, `w` fits with a liquid in its box, `.` does not.
fn fits(map: &WalkMap, kind: usize) -> Vec<String> {
    let (cols, rows) = map.size();
    (0..rows as i32)
        .map(|y| {
            (0..cols as i32)
                .map(|x| match map.cost(kind, x, y) {
                    None => '.',
                    Some(1.0) => 'o',
                    Some(_) => 'w',
                })
                .collect()
        })
        .collect()
}

#[test]
fn the_map_of_a_small_level_cell_by_cell_for_two_sizes() {
    let world = &mut level();
    // One cell, wading at twice the cost; and two by two cells, kept out of water.
    let small = WalkKind::new(4.0, 4.0);
    let big = WalkKind { liquid_cost: f32::INFINITY, ..WalkKind::new(8.0, 7.0) };
    world.enable_walk_map(&[small, big]);
    let map = world.walk_map().unwrap();
    assert_eq!((map.size(), map.origin()), ((10, 6), Vec2::ZERO));
    assert_eq!(big.cells(), (2, 2));
    #[rustfmt::skip]
    let want_small = [
        "..........",
        ".ooo..oow.",
        ".ooooooow.",
        ".oo..oooo.",
        ".oo..oooo.",
        "..........",
    ];
    // The big kind's feet are in the right cell of its bottom row: its box takes the cell
    // and the one to its right, and the two above them.
    #[rustfmt::skip]
    let want_big = [
        "..........",
        "..........",
        ".oo...o...",
        ".o...oo...",
        ".o...ooo..",
        "..........",
    ];
    assert_eq!(fits(&map, 0), want_small);
    assert_eq!(fits(&map, 1), want_big);
    // One pixel of rock blocks its cell; smoke does not; water is wet, not blocked.
    assert!(map.blocked(5, 1) && !map.blocked(7, 4) && !map.blocked(8, 1) && map.liquid(8, 1));
    assert!(map.blocked(3, 3) && map.blocked(4, 4), "the tile");
    assert_eq!(map.cost(0, 8, 2), Some(2.0));

    // Links: from (3, 1) the small kind goes down, down and left, and left; not down and
    // right, which would cut the corner of the rock at (4, 1).
    let bit = |d: (i32, i32)| 1u8 << DIRECTIONS.iter().position(|&x| x == d).unwrap();
    assert_eq!(map.links(0, 3, 1), bit((0, 1)) | bit((-1, 1)) | bit((-1, 0)));
    // From (2, 2) every way but down and right, which is the tile.
    assert_eq!(map.links(0, 2, 2), !bit((1, 1)));
    // The big kind at (1, 3) can only go up and down: up and right, to (2, 2), would cut
    // the corner of (2, 3), where the tile leaves it no room.
    assert_eq!(map.links(1, 1, 3), bit((0, -1)) | bit((0, 1)));
    // Where it does not fit it has no links.
    assert_eq!(map.links(1, 3, 3), 0);
    // Every link leads to a cell where it fits, and back.
    for kind in 0..2 {
        for y in 0..6 {
            for x in 0..10 {
                for (b, &(dx, dy)) in DIRECTIONS.iter().enumerate() {
                    if map.links(kind, x, y) & (1 << b) != 0 {
                        assert!(map.fits(kind, x + dx, y + dy));
                        assert!(map.links(kind, x + dx, y + dy) & (1 << ((b + 4) % 8)) != 0);
                    }
                }
            }
        }
    }

    // An actor of the kind standing at a cell's point touches nothing solid where it fits.
    for (kind, k) in [small, big].into_iter().enumerate() {
        for y in 0..6 {
            for x in 0..10 {
                let p = map.point(kind, x, y);
                assert_eq!(map.cell_at(kind, p), (x, y));
                if map.fits(kind, x, y) {
                    let half = k.width / 2.0;
                    assert!(!world.solid_box(p - Vec2::new(half, k.height), p + Vec2::new(half, 0.0)), "kind {kind} at ({x}, {y})");
                }
            }
        }
    }
    assert_eq!(map.point(1, 1, 2), Vec2::new(8.0, 12.0));
}

/// Per cell: blocked, wet, and for each kind its cost and links.
type Contents = Vec<(bool, bool, Vec<(Option<f32>, u8)>)>;

/// Everything the map says, for comparing two.
fn contents(map: &WalkMap) -> Contents {
    let (cols, rows) = map.size();
    let n = map.kinds().count();
    let mut out = Vec::new();
    for y in 0..rows as i32 {
        for x in 0..cols as i32 {
            out.push((map.blocked(x, y), map.liquid(x, y), (0..n).map(|k| (map.cost(k, x, y), map.links(k, x, y))).collect()));
        }
    }
    out
}

const KINDS: [WalkKind; 4] = [
    WalkKind { width: 4.0, height: 4.0, liquid_cost: 2.0 },
    WalkKind { width: 8.0, height: 8.0, liquid_cost: f32::INFINITY },
    WalkKind { width: 10.0, height: 18.0, liquid_cost: 3.0 },
    WalkKind { width: 32.0, height: 32.0, liquid_cost: 1.0 },
];

/// The map as it is, and as it is made whole again from the world.
fn read_and_whole(world: &mut World) -> (Contents, Contents) {
    let kept = contents(&world.walk_map().unwrap());
    world.enable_walk_map(&KINDS);
    (kept, contents(&world.walk_map().unwrap()))
}

#[test]
fn digging_a_tunnel_rebuilds_only_the_regions_it_crosses() {
    let world = &mut World::new();
    world.create_terrain(256, 128, Vec2::ZERO, 10).generate(|_, _| Some(ROCK));
    world.enable_walk_map(&KINDS);
    let made = world.walk_map().unwrap().regions_rebuilt();
    assert_eq!(made, 8 * 4, "made whole: every region of 32 pixels");
    assert!(!world.walk_map().unwrap().fits(0, 10, 10), "all rock");
    // Read again with nothing changed: nothing is worked out.
    assert_eq!(world.walk_map().unwrap().regions_rebuilt(), made);

    // A tunnel from x 20 to 100 at y 40, dug as discs of radius 5: their boxes span x 15
    // to 105 and y 35 to 45, which is regions 0 to 3 of row 1.
    for x in (20..=100).step_by(4) {
        world.terrain.as_mut().unwrap().carve_circle(Vec2::new(x as f32, 40.0), 5.0, |_| {});
    }
    let map = world.walk_map().unwrap();
    assert_eq!(map.regions_rebuilt() - made, 4);
    // The small kind can walk the tunnel's length, and the big one fits in it too.
    for cx in 6..24 {
        assert!(map.fits(0, cx, 9) && map.links(0, cx, 9) & 1 != 0, "cell ({cx}, 9)");
    }
    assert!((6..23).all(|cx| map.fits(1, cx, 10)));
    drop(map);
    let (kept, whole) = read_and_whole(world);
    assert!(kept == whole, "the map kept from changes differs from the map made whole");

    // A dig at the corner of four regions rebuilds those four, and only once each.
    let before = world.walk_map().unwrap().regions_rebuilt();
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(128.0, 64.0), 3.0, |_| {});
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(127.0, 63.0), 3.0, |_| {});
    assert_eq!(world.walk_map().unwrap().regions_rebuilt() - before, 4);
}

#[test]
fn a_dig_at_the_edge_of_a_region_links_the_cells_beside_it() {
    // An open room over the top row of regions, and rock below it.
    let world = &mut World::new();
    world.create_terrain(64, 64, Vec2::ZERO, 10).generate(|_, y| (y >= 32).then_some(ROCK));
    world.enable_walk_map(&KINDS);
    let made = world.walk_map().unwrap().regions_rebuilt();
    assert_eq!(world.walk_map().unwrap().links(0, 2, 7) & 0b100, 0, "rock below");
    // A pocket at the top of the region below, the cell (2, 8): its box starts at row 32,
    // so only that region is worked out again.
    world.terrain.as_mut().unwrap().carve_circle(Vec2::new(10.0, 34.5), 2.5, |_| {});
    let map = world.walk_map().unwrap();
    assert_eq!(map.regions_rebuilt() - made, 1);
    assert!(map.fits(0, 2, 8));
    // The cell above it, in the region that was not worked out again, now leads down.
    assert_ne!(map.links(0, 2, 7) & 0b100, 0);
    drop(map);
    let (kept, whole) = read_and_whole(world);
    assert!(kept == whole);
}

#[test]
fn the_map_kept_from_changes_is_the_map_made_whole() {
    let world = &mut World::new();
    world.create_terrain(160, 96, Vec2::new(-16.0, 8.0), 10).generate_materials(|x, y| match (x, y) {
        (_, 80..) | (0..4, _) | (156.., _) => Some((ROCK, Material::Rock)),
        (40..48, 30..80) => Some((ROCK, Material::Rock)),
        _ => None,
    });
    // A map that reaches past the terrain to the left and up, with a layer drawn with an
    // offset.
    let mut cells = vec![0; 10 * 8];
    for i in [3, 14, 25, 70] {
        cells[i] = encode_cell(Some(Sprite::WHITE), 0, true);
    }
    let layers = vec![
        LayerDesc { name: "blocks".into(), layer: 12, cells: cells.clone(), ..Default::default() },
        LayerDesc { name: "shifted".into(), layer: 12, cells: cells.iter().rev().copied().collect(), offset: Vec2::new(3.0, 5.0), ..Default::default() },
    ];
    let map = world.add_tilemap(Vec2::new(-24.0, -4.0), (10, 8), (12, 12), layers, Vec::new());
    world.enable_walk_map(&KINDS);
    assert_eq!(world.walk_map().unwrap().origin(), Vec2::new(-24.0, -4.0));
    let mut whole_reads = 0;
    // Where the big kinds fit changes in the regions round an edit too: the dots and digs
    // at scattered places, near the edges of regions as often as not, see to it.
    let mut seed = 0x2545_f491_u32;
    let mut scatter = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        Vec2::new(-16.0 + (seed % 160) as f32, 8.0 + (seed / 160 % 80) as f32)
    };
    let mut big_fits = std::collections::HashSet::new();
    for step in 0..120u64 {
        let at = scatter();
        if step % 2 == 0 {
            world.terrain.as_mut().unwrap().paint_circle(at, 1.0, ROCK);
        } else {
            world.terrain.as_mut().unwrap().carve_circle(at, 2.5, |_| {});
        }
        big_fits.insert((0..40).filter(|&x| world.walk_map().unwrap().fits(3, x, 20)).count());
        let (kept, whole) = read_and_whole(world);
        assert!(kept == whole, "after the edit at {at}");
        match step % 6 {
            0 => world.terrain.as_mut().unwrap().paint_material(Vec2::new(20.0 + step as f32, 30.0), 6.0, WATER, Material::Water),
            1 => world.terrain.as_mut().unwrap().carve_circle(Vec2::new(44.0, 40.0 + step as f32 / 2.0), 4.0, |_| {}),
            2 => world.tilemaps[map].set_cell(0, (step % 10) as i32, (step % 7) as i32, encode_cell(Some(Sprite::WHITE), 0, step % 4 == 2)),
            3 => world.tilemaps[map].set_cell(1, (step % 9) as i32, 2, encode_cell(Some(Sprite::WHITE), 0, true)),
            4 => world.terrain.as_mut().unwrap().paint_material(Vec2::new(100.0, 20.0), 5.0, [220, 190, 110, 255], Material::Sand),
            _ => {}
        }
        // Water flows and sand falls between the readings.
        world.simulate_materials(step, 0.0, &Bubbles::EMPTY);
        if step % 5 == 0 {
            let (kept, whole) = read_and_whole(world);
            assert!(kept == whole, "after step {step}");
            whole_reads += 1;
        }
    }
    let (kept, whole) = read_and_whole(world);
    assert!(kept == whole);
    assert!(whole_reads > 20);
    assert!(big_fits.len() > 3, "where the biggest kind fits hardly changed: {big_fits:?}");
    // Moving the map makes the walk map whole again.
    world.tilemaps[map].origin.x += 4.0;
    let (kept, whole) = read_and_whole(world);
    assert!(kept == whole);
}

/// A cave whose walk map is read after each tick; Space digs a tunnel.
#[derive(Clone)]
struct Cave;

impl Cave {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.keep_edits(100_000);
        ctx.world.create_terrain(128, 64, Vec2::ZERO, 10).generate(|x, y| (y >= 48 || (60..68).contains(&x)).then_some(ROCK));
        ctx.world.enable_walk_map(&KINDS[..2]);
        Cave
    }
}

impl Game for Cave {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_down(Key::Space) {
            ctx.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(64.0, 40.0), 6.0, |_| {});
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn after_a_rewind_the_map_is_the_world_s_again() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Cave::init).unwrap();
    h.step();
    let walled = contents(&h.engine.world.walk_map().unwrap());
    // The wall stands between x 60 and 68: the small kind cannot cross it.
    assert!(!h.engine.world.walk_map().unwrap().fits(0, 16, 9));
    let snap = h.engine.snapshot();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    h.step();
    let dug = contents(&h.engine.world.walk_map().unwrap());
    assert!(dug != walled && h.engine.world.walk_map().unwrap().fits(0, 16, 9), "the hole through the wall");
    h.engine.restore(&snap).unwrap();
    assert!(contents(&h.engine.world.walk_map().unwrap()) == walled, "after the rewind the wall is whole again");
}

#[test]
fn rebuilding_one_region_is_cheap() {
    // A cave of 640 by 360 with pillars every 80 pixels, a pool and a tile map, and all four kinds.
    let mut world = World::new();
    world.create_terrain(640, 360, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
        (_, 320..) | (_, ..16) => Some((ROCK, Material::Rock)),
        _ if x % 80 < 12 && y > 120 => Some((ROCK, Material::Rock)),
        (200..300, 280..320) => Some((WATER, Material::Water)),
        _ => None,
    });
    let layer = vec![LayerDesc { name: "blocks".into(), layer: 12, cells: (0..40 * 22).map(|i| encode_cell(Some(Sprite::WHITE), 0, i % 7 == 0)).collect(), ..Default::default() }];
    world.add_tilemap(Vec2::ZERO, (40, 22), (16, 16), layer, Vec::new());
    let t = std::time::Instant::now();
    world.enable_walk_map(&KINDS);
    let whole = t.elapsed();
    let mut times = Vec::new();
    for batch in 0..6 {
        let t = std::time::Instant::now();
        for i in 0..200 {
            // A dig inside one region, away from its edges, then a reading.
            let at = Vec2::new(16.0 + 32.0 * ((i * 7) % 19) as f32, 48.0 + 32.0 * ((i * 3) % 8) as f32);
            world.terrain.as_mut().unwrap().carve_circle(at, 3.0, |_| {});
            let _ = world.walk_map().unwrap().regions_rebuilt();
        }
        if batch > 0 {
            times.push(t.elapsed().as_secs_f64() / 200.0 * 1e6);
        }
    }
    times.sort_by(f64::total_cmp);
    eprintln!("walk map: made whole in {:.2} ms (20 by 12 regions); one region rebuilt in {:.1} us (median of 5 batches of 200)", whole.as_secs_f64() * 1e3, times[2]);
    assert!(times[2] < 2000.0, "{} us", times[2]);
}
