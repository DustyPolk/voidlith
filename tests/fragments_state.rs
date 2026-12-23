//! Fragments as simulation state (SPEC.md sections 13.1, 15.2 and 15.3): what Fragment
//! detection keeps from tick to tick is in engine snapshots, in the state hash and in World
//! Saves, so that a replay, a rewind and a load find the same pieces in the same ticks.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::Snapshot;
use voidlith::input::InputLog;
use voidlith::save::{SaveKind, to_json};
use voidlith::sim::Rewind;
use voidlith::world::solids::SolidPixel;
use voidlith::world::terrain::FragmentSettings;
use voidlith::save::io::{decode_container, encode_container};
use std::collections::HashMap;
use std::sync::Mutex;

/// A carve or a blast that a game makes in the terrain.
#[derive(Clone, Copy)]
enum Cut {
    Carve(Vec2, f32),
    Blast(Vec2, f32),
}

/// How the next game is built. Each test sets it through `game`.
#[derive(Clone)]
struct Setup {
    size: (u32, u32),
    scene: fn(u32, u32) -> Option<Material>,
    detection: Option<FragmentSettings>,
    /// Turn detection on and off again before the first tick.
    toggle_first: bool,
    keep_edits: usize,
    /// A cut made in the tick in which its key goes down.
    keyed: Vec<(Key, Cut)>,
    /// A cut made in a given tick, whatever the keys do.
    timed: Option<fn(u64) -> Option<Cut>>,
}

static SETUP: Mutex<Option<Setup>> = Mutex::new(None);
/// One game is made at a time, since `init` reads `SETUP`.
static TURN: Mutex<()> = Mutex::new(());

/// Every pixel within 128 pixels has a colour of its own, so one that moved or changed shows.
fn colour(x: u32, y: u32) -> [u8; 4] {
    [(x % 128 * 2 + 1) as u8, (y % 128 * 2 + 1) as u8, 90, 255]
}

fn settings(search_pixels: u32, min_pixels: u32, gravity: f32) -> FragmentSettings {
    let mut s = FragmentSettings::default();
    s.search_pixels = search_pixels;
    s.min_pixels = min_pixels;
    s.gravity = gravity;
    s
}

/// A terrain with pieces that hang by stems, cut by keys.
#[derive(Clone)]
struct Quarry {
    keyed: Vec<(Key, Cut)>,
    timed: Option<fn(u64) -> Option<Cut>>,
}

impl Quarry {
    fn init(ctx: &mut Ctx) -> Self {
        let setup = SETUP.lock().unwrap_or_else(|p| p.into_inner()).clone().expect("a test sets the setup before it makes a game");
        let terrain = ctx.world.create_terrain(setup.size.0, setup.size.1, Vec2::ZERO, 4);
        terrain.generate_materials(|x, y| (setup.scene)(x, y).map(|material| (colour(x, y), material)));
        terrain.thrown.solids = 0.0;
        if setup.toggle_first {
            terrain.set_fragments(Some(FragmentSettings::default()));
            terrain.set_fragments(None);
        } else {
            terrain.set_fragments(setup.detection);
        }
        ctx.world.keep_edits(setup.keep_edits);
        Quarry { keyed: setup.keyed, timed: setup.timed }
    }
}

impl Game for Quarry {

