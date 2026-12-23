//! Moving Solids spawned from a Tiled map and owned by a level. The map is written by
//! `tests/assets/tiled/solids/make.mjs`. These need a GPU adapter (a software one is fine).

#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::engine::hot_reload::POLL_INTERVAL_FRAMES;
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::world::MapSolid;
use voidlith::world::tilemap::Prop;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/solids";
const CAVE: &str = "tests/assets/tiled/levels/cave.tmj";

const LIFT: &str = "return {
    spawn = function(self) self.vel = vec2(self.props.speed, 0) end,
}";
const CRUSHER: &str = "return {
    spawn = function(self) self.vel = vec2(0, 1) end,
}";

thread_local! {
    static LEVEL: RefCell<PathBuf> = RefCell::default();
}

#[derive(Clone)]
struct Mover {
    asks: Vec<(u64, PathBuf, String)>,
    own: Option<SolidId>,
    entered: Vec<Vec<MapSolid>>,
}

impl Mover {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.scripts.load_source("test_lift", LIFT).unwrap();
        ctx.scripts.load_source("test_crusher", CRUSHER).unwrap();
        let level = LEVEL.with_borrow(Clone::clone);
        ctx.enter_level(&level, "start").unwrap();
        Mover { asks: Vec::new(), own: None, entered: Vec::new() }
    }
}

impl Game for Mover {

    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        for (_, level, entry) in self.asks.iter().filter(|ask| ask.0 == tick) {
            ctx.enter_level(level, entry).unwrap();
        }
        if tick == 2 && self.own.is_none() {
            self.own = ctx.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).ok();
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(96.0, 48.0));
    }

    fn level_entered(&mut self, ctx: &mut Ctx) {
        let level = ctx.world.level().expect("the hook runs inside a level");
        self.entered.push(level.maps.iter().flat_map(|m| m.solids.iter().copied()).collect());
    }
}

fn config() -> Config {
    let mut cfg = Config::new("solids_level");
    cfg.gfx = GfxConfig { virtual_size: (192, 96), guard: 8, max_sprites: 64, max_particles: 64, ..Default::default() };
    cfg
}

fn game(level: &Path) -> HeadlessGame<Mover> {
    LEVEL.set(level.to_path_buf());
    HeadlessGame::new(&config(), 1, Mover::init).unwrap()
}

fn lift_map() -> PathBuf {
    Path::new(DIR).join("lift.tmj")
}

fn solid(h: &HeadlessGame<Mover>, id: SolidId) -> MovingSolid {
    h.engine.world.solids.get(id).expect("the solid is there")
}

fn made(h: &HeadlessGame<Mover>) -> Vec<MapSolid> {
    h.engine.world.level().expect("a level").maps.iter().flat_map(|m| m.solids.iter().copied()).collect()
}

fn by_object(h: &HeadlessGame<Mover>, object: u32) -> SolidId {
    made(h).iter().find(|m| m.object == object).unwrap_or_else(|| panic!("object {object} made no solid")).solid
}

