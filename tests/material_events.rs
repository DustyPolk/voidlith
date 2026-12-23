//! What the materials report (SPEC.md section 13.3): each tick the
//! simulation counts what happened, region by region, and `Terrain::events()` gives, for
//! each kind, how many pixels and the loudest few groups with their middles.

use voidlith::prelude::*;
use voidlith::world::events::{EventGroup, MAX_EVENT_GROUPS, MaterialEvent};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 1];
const ACID: [u8; 4] = [140, 230, 60, 1];
const DIRT: [u8; 4] = [110, 80, 55, 255];
const POWDER: [u8; 4] = [58, 56, 62, 255];
const LAVA: [u8; 4] = [240, 100, 30, 1];

/// Where the terrain's top-left pixel is in the world: away from 0, so that the middles
/// are seen to be in world pixels.
const ORIGIN: Vec2 = Vec2::new(200.0, 100.0);

/// Runs the terrain until nothing in it is awake, and returns the tick it got to.
fn settle(t: &mut Terrain, mut tick: u64) -> u64 {
    while t.awake_regions() > 0 {
        t.simulate(tick);
        tick += 1;
        assert!(tick < 5000, "the terrain never came to rest");
    }
    tick
}

#[test]
fn sand_poured_on_a_floor_lands_where_it_piles_and_reports_nothing_at_rest() {
    let mut world = World::new();
    let t = world.create_terrain(160, 96, ORIGIN, 10);
    t.generate_materials(|_, y| (y >= 90).then_some((ROCK, Material::Rock)));
    let pour = ORIGIN + Vec2::new(40.5, 4.0);
    let mut landed = 0;
    for tick in 0..240u64 {
        if tick < 120 {
            t.paint_material(pour, 1.5, SAND, Material::Sand);
        }
        t.simulate(tick);
        let events = t.events();
        landed += events.total(MaterialEvent::Landed);
        // Wherever a grain lands, it is under the pour and on the pile, which grows up
        // from the floor at row 90.
        for g in events.groups(MaterialEvent::Landed) {
            assert!(g.count > 0);
            assert!((g.middle.x - pour.x).abs() < 32.0, "a landing at {:?}, far to the side of the pour", g.middle);
            assert!(g.middle.y > ORIGIN.y + 40.0 && g.middle.y < ORIGIN.y + 90.0, "a landing at {:?}, not on the pile", g.middle);
        }
        assert!(events.groups(MaterialEvent::Landed).len() <= MAX_EVENT_GROUPS);
        // Sand only falls and piles: nothing burns or flows.
        assert_eq!(events.total(MaterialEvent::Burning) + events.total(MaterialEvent::Flowed), 0);
    }
    let grains = (0..96).flat_map(|y| (0..160).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Sand)).count() as u32;
    eprintln!("{grains} grains, {landed} landings");
    // Every grain landed at least once; one that lands on the pile's slope and slides on
    // may fall and land again, but not many times over.
    assert!(landed >= grains / 2 && landed <= grains * 4, "{landed} landings for {grains} grains");
    let tick = settle(t, 240);
    for tick in tick..tick + 30 {
        t.simulate(tick);
        assert!(t.events().is_empty(), "a pile at rest reported {:?}", t.events().groups(MaterialEvent::Landed));
    }
}

#[test]
fn a_burning_plank_reports_burning_pixels_at_its_place() {
    let mut world = World::new();
    let t = world.create_terrain(128, 64, ORIGIN, 10);
    // A plank of wood 40 by 3 on a rock floor, and nothing else that can burn.
    t.generate_materials(|x, y| match (x, y) {
        (_, 50..) => Some((ROCK, Material::Rock)),
        (60..100, 47..50) => Some((WOOD, Material::Wood)),
        _ => None,
    });
    let plank = ORIGIN + Vec2::new(80.0, 48.5);
    assert!(t.ignite_circle(ORIGIN + Vec2::new(61.0, 48.0), 1.5) > 0);
    let (mut caught, mut burning_ticks) = (0, 0);
    for tick in 0..120 {
        t.simulate(tick);
        let events = t.events();
        caught += events.total(MaterialEvent::CaughtFire);
        let groups = events.groups(MaterialEvent::Burning);
        if groups.is_empty() {
            continue;
        }
        burning_ticks += 1;
        // One fire, so one group, which holds every burning pixel, in the plank.
        assert_eq!(groups.len(), 1, "{groups:?}");
        let fire = groups[0];
        assert_eq!(fire.count, events.total(MaterialEvent::Burning));
        assert!((fire.middle.x - plank.x).abs() <= 20.5 && (fire.middle.y - plank.y).abs() <= 3.0, "the fire is at {:?}, off the plank at {plank:?}", fire.middle);
        // Every flame is a pixel the step looked at.
        let flames = (0..64).flat_map(|y| (0..128).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Fire)).count() as u32;
        assert!(fire.count <= flames + 8, "{} burning, {flames} flames", fire.count);
    }
    assert!(burning_ticks >= 60, "it burned in {burning_ticks} ticks");
    assert!(caught > 0, "the fire spread along the plank without anything catching");
}

