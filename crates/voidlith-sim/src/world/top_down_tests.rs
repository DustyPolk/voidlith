//! Materials seen from above (SPEC 13.3): a terrain whose view is
//! `View::TopDown` has no down, so nothing falls or rises and fire, heat and wet favour no way.

use super::materials::{Material, MaterialTable};
use super::terrain::Terrain;
use crate::view::View;
use glam::Vec2;

const ROCK: [u8; 4] = [90, 80, 70, 255];

fn above(w: u32, h: u32, f: impl FnMut(u32, u32) -> Option<([u8; 4], Material)>) -> Terrain {
    let mut t = Terrain::new(w, h, Vec2::ZERO, 0);
    t.set_view(View::TopDown);
    t.generate_materials(f);
    t
}

fn looks(m: Material) -> [u8; 4] {
    MaterialTable::new().looks(m)
}

fn count(t: &Terrain, m: Material, xs: std::ops::Range<i32>, ys: std::ops::Range<i32>) -> usize {
    ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(m)).count()
}

fn snapshot(t: &Terrain, w: i32, h: i32) -> Vec<Option<Material>> {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| t.material_at(x, y)).collect()
}

/// Water poured into a walled basin, as much as it has room for, fills it evenly, with no
/// gap, and stays.
#[test]
fn water_poured_into_a_walled_basin_fills_it_and_stays() {
    let water = looks(Material::Water);
    let mut t = above(42, 22, |x, y| (x == 0 || y == 0 || x == 41 || y == 21).then_some((ROCK, Material::Rock)));
    assert_eq!(t.pour(Vec2::new(5.5, 10.5), 1000, water, Material::Water), 800, "the basin takes 40 by 20, no more");
    assert_eq!(count(&t, Material::Water, 1..41, 1..21), 800);
    let before = snapshot(&t, 42, 22);
    for tick in 0..100 {
        t.simulate(tick);
    }
    assert_eq!(before, snapshot(&t, 42, 22), "it stays");
}

/// Water poured at the end of a channel three pixels wide runs along it, held by its
/// walls, and fills it from the pour on: about the first 30 pixels of it, for 90 pixels of
/// water, its end ragged by a pixel.
#[test]
fn water_poured_into_a_channel_runs_along_it() {
    let water = looks(Material::Water);
    let mut t = above(64, 5, |_, y| (y == 0 || y == 4).then_some((ROCK, Material::Rock)));
    assert_eq!(t.pour(Vec2::new(0.5, 2.5), 90, water, Material::Water), 90);
    for tick in 0..50 {
        t.simulate(tick);
    }
    assert_eq!(count(&t, Material::Water, 0..64, 1..4), 90, "none is lost");
    assert!(count(&t, Material::Water, 0..29, 1..4) == 87, "the channel is full from the pour: {:?}", snapshot(&t, 64, 5));
    assert_eq!(count(&t, Material::Water, 32..64, 0..5), 0, "and empty past the water's end");
}

/// A pour into a wall places nothing.
#[test]
fn a_pour_into_rock_places_nothing() {
    let water = looks(Material::Water);
    let mut t = above(8, 8, |_, _| Some((ROCK, Material::Rock)));
    assert_eq!(t.pour(Vec2::new(4.0, 4.0), 10, water, Material::Water), 0);
}

#[test]
fn sand_dropped_on_the_floor_stays() {
    let sand = looks(Material::Sand);
    let mut t = above(48, 48, |_, _| None);
    t.paint_material(Vec2::new(24.0, 24.0), 6.0, sand, Material::Sand);
    let before: Vec<_> = (0..48).flat_map(|y| (0..48).map(move |x| (x, y))).map(|(x, y)| t.material_at(x, y)).collect();
    for tick in 0..100 {
        t.simulate(tick);
    }
    let after: Vec<_> = (0..48).flat_map(|y| (0..48).map(move |x| (x, y))).map(|(x, y)| t.material_at(x, y)).collect();
    assert_eq!(before, after);
}

/// The farthest a material reaches from (cx, cy) along each of the four ways.
fn reach(t: &Terrain, m: impl Fn(Option<Material>) -> bool, (cx, cy): (i32, i32), far: i32) -> [i32; 4] {
    let mut out = [0; 4];
    for (k, (dx, dy)) in [(0, -1), (1, 0), (0, 1), (-1, 0)].into_iter().enumerate() {
        // Within a band three pixels wide either side of the way.
        for d in 1..far {
            let hit = (-3..=3).any(|s| {
                let (x, y) = (cx + dx * d + dy * s, cy + dy * d + dx * s);
                m(t.material_at(x, y))
            });
            if hit {
                out[k] = d;
            }
        }
    }
    out
}

