//! Actors spawned from a map's `spawn` objects, and a map saved while the game runs
//! (SPEC.md sections 15.4 and 17.6). The map is the engine project's
//! test map, `tests/assets/tiled/project/classes.tmj` and `.tmx`, saved by Tiled itself.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::MapSpawn;
use voidlith::world::tilemap::{MapObject, Prop};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const DIR: &str = "tests/assets/tiled/project";

/// Floats where it spawned, and counts its own ticks in `health`, so a test sees that the
/// behaviour runs.
const COUNTER: &str = "return { spawn = function(self) self.gravity = 0 end, update = function(self) self.health = self.health + 1 end }";

fn scratch() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_spawn")
}

/// A level that spawns its map's actors, the player apart, and spawns them again when the
/// map is saved.
#[derive(Clone)]
struct Level {
    map: usize,
    player: Option<ActorId>,
    spawned: Vec<MapSpawn>,
    /// Each `map_reloaded`: the map, and the names of its objects then.
    reloads: Vec<(usize, Vec<String>)>,
    /// `spawned` as it was before each reload.
    despawned: Vec<MapSpawn>,
}

fn setup(ctx: &mut Ctx, map: &Path) -> usize {
    ctx.assets.load_sheet(ctx.gfx, "player", "assets/player.aseprite", Pivot::BottomCenter).unwrap();
    ctx.assets.load_sheet(ctx.gfx, "slime", "assets/slime.aseprite", Pivot::BottomCenter).unwrap();
    ctx.scripts.load_source("slime", COUNTER).unwrap();
    ctx.scripts.load_source("player", COUNTER).unwrap();
    ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, map, Vec2::ZERO, 10).unwrap()
}

impl Level {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = true;
        let map = setup(ctx, &scratch().join("classes.tmj"));
        let hero = ctx.world.tilemaps[map].objects_of_class("player").next().cloned().unwrap();
        let player = ctx.spawn_object(&hero);
        let spawned = ctx.spawn_from_map(map);
        Level { map, player, spawned, reloads: Vec::new(), despawned: Vec::new() }
    }
}

impl Game for Level {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 48.0));
    }
    fn map_reloaded(&mut self, ctx: &mut Ctx, map: usize) {
        self.reloads.push((map, ctx.world.tilemaps[map].objects.iter().map(|o| o.name.clone()).collect()));
        for s in self.spawned.drain(..) {
            ctx.actors.despawn(s.actor);
            self.despawned.push(s);
        }
        self.spawned = ctx.spawn_from_map(map);
    }
}

fn config() -> Config {
    let mut cfg = Config::new("tiled_spawn");
    cfg.gfx = GfxConfig { virtual_size: (128, 96), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() };
    cfg
}

