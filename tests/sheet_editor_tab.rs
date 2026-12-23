//! The Sheet Editor's tab, read-only (SPEC.md section 18.8):
//! with the tuning panel's `sheets` tab open, the chosen sheet is drawn on the debug layer with
//! its frame grid over it and the chosen tag plays as a world sprite at the centre of the view.
//! A sidecar written by another app is shown read-only, with the reason. The tab takes every
//! press in the world, so none reaches the game or the recorded input. Every test works on
//! copies of the fixtures in a folder of its own; they need a GPU adapter (a software one is
//! fine).
//!
//! `tests/assets/grid.png` (made by `grid_sheet.py`) is 24x15: 6x5 cells, margin 2, spacing 1,
//! three columns and two rows. Cell k holds a (k+1)x2 block at (1, 1) in the cell in its own
//! colour; the last cell is empty, so the grid gives five frames, tags `row0` (0 to 2) and
//! `row1` (3 and 4).
#![cfg(all(feature = "debug-overlay", feature = "aseprite"))]

use voidlith::assets::{AnimDirection, Grid, LoadOpts, Rect};
use voidlith::engine::tuning::TuneTab;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use std::path::{Path, PathBuf};

/// The colours of the grid fixture's cells, as `grid_sheet.py` paints them.
const COLOURS: [[u8; 3]; 5] = [[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40], [200, 40, 200]];

/// A folder of the test's own holding copies of `files`.
fn copies(name: &str, files: &[&str]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sheet_editor_tab").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in files {
        std::fs::copy(f, dir.join(Path::new(f).file_name().unwrap())).unwrap();
    }
    dir
}

thread_local! {
    static DIR: std::cell::RefCell<PathBuf> = const { std::cell::RefCell::new(PathBuf::new()) };
}

/// A game that loads the sheets of `DIR`, with hot reload off, and counts the presses it sees.
#[derive(Clone)]
struct Sheets {
    presses: usize,
}

impl Sheets {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.gfx.settings = Settings::pixel_art();
        ctx.hot_reload.enabled = false;
        let dir = DIR.with_borrow(|d| d.clone());
        ctx.assets
            .load_sheet_with(ctx.gfx, "grid", dir.join("grid.png"), LoadOpts::new(Pivot::Center).grid(Grid::new(6, 5).margin(2).spacing(1)))
            .unwrap();
        if dir.join("walk_cycle_sheet.png").exists() {
            ctx.assets.load_sheet(ctx.gfx, "walk", dir.join("walk_cycle_sheet.png"), Pivot::Center).unwrap();
        }
        if dir.join("directions_array.png").exists() {
            ctx.assets.load_sheet(ctx.gfx, "directions", dir.join("directions_array.png"), Pivot::Center).unwrap();
        }
        Sheets { presses: 0 }
    }
}

impl Game for Sheets {
    fn update(&mut self, ctx: &mut Ctx) {
        self.presses += [MouseButton::Left, MouseButton::Right, MouseButton::Middle].iter().filter(|&&b| ctx.input.mouse_pressed(b)).count();
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::ZERO);
        frame.light(Light::point(Vec2::new(0.0, -8.0), 64.0).intensity(2.0));
    }
}

/// The sheets of `dir` with the panel open on the `sheets` tab, input recorded. The view is
/// 192 by 96 and the window four times that, so the panel (192 window pixels at the right)
/// leaves the window's middle free.
fn game(dir: &Path) -> HeadlessGame<Sheets> {
    DIR.set(dir.to_path_buf());
    let mut cfg = Config::new("sheet editor tab");
    cfg.gfx = GfxConfig {
        virtual_size: (192, 96),
        guard: 8,
        max_sprites: 256,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 4, Sheets::init).unwrap();
    h.engine.record_input(600);
    h.engine.set_tune_panel(true);
    h.engine.set_tune_tab(TuneTab::Sheets);
    h.step();
    h.step();
    h
}

