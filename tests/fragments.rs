//! Fragments (SPEC.md section 13.1): destructible terrain that nothing holds any more comes
//! loose, falls as a Moving Solid, and is terrain again where it first touches the ground.
//! Every test here drives a bare `World` in the engine's order and needs no GPU.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::prelude::*;
use voidlith::sim::actors::Actors;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::world::solids::{Blocker, Crush, MAX_MOVING_SOLIDS, MAX_SOLID_PIXELS, Obstacle, SolidPixel};
use voidlith::world::terrain::FragmentSettings;

const W: u32 = 96;
const H: u32 = 120;
/// The top row of the rock floor.
const FLOOR: u32 = 100;
/// The slab: columns 30 to 65, rows 20 to 31.
const SLAB: (u32, u32, u32, u32) = (30, 20, 66, 32);
/// The column of the stem the slab hangs by, from the top edge of the terrain.
const STEM: u32 = 47;
/// A carve of radius 2 here takes rows 8 to 11 out of the stem.
const CUT: Vec2 = Vec2::new(47.5, 10.0);
/// The first row of what the cut leaves hanging from the slab.
const CUT_END: u32 = 12;
/// The slab and the eight pixels of stem left on it.
const PIECE_PIXELS: u32 = 36 * 12 + 8;
/// How far the slab falls to the floor.
const DROP: u32 = FLOOR - SLAB.3;

/// Every pixel of a terrain, row by row: its four bytes and its material.
type Picture = Vec<([u8; 4], Option<Material>)>;

const EMPTY: ([u8; 4], Option<Material>) = ([0; 4], None);

fn in_slab(x: u32, y: u32) -> bool {
    (SLAB.0..SLAB.2).contains(&x) && (SLAB.1..SLAB.3).contains(&y)
}

fn in_stem(x: u32, y: u32) -> bool {
    x == STEM && y < SLAB.1
}

/// What comes loose when the stem is cut.
fn in_piece(x: u32, y: u32) -> bool {
    in_slab(x, y) || (in_stem(x, y) && y >= CUT_END)
}

/// The slab hanging by its stem over a rock floor. A third of the slab is wood.
fn overhang(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        _ if in_slab(x, y) => Some(if (x + y) % 3 == 0 { Material::Wood } else { Material::Rock }),
        _ if in_stem(x, y) || y >= FLOOR => Some(Material::Rock),
        _ => None,
    }
}

/// Every pixel within 128 pixels has a colour of its own, so one that moved or changed shows.
fn colour(x: u32, y: u32) -> [u8; 4] {
    [(x % 128 * 2 + 1) as u8, (y % 128 * 2 + 1) as u8, 90, 255]
}

/// A world driven by hand.
struct Sim {
    world: World,
    actors: Actors,
    bubbles: Bubbles,
    tick: u64,
}

impl Sim {
    /// A terrain of `w` by `h` pixels at the origin, made of what `scene` says, with
    /// Fragment detection off, as a terrain is made.
    fn without_detection(w: u32, h: u32, scene: impl Fn(u32, u32) -> Option<Material>) -> Sim {
        let mut world = World::new();
        world.create_terrain(w, h, Vec2::ZERO, 4).generate_materials(|x, y| scene(x, y).map(|material| (colour(x, y), material)));
        Sim { world, actors: Actors::new(8), bubbles: Bubbles::default(), tick: 0 }
    }

    /// The same with Fragment detection on.
    fn new(w: u32, h: u32, scene: impl Fn(u32, u32) -> Option<Material>) -> Sim {
        let mut sim = Sim::without_detection(w, h, scene);
        sim.terrain().set_fragments(Some(FragmentSettings::default()));
        sim
    }

    fn terrain(&mut self) -> &mut Terrain {
        self.world.terrain.as_mut().unwrap()
    }

    /// One tick in the engine's order: the clocks, the materials, the solids, the actors.
    /// Returns how many pixels the materials moved.
    fn tick(&mut self) -> u32 {
        self.actors.clock(&self.bubbles);
        self.world.solids.clock(&self.bubbles);
        let moved = self.world.simulate_materials(self.tick, 0.0, &self.bubbles);
        self.world.step_solids(&mut self.actors);
        self.actors.step(&self.world, &[], 1000.0 / 60.0);
        self.tick += 1;
        moved
    }

    fn cut(&mut self, center: Vec2, radius: f32) {
        self.terrain().carve_circle(center, radius, |_| {});
    }

    fn picture(&self) -> Picture {
        let t = self.world.terrain.as_ref().unwrap();
        let (w, h) = t.size();
        (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| (t.pixel(x, y).unwrap(), t.material_at(x, y))).collect()
    }

    fn fragments(&self) -> Vec<(SolidId, MovingSolid)> {
        self.world.solids.iter().filter(|(_, solid)| solid.fragment).collect()
    }

    /// The one Fragment there is.
    fn fragment(&self) -> (SolidId, MovingSolid) {
        let all = self.fragments();
        assert_eq!(all.len(), 1, "one Fragment is in flight");
        all[0]
    }

    /// The pixels of a Fragment, each at its place in the world.
    fn pixels_of(&self, id: SolidId) -> Vec<(IVec2, SolidPixel)> {
        let pos = self.world.solids.get(id).unwrap().pos;
        self.world.solids.pixels(id).map(|(at, px)| (pos + at.as_ivec2(), px)).collect()
    }

    /// Runs until no Fragment is left. Returns how many ticks that took.
    fn run_until_landed(&mut self, limit: u32) -> u32 {
        for ticks in 1..=limit {
            self.tick();
            if self.fragments().is_empty() {
                return ticks;
            }
        }
        panic!("a Fragment is still in flight after {limit} ticks");
    }

    /// Runs `ticks` ticks in which nothing may move: no Fragment, and the terrain stays as it is.
    fn rests_for(&mut self, ticks: u32, why: &str) {
        let before = self.picture();
        for _ in 0..ticks {
            self.tick();
            assert!(self.world.solids.is_empty(), "{why}: a Moving Solid appeared at tick {}", self.tick);
        }
        assert!(self.picture() == before, "{why}: the terrain changed");
    }
}

