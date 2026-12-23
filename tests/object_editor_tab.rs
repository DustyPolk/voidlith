//! The Object Editor's tab (SPEC.md section 18.7): with the
//! tuning panel's `objects` tab open, every object of the level is drawn as its box and class,
//! a click picks one and a drag moves it, written to its Tiled file once, on release. Every
//! test works on copies of the fixtures in a folder of its own.
#![cfg(all(feature = "debug-overlay", feature = "tiled"))]

use voidlith::engine::tuning::{TuneSide, TuneTab};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::tilemap::Prop;
use std::path::{Path, PathBuf};

/// A folder of the test's own holding a copy of the fixture folder `from`.
fn copies(name: &str, from: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("object_editor_tab").join(name);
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

/// A game in the level `LEVEL`, with hot reload off, that counts the presses it sees.
#[derive(Clone)]
struct InLevel {
    /// How many times `Game::map_reloaded` was called.
    reloads: usize,
    /// Mouse presses the game saw.
    presses: usize,
    /// Ticks in which the game saw one of the tab's keys down: Shift, Delete, Ctrl or Z.
    keys: usize,
}

impl InLevel {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.enter_level(LEVEL.with_borrow(|l| l.clone()), "").unwrap();
        InLevel { reloads: 0, presses: 0, keys: 0 }
    }
}

impl Game for InLevel {
    fn update(&mut self, ctx: &mut Ctx) {
        self.presses += [MouseButton::Left, MouseButton::Right, MouseButton::Middle].iter().filter(|&&b| ctx.input.mouse_pressed(b)).count();
        self.keys += [Key::Shift, Key::Delete, Key::Ctrl, Key::Z].iter().any(|&k| ctx.input.key_down(k)) as usize;
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 48.0));
    }
    fn map_reloaded(&mut self, _: &mut Ctx, _: usize) {
        self.reloads += 1;
    }
}

/// The level at `level` with the panel open on the `objects` tab, input recorded. The map is
/// 128 by 96 pixels, the view 192 by 96 round its middle and the window four times that, so
/// the panel covers none of the map's left 112 pixels.
fn game(level: &Path) -> HeadlessGame<InLevel> {
    LEVEL.set(level.to_path_buf());
    let mut cfg = Config::new("object editor tab");
    cfg.gfx = GfxConfig {
        virtual_size: (192, 96),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 4, InLevel::init).unwrap();
    h.engine.record_input(600);
    h.engine.set_tune_panel(true);
    h.engine.set_tune_tab(TuneTab::Objects);
    h.step();
    h
}

fn level_map(h: &HeadlessGame<InLevel>) -> usize {
    h.engine.world.level().expect("in a level").maps[0].index
}

fn object(h: &HeadlessGame<InLevel>, map: usize, id: u32) -> voidlith::world::tilemap::MapObject {
    h.engine.world.tilemaps[map].objects.iter().find(|o| o.id == id).cloned().expect("the object is in the map")
}

/// Where the world point `at` is in the window, by the last frame's view.
fn window_of(h: &HeadlessGame<impl Game>, at: Vec2) -> Vec2 {
    let origin = h.engine.renderer.window_to_world(Vec2::ZERO);
    let per_pixel = h.engine.renderer.window_to_world(Vec2::ONE) - origin;
    (at - origin) / per_pixel
}

fn mouse(h: &mut HeadlessGame<impl Game>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

fn click(h: &mut HeadlessGame<impl Game>, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

fn key(h: &mut HeadlessGame<impl Game>, key: Key, down: bool) {
    h.engine.input.set_key(key, down);
    h.step();
}

fn recorded_key(h: &HeadlessGame<InLevel>, key: Key) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().key_down(key))
}

fn recorded_press(h: &HeadlessGame<InLevel>) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().mouse_down(MouseButton::Left))
}

fn pictures() -> PathBuf {
    let dir = Path::new("target/shots/76c");
    std::fs::create_dir_all(dir).unwrap();
    dir.to_path_buf()
}

