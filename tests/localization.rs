//! HeadlessGame integration tests for flat pixel-font localization, live language switching,
//! **Player Prefs** persistence across restarts, **World Save** non-interference, and immediate
//! HUD copy updates (ADR-0015, ADR-0016).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use voidlith::headless::{HeadlessGame, skip_without_gpu};
use voidlith::input::{InputDevice, Key, PadAxis, PadButton};
use voidlith::prelude::*;

fn unique_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-loc-game-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        Self(unique_temp_dir(tag))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_sample_locales(lang_dir: &Path) {
    std::fs::create_dir_all(lang_dir).unwrap();
    std::fs::write(
        lang_dir.join("en.json"),
        r#"{
  "menu.play": "PLAY",
  "hud.score": "SCORE {n}",
  "hint.controls": "{move} MOVE {jump} JUMP",
  "only.en": "ENGLISH ONLY"
}"#,
    )
    .unwrap();
    std::fs::write(
        lang_dir.join("fr.json"),
        r#"{
  "menu.play": "JOUER",
  "hud.score": "POINTS {n}",
  "hint.controls": "{move} BOUGER {jump} SAUTER"
}"#,
    )
    .unwrap();
    std::fs::write(
        lang_dir.join("es.json"),
        r#"{
  "menu.play": "JUGAR",
  "hud.score": "PUNTOS {n}",
  "hint.controls": "{move} MOVER {jump} SALTAR"
}"#,
    )
    .unwrap();
}

fn base_cfg() -> Config {
    let mut cfg = Config::new("locale-test");
    cfg.gfx = GfxConfig::headless_test((128, 48));
    cfg.audio = false;
    cfg
}

#[derive(Clone, Default)]
struct LocaleProbe {
    init_active: String,
    init_play: String,
    init_hint: String,
    last_score: String,
    last_hint: String,
    score: u32,
}

impl LocaleProbe {
    fn init(ctx: &mut Ctx, lang_dir: &Path) -> Self {
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);

        let count = ctx.load_locales(lang_dir).expect("load locales");
        assert_eq!(count, 3);

        Self {
            init_active: ctx.locale().active_locale().to_owned(),
            init_play: ctx.tr("menu.play", &[]),
            init_hint: ctx.hint("hint.controls"),
            last_score: ctx.tr("hud.score", &[("n", "0")]),
            last_hint: ctx.hint("hint.controls"),
            score: 0,
        }
    }
}

impl Game for LocaleProbe {
    fn update(&mut self, ctx: &mut Ctx) {
        self.score += 1;
        let score_str = self.score.to_string();
        self.last_score = ctx.tr("hud.score", &[("n", &score_str)]);
        self.last_hint = ctx.hint("hint.controls");
    }

    fn draw(&self, frame: &mut Frame) {
        let play = frame.tr("menu.play", &[]);
        let hint = frame.hint("hint.controls");
        frame.ui_text(Vec2::new(4.0, 4.0), &play, Color::WHITE);
        frame.ui_text(Vec2::new(4.0, 14.0), &hint, Color::WHITE);
    }
}