/// `picture` with every pixel `piece` names taken out.
fn without(picture: &Picture, w: u32, piece: impl Fn(u32, u32) -> bool) -> Picture {
    picture.iter().enumerate().map(|(i, px)| if piece(i as u32 % w, i as u32 / w) { EMPTY } else { *px }).collect()
}

/// `picture` with every pixel `piece` names moved by (`dx`, `dy`), over whatever is there.
fn moved(picture: &Picture, w: u32, piece: impl Fn(u32, u32) -> bool, dx: i32, dy: i32) -> Picture {
    let mut out = without(picture, w, &piece);
    for (i, px) in picture.iter().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        if piece(x, y) {
            out[((y as i32 + dy) as u32 * w + (x as i32 + dx) as u32) as usize] = *px;
        }
    }
    out
}

/// `picture` with every pixel `piece` names turned to sand of the colour it had.
fn crumbled(picture: &Picture, w: u32, piece: impl Fn(u32, u32) -> bool) -> Picture {
    picture.iter().enumerate().map(|(i, px)| if piece(i as u32 % w, i as u32 / w) { (px.0, Some(Material::Sand)) } else { *px }).collect()
}

fn count(picture: &Picture, material: Material) -> usize {
    picture.iter().filter(|px| px.1 == Some(material)).count()
}

#[test]
fn carving_the_stem_of_an_overhang_drops_it_and_it_is_terrain_again_pixel_for_pixel() {
    let mut sim = Sim::new(W, H, overhang);
    sim.rests_for(30, "nothing was removed yet");
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    assert!(cut[(9 * W + STEM) as usize] == EMPTY && cut[(CUT_END * W + STEM) as usize] != EMPTY, "the cut took the stem above row {CUT_END}");

    sim.tick();
    let (id, falling) = sim.fragment();
    assert_eq!((falling.pos, falling.size, falling.pixels), (IVec2::new(30, CUT_END as i32), UVec2::new(36, 20), PIECE_PIXELS));
    assert_eq!(falling.layer, 4, "it is drawn on the terrain's layer");
    assert!(sim.picture() == without(&cut, W, in_piece), "its pixels left the terrain, and no other pixel changed");
    for (at, px) in sim.pixels_of(id) {
        assert_eq!((px.rgba, Some(px.material)), cut[(at.y as u32 * W + at.x as u32) as usize], "the Fragment carries the pixel at {at}");
    }

    let ticks = sim.run_until_landed(200);
    assert!(ticks > 10, "it fell, tick by tick: {ticks} ticks");
    assert!(sim.world.solids.is_empty() && sim.world.solids.get(id).is_none(), "it is a Moving Solid no longer");
    assert!(sim.picture() == moved(&cut, W, in_piece, 0, DROP as i32), "the same pixels and materials, {DROP} rows straight down, on the floor");
    sim.rests_for(60, "it is terrain again and the floor holds it");
}

#[test]
fn with_detection_off_the_same_carve_leaves_the_overhang_hanging_and_nothing_is_searched() {
    let mut sim = Sim::without_detection(W, H, overhang);
    assert_eq!(sim.terrain().fragments(), None);
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    for tick in 0..120 {
        sim.tick();
        assert!(sim.world.solids.is_empty(), "no Moving Solid at tick {tick}");
        assert_eq!(sim.terrain().fragment_pixels_searched(), 0, "nothing is searched at tick {tick}");
    }
    assert!(sim.picture() == cut, "the overhang hangs in the air");
}

#[test]
fn terrain_held_by_an_edge_a_solid_tile_or_bedrock_does_not_fall_when_its_other_support_is_cut() {
    let held = |name: &str, mut sim: Sim| {
        sim.cut(CUT, 2.0);
        let cut = sim.picture();
        sim.tick();
        assert!(sim.terrain().fragment_pixels_searched() > 0, "{name}: the cut was looked into");
        for _ in 0..120 {
            sim.tick();
            assert!(sim.world.solids.is_empty(), "held by {name}");
        }
        assert!(sim.picture() == cut, "held by {name}: no pixel changed");
    };

    // An arm of rock from the slab to the left edge of the terrain.
    held("the terrain's edge", Sim::new(W, H, |x, y| if y == 25 && x < SLAB.0 { Some(Material::Rock) } else { overhang(x, y) }));

    held("bedrock", Sim::new(W, H, |x, y| if (x, y) == (40, 25) { Some(Material::Bedrock) } else { overhang(x, y) }));

    // One solid tile of 8 by 8 pixels against the right side of the slab.
    let mut sim = Sim::new(W, H, overhang);
    let wall = LayerDesc { name: "wall".into(), layer: 12, cells: vec![encode_cell(Some(Sprite::WHITE), 0, true)], ..Default::default() };
    sim.world.add_tilemap(Vec2::new(SLAB.2 as f32, 20.0), (1, 1), (8, 8), vec![wall], Vec::new());
    assert!(sim.world.solid_point(Vec2::new(SLAB.2 as f32 + 0.5, 24.0)) && !sim.terrain().solid(Vec2::new(SLAB.2 as f32 + 0.5, 24.0)));
    held("a solid tile", sim);

    // The same slab with none of the three falls.
    let mut sim = Sim::new(W, H, overhang);
    sim.cut(CUT, 2.0);
    sim.tick();
    assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS, "with no anchor it comes loose");
}

/// A tube of rock down to the bottom edge with a floor at row 40, and sand in it from row
/// `sand_top` down to the floor. A carve at `DRAIN` opens a hole in the floor.
fn tube(sand_top: u32) -> impl Fn(u32, u32) -> Option<Material> {
    move |x, y| match (x, y) {
        (27 | 36, 5..) => Some(Material::Rock),
        (28..36, 40) => Some(Material::Rock),
        (28..36, _) if (sand_top..40).contains(&y) => Some(Material::Sand),
        _ => None,
    }
}