fn pixel(h: &HeadlessGame<Sheets>, at: Vec2) -> [u8; 3] {
    let (w, _, px) = h.read_output();
    let i = ((at.y as u32 * w + at.x as u32) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

/// Which frame of the grid a colour is, by hue: the channels above half the brightest one
/// against those of each cell's colour. `None` for a dark pixel.
fn which(c: [u8; 3]) -> Option<usize> {
    let max = *c.iter().max().unwrap() as u32;
    if max < 20 {
        return None;
    }
    let shape = c.map(|v| v as u32 * 2 > max);
    COLOURS.iter().position(|k| k.map(|v| v > 128) == shape)
}

fn pictures() -> PathBuf {
    let dir = Path::new("target/shots/77d");
    std::fs::create_dir_all(dir).unwrap();
    dir.to_path_buf()
}

#[test]
fn the_tab_shows_a_grid_sheet_with_its_grid_and_plays_its_first_tag_in_the_world() {
    let dir = copies("grid", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    let grid = h.engine.assets.find("grid").unwrap();
    assert_eq!(h.engine.tune_sheet(), Some(grid), "the tab chose the only sheet");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row0"));
    assert_eq!(h.engine.tune_sheet_read_only(), None, "a bare grid can be edited");
    h.save_output(pictures().join("sheets_tab.png")).unwrap();

    // Each frame at its place in the image: cell k's block starts a pixel in from the cell.
    for (k, colour) in COLOURS.iter().enumerate() {
        let cell = h.engine.tune_sheet_cell(k).unwrap_or_else(|| panic!("frame {k} was drawn"));
        let per = cell.size.x / 6.0;
        assert_eq!(cell.size.y / 5.0, per, "a whole scale on both sides");
        assert_eq!(pixel(&h, cell.min + Vec2::splat(per * 1.5)), *colour, "frame {k}'s first pixel");
        assert_ne!(pixel(&h, cell.min + Vec2::splat(per * 0.5)), *colour, "the cell's corner is clear");
        // The grid: a line just outside the cell's top-left corner.
        assert_eq!(pixel(&h, cell.min - Vec2::splat(0.5)), voidlith::engine::tuning::SHEET_GRID, "frame {k}'s grid line");
    }
    assert!(h.engine.tune_sheet_cell(5).is_none(), "five frames: the clear cell is none");

    // The tag plays at the centre of the view (the window's middle, 4 window pixels a pixel
    // of the view): row0 is frames 0, 1, 2, 100 ms each, in their colours. The pivot is the
    // cell's centre (3, 2) and each block starts at (1, 1), so 2 pixels left and 1 up.
    let centre = Vec2::new(384.0, 192.0) + Vec2::new(-2.0, -1.0) * 4.0 + Vec2::splat(2.0);
    let mut seen = Vec::new();
    for _ in 0..40 {
        h.step();
        let shown = h.engine.tune_sheet_playing().unwrap();
        if seen.last() != Some(&shown) {
            seen.push(shown);
        }
        // The sprite is lit, so not the fixture's colour exactly: its hue.
        let c = pixel(&h, centre);
        assert_eq!(which(c), Some(shown), "frame {shown} plays at the centre: {c:?}");
    }
    h.save_output(pictures().join("sheets_tab_playing.png")).unwrap();
    assert!(seen.len() >= 6, "about seven frames shown in 40 ticks: {seen:?}");
    assert!(seen.windows(2).all(|w| w[1] == (w[0] + 1) % 3), "row0 loops over frames 0, 1 and 2: {seen:?}");
}

fn mouse(h: &mut HeadlessGame<Sheets>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

fn click(h: &mut HeadlessGame<Sheets>, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

/// Clicks the right half of a choice row of the panel, which steps it to the next name.
fn next(h: &mut HeadlessGame<Sheets>, key: &str) {
    let r = h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the {key} row is drawn"));
    click(h, r.min + r.size * Vec2::new(0.75, 0.5));
}

fn recorded_press(h: &HeadlessGame<Sheets>) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().mouse_down(MouseButton::Left))
}

/// The frames shown, each once while it shows, in `ticks` ticks.
fn played(h: &mut HeadlessGame<Sheets>, ticks: usize) -> Vec<usize> {
    let mut seen: Vec<usize> = Vec::new();
    for _ in 0..ticks {
        h.step();
        let shown = h.engine.tune_sheet_playing().unwrap();
        if seen.last() != Some(&shown) {
            seen.push(shown);
        }
    }
    seen
}

#[test]
fn choosing_another_tag_or_sheet_changes_what_plays_and_no_press_reaches_the_game() {
    let dir = copies(
        "choose",
        &["tests/assets/grid.png", "tests/assets/sheets/walk_cycle_sheet.png", "tests/assets/sheets/walk_cycle_sheet.json"],
    );
    let mut h = game(&dir);
    assert_eq!(h.engine.tune_sheet(), h.engine.assets.find("grid"));

    next(&mut h, "tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row1"));
    let seen = played(&mut h, 30);
    assert!(seen.len() >= 4 && seen.iter().all(|f| [3, 4].contains(f)), "row1 plays frames 3 and 4 only: {seen:?}");
    let shown = h.engine.tune_sheet_playing().unwrap();
    let c = pixel(&h, Vec2::new(384.0, 192.0) + Vec2::new(-2.0, -1.0) * 4.0 + Vec2::splat(2.0));
    assert_eq!(which(c), Some(shown), "frame {shown} of row1 at the centre: {c:?}");
    h.save_output(pictures().join("sheets_tab_row1.png")).unwrap();

    // The cursor over frame 4's cell, then a click on it: the tab's, not the game's.
    let cell = h.engine.tune_sheet_cell(4).unwrap();
    mouse(&mut h, cell.centre(), false);
    assert_eq!(h.engine.tune_sheet_frame(), Some(4), "the frame under the cursor");
    click(&mut h, cell.centre());
    assert_eq!(h.engine.tune_sheet_frame(), Some(4));
    mouse(&mut h, Vec2::new(300.0, 300.0), false);
    assert_eq!(h.engine.tune_sheet_frame(), None, "no frame under the cursor");

    next(&mut h, "sheet");
    assert_eq!(h.engine.tune_sheet(), h.engine.assets.find("walk"), "the next sheet loaded");
    assert_eq!(h.engine.tune_sheet_tag(), Some("walk"), "its first tag");
    assert_eq!(h.engine.tune_sheet_read_only().as_deref().map(|r| r.contains("Pixl")), Some(true), "pixl's sidecar is read-only");
    let seen = played(&mut h, 30);
    assert!(seen.len() >= 3 && seen.iter().all(|f| [0, 1].contains(f)), "walk plays frames 0 and 1: {seen:?}");
    h.save_output(pictures().join("sheets_tab_walk.png")).unwrap();

    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.game.presses, 0, "the game saw no press");
    assert!(!recorded_press(&h), "the recorded input holds no press");
}

#[test]
fn an_aseprite_exported_sidecar_shows_read_only_with_its_reason() {
    let dir = copies(
        "read_only",
        &["tests/assets/grid.png", "tests/assets/sheets/directions_array.png", "tests/assets/sheets/directions_array.json"],
    );
    let mut h = game(&dir);
    next(&mut h, "sheet");
    assert_eq!(h.engine.tune_sheet(), h.engine.assets.find("directions"));
    let why = h.engine.tune_sheet_read_only().expect("an Aseprite export is read-only");
    assert!(why.contains("exported by http://www.aseprite.org/"), "it names the app: {why}");
    assert!(why.contains("next export would overwrite"), "and says why: {why}");
    assert_eq!(h.engine.tune_sheet_tag(), Some("forward"), "it still plays");
    h.save_output(pictures().join("sheets_tab_read_only.png")).unwrap();

    next(&mut h, "sheet");
    assert_eq!(h.engine.tune_sheet(), h.engine.assets.find("grid"));
    assert_eq!(h.engine.tune_sheet_read_only(), None);
}

// ---- Edits ------------------------------------------------

fn key(h: &mut HeadlessGame<Sheets>, key: Key, down: bool) {
    h.engine.input.set_key(key, down);
    h.step();
}

fn recorded_key(h: &HeadlessGame<Sheets>, key: Key) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().key_down(key))
}