#[test]
fn a_solid_object_spawns_a_moving_solid_with_its_script_when_the_level_is_entered() {
    let mut h = game(&lift_map());
    let errors = h.engine.assets.take_errors();
    assert_eq!(made(&h).iter().map(|m| m.object).collect::<Vec<_>>(), [2, 3, 4, 5], "one for each `solid` object that has a shape, in file order");
    assert_eq!(h.engine.game.entered.len(), 1, "level_entered ran once, with the solids already there");
    assert_eq!(h.engine.game.entered[0], made(&h));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("map object 6 ('flat')") && errors[0].contains("the shape has no pixel"), "the point has no shape: {errors:?}");
    assert_eq!(h.engine.world.solids.len(), 4);

    let lift = solid(&h, by_object(&h, 2));
    assert_eq!((lift.pos, lift.size, lift.pixels), (IVec2::new(40, 72), UVec2::new(24, 4), 0), "a box is the object's rectangle");
    assert_eq!(lift.color, [0xc0, 0x40, 0x20], "the colour member");
    assert_eq!(lift.layer, 11, "the engine layer of its object layer, above the ground's 10");
    assert_eq!(lift.vel, Vec2::new(1.0, 0.0), "the script's `spawn` ran and read the object's property `speed`");
    let crusher = solid(&h, by_object(&h, 3));
    assert_eq!((crusher.pos, crusher.size, crusher.color), (IVec2::new(120, 8), UVec2::new(16, 8), [112, 112, 124]), "the project's default colour");
    assert_eq!(crusher.vel, Vec2::new(0.0, 1.0));
    let wall = solid(&h, by_object(&h, 5));
    assert_eq!((wall.pos, wall.size, wall.vel), (IVec2::new(176, 48), UVec2::new(8, 32), Vec2::ZERO), "no behaviour, no script");

    let plate_id = by_object(&h, 4);
    let plate = solid(&h, plate_id);
    assert_eq!((plate.pos, plate.size, plate.pixels), (IVec2::new(152, 48), UVec2::new(16, 8), 128), "a tile object is its picture, stretched to the object's size, from its top-left");
    let brown = h.engine.world.solids.pixels(plate_id).all(|(_, p)| p.rgba == [150, 90, 50, 255]);
    assert!(brown, "in the colours of tile 2");

    for _ in 0..20 {
        h.step();
    }
    assert_eq!(solid(&h, by_object(&h, 2)).pos.x, 60, "the lift moves at a pixel a tick from its script's velocity");
    assert!(solid(&h, by_object(&h, 3)).pos.y > 8 + 15, "the crusher falls");
    assert_eq!(h.engine.scripts.take_errors(), Vec::<String>::new());
}

#[test]
fn a_solid_spawned_from_a_map_without_its_behaviour_loaded_is_reported_and_still_there() {
    #[derive(Clone)]
    struct Bare;
    impl Bare {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.enter_level(LEVEL.with_borrow(Clone::clone), "start").unwrap();
            Bare
        }
    }

    impl Game for Bare {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    LEVEL.set(lift_map());
    let mut h = HeadlessGame::new(&config(), 1, Bare::init).unwrap();
    h.step();
    assert_eq!(h.engine.world.solids.len(), 4);
    let errors = h.engine.scripts.take_errors();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors.iter().all(|e| e.contains("there is no behaviour named 'test_")), "{errors:?}");
}

#[test]
fn leaving_a_level_removes_every_solid_it_owns() {
    let mut h = game(&lift_map());
    let from_map = made(&h);
    assert_eq!(from_map.len(), 4);
    for _ in 0..3 {
        h.step();
    }
    let own = h.engine.game.own.expect("the game made a solid of its own in the level");
    assert_eq!(h.engine.world.solids.len(), 5);
    let before_ids: Vec<SolidId> = from_map.iter().map(|m| m.solid).chain([own]).collect();

    h.engine.game.asks.push((4, PathBuf::from(CAVE), "start".into()));
    for _ in 0..3 {
        h.step();
    }
    let world = &h.engine.world;
    assert_eq!(world.level().unwrap().path, Path::new(CAVE), "the cave is entered");
    assert!(world.solids.is_empty(), "no solid of the level before is left, whoever made it");
    assert!(before_ids.iter().all(|id| world.solids.get(*id).is_none()), "their handles name nothing");
    assert!(world.level().unwrap().maps.iter().all(|m| m.solids.is_empty()), "the cave has no solid objects");

    h.engine.game.asks.push((8, lift_map(), "start".into()));
    for _ in 0..5 {
        h.step();
    }
    let again = made(&h);
    assert_eq!(again.len(), 4);
    assert!(again.iter().all(|m| before_ids.iter().all(|old| *old != m.solid)));
    assert_eq!(h.engine.world.solids.len(), 4);
    let lift = solid(&h, by_object(&h, 2));
    assert_eq!(lift.pos.x, 40 + 2, "its script ran again from its spawn: entered at the end of tick 8, it moved in ticks 9 and 10");
}

