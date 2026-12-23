//! Fragments and liquid (SPEC.md section 13.1): a Fragment sinks through liquid more slowly
//! than it falls through air, comes to rest only on something solid, and the liquid and the
//! sand that lie where it lands are moved out of its way and not written over. Every test
//! here drives a bare `World` in the engine's order and needs no GPU.

use voidlith::prelude::*;
use voidlith::sim::actors::Actors;
use voidlith::sim::bubbles::Bubbles;
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::world::terrain::FragmentSettings;

const W: u32 = 96;
const H: u32 = 160;
/// The slab: columns 30 to 65, rows 20 to 31, hanging by a stem in column 47.
const SLAB: (u32, u32, u32, u32) = (30, 20, 66, 32);
const STEM: u32 = 47;
/// A carve of radius 2 here takes rows 8 to 11 out of the stem, and leaves 8 pixels of it
/// on the slab.
const CUT: Vec2 = Vec2::new(47.5, 10.0);
const PIECE_PIXELS: u32 = 36 * 12 + 8;
/// The first row of the pool, and the first row of the rock under it.
const SURFACE: u32 = 50;
const BED: u32 = 140;
/// The pool lies between these columns.
const POOL: (u32, u32) = (12, 84);

fn in_piece(x: u32, y: u32) -> bool {
    (SLAB.0..SLAB.2).contains(&x) && (SLAB.1..SLAB.3).contains(&y) || (x == STEM && (12..SLAB.1).contains(&y))
}

/// The slab hanging by its stem over a basin: walls of rock, a bed of rock, and `liquid`
/// in it from row `top` down to the bed.
fn over_a_pool(liquid: Material, top: u32) -> impl Fn(u32, u32) -> Option<Material> {
    move |x, y| match (x, y) {
        _ if in_piece(x, y) || (x == STEM && y < 12) => Some(Material::Rock),
        (_, BED..) => Some(Material::Rock),
        (10..12 | 84..86, 40..BED) => Some(Material::Rock),
        _ if (POOL.0..POOL.1).contains(&x) && (top..BED).contains(&y) => Some(liquid),
        _ => None,
    }
}

/// Every pixel within 128 pixels has a colour of its own, so one that moved or changed shows.
fn colour(x: u32, y: u32) -> [u8; 4] {
    [(x % 128 * 2 + 1) as u8, (y % 128 * 2 + 1) as u8, 90, 255]
}

/// A world driven by hand, with Fragment detection on.
struct Sim {
    world: World,
    actors: Actors,
    tick: u64,
}

impl Sim {
    fn new(scene: impl Fn(u32, u32) -> Option<Material>) -> Sim {
        Sim::with(FragmentSettings::default(), |_| scene)
    }

    /// A terrain with these settings, filled by the scene that `make` returns once it
    /// has added what it needs to the materials table.
    fn with<S: Fn(u32, u32) -> Option<Material>>(settings: FragmentSettings, make: impl FnOnce(&mut Terrain) -> S) -> Sim {
        let mut world = World::new();
        let terrain = world.create_terrain(W, H, Vec2::ZERO, 4);
        let scene = make(terrain);
        terrain.generate_materials(|x, y| scene(x, y).map(|material| (colour(x, y), material)));
        terrain.set_fragments(Some(settings));
        Sim { world, actors: Actors::new(8), tick: 0 }
    }

    fn terrain(&mut self) -> &mut Terrain {
        self.world.terrain.as_mut().unwrap()
    }

    /// One tick in the engine's order: the materials, the solids, the actors.
    fn tick(&mut self) {
        self.world.simulate_materials(self.tick, 0.0, &Bubbles::EMPTY);
        self.world.step_solids(&mut self.actors);
        self.actors.step(&self.world, &[], 1000.0 / 60.0);
        self.tick += 1;
    }

    fn material(&self, x: u32, y: u32) -> Option<Material> {
        self.world.terrain.as_ref().unwrap().material_at(x as i32, y as i32)
    }

    fn count(&self, material: Material) -> usize {
        (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| self.material(x, y) == Some(material)).count()
    }