#[test]
fn a_dragged_light_is_written_once_on_release_and_shows_there_in_the_next_frame() {
    let dir = copies("light", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    let lamp = object(&h, map, 5);
    assert_eq!((lamp.class.as_str(), lamp.pos), ("light", Vec2::new(64.0, 16.0)));
    h.save_output(pictures().join("objects_tab.png")).unwrap();
    let before = std::fs::read_to_string(&path).unwrap();

    // 21 by 10 pixels in the world, snapped to the map's 8-pixel grid: 24 by 8.
    let from = window_of(&h, lamp.pos);
    mouse(&mut h, from, true);
    assert_eq!(h.engine.tune_object(), Some((map, 5)), "the press picked the lamp");
    let (half, there) = (window_of(&h, lamp.pos + Vec2::new(12.0, 4.0)), window_of(&h, lamp.pos + Vec2::new(21.0, 10.0)));
    mouse(&mut h, half, true);
    mouse(&mut h, there, true);
    h.save_output(pictures().join("objects_drag.png")).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "nothing is written while the drag lasts");
    assert_eq!(object(&h, map, 5).pos, lamp.pos, "only the box moves while the drag lasts");

    mouse(&mut h, there, false);
    let old = "\"x\":64,\n                 \"y\":16\n";
    assert_eq!(before.matches(old).count(), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before.replacen(old, "\"x\":88,\n                 \"y\":24\n", 1));
    assert_eq!(object(&h, map, 5).pos, Vec2::new(88.0, 24.0), "the level has the light at its new place for the next frame");
    h.step();
    h.save_output(pictures().join("objects_moved.png")).unwrap();
    for _ in 0..40 {
        h.step();
    }
    assert_eq!(h.engine.game.reloads, 1, "exactly one write, one reload");
    assert_eq!(h.engine.game.presses, 0, "the game saw no press");
    assert!(!recorded_press(&h), "the recorded input holds no press");
    assert_eq!(h.engine.tune_object(), Some((map, 5)), "the lamp stays picked");
}

#[test]
fn a_click_picks_the_smallest_box_and_another_at_the_same_place_the_next() {
    let dir = copies("pick", "levels");
    let mut h = game(&dir.join("cave.tmj"));
    let map = level_map(&h);
    // Stack three objects: the entry `east` (8 by 16 at 104, 64), the spawn `bat` (8 by 8)
    // inside it, and the point light `lamp`, picked by a box of 4 by 4 round it, inside both.
    h.engine.ctx().move_object(map, 4, Vec2::new(104.0, 68.0)).unwrap();
    h.engine.ctx().move_object(map, 5, Vec2::new(106.0, 72.0)).unwrap();
    h.step();
    let reloads = h.engine.game.reloads;
    let all = window_of(&h, Vec2::new(105.5, 71.5));
    let mut picks = Vec::new();
    for _ in 0..4 {
        click(&mut h, all);
        picks.push(h.engine.tune_object().map(|(_, id)| id));
    }
    assert_eq!(picks, [Some(5), Some(4), Some(2), Some(5)], "smallest first, then the next larger, round again");

    // Elsewhere in `east` only `east` is under the press. A click inside the picked `east` at
    // another place picks the smallest box there, as any click does: the lamp.
    let east = window_of(&h, Vec2::new(110.0, 65.0));
    click(&mut h, east);
    assert_eq!(h.engine.tune_object(), Some((map, 2)));
    click(&mut h, all + Vec2::new(4.0, 0.0));
    assert_eq!(h.engine.tune_object(), Some((map, 5)), "the small box inside the picked large one");
    h.step();
    assert_eq!(h.engine.game.reloads, reloads, "picking by clicks writes nothing");
    // A press where the picked object is the smallest box still drags it.
    let lamp = object(&h, map, 5).pos;
    mouse(&mut h, all + Vec2::new(8.0, 0.0), true);
    mouse(&mut h, all + Vec2::new(40.0, 0.0), true);
    mouse(&mut h, all + Vec2::new(40.0, 0.0), false);
    assert_eq!(h.engine.tune_object(), Some((map, 5)));
    assert_eq!((lamp, object(&h, map, 5).pos), (Vec2::new(106.0, 72.0), Vec2::new(112.0, 72.0)), "dragged 8 pixels, onto the grid");
    h.engine.ctx().undo_edit().unwrap();
    h.step();
    let reloads = h.engine.game.reloads;
    let nothing = window_of(&h, Vec2::new(10.0, 10.0));
    click(&mut h, nothing);
    assert_eq!(h.engine.tune_object(), None, "a press on no object picks none");

    // On this tab a press on an actor picks no actor.
    let slime = h.engine.world.level().unwrap().maps[0].spawned.iter().find(|s| s.object == 3).unwrap().actor;
    let on_slime = window_of(&h, h.engine.actors.get(slime).unwrap().center());
    click(&mut h, on_slime);
    assert_eq!(h.engine.tune_selection(), None, "the actor inspector picked nothing");
    assert_eq!(h.engine.tune_object(), Some((map, 3)), "the slime's spawn object is picked");
    assert_eq!(h.engine.game.presses, 0);
    h.step();
    assert_eq!(h.engine.game.reloads, reloads, "a click moves nothing and writes nothing");
}

