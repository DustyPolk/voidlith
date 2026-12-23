//! The Object Editor's API (SPEC.md section 18.7): an edit of
//! a level's object is written to its Tiled file and the map is reloaded at once. Every test
//! works on copies of the fixtures in a folder of its own.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::tiled::{MapEdit, TiledMap, edit_map};
use voidlith::world::tilemap::Prop;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Floats where it spawned, so that its place is the one it was spawned at.
const FLOAT: &str = "return { spawn = function(self) self.gravity = 0 end }";

/// A folder of the test's own holding a copy of the fixture folder `from`.
fn copies(name: &str, from: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("object_editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(Path::new("tests/assets/tiled").join(from)).unwrap() {
        let from = entry.unwrap().path();
        if from.is_file() {
            std::fs::copy(&from, dir.join(from.file_name().unwrap())).unwrap();
        }
    }
    dir
}

thread_local! {
    static LEVEL: std::cell::RefCell<PathBuf> = const { std::cell::RefCell::new(PathBuf::new()) };
}

/// A game in the level `LEVEL`, with hot reload off: an edit must not wait for the file poll.
#[derive(Clone)]
struct InLevel {
    /// How many times `Game::map_reloaded` was called.
    reloads: usize,
}

impl InLevel {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.assets.load_sheet(ctx.gfx, "slime", "assets/slime.aseprite", Pivot::BottomCenter).unwrap();
        ctx.scripts.load_source("slime", FLOAT).unwrap();
        ctx.enter_level(LEVEL.with_borrow(|l| l.clone()), "").unwrap();
        InLevel { reloads: 0 }
    }
}

impl Game for InLevel {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 48.0));
    }
    fn map_reloaded(&mut self, _: &mut Ctx, _: usize) {
        self.reloads += 1;
    }
}

fn game(level: &Path) -> HeadlessGame<InLevel> {
    LEVEL.set(level.to_path_buf());
    let mut cfg = Config::new("object_editor");
    cfg.gfx = GfxConfig {
        virtual_size: (128, 96),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, InLevel::init).unwrap();
    h.step();
    h
}

/// The index in `World::tilemaps` of the level's map number `n`.
fn level_map(h: &HeadlessGame<InLevel>, n: usize) -> usize {
    h.engine.world.level().expect("in a level").maps[n].index
}

fn object(h: &HeadlessGame<InLevel>, map: usize, id: u32) -> voidlith::world::tilemap::MapObject {
    h.engine.world.tilemaps[map].objects.iter().find(|o| o.id == id).cloned().expect("the object is in the map")
}

/// Where Tiled shows object `id` of the map file at `path`: its top-left corner in the map's
/// pixels, as the reader takes it from the file.
fn in_file(path: &Path, id: u32) -> Vec2 {
    TiledMap::read(path).unwrap().objects.iter().find(|o| o.id == id).expect("the object is in the file").pos
}