/// Clicks the middle of the panel's row `row`.
fn press_row(h: &mut HeadlessGame<Sheets>, row: &str) {
    let r = h.engine.tune_widget_rect(row).unwrap_or_else(|| panic!("the {row} row is drawn"));
    click(h, r.centre());
}

/// Names the chosen tag `name` in the tab: a click on its name, the name typed, Enter.
fn rename(h: &mut HeadlessGame<Sheets>, name: &str) {
    press_row(h, "tag name");
    h.engine.input.type_text(name);
    h.step();
    key(h, Key::Enter, true);
    key(h, Key::Enter, false);
}

/// Sets the chosen tag's frames by clicking its first frame, then its last.
fn click_range(h: &mut HeadlessGame<Sheets>, from: usize, to: usize) {
    for frame in [from, to] {
        let cell = h.engine.tune_sheet_cell(frame).unwrap();
        click(h, cell.centre());
    }
}

#[test]
fn a_bare_grid_gets_a_sidecar_with_two_named_tags_set_in_the_tab() {
    let dir = copies("edit_tags", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    let json = dir.join("grid.json");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row0"));

    rename(&mut h, "walk");
    assert!(json.exists(), "the first edit wrote a sidecar");
    assert_eq!(h.engine.tune_sheet_tag(), Some("walk"), "the tab stays on the renamed tag");
    assert_eq!(h.engine.tune_sheet_message(), "");
    click_range(&mut h, 0, 1);

    next(&mut h, "tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row1"));
    rename(&mut h, "bounce");
    click_range(&mut h, 4, 2);
    next(&mut h, "direction");
    next(&mut h, "direction");
    // And a pivot: a click on pixel (3, 4) of frame 0.
    next(&mut h, "click sets");
    next(&mut h, "click sets");
    let cell = h.engine.tune_sheet_cell(0).unwrap();
    click(&mut h, cell.min + Vec2::new(3.5, 4.5) * (cell.size.x / 6.0));
    h.save_output(pictures().join("sheets_tab_edited.png")).unwrap();

    let back = h.engine.assets.load_sheet(&mut h.engine.renderer, "back", dir.join("grid.png"), Pivot::Center).unwrap();
    let tags: Vec<_> = h.engine.assets.sheet(back).tags.iter().map(|t| (t.name.as_str(), t.from, t.to, t.direction)).collect();
    assert_eq!(tags, [("walk", 0, 1, AnimDirection::Forward), ("bounce", 2, 4, AnimDirection::PingPong)]);
    let pivot = h.engine.assets.sheet(back).slice("pivot", 3);
    assert_eq!(pivot, Some(voidlith::assets::Rect { x: -3, y: -4, w: 6, h: 5 }), "every frame lands on (3, 4)");
    let seen = played(&mut h, 60);
    assert!(seen.windows(3).any(|w| w == [3, 4, 3]) && seen.windows(3).any(|w| w == [3, 2, 3]), "bounce plays there and back: {seen:?}");

    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.game.presses, 0, "the game saw no press");
    assert!(!recorded_press(&h), "the recorded input holds no press");
    assert!(!recorded_key(&h, Key::Enter), "nor the Enter that ended a name");
}

