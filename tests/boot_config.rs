//! Unified closure-based game boot and consolidated `Config` toggles:
//! - Passing runtime arguments into a game constructor closure without `thread_local!` or `static`
//! - `Config` toggles for gameplay rewind, debug time controls, clip capture, bug reports,
//!   startup input replay, and startup bug-report loading
//! - Clip worker re-instantiation with captured closure arguments and preserved `rewind_ticks`

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::bugs::BugReport;
use voidlith::engine::clips::ClipOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("boot-config-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[derive(Clone)]
struct ParameterizedGame {
    label: String,
    tint: [u8; 3],
    x: f32,
    ticks: u64,
    sprite: Sprite,
}

impl ParameterizedGame {
    fn new(ctx: &mut Ctx, label: impl Into<String>, start_x: f32, tint: [u8; 3]) -> Self {
        let mut px = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..256 {
            px.extend_from_slice(&[tint[0], tint[1], tint[2], 255]);
        }
        let sprite = ctx.gfx.sprite_from_rgba(16, 16, &px, (8, 8));
        ParameterizedGame { label: label.into(), tint, x: start_x, ticks: 0, sprite }
    }
}

impl Game for ParameterizedGame {
    fn update(&mut self, ctx: &mut Ctx) {
        self.ticks += 1;
        if ctx.input.key_down(Key::D) {
            self.x += 1.0;
        }
        if ctx.input.key_down(Key::A) {
            self.x -= 1.0;
        }
        if ctx.input.key_pressed(Key::R) {
            ctx.time.rewind(10);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
        frame.sprite(self.sprite, Vec2::new(self.x, 18.0)).unlit();
    }
}

fn small_cfg(title: &str) -> Config {
    let mut cfg = Config::new(title).virtual_size(64, 36);
    cfg.gfx.max_sprites = 64;
    cfg.gfx.max_particles = 64;
    cfg
}

#[test]
fn default_config_leaves_all_optional_engine_toggles_off() {
    let h = HeadlessGame::new(&small_cfg("defaults"), 1, |ctx| ParameterizedGame::new(ctx, "default", 10.0, [255, 255, 255])).unwrap();
    assert!(!h.engine.rewind_kept());
    assert!(!h.engine.time_controls_on());
    assert!(!h.engine.clips_kept());
    assert_eq!(h.engine.bugs_kept(), 0);
    assert_eq!(h.engine.checkpoint_count(), 0);
    assert_eq!(h.engine.game.label, "default");
    assert_eq!(h.engine.game.x, 10.0);
}

#[test]
fn closure_captures_independent_runtime_args_without_globals() {
    let a = HeadlessGame::new(&small_cfg("a"), 1, |ctx| ParameterizedGame::new(ctx, "alpha", 12.0, [220, 60, 40])).unwrap();
    let b = HeadlessGame::new(&small_cfg("b"), 1, |ctx| ParameterizedGame::new(ctx, "beta", 44.0, [40, 180, 220])).unwrap();
    assert_eq!((a.engine.game.label.as_str(), a.engine.game.x, a.engine.game.tint), ("alpha", 12.0, [220, 60, 40]));
    assert_eq!((b.engine.game.label.as_str(), b.engine.game.x, b.engine.game.tint), ("beta", 44.0, [40, 180, 220]));
}

#[test]
fn config_enables_rewind_and_time_controls_with_custom_keys() {
    let cfg = small_cfg("history")
        .rewind_ticks(60)
        .time_controls(120)
        .time_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| ParameterizedGame::new(ctx, "hist", 8.0, [200, 200, 200])).unwrap();
    assert!(h.engine.rewind_kept());
    assert!(h.engine.time_controls_on());
    assert_eq!(h.engine.timeline.controls.keys, None);

    h.engine.input.set_key(Key::D, true);
    for _ in 0..20 {
        h.step();
    }
    assert_eq!(h.engine.game.x, 28.0);

    // Gameplay rewind via R at tick 21 rewinds 10 ticks to tick 11 (8 + 11 = 19.0).
    h.engine.input.set_key(Key::D, false);
    h.engine.input.set_key(Key::R, true);
    h.step();
    h.engine.input.set_key(Key::R, false);
    assert_eq!(h.engine.time.tick, 11);
    assert_eq!(h.engine.game.x, 19.0);

    // Debug time controls scrubber reaches back to tick 5.
    let scrubbed = h.engine.scrub_to(5).unwrap();
    assert_eq!(scrubbed, 5);
    assert_eq!(h.engine.game.x, 13.0);
}

#[test]
fn config_time_controls_and_clips_together_keep_both_guarantees() {
    let dir = temp_dir("folded_tc_clips");
    let cfg = small_cfg("folded")
        .time_controls(120)
        .clips(2)
        .clip_dir(&dir)
        .clip_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| ParameterizedGame::new(ctx, "folded", 6.0, [90, 160, 240])).unwrap();
    assert!(h.engine.time_controls_on());
    assert!(h.engine.clips_kept());

    h.engine.input.set_key(Key::D, true);
    for _ in 0..30 {
        h.step();
    }
    // Clips guarantee: input log starts at tick 0 with its seed, and saving a clip works.
    let log = h.engine.input_log().expect("shared input log active");
    assert_eq!(log.start_tick(), 0);
    assert!(log.seed().is_some());
    let live = h.engine.renderer.read_final();
    let folder = h.engine.save_clip(0.5).unwrap();
    let saved = h.engine.wait_for_clip().unwrap().unwrap();
    assert_eq!(read_png(&folder.join(format!("{:04}.png", saved.frames - 1))), live);

    // Time controls guarantee: scrubber still reaches back through recorded history.
    assert_eq!(h.engine.scrub_to(10).unwrap(), 10);
    assert_eq!(h.engine.game.x, 16.0);
}