#[test]
fn a_saved_map_replaces_the_solids_it_made() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("solids_level_reload");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["lift.tmj", "tiles.png"] {
        std::fs::copy(Path::new(DIR).join(f), dir.join(f)).unwrap();
    }
    let mut h = game(&dir.join("lift.tmj"));
    h.engine.hot_reload.enabled = true;
    h.step();
    let old = by_object(&h, 2);

    let mut map: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("lift.tmj")).unwrap()).unwrap();
    let objects = map["layers"][1]["objects"].as_array_mut().unwrap();
    objects.iter_mut().find(|o| o["name"] == "lift").unwrap()["x"] = 96.into();
    std::fs::write(dir.join("lift.tmj"), serde_json::to_string_pretty(&map).unwrap()).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(dir.join("lift.tmj")).unwrap().set_modified(later).unwrap();
    for _ in 0..=POLL_INTERVAL_FRAMES {
        h.step();
    }

    let world = &h.engine.world;
    assert!(world.solids.get(old).is_none(), "the solid of the old object is removed");
    assert_eq!(made(&h).len(), 4, "and the map's solids are made again, not added to");
    let world = &h.engine.world;
    assert_eq!(world.solids.len(), 5, "the four of the map, and the one the game made, which a saved map does not touch");
    let lift = solid(&h, by_object(&h, 2));
    assert_eq!(lift.pos.y, 72);
    assert!(lift.pos.x >= 96, "the new object's place, then moved by the script: {}", lift.pos.x);
    assert_eq!(lift.vel, Vec2::new(1.0, 0.0), "the script was attached to the new solid");
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Clone)]
struct Remover(SolidId);

impl Remover {
    fn init(ctx: &mut Ctx) -> Self {
        let script = "return { update = function(self) self.vel = vec2(if time.tick() < 25 then 1 else 0, 0) end }";
        ctx.scripts.load_source("until_25", script).unwrap();
        let id = ctx.world.solids.add_box(IVec2::new(0, 10), UVec2::new(8, 4)).unwrap();
        ctx.attach_solid(id, "until_25", &[]);
        // Another solid, so that the engine runs the scripts of solids after the first is removed.
        ctx.world.solids.add_box(IVec2::new(0, 60), UVec2::new(8, 4)).unwrap();
        Remover(id)
    }
}

impl Game for Remover {

    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 30 {
            ctx.world.solids.remove(self.0);
        }
    }

    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_rewind_that_brings_back_a_removed_solid_brings_its_script_back_with_it() {
    let mut h = HeadlessGame::new(&config(), 1, Remover::init).unwrap();
    let id = h.engine.game.0;
    let mut ring = Rewind::new(120);
    for _ in 0..40 {
        h.engine.record(&mut ring);
        h.engine.tick();
    }
    assert!(h.engine.world.solids.get(id).is_none(), "removed at tick 30");

    assert_eq!(h.engine.rewind(&mut ring, 20), Ok(20));
    let back = h.engine.world.solids.get(id).expect("the solid is back");
    assert_eq!((back.pos.x, back.vel.x), (20, 1.0), "the solid is back where it was, moving");
    for _ in 0..8 {
        h.engine.record(&mut ring);
        h.engine.tick();
    }
    let later = h.engine.world.solids.get(id).expect("alive until the game removes it again at 30");
    assert_eq!((later.pos.x, later.vel.x), (25, 0.0), "its script went on: it stopped itself at tick 25, as the first time");
}