    /// How many pixels of `material` each column holds.
    fn columns(&self, material: Material) -> Vec<usize> {
        (0..W).map(|x| (0..H).filter(|&y| self.material(x, y) == Some(material)).count()).collect()
    }

    /// The one Fragment in flight, if there is one.
    fn fragment(&self) -> Option<MovingSolid> {
        let mut all = self.world.solids.iter().filter(|(_, solid)| solid.fragment);
        let first = all.next().map(|(_, solid)| solid);
        assert!(all.next().is_none(), "one Fragment at most is in flight");
        first
    }

    /// Cuts the stem and runs until the piece has come loose.
    fn cut_loose(&mut self) {
        self.terrain().carve_circle(CUT, 2.0, |_| {});
        self.tick();
        assert_eq!(self.fragment().expect("the cut freed the slab").pixels, PIECE_PIXELS);
    }

    /// Runs until no Fragment is left. Returns how many ticks that took.
    fn run_until_landed(&mut self, limit: u32) -> u32 {
        for ticks in 1..=limit {
            self.tick();
            if self.fragment().is_none() {
                return ticks;
            }
        }
        panic!("the Fragment is still in flight after {limit} ticks");
    }

    /// Is every pixel of the piece where it was made, moved `down` rows, with its colour?
    fn piece_lies(&self, down: u32) -> bool {
        let terrain = self.world.terrain.as_ref().unwrap();
        (0..H - down).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| in_piece(x, y)).all(|(x, y)| terrain.pixel(x as i32, (y + down) as i32) == Some(colour(x, y)))
    }
}

#[test]
fn a_fragment_dropped_into_a_pool_sinks_at_reduced_speed_lands_on_the_bottom_and_no_liquid_is_lost() {
    let mut sim = Sim::new(over_a_pool(Material::Water, SURFACE));
    for _ in 0..30 {
        sim.tick();
    }
    let water = sim.count(Material::Water);
    assert_eq!(water, ((POOL.1 - POOL.0) * (BED - SURFACE)) as usize);
    sim.cut_loose();

    // Down to the water it gains speed, a little more each tick.
    let mut entered_at = 0.0;
    while let Some(falling) = sim.fragment().filter(|falling| falling.pos.y + falling.size.y as i32 <= SURFACE as i32) {
        assert!(falling.vel.y >= entered_at, "it gains speed in the air");
        entered_at = falling.vel.y;
        sim.tick();
    }
    assert!(entered_at > 2.0, "it reached the water at {entered_at} pixels a tick");

    // In the water it loses that speed, and sinks on at the speed gravity and the water's
    // drag settle at: 0.15 / 0.12 pixels a tick.
    let mut slowest = f32::MAX;
    let mut before_landing = Vec::new();
    while let Some(sinking) = sim.fragment() {
        assert_eq!(sim.count(Material::Water), water, "no water is lost while it sinks (tick {})", sim.tick);
        if sinking.pos.y >= SURFACE as i32 {
            slowest = slowest.min(sinking.vel.y);
            assert!(sinking.vel.y < entered_at, "under water it is slower than it came in: {}", sinking.vel.y);
        }
        before_landing = sim.columns(Material::Water);
        sim.tick();
    }
    assert!((1.2..1.3).contains(&slowest), "it sank at {slowest} pixels a tick");

    // It lies on the bed of the pool, whole. The water it lay in came out straight above
    // it: each column holds what it held.
    assert!(sim.piece_lies(BED - SLAB.3), "every pixel of it lies on the bed");
    assert_eq!(sim.count(Material::Water), water, "landing lost no water");
    assert_eq!(sim.columns(Material::Water), before_landing, "the water it covered went straight up");

    for _ in 0..300 {
        sim.tick();
    }
    assert_eq!(sim.count(Material::Water), water, "and none is lost as the pool settles");
    assert!(sim.piece_lies(BED - SLAB.3) && sim.world.solids.is_empty(), "the bed holds it");
    let rise = (PIECE_PIXELS / (POOL.1 - POOL.0)) as usize;
    let top = (0..H).find(|&y| (POOL.0..POOL.1).any(|x| sim.material(x, y) == Some(Material::Water))).unwrap();
    assert!((SURFACE as usize - rise - 1..=SURFACE as usize - rise).contains(&(top as usize)), "the pool rose by the room the piece took: its top row is {top}");
}