/// Makes sure a file just written counts as changed even when the clock did not move.
fn touch(path: &Path, seconds_ahead: u64) {
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(seconds_ahead);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

/// An actor as a test sees it: feet, layer, tags, its sheet and the sheet named `slime`.
type Seen = (Vec2, u8, Vec<String>, Option<SheetId>, Option<SheetId>);

/// What `spawn_from_map` makes of a map's objects.
fn spawned_from(file: &str) -> Vec<Seen> {
    let mut h = HeadlessGame::new(&config(), 1, Empty::init).unwrap();
    let mut ctx = h.engine.ctx();
    let map = setup(&mut ctx, &Path::new(DIR).join(file));
    let spawned = ctx.spawn_from_map(map);
    let slime = ctx.assets.find("slime");
    assert_eq!(spawned.iter().map(|s| s.object).collect::<Vec<_>>(), [2], "{file}: one `spawn` object, the slime; the player is left to the game");
    spawned
        .iter()
        .map(|s| {
            let a = ctx.actors.get(s.actor).unwrap();
            let tags = (0..32).filter(|b| a.tags & (1 << b) != 0).map(|b| ctx.actors.tag_name(b).unwrap().to_string()).collect();
            (a.pos, a.layer, tags, a.sheet, slime)
        })
        .collect()
}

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

#[test]
fn spawn_objects_become_actors_in_both_formats() {
    for file in ["classes.tmj", "classes.tmx"] {
        let actors = spawned_from(file);
        let (pos, layer, tags, sheet, slime) = &actors[0];
        assert_eq!(*pos, Vec2::new(28.0, 16.0), "{file}: feet at the middle of the object's bottom edge");
        assert_eq!(*layer, 11, "{file}: on the object layer's engine layer");
        assert_eq!(tags, &["enemy"], "{file}");
        assert_eq!(sheet, slime, "{file}: the sheet named by `sheet`");
    }
}

#[test]
fn spawn_object_reports_what_it_cannot_find() {
    let mut h = HeadlessGame::new(&config(), 1, Empty::init).unwrap();
    let mut ctx = h.engine.ctx();
    let props = vec![("sheet".to_string(), Prop::Text("ghost".into())), ("tags".to_string(), Prop::Text("a, b c".into())), ("behaviour".to_string(), Prop::Text("nobody".into()))];
    let o = MapObject { id: 9, name: "lost".into(), class: "spawn".into(), pos: Vec2::new(10.0, 20.0), props, layer: 3, ..Default::default() };
    let id = ctx.spawn_object(&o).expect("spawned all the same");
    let a = *ctx.actors.get(id).unwrap();
    assert_eq!((a.pos, a.layer, a.sheet), (Vec2::new(10.0, 20.0), 3, None), "a point object: its feet at the point");
    let (ta, tb, tc) = (ctx.actors.tag_bit("a").unwrap(), ctx.actors.tag_bit("b").unwrap(), ctx.actors.tag_bit("c").unwrap());
    assert_eq!(a.tags, ta | tb | tc, "tags split at commas and spaces");
    let errors = ctx.assets.take_errors();
    assert!(errors.iter().any(|e| e.contains("ghost") && e.contains("map object 9")), "{errors:?}");
    let errors = ctx.scripts.take_errors();
    assert!(errors.iter().any(|e| e.contains("nobody")), "{errors:?}");
}

#[test]
fn saving_the_map_while_the_game_runs_spawns_again() {
    let dir = scratch();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["classes.tmj", "floor.png"] {
        std::fs::copy(Path::new(DIR).join(name), dir.join(name)).unwrap();
    }
    let mut h = HeadlessGame::new(&config(), 1, Level::init).unwrap();
    // The test counts ticks from the reload, so it keeps to the 30-tick look, not a notice's moment.
    h.engine.hot_reload.set_notices(false);
    let health = |h: &HeadlessGame<Level>, id: ActorId| h.engine.actors.get(id).unwrap().health;

    // The slime and the player run their behaviours.
    let slime = h.engine.game.spawned[0].actor;
    let player = h.engine.game.player.expect("the player");
    for _ in 0..20 {
        h.step();
    }
    assert_eq!((health(&h, slime), health(&h, player)), (20.0, 20.0), "both behaviours ran every tick");
    assert!(h.engine.game.reloads.is_empty(), "nothing was saved");
    let shots = Path::new("target/shots/73c2");
    std::fs::create_dir_all(shots).unwrap();
    h.save_output(shots.join("before.png")).unwrap();
    let player_tags = h.engine.actors.get(player).unwrap().tags;
    assert_eq!(player_tags, h.engine.actors.tag_bit("player").unwrap() | h.engine.actors.tag_bit("hero").unwrap());

    // The map is saved with the slime moved and a second one added.
    let path = dir.join("classes.tmj");
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let objects = doc["layers"][1]["objects"].as_array_mut().unwrap();
    objects[1]["x"] = json!(40);
    objects.push(json!({"id": 8, "name": "bat", "type": "spawn", "x": 80, "y": 40, "width": 8, "height": 8, "rotation": 0, "visible": true,
        "properties": [{"name": "sheet", "type": "string", "value": "slime"}, {"name": "behaviour", "type": "string", "value": "slime"}, {"name": "tags", "type": "string", "value": "enemy,flying"}]}));
    doc["nextobjectid"] = json!(9);
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    touch(&path, 5);

    // The engine looks every 30 ticks; the hook comes once, with the new objects.
    for _ in 0..40 {
        h.step();
    }
    let game = &h.engine.game;
    assert_eq!(game.reloads.len(), 1, "one save, one call");
    assert_eq!(game.reloads[0].0, game.map);
    assert_eq!(game.reloads[0].1, ["hero", "slime", "lamp", "beam", "hum", "exit", "slow", "bat"]);
    assert!(!h.engine.actors.alive(slime), "the game despawned the old slime");
    assert_eq!(game.spawned.iter().map(|s| s.object).collect::<Vec<_>>(), [2, 8]);
    let (slime2, bat) = (game.spawned[0].actor, game.spawned[1].actor);
    assert_eq!(h.engine.actors.get(slime2).unwrap().pos, Vec2::new(44.0, 16.0), "the slime where it was saved");
    assert_eq!(h.engine.actors.get(bat).unwrap().pos, Vec2::new(84.0, 48.0));
    let flying = h.engine.actors.tag_bit("flying").unwrap();
    assert_ne!(h.engine.actors.get(bat).unwrap().tags & flying, 0);
    // The reload came at tick 30, before that tick's update: 30 ticks of behaviour since.
    assert_eq!((health(&h, slime2), health(&h, bat)), (30.0, 30.0));
    assert_eq!(health(&h, player), 60.0, "the player the game kept runs on");
    h.save_output(shots.join("after.png")).unwrap();

    // A broken save calls nothing and keeps the actors.
    std::fs::write(&path, "{ not a map").unwrap();
    touch(&path, 10);
    for _ in 0..30 {
        h.step();
    }
    assert_eq!(h.engine.game.reloads.len(), 1);
    assert!(h.engine.actors.alive(slime2) && h.engine.actors.alive(bat));
    assert!(h.engine.assets.take_errors().iter().any(|e| e.contains("classes.tmj")));
}

/// What `Unloader` does in its next `update`.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    /// Reloads what was saved, as the engine does every 30 ticks.
    Reload,
    /// Reloads what was saved, then unloads the map.
    ReloadThenUnload,
    /// Loads the map again, into the index it was unloaded from.
    Load,
    /// Reloads what was saved, unloads the map and loads it again, into the same index.
    ReloadUnloadLoad,
}