const DRAIN: Vec2 = Vec2::new(32.0, 40.5);

/// The block of rock in the tube: columns 29 to 34, rows 10 to 19. It touches no wall.
fn block(x: u32, y: u32) -> bool {
    (29..35).contains(&x) && (10..20).contains(&y)
}

/// How many rows straight down the block lies from where it was made, if all of it lies
/// together.
fn block_fell(sim: &Sim) -> Option<u32> {
    let picture = sim.picture();
    (0..44).find(|&down| (10..20).all(|y| (29..35).all(|x| picture[((y + down) * 64 + x) as usize] == (colour(x, y), Some(Material::Rock)))))
}

/// Opens the floor of the tube and runs until the sand has run out and nothing moves.
/// Returns how many Fragments came loose on the way.
fn drain(sim: &mut Sim) -> usize {
    sim.cut(DRAIN, 1.0);
    assert!(sim.terrain().pixel(31, 40) == Some([0; 4]) && sim.terrain().pixel(32, 40) == Some([0; 4]), "the floor has a hole");
    let mut seen: Vec<SolidId> = Vec::new();
    let mut still = 0;
    for _ in 0..3000 {
        let flowing = sim.tick() > 0;
        for (id, _) in sim.fragments() {
            if !seen.contains(&id) {
                seen.push(id);
            }
        }
        still = if flowing || !sim.world.solids.is_empty() { 0 } else { still + 1 };
        if still == 60 {
            return seen.len();
        }
    }
    panic!("the sand never came to rest");
}

#[test]
fn rock_resting_on_a_sand_pile_falls_once_the_sand_drains_away_and_not_before() {
    let mut sim = Sim::new(64, 64, |x, y| if block(x, y) { Some(Material::Rock) } else { tube(20)(x, y) });
    sim.rests_for(60, "the sand holds the block");
    assert_eq!(block_fell(&sim), Some(0));

    let came_loose = drain(&mut sim);
    assert!(came_loose >= 1, "the block came loose as a Fragment");
    let fell = block_fell(&sim).expect("the block is whole, straight below where it was");
    assert!(fell >= 15, "it followed the sand down the tube: {fell} rows");
    let left = sim.picture()[..40 * 64].iter().filter(|px| px.1 == Some(Material::Sand)).count();
    assert!(left < 40, "the sand ran out through the hole: {left} grains left above the floor");
}

#[test]
fn a_landed_fragment_that_rests_on_sand_falls_again_when_that_sand_drains() {
    // The block hangs by a stem over sand that fills the lower quarter of the tube.
    let mut sim = Sim::new(64, 64, |x, y| if block(x, y) || (x == 31 && y < 10) { Some(Material::Rock) } else { tube(30)(x, y) });
    sim.cut(Vec2::new(31.5, 4.0), 1.5);
    sim.tick();
    let (first, _) = sim.fragment();
    sim.run_until_landed(60);
    assert_eq!(block_fell(&sim), Some(10), "it landed on the sand, ten rows down");
    sim.rests_for(30, "the sand holds the landed block");

    let came_loose = drain(&mut sim);
    assert!(came_loose >= 1 && sim.world.solids.get(first).is_none(), "the landed block came loose again, as a new Fragment");
    let fell = block_fell(&sim).expect("the block is whole, straight below where it was");
    assert!(fell >= 15, "it went on down the tube: {fell} rows");
}

#[test]
fn a_piece_larger_than_the_search_budget_stays_held_and_unchanged() {
    let mut sim = Sim::new(W, H, overhang);
    let mut settings = FragmentSettings::default();
    settings.search_pixels = 100;
    sim.terrain().set_fragments(Some(settings));
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    assert!(sim.terrain().fragment_pixels_searched() > 100, "a search reached the piece and gave up");
    sim.rests_for(60, "440 pixels are more than a search of 100 reaches");
    assert!(sim.picture() == cut);
}

#[test]
fn a_piece_under_the_least_size_becomes_sand_which_falls_to_the_floor() {
    // A chip of six pixels on the end of the stem.
    let chip = |x: u32, y: u32| (46..49).contains(&x) && (12..14).contains(&y);
    let mut sim = Sim::new(W, H, move |x, y| ((x == STEM && y < 12) || chip(x, y) || y >= FLOOR).then_some(Material::Rock));
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    assert!(sim.world.solids.is_empty(), "six pixels are fewer than eight: no Fragment");
    assert!(sim.picture() == crumbled(&cut, W, chip), "the chip is sand of the colours it had, where it was");

    for _ in 0..200 {
        sim.tick();
        assert!(sim.world.solids.is_empty());
    }
    let picture = sim.picture();
    let grains: Vec<u32> = (0..picture.len() as u32).filter(|&i| picture[i as usize].1 == Some(Material::Sand)).collect();
    assert_eq!(grains.len(), 6, "all six grains are still there");
    assert!(grains.iter().all(|&i| (FLOOR - 3..FLOOR).contains(&(i / W))), "and they lie on the floor: {grains:?}");
    let mut colours: Vec<[u8; 4]> = grains.iter().map(|&i| picture[i as usize].0).collect();
    let mut wanted: Vec<[u8; 4]> = (12..14).flat_map(|y| (46..49).map(move |x| colour(x, y))).collect();
    colours.sort();
    wanted.sort();
    assert_eq!(colours, wanted, "each grain kept its colour");
}

