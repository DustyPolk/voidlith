//! The Sheet Editor's API (SPEC.md section 18.8): an edit of a
//! PNG sheet's grid or tags is written to its Aseprite JSON sidecar and the sheet is loaded
//! again at once. Every test works on copies of the fixtures in a folder of its own and reads
//! the sidecar back through `load_sheet`; they need a GPU adapter (a software one is fine).
//!
//! `tests/assets/grid.png` (made by `grid_sheet.py`) is 24x15: 6x5 cells, margin 2, spacing 1,
//! three columns and two rows, the last cell empty: five frames, tags `row0` (0 to 2) and
//! `row1` (3 and 4).
#![cfg(feature = "aseprite")]

use voidlith::assets::{AnimDirection, Grid, LoadOpts, Rect, SheetId, SheetOrigin, SpriteSheet, sidecar_path};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A folder of the test's own holding copies of `files`.
fn copies(name: &str, files: &[&str]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sheet_editor").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in files {
        std::fs::copy(f, dir.join(Path::new(f).file_name().unwrap())).unwrap();
    }
    dir
}

fn cut() -> Grid {
    Grid::new(6, 5).margin(2).spacing(1)
}

#[derive(Clone)]
struct Empty;

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

/// A game with hot reload off (an edit must not wait for the file poll) and `png` of `dir`
/// loaded as the sheet `hero` with `opts`.
fn game(dir: &Path, png: &str, opts: LoadOpts) -> (HeadlessGame<Empty>, SheetId) {
    let mut cfg = Config::new("sheet_editor");
    cfg.gfx = GfxConfig {
        virtual_size: (64, 36),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
        ctx.hot_reload.enabled = false;
        Empty
    })
    .unwrap();
    let id = h.engine.assets.load_sheet_with(&mut h.engine.renderer, "hero", dir.join(png), opts).unwrap();
    (h, id)
}

/// The sheet the sidecar beside `png` gives a fresh load, with no grid: its tags' names,
/// ranges, directions and repeats, and its frame durations.
fn read_back(h: &mut HeadlessGame<Empty>, png: &Path) -> (Vec<(String, usize, usize, AnimDirection, u16)>, Vec<u32>) {
    let id = h.engine.assets.load_sheet(&mut h.engine.renderer, "read_back", png, Pivot::Center).unwrap();
    assert_eq!(h.engine.assets.sheet_origin(id), Some(&SheetOrigin::Sidecar { app: "voidlith".into() }), "read through the sidecar");
    let sheet = h.engine.assets.sheet(id);
    let tags = sheet.tags.iter().map(|t| (t.name.clone(), t.from, t.to, t.direction, t.repeat)).collect();
    (tags, sheet.durations_ms.clone())
}

fn tag(name: &str, from: usize, to: usize, direction: AnimDirection, repeat: u16) -> (String, usize, usize, AnimDirection, u16) {
    (name.to_string(), from, to, direction, repeat)
}

fn names(h: &HeadlessGame<Empty>, id: SheetId) -> Vec<String> {
    h.engine.assets.sheet(id).tags.iter().map(|t| t.name.clone()).collect()
}

#[test]
fn a_bare_grids_first_edit_writes_a_sidecar_that_loads_with_its_frames_and_tags() {
    let dir = copies("first_edit", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    assert!(!sidecar_path(&png).exists());

    h.engine.ctx().rename_tag(id, "row0", "walk").unwrap();

    let text = std::fs::read_to_string(sidecar_path(&png)).expect("the first edit wrote a sidecar");
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["meta"]["app"], "voidlith");
    assert_eq!(json["meta"]["image"], "grid.png");
    assert!(json["frames"].is_array(), "Aseprite's array layout");
    // Loaded again at once, with hot reload off, now through its sidecar.
    assert_eq!(names(&h, id), ["walk", "row1"]);
    assert_eq!(h.engine.assets.sheet_origin(id), Some(&SheetOrigin::Sidecar { app: "voidlith".into() }));
    let (tags, durations) = read_back(&mut h, &png);
    assert_eq!(tags, [tag("walk", 0, 2, AnimDirection::Forward, 0), tag("row1", 3, 4, AnimDirection::Forward, 0)]);
    assert_eq!(durations, [100; 5]);
    // The frames are the grid's: the same pictures as the grid load gives.
    let again = h.engine.assets.find("read_back").unwrap();
    assert_eq!(h.engine.assets.sheet_layout(again), h.engine.assets.sheet_layout(id));
    assert_eq!(h.engine.assets.sheet(again).size, (6, 5));
}