    fn update(&mut self, ctx: &mut Ctx) {
        let sim = &mut *ctx.sim;
        let terrain = sim.world.terrain.as_mut().unwrap();
        let timed = self.timed.and_then(|at| at(sim.time.tick));
        let keyed = self.keyed.iter().filter(|(key, _)| ctx.input.key_pressed(*key)).map(|&(_, cut)| cut);
        for cut in keyed.chain(timed) {
            match cut {
                Cut::Carve(at, radius) => terrain.carve_circle(at, radius, |_| {}),
                Cut::Blast(at, radius) => drop(terrain.explode(at, radius, 0, |_| {})),
            }
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }
}

fn game(setup: Setup, seed: u64) -> HeadlessGame<Quarry> {
    let _turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
    *SETUP.lock().unwrap_or_else(|p| p.into_inner()) = Some(setup);
    let mut cfg = Config::new("fragments state");
    cfg.gfx = GfxConfig { virtual_size: (128, 72), guard: 8, max_sprites: 16, max_particles: 16, ..Default::default() };
    cfg.seed = seed;
    HeadlessGame::new(&cfg, 1, Quarry::init).unwrap()
}

/// What a player does: the key goes down in the tick, and only in that one.
fn play(h: &mut HeadlessGame<Quarry>, plan: &[(u64, Key)]) {
    let tick = h.engine.time.tick;
    for &(_, key) in plan {
        h.engine.input.set_key(key, plan.iter().any(|&(at, k)| k == key && at == tick));
    }
}

// ---- The quarry: three pieces that come loose at different times, in different ways ----

const QUARRY: (u32, u32) = (160, 120);
/// Slab A hangs by a stem and is cut with a carve, slab B with a blast, and a plate rests on
/// sand in a tube that is opened at the bottom.
const CARVE: Vec2 = Vec2::new(25.5, 12.0);
const BLAST: Vec2 = Vec2::new(70.5, 20.0);
const DRAIN: Vec2 = Vec2::new(125.0, 71.0);
const QUARRY_PLAN: [(u64, Key); 3] = [(10, Key::C), (60, Key::E), (110, Key::D)];

fn quarry(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        (_, 108..) | (25, 0..40) | (10..=40, 40..=49) | (70, 0..55) | (55..=85, 55..=64) => Some(Material::Rock),
        (108 | 142, 40..) | (109..=141, 70..=71) | (112..=138, 50..=55) => Some(Material::Rock),
        (109..=141, 56..=69) => Some(Material::Sand),
        _ => None,
    }
}

fn quarry_setup() -> Setup {
    Setup {
        size: QUARRY,
        scene: quarry,
        detection: Some(FragmentSettings::default()),
        toggle_first: false,
        keep_edits: 1 << 15,
        keyed: vec![(Key::C, Cut::Carve(CARVE, 2.5)), (Key::E, Cut::Blast(BLAST, 5.0)), (Key::D, Cut::Carve(DRAIN, 2.0))],
        timed: None,
    }
}

// ---- Two small pieces that take several ticks to be found ----

const PEBBLES: (u32, u32) = (160, 100);

fn pebbles(x: u32, y: u32) -> Option<Material> {
    match (x, y) {
        (_, 90..) | (22 | 62, 0..30) | (20..=24 | 60..=64, 30..=37) => Some(Material::Rock),
        _ => None,
    }
}

/// The first pebble is carved free at tick 5 and the second blasted free at tick 12. With
/// a search of 64 pixels a tick, each is found a few ticks later.
const PEBBLE_PLAN: [(u64, Key); 2] = [(5, Key::C), (12, Key::E)];

fn pebbles_setup() -> Setup {
    Setup {
        size: PEBBLES,
        scene: pebbles,
        detection: Some(settings(64, 8, 0.15)),
        toggle_first: false,
        keep_edits: 1 << 15,
        keyed: vec![(Key::C, Cut::Carve(Vec2::new(22.5, 15.0), 2.0)), (Key::E, Cut::Blast(Vec2::new(62.5, 15.0), 4.0))],
        timed: None,
    }
}

// ---- What a game can see ----

type Picture = Vec<([u8; 4], Option<Material>)>;

fn picture(h: &HeadlessGame<Quarry>) -> Picture {
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (w, h) = t.size();
    (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| (t.pixel(x, y).unwrap(), t.material_at(x, y))).collect()
}

/// The solids at one moment, with their pixels.
type Solids = Vec<(SolidId, MovingSolid, Vec<(UVec2, SolidPixel)>)>;

#[derive(Debug, Clone, PartialEq)]
struct Look {
    tick: u64,
    hash: u64,
    solids: Solids,
}

fn look(h: &HeadlessGame<Quarry>) -> Look {
    let solids = &h.engine.world.solids;
    Look { tick: h.engine.time.tick, hash: h.engine.state_hash(), solids: solids.iter().map(|(id, s)| (id, s, solids.pixels(id).collect())).collect() }
}

fn in_flight(look: &Look) -> usize {
    look.solids.iter().filter(|(_, s, _)| s.fragment).count()
}

/// Records and plays `ticks` ticks, returning how the world looked before each.
fn run(h: &mut HeadlessGame<Quarry>, ring: &mut Rewind<Snapshot<Quarry>>, plan: &[(u64, Key)], ticks: u32) -> Vec<Look> {
    (0..ticks)
        .map(|_| {
            h.engine.record(ring);
            let seen = look(h);
            play(h, plan);
            h.step();
            seen
        })
        .collect()
}