#[test]
fn water_poured_into_a_basin_flows_and_stops_flowing_once_level() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, ORIGIN, 10);
    t.generate_materials(|x, y| (y >= 60 || x < 4 || x >= 92).then_some((ROCK, Material::Rock)));
    let mut flowed = 0;
    for tick in 0..60 {
        if tick < 30 {
            t.paint_material(ORIGIN + Vec2::new(20.5, 4.0), 2.0, WATER, Material::Water);
        }
        t.simulate(tick);
        flowed += t.events().total(MaterialEvent::Flowed);
        assert_eq!(t.events().total(MaterialEvent::Landed), 0, "water is not a powder");
    }
    assert!(flowed > 100, "{flowed}");
    let tick = settle(t, 60);
    t.simulate(tick);
    assert!(t.events().is_empty());
}

#[test]
fn acid_eats_dirt_where_it_lies() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, ORIGIN, 10);
    // A pit of acid in dirt, at the left; dirt alone at the right.
    t.generate_materials(|x, y| match (x, y) {
        (10..30, 30..40) => Some((ACID, Material::Acid)),
        (_, 30..) => Some((DIRT, Material::Dirt)),
        _ => None,
    });
    let mut eaten = 0;
    for tick in 0..60 {
        t.simulate(tick);
        eaten += t.events().total(MaterialEvent::Dissolved);
        for g in t.events().groups(MaterialEvent::Dissolved) {
            assert!(g.middle.x < ORIGIN.x + 48.0 && g.middle.y > ORIGIN.y + 28.0, "dirt eaten at {:?}", g.middle);
        }
    }
    assert!(eaten > 10, "{eaten}");
}

#[test]
fn powder_that_catches_reports_a_blast_at_its_place() {
    let mut world = World::new();
    let t = world.create_terrain(96, 64, ORIGIN, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 50..) => Some((ROCK, Material::Rock)),
        (40..44, 46..50) => Some((POWDER, Material::Powder)),
        _ => None,
    });
    t.ignite_circle(ORIGIN + Vec2::new(42.0, 48.0), 3.0);
    let mut blasts = 0;
    for tick in 0..30 {
        t.simulate(tick);
        let (events, gone_off) = (t.events(), t.blasts());
        assert_eq!(events.total(MaterialEvent::Blast) as usize, gone_off.len());
        blasts += gone_off.len();
        // A tick with one blast reports it where it went off.
        if let [blast] = gone_off {
            assert_eq!(events.groups(MaterialEvent::Blast), [EventGroup { count: 1, middle: blast.pos, material: Material::Powder }]);
        }
        // Each group's middle is among the blasts of the tick.
        for g in events.groups(MaterialEvent::Blast) {
            let (lo, hi) = gone_off.iter().fold((Vec2::MAX, Vec2::MIN), |(lo, hi), b| (lo.min(b.pos), hi.max(b.pos)));
            assert!(g.middle.cmpge(lo).all() && g.middle.cmple(hi).all(), "a blast group at {:?}, outside {lo:?} to {hi:?}", g.middle);
            assert!(g.middle.distance(ORIGIN + Vec2::new(42.0, 48.0)) < 24.0, "a blast at {:?}", g.middle);
        }
    }
    assert!(blasts > 0, "the powder never went off");
}

#[test]
fn water_freezes_and_boils_as_the_air_cools_and_heats() {
    let mut world = World::new();
    let t = world.create_terrain(64, 48, ORIGIN, 10);
    t.generate_materials(|x, y| match (x, y) {
        (_, 40..) | (..4, _) | (60.., _) => Some((ROCK, Material::Rock)),
        (4..60, 34..40) => Some((WATER, Material::Water)),
        _ => None,
    });
    let tick = settle(t, 0);
    t.set_ambient_heat(0);
    let mut froze = 0;
    for tick in tick..tick + 600 {
        t.simulate(tick);
        froze += t.events().total(MaterialEvent::Froze);
        assert_eq!(t.events().total(MaterialEvent::Boiled), 0);
    }
    assert!(froze > 0, "nothing froze");
    t.set_ambient_heat(255);
    let mut boiled = 0;
    for tick in tick + 600..tick + 3000 {
        t.simulate(tick);
        boiled += t.events().total(MaterialEvent::Boiled);
    }
    assert!(boiled > 0, "nothing boiled");
}