#[test]
fn a_piece_cut_while_the_store_is_full_becomes_sand() {
    let mut sim = Sim::new(W, H, overhang);
    for i in 0..MAX_MOVING_SOLIDS as i32 {
        sim.world.solids.add_box(IVec2::new(i * 4, -400), UVec2::new(2, 2)).unwrap();
    }
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    assert_eq!(sim.world.solids.len(), MAX_MOVING_SOLIDS);
    assert!(sim.fragments().is_empty(), "the store had no room for a Fragment");
    assert!(sim.picture() == crumbled(&cut, W, in_piece), "the piece, rock and wood, is sand of the colours it had");

    // With room in the store the next piece falls as a Fragment.
    let mut sim = Sim::new(W, H, overhang);
    for i in 0..MAX_MOVING_SOLIDS as i32 - 1 {
        sim.world.solids.add_box(IVec2::new(i * 4, -400), UVec2::new(2, 2)).unwrap();
    }
    sim.cut(CUT, 2.0);
    sim.tick();
    assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS);
}

#[test]
fn a_piece_too_large_for_one_pixel_shape_becomes_sand() {
    // A bar one pixel wide hangs from the top edge. A pixel shape holds 1024 rows of up
    // to 64 pixels, so a bar of 1000 rows fits and one of 1048 does not, though both are
    // far fewer pixels than a search reaches.
    for (rows, fits) in [(1000, true), (1048, false)] {
        let bar = move |x: u32, y: u32| x == 8 && y < CUT_END + rows;
        let mut sim = Sim::new(16, 1100, move |x, y| bar(x, y).then_some(Material::Rock));
        sim.cut(Vec2::new(8.5, 10.0), 2.0);
        let cut = sim.picture();
        sim.tick();
        if fits {
            assert_eq!(sim.fragment().1.pixels, rows, "a bar of {rows} rows is one pixel shape");
        } else {
            assert!(sim.world.solids.is_empty(), "a bar of {rows} rows is too tall for a pixel shape");
            let sand = crumbled(&cut, 16, |x, y| bar(x, y) && y >= CUT_END);
            assert!(sim.picture() == sand, "it is sand where it was");
            assert_eq!(count(&sand, Material::Sand), rows as usize);
        }
    }
}

/// The scene of the blast tests: a slab (columns 40 to 59, rows 30 to 41) held by an arm
/// of rock from the left edge of the terrain, with a wall of rock from column 100.
const SIDE_SLAB: (u32, u32, u32, u32) = (40, 30, 60, 42);
const WALL: u32 = 100;
/// Where the arm is cut: five pixels of it go, up to a pixel short of the slab.
const ARM_CUT: Vec2 = Vec2::new(34.0, 36.5);
const ARM_CUT_RADIUS: f32 = 5.0;

fn on_an_arm(x: u32, y: u32) -> Option<Material> {
    let slab = (SIDE_SLAB.0..SIDE_SLAB.2).contains(&x) && (SIDE_SLAB.1..SIDE_SLAB.3).contains(&y);
    (slab || (y == 36 && x < SIDE_SLAB.0) || x >= WALL).then_some(Material::Rock)
}

/// The arm scene with a gravity for its Fragments, and blasts that throw no pixels: a
/// thrown pixel that lands is terrain in a Fragment's way.
fn arm_scene(gravity: f32) -> Sim {
    let mut sim = Sim::new(128, H, on_an_arm);
    let mut settings = FragmentSettings::default();
    settings.gravity = gravity;
    sim.terrain().set_fragments(Some(settings));
    sim.terrain().thrown.solids = 0.0;
    sim
}

#[test]
fn a_fragment_cut_by_a_blast_starts_with_the_blasts_velocity_and_a_carved_one_at_rest() {
    // With no gravity a Fragment keeps the velocity it started with.
    let away = (Vec2::new(50.0, 36.0) - ARM_CUT).normalize();
    for (speed, wanted) in [(0.3, 0.3 * ARM_CUT_RADIUS * 0.5), (10.0, 12.0)] {
        let mut sim = arm_scene(0.0);
        sim.terrain().thrown.speed = speed;
        sim.terrain().explode(ARM_CUT, ARM_CUT_RADIUS, 0, |_| {});
        sim.tick();
        let (_, thrown) = sim.fragment();
        assert_eq!(thrown.pixels, 20 * 12 + 1, "the slab and the pixel of arm left on it");
        assert!((thrown.vel.length() - wanted).abs() < 1e-3, "a blast that throws at {speed} a pixel of radius starts it at {wanted}: {}", thrown.vel);
        assert!(thrown.vel.normalize().dot(away) > 0.999, "straight away from the blast: {}", thrown.vel);
    }

    let mut sim = arm_scene(0.0);
    sim.cut(ARM_CUT, ARM_CUT_RADIUS);
    sim.tick();
    let (id, carved) = sim.fragment();
    assert_eq!((carved.vel, carved.pos), (Vec2::ZERO, IVec2::new(39, 30)), "a carve pushes nothing");
    for _ in 0..30 {
        sim.tick();
    }
    assert_eq!(sim.world.solids.get(id).map(|s| s.pos), Some(IVec2::new(39, 30)), "and with no gravity it stays where it came loose");
}

#[test]
fn a_fragment_thrown_sideways_lands_on_the_wall_it_first_touches_and_falls_no_further() {
    let mut sim = arm_scene(FragmentSettings::default().gravity);
    sim.terrain().thrown.speed = 1.0;
    sim.terrain().explode(ARM_CUT, ARM_CUT_RADIUS, 0, |_| {});
    let cut = sim.picture();
    sim.tick();
    let (id, thrown) = sim.fragment();
    assert!(thrown.vel.x > 2.4, "the blast throws it to the right: {}", thrown.vel);
    let in_piece = |x: u32, y: u32| on_an_arm(x, y).is_some() && (39..SIDE_SLAB.2).contains(&x);

    let mut flight = vec![thrown];
    while let Some(now) = sim.world.solids.get(id) {
        flight.push(now);
        sim.tick();
        assert!(flight.len() < 100);
    }
    let last = flight[flight.len() - 1];
    let before = flight[flight.len() - 2];
    assert!(last.vel.y > 1.5 && last.pos.y - before.pos.y >= 1, "it was falling by more than a pixel a tick: {} at {}", last.vel, last.pos);
    let landed_x = WALL as i32 - last.size.x as i32;
    assert!((0..3).contains(&(landed_x - last.pos.x)), "the wall was within a tick's flight: at {} of {WALL}", last.pos);
    assert!(
        sim.picture() == moved(&cut, 128, in_piece, landed_x - 39, last.pos.y - 30),
        "it is terrain against the wall, in the row it was in when it touched: the fall of that step was not taken"
    );
    sim.rests_for(60, "the wall holds it");
}