#[test]
fn a_moved_spawn_is_written_to_its_file_and_its_actor_respawns_there() {
    let dir = copies("spawn", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let slime = object(&h, map, 2);
    assert_eq!(slime.class, "spawn");
    let spawned = h.engine.world.level().unwrap().maps[0].spawned.clone();
    assert_eq!(spawned.iter().map(|s| s.object).collect::<Vec<_>>(), [2]);
    let before_actor = h.engine.actors.get(spawned[0].actor).unwrap().pos;
    let before = std::fs::read_to_string(&path).unwrap();

    h.engine.ctx().move_object(map, 2, slime.pos + Vec2::new(16.0, 8.0)).unwrap();

    // Only the object's position changed, every key in its place.
    let old = "\"x\":24,\n                 \"y\":8\n";
    assert_eq!(before.matches(old).count(), 1);
    let expected = before.replacen(old, "\"x\":40,\n                 \"y\":16\n", 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
    // The map is reloaded at once, with hot reload off.
    assert_eq!(object(&h, map, 2).pos, slime.pos + Vec2::new(16.0, 8.0));

    // In the next tick its actor is replaced by one at the new place.
    h.step();
    let respawned = h.engine.world.level().unwrap().maps[0].spawned.clone();
    assert_eq!(respawned.iter().map(|s| s.object).collect::<Vec<_>>(), [2]);
    assert!(h.engine.actors.get(spawned[0].actor).is_none() || respawned[0].actor != spawned[0].actor, "the old actor is gone");
    let after_actor = h.engine.actors.get(respawned[0].actor).unwrap().pos;
    assert_eq!(after_actor - before_actor, Vec2::new(16.0, 8.0));
    assert_eq!(in_file(&path, 2), slime.pos + Vec2::new(16.0, 8.0));
}

#[test]
fn a_move_to_where_the_object_is_writes_the_same_bytes() {
    let dir = copies("same", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read(&path).unwrap();
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    for id in [1, 2, 3] {
        let at = object(&h, map, id).pos;
        h.engine.ctx().move_object(map, id, at).unwrap();
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), stamp, "nothing was written");
    h.step();
    assert_eq!(h.engine.game.reloads, 0, "nothing was reloaded");
}

#[test]
fn offsets_tile_objects_and_templates_are_written_as_tiled_stores_them() {
    // Group `shifted` (8, -8) holds layer `things` (2, 1): the objects are shifted by (10, -7).
    let dir = copies("groups", "groups");
    let path = dir.join("groups.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    // 1: a tile object from a template, its height in the template; 2: a template; 3: a tile object.
    let to = [(1, Vec2::new(34.0, 17.0)), (2, Vec2::new(60.0, 11.0)), (3, Vec2::new(40.0, 16.0))];
    assert_eq!([1, 2, 3].map(|id| object(&h, map, id).pos), [Vec2::new(26.0, 1.0), Vec2::new(50.0, 1.0), Vec2::new(34.0, 9.0)]);
    let before = std::fs::read_to_string(&path).unwrap();
    for (id, at) in to {
        h.engine.ctx().move_object(map, id, at).unwrap();
    }
    let ind = "\n                         ";
    // The tree first: the crate is moved to where the tree was in the file.
    let expected = before
        .replacen(&format!("\"x\":40,{ind}\"y\":8\n"), &format!("\"x\":50,{ind}\"y\":18\n"), 1)
        .replacen(&format!("\"x\":24,{ind}\"y\":32\n"), &format!("\"x\":30,{ind}\"y\":39\n"), 1)
        .replacen(&format!("\"x\":16,{ind}\"y\":16\n"), &format!("\"x\":24,{ind}\"y\":32\n"), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected, "the positions only, and nothing of the templates");
    for (id, at) in to {
        assert_eq!(in_file(&path, id), at, "object {id} shows where it was moved");
        assert_eq!(object(&h, map, id).pos, at, "object {id} is there in the game");
    }
}

/// The red, green and blue of the last frame's pixel at `at` in the world (the view is the
/// map, one pixel a pixel).
fn lit(h: &HeadlessGame<InLevel>, at: (u32, u32)) -> [u8; 3] {
    let (w, _, rgba) = h.read_output();
    let i = ((at.1 * w + at.0) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

#[test]
fn a_lights_radius_and_colour_are_written_to_its_file_and_light_the_next_frame() {
    let dir = copies("light", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let lamp = object(&h, map, 5);
    assert_eq!((lamp.class.as_str(), lamp.pos, lamp.prop("radius")), ("light", Vec2::new(64.0, 16.0), Some(&Prop::Number(64.0))));
    // Lit by its lights only, nearly no ambient light.
    h.engine.renderer.settings.lighting = true;
    h.engine.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    h.step();
    // On the ground, 68 pixels below the lamp: past its radius of 64, dark.
    let ground = (64, 84);
    let before = lit(&h, ground);
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("object_editor/light");
    h.save_output(tmp.join("before.png")).unwrap();
    assert!(before.iter().all(|&c| c < 30), "dark before: {before:?}");

    h.engine.ctx().set_property(map, 5, "radius", Prop::Number(120.0)).unwrap();
    h.engine.ctx().set_property(map, 5, "color", Prop::Color([255, 40, 20, 255])).unwrap();

    let file = TiledMap::read(&path).unwrap();
    let lamp_in_file = file.objects.iter().find(|o| o.id == 5).unwrap();
    assert_eq!(lamp_in_file.prop("radius"), Some(&Prop::Number(120.0)));
    assert_eq!(lamp_in_file.prop("color"), Some(&Prop::Color([255, 40, 20, 255])));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"value\":\"#ffff2814\""), "Tiled's #AARRGGBB");

    // The next frame: the ground is in the light's reach, and lit red.
    h.step();
    h.save_output(tmp.join("after.png")).unwrap();
    let [r, g, b] = lit(&h, ground);
    assert!(r > before[0] + 40 && r > 2 * g && r > 2 * b, "red on the ground: {before:?} then {:?}", [r, g, b]);
}

#[test]
fn a_property_of_an_object_from_a_template_is_written_on_it_as_an_override() {
    let dir = copies("template_property", "groups");
    let path = dir.join("groups.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    // Object 2 is all from `spawn.tj`, its `team` red there.
    assert_eq!(object(&h, map, 2).prop("team"), Some(&Prop::Text("red".into())));
    let template = std::fs::read_to_string(dir.join("spawn.tj")).unwrap();
    h.engine.ctx().set_property(map, 2, "team", Prop::Text("blue".into())).unwrap();
    assert_eq!(object(&h, map, 2).prop("team"), Some(&Prop::Text("blue".into())));
    assert_eq!(std::fs::read_to_string(dir.join("spawn.tj")).unwrap(), template, "the template is not written");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let at = raw_object(&v["layers"], "/layers", 2).unwrap();
    let o = v.pointer(&at).unwrap();
    assert_eq!(o["properties"], serde_json::json!([{ "name": "team", "type": "string", "value": "blue" }]), "only the override, on the instance");
    assert_eq!(o["template"], "spawn.tj");
}

#[test]
fn a_property_is_refused_with_why_and_nothing_changes() {
    let dir = copies("property_refused", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read(&path).unwrap();
    for (name, value, why) in [
        ("shadow", Prop::Text("blurry".into()), "none, hard, soft"),
        ("radius", Prop::Text("far".into()), "radius is a float property"),
        ("to", Prop::Object(1), "edit it in Tiled"),
    ] {
        let err = h.engine.ctx().set_property(map, 5, name, value).unwrap_err();
        assert!(err.contains(why), "{err}");
        assert_eq!(h.engine.ctx().assets.take_errors().last(), Some(&err), "reported");
    }
    assert!(h.engine.ctx().set_property(map, 99, "radius", Prop::Number(1.0)).unwrap_err().contains("no object has the id 99"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_save_made_between_two_moves_is_kept() {
    let dir = copies("saved", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let at = object(&h, map, 2).pos;
    h.engine.ctx().move_object(map, 2, at + Vec2::new(8.0, 0.0)).unwrap();
    // Tiled saves a change to another object; the game has not loaded it.
    let saved = std::fs::read_to_string(&path).unwrap().replacen("\"name\":\"lamp\"", "\"name\":\"torch\"", 1);
    std::fs::write(&path, &saved).unwrap();
    h.engine.ctx().move_object(map, 2, at + Vec2::new(16.0, 0.0)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text, saved.replacen("\"x\":32,\n                 \"y\":8\n", "\"x\":40,\n                 \"y\":8\n", 1));
    assert_eq!(object(&h, map, 3).name, "torch", "the reload read the saved file");
}

#[test]
fn a_move_reloads_the_map_once_also_with_hot_reload_on() {
    let dir = copies("once", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    h.engine.ctx().hot_reload.enabled = true;
    let map = level_map(&h, 0);
    let at = object(&h, map, 2).pos;
    h.engine.ctx().move_object(map, 2, at + Vec2::new(8.0, 0.0)).unwrap();
    for _ in 0..70 {
        h.step();
    }
    assert_eq!(h.engine.game.reloads, 1, "the file poll does not load the written map again");
}

#[test]
fn a_move_is_refused_with_why_and_nothing_changes() {
    let dir = copies("refused", "project");
    let tmx = dir.join("classes.tmx");
    let mut h = game(&tmx);
    let map = level_map(&h, 0);
    let before = std::fs::read(&tmx).unwrap();
    let refused = |h: &mut HeadlessGame<InLevel>, map: usize, id: u32, why: &str| {
        let at = h.engine.world.tilemaps.get(map).and_then(|m| m.objects.first()).map_or(Vec2::ZERO, |o| o.pos);
        let err = h.engine.ctx().move_object(map, id, at + Vec2::new(8.0, 8.0)).unwrap_err();
        assert!(err.contains(why), "{err}");
        assert_eq!(h.engine.ctx().assets.take_errors().last(), Some(&err), "reported");
    };
    refused(&mut h, map, 2, "only a .tmj map");
    assert_eq!(std::fs::read(&tmx).unwrap(), before);

    let tmj = dir.join("classes.tmj");
    let before = std::fs::read(&tmj).unwrap();
    let mut h = game(&tmj);
    let map = level_map(&h, 0);
    refused(&mut h, map, 99, "no object has the id 99");
    // A map loaded by the game, not by entering the level, and an index with no map.
    let other = {
        let ctx = h.engine.ctx();
        ctx.assets.load_tiled(ctx.gfx, &mut ctx.sim.world, &tmj, Vec2::new(200.0, 0.0), 10).unwrap()
    };
    refused(&mut h, other, 2, "is not one of the level's maps");
    refused(&mut h, 77, 2, "is not one of the level's maps");
    assert_eq!(std::fs::read(&tmj).unwrap(), before);
    h.step();
    assert_eq!(h.engine.game.reloads, 0);
}

/// Every `.tmj` map under `assets/`.
fn asset_maps(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            asset_maps(&path, out);
        } else if path.extension().is_some_and(|e| e == "tmj") {
            out.push(path);
        }
    }
}

/// Where object `id` is in a map's JSON (a JSON pointer): in an object layer of `layers`,
/// at `at`, also inside groups.
fn raw_object(layers: &Value, at: &str, id: u32) -> Option<String> {
    for (i, layer) in layers.as_array()?.iter().enumerate() {
        let objects = layer.get("objects").and_then(Value::as_array).into_iter().flatten();
        if let Some(n) = objects.into_iter().position(|o| o["id"].as_u64() == Some(id as u64)) {
            return Some(format!("{at}/{i}/objects/{n}"));
        }
        if let Some(found) = layer.get("layers").and_then(|l| raw_object(l, &format!("{at}/{i}/layers"), id)) {
            return Some(found);
        }
    }
    None
}

/// The text, through the parsed JSON, with object `id`'s `x` and `y` shifted by `by`.
fn shifted(text: &str, id: u32, by: (f64, f64)) -> String {
    let mut v: Value = serde_json::from_str(text).unwrap();
    let at = raw_object(&v["layers"], "/layers", id).unwrap();
    let o = v.pointer_mut(&at).unwrap();
    // Whole numbers as Tiled writes them.
    let n = |v: f64| if v.fract() == 0.0 { Value::from(v as i64) } else { Value::from(v) };
    o["x"] = n(o["x"].as_f64().unwrap() + by.0);
    o["y"] = n(o["y"].as_f64().unwrap() + by.1);
    v.to_string()
}

#[test]
fn every_object_of_every_asset_map_moves_in_its_file_and_nothing_else_changes() {
    let mut maps = Vec::new();
    asset_maps(Path::new("assets"), &mut maps);
    assert!(maps.len() >= 10, "{maps:?}");
    let mut moved = 0;
    for path in maps {
        let text = std::fs::read_to_string(&path).unwrap();
        for o in TiledMap::read(&path).unwrap().objects {
            let same = edit_map(&path, &text, &MapEdit::Move { id: o.id, to: o.pos }).unwrap();
            assert_eq!(same, text, "{}: object {} moved to where it is", path.display(), o.id);
            let out = edit_map(
                &path,
                &text,
                &MapEdit::Move {
                    id: o.id,
                    to: o.pos + Vec2::new(8.0, -3.0),
                },
            )
            .unwrap();
            // In the file a move shifts the stored corner by as much, whatever offsets and corner it is stored by.
            let expected = shifted(&text, o.id, (8.0, -3.0));
            let out_value: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(out_value.to_string(), expected, "{}: object {}: its position only, every key in its order", path.display(), o.id);
            // And the bytes outside the two numbers are the file's.
            let (a, b) = (text.as_bytes(), out.as_bytes());
            let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
            let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
            assert!(a.len() - head - tail.min(a.len() - head) < 64, "{}: object {}: a small change in place", path.display(), o.id);
            moved += 1;
            // A property set on any object is read back from the text, the rest of it the same.
            let set = edit_map(&path, &text, &MapEdit::SetProperty { id: o.id, name: "probe".into(), value: Prop::Number(2.5) }).unwrap();
            let mut set: Value = serde_json::from_str(&set).unwrap();
            let at = raw_object(&set["layers"], "/layers", o.id).unwrap();
            let props = set.pointer_mut(&at).unwrap().as_object_mut().unwrap();
            let list = props.get_mut("properties").and_then(Value::as_array_mut).expect("a list of properties");
            let probe = list.pop().unwrap();
            assert_eq!(probe, serde_json::json!({ "name": "probe", "type": "float", "value": 2.5 }), "{}: object {}", path.display(), o.id);
            if list.is_empty() {
                props.shift_remove("properties");
            }
            assert_eq!(set, serde_json::from_str::<Value>(&text).unwrap(), "{}: object {}: the property only", path.display(), o.id);
        }
    }
    assert!(moved > 20, "{moved} objects");
}

/// Object `id` of the map file at `path` as JSON, as the file stores it.
fn stored(path: &Path, id: u32) -> Value {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v.pointer(&raw_object(&v["layers"], "/layers", id).unwrap()).unwrap().clone()
}

#[test]
fn a_resized_tile_object_keeps_its_bottom_left_in_the_file_and_a_template_gets_the_size_as_an_override() {
    // Group `shifted` (8, -8) holds layer `things` (2, 1): the objects are shifted by (10, -7).
    let dir = copies("resize", "groups");
    let path = dir.join("groups.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    // 3: the tile object `tree`, 8 by 16 with its top-left at (34, 9), stored by its bottom-left (24, 32).
    h.engine.ctx().resize_object(map, 3, Vec2::new(34.0, 1.0), Vec2::new(16.0, 24.0)).unwrap();
    let tree = stored(&path, 3);
    assert_eq!((&tree["x"], &tree["y"], &tree["width"], &tree["height"]), (&Value::from(24), &Value::from(32), &Value::from(16), &Value::from(24)), "the top went up, the bottom-left stays");
    assert_eq!((object(&h, map, 3).pos, object(&h, map, 3).size), (Vec2::new(34.0, 1.0), Vec2::new(16.0, 24.0)));

    // 1: a tile object from a template, 8 by 8 in the template; made 16 wide, its height the template's.
    h.engine.ctx().resize_object(map, 1, Vec2::new(26.0, 1.0), Vec2::new(16.0, 8.0)).unwrap();
    let crate_ = stored(&path, 1);
    assert_eq!(crate_["width"], Value::from(16), "the width as an override");
    assert!(crate_.get("height").is_none(), "the template's height is not copied in");
    assert_eq!((&crate_["x"], &crate_["y"]), (&Value::from(16), &Value::from(16)));
    let template = std::fs::read_to_string(dir.join("crate.tj")).unwrap();
    assert_eq!(template, std::fs::read_to_string("tests/assets/tiled/groups/crate.tj").unwrap(), "the template is not written");
    assert_eq!(object(&h, map, 1).size, Vec2::new(16.0, 8.0));
}

#[test]
fn a_tile_object_saved_with_no_size_moves_without_jumping() {
    // The tree saved with no size, as old files have it: the game gives it its picture's 8 by 16.
    let dir = copies("no_size", "groups");
    let path = dir.join("groups.tmj");
    let text = std::fs::read_to_string(&path).unwrap();
    let sized = "\"height\":16,\n                         \"id\":3,";
    assert_eq!(text.matches(sized).count(), 1);
    std::fs::write(&path, text.replacen(sized, "\"height\":0,\n                         \"id\":3,", 1).replacen("\"width\":8,\n                         \"x\":24,", "\"width\":0,\n                         \"x\":24,", 1)).unwrap();
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let tree = object(&h, map, 3);
    assert_eq!((tree.pos, tree.size), (Vec2::new(34.0, 9.0), Vec2::new(8.0, 16.0)));
    h.engine.ctx().move_object(map, 3, tree.pos + Vec2::new(8.0, 0.0)).unwrap();
    assert_eq!(object(&h, map, 3).pos, tree.pos + Vec2::new(8.0, 0.0), "moved across, not up by its picture's height");
    assert_eq!(stored(&path, 3)["y"], Value::from(32), "its bottom-left stays where it was in the file");
}

#[test]
fn a_point_is_not_resized_and_the_refusal_says_why() {
    let dir = copies("resize_point", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read(&path).unwrap();
    let err = h.engine.ctx().resize_object(map, 5, Vec2::new(64.0, 16.0), Vec2::new(8.0, 8.0)).unwrap_err();
    assert!(err.contains("is a point"), "{err}");
    let err = h.engine.ctx().resize_object(map, 4, Vec2::new(64.0, 40.0), Vec2::new(8.0, 0.0)).unwrap_err();
    assert!(err.contains("at least one pixel"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn an_added_spawn_spawns_its_actor_and_its_delete_takes_it_away_and_leaves_the_file_as_it_was() {
    let dir = copies("add", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read_to_string(&path).unwrap();
    let ids = |path: &Path| TiledMap::read(path).unwrap().objects.iter().map(|o| o.id).collect::<Vec<_>>();
    assert_eq!(ids(&path), [1, 2, 3, 4, 5, 6, 7]);

    let id = h.engine.ctx().add_object(map, "spawn", Vec2::new(40.0, 56.0)).unwrap();
    assert_eq!(id, 8, "the map's next object id");
    let added = object(&h, map, 8);
    assert_eq!((added.class.as_str(), added.pos, added.size), ("spawn", Vec2::new(40.0, 56.0), Vec2::new(8.0, 8.0)), "one tile at the place");
    assert_eq!(ids(&path), [1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(std::fs::read_to_string(&path).unwrap().contains("\"nextobjectid\":9,"), "the next id is raised");
    h.step();
    let spawned = h.engine.world.level().unwrap().maps[0].spawned.clone();
    let actor = spawned.iter().find(|s| s.object == 8).expect("the new spawn spawned an actor").actor;
    assert!(h.engine.actors.get(actor).is_some());

    h.engine.ctx().delete_object(map, 8).unwrap();
    assert!(h.engine.world.tilemaps[map].objects.iter().all(|o| o.id != 8), "the object is gone from the map at once");
    h.step();
    let spawned = h.engine.world.level().unwrap().maps[0].spawned.clone();
    assert!(spawned.iter().all(|s| s.object != 8), "its actor is not spawned again");
    assert!(h.engine.actors.get(actor).is_none(), "its actor is gone");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before.replacen("\"nextobjectid\":8,", "\"nextobjectid\":9,", 1), "the objects as before, the next id raised");
}

#[test]
fn a_new_object_has_its_classs_defaults_from_the_engines_tiled_project() {
    let dir = copies("defaults", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let at = Vec2::new(16.0, 32.0);
    let light = h.engine.ctx().add_object(map, "light", at).unwrap();
    let bubble = h.engine.ctx().add_object(map, "bubble", at).unwrap();
    let sound = h.engine.ctx().add_object(map, "sound", at).unwrap();
    assert_eq!((light, bubble, sound), (8, 9, 10));
    let light = object(&h, map, light);
    assert_eq!((light.pos, light.size), (at, Vec2::ZERO), "a light is a point");
    // The values of `assets/tiled/voidlith.tiled-project`.
    let number = |o: &voidlith::world::tilemap::MapObject, k: &str| o.number(k, f64::NAN);
    assert_eq!(["angle", "direction", "height", "intensity", "radius", "softness"].map(|k| number(&light, k)), [60.0, 90.0, 12.0, 1.0, 64.0, 8.0]);
    assert_eq!((light.text("kind"), light.text("shadow")), (Some("point"), Some("soft")));
    assert_eq!(light.prop("color"), Some(&voidlith::world::tilemap::Prop::Color([255, 255, 255, 255])));
    assert!(light.light().is_some(), "it lights");
    let sound = object(&h, map, sound);
    assert_eq!((sound.size, number(&sound, "volume"), number(&sound, "pitch")), (Vec2::ZERO, 1.0, 1.0));
    let bubble = object(&h, map, bubble);
    assert_eq!((bubble.size, number(&bubble, "rate")), (Vec2::new(8.0, 8.0), 0.5));
    // None of the defaults is written to the file: Tiled keeps only the members a person changed.
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let objects = raw["layers"][1]["objects"].as_array().unwrap();
    assert!(objects[7..].iter().all(|o| o.get("properties").is_none()), "{objects:?}");
    assert_eq!(objects[7]["point"], Value::Bool(true));
}

#[test]
fn an_add_or_a_delete_is_refused_with_why_and_nothing_changes() {
    let dir = copies("add_refused", "project");
    let tmx = dir.join("classes.tmx");
    let mut h = game(&tmx);
    let map = level_map(&h, 0);
    let before = std::fs::read(&tmx).unwrap();
    let add = h.engine.ctx().add_object(map, "spawn", Vec2::new(8.0, 8.0)).unwrap_err();
    let delete = h.engine.ctx().delete_object(map, 2).unwrap_err();
    for err in [&add, &delete] {
        assert!(err.contains("only a .tmj map"), "{err}");
    }
    assert_eq!(h.engine.ctx().assets.take_errors(), [add, delete], "reported");
    assert_eq!(std::fs::read(&tmx).unwrap(), before);

    let tmj = dir.join("classes.tmj");
    let before = std::fs::read(&tmj).unwrap();
    let mut h = game(&tmj);
    let map = level_map(&h, 0);
    let err = h.engine.ctx().add_object(map, "dragon", Vec2::ZERO).unwrap_err();
    assert!(err.contains("'dragon' is not an object class") && err.contains("player, spawn, light"), "{err}");
    assert!(h.engine.ctx().delete_object(map, 99).unwrap_err().contains("no object has the id 99"));
    assert_eq!(std::fs::read(&tmj).unwrap(), before);
    h.step();
    assert_eq!(h.engine.game.reloads, 0);
}

#[test]
fn an_object_added_to_and_deleted_from_every_asset_map_leaves_its_file_as_it_was_but_the_next_id() {
    let mut maps = Vec::new();
    asset_maps(Path::new("assets"), &mut maps);
    let mut edited = 0;
    for path in maps {
        let text = std::fs::read_to_string(&path).unwrap();
        if TiledMap::read(&path).unwrap().object_layers.is_empty() {
            continue;
        }
        let next = voidlith::tiled::next_object_id(&text).unwrap();
        let added = edit_map(&path, &text, &MapEdit::Add { class: "spawn".into(), at: Vec2::new(24.0, 16.0), name: None }).unwrap();
        let value: Value = serde_json::from_str(&added).unwrap();
        let at = raw_object(&value["layers"], "/layers", next).unwrap_or_else(|| panic!("{}: the new object is in a layer", path.display()));
        assert_eq!(value.pointer(&at).unwrap()["type"], "spawn", "{}", path.display());
        assert_eq!(value["nextobjectid"].as_u64(), Some(next as u64 + 1), "{}", path.display());
        let deleted = edit_map(&path, &added, &MapEdit::Delete { id: next }).unwrap();
        // The text as it was, but the next id's number.
        let mut back: Value = serde_json::from_str(&deleted).unwrap();
        back["nextobjectid"] = Value::from(next);
        assert_eq!(back, serde_json::from_str::<Value>(&text).unwrap(), "{}", path.display());
        let (a, b) = (text.as_bytes(), deleted.as_bytes());
        let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
        assert!(a.len().max(b.len()) - head - tail.min(a.len().min(b.len()) - head) <= 4, "{}: only the next id changed", path.display());
        edited += 1;
    }
    assert!(edited >= 5, "{edited} maps");
}

/// The level's objects of the map `map` and the objects its actors were spawned from, as text,
/// to compare the level before and after.
fn level_state(h: &HeadlessGame<InLevel>, map: usize) -> String {
    let spawned: Vec<u32> = h.engine.world.level().unwrap().maps[0].spawned.iter().map(|s| s.object).collect();
    format!("{:?} {spawned:?}", h.engine.world.tilemaps[map].objects)
}

#[test]
fn undo_takes_back_every_kind_of_edit_and_leaves_the_files_first_bytes_and_the_level_as_they_were() {
    let dir = copies("undo", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let first = std::fs::read(&path).unwrap();
    let level = level_state(&h, map);

    let bat = object(&h, map, 4).pos;
    h.engine.ctx().move_object(map, 4, bat + Vec2::new(8.0, 0.0)).unwrap();
    h.engine.ctx().resize_object(map, 2, Vec2::new(104.0, 64.0), Vec2::new(16.0, 16.0)).unwrap();
    let added = h.engine.ctx().add_object(map, "light", Vec2::new(32.0, 32.0)).unwrap();
    h.engine.ctx().delete_object(map, 3).unwrap();
    h.engine.ctx().set_property(map, 5, "radius", Prop::Number(100.0)).unwrap();
    h.step();
    assert_ne!(std::fs::read(&path).unwrap(), first);

    for _ in 0..5 {
        h.engine.ctx().undo_edit().unwrap();
    }
    assert_eq!(std::fs::read(&path).unwrap(), first, "the file's first bytes");
    assert!(h.engine.world.tilemaps[map].objects.iter().all(|o| o.id != added), "the added light is gone");
    h.step();
    assert_eq!(level_state(&h, map), level, "the level as it was, its actors spawned again");
    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("nothing to undo"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), first);
}

#[test]
fn a_65th_edit_lets_the_oldest_go_and_undo_stops_there_and_says_so() {
    let dir = copies("undo_65", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let lamp = object(&h, map, 5).pos;
    h.engine.ctx().move_object(map, 5, lamp + Vec2::new(1.0, 0.0)).unwrap();
    let after_first = std::fs::read(&path).unwrap();
    for dx in 2..=65 {
        h.engine.ctx().move_object(map, 5, lamp + Vec2::new(dx as f32, 0.0)).unwrap();
    }
    for n in 0..64 {
        h.engine.ctx().undo_edit().unwrap_or_else(|e| panic!("undo {n}: {e}"));
    }
    assert_eq!(std::fs::read(&path).unwrap(), after_first, "back to the text after the first edit, which was let go");
    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("last 64 edits"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), after_first);
    assert!(h.engine.ctx().assets.take_errors().iter().any(|r| r.contains("last 64 edits")), "the refusal is reported");
}

#[test]
fn entering_a_level_empties_the_undo_stack() {
    let dir = copies("undo_enter", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let lamp = object(&h, map, 5).pos;
    h.engine.ctx().move_object(map, 5, lamp + Vec2::new(8.0, 0.0)).unwrap();
    let moved = std::fs::read(&path).unwrap();
    h.engine.enter_level(&path, "").unwrap();
    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("nothing to undo"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), moved, "the edit stays");
}

#[test]
fn an_undo_over_a_save_from_tiled_is_refused_with_why_and_keeps_the_save() {
    let dir = copies("undo_saved", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let lamp = object(&h, map, 5).pos;
    h.engine.ctx().move_object(map, 5, lamp + Vec2::new(8.0, 0.0)).unwrap();
    // Tiled saves the file again, with another change.
    let saved = std::fs::read_to_string(&path).unwrap().replacen("\"name\":\"things\"", "\"name\":\"stuff\"", 1);
    assert!(saved.contains("\"stuff\""));
    std::fs::write(&path, &saved).unwrap();
    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("changed on disk") && e.contains("cave.tmj"), "{e}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved, "the save is kept");
}

#[test]
fn an_undo_over_a_save_from_tiled_drops_that_edit_and_the_next_undo_takes_back_the_one_below() {
    let dir = copies("undo_dropped", "levels");
    let (a, b) = (dir.join("hall_a.tmj"), dir.join("hall_b.tmj"));
    let mut h = game(&dir.join("halls.world"));
    let (map_a, map_b) = (level_map(&h, 0), level_map(&h, 1));
    let (first_a, first_b) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    let west = object(&h, map_a, 1).pos;
    h.engine.ctx().move_object(map_a, 1, west + Vec2::new(8.0, 0.0)).unwrap();
    let far = object(&h, map_b, 1).pos;
    h.engine.ctx().move_object(map_b, 1, far + Vec2::new(8.0, 0.0)).unwrap();
    // Tiled saves hall_b again, with another change.
    let saved = std::fs::read_to_string(&b).unwrap().replacen("\"name\":\"things\"", "\"name\":\"stuff\"", 1);
    std::fs::write(&b, &saved).unwrap();

    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("not undone") && e.contains("hall_b.tmj") && e.contains("changed on disk since that edit") && e.contains("dropped from undo"), "{e}");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), saved, "the save is kept");
    assert_ne!(std::fs::read(&a).unwrap(), first_a, "nothing else changed");
    assert_ne!(saved.as_bytes(), first_b);

    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read(&a).unwrap(), first_a, "the next undo takes back hall_a's move");
    assert_eq!(object(&h, map_a, 1).pos, west);
    assert_eq!(std::fs::read_to_string(&b).unwrap(), saved);
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"));
}

#[test]
fn an_object_moved_past_its_maps_edge_in_a_world_stays_in_its_own_map_file() {
    let dir = copies("past_edge", "levels");
    let (a, b) = (dir.join("hall_a.tmj"), dir.join("hall_b.tmj"));
    let mut h = game(&dir.join("halls.world"));
    let map_a = level_map(&h, 0);
    let first_b = std::fs::read(&b).unwrap();
    // hall_a is 128 wide; hall_b starts at (128, 32). The object goes over hall_b's tiles.
    let to = Vec2::new(160.0, 48.0);
    h.engine.ctx().move_object(map_a, 1, to).unwrap();
    assert_eq!(in_file(&a, 1), to, "written to hall_a, past its edge, in its own pixels");
    assert_eq!(object(&h, map_a, 1).pos, to);
    assert_eq!(std::fs::read(&b).unwrap(), first_b, "hall_b is not written");
    assert!(h.engine.world.tilemaps[level_map(&h, 1)].objects.iter().all(|o| o.name != "west"));
}

#[test]
fn an_edit_whose_map_would_not_load_is_refused_before_it_is_written() {
    let dir = copies("not_loading", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read(&path).unwrap();
    // The tileset's picture goes: the map, edited or not, no longer loads.
    std::fs::remove_file(dir.join("tiles.png")).unwrap();
    let lamp = object(&h, map, 5).pos;
    let e = h.engine.ctx().move_object(map, 5, lamp + Vec2::new(8.0, 0.0)).unwrap_err();
    assert!(e.contains("not written") && e.contains("would not load") && e.contains("tiles.png"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), before, "nothing is written");
    assert_eq!(h.engine.ctx().assets.take_errors().last(), Some(&e), "reported");
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"), "nothing to take back");
}

#[test]
fn an_edit_written_whose_reload_fails_says_so_and_can_still_be_undone() {
    let dir = copies("reload_fails", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let before = std::fs::read(&path).unwrap();
    // The picture keeps its PNG header, which reading the map looks at, but cannot be decoded.
    let png = std::fs::read(dir.join("tiles.png")).unwrap();
    let mut broken = png[..33].to_vec();
    broken.extend_from_slice(b"not a picture");
    std::fs::write(dir.join("tiles.png"), &broken).unwrap();
    let lamp = object(&h, map, 5).pos;
    let e = h.engine.ctx().move_object(map, 5, lamp + Vec2::new(8.0, 0.0)).unwrap_err();
    assert!(e.contains("was written") && e.contains("did not load"), "{e}");
    assert_ne!(std::fs::read(&path).unwrap(), before, "the file was written");
    std::fs::write(dir.join("tiles.png"), &png).unwrap();
    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before, "the edit was kept for undo");
    assert_eq!(object(&h, map, 5).pos, lamp);
}

/// The actor the level spawned from the object `id` of its first map, and where it is.
#[cfg(feature = "rewind")]
fn spawned_at(h: &HeadlessGame<InLevel>, id: u32) -> (ActorId, Vec2) {
    let s = h.engine.world.level().unwrap().maps[0].spawned.iter().find(|s| s.object == id).cloned().expect("spawned");
    (s.actor, h.engine.actors.get(s.actor).unwrap().pos)
}

#[test]
#[cfg(feature = "rewind")]
fn an_edit_while_paused_is_written_and_loaded_and_its_actor_respawns_once_the_game_goes_on() {
    let dir = copies("paused", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    h.engine.enable_time_controls(60);
    h.step();
    let (actor, at) = spawned_at(&h, 2);
    h.engine.pause();
    h.step();
    let tick = h.engine.time.tick;
    let slime = object(&h, map, 2).pos;
    h.engine.ctx().move_object(map, 2, slime + Vec2::new(16.0, 0.0)).unwrap();
    assert_eq!(in_file(&path, 2), slime + Vec2::new(16.0, 0.0), "written while paused");
    assert_eq!(object(&h, map, 2).pos, slime + Vec2::new(16.0, 0.0), "loaded at once while paused");
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, tick, "paused: no tick ran");
    assert_eq!(spawned_at(&h, 2), (actor, at), "no tick runs update, so the actor stays");
    assert_eq!(h.engine.game.reloads, 0, "map_reloaded waits for a tick too");
    h.engine.resume();
    h.step();
    let (respawned, now) = spawned_at(&h, 2);
    assert!(respawned != actor && now - at == Vec2::new(16.0, 0.0), "respawned at the next tick that runs update");
    assert_eq!(h.engine.game.reloads, 1);
}

#[test]
fn an_edit_while_the_game_runs_is_written_and_loaded_and_its_actor_respawns_in_the_next_tick() {
    let dir = copies("running", "project");
    let path = dir.join("classes.tmj");
    let mut h = game(&path);
    let map = level_map(&h, 0);
    for _ in 0..3 {
        h.step();
    }
    let spawned = h.engine.world.level().unwrap().maps[0].spawned.clone();
    let slime = object(&h, map, 2).pos;
    h.engine.ctx().move_object(map, 2, slime + Vec2::new(0.0, 8.0)).unwrap();
    assert_eq!(in_file(&path, 2), slime + Vec2::new(0.0, 8.0));
    assert_eq!(object(&h, map, 2).pos, slime + Vec2::new(0.0, 8.0));
    assert_eq!(h.engine.world.level().unwrap().maps[0].spawned, spawned, "the actors change only in the next tick");
    h.step();
    assert_ne!(h.engine.world.level().unwrap().maps[0].spawned, spawned, "respawned in the next tick");
    assert_eq!(h.engine.game.reloads, 1);
}

// ---- Undo shared with the Sheet Editor ---------------------

#[cfg(feature = "aseprite")]
#[test]
fn undo_takes_back_map_and_sheet_edits_on_one_stack_in_the_order_they_were_made() {
    use voidlith::assets::{Grid, LoadOpts, sidecar_path};
    let dir = copies("undo_with_sheets", "levels");
    std::fs::copy("tests/assets/grid.png", dir.join("grid.png")).unwrap();
    let (path, json) = (dir.join("cave.tmj"), sidecar_path(&dir.join("grid.png")));
    let mut h = game(&path);
    let map = level_map(&h, 0);
    let grid = Grid::new(6, 5).margin(2).spacing(1);
    let sheet = h.engine.assets.load_sheet_with(&mut h.engine.renderer, "grid", dir.join("grid.png"), LoadOpts::new(Pivot::Center).grid(grid)).unwrap();
    let tags = |h: &HeadlessGame<InLevel>| h.engine.assets.sheet(sheet).tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    let first = std::fs::read(&path).unwrap();
    let lamp = object(&h, map, 5).pos;

    h.engine.ctx().move_object(map, 5, lamp + Vec2::new(8.0, 0.0)).unwrap();
    let moved = std::fs::read(&path).unwrap();
    h.engine.ctx().rename_tag(sheet, "row0", "walk").unwrap();
    let renamed = std::fs::read_to_string(&json).unwrap();
    h.engine.ctx().move_object(map, 5, lamp + Vec2::new(16.0, 0.0)).unwrap();
    h.engine.ctx().delete_tag(sheet, "row1").unwrap();

    h.engine.ctx().undo_edit().unwrap();
    assert_eq!((std::fs::read_to_string(&json).unwrap(), tags(&h)), (renamed, vec!["walk".to_string(), "row1".to_string()]), "the tag deletion first");
    assert_eq!(object(&h, map, 5).pos, lamp + Vec2::new(16.0, 0.0), "the map is not touched");
    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), moved, "then the second move");
    assert_eq!(tags(&h), ["walk", "row1"], "the sheet is not touched");
    h.engine.ctx().undo_edit().unwrap();
    assert!(!json.exists() && tags(&h) == ["row0", "row1"], "then the rename, which made the sidecar");
    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), first, "then the first move");
    assert_eq!(object(&h, map, 5).pos, lamp);
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"));

    // Entering a level empties the stack of sheet edits too.
    h.engine.ctx().rename_tag(sheet, "row0", "walk").unwrap();
    h.engine.ctx().enter_level(&path, "").unwrap();
    h.step();
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"));
    assert!(json.exists(), "the edit stays written");
}