/// Plays on from where the game is and checks each tick against the first run's looks.
fn plays_on_as_before(h: &mut HeadlessGame<Quarry>, ring: &mut Rewind<Snapshot<Quarry>>, plan: &[(u64, Key)], first: &[Look]) {
    let from = first.iter().position(|l| l.tick == h.engine.time.tick).unwrap();
    for before in &first[from..] {
        assert_eq!(look(h), *before, "play after the rewind differs at tick {}", before.tick);
        h.engine.record(ring);
        play(h, plan);
        h.step();
    }
}

#[test]
fn a_recorded_session_with_falling_fragments_replays_to_the_same_hash_at_every_frame() {
    let mut h = game(quarry_setup(), 1);
    h.engine.record_input(1000);
    let (mut frames, mut ids) = (Vec::new(), Vec::new());
    for _ in 0..500 {
        play(&mut h, &QUARRY_PLAN);
        h.step();
        frames.push((h.engine.time.tick, h.engine.state_hash()));
        for (id, s) in h.engine.world.solids.iter() {
            if s.fragment && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    assert!(ids.len() >= 3, "{} Fragments were in flight during the session", ids.len());
    assert!(h.engine.world.solids.is_empty(), "every piece has landed");
    let end = picture(&h);
    let rock = |x: u32, y: u32| end[(y * QUARRY.0 + x) as usize].1 == Some(Material::Rock);
    assert!(!rock(25, 45) && !rock(70, 60) && !rock(125, 52), "the three pieces are gone from where they hung");
    assert!(rock(25, 100) && rock(70, 100), "slabs A and B lie on the floor");
    assert!(!rock(113, 50) && rock(113, 56), "the plate came down the tube, onto the sand that is still draining");
    let log = h.engine.stop_recording().unwrap();

    let mut replay = game(quarry_setup(), 999);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in frames.iter().enumerate() {
        replay.step();
        assert_eq!((replay.engine.time.tick, replay.engine.state_hash()), *expected, "the replay differs at frame {frame}");
    }
    assert!(picture(&replay) == end, "and it ends with the same terrain");
}

#[test]
fn rewinding_puts_the_detached_rock_back_where_it_was() {
    let mut h = game(quarry_setup(), 1);
    let mut ring = Rewind::new(500);
    let mut before = None;
    let mut first = Vec::new();
    for _ in 0..200 {
        if h.engine.time.tick == 10 {
            before = Some(picture(&h));
        }
        first.extend(run(&mut h, &mut ring, &QUARRY_PLAN, 1));
    }
    let before = before.unwrap();
    assert!(first.iter().any(|l| in_flight(l) > 0), "a Fragment flew");
    assert!(h.engine.world.solids.is_empty(), "and landed");
    assert!(picture(&h) != before, "the terrain is not as it was");

    assert_eq!(h.engine.rewind(&mut ring, 10), Ok(10));
    assert!(picture(&h) == before, "every pixel and material of the terrain is as it was");
    assert!(h.engine.world.solids.is_empty(), "no solid exists");
    assert_eq!(h.engine.state_hash(), first[10].hash, "the hash is the one of that tick");
    plays_on_as_before(&mut h, &mut ring, &QUARRY_PLAN, &first);
}

#[test]
fn rewinding_into_the_middle_of_a_fall_puts_the_fragment_back_in_the_air() {
    let mut h = game(quarry_setup(), 1);
    let mut ring = Rewind::new(500);
    let (mut first, mut pictures) = (Vec::new(), HashMap::new());
    for _ in 0..200 {
        if h.engine.time.tick < 60 {
            pictures.insert(h.engine.time.tick, picture(&h));
        }
        first.extend(run(&mut h, &mut ring, &QUARRY_PLAN, 1));
    }
    let lifted = first.iter().position(|l| in_flight(l) > 0).unwrap();
    let target = (lifted + 6) as u64;
    assert!(in_flight(&first[target as usize]) == 1 && target < 55, "slab A is in the air at tick {target}");
    assert!(first[target as usize].solids[0].2.len() > 300, "with its pixels");

    assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
    assert_eq!(look(&h), first[target as usize], "the solid is at its position of that tick with the same pixels");
    assert!(picture(&h) == pictures[&target], "the terrain has the hole it had");
    assert!(picture(&h)[(45 * QUARRY.0 + 25) as usize] == ([0; 4], None), "where the slab hung");
    plays_on_as_before(&mut h, &mut ring, &QUARRY_PLAN, &first);
}

#[test]
fn rewinding_to_a_tick_with_areas_still_waiting_to_be_looked_at_finds_the_same_pieces_again() {
    let mut h = game(pebbles_setup(), 1);
    let mut ring = Rewind::new(200);
    let first = run(&mut h, &mut ring, &PEBBLE_PLAN, 100);
    let lifted = first.iter().position(|l| in_flight(l) > 0).unwrap() as u64;
    assert!(lifted >= 5 + 3, "the first pebble is found {} ticks after its cut", lifted - 5);
    let target = 7;
    assert!(first[target].solids.is_empty() && first[target].hash != first[5].hash, "at tick {target} the cut is made and nothing is lifted yet");

    assert_eq!(h.engine.rewind(&mut ring, target as u64), Ok(target as u64));
    assert_eq!(look(&h), first[target]);
    plays_on_as_before(&mut h, &mut ring, &PEBBLE_PLAN, &first);
}

#[test]
fn a_rewind_across_a_fragment_is_refused_without_keep_edits_and_changes_nothing() {
    let mut setup = pebbles_setup();
    setup.keep_edits = 0;
    let mut h = game(setup, 1);
    let mut ring = Rewind::new(200);
    let first = run(&mut h, &mut ring, &PEBBLE_PLAN, 40);
    assert!(first.iter().any(|l| in_flight(l) > 0), "a Fragment was lifted");
    let (now, pixels) = (look(&h), picture(&h));

    for target in [4, 7, 15] {
        let refused = h.engine.rewind(&mut ring, target).unwrap_err();
        assert!(refused.contains("cannot be taken back"), "{refused}");
        assert_eq!(look(&h), now, "a refused rewind to tick {target} changes nothing");
        assert!(picture(&h) == pixels);
    }
}

/// A World Save taken while a Fragment is in flight, another piece waits to be found, and
/// a blast is remembered.
fn midway() -> HeadlessGame<Quarry> {
    let mut h = game(pebbles_setup(), 1);
    for _ in 0..60 {
        play(&mut h, &PEBBLE_PLAN);
        h.step();
        let save = h.engine.save_world_cpu().unwrap();
        let Some(f) = &save.cpu.world.terrain.as_ref().unwrap().meta.fragments else { continue };
        let flying = h.engine.world.solids.iter().any(|(_, s)| s.fragment);
        if flying && !f.marked.is_empty() && f.cursor.open && f.blasts.iter().any(|b| b.ticks_left > 0) {
            return h;
        }
    }
    panic!("no tick had a Fragment in flight, areas waiting, a cursor open and a blast remembered");
}

#[test]
fn a_world_save_taken_with_a_fragment_in_flight_and_areas_waiting_loads_and_plays_on_identically() {
    let mut h = midway();
    let save = h.engine.save_world_cpu().unwrap();
    let kept = save.cpu.world.terrain.as_ref().unwrap().meta.fragments.as_ref().unwrap();
    assert!(!kept.marked.is_empty() && kept.cursor.open && kept.blasts.iter().any(|b| b.ticks_left > 0));

    let bytes = encode_container(SaveKind::WorldSave, &save, &[]).unwrap();
    let (_, read, _) = decode_container(&bytes, SaveKind::WorldSave).unwrap();
    assert_eq!(read, save, "the disk container gives back the save it was made from");

    let mut fresh = game(pebbles_setup(), 999);
    assert_ne!(fresh.engine.state_hash(), h.engine.state_hash());
    fresh.engine.load_world(&read).unwrap();
    assert_eq!(look(&fresh), look(&h), "the solids, the detector and the hash are as they were saved");
    assert_eq!(fresh.engine.save_world_cpu().unwrap(), save, "and it saves again as it was read");

    let mut lifted_second = false;
    for tick in 0..200 {
        play(&mut h, &PEBBLE_PLAN);
        play(&mut fresh, &PEBBLE_PLAN);
        h.step();
        fresh.step();
        assert_eq!(look(&fresh), look(&h), "the loaded game differs {tick} ticks after the load");
        lifted_second |= in_flight(&look(&h)) > 0;
    }
    assert!(lifted_second && h.engine.world.solids.is_empty(), "the waiting piece was found, fell and landed");
    assert!(picture(&fresh) == picture(&h));
}

#[test]
fn a_world_that_never_turned_fragment_detection_on_leaves_no_trace_in_its_save_or_its_hash() {
    let (mut off, mut toggled) = (Setup { detection: None, ..quarry_setup() }, Setup { detection: None, toggle_first: true, ..quarry_setup() });
    off.keep_edits = 0;
    toggled.keep_edits = 0;
    let (mut a, mut b) = (game(off, 1), game(toggled, 1));
    for _ in 0..140 {
        for h in [&mut a, &mut b] {
            play(h, &QUARRY_PLAN);
            h.step();
        }
        assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "turning detection on and off again leaves the hash alone, at tick {}", a.engine.time.tick);
    }
    assert!(a.engine.world.solids.is_empty(), "nothing came loose: detection was off");
    for h in [&a, &b] {
        let save = h.engine.save_world_cpu().unwrap();
        let meta = to_json(&save.cpu.world.terrain.as_ref().unwrap().meta).unwrap();
        let meta: serde_json::Value = serde_json::from_slice(&meta).unwrap();
        assert!(meta.get("fragments").is_none(), "the metadata has no fragments key");
        let bytes = encode_container(SaveKind::WorldSave, &save, &[]).unwrap();
        assert_eq!(decode_container(&bytes, SaveKind::WorldSave).unwrap().1, save);
    }

    let on = to_json(&midway().engine.save_world_cpu().unwrap().cpu.sim.world.terrain.unwrap().meta).unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&on).unwrap().get("fragments").is_some(), "a world with detection on does write it");
}