#[test]
fn the_tab_adds_deletes_and_repeats_tags_and_cuts_the_grid_on_release() {
    let dir = copies("edit_grid", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    press_row(&mut h, "add tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("tag1"), "the new tag is chosen");
    let id = h.engine.tune_sheet().unwrap();
    assert_eq!(h.engine.assets.sheet(id).tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["row0", "row1", "tag1"]);
    press_row(&mut h, "delete tag");
    assert_eq!(h.engine.assets.sheet(id).tags.len(), 2);

    // A typed repeat count, written once on Enter.
    press_row(&mut h, "repeat");
    h.engine.input.type_text("3");
    h.step();
    key(&mut h, Key::Enter, true);
    key(&mut h, Key::Enter, false);
    assert_eq!(h.engine.assets.sheet(id).tags[0].repeat, 3);

    // A dragged margin: nothing written until the button is let go.
    let json = dir.join("grid.json");
    let written = std::fs::read_to_string(&json).unwrap();
    let bar = h.engine.tune_widget_rect("margin").unwrap();
    let from = bar.min + Vec2::new(bar.size.x * 2.0 / 16.0 + 1.0, bar.size.y * 0.5);
    mouse(&mut h, from, true);
    for k in 1..=4 {
        mouse(&mut h, from - Vec2::new(k as f32 * bar.size.x / 16.0, 0.0), true);
        assert_eq!(std::fs::read_to_string(&json).unwrap(), written, "not written while held");
    }
    mouse(&mut h, from - Vec2::new(4.0 * bar.size.x / 16.0, 0.0), false);
    assert_eq!(h.engine.tune_sheet_message(), "");
    let sheet = h.engine.assets.sheet(id);
    assert_eq!(h.engine.assets.sheet_layout(id).unwrap().cells[0], voidlith::assets::Rect { x: 0, y: 0, w: 6, h: 5 }, "margin 0");
    assert!(sheet.frames.len() >= 5, "cut again: {}", sheet.frames.len());

    // A refusal shows in the message row and changes nothing.
    let now = std::fs::read_to_string(&json).unwrap();
    rename(&mut h, "row1");
    assert!(h.engine.tune_sheet_message().contains("already"), "{}", h.engine.tune_sheet_message());
    assert_eq!(std::fs::read_to_string(&json).unwrap(), now);
}

// ---- Undo -------------------------------------------------

fn ctrl_z(h: &mut HeadlessGame<Sheets>) {
    key(h, Key::Z, true);
    key(h, Key::Z, false);
}

#[test]
fn ctrl_z_in_the_tab_undoes_its_edits_and_neither_key_reaches_the_game_or_the_recording() {
    let dir = copies("undo", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    let json = dir.join("grid.json");
    let id = h.engine.tune_sheet().unwrap();
    rename(&mut h, "walk");
    let renamed = std::fs::read_to_string(&json).unwrap();
    press_row(&mut h, "add tag");
    assert_eq!(h.engine.assets.sheet(id).tags.len(), 3);

    h.engine.input.set_key(Key::Ctrl, true);
    ctrl_z(&mut h);
    assert_eq!(std::fs::read_to_string(&json).unwrap(), renamed, "the added tag is taken back");
    assert_eq!(h.engine.assets.sheet(id).tags.len(), 2);
    ctrl_z(&mut h);
    assert!(!json.exists(), "the rename, which made the sidecar, too");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row0"));
    assert_eq!(h.engine.tune_sheet_message(), "");
    ctrl_z(&mut h);
    assert!(h.engine.tune_sheet_message().contains("nothing to undo"), "{}", h.engine.tune_sheet_message());
    key(&mut h, Key::Ctrl, false);

    // Z alone undoes nothing.
    rename(&mut h, "walk");
    ctrl_z(&mut h);
    assert!(json.exists(), "Z without Ctrl is no undo");
    assert!(!recorded_key(&h, Key::Ctrl) && !recorded_key(&h, Key::Z), "the recorded input holds neither key");
}

// ---- Durations and the pivot ------------------------------

/// The sidecar beside `png`, parsed.
fn sidecar(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("grid.json")).unwrap()).unwrap()
}

#[test]
fn a_click_on_a_frame_sets_the_pivot_and_the_tag_is_drawn_from_that_point() {
    let dir = copies("pivot", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    next(&mut h, "click sets");
    next(&mut h, "click sets");
    assert!(!dir.join("grid.json").exists(), "choosing what a click sets writes nothing");

    // Frame 2's block starts at (1, 1) of its cell: a click on that pixel.
    let cell = h.engine.tune_sheet_cell(2).unwrap();
    let per = cell.size.x / 6.0;
    click(&mut h, cell.min + Vec2::splat(per * 1.5));
    assert_eq!(h.engine.tune_sheet_message(), "");
    let pivot = &sidecar(&dir)["meta"]["slices"][0];
    assert_eq!(pivot["name"], "pivot");
    assert_eq!(pivot["keys"][0]["pivot"], serde_json::json!({ "x": 1, "y": 1 }), "the pixel clicked");
    let id = h.engine.tune_sheet().unwrap();
    let row0 = &h.engine.assets.sheet(id).tags[0];
    assert_eq!((row0.from, row0.to), (0, 2), "a pivot click sets no range");

    // Every frame's block now starts at the centre of the view, where the tag plays: the view
    // pixel right and down of the centre is the frame's, the one left and up of it is not.
    for _ in 0..40 {
        h.step();
        let shown = h.engine.tune_sheet_playing().unwrap();
        let c = pixel(&h, Vec2::new(384.0, 192.0) + Vec2::splat(2.0));
        assert_eq!(which(c), Some(shown), "frame {shown} drawn from its pivot: {c:?}");
        assert_eq!(which(pixel(&h, Vec2::new(384.0, 192.0) - Vec2::splat(2.0))), None, "nothing above and left of it");
    }
    h.save_output(pictures().join("sheets_tab_pivot.png")).unwrap();
}

fn durations(dir: &Path) -> Vec<u64> {
    sidecar(dir)["frames"].as_array().unwrap().iter().map(|f| f["duration"].as_u64().unwrap()).collect()
}

#[test]
fn the_tab_times_a_clicked_frame_and_a_whole_tag_writing_a_drag_once_on_release() {
    let dir = copies("timing", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    // A click chooses the frame `frame ms` times; a typed 300 is written on Enter.
    next(&mut h, "click sets");
    let cell = h.engine.tune_sheet_cell(1).unwrap();
    click(&mut h, cell.centre());
    assert!(!dir.join("grid.json").exists(), "choosing a frame writes nothing");
    press_row(&mut h, "frame ms");
    h.engine.input.type_text("300");
    h.step();
    key(&mut h, Key::Enter, true);
    key(&mut h, Key::Enter, false);
    assert_eq!(h.engine.tune_sheet_message(), "");
    assert_eq!(durations(&dir), [100, 300, 100, 100, 100]);
    let id = h.engine.tune_sheet().unwrap();
    assert_eq!(h.engine.assets.sheet(id).durations_ms, [100, 300, 100, 100, 100], "loaded again at once");

    // row1's frames by the `tag ms` slider: nothing written while it is held, once on release.
    next(&mut h, "tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row1"));
    let json = dir.join("grid.json");
    let written = std::fs::read_to_string(&json).unwrap();
    let bar = h.engine.tune_widget_rect("tag ms").unwrap();
    let from = bar.min + Vec2::new(bar.size.x * 99.0 / 999.0 + 1.0, bar.size.y * 0.5);
    mouse(&mut h, from, true);
    for k in 1..=4 {
        mouse(&mut h, from + Vec2::new(k as f32 * bar.size.x / 20.0, 0.0), true);
        assert_eq!(std::fs::read_to_string(&json).unwrap(), written, "not written while held");
    }
    mouse(&mut h, from + Vec2::new(4.0 * bar.size.x / 20.0, 0.0), false);
    let after = durations(&dir);
    assert_eq!(after[..3], [100, 300, 100], "only row1's frames");
    assert!(after[3] > 200 && after[3] == after[4], "row1's two frames dragged to one longer time: {after:?}");
    let stamp = std::fs::metadata(&json).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(std::fs::metadata(&json).unwrap().modified().unwrap(), stamp, "written once");

    // The tab's animation is timed by it: row1 now holds each frame about `after[3]` ms.
    let seen = played(&mut h, 60);
    assert!(seen.len() <= 2 + 60 * 17 / after[3] as usize, "slower than 100 ms a frame: {seen:?}");
}

#[test]
fn ctrl_z_undoes_a_pivot_and_a_duration_set_in_the_tab() {
    let dir = copies("undo_timing", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    let json = dir.join("grid.json");
    let id = h.engine.tune_sheet().unwrap();
    rename(&mut h, "walk");
    let renamed = std::fs::read_to_string(&json).unwrap();

    // A pivot at pixel (1, 1) of frame 0, then frame 0 timed at 250 ms.
    next(&mut h, "click sets");
    next(&mut h, "click sets");
    let cell = h.engine.tune_sheet_cell(0).unwrap();
    click(&mut h, cell.min + Vec2::splat(cell.size.x / 6.0 * 1.5));
    let pivoted = std::fs::read_to_string(&json).unwrap();
    assert_ne!(pivoted, renamed);
    press_row(&mut h, "frame ms");
    h.engine.input.type_text("250");
    h.step();
    key(&mut h, Key::Enter, true);
    key(&mut h, Key::Enter, false);
    assert_eq!(h.engine.assets.sheet(id).durations_ms[0], 250);
    assert_eq!(h.engine.assets.sheet(id).slice("pivot", 0), Some(Rect { x: -1, y: -1, w: 6, h: 5 }));

    h.engine.input.set_key(Key::Ctrl, true);
    ctrl_z(&mut h);
    assert_eq!(std::fs::read_to_string(&json).unwrap(), pivoted, "the duration is taken back");
    assert_eq!(h.engine.assets.sheet(id).durations_ms[0], 100, "and loaded again at once");
    ctrl_z(&mut h);
    assert_eq!(std::fs::read_to_string(&json).unwrap(), renamed, "the pivot too");
    assert_eq!(h.engine.assets.sheet(id).slice("pivot", 0), None, "no pivot slice");
    key(&mut h, Key::Ctrl, false);
    assert_eq!(h.engine.tune_sheet_message(), "");
}

#[test]
fn a_grid_edit_that_adds_or_removes_row_tags_keeps_the_tabs_tag_and_its_next_edit_on_it() {
    let dir = copies("tag_by_name", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    let id = h.engine.tune_sheet().unwrap();
    press_row(&mut h, "add tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("tag1"), "row0, row1, tag1");
    let tags = |h: &HeadlessGame<Sheets>| h.engine.assets.sheet(id).tags.iter().map(|t| (t.name.clone(), t.direction)).collect::<Vec<_>>();

    // Wider spacing leaves one row: row1 goes, and tag1 moves up a place.
    h.engine.ctx().set_sheet_grid(id, Grid::new(6, 5).margin(2).spacing(10)).unwrap();
    h.step();
    assert_eq!(tags(&h).len(), 2);
    assert_eq!(h.engine.tune_sheet_tag(), Some("tag1"), "still on tag1 with row1 gone");
    // The first grid again: row1 comes back before tag1.
    h.engine.ctx().set_sheet_grid(id, Grid::new(6, 5).margin(2).spacing(1)).unwrap();
    h.step();
    assert_eq!(h.engine.tune_sheet_tag(), Some("tag1"), "still on tag1 with row1 back");

    // The next edit goes to tag1, not to the tag now where tag1 was.
    next(&mut h, "direction");
    let f = AnimDirection::Forward;
    assert_eq!(tags(&h), [("row0".to_string(), f), ("row1".to_string(), f), ("tag1".to_string(), AnimDirection::Reverse)]);
}

#[test]
fn a_typed_duration_longer_than_the_slider_is_written_as_typed() {
    let dir = copies("long_timing", &["tests/assets/grid.png"]);
    let mut h = game(&dir);
    // The sliders reach 1000 ms; a longer time is typed, for one frame and for a whole tag.
    next(&mut h, "click sets");
    let cell = h.engine.tune_sheet_cell(1).unwrap();
    click(&mut h, cell.centre());
    press_row(&mut h, "frame ms");
    h.engine.input.type_text("2500");
    h.step();
    key(&mut h, Key::Enter, true);
    key(&mut h, Key::Enter, false);
    assert_eq!(h.engine.tune_sheet_message(), "");
    assert_eq!(durations(&dir), [100, 2500, 100, 100, 100], "a frame's typed 2500 is not cut to the slider's 1000");

    next(&mut h, "tag");
    assert_eq!(h.engine.tune_sheet_tag(), Some("row1"));
    press_row(&mut h, "tag ms");
    h.engine.input.type_text("4000");
    h.step();
    key(&mut h, Key::Enter, true);
    key(&mut h, Key::Enter, false);
    assert_eq!(h.engine.tune_sheet_message(), "");
    let d = durations(&dir);
    assert!(d[3..].iter().all(|&ms| ms == 4000), "row1's frames take the typed 4000: {d:?}");
}
