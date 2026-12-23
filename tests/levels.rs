//! Levels (SPEC.md section 8.8): a Tiled map or `.world` file that the
//! engine enters and leaves as a whole. The maps, the world and Tiled's picture of it are
//! made by `tests/assets/tiled/levels/make.mjs`. Most of these render for real and need a
//! GPU adapter (a software one is fine).

use voidlith::assets::decode_png;
use voidlith::engine::hot_reload::POLL_INTERVAL_FRAMES;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::audio::Audio;
use voidlith::gfx::LayerCfg;
use voidlith::gfx::fluid::FluidSettings;
use voidlith::gfx::paint::Paint;
use voidlith::gfx::particles::{Burst, ParticleKind};
use voidlith::save::{OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION, WorldSave};
use voidlith::sim::fx::BurstFx;
use voidlith::sim::noise::DEFAULT_HEARING;
use voidlith::sim::transition::Transition;
use voidlith::sim::weather::Climate;
use voidlith::world::MapSpawn;
use voidlith::tiled::{TiledWorld, WorldMap};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/levels";

/// A folder of its own for a test that writes files, emptied first.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("levels").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_world_file_reads_as_its_maps_and_where_they_lie() {
    let world = TiledWorld::read(Path::new(DIR).join("halls.world")).unwrap();
    assert_eq!(world.path, Path::new(DIR).join("halls.world"));
    assert_eq!(
        world.maps,
        vec![
            WorldMap { path: Path::new(DIR).join("hall_a.tmj"), pos: Vec2::new(0.0, 0.0), size: Some(Vec2::new(128.0, 96.0)) },
            WorldMap { path: Path::new(DIR).join("hall_b.tmj"), pos: Vec2::new(128.0, 32.0), size: Some(Vec2::new(128.0, 96.0)) },
        ]
    );
}