/// How many ticks the piece takes from the cut to the bed of a pool `depth` rows deep, of
/// the liquid that `liquid` names.
fn ticks_to_the_bed(depth: u32, liquid: impl FnOnce(&mut Terrain) -> Material) -> u32 {
    let mut made = Material::Rock;
    let mut sim = Sim::with(FragmentSettings::default(), |terrain| {
        made = liquid(terrain);
        over_a_pool(made, BED - depth)
    });
    let all = sim.count(made);
    sim.cut_loose();
    let ticks = sim.run_until_landed(1000);
    assert!(sim.piece_lies(BED - SLAB.3), "it lies on the bed of the pool");
    assert_eq!(sim.count(made), all, "and the pool lost nothing");
    ticks
}

#[test]
fn a_fragment_sinks_more_slowly_through_a_thicker_liquid_and_floats_in_none() {
    // A liquid so thick that it takes all of the speed of what is in it.
    let tar = |terrain: &mut Terrain| terrain.define_material(MaterialDef { drag: 1.0, ..MaterialDef::new("tar", Phase::Liquid, 150) }).unwrap();
    let air = ticks_to_the_bed(0, |_| Material::Water);
    let water = ticks_to_the_bed(24, |_| Material::Water);
    let oil = ticks_to_the_bed(24, |_| Material::Oil);
    let thickest = ticks_to_the_bed(24, tar);
    assert!(air < water && water < oil && oil < thickest, "air {air}, water {water}, oil {oil}, tar {thickest} ticks");
    // Even there it gains one tick's gravity each tick, 0.15 pixels.
    assert!((100..300).contains(&thickest), "{thickest}");
}

#[test]
fn a_fragment_is_slowed_by_a_burning_liquid_as_by_any_other() {
    // Burning oil is a flame to the materials and a liquid to what is in it. It fills the
    // basin to just under the slab, and is all the liquid this terrain has held.
    let mut sim = Sim::with(FragmentSettings::default(), |terrain| {
        let alight = terrain.material_named("BurningOil").expect("the built-in row");
        over_a_pool(alight, SLAB.3 + 1)
    });
    sim.cut_loose();
    for _ in 0..12 {
        sim.tick();
    }
    let speed = sim.fragment().expect("it is still sinking").vel.y;
    // In air it would have gained 0.15 pixels a tick in each of 13 ticks: 1.95.
    assert!(speed > 0.0 && speed < 1.6, "it sinks at {speed} pixels a tick");
}

#[test]
fn a_fragment_passes_through_a_film_of_liquid_and_comes_to_rest_on_the_rock_under_it() {
    // Three rows of water: once the piece is down, most of it stands out of the pool.
    let mut sim = Sim::new(over_a_pool(Material::Water, BED - 3));
    let water = sim.count(Material::Water);
    sim.cut_loose();
    sim.run_until_landed(300);
    assert!(sim.piece_lies(BED - SLAB.3), "it went through the water to the bed");
    assert_eq!(sim.count(Material::Water), water);

    // Most of the water runs off into a pit dug in the bed beside the piece, which the
    // water never held.
    sim.terrain().carve_circle(Vec2::new(20.0, BED as f32 + 7.0), 8.0, |_| {});
    for _ in 0..600 {
        sim.tick();
        assert!(sim.world.solids.is_empty(), "nothing comes loose as the water runs off (tick {})", sim.tick);
    }
    let left = (POOL.0..SLAB.0).flat_map(|x| (0..BED).map(move |y| (x, y))).filter(|&(x, y)| sim.material(x, y) == Some(Material::Water)).count();
    assert!(left < 20, "the water left of the piece ran into the pit: {left} pixels of it are above the bed");
    assert_eq!(sim.count(Material::Water), water);
    assert!(sim.piece_lies(BED - SLAB.3), "and the piece lies where it landed");
}