thread_local! {
    static ENTER_IN_INIT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    static OWN_SCRIPTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Its scripts speed a solid up a pixel a tick each step, so that a solid with no script is
/// told from one that has it.
#[derive(Clone)]
struct Accelerating;

impl Accelerating {
    fn init(ctx: &mut Ctx) -> Self {
        let script = "return {
            spawn = function(self) self.vel = vec2(1, 0) end,
            update = function(self) self.vel = vec2(self.vel.x + 1, 0) end,
        }";
        ctx.scripts.load_source("test_lift", script).unwrap();
        ctx.scripts.load_source("test_crusher", "return {}").unwrap();
        if ENTER_IN_INIT.get() {
            ctx.enter_level(&LEVEL.with_borrow(Clone::clone), "start").unwrap();
        }
        Accelerating
    }
}

impl Game for Accelerating {

    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 2 {
            let id = ctx.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).unwrap();
            if OWN_SCRIPTED.get() {
                ctx.attach_solid(id, "test_lift", &[]);
            }
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(96.0, 48.0));
    }
}

fn every_solid(h: &HeadlessGame<Accelerating>) -> Vec<(SolidId, IVec2, Vec2)> {
    let solids = &h.engine.world.solids;
    let mut all: Vec<_> = solids.iter().map(|(id, s)| (id, s.pos, s.vel)).collect();
    all.sort_by_key(|(id, ..)| id.to_number() as u64);
    all
}

#[test]
fn a_world_save_taken_in_a_level_with_scripted_solids_restores_exactly_those_solids_and_their_scripts() {
    saved_and_loaded_solids_play_on_alike();
}

fn saved_and_loaded_solids_play_on_alike() {
    for enter_in_init in [false, true] {
        ENTER_IN_INIT.set(true);
        LEVEL.set(lift_map());
        let mut was = HeadlessGame::new(&config(), 1, Accelerating::init).unwrap();
        for _ in 0..10 {
            was.step();
        }
        let saved = every_solid(&was);
        assert_eq!(saved.len(), 5, "the map's four and the game's own");
        let save = was.engine.save_world().unwrap();
        assert!(saved.iter().any(|(_, pos, vel)| pos.x > 40 + 20 && vel.x >= 10.0), "the lift has speeded up");

        ENTER_IN_INIT.set(enter_in_init);
        let mut fresh = HeadlessGame::new(&config(), 1, Accelerating::init).unwrap();
        assert_eq!(fresh.engine.world.level().is_some(), enter_in_init);
        fresh.engine.load_world(&save).unwrap();
        assert_eq!(every_solid(&fresh), saved, "the save's solids and no others, where and how fast they were (entered in init: {enter_in_init})");

        for _ in 0..5 {
            was.step();
            fresh.step();
        }
        assert_eq!(every_solid(&fresh), every_solid(&was), "the loaded solids go on as the saved ones do, scripts included (entered in init: {enter_in_init})");
        assert_eq!(fresh.engine.scripts.take_errors(), Vec::<String>::new());
    }
}

#[test]
fn a_scripted_solid_made_at_run_time_keeps_its_script_through_a_world_save() {
    OWN_SCRIPTED.set(true);
    saved_and_loaded_solids_play_on_alike();
}

#[derive(Clone)]
struct Propped;

impl Propped {
    fn init(ctx: &mut Ctx) -> Self {
        let script = "return {
            spawn = function(self) self.props.push = vec2(2, 0) end,
            update = function(self)
                if self.props.on then self.vel = vec2(self.props.speed + self.props.push.x, 0) end
            end,
        }";
        ctx.scripts.load_source("test_props", script).unwrap();
        Propped
    }
}

impl Game for Propped {

    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 2 {
            let id = ctx.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).unwrap();
            ctx.attach_solid(id, "test_props", &[("speed".into(), Prop::Number(3.0)), ("on".into(), Prop::Bool(true)), ("label".into(), Prop::Text("kept by the map only".into()))]);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(96.0, 48.0));
    }
}