fn poured_beside_a_wall(lava: bool, water: bool) -> Vec<(Vec<EventGroup>, u32)> {
    let mut world = World::new();
    let t = world.create_terrain(320, 96, ORIGIN, 10);
    t.generate_materials(|x, y| (y >= 90 || x < 2 || x >= 318 || x == 160 && y >= 40).then_some((ROCK, Material::Rock)));
    (0..120)
        .map(|tick| {
            if tick < 60 {
                if lava {
                    t.paint_material(ORIGIN + Vec2::new(150.5, 4.0), 2.0, LAVA, Material::Lava);
                }
                if water {
                    t.paint_material(ORIGIN + Vec2::new(170.5, 4.0), 2.0, WATER, Material::Water);
                }
            }
            t.simulate(tick);
            let events = t.events();
            (events.groups(MaterialEvent::Flowed).to_vec(), events.total(MaterialEvent::Flowed))
        })
        .collect()
}

#[test]
fn a_group_names_the_material_most_of_it_was() {
    let both = poured_beside_a_wall(true, true);
    let lava = poured_beside_a_wall(true, false);
    let water = poured_beside_a_wall(false, true);
    let mut meetings = 0;
    for (tick, ((b, b_total), ((l, l_total), (w, w_total)))) in both.iter().zip(lava.iter().zip(&water)).enumerate() {
        assert_eq!(*b_total, l_total + w_total, "tick {tick}: the wall keeps the two flows apart, so what flowed is what each does alone");
        assert!(l.iter().all(|g| g.material == Material::Lava) && w.iter().all(|g| g.material == Material::Water), "tick {tick}: a flow alone names its material");
        if let ([g], [lg], [wg]) = (&b[..], &l[..], &w[..]) {
            if lg.count == wg.count {
                continue;
            }
            assert_eq!(g.count, lg.count + wg.count, "tick {tick}");
            let middle = (lg.middle * lg.count as f32 + wg.middle * wg.count as f32) / g.count as f32;
            assert!(g.middle.distance(middle) < 0.01, "tick {tick}: middle {:?}, the two alone give {middle:?}", g.middle);
            let most = if lg.count > wg.count { Material::Lava } else { Material::Water };
            assert_eq!(g.material, most, "tick {tick}: lava {} and water {} pixels", lg.count, wg.count);
            meetings += 1;
        }
    }
    eprintln!("groups where lava and water meet: {meetings}");
    assert!(meetings >= 5, "lava and water met in {meetings} ticks");
}

fn grouping(kind: MaterialEvent, rgba: [u8; 4], material: Material, pour_ticks: u64, ticks: u64) -> (u64, u32, u64) {
    let mut world = World::new();
    let t = world.create_terrain(320, 96, ORIGIN, 10);
    t.generate_materials(|_, y| (y >= 90).then_some((ROCK, Material::Rock)));
    let (mut hash, mut groups, mut pixels) = (0xcbf2_9ce4_8422_2325u64, 0u32, 0u64);
    for tick in 0..ticks {
        if tick < pour_ticks {
            t.paint_material(ORIGIN + Vec2::new(40.5, 4.0), 2.0, rgba, material);
            t.paint_material(ORIGIN + Vec2::new(200.5, 4.0), 1.5, rgba, material);
        }
        t.simulate(tick);
        for g in t.events().groups(kind) {
            assert_eq!(g.material, material);
            for word in [tick, g.count as u64, g.middle.x.to_bits() as u64, g.middle.y.to_bits() as u64] {
                hash = (hash ^ word).wrapping_mul(0x0100_0000_01b3);
            }
            groups += 1;
            pixels += g.count as u64;
        }
    }
    (hash, groups, pixels)
}

#[test]
fn groups_of_one_material_keep_their_counts_and_middles() {
    const WATER_GROUPS_BEFORE_81G: (u64, u32, u64) = (4_900_682_275_136_659_695, 266, 30_774);
    const SAND_GROUPS_BEFORE_81G: (u64, u32, u64) = (7_374_758_000_866_252_698, 281, 560);
    assert_eq!(grouping(MaterialEvent::Flowed, WATER, Material::Water, 60, 120), WATER_GROUPS_BEFORE_81G);
    assert_eq!(grouping(MaterialEvent::Landed, SAND, Material::Sand, 120, 240), SAND_GROUPS_BEFORE_81G);
}
