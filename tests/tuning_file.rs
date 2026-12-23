//! The tuning file (SPEC 17, 18.4): loaded by `ctx.load_tuning`, applied again when
//! it changes on disk, and written back by the panel's Save row.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::tuning::TuneValue;
#[cfg(feature = "debug-overlay")]
use voidlith::engine::tuning::WidgetRect;
use voidlith::gfx::Gi;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[derive(Clone)]
struct Lamp;

impl Lamp {
    fn init(ctx: &mut Ctx) -> Self {
        if let Some(path) = FILE.with(|f| f.borrow().clone()) {
            ctx.load_tuning(path);
        }
        Lamp
    }
}

impl Game for Lamp {
    fn update(&mut self, ctx: &mut Ctx) {
        ctx.tune("lamp.radius", 48.0, 0.0..=128.0);
        ctx.tune_bool("lamp.on", false);
        ctx.tune_color("lamp.color", Color::hex(0xffd28a));
    }
    fn draw(&self, _: &mut Frame) {}
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("voidlith-tuning-file-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("game.json")
}

fn game(file: Option<&Path>) -> HeadlessGame<Lamp> {
    FILE.with(|f| *f.borrow_mut() = file.map(Path::to_path_buf));
    let mut cfg = Config::new("tuning file");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Lamp::init).unwrap();
    h.step();
    h
}

fn number(h: &HeadlessGame<Lamp>, name: &str) -> f32 {
    match h.engine.tuning.get(name) {
        Some(TuneValue::Number(v)) => v,
        other => panic!("{name} is {other:?}"),
    }
}

fn steps(h: &mut HeadlessGame<Lamp>, n: usize) {
    for _ in 0..n {
        h.step();
    }
}

#[test]
fn a_file_is_applied_by_name_and_kind_and_a_tune_value_waits_for_its_call() {
    let path = scratch("load");
    std::fs::write(
        &path,
        r##"{"settings": {"bloom": 0.6, "ambient": "#40404c", "gi": "radiance_cascades", "gi.cascades": 5, "fluid": true, "dither_bias": 0.125},
            "tune": {"lamp.radius": 40, "lamp.on": true, "lamp.color": "#102030", "later.one": 2.5}}"##,
    )
    .unwrap();
    let mut h = game(Some(&path));
    let s = &h.engine.renderer.settings;
    assert_eq!((s.bloom, s.dither_bias, s.ambient.to_rgb8()), (0.6, 0.125, [0x40, 0x40, 0x4c]));
    assert!(matches!(s.gi, Gi::RadianceCascades { cascades: 5, .. }) && s.fluid.is_some());
    assert_eq!(number(&h, "lamp.radius"), 40.0, "kept by the first call that asks for it");
    assert_eq!(h.engine.tuning.get("lamp.on"), Some(TuneValue::Switch(true)));
    assert_eq!(h.engine.tuning.get("lamp.color"), Some(TuneValue::Color(Color::rgb8(0x10, 0x20, 0x30))));
    assert_eq!(h.engine.ctx().tune("later.one", 1.0, 0.0..=5.0), 2.5, "a name the game registers later is kept too");
    assert!(h.engine.tuning.errors().is_empty(), "{:?}", h.engine.tuning.errors());
}

#[test]
fn a_name_nothing_claims_and_a_value_of_the_wrong_kind_are_skipped_with_a_message() {
    let path = scratch("bad");
    std::fs::write(
        &path,
        r#"{"settings": {"bloom": "high", "nonsense": 3, "dither": 0.25}, "tune": {"lamp.radius": "wide", "lamp.on": true}}"#,
    )
    .unwrap();
    let mut h = game(Some(&path));
    assert_eq!(h.engine.renderer.settings.bloom, 0.0, "the wrong kind left the code's value");
    assert_eq!(h.engine.renderer.settings.dither, 0.25, "the rest applied");
    assert_eq!(h.engine.tuning.get("lamp.on"), Some(TuneValue::Switch(true)));
    let errors = h.engine.tuning.errors().to_vec();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(errors.iter().any(|m| m.contains("bloom should be a number, not text")), "{errors:?}");
    assert!(errors.iter().any(|m| m.contains("no setting is named nonsense")), "{errors:?}");
    assert!(errors.iter().any(|m| m.contains("lamp.radius should be")), "{errors:?}");
    assert_eq!(number(&h, "lamp.radius"), 48.0, "the game's default, since the file's value was skipped");
    steps(&mut h, 40);
    assert_eq!(h.engine.tuning.errors().len(), 3, "nothing is reported again: {:?}", h.engine.tuning.errors());
}