#[test]
fn locales_switch_live_update_tr_and_hint_and_persist_via_player_prefs() {
    let root = TempDir::new("persist");
    let lang_dir = root.path().join("assets/lang");
    let user_dir = root.path().join("user");
    write_sample_locales(&lang_dir);

    // Boot 1: default language is "en", switch live via ctx.set_language and ctx.prefs_mut().
    {
        let cfg = base_cfg().user_dir(&user_dir);
        let lang = lang_dir.clone();
        let mut h = HeadlessGame::without_gpu(&cfg, 1, move |ctx| LocaleProbe::init(ctx, &lang)).unwrap();
        assert!(h.engine.assert_no_errors().is_ok());

        assert_eq!(h.engine.game.init_active, "en");
        assert_eq!(h.engine.game.init_play, "PLAY");
        assert_eq!(h.engine.game.init_hint, "A/D MOVE SPACE JUMP");
        assert_eq!(h.engine.tr("only.en", &[]), "ENGLISH ONLY");
        assert_eq!(h.engine.tr("missing.key", &[]), "missing.key");

        // Switch live via ctx.set_language("fr") -> updates tr, hint, and Player Prefs immediately.
        {
            let mut ctx = h.engine.ctx();
            ctx.set_language("fr");
            assert_eq!(ctx.locale().active_locale(), "fr");
            assert_eq!(ctx.prefs().language(), Some("fr"));
            assert_eq!(ctx.tr("menu.play", &[]), "JOUER");
            assert_eq!(ctx.tr("only.en", &[]), "ENGLISH ONLY");
            assert_eq!(ctx.hint("hint.controls"), "A/D BOUGER SPACE SAUTER");
            assert_eq!(ctx.hint_on("hint.controls", InputDevice::Gamepad), "LS BOUGER A SAUTER");
        }
        h.step_ticks(1);
        assert_eq!(h.engine.game.last_score, "POINTS 1");
        assert_eq!(h.engine.game.last_hint, "A/D BOUGER SPACE SAUTER");

        // Switch live via ctx.prefs_mut().set_language("es") -> stays synced with Localization!
        h.engine.ctx().prefs_mut().set_language("es");
        assert_eq!(h.engine.locale().active_locale(), "es");
        assert_eq!(h.engine.tr("menu.play", &[]), "JUGAR");
        assert_eq!(h.engine.hint("hint.controls"), "A/D MOVER SPACE SALTAR");

        // Persist "fr" for the restart check.
        h.engine.set_language("fr");
        assert!(h.engine.assert_no_errors().is_ok());
    }

    // Boot 2: fresh engine against the same user_dir sees "fr" active immediately during init.
    let cfg = base_cfg().user_dir(&user_dir);
    let lang = lang_dir.clone();
    let h2 = HeadlessGame::without_gpu(&cfg, 1, move |ctx| LocaleProbe::init(ctx, &lang)).unwrap();
    assert!(h2.engine.assert_no_errors().is_ok());
    assert_eq!(h2.engine.prefs().language(), Some("fr"));
    assert_eq!(h2.engine.locale().active_locale(), "fr");
    assert_eq!(h2.engine.game.init_active, "fr");
    assert_eq!(h2.engine.game.init_play, "JOUER");
    assert_eq!(h2.engine.game.init_hint, "A/D BOUGER SPACE SAUTER");
}

#[test]
fn world_save_never_overwrites_active_language_and_state_hash_stays_invariant() {
    let root = TempDir::new("world-save");
    let lang_dir = root.path().join("assets/lang");
    let user_a = root.path().join("user_a");
    let user_b = root.path().join("user_b");
    write_sample_locales(&lang_dir);

    let cfg_a = base_cfg().user_dir(&user_a);
    let lang_a = lang_dir.clone();
    let mut a = HeadlessGame::without_gpu(&cfg_a, 1, move |ctx| LocaleProbe::init(ctx, &lang_a)).unwrap();
    a.engine.set_language("fr");
    a.step_ticks(5);
    let save_from_a = a.engine.save_world_cpu().expect("capture WorldSave");

    let cfg_b = base_cfg().user_dir(&user_b);
    let lang_b = lang_dir.clone();
    let mut b = HeadlessGame::without_gpu(&cfg_b, 1, move |ctx| LocaleProbe::init(ctx, &lang_b)).unwrap();
    b.engine.set_language("es");
    b.step_ticks(5);

    assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "language must never affect SimState::state_hash()");

    b.engine.load_world(&save_from_a).expect("load WorldSave");
    assert_eq!(b.engine.prefs().language(), Some("es"), "WorldSave must not overwrite Player Prefs language");
    assert_eq!(b.engine.locale().active_locale(), "es", "WorldSave must not overwrite active locale");
    assert_eq!(b.engine.tr("menu.play", &[]), "JUGAR");
}

#[test]
fn switching_language_live_immediately_updates_rendered_hud_copy() {
    if skip_without_gpu() {
        return;
    }

    let root = TempDir::new("render");
    let lang_dir = root.path().join("assets/lang");
    let user_dir = root.path().join("user");
    write_sample_locales(&lang_dir);

    let cfg = base_cfg().user_dir(&user_dir);
    let lang = lang_dir.clone();
    let mut h = HeadlessGame::new(&cfg, 1, move |ctx| LocaleProbe::init(ctx, &lang)).unwrap();

    h.step();
    let en_pixels = h.read_output().2;

    h.engine.set_language("fr");
    h.step();
    let fr_pixels = h.read_output().2;
    assert_ne!(en_pixels, fr_pixels, "switching language live must immediately change rendered HUD copy");

    h.engine.prefs_mut().set_language("en");
    h.step();
    let en_again = h.read_output().2;
    assert_eq!(en_pixels, en_again, "switching back to English via prefs_mut must restore identical rendered HUD copy");
}