#[test]
fn sand_that_fell_into_a_falling_fragment_is_moved_out_of_its_way_when_it_lands() {
    // A slow fall, so that sand poured into the piece's outline stays in it until it lands.
    let mut slow = FragmentSettings::default();
    slow.gravity = 0.01;
    let mut sim = Sim::with(slow, |_| over_a_pool(Material::Water, BED));
    sim.cut_loose();
    // The materials do not see the piece: where it is, the terrain is empty, and sand can
    // be put there.
    let mut poured = false;
    let mut inside = 0;
    while let Some(falling) = sim.fragment() {
        let bottom = falling.pos.y + falling.size.y as i32;
        if !poured && BED as i32 - bottom <= 3 {
            sim.terrain().paint_material(Vec2::new(48.0, bottom as f32 - 6.0), 3.0, [200, 180, 90, 255], Material::Sand);
            poured = true;
        }
        let down = (falling.pos.y - 12) as u32;
        inside = (0..H - down).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| in_piece(x, y) && sim.material(x, y + down) == Some(Material::Sand)).count();
        sim.tick();
    }
    let sand = sim.count(Material::Sand);
    assert!(sand > 20 && inside > 20, "{inside} of {sand} grains lay in the piece's outline when it landed");
    assert!(sim.piece_lies(BED - SLAB.3), "the piece landed whole");
    for _ in 0..200 {
        sim.tick();
    }
    assert_eq!(sim.count(Material::Sand), sand, "and no grain was written over");
    let on_top = (0..BED - 12).flat_map(|y| (SLAB.0..SLAB.2).map(move |x| (x, y))).filter(|&(x, y)| sim.material(x, y) == Some(Material::Sand)).count();
    assert_eq!(on_top, sand, "the sand lies on top of the piece");
}

/// A chamber of rock full of water to its roof, with the slab hanging in the water by its
/// stem from the roof.
fn flooded_chamber(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        _ if in_piece(x, y) || (x == STEM && y < 12) => Some(Material::Rock),
        (_, 0..6 | BED..) | (0..4 | 92.., _) => Some(Material::Rock),
        _ => Some(Material::Water),
    }
}

#[test]
fn a_fragment_that_sinks_in_a_flooded_chamber_pushes_its_water_to_wherever_there_is_room() {
    let mut sim = Sim::new(flooded_chamber);
    let water = sim.count(Material::Water);
    // The cut leaves the water where it is; the room the piece took is all the air there is.
    sim.cut_loose();
    let mut before_landing = Vec::new();
    while sim.fragment().is_some() {
        assert_eq!(sim.count(Material::Water), water, "no water is lost while it sinks (tick {})", sim.tick);
        before_landing = sim.columns(Material::Water);
        sim.tick();
    }
    assert!(sim.piece_lies(BED - SLAB.3), "it lies on the floor of the chamber");
    assert_eq!(sim.count(Material::Water), water, "landing lost no water");
    // The air had spread out under the roof by then, so the columns over the piece had no
    // room for all of its water, and the rest went to the columns beside them.
    let after = sim.columns(Material::Water);
    let gained_beside = (4..92).filter(|x| !(SLAB.0..SLAB.2).contains(x)).filter(|&x| after[x as usize] > before_landing[x as usize]).count();
    assert!(gained_beside > 0, "water came out in columns beside the piece");
    for _ in 0..300 {
        sim.tick();
    }
    assert_eq!(sim.count(Material::Water), water, "and none is lost as it settles");
}

#[test]
fn undoing_the_terrains_edits_takes_back_a_landing_in_liquid_with_the_liquid_it_moved() {
    let mut sim = Sim::new(over_a_pool(Material::Water, SURFACE));
    sim.world.keep_edits(200_000);
    sim.cut_loose();
    let picture = |sim: &Sim| -> Vec<Option<Material>> { (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).map(|(x, y)| sim.material(x, y)).collect() };
    let (mut mark, mut before) = (0, Vec::new());
    while sim.fragment().is_some() {
        (mark, before) = (sim.terrain().edit_mark(), picture(&sim));
        // The pool is at rest, so the landing is all that this tick changes.
        sim.world.step_solids(&mut sim.actors);
    }
    assert!(sim.piece_lies(BED - SLAB.3) && picture(&sim) != before);
    assert!(sim.terrain().undo_edits(mark));
    assert!(picture(&sim) == before, "the piece is out of the terrain again and every pixel of water is where it was");
}