#[test]
fn a_falling_fragment_carries_the_actor_standing_on_it_and_is_solid_where_its_pixels_are() {
    let mut sim = Sim::new(W, H, overhang);
    let rider = sim.actors.spawn(Actor::at(Vec2::new(38.0, SLAB.1 as f32))).unwrap();
    for _ in 0..5 {
        sim.tick();
    }
    assert!(sim.actors.get(rider).unwrap().on_ground, "it stands on the slab");
    sim.cut(CUT, 2.0);
    let mut ticks = 0;
    loop {
        sim.tick();
        let Some(&(id, falling)) = sim.fragments().first() else { break };
        ticks += 1;
        let a = *sim.actors.get(rider).unwrap();
        assert_eq!(a.pos, Vec2::new(38.0, (falling.pos.y + (SLAB.1 - CUT_END) as i32) as f32), "the rider's feet stay on the slab at tick {ticks}");
        assert!(a.on_ground, "and it stands at tick {ticks}");
        for (at, _) in sim.pixels_of(id) {
            assert!(sim.world.solid_point(at.as_vec2() + 0.5), "the world is solid at its pixel {at}");
            assert!(!sim.terrain().solid(at.as_vec2() + 0.5), "and that is the Fragment, not terrain");
        }
        assert!(!sim.world.solid_point(falling.pos.as_vec2() + 0.5), "a corner of its box that holds no pixel is open");
        assert!(ticks < 200);
    }
    assert!(ticks > 10 && sim.world.solids.crushes().is_empty());
    for _ in 0..5 {
        sim.tick();
    }
    let a = *sim.actors.get(rider).unwrap();
    assert_eq!((a.pos, a.on_ground), (Vec2::new(38.0, (SLAB.1 + DROP) as f32), true), "it rode the slab down and stands on it as terrain");
}

#[test]
fn a_falling_fragment_pushes_an_actor_crushes_it_against_the_floor_and_lands_once_it_is_gone() {
    let mut sim = Sim::new(W, H, overhang);
    // It floats in the open under the slab, 30 rows above the floor.
    let floater = sim.actors.spawn(Actor { gravity: 0.0, ..Actor::at(Vec2::new(48.0, 70.0)) }).unwrap();
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    let (id, _) = sim.fragment();

    let mut pushed = 0;
    let mut pinned = 0;
    for tick in 0..120 {
        sim.tick();
        let falling = sim.world.solids.get(id).expect("it does not land on an actor");
        let a = *sim.actors.get(floater).unwrap();
        let (min, max) = a.bounds();
        assert!(!sim.world.solids.overlaps(min, max), "the actor is never inside it (tick {tick})");
        let touching = falling.pos.y + falling.size.y as i32 == min.y as i32;
        if a.pos.y > 70.0 && a.pos.y < FLOOR as f32 {
            assert!(touching, "it is pushed along by the slab's underside");
            assert!(sim.world.solids.crushes().is_empty(), "a push is no Crush");
            pushed += 1;
        }
        if a.pos.y == FLOOR as f32 && falling.blocked_y.is_some() {
            assert_eq!(falling.blocked_y, Some(Blocker::Actor(floater)));
            assert_eq!(sim.world.solids.crushes(), [Crush { solid: id, actor: floater, dir: IVec2::Y, against: Obstacle::World }], "one Crush in each tick it presses");
            assert!(touching && falling.vel.y < 0.2, "it rests on the actor and gathers no speed: {}", falling.vel);
            pinned += 1;
        }
    }
    assert!(pushed >= 3, "it pushed the actor down for {pushed} ticks");
    assert!(pinned >= 60, "and pressed it on the floor for {pinned} ticks");

    sim.actors.despawn(floater);
    sim.tick();
    assert!(sim.world.solids.get(id).is_some_and(|s| s.vel.y < 0.2), "it starts on from rest");
    sim.run_until_landed(60);
    assert!(sim.picture() == moved(&cut, W, in_piece, 0, DROP as i32), "with the actor gone it landed on the floor");
}

#[test]
fn a_fragment_stops_on_another_moving_solid_and_lands_once_that_solid_is_gone() {
    let mut sim = Sim::new(W, H, overhang);
    let shelf = sim.world.solids.add_box(IVec2::new(20, 60), UVec2::new(56, 4)).unwrap();
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    let (id, _) = sim.fragment();
    let mut resting = 0;
    for _ in 0..120 {
        sim.tick();
        let falling = sim.world.solids.get(id).expect("a Moving Solid is not ground: it does not land on one");
        assert!(falling.fragment);
        if falling.blocked_y.is_some() {
            assert_eq!(falling.blocked_y, Some(Blocker::Solid(shelf)));
            assert_eq!(falling.pos.y + falling.size.y as i32, 60, "it rests on the shelf");
            assert!(falling.vel.y < 0.2, "and gathers no speed: {}", falling.vel);
            resting += 1;
        }
    }
    assert!(resting >= 60, "it pressed on the shelf for {resting} ticks");
    assert!(sim.picture() == without(&cut, W, in_piece), "and nothing was written to the terrain");

    sim.world.solids.remove(shelf);
    sim.tick();
    assert!(sim.world.solids.get(id).is_some_and(|s| s.blocked_y.is_none() && s.vel.y < 0.2), "it falls on, from rest");
    sim.run_until_landed(60);
    assert!(sim.picture() == moved(&cut, W, in_piece, 0, DROP as i32), "with the shelf gone it landed on the floor");
}

