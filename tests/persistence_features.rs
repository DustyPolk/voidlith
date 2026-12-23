//! Feature-seam contract tests (`save`, `clips`, `bugs`, `rewind`).
//!
//! Designed to compile and pass under every valid feature combination:
//! - minimal (none of `save`, `clips`, `bugs`, `rewind`)
//! - `save` alone
//! - `clips` alone (implies `save`)
//! - `bugs` alone (implies `save`)
//! - `rewind` alone
//! - default features (all enabled)

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

fn small_cfg(title: &str) -> Config {
    let mut cfg = Config::new(title).virtual_size(64, 36);
    cfg.gfx.max_sprites = 64;
    cfg.gfx.max_particles = 64;
    cfg
}

/// Intentionally does NOT implement `Clone` when `rewind` is disabled, verifying that
/// minimal builds impose no snapshot-clone bound on `Game`.
#[cfg_attr(feature = "rewind", derive(Clone))]
struct SeamGame {
    x: f32,
    ticks: u64,
    sprite: Sprite,
}

impl SeamGame {
    fn new(ctx: &mut Ctx) -> Self {
        ctx.gfx.set_palette(Some(Palette::from_hex(&[0x10101c, 0x4e4a5e, 0xdc783c, 0xe8cfa6])));
        let px = [220u8, 120, 60, 255].repeat(8 * 8);
        let sprite = ctx.gfx.sprite_from_rgba(8, 8, &px, (4, 4));
        SeamGame { x: 10.0, ticks: 0, sprite }
    }
}

impl Game for SeamGame {
    fn update(&mut self, ctx: &mut Ctx) {
        self.ticks += 1;
        if ctx.input.key_down(Key::D) {
            self.x += 1.0;
        }
        if ctx.input.key_down(Key::A) {
            self.x -= 1.0;
        }
        #[cfg(feature = "rewind")]
        if ctx.input.key_pressed(Key::R) {
            ctx.time.rewind(5);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.sprite, Vec2::new(self.x, 18.0)).unlit();
    }

    #[cfg(feature = "save")]
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        voidlith::save::to_json(&(self.x, self.ticks)).map(Some)
    }

    #[cfg(feature = "save")]
    fn load_state(&mut self, _game_version: &str, data: &[u8]) -> Result<(), String> {
        let (x, ticks): (f32, u64) = voidlith::save::from_json(data)?;
        self.x = x;
        self.ticks = ticks;
        Ok(())
    }
}

#[test]
fn timeline_and_input_log_work_unconditionally() {
    let mut rec = HeadlessGame::new(&small_cfg("rec"), 1, SeamGame::new).unwrap();
    rec.engine.record_input(64);
    rec.engine.input.set_key(Key::D, true);
    for _ in 0..10 {
        rec.step();
    }
    rec.engine.input.set_key(Key::D, false);
    rec.engine.input.set_key(Key::A, true);
    for _ in 0..3 {
        rec.step();
    }
    rec.engine.input.set_key(Key::A, false);
    let log = rec.engine.stop_recording().expect("input log recorded");
    assert_eq!(rec.engine.game.ticks, 13);
    assert_eq!(rec.engine.game.x, 17.0);
    let expected_hash = rec.engine.state_hash();

    let replay_cfg = small_cfg("play").replay_input(log);
    let mut play = HeadlessGame::new(&replay_cfg, 1, SeamGame::new).unwrap();
    for _ in 0..13 {
        play.step();
    }
    assert_eq!(play.engine.game.ticks, 13);
    assert_eq!(play.engine.game.x, 17.0);
    assert_eq!(play.engine.state_hash(), expected_hash);
    let _img = play.render();
}

#[cfg(feature = "save")]
#[test]
fn save_feature_round_trips_world_cpu_state() {
    let mut a = HeadlessGame::new(&small_cfg("save-a"), 1, SeamGame::new).unwrap();
    a.engine.input.set_key(Key::D, true);
    for _ in 0..12 {
        a.step();
    }
    a.engine.input.set_key(Key::D, false);
    let saved = a.engine.save_world_cpu().expect("save_world_cpu");
    let expected_hash = a.engine.state_hash();

    let mut b = HeadlessGame::new(&small_cfg("save-b"), 1, SeamGame::new).unwrap();
    b.engine.load_world(&saved).expect("load_world");
    assert_eq!(b.engine.game.ticks, 12);
    assert_eq!(b.engine.game.x, 22.0);
    assert_eq!(b.engine.state_hash(), expected_hash);
}

#[cfg(feature = "clips")]
#[test]
fn clips_feature_captures_gif_with_implied_save() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("seam-clips-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = small_cfg("clips").clips(2).clip_dir(&dir).clip_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, SeamGame::new).unwrap();
    assert!(h.engine.clips_kept());
    h.engine.input.set_key(Key::D, true);
    for _ in 0..20 {
        h.step();
    }
    let folder = h.engine.save_clip(0.3).expect("save_clip");
    let saved = h.engine.wait_for_clip().expect("clip pending").expect("clip succeeded");
    assert_eq!(saved.folder, folder);
    assert!(saved.frames > 0);
    let gif_path = saved.gif.as_ref().expect("gif written when palette is set");
    let bytes = std::fs::read(gif_path).expect("read gif");
    assert!(bytes.starts_with(b"GIF89a"), "expected valid GIF89a header");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "bugs")]
#[test]
fn bugs_feature_round_trips_rebug_with_implied_save() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("seam-bugs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = small_cfg("bugs").bugs(2).bug_dir(&dir).bug_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, SeamGame::new).unwrap();
    assert_eq!(h.engine.bugs_kept(), 2);
    h.engine.input.set_key(Key::D, true);
    for _ in 0..15 {
        h.step();
    }
    let expected_x = h.engine.game.x;
    let bug_path = h.engine.save_bug_report_auto().expect("save_bug_report_auto");
    let report = voidlith::engine::bugs::BugReport::load(&bug_path).expect("BugReport::load");

    let replay_cfg = small_cfg("bugs-replay").bug_report(report);
    let replay = HeadlessGame::new(&replay_cfg, 1, SeamGame::new).unwrap();
    assert_eq!(replay.engine.time.played(), 15);
    assert_eq!(replay.engine.game.x, expected_x);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "rewind")]
#[test]
fn rewind_feature_restores_snapshots_without_save() {
    let cfg = small_cfg("rewind").rewind_ticks(30).time_controls(30).time_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, SeamGame::new).unwrap();
    assert!(h.engine.rewind_kept());
    assert!(h.engine.time_controls_on());
    h.engine.input.set_key(Key::D, true);
    for _ in 0..12 {
        h.step();
    }
    assert_eq!(h.engine.game.x, 22.0);
    h.engine.input.set_key(Key::D, false);
    h.engine.input.set_key(Key::R, true);
    h.step();
    h.engine.input.set_key(Key::R, false);
    assert_eq!(h.engine.game.x, 18.0);
    assert_eq!(h.engine.scrub_to(5).unwrap(), 5);
    assert_eq!(h.engine.game.x, 15.0);
}