#[test]
fn tag_edits_write_through_and_an_identical_edit_writes_nothing() {
    let dir = copies("tags", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let mut ctx = h.engine.ctx();
    ctx.add_tag(id, "bounce", 1, 3).unwrap();
    ctx.set_tag_range(id, "bounce", 2, 4).unwrap();
    ctx.set_tag_direction(id, "bounce", AnimDirection::PingPong).unwrap();
    ctx.set_tag_repeat(id, "bounce", 2).unwrap();
    ctx.delete_tag(id, "row1").unwrap();
    let (tags, _) = read_back(&mut h, &png);
    assert_eq!(tags, [tag("row0", 0, 2, AnimDirection::Forward, 0), tag("bounce", 2, 4, AnimDirection::PingPong, 2)]);
    assert_eq!(names(&h, id), ["row0", "bounce"], "the sheet itself was loaded again");

    // The same edit again changes nothing and writes nothing.
    let json = sidecar_path(&png);
    let (text, stamp) = (std::fs::read_to_string(&json).unwrap(), std::fs::metadata(&json).unwrap().modified().unwrap());
    std::thread::sleep(std::time::Duration::from_millis(20));
    h.engine.ctx().set_tag_direction(id, "bounce", AnimDirection::PingPong).unwrap();
    h.engine.ctx().rename_tag(id, "bounce", "bounce").unwrap();
    assert_eq!(std::fs::metadata(&json).unwrap().modified().unwrap(), stamp, "not written");

    // A stable key order: an edit and its reverse give the same bytes back.
    h.engine.ctx().rename_tag(id, "bounce", "hop").unwrap();
    assert_ne!(std::fs::read_to_string(&json).unwrap(), text);
    h.engine.ctx().rename_tag(id, "hop", "bounce").unwrap();
    assert_eq!(std::fs::read_to_string(&json).unwrap(), text, "the same text, key for key");
}

#[test]
fn a_tag_edit_the_sheet_cannot_take_is_refused_with_why_and_changes_nothing() {
    let dir = copies("refused", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let refusals = [
        h.engine.ctx().add_tag(id, "row1", 0, 1).unwrap_err(),
        h.engine.ctx().add_tag(id, "", 0, 1).unwrap_err(),
        h.engine.ctx().add_tag(id, "late", 3, 5).unwrap_err(),
        h.engine.ctx().set_tag_range(id, "row0", 2, 1).unwrap_err(),
        h.engine.ctx().rename_tag(id, "gone", "walk").unwrap_err(),
        h.engine.ctx().set_sheet_grid(id, Grid::new(0, 5)).unwrap_err(),
        h.engine.ctx().set_sheet_grid(id, Grid::new(30, 5)).unwrap_err(),
    ];
    for (e, says) in refusals.iter().zip(["already", "not a tag name", "0 to 4", "0 to 4", "no tag `gone`", "no cells", "does not fit"]) {
        assert!(e.contains(says), "{e:?} says {says:?}");
    }
    assert!(!sidecar_path(&png).exists(), "nothing written");
    assert_eq!(names(&h, id), ["row0", "row1"]);
    assert_eq!(h.engine.assets.take_errors().len(), refusals.len(), "each refusal is reported");
}

#[test]
fn a_grid_edit_cuts_the_png_again_and_keeps_the_tags_named_by_the_author() {
    let dir = copies("grid", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    // Cut wrong: one 24x15 frame, tag row0.
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(Grid::new(24, 15)));
    assert_eq!(h.engine.assets.sheet(id).frames.len(), 1);
    h.engine.ctx().set_sheet_grid(id, Grid::new(24, 15)).unwrap();
    assert!(!sidecar_path(&png).exists(), "the grid it has: nothing written");

    h.engine.ctx().add_tag(id, "all", 0, 0).unwrap();
    h.engine.ctx().set_sheet_grid(id, cut()).unwrap();
    let sheet = h.engine.assets.sheet(id);
    assert_eq!(sheet.frames.len(), 5, "five frames, the clear cell dropped");
    assert_eq!(sheet.size, (6, 5));
    let (tags, _) = read_back(&mut h, &png);
    assert_eq!(
        tags,
        [
            tag("row0", 0, 2, AnimDirection::Forward, 0),
            tag("row1", 3, 4, AnimDirection::Forward, 0),
            tag("all", 0, 0, AnimDirection::Forward, 0)
        ],
        "the grid's tags made again for the new cells, the author's kept"
    );

    // Fewer frames: a tag past them is cut to the last.
    h.engine.ctx().set_tag_range(id, "all", 0, 4).unwrap();
    h.engine.ctx().set_sheet_grid(id, Grid::new(6, 5).margin(2).spacing(10)).unwrap();
    let (tags, _) = read_back(&mut h, &png);
    assert_eq!(tags.last(), Some(&tag("all", 0, 1, AnimDirection::Forward, 0)), "{tags:?}");
}

#[test]
fn an_aseprite_exported_sidecar_refuses_every_edit_with_why_and_is_unchanged() {
    let dir = copies("exported", &["tests/assets/sheets/directions_array.png", "tests/assets/sheets/directions_array.json"]);
    let json = dir.join("directions_array.json");
    let before = std::fs::read(&json).unwrap();
    let (mut h, id) = game(&dir, "directions_array.png", LoadOpts::new(Pivot::Center));
    let mut ctx = h.engine.ctx();
    let refusals = [
        ctx.set_sheet_grid(id, Grid::new(16, 16)).unwrap_err(),
        ctx.add_tag(id, "new", 0, 1).unwrap_err(),
        ctx.rename_tag(id, "forward", "ahead").unwrap_err(),
        ctx.delete_tag(id, "forward").unwrap_err(),
        ctx.set_tag_range(id, "forward", 0, 1).unwrap_err(),
        ctx.set_tag_direction(id, "forward", AnimDirection::Reverse).unwrap_err(),
        ctx.set_tag_repeat(id, "forward", 3).unwrap_err(),
    ];
    for e in &refusals {
        assert!(e.contains("exported by http://www.aseprite.org/") && e.contains("next export would overwrite"), "{e}");
        assert!(e.contains("directions_array.json"), "names the file: {e}");
    }
    assert_eq!(std::fs::read(&json).unwrap(), before, "unchanged");
    assert_eq!(h.engine.assets.sheet(id).tags[0].name, "forward");
}

#[test]
fn an_aseprite_file_or_a_json_beside_the_png_that_is_not_its_sidecar_is_refused() {
    let dir = copies("not_sidecars", &["tests/assets/directions.aseprite", "tests/assets/grid.png"]);
    let (mut h, ase) = game(&dir, "directions.aseprite", LoadOpts::new(Pivot::Center));
    let e = h.engine.ctx().rename_tag(ase, "forward", "ahead").unwrap_err();
    assert!(e.contains("edited in Aseprite"), "{e}");

    // A Tiled map named like the PNG's sidecar: ignored on load, never overwritten.
    let tiled = r#"{ "type": "map", "layers": [] }"#;
    std::fs::write(dir.join("grid.json"), tiled).unwrap();
    let grid = h
        .engine
        .assets
        .load_sheet_with(&mut h.engine.renderer, "grid", dir.join("grid.png"), LoadOpts::new(Pivot::Center).grid(cut()))
        .unwrap();
    let e = h.engine.ctx().rename_tag(grid, "row0", "walk").unwrap_err();
    assert!(e.contains("not its sidecar"), "{e}");
    assert_eq!(std::fs::read_to_string(dir.join("grid.json")).unwrap(), tiled);
}

#[test]
fn a_change_saved_to_the_sidecar_between_two_edits_is_kept() {
    let dir = copies("kept", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    h.engine.ctx().rename_tag(id, "row0", "walk").unwrap();

    // Another tool saves a longer frame and a tag event, with its own layout.
    let json = sidecar_path(&png);
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    doc["frames"][1]["duration"] = 250.into();
    doc["meta"]["frameTags"][1]["data"] = "step".into();
    std::fs::write(&json, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    h.engine.ctx().set_tag_direction(id, "walk", AnimDirection::Reverse).unwrap();
    let (tags, durations) = read_back(&mut h, &png);
    assert_eq!(durations, [100, 250, 100, 100, 100]);
    assert_eq!(tags[0], tag("walk", 0, 2, AnimDirection::Reverse, 0));
    let again = h.engine.assets.find("read_back").unwrap();
    assert_eq!(h.engine.assets.sheet(again).tags[1].event.as_deref(), Some("step"));
}

#[cfg(feature = "sim-actors")]
#[test]
fn playing_animations_keep_their_tag_by_name_across_the_edits() {
    let dir = copies("playing", &["tests/assets/grid.png"]);
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let on = |h: &HeadlessGame<Empty>, actor: ActorId| {
        let anim = h.engine.actors.get(actor).unwrap().anim;
        h.engine.assets.sheet(id).tags.get(anim.tag as usize).map(|t| t.name.clone())
    };
    let actor = Actor {
        sheet: Some(id),
        gravity: 0.0,
        collides: false,
        anim: h.engine.assets.sheet(id).tag("row1"),
        ..Actor::at(Vec2::ZERO)
    };
    let actor = h.engine.actors.spawn(actor).unwrap();
    for _ in 0..5 {
        h.step();
    }

    h.engine.ctx().add_tag(id, "first", 0, 0).unwrap();
    h.engine.ctx().delete_tag(id, "row0").unwrap();
    assert_eq!(names(&h, id), ["row1", "first"]);
    assert_eq!(on(&h, actor).as_deref(), Some("row1"), "found again by name at once");
    h.engine.ctx().rename_tag(id, "row1", "bounce").unwrap();
    assert_eq!(on(&h, actor).as_deref(), Some("bounce"), "a renamed tag keeps what plays it");
    for _ in 0..10 {
        h.step();
        let frame = h.engine.actors.get(actor).unwrap().anim.frame;
        assert!([3, 4].contains(&frame), "still frames 3 and 4: {frame}");
    }
    assert_eq!(h.engine.assets.take_errors(), Vec::<String>::new(), "nothing went missing");
}

#[test]
fn a_rewritten_sidecar_keeps_trimmed_frames_slices_and_panels_as_they_were() {
    for name in ["slices_hash", "slices_trimmed"] {
        let dir = copies(&format!("rewritten_{name}"), &[&format!("tests/assets/sheets/{name}.png"), &format!("tests/assets/sheets/{name}.json")]);
        // As if the engine had written it.
        let json = dir.join(format!("{name}.json"));
        let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        doc["meta"]["app"] = "voidlith".into();
        std::fs::write(&json, serde_json::to_string(&doc).unwrap()).unwrap();
        let png = format!("{name}.png");
        let (mut h, id) = game(&dir, &png, LoadOpts::new(Pivot::Center));
        let was = h.engine.assets.sheet(id).clone();
        let layout = h.engine.assets.sheet_layout(id).cloned();

        h.engine.ctx().add_tag(id, "all", 0, 3).unwrap();

        let again = h.engine.assets.load_sheet(&mut h.engine.renderer, "again", dir.join(&png), Pivot::Center).unwrap();
        let now = h.engine.assets.sheet(again);
        assert_eq!(now.tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["all"], "{name}");
        assert_eq!(now.slices, was.slices, "{name}: slices in the same order, so the first hitbox is the same");
        assert_eq!(now.hitbox(1), was.hitbox(1), "{name}");
        assert_eq!(now.durations_ms, was.durations_ms, "{name}");
        assert_eq!(now.panel("box").map(|p| (p.columns, p.rows)), was.panel("box").map(|p| (p.columns, p.rows)), "{name}");
        assert_eq!(h.engine.assets.sheet_layout(again).cloned(), layout, "{name}: the same frames in the same places");
    }
}

// ---- Undo -------------------------------------------------

#[test]
fn three_sheet_edits_on_a_bare_grid_undone_leave_no_sidecar_and_the_grids_own_tags() {
    let dir = copies("undo_three", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let json = sidecar_path(&png);
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let mut ctx = h.engine.ctx();
    ctx.rename_tag(id, "row0", "walk").unwrap();
    let first = std::fs::read_to_string(&json).unwrap();
    ctx.add_tag(id, "bounce", 1, 3).unwrap();
    let second = std::fs::read_to_string(&json).unwrap();
    ctx.set_tag_direction(id, "bounce", AnimDirection::PingPong).unwrap();
    assert_eq!(names(&h, id), ["walk", "row1", "bounce"]);

    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read_to_string(&json).unwrap(), second, "the direction is taken back");
    assert_eq!(h.engine.assets.sheet(id).tags[2].direction, AnimDirection::Forward, "and loaded again at once");
    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(std::fs::read_to_string(&json).unwrap(), first, "the added tag is taken back");
    assert_eq!(names(&h, id), ["walk", "row1"]);
    h.engine.ctx().undo_edit().unwrap();
    assert!(!json.exists(), "the sidecar the first edit made is gone");
    assert_eq!(names(&h, id), ["row0", "row1"], "the grid's own tags again");
    assert_eq!(h.engine.assets.sheet_origin(id), Some(&SheetOrigin::Grid(cut())), "cut by its grid again");
    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("nothing to undo"), "{e}");
}

#[test]
fn an_undo_over_a_sidecar_changed_on_disk_drops_that_edit_and_the_next_undo_goes_on() {
    let dir = copies("undo_dropped", &["tests/assets/grid.png"]);
    std::fs::copy(dir.join("grid.png"), dir.join("other.png")).unwrap();
    let (mut h, a) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let b = h.engine.assets.load_sheet_with(&mut h.engine.renderer, "other", dir.join("other.png"), LoadOpts::new(Pivot::Center).grid(cut())).unwrap();
    let (json_a, json_b) = (dir.join("grid.json"), dir.join("other.json"));
    h.engine.ctx().rename_tag(a, "row0", "walk").unwrap();
    h.engine.ctx().rename_tag(b, "row0", "run").unwrap();
    // Saved again elsewhere, with another change.
    let saved = std::fs::read_to_string(&json_b).unwrap().replacen("\"run\"", "\"sprint\"", 1);
    std::fs::write(&json_b, &saved).unwrap();

    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("not undone") && e.contains("other.json") && e.contains("changed on disk since that edit") && e.contains("dropped from undo"), "{e}");
    assert_eq!(h.engine.ctx().assets.take_errors().last(), Some(&e), "reported");
    assert_eq!(std::fs::read_to_string(&json_b).unwrap(), saved, "the save is kept");
    assert_eq!(names(&h, b), ["run", "row1"], "nothing else changed");

    h.engine.ctx().undo_edit().unwrap();
    assert!(!json_a.exists(), "the next undo takes back the edit below it");
    assert_eq!(names(&h, a), ["row0", "row1"]);
    assert_eq!(std::fs::read_to_string(&json_b).unwrap(), saved);
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"));
}

#[cfg(feature = "sim-actors")]
#[test]
fn an_undone_rename_keeps_what_plays_the_tag_on_it() {
    let dir = copies("undo_playing", &["tests/assets/grid.png"]);
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let actor = Actor {
        sheet: Some(id),
        gravity: 0.0,
        collides: false,
        anim: h.engine.assets.sheet(id).tag("row1"),
        ..Actor::at(Vec2::ZERO)
    };
    let actor = h.engine.actors.spawn(actor).unwrap();
    h.step();
    h.engine.ctx().rename_tag(id, "row1", "bounce").unwrap();
    h.engine.ctx().set_tag_repeat(id, "bounce", 2).unwrap();
    h.engine.ctx().undo_edit().unwrap();
    h.engine.ctx().undo_edit().unwrap();
    assert_eq!(names(&h, id), ["row0", "row1"]);
    let anim = h.engine.actors.get(actor).unwrap().anim;
    assert_eq!(h.engine.assets.sheet(id).tags[anim.tag as usize].name, "row1", "back on the tag's old name");
    assert_eq!(h.engine.assets.take_errors(), Vec::<String>::new(), "nothing went missing");
}

// ---- Durations and the pivot ------------------------------

/// The frames an animation of `tag` shows, one a millisecond, for `ms` milliseconds.
fn timeline(sheet: &SpriteSheet, tag: &str, ms: usize) -> Vec<usize> {
    let mut anim = sheet.tag(tag);
    (0..ms)
        .map(|_| {
            let f = anim.frame as usize;
            anim.tick(sheet, 1.0);
            f
        })
        .collect()
}

#[test]
fn one_frames_duration_and_a_whole_tags_are_written_and_time_what_plays() {
    let dir = copies("durations", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    h.engine.ctx().set_frame_duration(id, 1, 300).unwrap();
    h.engine.ctx().set_tag_duration(id, "row1", 80).unwrap();

    let json: Value = serde_json::from_str(&std::fs::read_to_string(sidecar_path(&png)).unwrap()).unwrap();
    let written: Vec<u64> = json["frames"].as_array().unwrap().iter().map(|f| f["duration"].as_u64().unwrap()).collect();
    assert_eq!(written, [100, 300, 100, 80, 80], "in the sidecar");
    assert_eq!(read_back(&mut h, &png).1, [100, 300, 100, 80, 80], "read back by load_sheet");

    // What plays the sheet, loaded again at once: frame 1 holds 300 ms, row1's frames 80.
    let sheet = h.engine.assets.sheet(id);
    let row0 = timeline(sheet, "row0", 500);
    assert_eq!(row0.iter().filter(|&&f| f == 1).count(), 300, "frame 1 shows 300 ms");
    assert_eq!((row0[99], row0[100], row0[399], row0[400]), (0, 1, 1, 2));
    let row1 = timeline(sheet, "row1", 160);
    assert_eq!((row1[79], row1[80], row1[159]), (3, 4, 4), "80 ms each");

    // Refused with why, nothing written: no such frame, no such tag, no time.
    let text = std::fs::read_to_string(sidecar_path(&png)).unwrap();
    let mut ctx = h.engine.ctx();
    assert!(ctx.set_frame_duration(id, 5, 100).unwrap_err().contains("0 to 4"));
    assert!(ctx.set_tag_duration(id, "run", 100).unwrap_err().contains("no tag `run`"));
    assert!(ctx.set_frame_duration(id, 0, 0).unwrap_err().contains("1 ms"));
    assert_eq!(std::fs::read_to_string(sidecar_path(&png)).unwrap(), text);
}

#[test]
fn a_pivot_is_written_as_the_pivot_slice_and_every_frame_lands_on_it() {
    let dir = copies("pivot", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    h.engine.ctx().set_pivot(id, (2, 5)).unwrap();

    let json: Value = serde_json::from_str(&std::fs::read_to_string(sidecar_path(&png)).unwrap()).unwrap();
    let slices = json["meta"]["slices"].as_array().unwrap();
    assert_eq!(slices.len(), 1);
    assert_eq!(slices[0]["name"], "pivot");
    assert_eq!(
        slices[0]["keys"],
        serde_json::json!([{ "frame": 0, "bounds": { "x": 0, "y": 0, "w": 6, "h": 5 }, "pivot": { "x": 2, "y": 5 } }]),
        "one key, the whole frame, the point clicked"
    );
    // Every frame of the sheet, loaded again at once and read back, lands on (2, 5): the
    // slice's bounds, relative to the pivot, start 2 left of it and 5 above.
    let back = {
        let b = h.engine.assets.load_sheet(&mut h.engine.renderer, "back", &png, Pivot::TopLeft).unwrap();
        h.engine.assets.sheet(b).clone()
    };
    for sheet in [h.engine.assets.sheet(id), &back] {
        for f in 0..5 {
            assert_eq!(sheet.slice("pivot", f), Some(Rect { x: -2, y: -5, w: 6, h: 5 }), "frame {f}");
        }
    }

    // Another point replaces the key; a point off the frame is refused with why.
    h.engine.ctx().set_pivot(id, (3, 4)).unwrap();
    assert_eq!(h.engine.assets.sheet(id).slice("pivot", 4), Some(Rect { x: -3, y: -4, w: 6, h: 5 }));
    let text = std::fs::read_to_string(sidecar_path(&png)).unwrap();
    let why = h.engine.ctx().set_pivot(id, (7, 0)).unwrap_err();
    assert!(why.contains("not on the 6x5 frame"), "{why}");
    assert_eq!(std::fs::read_to_string(sidecar_path(&png)).unwrap(), text);
}

#[test]
fn a_trimmed_sidecars_pivot_is_on_the_untrimmed_frame_and_keeps_its_slices() {
    let dir = copies("pivot_trimmed", &["tests/assets/sheets/slices_trimmed.png", "tests/assets/sheets/slices_trimmed.json"]);
    let json = dir.join("slices_trimmed.json");
    let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    doc["meta"]["app"] = "voidlith".into();
    std::fs::write(&json, serde_json::to_string(&doc).unwrap()).unwrap();
    let (mut h, id) = game(&dir, "slices_trimmed.png", LoadOpts::new(Pivot::Center));
    let hitbox = h.engine.assets.sheet(id).hitbox(0);
    // The first hitbox in the sheet's order is at (16, 14), 6x3, on the untrimmed frame.
    assert_eq!(hitbox, Some(Rect { x: 0, y: 2, w: 6, h: 3 }), "the 32x24 frames' centre pivot, (16, 12)");

    h.engine.ctx().set_pivot(id, (16, 24)).unwrap();
    let sheet = h.engine.assets.sheet(id);
    assert_eq!(sheet.hitbox(0), Some(Rect { x: 0, y: -10, w: 6, h: 3 }), "(16, 24) of the untrimmed frame");
    assert_eq!(sheet.slices_named("hitbox").count(), 2, "the other slices kept");
    assert!(sheet.panel("box").is_some());
}

#[test]
fn a_grid_edit_keeps_what_was_set_on_a_row_tag_whose_row_is_still_there() {
    let dir = copies("grid_keeps_rows", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let json = sidecar_path(&png);
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    h.engine.ctx().set_tag_direction(id, "row0", AnimDirection::PingPong).unwrap();
    h.engine.ctx().set_tag_repeat(id, "row0", 2).unwrap();
    // The tag's data, saved in another tool.
    let text = std::fs::read_to_string(&json).unwrap().replacen("\"name\": \"row0\"", "\"name\": \"row0\", \"data\": \"step\"", 1);
    std::fs::write(&json, text).unwrap();

    // Wider spacing: two cells across, one row. row0 is still there, row1 is gone.
    h.engine.ctx().set_sheet_grid(id, Grid::new(6, 5).margin(2).spacing(10)).unwrap();
    let (tags, _) = read_back(&mut h, &png);
    assert_eq!(tags, [tag("row0", 0, 1, AnimDirection::PingPong, 2)], "row0 keeps its direction and repeat");
    assert_eq!(h.engine.assets.sheet(id).tags[0].event.as_deref(), Some("step"), "and its data");

    // Back to the first grid: row1 comes back new, forward and looping.
    h.engine.ctx().set_sheet_grid(id, cut()).unwrap();
    let (tags, _) = read_back(&mut h, &png);
    assert_eq!(tags, [tag("row0", 0, 2, AnimDirection::PingPong, 2), tag("row1", 3, 4, AnimDirection::Forward, 0)]);
}

#[test]
fn an_undo_of_a_sheet_no_longer_loaded_from_that_png_is_dropped_and_the_next_undo_goes_on() {
    let dir = copies("undo_unloaded", &["tests/assets/grid.png"]);
    std::fs::copy(dir.join("grid.png"), dir.join("other.png")).unwrap();
    let (mut h, a) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    let b = h.engine.assets.load_sheet_with(&mut h.engine.renderer, "other", dir.join("other.png"), LoadOpts::new(Pivot::Center).grid(cut())).unwrap();
    h.engine.ctx().rename_tag(a, "row0", "walk").unwrap();
    h.engine.ctx().rename_tag(b, "row0", "run").unwrap();
    h.engine.assets.unload_sheet(&mut h.engine.renderer, b);

    let e = h.engine.ctx().undo_edit().unwrap_err();
    assert!(e.contains("other.json") && e.contains("no longer loaded from that PNG") && e.contains("dropped from undo"), "{e}");
    assert_eq!(h.engine.ctx().assets.take_errors().last(), Some(&e), "reported");
    assert!(dir.join("other.json").exists(), "nothing undone");

    h.engine.ctx().undo_edit().unwrap();
    assert!(!dir.join("grid.json").exists(), "the next undo takes back the edit below it");
    assert_eq!(names(&h, a), ["row0", "row1"]);
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"));
}

#[test]
fn an_edit_whose_sidecar_would_not_load_is_refused_and_nothing_is_written() {
    let dir = copies("would_not_load", &["tests/assets/grid.png"]);
    let png = dir.join("grid.png");
    let (mut h, id) = game(&dir, "grid.png", LoadOpts::new(Pivot::Center).grid(cut()));
    // A normal map of the wrong size, saved after the sheet loaded: the sheet would not load
    // through any sidecar now.
    voidlith::headless::save_png(&dir.join("grid_n.png"), 2, 2, &[128; 16]).unwrap();

    let e = h.engine.ctx().rename_tag(id, "row0", "walk").unwrap_err();
    assert!(e.contains("not written") && e.contains("grid_n.png"), "{e}");
    assert!(!sidecar_path(&png).exists(), "nothing written");
    assert_eq!(names(&h, id), ["row0", "row1"], "the sheet is as it was");
    assert_eq!(h.engine.assets.take_errors().last(), Some(&e), "reported");
    assert!(h.engine.ctx().undo_edit().unwrap_err().contains("nothing to undo"), "nothing on the undo stack");
}