#[test]
fn a_burning_fragment_does_not_burn_while_it_falls_and_burns_again_once_it_has_landed() {
    // A slab of wood, alight in one place when its stem is cut. Flames last about 50
    // ticks, and the weak gravity makes the fall last several hundred.
    let wooden = |x: u32, y: u32| if in_slab(x, y) { Some(Material::Wood) } else { overhang(x, y) };
    let start = |sim: &mut Sim| {
        assert!(sim.terrain().ignite_circle(Vec2::new(40.0, 26.0), 2.0) >= 8, "the slab is alight");
        sim.cut(CUT, 2.0);
        sim.tick();
    };
    let mut sim = Sim::new(W, H, wooden);
    let mut settings = FragmentSettings::default();
    settings.gravity = 0.0008;
    sim.terrain().set_fragments(Some(settings));
    start(&mut sim);
    let (id, _) = sim.fragment();
    let lifted = sim.pixels_of(id);
    let flames: Vec<(IVec2, SolidPixel)> = lifted.iter().copied().filter(|(_, px)| px.material == Material::Fire).collect();
    let wood = lifted.iter().filter(|(_, px)| px.material == Material::Wood).count();
    assert!(flames.len() >= 8 && wood > 300, "it came loose alight: {} flames, {wood} of wood", flames.len());

    let kept: Vec<(UVec2, SolidPixel)> = sim.world.solids.pixels(id).collect();
    let mut ticks = 1;
    while sim.world.solids.get(id).is_some() {
        assert!(sim.world.solids.pixels(id).eq(kept.iter().copied()), "no pixel of it changed in flight (tick {ticks})");
        sim.tick();
        ticks += 1;
        assert!(ticks < 1000);
    }
    assert!(ticks > 300, "the fall outlasted the flames: {ticks} ticks");
    let landed = sim.picture();
    let down = |at: IVec2| ((at.y as u32 + DROP) * W + at.x as u32) as usize;
    for (at, px) in &lifted {
        assert_eq!(landed[down(*at)], (px.rgba, Some(px.material)), "the pixel from {at} landed as it was lifted, flames included");
    }

    // The same slab, left hanging, burns in that time.
    let mut hanging = Sim::without_detection(W, H, wooden);
    start(&mut hanging);
    for _ in 1..ticks {
        hanging.tick();
    }
    let burnt = hanging.picture();
    let at_first = |at: IVec2| (at.y as u32 * W + at.x as u32) as usize;
    assert!(flames.iter().all(|(at, _)| burnt[at_first(*at)].1 != Some(Material::Fire)), "in the terrain those flames burnt away");
    assert!(count(&burnt, Material::Wood) < wood - 20, "and the fire spread: {} of wood left", count(&burnt, Material::Wood));

    // And so does the Fragment, from the tick it is terrain again.
    for _ in 0..ticks {
        sim.tick();
    }
    let after = sim.picture();
    assert!(flames.iter().all(|(at, _)| after[down(*at)].1 != Some(Material::Fire)), "landed, its flames burnt away");
    assert!(count(&after, Material::Wood) < wood - 20, "and the fire spread through it: {} of wood left", count(&after, Material::Wood));
}

/// A hopper of rock on two legs, hung by a stem from the top edge and full of sand that
/// runs out through a hole in its floor: walls at columns 36, 37, 58 and 59, a floor at
/// rows 38 and 39 with the hole at columns 47 and 48, legs down to row 49, and sand in
/// rows 24 to 37.
fn hopper(x: u32, y: u32) -> Option<Material> {
    let wall = matches!(x, 36 | 37 | 58 | 59);
    match (x, y) {
        (36, 0..20) => Some(Material::Rock),
        (_, 20..50) if wall => Some(Material::Rock),
        (38..58, 38..40) if !(47..49).contains(&x) => Some(Material::Rock),
        (38..58, 24..38) => Some(Material::Sand),
        (_, FLOOR..) => Some(Material::Rock),
        _ => None,
    }
}

/// How much sand is inside the hopper, the hole in its floor included, when it stands
/// `down` rows below where it was made.
fn sand_in_hopper(sim: &Sim, down: u32) -> usize {
    let picture = sim.picture();
    (20..40).flat_map(|y| (38..58).map(move |x| (x, y))).filter(|&(x, y)| picture[((y + down) * W + x) as usize].1 == Some(Material::Sand)).count()
}

#[test]
fn sand_in_a_fragment_keeps_its_place_while_it_falls_and_pours_again_once_it_has_landed() {
    let start = |sim: &mut Sim| {
        sim.cut(Vec2::new(36.5, 10.0), 2.0);
        sim.tick();
    };
    let mut sim = Sim::new(W, H, hopper);
    let mut settings = FragmentSettings::default();
    settings.gravity = 0.004;
    sim.terrain().set_fragments(Some(settings));
    start(&mut sim);
    let (id, _) = sim.fragment();
    let kept: Vec<(UVec2, SolidPixel)> = sim.world.solids.pixels(id).collect();
    let sand = kept.iter().filter(|(_, px)| px.material == Material::Sand).count();
    assert!(sand > 250, "the hopper came loose with its sand: {sand} grains");
    assert_eq!(sand_in_hopper(&sim, 0), 0, "and the terrain no longer has it");

    let mut ticks = 1;
    while sim.world.solids.get(id).is_some() {
        assert!(sim.world.solids.pixels(id).eq(kept.iter().copied()), "no grain of it moved in flight (tick {ticks})");
        sim.tick();
        ticks += 1;
        assert!(ticks < 1000);
    }
    assert!(ticks > 100, "the fall lasted {ticks} ticks");
    let down = FLOOR - 50;
    assert_eq!(sand_in_hopper(&sim, down), sand, "it landed on its legs with every grain it was lifted with");

    // The same hopper, left hanging, loses its sand in that time.
    let mut hanging = Sim::without_detection(W, H, hopper);
    start(&mut hanging);
    for _ in 1..ticks {
        hanging.tick();
    }
    assert!(sand_in_hopper(&hanging, 0) + 50 < sand, "in the terrain the sand ran out: {} grains left", sand_in_hopper(&hanging, 0));

    // And so does the Fragment's, from the tick it is terrain again.
    for _ in 0..ticks {
        sim.tick();
    }
    assert!(sim.world.solids.is_empty(), "the hopper stands on its legs");
    assert!(sand_in_hopper(&sim, down) + 50 < sand, "landed, the sand runs out again: {} grains left", sand_in_hopper(&sim, down));
}