#[test]
fn with_shift_a_drag_moves_by_whole_pixels() {
    let dir = copies("shift", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    let bat = object(&h, map, 4).pos;
    assert_eq!(bat, Vec2::new(64.0, 40.0));
    let from = window_of(&h, bat + Vec2::new(4.0, 4.0));
    let to = window_of(&h, bat + Vec2::new(9.25, 1.25));
    mouse(&mut h, from, true);
    h.engine.input.set_key(Key::Shift, true);
    mouse(&mut h, to, true);
    mouse(&mut h, to, false);
    h.engine.input.set_key(Key::Shift, false);
    h.step();
    assert_eq!(object(&h, map, 4).pos, Vec2::new(69.0, 37.0), "5.25 by -2.75 to the nearest pixel");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"x\":69,\n                 \"y\":37\n"), "written as whole numbers");
    // Without shift the same drag lands on the 8-pixel grid.
    let (from, to) = (window_of(&h, Vec2::new(73.0, 41.0)), window_of(&h, Vec2::new(78.25, 38.25)));
    mouse(&mut h, from, true);
    mouse(&mut h, to, true);
    mouse(&mut h, to, false);
    assert_eq!(object(&h, map, 4).pos, Vec2::new(72.0, 32.0), "74.25 by 34.25 to the nearest cell corner");
}

#[test]
fn a_tmx_maps_objects_are_shown_and_picked_but_not_moved_and_the_tab_says_why() {
    let dir = copies("tmx", "levels");
    let path = dir.join("cave.tmx");
    let mut h = game(&path);
    let map = level_map(&h);
    let before = std::fs::read(&path).unwrap();
    let lamp = object(&h, map, 5).pos;
    let (from, to) = (window_of(&h, lamp), window_of(&h, lamp + Vec2::new(24.0, 8.0)));
    mouse(&mut h, from, true);
    mouse(&mut h, to, true);
    mouse(&mut h, to, false);
    h.step();
    assert_eq!(h.engine.tune_object(), Some((map, 5)), "picked");
    assert_eq!(object(&h, map, 5).pos, lamp, "not moved");
    assert_eq!(std::fs::read(&path).unwrap(), before, "not written");
    assert_eq!(h.engine.game.reloads, 0);
    let why = h.engine.tune_object_message();
    assert!(why.contains("cave.tmx") && why.contains(".tmx map is shown but not edited"), "{why}");
    assert!(h.engine.tune_widget_rect("object.x").is_some(), "the picked object's rows are shown");
    h.save_output(pictures().join("objects_tmx.png")).unwrap();
}

/// Clicks object `id` to pick it.
fn pick(h: &mut HeadlessGame<InLevel>, map: usize, id: u32) {
    let o = object(h, map, id);
    let at = window_of(h, o.pos + o.size * 0.5);
    click(h, at);
    assert_eq!(h.engine.tune_object(), Some((map, id)));
}

/// Where the panel drew the widget `key`.
fn widget(h: &HeadlessGame<InLevel>, key: &str) -> voidlith::engine::tuning::WidgetRect {
    h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("no widget {key}"))
}

fn prop(h: &HeadlessGame<InLevel>, map: usize, id: u32, name: &str) -> Prop {
    object(h, map, id).prop(name).cloned().unwrap_or_else(|| panic!("object {id} has no {name}"))
}