#[test]
fn smoke_spreads_every_way_and_thins() {
    let smoke = looks(Material::Smoke);
    let mut t = above(96, 96, |_, _| None);
    t.paint_material(Vec2::new(48.0, 48.0), 4.0, smoke, Material::Smoke);
    let before = count(&t, Material::Smoke, 0..96, 0..96);
    for tick in 0..60 {
        t.simulate(tick);
    }
    let after = count(&t, Material::Smoke, 0..96, 0..96);
    let r = reach(&t, |m| m == Some(Material::Smoke), (48, 48), 48);
    println!("smoke {before} -> {after}, reach n e s w {r:?}");
    assert!(after < before, "it thins: {before} -> {after}");
    assert!(r.iter().all(|&d| d >= 6), "it spreads every way: {r:?}");
    let (lo, hi) = (*r.iter().min().unwrap(), *r.iter().max().unwrap());
    assert!(hi <= 2 * lo, "and favours none: {r:?}");
}

/// A meadow of grass with an air gap at every third pixel, lit in the middle: from the side
/// fire climbs, from above it spreads alike every way.
#[test]
fn fire_spreads_across_grass_in_every_direction() {
    let grass = looks(Material::Grass);
    let mut t = above(128, 128, |x, y| (x % 3 != 0 || y % 3 != 0).then_some((grass, Material::Grass)));
    t.ignite_circle(Vec2::new(64.0, 64.0), 2.0);
    let burnt = |m: Option<Material>| m != Some(Material::Grass);
    let mut r = [0; 4];
    for tick in 0..400 {
        t.simulate(tick);
        r = reach(&t, |m| burnt(m) && m.is_some(), (64, 64), 60);
        if r.iter().any(|&d| d >= 40) {
            break;
        }
    }
    println!("fire reach n e s w {r:?}");
    assert!(r.iter().all(|&d| d >= 12), "it spreads every way: {r:?}");
    let (lo, hi) = (*r.iter().min().unwrap(), *r.iter().max().unwrap());
    assert!(hi as f32 <= 1.6 * lo as f32, "and favours none: {r:?}");
}

/// A blast in a heap of sand throws it outward, every way, and all of it lands.
#[test]
fn a_blast_throws_pixels_outward_that_land() {
    let sand = looks(Material::Sand);
    let mut t = above(128, 128, |x, y| ((60..68).contains(&x) && (60..68).contains(&y)).then_some((sand, Material::Sand)));
    let before = count(&t, Material::Sand, 0..128, 0..128);
    let thrown = t.explode(Vec2::new(64.0, 64.0), 6.0, 0, |_| {});
    assert!(thrown > 0);
    for tick in 0..300 {
        t.simulate(tick);
        if t.flying().is_empty() {
            break;
        }
    }
    assert!(t.flying().is_empty(), "everything thrown lands");
    let landed = count(&t, Material::Sand, 0..128, 0..128);
    assert_eq!(landed, before, "and none is lost");
    // Some landed beyond the patch on each side.
    let out = [count(&t, Material::Sand, 0..128, 0..58), count(&t, Material::Sand, 70..128, 0..128), count(&t, Material::Sand, 0..128, 70..128), count(&t, Material::Sand, 0..58, 0..128)];
    println!("landed n e s w {out:?}");
    assert!(out.iter().all(|&n| n > 0), "outward, every way: {out:?}");
}

/// The side view is as it was: water dropped there falls.
#[test]
fn the_side_view_still_falls() {
    let water = looks(Material::Water);
    let mut t = Terrain::new(16, 16, Vec2::ZERO, 0);
    t.generate_materials(|x, y| (x == 8 && y == 0).then_some((water, Material::Water)));
    for tick in 0..30 {
        t.simulate(tick);
    }
    assert_eq!(t.material_at(8, 15), Some(Material::Water));
}


/// Water lying beside dirt, generated with the terrain and never moved, soaks it to mud
/// from the side it touches, as water lying on dirt does in the side view. What it drinks
/// is taken from a little way into the pool, so the pool's edge stays against the bank.
#[test]
fn water_beside_dirt_soaks_it_to_mud() {
    let (water, dirt) = (looks(Material::Water), looks(Material::Dirt));
    let mut t = above(40, 20, |x, _| match x {
        0..20 => Some((water, Material::Water)),
        20..30 => Some((dirt, Material::Dirt)),
        _ => None,
    });
    for tick in 0..600 {
        t.simulate(tick);
    }
    let mud = count(&t, Material::Mud, 20..30, 0..20);
    assert!(mud > 0, "the dirt beside the water turns to mud: {:?}", snapshot(&t, 40, 20));
    assert!(count(&t, Material::Water, 19..20, 0..20) >= 15, "the water still touches the bank: {:?}", snapshot(&t, 40, 20));
    assert!(count(&t, Material::Water, 0..20, 0..20) < 400, "and some of the pool was drunk");
}