#[test]
fn a_save_with_bad_fragment_marks_is_refused_and_changes_nothing() {
    use voidlith::save::{SolidShapeSave, WorldSave};
    let good = midway().engine.save_world_cpu().unwrap();
    let good_fragments = good.cpu.world.terrain.as_ref().unwrap().meta.fragments.clone().unwrap();
    assert!(!good_fragments.marked.is_empty());

    type Mutation = Box<dyn Fn(&mut WorldSave)>;
    let on = |f: fn(&mut voidlith::save::FragmentsSave)| -> Mutation { Box::new(move |w| f(w.cpu.world.terrain.as_mut().unwrap().meta.fragments.as_mut().unwrap())) };
    let cases: Vec<(&str, &str, Mutation)> = vec![
        ("a marked cell that does not exist", "but the terrain has", on(|f| f.marked.push(1 << 20))),
        ("a marked cell listed twice", "twice", on(|f| f.marked.push(f.marked[0]))),
        ("a cursor on a cell that does not exist", "search is at cell", on(|f| f.cursor.cell = 1 << 20)),
        ("a cursor at seed 325", "past the 324", on(|f| f.cursor.seed = 325)),
        ("a blast ring at place 8", "blast ring is at place 8", on(|f| f.next = 8)),
        ("a blast whose radius is not a number", "not finite", on(|f| f.blasts[0].radius = f32::NAN)),
        ("a blast whose centre is infinite", "not finite", on(|f| f.blasts[3].center[1] = f32::INFINITY)),
        ("a blast whose speed is infinite", "not finite", on(|f| f.blasts[7].speed = f32::NEG_INFINITY)),
        ("a blast remembered for 61 ticks", "61 ticks", on(|f| f.blasts[2].ticks_left = 61)),
        ("a search of 63 pixels", "outside the ranges", on(|f| f.search_pixels = 63)),
        ("a search of 65537 pixels", "outside the ranges", on(|f| f.search_pixels = 65_537)),
        ("a least size of 0", "outside the ranges", on(|f| f.min_pixels = 0)),
        ("a least size over the search", "outside the ranges", on(|f| f.min_pixels = f.search_pixels + 1)),
        ("a gravity of 17", "outside the ranges", on(|f| f.gravity = 17.0)),
        ("a negative gravity", "outside the ranges", on(|f| f.gravity = -0.1)),
        ("a gravity that is not a number", "outside the ranges", on(|f| f.gravity = f32::NAN)),
        (
            "a Fragment that is a box",
            "Fragment with a box shape",
            Box::new(|w| {
                let s = w.cpu.world.solids.as_mut().unwrap();
                let slot = s.slots.iter_mut().find_map(|slot| slot.solid.as_mut().filter(|s| s.fragment)).unwrap();
                slot.shape = SolidShapeSave::Box;
            }),
        ),
    ];
    for (name, fault, mutate) in cases {
        let mut bad = good.clone();
        mutate(&mut bad);
        let mut fresh = game(pebbles_setup(), 999);
        let (before, saved, pixels) = (look(&fresh), fresh.engine.save_world_cpu().unwrap(), picture(&fresh));
        let refused = fresh.engine.load_world(&bad).expect_err(name);
        assert!(refused.contains(fault), "{name}: the refusal says '{refused}', not '{fault}'");
        assert_eq!(look(&fresh), before, "{name}: a refused save changed the engine");
        assert_eq!(fresh.engine.save_world_cpu().unwrap(), saved, "{name}: or what it saves");
        assert!(picture(&fresh) == pixels, "{name}: or the terrain");
    }

    let mut ok = game(pebbles_setup(), 999);
    ok.engine.load_world(&good).expect("the unchanged save loads");
}