#[test]
fn a_dragged_property_slider_writes_once_on_release() {
    let dir = copies("slider", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    pick(&mut h, map, 5);
    assert_eq!(prop(&h, map, 5, "radius"), Prop::Number(64.0));
    let before = std::fs::read_to_string(&path).unwrap();
    let bar = widget(&h, "property.radius");
    mouse(&mut h, bar.centre(), true);
    for dx in [10.0, 20.0, 30.0] {
        mouse(&mut h, bar.centre() + Vec2::new(dx, 0.0), true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "nothing is written while the slider is held");
    }
    h.save_output(pictures().join("objects_property.png")).unwrap();
    mouse(&mut h, bar.centre() + Vec2::new(30.0, 0.0), false);
    let Prop::Number(radius) = prop(&h, map, 5, "radius") else { panic!() };
    assert!(radius > 64.0 && radius.fract() == 0.0, "dragged right, whole: {radius}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert_ne!(text, before);
    assert!(text.contains(&format!("\"name\":\"radius\",\n                         \"type\":\"float\",\n                         \"value\":{radius}\n")), "{text}");
    for _ in 0..40 {
        h.step();
    }
    assert_eq!(h.engine.game.reloads, 1, "one write, one reload");
    assert_eq!(h.engine.tune_object_message(), "");

    // A click types a number; Enter writes it.
    let bar = widget(&h, "property.intensity");
    click(&mut h, bar.centre());
    h.engine.input.type_text("2.5");
    h.engine.input.set_key(Key::Enter, true);
    h.step();
    h.engine.input.set_key(Key::Enter, false);
    h.step();
    assert_eq!(prop(&h, map, 5, "intensity"), Prop::Number(2.5));
    assert_eq!(h.engine.game.reloads, 2);
}

#[test]
fn kind_and_shadow_offer_exactly_their_enums_values() {
    let dir = copies("enums", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    pick(&mut h, map, 5);
    let cycle = |h: &mut HeadlessGame<InLevel>, name: &str| {
        let first = prop(h, map, 5, name);
        let mut seen = vec![first.clone()];
        for _ in 0..6 {
            let r = widget(h, &format!("property.{name}"));
            // The right half steps forward.
            click(h, r.min + r.size * Vec2::new(0.75, 0.5));
            let now = prop(h, map, 5, name);
            if now == first {
                break;
            }
            seen.push(now);
        }
        seen
    };
    let text = |v: &[&str]| v.iter().map(|s| Prop::Text(s.to_string())).collect::<Vec<_>>();
    assert_eq!(cycle(&mut h, "kind"), text(&["point", "spot"]));
    assert_eq!(cycle(&mut h, "shadow"), text(&["soft", "none", "hard"]));
    assert_eq!(voidlith::tiled::enum_values("light_shadow").unwrap(), ["none", "hard", "soft"]);
    let file = std::fs::read_to_string(&path).unwrap();
    assert!(file.contains("\"propertytype\":\"light_shadow\""), "{file}");
}

#[test]
fn a_read_only_property_is_shown_and_cannot_be_changed_from_the_tab() {
    let dir = copies("read_only", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    // The spawn `bat`: `tags` is set in the file, `behaviour` and `sheet` are the project's.
    pick(&mut h, map, 4);
    let before = std::fs::read(&path).unwrap();
    for key in ["property.tags", "property.behaviour", "property.sheet"] {
        let r = widget(&h, key);
        mouse(&mut h, r.min + Vec2::new(4.0, 4.0), true);
        mouse(&mut h, r.min + r.size - Vec2::new(4.0, 4.0), true);
        mouse(&mut h, r.min + r.size - Vec2::new(4.0, 4.0), false);
        h.engine.input.type_text("7");
        h.engine.input.set_key(Key::Enter, true);
        h.step();
        h.engine.input.set_key(Key::Enter, false);
    }
    h.step();
    assert_eq!(std::fs::read(&path).unwrap(), before, "nothing written");
    assert_eq!(h.engine.game.reloads, 0);
    assert_eq!(prop(&h, map, 4, "tags"), Prop::Text("enemy".into()));
}

/// The Moving Solid the level spawned from object `id` of its first map.
fn solid_of(h: &HeadlessGame<InLevel>, id: u32) -> MovingSolid {
    let made = h.engine.world.level().unwrap().maps[0].solids.iter().find(|s| s.object == id).expect("a Moving Solid from the object").solid;
    h.engine.world.solids.get(made).expect("the solid is there")
}

#[test]
fn a_solid_resized_by_its_handle_is_written_once_and_respawns_with_its_new_size() {
    let dir = copies("resize", "solids");
    let path = dir.join("lift.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    let lift = object(&h, map, 2);
    assert_eq!((lift.class.as_str(), lift.pos, lift.size), ("solid", Vec2::new(40.0, 72.0), Vec2::new(24.0, 4.0)));
    assert_eq!(solid_of(&h, 2).size, UVec2::new(24, 4));
    let at = window_of(&h, Vec2::new(52.0, 74.0));
    click(&mut h, at);
    assert_eq!(h.engine.tune_object(), Some((map, 2)));
    let before = std::fs::read_to_string(&path).unwrap();

    // The bottom-right handle, dragged 15 by 7 pixels: its corner snaps to the 8-pixel grid at (80, 80).
    let at = window_of(&h, Vec2::new(64.0, 76.0));
    mouse(&mut h, at, true);
    let at = window_of(&h, Vec2::new(71.0, 79.0));
    mouse(&mut h, at, true);
    let at = window_of(&h, Vec2::new(79.0, 83.0));
    mouse(&mut h, at, true);
    h.save_output(pictures().join("objects_resize.png")).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "nothing is written while the drag lasts");
    assert_eq!(h.engine.tune_object(), Some((map, 2)), "a press on a handle picks nothing else");
    let at = window_of(&h, Vec2::new(79.0, 83.0));
    mouse(&mut h, at, false);

    let old = "\"height\": 4,\n     \"id\": 2,";
    assert_eq!(before.matches(old).count(), 1);
    let expected = before.replacen(old, "\"height\": 8,\n     \"id\": 2,", 1).replacen("\"width\": 24,\n     \"x\": 40,", "\"width\": 40,\n     \"x\": 40,", 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected, "the size only");
    assert_eq!((object(&h, map, 2).pos, object(&h, map, 2).size), (Vec2::new(40.0, 72.0), Vec2::new(40.0, 8.0)));
    for _ in 0..40 {
        h.step();
    }
    let solid = solid_of(&h, 2);
    assert_eq!((solid.pos, solid.size), (IVec2::new(40, 72), UVec2::new(40, 8)), "the reloaded Moving Solid has the new size");
    assert_eq!(h.engine.game.reloads, 1, "exactly one write, one reload");
    assert_eq!(h.engine.game.presses, 0, "the game saw no press");

    // With Shift the top-left handle moves by whole pixels and the bottom-right corner stays.
    let at = window_of(&h, Vec2::new(40.0, 72.0));
    mouse(&mut h, at, true);
    h.engine.input.set_key(Key::Shift, true);
    let at = window_of(&h, Vec2::new(36.75, 70.25));
    mouse(&mut h, at, true);
    let at = window_of(&h, Vec2::new(36.75, 70.25));
    mouse(&mut h, at, false);
    h.engine.input.set_key(Key::Shift, false);
    assert_eq!((object(&h, map, 2).pos, object(&h, map, 2).size), (Vec2::new(37.0, 70.0), Vec2::new(43.0, 10.0)));
}

#[test]
fn a_point_has_no_handles_and_a_drag_from_its_corner_moves_it() {
    let dir = copies("point", "solids");
    let path = dir.join("lift.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    let start = object(&h, map, 1);
    assert_eq!((start.class.as_str(), start.pos, start.size), ("entry", Vec2::new(16.0, 72.0), Vec2::ZERO));
    let at = window_of(&h, Vec2::new(16.0, 72.0));
    click(&mut h, at);
    assert_eq!(h.engine.tune_object(), Some((map, 1)));
    // Where a handle would be, at the corner of the small square it is picked by.
    let (corner, there) = (window_of(&h, Vec2::new(14.0, 70.0)), window_of(&h, Vec2::new(30.0, 70.0)));
    mouse(&mut h, corner, true);
    mouse(&mut h, there, true);
    mouse(&mut h, there, false);
    let moved = object(&h, map, 1);
    assert_eq!((moved.pos, moved.size), (Vec2::new(32.0, 72.0), Vec2::ZERO), "moved, not resized");
}

#[test]
fn delete_deletes_the_picked_object_and_neither_it_nor_shift_reaches_the_game() {
    let dir = copies("delete", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    let bat = object(&h, map, 4);
    assert_eq!(bat.class, "spawn");
    let before = std::fs::read_to_string(&path).unwrap();
    let on_bat = window_of(&h, bat.pos + Vec2::new(4.0, 4.0));
    click(&mut h, on_bat);
    assert_eq!(h.engine.tune_object(), Some((map, 4)));
    key(&mut h, Key::Shift, true);
    key(&mut h, Key::Shift, false);
    key(&mut h, Key::Delete, true);
    key(&mut h, Key::Delete, false);
    assert!(h.engine.world.tilemaps[map].objects.iter().all(|o| o.id != 4), "the bat's spawn is gone");
    let after = std::fs::read_to_string(&path).unwrap();
    let value: serde_json::Value = serde_json::from_str(&after).unwrap();
    assert!(value["layers"].as_array().unwrap().iter().flat_map(|l| l["objects"].as_array().into_iter().flatten()).all(|o| o["id"] != 4));
    assert!(after.len() < before.len() && h.engine.tune_object().is_none(), "written, and nothing is picked");
    assert_eq!(h.engine.tune_object_message(), "");
    h.step();
    assert!(h.engine.world.level().unwrap().maps[0].spawned.iter().all(|s| s.object != 4), "its actor is gone");
    assert_eq!((h.engine.game.keys, h.engine.game.presses), (0, 0), "the game saw neither key nor the click");
    assert!(!recorded_key(&h, Key::Shift) && !recorded_key(&h, Key::Delete), "the recorded input holds neither key");

    // With nothing picked Delete does nothing; on the tuning tab the keys are the game's again.
    key(&mut h, Key::Delete, true);
    key(&mut h, Key::Delete, false);
    h.engine.set_tune_tab(TuneTab::Tuning);
    key(&mut h, Key::Shift, true);
    key(&mut h, Key::Shift, false);
    assert_eq!(h.engine.game.reloads, 1, "one write");
    assert!(h.engine.game.keys > 0 && recorded_key(&h, Key::Shift), "Shift reached the game and the recording");
}

#[test]
fn delete_while_a_number_is_typed_deletes_nothing() {
    let dir = copies("delete_typing", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    pick(&mut h, map, 5);
    let before = std::fs::read_to_string(&path).unwrap();
    let bar = widget(&h, "property.intensity");
    click(&mut h, bar.centre());
    h.engine.input.type_text("2");
    h.step();
    key(&mut h, Key::Delete, true);
    key(&mut h, Key::Delete, false);
    assert!(h.engine.world.tilemaps[map].objects.iter().any(|o| o.id == 5), "the light is still there");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "nothing is written while typing");
    assert_eq!(h.engine.tune_object(), Some((map, 5)), "still picked");
    assert_eq!(h.engine.game.reloads, 0);
}

#[test]
fn a_new_object_goes_into_the_map_under_the_cursor_on_its_tile() {
    let dir = copies("add", "levels");
    let mut h = game(&dir.join("halls.world"));
    // The panel on the left, so that both maps are seen: hall_a at (0, 0), hall_b at (128, 32).
    h.engine.set_tune_side(TuneSide::Left);
    h.step();
    let [a, b] = ["hall_a.tmj", "hall_b.tmj"].map(|f| dir.join(f));
    let (a_before, b_before) = (std::fs::read_to_string(&a).unwrap(), std::fs::read_to_string(&b).unwrap());
    let hall_b = h.engine.world.level().unwrap().maps.iter().find(|m| m.path.ends_with("hall_b.tmj")).unwrap().index;

    // `add` steps from `none` to `player` to `spawn`.
    let add = h.engine.tune_widget_rect("add").expect("the add row is shown");
    let forward = add.min + Vec2::new(add.size.x * 0.75, add.size.y * 0.5);
    click(&mut h, forward);
    click(&mut h, forward);
    assert_eq!(h.engine.game.reloads, 0, "choosing adds nothing");
    let in_hall_b = window_of(&h, Vec2::new(141.5, 61.0));
    click(&mut h, in_hall_b);

    assert_eq!(std::fs::read_to_string(&a).unwrap(), a_before, "the map not under the cursor is not written");
    let spawn = object(&h, hall_b, 4);
    assert_eq!((spawn.class.as_str(), spawn.pos, spawn.size), ("spawn", Vec2::new(136.0, 56.0), Vec2::new(8.0, 8.0)), "on the tile under the cursor");
    assert_ne!(std::fs::read_to_string(&b).unwrap(), b_before);
    assert_eq!(h.engine.tune_object(), Some((hall_b, 4)), "the new object is picked");
    h.step();
    assert!(h.engine.world.level().unwrap().maps.iter().any(|m| m.index == hall_b && m.spawned.iter().any(|s| s.object == 4)), "it spawned");

    // The choice went back to `none`: the next click picks.
    let in_hall_a = window_of(&h, Vec2::new(30.0, 30.0));
    click(&mut h, in_hall_a);
    assert_eq!(h.engine.tune_object(), None);
    assert_eq!(h.engine.game.reloads, 1);
    assert_eq!(h.engine.game.presses, 0);
}

/// Drags the bar `key` by `dx` window pixels and lets it go. A frame is drawn first, as a
/// write can change the order of the rows.
fn drag_bar(h: &mut HeadlessGame<InLevel>, key: &str, dx: f32) {
    h.step();
    let bar = widget(h, key);
    mouse(h, bar.centre(), true);
    mouse(h, bar.centre() + Vec2::new(dx, 0.0), true);
    mouse(h, bar.centre() + Vec2::new(dx, 0.0), false);
}

fn radius(h: &HeadlessGame<InLevel>, map: usize) -> f64 {
    let Prop::Number(r) = prop(h, map, 5, "radius") else { panic!("radius is a number") };
    r
}

#[test]
fn ctrl_z_undoes_the_last_edit_ctrl_still_gives_fine_steps_and_neither_key_reaches_the_game() {
    let dir = copies("undo", "levels");
    let path = dir.join("cave.tmj");
    let mut h = game(&path);
    let map = level_map(&h);
    pick(&mut h, map, 5);
    let first = std::fs::read(&path).unwrap();

    drag_bar(&mut h, "property.radius", 20.0);
    let coarse = radius(&h, map) - 64.0;
    let after_coarse = std::fs::read(&path).unwrap();
    // With Ctrl held the same drag moves the bar by fine steps.
    h.engine.input.set_key(Key::Ctrl, true);
    drag_bar(&mut h, "property.radius", 20.0);
    let fine = radius(&h, map) - 64.0 - coarse;
    assert!(coarse > 0.0 && fine > 0.0 && fine < coarse, "fine steps with Ctrl: {coarse} then {fine}");
    h.step();
    assert_eq!(h.engine.game.reloads, 2, "two writes");

    // Ctrl+Z, twice: the file's first bytes again.
    key(&mut h, Key::Z, true);
    key(&mut h, Key::Z, false);
    assert!(std::fs::read(&path).unwrap() == after_coarse, "the fine drag is taken back");
    assert_eq!(radius(&h, map), 64.0 + coarse);
    key(&mut h, Key::Z, true);
    key(&mut h, Key::Z, false);
    assert!(std::fs::read(&path).unwrap() == first, "and the first drag");
    assert_eq!((radius(&h, map), h.engine.tune_object_message()), (64.0, ""));
    // A third has nothing left and says so.
    key(&mut h, Key::Z, true);
    key(&mut h, Key::Z, false);
    assert!(h.engine.tune_object_message().contains("nothing to undo"), "{}", h.engine.tune_object_message());
    key(&mut h, Key::Ctrl, false);
    // Z alone undoes nothing.
    drag_bar(&mut h, "property.radius", 20.0);
    let dragged = std::fs::read(&path).unwrap();
    key(&mut h, Key::Z, true);
    key(&mut h, Key::Z, false);
    assert!(std::fs::read(&path).unwrap() == dragged, "Z without Ctrl is no undo");
    assert_eq!(h.engine.game.keys, 0, "the game saw neither Ctrl nor Z");
    assert!(!recorded_key(&h, Key::Ctrl) && !recorded_key(&h, Key::Z), "the recorded input holds neither key");
}