#[test]
fn a_world_file_that_cannot_be_read_is_an_error_that_names_it() {
    let dir = scratch("bad_world");
    let missing = dir.join("none.world");
    assert!(TiledWorld::read(&missing).unwrap_err().starts_with(&missing.display().to_string()));

    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let not_json = write("not_json.world", "maps: none");
    assert!(TiledWorld::read(&not_json).unwrap_err().starts_with(&not_json.display().to_string()));

    let empty = write("empty.world", r#"{ "maps": [], "type": "world" }"#);
    assert_eq!(TiledWorld::read(&empty).unwrap_err(), format!("{}: the world places no map", empty.display()));

    let patterns = write("patterns.world", r#"{ "patterns": [ { "regexp": "room_(\\d+)_(\\d+)\\.tmj", "multiplierX": 128, "multiplierY": 96 } ], "type": "world" }"#);
    let err = TiledWorld::read(&patterns).unwrap_err();
    assert_eq!(err, format!("{}: the world places no map (no file in '{}' matches a pattern)", patterns.display(), dir.display()));
    let _ = std::fs::remove_dir_all(&dir);
}

const PATTERNS: &str = "tests/assets/tiled/patterns";

fn in_patterns(name: &str) -> PathBuf {
    Path::new(PATTERNS).join(name)
}

fn placed(world: &TiledWorld) -> Vec<(String, Vec2)> {
    world.maps.iter().map(|m| (m.path.file_name().unwrap().to_string_lossy().into_owned(), m.pos)).collect()
}

fn at(name: &str, x: f32, y: f32) -> (String, Vec2) {
    (name.to_string(), Vec2::new(x, y))
}

#[test]
fn a_patterns_world_reads_its_maps_where_the_pattern_places_them() {
    let world = TiledWorld::read(in_patterns("grid.world")).unwrap();
    assert_eq!(placed(&world), vec![at("map_0_0.tmj", 0.0, 0.0), at("map_0_1.tmj", 0.0, 48.0), at("map_1_0.tmj", 64.0, 0.0), at("map_1_1.tmj", 64.0, 48.0)], "in file-name order, and not the map the pattern leaves out");
    assert!(world.maps.iter().all(|m| m.path.parent() == Some(Path::new(PATTERNS)) && m.size == Some(Vec2::new(64.0, 48.0))), "a pattern's maps are as big as its multiplier");
    assert!(!world.adjacent_only);

    let dir = scratch("tiled_example");
    for name in ["ow-p03-n02-o0000.tmx", "ow-p001-n010-o0000.tmx", "ow-p001-n010-o0001.tmx", "notes.txt"] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let path = dir.join("ow.world");
    let text = r#"{ "patterns": [ { "regexp": "ow-p0*(\\d+)-n0*(\\d+)-o0000\\.tmx", "multiplierX": 6400, "multiplierY": 6400, "offsetX": -6400, "offsetY": -6400, "mapWidth": 3200, "mapHeight": 1600 } ], "onlyShowAdjacentMaps": true, "type": "world" }"#;
    std::fs::write(&path, text).unwrap();
    let world = TiledWorld::read(&path).unwrap();
    assert_eq!(placed(&world), vec![at("ow-p001-n010-o0000.tmx", 0.0, 57600.0), at("ow-p03-n02-o0000.tmx", 12800.0, 6400.0)], "each at its number times 6400 less 6400");
    assert!(world.adjacent_only && world.maps.iter().all(|m| m.size == Some(Vec2::new(3200.0, 1600.0))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_world_mixing_maps_and_patterns_reads_both_once() {
    let world = TiledWorld::read(in_patterns("mixed.world")).unwrap();
    assert_eq!(placed(&world), vec![at("map_1_0.tmj", 200.0, 100.0), at("map_0_0.tmj", 0.0, 0.0), at("map_0_1.tmj", 0.0, 48.0), at("map_1_1.tmj", 64.0, 48.0)], "the listed map comes first and where the file lists it, and the pattern does not place it again");
    assert_eq!(world.maps[0].size, Some(Vec2::new(64.0, 48.0)));
}

#[test]
fn a_pattern_with_negative_numbers_places_maps_left_of_the_origin() {
    let text = r#"{ "patterns": [ { "regexp": "map_(-?\\d+)_(-?\\d+)\\.tmj", "multiplierX": 64, "multiplierY": 48 } ], "type": "world" }"#;
    let world = TiledWorld::parse(in_patterns("negative.world"), text).unwrap();
    assert_eq!(placed(&world), vec![at("map_-1_0.tmj", -64.0, 0.0), at("map_0_0.tmj", 0.0, 0.0), at("map_0_1.tmj", 0.0, 48.0), at("map_1_0.tmj", 64.0, 0.0), at("map_1_1.tmj", 64.0, 48.0)]);
}

#[test]
fn a_pattern_multiplier_keeps_its_sign_for_places_and_drops_it_for_sizes_as_tiled_does() {
    let path = in_patterns("multipliers.world");
    let world = |multipliers: &str| TiledWorld::parse(&path, &format!(r#"{{ "patterns": [ {{ "regexp": "map_(\\d+)_(\\d+)\\.tmj", {multipliers} }} ], "type": "world" }}"#));
    let flipped = world(r#""multiplierX": -64, "multiplierY": 48"#).unwrap();
    assert_eq!(placed(&flipped), vec![at("map_0_0.tmj", 0.0, 0.0), at("map_0_1.tmj", 0.0, 48.0), at("map_1_0.tmj", -64.0, 0.0), at("map_1_1.tmj", -64.0, 48.0)]);
    assert!(flipped.maps.iter().all(|m| m.size == Some(Vec2::new(64.0, 48.0))));
    for (multipliers, named) in [(r#""multiplierX": 0"#, "multiplierX of 0"), (r#""multiplierY": 0"#, "multiplierY of 0"), (r#""mapWidth": 0"#, "mapWidth of 0"), (r#""mapHeight": -8"#, "mapHeight of -8")] {
        let err = world(multipliers).unwrap_err();
        assert!(err.starts_with(&format!("{}: pattern 'map_", path.display())) && err.ends_with(&format!("has a {named}")), "{err}");
    }
}

#[test]
fn a_pattern_with_an_unsupported_construct_is_refused_with_why() {
    let path = in_patterns("refused.world");
    for (regexp, named) in [("map_(\\\\d{2})_(\\\\d+)\\\\.tmj", "'{2}'"), ("(?=map)map_(\\\\d+)_(\\\\d+)\\\\.tmj", "'(?='"), ("map_(\\\\d+)_(\\\\d+)\\\\..*", "'.'")] {
        let text = format!(r#"{{ "patterns": [ {{ "regexp": "{regexp}" }} ], "type": "world" }}"#);
        let err = TiledWorld::parse(&path, &text).unwrap_err();
        assert!(err.starts_with(&format!("{}: pattern '", path.display())) && err.contains(&format!("{named} is not read; this reads literal characters")), "{err}");
    }
    let one_group = TiledWorld::parse(&path, r#"{ "patterns": [ { "regexp": "map_(\\d+)\\.tmj" } ], "type": "world" }"#).unwrap_err();
    assert!(one_group.contains("has 1 capture groups; it needs exactly two"), "{one_group}");
    let no_regexp = TiledWorld::parse(&path, r#"{ "patterns": [ { "multiplierX": 4 } ], "type": "world" }"#).unwrap_err();
    assert_eq!(no_regexp, format!("{}: a pattern has no 'regexp'", path.display()));
    let words = TiledWorld::parse(&path, r#"{ "patterns": [ { "regexp": "(\\w+)_(\\w+)\\.tmj" } ], "type": "world" }"#).unwrap_err();
    assert_eq!(words, format!("{}: 'map_0_0.tmj' matches a pattern but 'map_0' is not a whole number", path.display()));
}

#[test]
fn a_pattern_that_matches_nothing_is_refused_with_its_folder() {
    let dir = scratch("no_match");
    std::fs::write(dir.join("other.tmj"), "").unwrap();
    let path = dir.join("none.world");
    let text = r#"{ "patterns": [ { "regexp": "room_(\\d+)_(\\d+)\\.tmj", "multiplierX": 8, "multiplierY": 8 } ], "type": "world" }"#;
    let expected = format!("{}: the world places no map (no file in '{}' matches a pattern)", path.display(), dir.display());
    assert_eq!(TiledWorld::parse(&path, text).unwrap_err(), expected);
    let gone = dir.join("gone/none.world");
    assert!(TiledWorld::parse(&gone, text).unwrap_err().contains(&format!("no file in '{}'", dir.join("gone").display())));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_patterns_world_in_a_mounted_pack_reads_from_the_pack() {
    use voidlith_sim::files::{Pack, list_dir, mount};
    let mut pack = Pack::new();
    for entry in std::fs::read_dir(PATTERNS).unwrap() {
        let from = entry.unwrap().path();
        if from.extension().is_some_and(|e| e != "mjs") {
            pack.insert(Path::new("packed/patterns").join(from.file_name().unwrap()), std::fs::read(&from).unwrap());
        }
    }
    pack.insert("packed/patterns/inner/map_9_9.tmj", Vec::new());
    mount(pack).unwrap();

    let dir = Path::new("packed/patterns");
    assert!(!dir.exists(), "no such folder on the disk");
    let listed = list_dir(dir);
    assert!(listed.contains(&"grid.world".to_string()) && listed.contains(&"map_-1_0.tmj".to_string()) && !listed.iter().any(|n| n.contains('/') || n == "map_9_9.tmj"), "{listed:?}");
    assert!(listed.windows(2).all(|w| w[0] < w[1]), "sorted, and none twice");
    let world = TiledWorld::read(dir.join("grid.world")).unwrap();
    let names: Vec<_> = placed(&world).into_iter().map(|(n, p)| (n, p.to_array())).collect();
    assert_eq!(names, vec![("map_0_0.tmj".into(), [0.0, 0.0]), ("map_0_1.tmj".into(), [0.0, 48.0]), ("map_1_0.tmj".into(), [64.0, 0.0]), ("map_1_1.tmj".into(), [64.0, 48.0])]);

    if voidlith::headless::skip_without_gpu() {
        return;
    }
    let mut h = game(Start::default());
    h.engine.enter_level(dir.join("grid.world"), "").unwrap();
    assert_eq!(loaded_maps(&h), 4, "the four maps and their tiles load from the pack");
}

#[test]
fn a_patterns_world_is_entered_with_its_maps_at_the_origins_the_pattern_gives() {
    if voidlith::headless::skip_without_gpu() {
        return;
    }
    let mut h = game(Start::default());
    h.engine.enter_level(in_patterns("grid.world"), "").unwrap();
    let origins: Vec<_> = h.engine.world.level().unwrap().maps.iter().map(|m| h.engine.world.tilemaps[m.index].origin).collect();
    assert_eq!(origins, vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 48.0), Vec2::new(64.0, 0.0), Vec2::new(64.0, 48.0)]);
    assert_eq!(h.engine.world.level_bounds(), Some((Vec2::ZERO, Vec2::new(128.0, 96.0))));

    let (w, _, rgba) = picture(&mut h);
    let at = |x: u32, y: u32| rgba[((y * w + x) * 4) as usize..][..3].to_vec();
    let (red, green, blue, yellow) = (vec![200, 60, 60], vec![60, 160, 70], vec![60, 90, 200], vec![220, 200, 60]);
    for (x, y, want) in [(0, 0, &red), (63, 47, &red), (64, 0, &green), (127, 47, &green), (0, 48, &blue), (63, 95, &blue), (64, 48, &yellow), (127, 95, &yellow)] {
        assert_eq!(at(x, y), *want, "pixel ({x}, {y}): the maps meet with no gap");
    }
    assert_eq!(at(128, 0), vec![0, 0, 0], "nothing is drawn right of the world");
}

#[test]
fn a_patterns_world_with_a_refused_pattern_is_reported_and_leaves_the_level_alone() {
    if voidlith::headless::skip_without_gpu() {
        return;
    }
    let dir = scratch("refused_pattern");
    std::fs::write(dir.join("a_1_1.tmj"), "").unwrap();
    std::fs::write(dir.join("two.world"), r#"{ "patterns": [ { "regexp": "a_(\\d{2})_(\\d+)\\.tmj" } ], "type": "world" }"#).unwrap();
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let err = h.engine.enter_level(dir.join("two.world"), "").unwrap_err();
    assert!(err.contains("'{2}'"), "{err}");
    assert_eq!(h.engine.assets.errors(), vec![err], "it is reported as well as returned");
    assert_eq!(h.engine.world.level().unwrap().path, fixture("cave.tmj"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "a measurement: cargo test --release --test levels world_read_cost -- --ignored --nocapture"]
fn world_read_cost() {
    fn best_of_50(path: &Path) -> f64 {
        (0..50)
            .map(|_| {
                let start = std::time::Instant::now();
                std::hint::black_box(TiledWorld::read(path).unwrap());
                start.elapsed().as_secs_f64() * 1e6
            })
            .fold(f64::MAX, f64::min)
    }
    println!("halls.world: {:.1} us", best_of_50(&fixture("halls.world")));

    let dir = scratch("read_cost");
    for x in 0..8 {
        for y in 0..8 {
            std::fs::write(dir.join(format!("map_{x}_{y}.tmj")), "").unwrap();
        }
    }
    for i in 0..136 {
        std::fs::write(dir.join(format!("art_{i}.png")), "").unwrap();
    }
    let path = dir.join("big.world");
    std::fs::write(&path, r#"{ "patterns": [ { "regexp": "map_(\\d+)_(\\d+)\\.tmj", "multiplierX": 64, "multiplierY": 48 } ], "type": "world" }"#).unwrap();
    println!("pattern world, 64 maps in 200 files: {:.1} us", best_of_50(&path));
    let _ = std::fs::remove_dir_all(&dir);
}

type Image = (u32, u32, Vec<u8>);

/// What `Traveller::init` does besides making the player.
#[derive(Clone, Default)]
struct Start {
    /// A level to ask for in `init`, and the entry point.
    level: Option<(PathBuf, String)>,
    /// Lights, fluid and a paint layer on the maps' ground, so that each shows in a picture.
    effects: bool,
}

thread_local! {
    static START: RefCell<Start> = RefCell::default();
}

/// What the game saw when `Game::level_entered` ran.
#[derive(Clone, Debug, PartialEq)]
struct Arrival {
    level: PathBuf,
    entry: String,
    player: Vec2,
    /// The actors the engine spawned from `spawn` objects: the object's id and the actor's feet.
    spawned: Vec<(u32, Vec2)>,
}

/// A game whose player survives level changes. It asks for the levels in `asks`, each in
/// the `update` of its tick, and writes down what the engine tells it.
#[derive(Clone)]
struct Traveller {
    player: ActorId,
    camera: Vec2,
    /// A sprite the game loaded, drawn at `ART_AT`.
    art: Option<Sprite>,
    asks: Vec<(u64, PathBuf, String)>,
    answers: Vec<Result<(), String>>,
    /// Each hook the engine called, with `Time::tick` as the hook saw it.
    events: Vec<(&'static str, u64)>,
    arrivals: Vec<Arrival>,
    /// What the engine had spawned from the reloaded map when `map_reloaded` ran: each
    /// object's id and its actor's feet.
    reloads: Vec<Vec<(u32, Vec2)>>,
}

/// Where the player stands before any level: on no entry point of any fixture.
const HOME: Vec2 = Vec2::new(5.0, 6.0);

/// Where `Traveller::art` is drawn: above every fixture's ground.
const ART_AT: Vec2 = Vec2::new(200.0, 8.0);

impl Traveller {
    fn init(ctx: &mut Ctx) -> Self {
        let start = START.with_borrow(Clone::clone);
        // A tile is drawn in its own colours on black, as `tmxrasterizer` draws it.
        let s = &mut ctx.gfx.settings;
        (s.sky_top, s.sky_bottom, s.ambient) = (Color::BLACK, Color::BLACK, Color::WHITE);
        if start.effects {
            s.lighting = true;
            s.ambient = Color::linear(0.3, 0.3, 0.3);
            s.fluid = Some(FluidSettings::default());
            ctx.gfx.set_layer(voidlith::world::level::BASE_LAYER, LayerCfg { paint: 1, ..Default::default() });
            ctx.gfx.particles.set_kind(0, ParticleKind { gravity: 0.0, collide: false, layer: 120, ..Default::default() });
        }
        let player = ctx.actors.spawn(Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(HOME) }).unwrap();
        let mut answers = Vec::new();
        if let Some((level, entry)) = &start.level {
            answers.push(ctx.enter_level(level, entry));
        }
        Traveller { player, camera: Vec2::new(128.0, 64.0), art: None, asks: Vec::new(), answers, events: Vec::new(), arrivals: Vec::new(), reloads: Vec::new() }
    }
}

impl Game for Traveller {

    fn update(&mut self, ctx: &mut Ctx) {
        self.events.push(("update", ctx.time.tick));
        let tick = ctx.time.tick;
        for (_, level, entry) in self.asks.iter().filter(|ask| ask.0 == tick) {
            self.answers.push(ctx.enter_level(level, entry));
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.camera);
        if let Some(art) = self.art {
            frame.sprite(art, ART_AT).layer(200);
        }
    }

    fn level_entered(&mut self, ctx: &mut Ctx) {
        self.events.push(("level_entered", ctx.time.tick));
        let level = ctx.world.level().expect("the hook runs inside a level");
        let feet = |s: &MapSpawn| (s.object, ctx.actors.get(s.actor).expect("a spawned actor is alive in the hook").pos);
        let spawned = level.maps.iter().flat_map(|m| m.spawned.iter().map(feet)).collect();
        self.arrivals.push(Arrival { level: level.path.clone(), entry: level.entry.clone(), player: ctx.actors.get(self.player).map_or(Vec2::ZERO, |p| p.pos), spawned });
    }

    fn map_reloaded(&mut self, ctx: &mut Ctx, map: usize) {
        self.events.push(("map_reloaded", ctx.time.tick));
        let level = ctx.world.level().expect("a level");
        let spawned = level.maps.iter().find(|m| m.index == map).map_or(&[][..], |m| &m.spawned);
        self.reloads.push(spawned.iter().map(|s| (s.object, ctx.actors.get(s.actor).expect("alive").pos)).collect());
    }
}

/// A view of 256 by 128 pixels whose top-left is the world's (0, 0): the size of `halls.world`.
fn config() -> Config {
    let mut cfg = Config::new("levels");
    cfg.gfx = GfxConfig { virtual_size: (256, 128), guard: 8, max_sprites: 256, max_particles: 4096, ..Default::default() };
    cfg
}

/// The game, having done in `init` what `start` says.
fn game(start: Start) -> HeadlessGame<Traveller> {
    START.set(start);
    HeadlessGame::new(&config(), 1, Traveller::init).unwrap()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(DIR).join(name)
}

/// Copies the fixtures to a folder of the test's own, for a test that saves over them.
fn copies(name: &str) -> PathBuf {
    let dir = scratch(name);
    for entry in std::fs::read_dir(DIR).unwrap() {
        let from = entry.unwrap().path();
        std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
    }
    dir
}

/// The picture of the game as it is now, with no time passing.
fn picture(h: &mut HeadlessGame<Traveller>) -> Image {
    h.render();
    h.engine.renderer.read_final()
}

fn loaded_maps(h: &HeadlessGame<Traveller>) -> usize {
    h.engine.world.tilemaps.iter().filter(|m| m.is_loaded()).count()
}

fn player(h: &HeadlessGame<Traveller>) -> Actor {
    *h.engine.actors.get(h.engine.game.player).expect("the player is alive")
}

#[test]
fn a_level_asked_for_in_update_is_entered_at_the_end_of_that_tick() {
    let mut h = game(Start::default());
    h.engine.game.asks.push((0, fixture("cave.tmj"), "start".into()));
    // Three ticks in one frame, the first of which asks: the level is entered at the end
    // of that tick, not of the frame.
    h.engine.advance(3.0 / 60.0);

    assert_eq!(h.engine.game.events, vec![("update", 0), ("level_entered", 1), ("update", 1), ("update", 2)], "the hook follows the update that asked, with the tick counter moved on");
    assert_eq!(h.engine.game.answers, vec![Ok(())]);
    h.engine.tick();
    assert_eq!(h.engine.game.events.last(), Some(&("update", 3)));
    assert_eq!(h.engine.game.events.len(), 5, "the hook runs once for an entry");

    let world = &h.engine.world;
    let level = world.level().expect("the level is entered");
    assert_eq!((level.path.as_path(), level.entry.as_str(), level.maps.len()), (fixture("cave.tmj").as_path(), "start", 1));
    let map = &level.maps[0];
    assert_eq!((map.path.as_path(), map.origin), (fixture("cave.tmj").as_path(), Vec2::ZERO));
    assert!(world.tilemaps[map.index].is_loaded());
    assert_eq!(loaded_maps(&h), 1);
    assert_eq!(world.level_bounds(), Some((Vec2::ZERO, Vec2::new(128.0, 96.0))));
    assert!(world.solid_point(Vec2::new(4.0, 84.0)) && !world.solid_point(Vec2::new(4.0, 76.0)), "the map's solid ground collides");

    let arrival = &h.engine.game.arrivals[0];
    assert_eq!(arrival.spawned, vec![(3, Vec2::new(28.0, 80.0)), (4, Vec2::new(68.0, 48.0))], "each `spawn` object's actor stood at the middle of its bottom edge when the hook ran");
    let enemy = h.engine.actors.tag_bit("enemy").expect("the spawn objects' tag");
    assert_eq!(h.engine.actors.iter().filter(|(_, a)| a.tags & enemy != 0).count(), 2);
    assert_eq!(h.engine.actors.len(), 3, "the player and the two spawned");
    assert_eq!(arrival.player, Vec2::new(16.0, 80.0), "the player was put on the entry point `start`, a point object");
    assert_eq!(world.entry_point("east"), Some(Vec2::new(108.0, 80.0)), "a box's entry point is the middle of its bottom edge");
    assert!(h.engine.assets.errors().is_empty(), "{:?}", h.engine.assets.errors());
}

#[test]
fn a_level_asked_for_in_init_is_entered_before_the_first_update() {
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "east".into())), ..Default::default() });
    assert_eq!(h.engine.game.events, vec![("level_entered", 0)]);
    assert_eq!(player(&h).pos, Vec2::new(108.0, 80.0));
    h.engine.tick();
    assert_eq!(h.engine.game.events, vec![("level_entered", 0), ("update", 0)]);
}

/// Every pixel Tiled leaves clear is the engine's black sky, and every other has Tiled's colour.
fn assert_matches_tiled(ours: &Image, tiled: &Image) {
    assert_eq!((ours.0, ours.1), (tiled.0, tiled.1));
    let wrong: Vec<_> = (0..ours.0 * ours.1)
        .filter_map(|i| {
            let (o, t) = (&ours.2[i as usize * 4..][..3], &tiled.2[i as usize * 4..][..4]);
            let want = if t[3] == 0 { &[0, 0, 0][..] } else { &t[..3] };
            (o != want).then(|| (i % ours.0, i / ours.0, o.to_vec(), want.to_vec()))
        })
        .collect();
    assert!(wrong.is_empty(), "{} pixels differ from Tiled's picture, the first (x, y, ours, Tiled's): {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

#[test]
fn a_world_file_places_each_map_where_tiled_does() {
    let mut h = game(Start::default());
    h.engine.game.asks.push((0, fixture("halls.world"), "far".into()));
    h.step();

    let world = &h.engine.world;
    let level = world.level().expect("the level is entered");
    assert_eq!(level.path, fixture("halls.world"));
    let placed: Vec<_> = level.maps.iter().map(|m| (m.path.clone(), m.origin, world.tilemaps[m.index].origin)).collect();
    assert_eq!(placed, vec![(fixture("hall_a.tmj"), Vec2::ZERO, Vec2::ZERO), (fixture("hall_b.tmj"), Vec2::new(128.0, 32.0), Vec2::new(128.0, 32.0))]);
    assert_eq!(world.level_bounds(), Some((Vec2::ZERO, Vec2::new(256.0, 128.0))));
    let arrival = &h.engine.game.arrivals[0];
    assert_eq!(arrival.spawned, vec![(3, Vec2::new(44.0, 88.0)), (3, Vec2::new(148.0, 56.0))], "the second hall's objects lie 128 right and 32 down");
    assert_eq!(arrival.player, Vec2::new(228.0, 120.0), "the entry point `far` of the second hall");
    assert!(world.solid_point(Vec2::new(4.0, 92.0)) && world.solid_point(Vec2::new(252.0, 124.0)) && !world.solid_point(Vec2::new(4.0, 124.0)));

    // Tiled's own picture of the world, from `tmxrasterizer`.
    let tiled = decode_png(&fixture("halls.png")).unwrap();
    assert_matches_tiled(&picture(&mut h), &tiled);
}

#[test]
fn a_surviving_actor_is_kept_and_put_at_the_entry_point() {
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let id = h.engine.game.player;
    // A second survivor, made after the first entry, and an actor that is the level's.
    let friend = h.engine.actors.spawn(Actor { survives_level: true, gravity: 0.0, vel: Vec2::new(3.0, 0.0), ..Actor::at(Vec2::new(40.0, 40.0)) }).unwrap();
    let native = h.engine.actors.spawn(Actor::at(Vec2::new(50.0, 50.0))).unwrap();
    h.engine.game.asks.push((0, fixture("halls.world"), "west".into()));
    h.engine.tick();

    assert!(h.engine.actors.alive(id) && h.engine.actors.alive(friend), "survivors keep their handles");
    assert!(!h.engine.actors.alive(native), "an actor not marked goes with the level");
    for id in [id, friend] {
        let a = h.engine.actors.get(id).unwrap();
        assert_eq!((a.pos, a.prev, a.vel), (Vec2::new(8.0, 88.0), Vec2::new(8.0, 88.0), Vec2::ZERO), "at the entry point `west`, at rest");
    }
    assert_eq!(h.engine.actors.len(), 4, "two survivors and the two halls' spawn objects");

    h.engine.actors.get_mut(id).unwrap().pos = Vec2::new(77.0, 33.0);
    h.engine.enter_level(fixture("cave.tmj"), "").unwrap();
    assert_eq!(player(&h).pos, Vec2::new(77.0, 33.0), "with no entry point asked for, survivors stay where they are");
    assert_eq!(h.engine.world.level().unwrap().entry, "");
}

#[test]
fn a_level_that_cannot_be_entered_is_reported_and_changes_nothing() {
    let dir = copies("refused");
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let before = (h.engine.world.tilemaps[0].objects.len(), h.engine.actors.len(), player(&h).pos);
    std::fs::write(dir.join("broken.tmj"), "{ not a map").unwrap();
    std::fs::write(dir.join("lost.world"), r#"{ "maps": [ { "fileName": "gone.tmj", "x": 0, "y": 0 } ], "type": "world" }"#).unwrap();

    let cave = fixture("cave.tmj").display().to_string();
    let halls = fixture("halls.world").display().to_string();
    let refused: [(PathBuf, &str, String); 5] = [
        // An unknown entry point names those the level has; a name is the level's, not a map's.
        (fixture("cave.tmj"), "nowhere", format!("{cave}: no entry point named 'nowhere' (it has 'start', 'east')")),
        (fixture("halls.world"), "mid", format!("{halls}: more than one entry point is named 'mid' (in {} and {})", fixture("hall_a.tmj").display(), fixture("hall_b.tmj").display())),
        (dir.join("none.tmj"), "start", dir.join("none.tmj").display().to_string()),
        (dir.join("broken.tmj"), "start", dir.join("broken.tmj").display().to_string()),
        // The file at fault is the world's missing map.
        (dir.join("lost.world"), "", dir.join("gone.tmj").display().to_string()),
    ];
    for (tick, (level, entry, _)) in refused.iter().enumerate() {
        h.engine.game.asks.push((tick as u64, level.clone(), entry.to_string()));
    }
    for _ in 0..refused.len() {
        h.engine.tick();
    }

    let answers = &h.engine.game.answers[1..];
    assert_eq!(answers.len(), refused.len());
    for (answer, (level, entry, message)) in answers.iter().zip(&refused) {
        let err = answer.as_ref().expect_err(&format!("{} at '{entry}' is refused", level.display()));
        assert!(err.starts_with(message.as_str()), "{err}");
    }
    assert_eq!(h.engine.assets.errors(), answers.iter().map(|a| a.clone().unwrap_err()).collect::<Vec<_>>(), "each is reported as well as returned");
    assert_eq!(h.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), 1, "the game is told of no other level");
    let level = h.engine.world.level().unwrap();
    assert_eq!((level.path.clone(), level.entry.as_str()), (fixture("cave.tmj"), "start"));
    assert_eq!((h.engine.world.tilemaps[0].objects.len(), h.engine.actors.len(), player(&h).pos), before, "the level the game is in is as it was");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn entering_a_level_again_builds_it_again_from_its_file() {
    let dir = copies("again");
    let cave = dir.join("cave.tmj");
    let mut h = game(Start { level: Some((cave.clone(), "start".into())), ..Default::default() });
    h.engine.hot_reload.enabled = false;
    let ground = |h: &HeadlessGame<Traveller>| h.engine.world.solid_point(Vec2::new(4.0, 84.0));
    let spawned = |h: &HeadlessGame<Traveller>| h.engine.world.level().unwrap().maps[0].spawned.clone();

    // The game digs a tile out, and the level's two actors die.
    let first = spawned(&h);
    assert!(ground(&h));
    h.engine.world.tilemaps[0].set_cell(0, 0, 10, 0);
    assert!(!ground(&h));
    for s in &first {
        h.engine.actors.despawn(s.actor);
    }
    h.engine.tick();

    h.engine.enter_level(&cave, "east").unwrap();
    assert!(ground(&h), "the tile is back");
    let second = spawned(&h);
    assert_eq!(second.len(), 2);
    assert!(second.iter().all(|s| h.engine.actors.alive(s.actor)) && first.iter().all(|s| !h.engine.actors.alive(s.actor)), "its actors are new ones");
    assert_eq!(h.engine.actors.len(), 3);
    assert_eq!(loaded_maps(&h), 1, "the map before is unloaded, not kept beside the new one");

    add_spawn(&cave, 9, "newt", (88.0, 72.0));
    h.engine.enter_level(&cave, "east").unwrap();
    assert_eq!(spawned(&h).iter().map(|s| s.object).collect::<Vec<_>>(), vec![3, 4, 9], "a `spawn` object saved into the file since is read on the next entry");
    assert_eq!(h.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Saves a `spawn` object with id `id`, an 8 by 8 box at `at`, into the map's object layer.
fn add_spawn(map: &Path, id: u32, name: &str, at: (f64, f64)) {
    let mut doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(map).unwrap()).unwrap();
    let layers = doc["layers"].as_array_mut().unwrap();
    let things = layers.iter_mut().find(|l| l["type"] == "objectgroup").unwrap();
    things["objects"].as_array_mut().unwrap().push(serde_json::json!({
        "id": id, "name": name, "type": "spawn", "x": at.0, "y": at.1, "width": 8, "height": 8, "rotation": 0, "visible": true
    }));
    std::fs::write(map, serde_json::to_string(&doc).unwrap()).unwrap();
}

/// Sets a file's time of change `seconds` ahead, so that the next poll sees it as saved.
fn touch(path: &Path, seconds: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

/// Something a game puts in the world while in a level, which the level then owns.
struct Made {
    what: &'static str,
    make: fn(&mut Ctx),
    /// Whether it shows in a picture; an actor with no sheet does not.
    shows: bool,
}

const MADE: [Made; 9] = [
    Made { what: "a tile map loaded by hand", shows: true, make: |ctx| _ = ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, fixture("hall_b.tmj"), Vec2::new(128.0, 0.0), 30).unwrap() },
    Made {
        what: "terrain",
        shows: true,
        make: |ctx| ctx.world.create_terrain(64, 64, Vec2::new(160.0, 40.0), 40).generate_materials(|_, _| Some(([200, 180, 90, 255], Material::Rock))),
    },
    Made { what: "an actor", shows: false, make: |ctx| _ = ctx.actors.spawn(Actor::at(Vec2::new(60.0, 60.0))).unwrap() },
    Made { what: "a placed light", shows: true, make: |ctx| _ = ctx.lights.place(Light { intensity: 3.0, ..Light::point(Vec2::new(20.0, 70.0), 40.0) }).unwrap() },
    Made { what: "particles", shows: true, make: |ctx| ctx.burst(Vec2::new(60.0, 60.0), 400, 0.05, [255, 40, 40], 0, 100_000.0) },
    Made { what: "fluid", shows: true, make: |ctx| ctx.gfx.fluid_emit(Vec2::new(60.0, 100.0), [1.0, 0.2, 0.2, 1.0], 12.0) },
    Made {
        what: "paint",
        shows: true,
        make: |ctx| {
            let blood = ctx.gfx.sprite_from_rgba(8, 8, &[200, 30, 30, 255].repeat(64), (0, 0));
            ctx.gfx.paint(1, Paint::sprite(blood, Vec2::new(20.0, 88.0)));
        },
    },
    Made { what: "a flash effect", shows: true, make: |ctx| _ = ctx.fx.flash(Vec2::new(20.0, 70.0), 40.0, Color::WHITE, 3.0, 100_000) },
    Made {
        what: "a burst effect",
        shows: true,
        make: |ctx| _ = ctx.fx.spawn(BurstFx::new(Vec2::new(60.0, 60.0), Burst::new(Vec2::new(60.0, 60.0), 60).life(100_000.0, 100_000.0)).every_ticks(1).duration(100_000)),
    },
];

#[test]
fn nothing_the_level_before_owned_remains() {
    let effects = || game(Start { effects: true, ..Default::default() });
    // The halls as a game sees them that was in no level before and made nothing: in the
    // first frame, and three ticks on.
    let clean = {
        let mut h = effects();
        h.engine.enter_level(fixture("halls.world"), "west").unwrap();
        let first = picture(&mut h);
        for _ in 0..3 {
            h.step();
        }
        (first, picture(&mut h))
    };

    for made in &MADE {
        let mut h = effects();
        h.engine.enter_level(fixture("cave.tmj"), "start").unwrap();
        h.step();
        let cave = picture(&mut h);
        (made.make)(&mut h.engine.ctx());
        for _ in 0..3 {
            h.step();
        }
        if made.shows {
            assert!(picture(&mut h).2 != cave.2, "{} shows in the level it was made in", made.what);
        }

        // Made once more in the tick that asks, so that it also waits in a queue when the level is left.
        (made.make)(&mut h.engine.ctx());
        h.engine.game.asks.push((h.engine.time.tick, fixture("halls.world"), "west".into()));
        h.step();
        let world = &h.engine.world;
        let level = world.level().unwrap();
        assert_eq!(level.path, fixture("halls.world"), "{}", made.what);
        assert_eq!(loaded_maps(&h), 2, "{}: only the new level's maps are loaded", made.what);
        assert_eq!(level.maps.iter().map(|m| m.index).collect::<Vec<_>>(), vec![0, 1], "{}: a level's maps take the first indices, in the world file's order", made.what);
        assert!(world.terrain.is_none(), "{}: no terrain", made.what);
        assert!(h.engine.lights.is_empty(), "{}: no placed light", made.what);
        assert_eq!(h.engine.fx.active(), 0, "{}: no timed effect", made.what);
        let spawned: Vec<ActorId> = level.maps.iter().flat_map(|m| &m.spawned).map(|s| s.actor).collect();
        let others: Vec<ActorId> = h.engine.actors.iter().map(|(id, _)| id).filter(|id| !spawned.contains(id)).collect();
        assert_eq!(others, vec![h.engine.game.player], "{}: the only actor not of the new level is the survivor", made.what);
        assert!(picture(&mut h).2 == clean.0.2, "{}: the first frame of the new level is the one a game sees that made nothing", made.what);
        for _ in 0..3 {
            h.step();
        }
        assert!(picture(&mut h).2 == clean.1.2, "{}: nothing of it turns up in the new level later", made.what);
    }
}

#[test]
fn what_the_level_before_told_its_actors_is_forgotten() {
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let id = h.engine.game.player;
    h.engine.actors.get_mut(id).unwrap().hearing = DEFAULT_HEARING;
    let shout = |h: &mut HeadlessGame<Traveller>| assert!(h.engine.ctx().noise(Vec2::new(20.0, 80.0), 4.0));

    shout(&mut h);
    h.engine.tick();
    assert_eq!(h.engine.actors.sensed().len(), 1, "the player hears a noise in its level, and is told in the next tick");
    h.engine.tick();

    shout(&mut h);
    h.engine.game.asks.push((h.engine.time.tick, fixture("halls.world"), "west".into()));
    h.engine.tick();
    assert_eq!(h.engine.world.level().unwrap().path, fixture("halls.world"));
    assert!(h.engine.actors.sensed().is_empty(), "a noise of the level that is gone, at a place in it, is not told in the new one");
}

#[test]
fn a_map_of_the_level_unloaded_by_hand_is_the_levels_no_more() {
    let mut h = game(Start { level: Some((fixture("halls.world"), "west".into())), ..Default::default() });
    let hall_b = h.engine.world.level().unwrap().maps[1].index;
    assert_eq!(h.engine.world.entry_point("far"), Some(Vec2::new(228.0, 120.0)));

    let ctx = h.engine.ctx();
    assert!(ctx.assets.unload_tiled(ctx.gfx, &mut ctx.sim.world, hall_b));
    let world = &h.engine.world;
    assert_eq!(world.level_bounds(), Some((Vec2::ZERO, Vec2::new(128.0, 96.0))), "the bounds are those of the hall that is left");
    assert_eq!(world.entry_point("far"), None);

    // Another map loaded by hand takes the index, and is not the level's either.
    let ctx = h.engine.ctx();
    assert_eq!(ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, fixture("cave.tmj"), Vec2::new(400.0, 0.0), 10), Ok(hall_b));
    let world = &h.engine.world;
    assert_eq!(world.level_bounds(), Some((Vec2::ZERO, Vec2::new(128.0, 96.0))));
    assert_eq!(world.entry_point("start"), None);
}

#[test]
fn what_stays_with_the_game_is_untouched_by_a_level_change() {
    let (audio, mut output) = Audio::offline(48_000);
    START.set(Start { level: Some((fixture("cave.tmj"), "start".into())), effects: true });
    let mut h = HeadlessGame::with_audio(&config(), 1, audio, Traveller::init).unwrap();

    let palette = Palette::from_hex(&[0x101018, 0x808080, 0xa05a32, 0xffffff]);
    let mut ctx = h.engine.ctx();
    ctx.gfx.settings.bloom = 0.7;
    ctx.gfx.settings.light_bands = 5.0;
    ctx.gfx.set_palette(Some(palette.clone()));
    ctx.weather.set_climate(Climate::temperate());
    let tone: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    let music = ctx.audio.play_music(&Sound::from_samples(48_000, 1, tone).unwrap(), 0.0);
    let hero = ctx.assets.load_sheet(ctx.gfx, "hero", "assets/player.aseprite", Pivot::BottomCenter).unwrap();
    let art = ctx.assets.load_png(ctx.gfx, fixture("tiles.png"), Pivot::TopLeft).unwrap();
    ctx.fx.transition(Transition::fade(600));
    h.engine.game.art = Some(art);
    #[cfg(feature = "lua")]
    let walker = {
        let mut ctx = h.engine.ctx();
        ctx.scripts.load_source("walker", "steps = 0\nreturn { update = function(self) steps = steps + 1; self.health = steps end }").unwrap();
        // A scripted actor of the level: it goes, and an actor of the next level takes its slot.
        ctx.spawn_scripted("walker", Actor::at(HOME)).unwrap();
        ctx.spawn_scripted("walker", Actor { survives_level: true, gravity: 0.0, collides: false, ..Actor::at(HOME) }).unwrap()
    };
    for _ in 0..5 {
        h.step();
    }
    let kept = |h: &mut HeadlessGame<Traveller>| {
        let art_drawn = picture(h).2[((ART_AT.y as usize + 4) * 256 + ART_AT.x as usize + 4) * 4..][..3].to_vec();
        let e = &h.engine;
        (format!("{:?}", e.renderer.settings), e.renderer.palette().cloned(), e.weather.is_on(), e.weather.state(), format!("{:?}", e.weather.readings()), e.audio.music(), e.assets.find("hero"), art_drawn, e.fx.transition_running())
    };
    let before = kept(&mut h);
    assert_eq!((before.1.as_ref(), before.2, before.5, before.6, before.8), (Some(&palette), true, Some(music), Some(hero), true));
    assert_ne!(before.7, vec![0, 0, 0], "the loaded picture is drawn");

    h.engine.enter_level(fixture("halls.world"), "far").unwrap();
    assert!(kept(&mut h) == before, "settings, palette, weather, music, loaded art and the transition are as they were");
    let mut heard = [0.0; 512];
    output.render(&mut heard);
    assert!(output.mixer().is_playing(music) && heard.iter().any(|s| s.abs() > 0.05), "the music plays on");
    #[cfg(feature = "lua")]
    {
        let steps = h.engine.actors.get(walker).unwrap().health;
        assert_eq!(steps, 10.0, "two walkers counted for five ticks");
        h.step();
        assert_eq!(h.engine.actors.get(walker).unwrap().health, steps + 1.0, "the surviving walker's script runs on with what it counted; the walker that left counts no more");
        let level = h.engine.world.level().unwrap();
        assert!(level.maps.iter().flat_map(|m| &m.spawned).all(|s| h.engine.actors.get(s.actor).unwrap().health == 0.0), "the new level's actors run no script of the old one's");
        let another = h.engine.ctx().spawn_scripted("walker", Actor::at(HOME)).unwrap();
        h.step();
        assert_eq!(h.engine.actors.get(another).unwrap().health, steps + 3.0, "a behaviour loaded before the change is there to give to a new actor");
        assert!(h.engine.scripts.errors().is_empty(), "{:?}", h.engine.scripts.errors());
    }
}

#[test]
fn an_actor_marked_to_survive_is_marked_after_a_world_save_is_loaded() {
    let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let save = h.engine.save_world().unwrap();
    let id = h.engine.game.player;
    h.engine.actors.get_mut(id).unwrap().survives_level = false;
    h.engine.load_world(&save).unwrap();
    assert!(player(&h).survives_level);
}

#[test]
fn saving_a_map_of_the_level_while_the_game_runs_reloads_that_map() {
    let dir = copies("reload");
    let mut h = game(Start { level: Some((dir.join("halls.world"), "west".into())), ..Default::default() });
    h.engine.hot_reload.enabled = true;
    h.step();
    let level = h.engine.world.level().unwrap().clone();
    let (rat, owl) = (level.maps[0].spawned[0], level.maps[1].spawned[0]);
    let hall_b = level.maps[1].index;
    assert_eq!((rat.object, owl.object), (3, 3));

    add_spawn(&dir.join("hall_b.tmj"), 9, "newt", (88.0, 72.0));
    touch(&dir.join("hall_b.tmj"), 5);
    for _ in 0..=POLL_INTERVAL_FRAMES {
        h.step();
    }

    let game = &h.engine.game;
    assert_eq!(game.events.iter().filter(|e| e.0 == "map_reloaded").count(), 1, "the game is told of the one map, as before levels");
    assert_eq!(game.events.iter().filter(|e| e.0 == "level_entered").count(), 1, "the level is not entered again");
    assert_eq!(game.reloads, vec![vec![(3, Vec2::new(148.0, 56.0)), (9, Vec2::new(220.0, 112.0))]], "when the game was told, the engine had spawned the map's new objects where the map lies");
    let world = &h.engine.world;
    let now = world.level().unwrap();
    assert_eq!((now.maps[1].index, world.tilemaps[hall_b].origin), (hall_b, Vec2::new(128.0, 32.0)), "the map keeps its index and its place");
    assert_eq!(world.tilemaps[hall_b].objects.len(), 4);
    assert!(!h.engine.actors.alive(owl.actor), "the actor from the old object is gone");
    assert!(now.maps[1].spawned.iter().all(|s| h.engine.actors.alive(s.actor)));
    assert_eq!(now.maps[0].spawned, vec![rat], "the other hall is as it was");
    assert!(h.engine.actors.alive(rat.actor));
    assert_eq!(player(&h).pos, Vec2::new(8.0, 88.0), "the player stays where it is");
    assert_eq!(h.engine.actors.len(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_level_whose_tiles_do_not_fit_is_reported_and_leaves_no_level() {
    // A small sprite table, so that filling it is quick.
    let mut cfg = config();
    cfg.gfx.max_sprite_ids = 512;
    START.set(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let mut h = HeadlessGame::new(&cfg, 1, Traveller::init).unwrap();
    let before = player(&h).pos;
    // The sprite table is filled, and one place in it freed. Leaving the cave frees its two
    // tiles, so three are free: the first hall's two tiles fit, the second hall's do not.
    let mut filler = Vec::new();
    while let Ok(sprite) = h.engine.renderer.add_sprite(1, 1, &[255; 4], None, (0, 0)) {
        filler.push(sprite);
    }
    h.engine.renderer.free_sprite(filler.pop().unwrap());
    h.engine.game.asks.push((0, fixture("halls.world"), "west".into()));
    h.engine.tick();

    assert_eq!(h.engine.game.answers, vec![Ok(()), Ok(())], "the files are good, so the level is asked for");
    let errors = h.engine.assets.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with(&fixture("hall_b.tmj").display().to_string()) && errors[0].ends_with("; no level is entered"), "{errors:?}");
    assert!(h.engine.world.level().is_none());
    assert_eq!(loaded_maps(&h), 0, "the hall that fitted is taken away again, and the cave is gone");
    assert_eq!(h.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), 1, "the game is not told of a level it is not in");
    assert_eq!((h.engine.actors.len(), player(&h).pos), (1, before), "the survivor stays where it stood");

    for sprite in filler {
        h.engine.renderer.free_sprite(sprite);
    }
    h.engine.enter_level(fixture("halls.world"), "west").unwrap();
    assert_eq!(loaded_maps(&h), 2, "with room again, the same level is entered");
}

#[test]
fn a_rewind_does_not_go_back_past_a_level_entry() {
    // With the edit logs that a rewind over edited ground needs, and without.
    for edits in [0, 4096] {
        let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
        h.engine.world.keep_edits(edits);
        h.engine.keep_rewind(240);
        for _ in 0..20 {
            h.engine.tick();
        }
        h.engine.game.asks.push((20, fixture("halls.world"), "west".into()));
        for _ in 0..10 {
            h.engine.tick();
        }
        assert!(h.engine.time.rewind_range() <= 9, "the rewind reaches back to the entry at most: {}", h.engine.time.rewind_range());

        // 25 ticks back is inside the cave.
        h.engine.time.rewind(25);
        h.engine.tick();
        let world = &h.engine.world;
        assert_eq!(world.level().unwrap().path, fixture("halls.world"));
        assert_eq!((loaded_maps(&h), h.engine.actors.len()), (2, 3), "nothing of the cave comes back");
        assert!(h.engine.time.tick > 20, "time is not taken back past the entry: tick {}", h.engine.time.tick);
    }
}

/// A save of the game, written to disk and read again: what a game that quit would load.
fn through_disk(save: &WorldSave, name: &str) -> WorldSave {
    let dir = scratch(name);
    let path = dir.join("level.vlsave");
    save.write_file(&path).unwrap();
    let read = WorldSave::read_file(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    read
}

/// A game that has played a while in the halls: the player walks, so that it is not where
/// the entry point left it.
fn played_in_halls() -> HeadlessGame<Traveller> {
    let mut h = game(Start { level: Some((fixture("halls.world"), "west".into())), ..Default::default() });
    for t in 0..30 {
        let id = h.engine.game.player;
        h.engine.actors.get_mut(id).unwrap().vel = Vec2::new(0.5, if t % 2 == 0 { 0.25 } else { -0.25 });
        h.step();
    }
    h
}

/// `same_tile_ids`: the engine made the halls' tiles in the same order, so that its tile cells hold the same numbers.
fn assert_in_halls_as(h: &HeadlessGame<Traveller>, was: &HeadlessGame<Traveller>, same_tile_ids: bool) {
    let level = h.engine.world.level().expect("the save's level is entered");
    assert_eq!((level.path.as_path(), level.entry.as_str(), level.maps.len()), (fixture("halls.world").as_path(), "west", 2));
    assert_eq!(loaded_maps(h), 2, "the halls' maps are loaded, and no others");
    assert_eq!((player(h).pos, player(h).vel), (player(was).pos, player(was).vel));
    assert_eq!(h.engine.actors.len(), was.engine.actors.len());
    if same_tile_ids {
        assert_eq!(h.engine.state_hash(), was.engine.state_hash());
    }
}

#[test]
fn a_world_save_taken_inside_a_level_restores_in_a_fresh_engine() {
    let mut was = played_in_halls();
    let save = through_disk(&was.engine.save_world().unwrap(), "fresh_engine");
    assert_eq!(save.cpu.world.level.as_ref().map(|l| (l.path.as_str(), l.entry.as_str())), Some((fixture("halls.world").to_str().unwrap(), "west")));

    let mut fresh = game(Start::default());
    assert!(fresh.engine.world.level().is_none() && loaded_maps(&fresh) == 0, "the fresh engine has no maps loaded: the save has to bring them");
    fresh.engine.load_world(&save).unwrap();
    assert_in_halls_as(&fresh, &was, true);
    assert!(picture(&mut fresh) == picture(&mut was), "the same picture");
    for _ in 0..30 {
        was.step();
        fresh.step();
        assert_eq!(fresh.engine.state_hash(), was.engine.state_hash(), "the loaded game plays on as the saved one did");
    }
}

#[test]
fn a_world_save_taken_inside_a_level_restores_from_inside_a_different_level() {
    let mut was = played_in_halls();
    let save = was.engine.save_world().unwrap();

    let mut elsewhere = game(Start { level: Some((fixture("cave.tmj"), "east".into())), ..Default::default() });
    let native = elsewhere.engine.actors.spawn(Actor::at(Vec2::new(50.0, 50.0))).unwrap();
    assert_eq!((loaded_maps(&elsewhere), elsewhere.engine.actors.len()), (1, 4));
    elsewhere.engine.load_world(&save).unwrap();

    assert_in_halls_as(&elsewhere, &was, false);
    assert!(!elsewhere.engine.actors.alive(native), "nothing of the cave stays");
    assert!(picture(&mut elsewhere) == picture(&mut was), "the same picture");
}

#[test]
fn a_world_save_names_the_level_it_was_taken_in_so_the_load_enters_it_with_the_hook() {
    let mut was = played_in_halls();
    let save = was.engine.save_world().unwrap();
    let mut other = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    other.engine.load_world(&save).unwrap();
    let arrived = other.engine.game.arrivals.last().unwrap();
    assert_eq!((arrived.level.as_path(), arrived.entry.as_str()), (fixture("halls.world").as_path(), "west"), "the game is told which level it is in, as for any entry");
    assert_eq!(other.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), 2);
}

#[test]
fn a_world_save_whose_level_cannot_be_read_is_refused_and_changes_nothing() {
    let dir = copies("gone_level");
    let mut was = game(Start { level: Some((dir.join("cave.tmj"), "start".into())), ..Default::default() });
    was.step();
    let save = was.engine.save_world().unwrap();
    let mut other = game(Start { level: Some((fixture("halls.world"), "west".into())), ..Default::default() });
    other.step();
    let before = (other.engine.state_hash(), loaded_maps(&other), other.engine.game.events.len());
    std::fs::remove_file(dir.join("cave.tmj")).unwrap();
    let err = other.engine.load_world(&save).unwrap_err();
    assert!(err.starts_with(&dir.join("cave.tmj").display().to_string()), "{err}");
    assert_eq!((other.engine.state_hash(), loaded_maps(&other), other.engine.game.events.len()), before);
    assert_eq!(other.engine.world.level().unwrap().path, fixture("halls.world"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_world_save_of_a_game_that_never_entered_a_level_saves_and_loads_as_before() {
    let mut was = game(Start::default());
    for _ in 0..10 {
        was.step();
    }
    let save = was.engine.save_world().unwrap();
    assert!(save.cpu.world.level.is_none());
    let mut fresh = game(Start::default());
    fresh.engine.load_world(&through_disk(&save, "no_level")).unwrap();
    assert!(fresh.engine.world.level().is_none());
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash());
    assert_eq!(fresh.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), 0);

    // From inside a level, it is the maps it has that must match, as before levels.
    let mut inside = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let err = inside.engine.load_world(&save).unwrap_err();
    assert!(err.contains("0 loaded tilemaps"), "{err}");
    assert_eq!(inside.engine.world.level().unwrap().path, fixture("cave.tmj"));
}

#[test]
fn a_world_save_of_the_previous_format_still_loads() {
    let mut was = game(Start::default());
    was.step();
    let mut old = was.engine.save_world().unwrap();
    old.format_version = OLDEST_SAVE_FORMAT_VERSION;
    let mut fresh = game(Start::default());
    fresh.engine.load_world(&old).unwrap();
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash());
    old.format_version = OLDEST_SAVE_FORMAT_VERSION - 1;
    assert!(fresh.engine.load_world(&old).unwrap_err().contains("unsupported world save format version"));
    old.format_version = SAVE_FORMAT_VERSION + 1;
    assert!(fresh.engine.load_world(&old).is_err());
}

#[test]
fn holding_rewind_across_a_level_change_stops_at_the_entry_and_brings_back_nothing_of_the_old_level() {
    // Entering another level, and entering the same one again (same maps, same count).
    for (second, entry) in [("halls.world", "west"), ("cave.tmj", "start")] {
        for edits in [0, 4096] {
            let mut h = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
            h.engine.world.keep_edits(edits);
            h.engine.keep_rewind(240);
            for _ in 0..20 {
                h.engine.tick();
            }
            h.engine.game.asks.push((20, fixture(second), entry.into()));
            for _ in 0..30 {
                h.engine.tick();
            }
            let entered = h.engine.game.events.iter().filter(|e| e.0 == "level_entered").map(|e| e.1).last().unwrap();
            let now = h.engine.time.tick;
            assert!(h.engine.time.rewind_range() <= now - entered + 1, "the rewind reaches back to the entry at most");

            h.engine.time.rewinding(true);
            let mut ticks = Vec::new();
            for _ in 0..200 {
                h.engine.tick();
                ticks.push(h.engine.time.tick);
            }
            assert!(ticks.windows(2).all(|w| w[1] <= w[0]), "time only goes back while held: {ticks:?}");
            let floor = *ticks.last().unwrap();
            assert_eq!(floor, entered, "time stands at the first tick of the new level ({second}, {edits} edits)");
            assert!(ticks.iter().filter(|&&t| t == floor).count() > 100, "and stays there while rewind is held: {ticks:?}");
            assert!(h.engine.time.is_rewinding(), "the game decides when to let go; the engine does not drop it");
            let level = h.engine.world.level().unwrap();
            assert_eq!((level.path.as_path(), level.entry.as_str()), (fixture(second).as_path(), entry));
            let id = h.engine.game.player;
            assert_eq!(h.engine.actors.get(id).unwrap().pos, h.engine.world.entry_point(entry).unwrap(), "the player stands where the entry put it: nothing of the old level's play came back");
            assert_eq!((loaded_maps(&h), h.engine.actors.len()), (level.maps.len(), 3), "the player and the level's two");

            h.engine.time.rewinding(false);
            h.engine.tick();
            h.engine.tick();
            assert_eq!(h.engine.time.tick, floor + 2, "time plays forward from the entry");
            assert_eq!(h.engine.world.level().unwrap().path, fixture(second));
        }
    }
}

#[test]
fn a_save_file_of_the_previous_format_reads_and_loads() {
    let mut was = game(Start::default());
    was.step();
    let mut old = was.engine.save_world().unwrap();
    old.format_version = OLDEST_SAVE_FORMAT_VERSION;
    let read = through_disk(&old, "format_5");
    assert_eq!(read.format_version, OLDEST_SAVE_FORMAT_VERSION);
    let mut fresh = game(Start::default());
    fresh.engine.load_world(&read).unwrap();
    assert_eq!(fresh.engine.state_hash(), was.engine.state_hash());
}

/// A game that refuses the game state of any save, and, with `ask`, asks for another level
/// every time it is told a level was entered.
#[derive(Clone)]
struct Strict {
    entered: u32,
}

thread_local! {
    static ASK: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

impl Strict {
    fn init(_ctx: &mut Ctx) -> Self {
        Strict { entered: 0 }
    }
}

impl Game for Strict {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _frame: &mut Frame) {}
    fn level_entered(&mut self, ctx: &mut Ctx) {
        self.entered += 1;
        if let Some(path) = ASK.with_borrow(Clone::clone) {
            ctx.enter_level(path, "start").unwrap();
        }
    }
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(Some(vec![1]))
    }
    fn load_state(&mut self, _game_version: &str, _bytes: &[u8]) -> Result<(), String> {
        Err("this save is from another version of the game".into())
    }
}

fn strict_in(level: &str, entry: &str) -> HeadlessGame<Strict> {
    let mut h = HeadlessGame::new(&config(), 1, Strict::init).unwrap();
    h.engine.enter_level(fixture(level), entry).unwrap();
    h.step();
    h
}

fn level_of(h: &HeadlessGame<Strict>) -> Option<PathBuf> {
    h.engine.world.level().map(|l| l.path.clone())
}

#[test]
fn a_game_state_refused_after_the_level_was_entered_leaves_the_engine_in_the_saved_level() {
    let save = strict_in("halls.world", "west").engine.save_world().unwrap();

    let mut other = strict_in("cave.tmj", "start");
    let spawned = other.engine.actors.spawn(Actor::at(Vec2::new(50.0, 50.0))).unwrap();
    let hooks = other.engine.game.entered;
    assert!(other.engine.load_world(&save).is_err());
    assert_eq!(level_of(&other), Some(fixture("halls.world")), "the engine is in the level the save names");
    assert_eq!(other.engine.game.entered, hooks + 1, "the hook ran");
    assert!(!other.engine.actors.alive(spawned), "the old level's actors are gone");
}

#[test]
fn a_failed_load_drops_the_level_the_hook_asked_for() {
    let save = strict_in("halls.world", "west").engine.save_world().unwrap();

    let mut other = strict_in("cave.tmj", "start");
    ASK.set(Some(fixture("cave.tmj")));
    assert!(other.engine.load_world(&save).is_err());
    ASK.set(None);
    other.step();
    other.step();
    assert_eq!(level_of(&other), Some(fixture("halls.world")), "the level the hook asked for is not entered at the end of the tick");
}

#[test]
fn a_gpu_state_that_does_not_fit_refuses_a_load_with_nothing_changed() {
    let mut was = game(Start { effects: true, ..Default::default() });
    was.engine.enter_level(fixture("halls.world"), "west").unwrap();
    was.step();
    let mut save = was.engine.save_world().unwrap();
    save.gpu.as_mut().unwrap().fluid.as_mut().expect("the save holds fluid").vel_bytes.pop();

    let mut other = game(Start { effects: true, ..Default::default() });
    other.engine.enter_level(fixture("cave.tmj"), "start").unwrap();
    other.step();
    let (hash, hooks) = (other.engine.state_hash(), other.engine.game.events.iter().filter(|e| e.0 == "level_entered").count());
    assert!(other.engine.load_world(&save).is_err());
    assert_eq!(other.engine.world.level().unwrap().path, fixture("cave.tmj"), "still in its own level");
    assert_eq!(other.engine.game.events.iter().filter(|e| e.0 == "level_entered").count(), hooks, "the hook did not run");
    assert_eq!(other.engine.state_hash(), hash);
}

#[test]
fn a_world_save_of_format_5_that_names_a_level_is_refused_with_nothing_changed() {
    let mut inside = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    let mut save = inside.engine.save_world().unwrap();
    assert!(save.cpu.world.level.is_some());
    save.format_version = OLDEST_SAVE_FORMAT_VERSION;
    let mut fresh = game(Start::default());
    let before = fresh.engine.state_hash();
    let refused = fresh.engine.load_world(&save).unwrap_err();
    assert!(refused.contains("names a level"), "{refused}");
    assert_eq!((fresh.engine.state_hash(), fresh.engine.world.level().is_none()), (before, true));
}

#[test]
fn a_world_save_in_a_level_with_a_moving_solid_loads_both_and_a_bad_solids_section_changes_nothing() {
    let mut inside = game(Start { level: Some((fixture("cave.tmj"), "start".into())), ..Default::default() });
    inside.engine.world.solids.add_box(IVec2::new(10, 10), UVec2::new(8, 4)).unwrap();
    inside.step();
    let save = inside.engine.save_world().unwrap();
    assert!(save.cpu.world.level.is_some() && save.cpu.world.solids.is_some());

    let mut fresh = game(Start::default());
    fresh.engine.load_world(&save).unwrap();
    assert_eq!(fresh.engine.world.level().unwrap().path, fixture("cave.tmj"));
    assert_eq!(fresh.engine.state_hash(), inside.engine.state_hash(), "the level is entered and the solid is back");

    let mut bad = save.clone();
    bad.cpu.world.solids.as_mut().unwrap().slots.clear();
    let mut other = game(Start::default());
    let (before, entered_before) = (other.engine.state_hash(), other.engine.game.events.len());
    let refused = other.engine.load_world(&bad).unwrap_err();
    assert!(refused.contains("Moving Solid"), "{refused}");
    assert_eq!((other.engine.state_hash(), other.engine.game.events.len(), other.engine.world.level().is_none()), (before, entered_before, true), "the level was not entered");
}