#[test]
fn config_clips_worker_reinstantiates_game_with_captured_closure_args_and_rewind() {
    let dir = temp_dir("clips_captured");
    let cfg = small_cfg("clips_captured")
        .rewind_ticks(60)
        .clips(3)
        .clip_dir(&dir)
        .clip_keys(None)
        .clip_options(ClipOptions { scale: 2, seamless: false, keep_frames: true });

    let label = String::from("captured-arg");
    let start_x = 14.0f32;
    let tint = [40u8, 220, 110];
    let mut h = HeadlessGame::new(&cfg, 1, move |ctx| ParameterizedGame::new(ctx, label.clone(), start_x, tint)).unwrap();
    assert!(h.engine.clips_kept());
    assert_eq!(h.engine.clips.keys, None);
    assert_eq!(h.engine.clips.dir, dir);
    assert_eq!(h.engine.clips.options.scale, 2);
    assert!(h.engine.clips.options.keep_frames);

    // Play 40 ticks walking right, trigger a 10-tick rewind on tick 25, then keep walking.
    for tick in 0..40u32 {
        h.engine.input.set_key(Key::D, tick != 25);
        h.engine.input.set_key(Key::R, tick == 25);
        h.step();
    }
    let live_final = h.engine.renderer.read_final();
    let folder = h.engine.save_clip(1.0).unwrap();
    let saved = h.engine.wait_for_clip().expect("clip pending").expect("clip succeeded");
    assert_eq!(saved.folder, folder);
    assert!(saved.frames >= 20);
    let last_png = folder.join(format!("{:04}.png", saved.frames - 1));
    assert_eq!(read_png(&last_png), live_final, "clip worker must use captured start_x/tint and rewind_ticks");
}

#[test]
fn config_bugs_replay_input_and_bug_report_work_from_boot() {
    let dir = temp_dir("bugs_boot");
    let cfg = small_cfg("bugs_boot")
        .bugs(4)
        .bug_dir(&dir)
        .bug_keys(None);
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| ParameterizedGame::new(ctx, "buggy", 10.0, [240, 120, 40])).unwrap();
    assert_eq!(h.engine.bugs_kept(), 4);
    assert_eq!(h.engine.bugs.dir, dir);
    assert_eq!(h.engine.bugs.keys, None);

    h.engine.record_input(120);
    h.engine.input.set_key(Key::D, true);
    for _ in 0..25 {
        h.step();
    }
    let expected_x = h.engine.game.x;
    let log = h.engine.stop_recording().expect("input log recorded");
    let bug_path = h.engine.save_bug_report_auto().expect("auto bug report saved");
    assert!(bug_path.starts_with(&dir));
    assert!(bug_path.exists());

    // Boot a fresh game with `Config::replay_input` and verify tick-0 replay reproduces `expected_x`.
    let replay_cfg = small_cfg("replay_boot").replay_input(log);
    let mut replayed = HeadlessGame::new(&replay_cfg, 1, |ctx| ParameterizedGame::new(ctx, "buggy", 10.0, [240, 120, 40])).unwrap();
    for _ in 0..25 {
        replayed.step();
    }
    assert_eq!(replayed.engine.game.x, expected_x);

    // Boot a fresh game with `Config::bug_report` + `time_controls`.
    let report = BugReport::load(&bug_path).expect("load saved bug report");
    let bug_cfg = small_cfg("bug_load").time_controls(120).bug_report(report);
    let bug_loaded = HeadlessGame::new(&bug_cfg, 1, |ctx| ParameterizedGame::new(ctx, "buggy", 10.0, [240, 120, 40])).unwrap();
    assert!(bug_loaded.engine.time_controls_on());
    assert_eq!(bug_loaded.engine.time.played(), 25);
}