#[test]
fn the_state_hash_tells_apart_worlds_that_differ_only_in_their_fragment_detection() {
    use voidlith::save::FragmentsSave;
    let (on, off) = (game(pebbles_setup(), 1), game(Setup { detection: None, ..pebbles_setup() }, 1));
    assert!(picture(&on) == picture(&off));
    assert_ne!(on.engine.state_hash(), off.engine.state_hash(), "detection that is on is in the hash");

    // A save taken in the middle of the work, loaded as it is and with one thing changed.
    let good = midway().engine.save_world_cpu().unwrap();
    let loaded = |change: fn(&mut FragmentsSave)| {
        let mut save = good.clone();
        change(save.cpu.world.terrain.as_mut().unwrap().meta.fragments.as_mut().unwrap());
        let mut h = game(pebbles_setup(), 999);
        h.engine.load_world(&save).unwrap();
        (h.engine.state_hash(), picture(&h))
    };
    let (hash, pixels) = loaded(|_| {});
    let cases: [(&str, fn(&mut FragmentsSave)); 8] = [
        ("no cell waiting", |f| f.marked.clear()),
        ("another cell waiting", |f| f.marked[0] = (0..).find(|cell| !f.marked.contains(cell)).unwrap()),
        ("the search at another seed", |f| f.cursor.seed = u16::from(f.cursor.seed == 0)),
        ("a blast forgotten a tick sooner", |f| f.blasts.iter_mut().find(|b| b.ticks_left > 0).unwrap().ticks_left -= 1),
        ("the next blast kept in another place", |f| f.next = (f.next + 1) % 8),
        ("another gravity", |f| f.gravity = 0.2),
        ("another least size", |f| f.min_pixels += 1),
        ("another search budget", |f| f.search_pixels += 1),
    ];
    for (name, change) in cases {
        let (other, same) = loaded(change);
        assert!(same == pixels, "{name}: the terrain is the same");
        assert_ne!(other, hash, "{name}: the hash is not");
    }
}