#[test]
fn a_fragment_in_a_time_bubble_follows_the_same_path_at_the_bubbles_rate() {
    // Each tick it is in flight: how many steps its clock gave it, and where it then is.
    let path = |rate: Option<f32>| {
        let mut sim = Sim::new(W, H, overhang);
        if let Some(rate) = rate {
            assert!(sim.bubbles.set(1, BubbleShape::rect(Vec2::ZERO, Vec2::new(W as f32, H as f32)), rate));
        }
        sim.cut(CUT, 2.0);
        let mut flight = Vec::new();
        for tick in 1..400u32 {
            sim.tick();
            match sim.fragments().first() {
                Some((_, falling)) => flight.push((falling.time.steps as usize, falling.pos)),
                None => return (flight, tick, sim.picture()),
            }
        }
        panic!("it never landed");
    };
    let (flight, landed, picture) = path(None);
    assert!(flight.len() > 20 && flight.iter().all(|&(steps, _)| steps == 1), "outside a bubble it takes one step in every tick");

    for (rate, name) in [(0.5, "half"), (2.0, "double")] {
        let (bubbled, bubbled_landed, bubbled_picture) = path(Some(rate));
        let mut steps = 0;
        for (tick, &(now, pos)) in bubbled.iter().enumerate() {
            steps += now;
            assert_eq!(pos, flight[steps - 1].1, "at {name} rate, after {steps} steps (tick {tick}) it is where the other was after as many");
        }
        // It comes loose after the clocks of its first tick ran, so that tick is one step.
        assert_eq!(bubbled[0].0, 1);
        let wanted = (landed as f32 / rate) as u32;
        assert!(bubbled_landed.abs_diff(wanted) <= 2, "at {name} rate it lands at tick {bubbled_landed}, about {wanted}: the other took {landed}");
        assert!(bubbled_picture == picture, "at {name} rate it lands in the same place");
    }
}

/// The overhang over a basin of water 15 rows deep, between two low walls of rock.
fn over_water(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        (12..84, 85..FLOOR) => Some(Material::Water),
        (10..12 | 84..86, 80..FLOOR) => Some(Material::Rock),
        _ => overhang(x, y),
    }
}

#[test]
fn a_fragment_sinks_through_water_and_lands_on_the_floor_under_it() {
    let mut sim = Sim::new(W, H, over_water);
    sim.rests_for(30, "the water lies still");
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    let water = count(&cut, Material::Water);
    sim.tick();
    assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS);
    sim.run_until_landed(200);
    let landed = sim.picture();
    let lies = moved(&cut, W, in_piece, 0, DROP as i32);
    assert!((0..landed.len()).all(|i| lies[i].1 != Some(Material::Rock) && lies[i].1 != Some(Material::Wood) || landed[i] == lies[i]), "it is terrain on the floor, under the water");
    assert_eq!(count(&landed, Material::Water), water, "and the water it lay in was moved, not written over");
}

#[test]
fn a_fragment_with_nothing_under_it_lands_on_the_terrains_bottom_edge_with_every_pixel() {
    let mut sim = Sim::new(W, H, |x, y| if y >= FLOOR { None } else { overhang(x, y) });
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS);
    sim.run_until_landed(200);
    assert!(sim.picture() == moved(&cut, W, in_piece, 0, (H - SLAB.3) as i32), "it lies in the last rows of the terrain, whole");
    sim.rests_for(60, "the terrain's edge holds it");
}

#[test]
fn a_fragment_in_flight_is_removed_when_the_terrain_is_taken_out_of_the_world() {
    let mut sim = Sim::new(W, H, overhang);
    let lift = sim.world.solids.add_box(IVec2::new(0, 200), UVec2::new(8, 2)).unwrap();
    sim.cut(CUT, 2.0);
    sim.tick();
    let (id, falling) = sim.fragment();
    assert_eq!(falling.pos.y, CUT_END as i32, "it has not gathered the speed to move a pixel yet");
    let terrain = sim.world.terrain.take();
    sim.world.step_solids(&mut sim.actors);
    assert!(sim.world.solids.get(id).is_none(), "it has no terrain to become part of, and goes in that tick");
    assert!(sim.world.solids.get(lift).is_some() && sim.world.solids.len() == 1, "a game's own solid stays");

    // The terrain it left is as the lift left it.
    sim.world.terrain = terrain;
    assert_eq!(count(&sim.picture(), Material::Wood) + count(&sim.picture(), Material::Rock), (W * (H - FLOOR) + 8) as usize);
}

#[test]
fn a_fragment_lands_on_what_is_under_it_wherever_the_terrains_origin_is() {
    // A world pixel lies across two pixels of a terrain whose origin is not whole.
    for origin in [Vec2::new(100.25, -20.25), Vec2::new(100.5, -20.5), Vec2::new(-7.75, 3.5)] {
        let mut sim = Sim::new(W, H, overhang);
        sim.terrain().origin = origin;
        sim.cut(origin + CUT, 2.0);
        let cut = sim.picture();
        sim.tick();
        assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS);
        sim.run_until_landed(200);
        assert!(sim.picture() == moved(&cut, W, in_piece, 0, DROP as i32), "at {origin} it lies on the floor, with no row left open under it");
        sim.rests_for(60, "the floor holds it");
    }
}