/// A game that reloads its map itself, so a test chooses the tick, and may unload it in the
/// same `update`: the hook comes in the next tick, if the map is still there.
#[derive(Clone)]
struct Unloader {
    map: usize,
    act: Option<Act>,
    reloads: Vec<usize>,
}

impl Unloader {
    fn load(&self, ctx: &mut Ctx) {
        let path = unloader_dir().join("classes.tmj");
        assert_eq!(ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, path, Vec2::ZERO, 10).unwrap(), self.map, "the freed index again");
    }
}

fn unloader_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("tiled_spawn_unload")
}

impl Unloader {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        let map = ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, unloader_dir().join("classes.tmj"), Vec2::ZERO, 10).unwrap();
        Unloader { map, act: None, reloads: Vec::new() }
    }
}

impl Game for Unloader {
    fn update(&mut self, ctx: &mut Ctx) {
        match self.act.take() {
            Some(Act::Reload) => assert_eq!(ctx.assets.reload_changed(ctx.gfx, &mut ctx.sim.world), 1),
            Some(act @ (Act::ReloadThenUnload | Act::ReloadUnloadLoad)) => {
                assert_eq!(ctx.assets.reload_changed(ctx.gfx, &mut ctx.sim.world), 1);
                assert!(ctx.assets.unload_tiled(ctx.gfx, &mut ctx.sim.world, self.map));
                if act == Act::ReloadUnloadLoad {
                    self.load(ctx);
                }
            }
            Some(Act::Load) => self.load(ctx),
            None => {}
        }
    }
    fn draw(&self, _: &mut Frame) {}
    fn map_reloaded(&mut self, _: &mut Ctx, map: usize) {
        self.reloads.push(map);
    }
}

#[test]
fn a_map_unloaded_since_its_reload_is_not_passed_to_the_hook() {
    let dir = unloader_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["classes.tmj", "floor.png"] {
        std::fs::copy(Path::new(DIR).join(name), dir.join(name)).unwrap();
    }
    let path = dir.join("classes.tmj");
    let mut h = HeadlessGame::new(&config(), 1, Unloader::init).unwrap();
    let mut seconds = 0;
    let mut act = |h: &mut HeadlessGame<Unloader>, act: Act| {
        if act != Act::Load {
            seconds += 5;
            touch(&path, seconds);
        }
        h.engine.game.act = Some(act);
        h.step();
        h.step();
    };

    // Saved, reloaded and unloaded in one update: the next tick has no map to pass.
    act(&mut h, Act::ReloadThenUnload);
    assert!(h.engine.game.reloads.is_empty(), "the hook was called with an unloaded map");

    // Loaded again, then saved, reloaded, unloaded and loaded again in one update: the index
    // holds a map in the next tick, but not the one that was reloaded.
    act(&mut h, Act::Load);
    act(&mut h, Act::ReloadUnloadLoad);
    assert!(h.engine.game.reloads.is_empty(), "the hook was called with a map that replaced the one reloaded");

    // A map the game reloads and keeps is passed, once, in the next tick.
    act(&mut h, Act::Reload);
    assert_eq!(h.engine.game.reloads, [h.engine.game.map]);
}