#[test]
fn the_numbers_booleans_and_vectors_in_a_solids_props_come_back_from_a_world_save() {
    let mut was = HeadlessGame::new(&config(), 1, Propped::init).unwrap();
    for _ in 0..6 {
        was.step();
    }
    let save = was.engine.save_world().unwrap();
    assert_eq!(save.cpu.scripts.as_ref().map(|s| s.solids.len()), Some(1));
    let moving = |h: &HeadlessGame<Propped>| h.engine.world.solids.iter().map(|(_, s)| (s.pos, s.vel)).collect::<Vec<_>>();
    assert_eq!(moving(&was)[0].1, Vec2::new(5.0, 0.0));

    let mut fresh = HeadlessGame::new(&config(), 1, Propped::init).unwrap();
    fresh.engine.load_world(&save).unwrap();
    for _ in 0..4 {
        was.step();
        fresh.step();
    }
    assert_eq!(moving(&fresh), moving(&was), "the loaded solid reads the same props and goes on as the saved one does");
    assert_eq!(fresh.engine.scripts.take_errors(), Vec::<String>::new());
}

const MODED: &str = "return { update = function(self) if self.props.mode == 'fast' then self.vel = vec2(3, 0) else self.vel = vec2(0, 0) end end }";

/// `BY_LUA` makes the solid from Lua, with no Rust attach anywhere in the game.
#[derive(Clone)]
struct Moded<const BY_LUA: bool>;

impl<const BY_LUA: bool> Moded<BY_LUA> {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.scripts.load_source("moded", MODED).unwrap();
        ctx.scripts.load_source("maker", "return { spawn = function(self) solids.add(vec2(0, 40), vec2(4, 4), { behaviour = 'moded', props = { mode = 'fast' } }) end }").unwrap();
        Moded
    }
}

impl<const BY_LUA: bool> Game for Moded<BY_LUA> {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 2 {
            if BY_LUA {
                ctx.spawn_scripted("maker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(150.0, 10.0)) }).unwrap();
            } else {
                let id = ctx.world.solids.add_box(IVec2::new(0, 40), UVec2::new(4, 4)).unwrap();
                ctx.attach_solid(id, "moded", &[("mode".into(), Prop::Text("fast".into()))]);
            }
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(96.0, 48.0));
    }
}

fn a_text_prop_and_a_lua_made_binding_come_back_from_a_world_save<const BY_LUA: bool>() {
    let mut was = HeadlessGame::new(&config(), 1, Moded::<BY_LUA>::init).unwrap();
    for _ in 0..6 {
        was.step();
    }
    let moving = |h: &HeadlessGame<Moded<BY_LUA>>| h.engine.world.solids.iter().map(|(_, s)| (s.pos, s.vel)).collect::<Vec<_>>();
    assert_eq!(moving(&was).len(), 1);
    assert!(moving(&was)[0].0.x > 3, "the solid moves while it is running: {:?}", moving(&was));
    let save = was.engine.save_world().unwrap();
    assert_eq!(save.cpu.scripts.as_ref().map(|s| s.solids.len()), Some(1), "its binding is in the save");

    let mut fresh = HeadlessGame::new(&config(), 1, Moded::<BY_LUA>::init).unwrap();
    fresh.engine.load_world(&save).unwrap();
    for _ in 0..4 {
        was.step();
        fresh.step();
    }
    assert_eq!(moving(&fresh), moving(&was), "the loaded solid reads its text prop and keeps moving as the saved one does");
    assert_eq!(fresh.engine.scripts.take_errors(), Vec::<String>::new());
}

#[test]
fn a_solid_made_from_lua_keeps_its_binding_and_text_props_through_a_world_save() {
    a_text_prop_and_a_lua_made_binding_come_back_from_a_world_save::<true>();
}

#[test]
fn a_solid_attached_by_rust_keeps_its_text_props_through_a_world_save() {
    a_text_prop_and_a_lua_made_binding_come_back_from_a_world_save::<false>();
}