#[test]
fn heat_does_not_reach_a_fragment_of_ice_while_it_falls_and_melts_it_once_it_has_landed() {
    // A slab of ice. Heat brought to the middle of it melts that ice in the next tick
    // while the slab is terrain.
    let icy = |x: u32, y: u32| if in_slab(x, y) { Some(Material::Ice) } else { overhang(x, y) };
    // The middle of the slab when it is `down` rows below where it hangs.
    let heat = |sim: &mut Sim, down: i32| sim.terrain().heat_circle(Vec2::new(48.0, 26.0 + down as f32), 8.0, 60);
    let ice = (36 * 12) as usize;

    let mut hanging = Sim::without_detection(W, H, icy);
    heat(&mut hanging, 0);
    hanging.tick();
    let left = count(&hanging.picture(), Material::Ice);
    assert!(left + 100 < ice, "in the terrain the heated ice melts: {left} pixels left");

    // The same heat, brought to the same place of the slab in every tick of its fall.
    let mut sim = Sim::new(W, H, icy);
    let mut settings = FragmentSettings::default();
    settings.gravity = 0.004;
    sim.terrain().set_fragments(Some(settings));
    sim.cut(CUT, 2.0);
    sim.tick();
    let (id, _) = sim.fragment();
    let kept: Vec<(UVec2, SolidPixel)> = sim.world.solids.pixels(id).collect();
    assert_eq!(kept.iter().filter(|(_, px)| px.material == Material::Ice).count(), ice, "the slab came loose as ice");
    let mut ticks = 1;
    while let Some(falling) = sim.world.solids.get(id) {
        assert!(sim.world.solids.pixels(id).eq(kept.iter().copied()), "no pixel of it changed in flight (tick {ticks})");
        heat(&mut sim, falling.pos.y - CUT_END as i32);
        sim.tick();
        ticks += 1;
        assert!(ticks < 1000);
    }
    assert!(ticks > 100, "the fall lasted {ticks} ticks");
    assert_eq!(count(&sim.picture(), Material::Ice), ice, "it landed with every pixel of ice");

    // Landed, it is terrain again, and the same heat melts it.
    heat(&mut sim, DROP as i32);
    sim.tick();
    let left = count(&sim.picture(), Material::Ice);
    assert!(left + 100 < ice, "landed and heated, it melts: {left} pixels of ice left");
}

#[test]
fn a_thin_diagonal_piece_whose_box_is_too_large_for_a_pixel_shape_becomes_sand() {
    // A staircase two pixels wide hangs from the top edge, as wide as it is tall. A pixel
    // shape holds 1024 words of 64 columns: 250 rows of 251 columns fit (four words a row)
    // and 300 rows of 301 do not (five), though both are a few hundred pixels.
    for (rows, fits) in [(250, true), (300, false)] {
        let stair = move |x: u32, y: u32| (CUT_END..CUT_END + rows).contains(&y) && (8..=9).contains(&(x + CUT_END).wrapping_sub(y));
        let mut sim = Sim::new(340, 340, move |x, y| (stair(x, y) || (x == 8 && y < CUT_END)).then_some(Material::Rock));
        sim.cut(Vec2::new(8.5, 10.0), 2.0);
        let cut = sim.picture();
        sim.tick();
        if fits {
            let (_, falling) = sim.fragment();
            assert_eq!((falling.pixels, falling.size), (rows * 2, UVec2::new(rows + 1, rows)), "a staircase of {rows} rows is one pixel shape");
        } else {
            assert!(sim.world.solids.is_empty(), "a staircase of {rows} rows has a box too large for a pixel shape");
            let sand = crumbled(&cut, 340, stair);
            assert!(sim.picture() == sand, "it is sand where it was");
            assert_eq!(count(&sand, Material::Sand), rows as usize * 2);
        }
    }
}

#[test]
fn a_piece_cut_while_the_pixel_shapes_have_no_room_becomes_sand() {
    // Four of the game's own shapes of 128 by 128 pixels take all the room the pixel
    // shapes share, while the store still has room for 60 solids.
    let fill = |sim: &mut Sim, side: u32| {
        let pixel = SolidPixel { rgba: [200, 200, 200, 255], material: Material::Rock };
        for i in 0..4 {
            sim.world.solids.add_pixels_with(IVec2::new(i * 200, -400), UVec2::new(side, side), |_, _| Some(pixel)).unwrap();
        }
    };
    let mut sim = Sim::new(W, H, overhang);
    fill(&mut sim, 128);
    assert_eq!(4 * 128 * 128, MAX_SOLID_PIXELS);
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.tick();
    assert!(sim.fragments().is_empty() && sim.world.solids.len() == 4, "the pixel shapes had no room for a Fragment");
    assert!(sim.picture() == crumbled(&cut, W, in_piece), "the piece is sand of the colours it had");

    // With room for its pixels the same piece falls as a Fragment.
    let mut sim = Sim::new(W, H, overhang);
    fill(&mut sim, 120);
    sim.cut(CUT, 2.0);
    sim.tick();
    assert_eq!(sim.fragment().1.pixels, PIECE_PIXELS);
}

#[test]
fn a_flame_in_a_piece_that_crumbles_stays_a_flame() {
    // A chip of six pixels on the end of the stem, one of them alight.
    let chip = |x: u32, y: u32| (46..49).contains(&x) && (12..14).contains(&y);
    let scene = move |x: u32, y: u32| match (x, y) {
        (47, 13) => Some(Material::Fire),
        _ => ((x == STEM && y < 12) || chip(x, y) || y >= FLOOR).then_some(Material::Rock),
    };
    let mut sim = Sim::new(W, H, scene);
    sim.cut(CUT, 2.0);
    let cut = sim.picture();
    sim.world.step_solids(&mut sim.actors);
    assert!(sim.world.solids.is_empty(), "six pixels are fewer than eight: no Fragment");
    let rock_to_sand = |x: u32, y: u32| chip(x, y) && (x, y) != (47, 13);
    assert!(sim.picture() == crumbled(&cut, W, rock_to_sand), "the rock of the chip is sand, and its flame is the flame it was");
}