#[test]
fn an_edit_on_disk_applies_while_paused_and_keeps_a_value_tuned_since() {
    let path = scratch("reload");
    std::fs::write(&path, r#"{"settings": {"bloom": 0.5, "dither": 0.5}, "tune": {"lamp.radius": 40}}"#).unwrap();
    let mut h = game(Some(&path));
    // On by default only in debug builds (SPEC 17.6); the test runs in release as well.
    h.engine.hot_reload.enabled = true;
    h.engine.enable_time_controls(60);
    h.engine.pause();
    steps(&mut h, 2);
    let tick = h.engine.time.tick;
    h.engine.renderer.settings.dither = 0.9;
    h.engine.tuning.set("lamp.radius", TuneValue::Number(70.0)).unwrap();
    std::fs::write(&path, r#"{"settings": {"bloom": 0.75, "dither": 0.5}, "tune": {"lamp.radius": 40, "lamp.on": true}}"#).unwrap();
    steps(&mut h, 31);
    assert_eq!(h.engine.time.tick, tick, "still paused");
    assert_eq!(h.engine.renderer.settings.bloom, 0.75, "the edit applied");
    assert_eq!(h.engine.renderer.settings.dither, 0.9, "dither was not in the edit, so it keeps the value tuned since");
    assert_eq!(number(&h, "lamp.radius"), 70.0, "so does a tuned value");
    assert_eq!(h.engine.tuning.get("lamp.on"), Some(TuneValue::Switch(true)), "and a name the edit added is applied");
    std::fs::write(&path, r#"{"settings": {"bloom": 0.75, "dither": 0.5}, "tune": {"lamp.radius": "wide", "lamp.on": true}}"#).unwrap();
    steps(&mut h, 31);
    assert_eq!(number(&h, "lamp.radius"), 70.0, "a wrong kind in an edit is skipped");
    assert!(h.engine.tuning.errors().iter().any(|m| m.contains("lamp.radius should be a number")), "{:?}", h.engine.tuning.errors());
    h.engine.hot_reload.enabled = false;
    std::fs::write(&path, r#"{"settings": {"bloom": 1.0}}"#).unwrap();
    steps(&mut h, 40);
    assert_eq!(h.engine.renderer.settings.bloom, 0.75, "with hot reload off the file is left alone");
}

#[cfg(feature = "debug-overlay")]
mod panel {
    use super::*;

    fn rect(h: &HeadlessGame<Lamp>, key: &str) -> WidgetRect {
        h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the panel drew no {key}"))
    }

    fn mouse(h: &mut HeadlessGame<Lamp>, at: Vec2, down: bool) {
        h.engine.input.mouse_window = at;
        h.engine.input.set_mouse_button(MouseButton::Left, down);
        h.step();
    }

    fn click(h: &mut HeadlessGame<Lamp>, key: &str) {
        let at = rect(h, key).centre();
        mouse(h, at, true);
        mouse(h, at, false);
    }

    fn type_value(h: &mut HeadlessGame<Lamp>, key: &str, text: &str) {
        click(h, key);
        h.engine.input.type_text(text);
        h.step();
        h.engine.input.set_key(Key::Enter, true);
        h.step();
        h.engine.input.set_key(Key::Enter, false);
        h.step();
    }

    fn open(path: Option<&Path>) -> HeadlessGame<Lamp> {
        let mut h = game(path);
        h.engine.set_tune_panel(true);
        h.step();
        h
    }

    #[test]
    fn values_changed_in_the_panel_are_saved_and_read_back_exactly_with_the_rest_of_the_file_kept() {
        let path = scratch("save");
        std::fs::write(
            &path,
            r#"{"zzz": 1, "settings": {"other_build": true, "dither_hold": 0.1}, "tune": {"zzz.tune": 3, "lamp.radius": 40}, "note": "keep"}"#,
        )
        .unwrap();
        let mut h = open(Some(&path));
        assert_eq!(h.engine.renderer.settings.dither_hold, 0.1);
        for group in ["glow and trails", "dither", "lamp."] {
            click(&mut h, group);
        }
        type_value(&mut h, "bloom", "1.25");
        type_value(&mut h, "dither_hold", "0");
        type_value(&mut h, "lamp.radius", "64");
        click(&mut h, "lamp.on");
        assert_eq!((h.engine.renderer.settings.bloom, h.engine.renderer.settings.dither_hold, number(&h, "lamp.radius")), (1.25, 0.0, 64.0));
        click(&mut h, "save");
        let expected = r#"{
  "zzz": 1,
  "settings": {
    "other_build": true,
    "bloom": 1.25
  },
  "tune": {
    "zzz.tune": 3,
    "lamp.radius": 64.0,
    "lamp.on": true
  },
  "note": "keep"
}
"#;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        assert!(!path.with_extension("json.tmp").exists(), "the temporary file was renamed away");
        steps(&mut h, 31);
        let errors = h.engine.tuning.errors().len();
        steps(&mut h, 40);
        assert_eq!(h.engine.tuning.errors().len(), errors, "the save did not come back as a reload");
        assert_eq!(h.engine.renderer.settings.bloom, 1.25);

        let again = game(Some(&path));
        assert_eq!((again.engine.renderer.settings.bloom, again.engine.renderer.settings.dither_hold), (1.25, 0.0));
        assert_eq!((number(&again, "lamp.radius"), again.engine.tuning.get("lamp.on")), (64.0, Some(TuneValue::Switch(true))));
    }

    #[test]
    fn a_value_back_at_the_code_default_leaves_the_file_and_a_missing_file_is_made() {
        let path = scratch("fresh").with_file_name("tuning").join("game.json");
        let mut h = open(Some(&path));
        click(&mut h, "lamp.");
        type_value(&mut h, "lamp.radius", "64");
        click(&mut h, "save");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\n  \"tune\": {\n    \"lamp.radius\": 64.0\n  }\n}\n");
        type_value(&mut h, "lamp.radius", "48");
        click(&mut h, "save");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\n  \"tune\": {}\n}\n", "equal to the default, so left out");
    }

    #[test]
    fn settings_the_game_leaves_out_are_not_saved_and_their_parts_with_them() {
        let path = scratch("unsaved");
        let mut h = open(Some(&path));
        h.engine.tuning.leave_out_of_save(&["dither_hold", "gi"]);
        h.engine.renderer.settings.gi = Gi::radiance_cascades();
        for group in ["glow and trails", "dither"] {
            click(&mut h, group);
        }
        type_value(&mut h, "bloom", "1.25");
        type_value(&mut h, "dither_hold", "0.1");
        click(&mut h, "save");
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("\"bloom\": 1.25"), "{saved}");
        assert!(!saved.contains("dither_hold") && !saved.contains("\"gi"), "dither_hold and gi were left out: {saved}");
        std::fs::write(&path, r#"{"settings": {"dither_hold": 0.15}}"#).unwrap();
        assert_eq!(game(Some(&path)).engine.renderer.settings.dither_hold, 0.15, "the file still loads what Save leaves out");
    }

    #[test]
    fn save_does_nothing_when_no_file_was_loaded() {
        let mut h = open(None);
        click(&mut h, "save");
        assert!(h.engine.tuning.errors().is_empty());
    }

    #[test]
    fn the_panel_shows_the_messages_and_unused_names_and_a_closed_panel_shows_one_line() {
        let path = scratch("footer");
        std::fs::write(
            &path,
            r#"{"settings": {"bloom": "high", "nonsense": 3, "dither": 0.25}, "tune": {"lamp.radius": "wide", "lamp.on": true, "never.asked": 1}}"#,
        )
        .unwrap();
        let mut h = game(Some(&path));
        steps(&mut h, 35);
        let ink = |h: &HeadlessGame<Lamp>| h.read_output().2.chunks(4).filter(|p| p[..3] == [255, 150, 120]).count();
        std::fs::create_dir_all("target/shots/63f").unwrap();
        h.step();
        let line = ink(&h);
        assert!(line > 100, "one line of the messages' colour is on screen: {line}");
        h.save_output("target/shots/63f/closed.png").unwrap();
        h.engine.set_tune_panel(true);
        for group in ["glow and trails", "lamp."] {
            h.step();
            click(&mut h, group);
        }
        h.step();
        let footer = ink(&h);
        assert!(footer > line * 3, "the panel's footer has the messages whole: {footer} against {line}");
        h.save_output("target/shots/63f/panel.png").unwrap();
        h.engine.set_tune_panel(false);
        h.step();
        assert!(ink(&h) <= line + 50, "closed again, back to the one line");
    }
}