// ---- The journal of the pixel shapes ----

const HANGERS: u32 = 600;

/// 600 pieces of 21 pixels, each hanging by a stem from the top edge, over a floor.
fn hangers(x: u32, y: u32) -> Option<Material> {
    let (column, centre) = (x / 6 * 6 + 3, 21.5);
    let (dx, dy) = (x as f32 + 0.5 - (column as f32 + 0.5), y as f32 + 0.5 - centre);
    (y >= 30 || (x == column && y < 19) || dx * dx + dy * dy <= 4.0).then_some(Material::Rock)
}

#[test]
fn a_rewind_reaches_back_across_a_small_fragment_every_tick_for_ten_seconds() {
    let setup = Setup {
        size: (HANGERS * 6, 40),
        scene: hangers,
        detection: Some(settings(16_000, 16, 0.5)),
        toggle_first: false,
        keep_edits: 1 << 16,
        keyed: Vec::new(),
        timed: Some(|tick| (tick < HANGERS as u64).then(|| Cut::Carve(Vec2::new(tick as f32 * 6.0 + 3.5, 10.5), 0.5))),
    };
    let mut h = game(setup, 1);
    let mut ring = Rewind::new(700);
    let (mut ids, mut busiest) = (Vec::new(), 0);
    let mut first = Vec::new();
    for _ in 0..600 {
        h.engine.record(&mut ring);
        first.push(h.engine.state_hash());
        h.step();
        let solids = &h.engine.world.solids;
        busiest = busiest.max(solids.iter().filter(|(_, s)| s.fragment).count());
        for (id, s) in solids.iter() {
            if s.fragment && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    for _ in 0..20 {
        h.step();
    }
    assert!(ids.len() >= 590, "{} small Fragments were made in 600 ticks", ids.len());
    assert!((2..=40).contains(&busiest) && h.engine.world.solids.is_empty(), "they landed a few ticks after the cut: {busiest} at most in the air together");

    assert_eq!(h.engine.rewind(&mut ring, 0), Ok(0), "a rewind reaches back across every one of them");
    assert_eq!(h.engine.state_hash(), first[0]);
}
