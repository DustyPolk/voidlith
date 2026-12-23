//! The frame-time graph and the error panel of the stats overlay (SPEC 18): what they draw
//! from the frame rings and the four error sinks, that clearing hides without draining, and
//! that with `show_stats` off nothing of them is recorded.

#![cfg(feature = "debug-overlay")]

use voidlith::headless::{HeadlessGame, skip_without_gpu};
use voidlith::prelude::*;
use voidlith::gfx::custom::Stage;
use voidlith::world::tilemap::{MapObject, Prop};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone)]
struct Idle;

impl Idle {
    fn init(_: &mut Ctx) -> Self {
        Idle
    }
}

impl Game for Idle {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

const CPU: [u8; 3] = [92, 168, 232];
const GPU: [u8; 3] = [250, 170, 70];
const BUDGET: [u8; 3] = [236, 238, 244];
const MESSAGE: [u8; 3] = [255, 150, 120];
const SCALE: u32 = 4;

fn config(stats: bool) -> Config {
    let mut cfg = Config::new("debug panels");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    cfg.show_stats = stats;
    cfg
}

fn game(stats: bool) -> HeadlessGame<Idle> {
    HeadlessGame::new(&config(stats), SCALE, Idle::init).unwrap()
}

fn steps(h: &mut HeadlessGame<Idle>, n: u32) {
    for _ in 0..n {
        h.step();
    }
}

fn pixels(h: &HeadlessGame<Idle>, color: [u8; 3]) -> Vec<(u32, u32)> {
    let (w, _, rgba) = h.read_output();
    rgba.chunks_exact(4).enumerate().filter(|(_, p)| p[..3] == color).map(|(i, _)| (i as u32 % w, i as u32 / w)).collect()
}

fn column_heights(h: &HeadlessGame<Idle>, colors: &[[u8; 3]]) -> Vec<u32> {
    let found: Vec<(u32, u32)> = colors.iter().flat_map(|&c| pixels(h, c)).collect();
    let Some(left) = found.iter().map(|p| p.0).min() else { return Vec::new() };
    let debug_scale = ((180 * SCALE + 180) / 360).clamp(1, 8);
    let right = found.iter().map(|p| p.0).max().unwrap();
    // The legend's letters share the bars' colour but float above them: count from the floor up.
    let floor = found.iter().map(|p| p.1).max().unwrap();
    let standing = |x: u32| (0..).take_while(|up| found.contains(&(x, floor - up))).count() as u32;
    (0..(right - left) / debug_scale + 1).map(|c| standing(left + c * debug_scale)).collect()
}

fn bad_asset(h: &mut HeadlessGame<Idle>, sheet: &str) {
    let object = MapObject {
        id: 7,
        name: "broken_spawn".into(),
        class: "spawn".into(),
        layer: 10,
        props: vec![("sheet".into(), Prop::Text(sheet.into()))],
        ..Default::default()
    };
    let _ = h.engine.ctx().spawn_object(&object);
}

static SEQ: AtomicU32 = AtomicU32::new(0);

fn bad_tuning(h: &mut HeadlessGame<Idle>) {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("debug-panels-tuning-{}-{}.json", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&path, "{ not valid json").unwrap();
    h.engine.load_tuning(&path);
}

fn bad_shader(h: &mut HeadlessGame<Idle>, name: &str) {
    let _ = h.engine.renderer.custom_pass_wgsl(name, "this is not valid wgsl !!!", Stage::AfterQuantize, &[]);
}

fn bad_script(h: &mut HeadlessGame<Idle>) {
    #[cfg(feature = "lua")]
    {
        let _ = h.engine.ctx().spawn_scripted("missing_behaviour_xyz", Actor::at(Vec2::new(10.0, 10.0)));
    }
    #[cfg(not(feature = "lua"))]
    let _ = h;
}

#[test]
fn the_graph_shows_cpu_and_gpu_history() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game(true);
    // A frame that finds no readback buffer free is not timed, so the GPU ring fills slower than the CPU's.
    steps(&mut h, 900);
    h.engine.renderer.flush_gpu_times();
    steps(&mut h, 2);
    assert_eq!(h.engine.stats.frames.len(), 902);
    let cpu = column_heights(&h, &[CPU, GPU, BUDGET]);
    assert_eq!(cpu.len(), 240, "one column for each of the last 240 frames");
    assert!(cpu.iter().all(|&c| c > 0 && c == cpu[0]), "steady frames draw equal columns: {cpu:?}");
    if h.engine.renderer.gpu_times.supported() {
        assert!(h.engine.renderer.gpu_times.history().len() >= 240, "the GPU kept {} frames", h.engine.renderer.gpu_times.history().len());
        let gpu = column_heights(&h, &[GPU]);
        assert!(gpu.iter().filter(|&&c| c > 0).count() >= 200, "GPU columns are drawn: {gpu:?}");
    } else {
        eprintln!("this adapter has no timestamp queries: the graph shows CPU only");
        assert!(pixels(&h, GPU).is_empty());
    }
}

#[test]
fn a_slow_frame_shows_as_a_tall_column() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game(true);
    steps(&mut h, 250);
    h.engine.advance(0.057);
    h.render();
    steps(&mut h, 3);
    let cpu = column_heights(&h, &[CPU, GPU, BUDGET]);
    assert_eq!(cpu.len(), 240);
    let mut sorted = cpu.clone();
    sorted.sort_unstable();
    let median = sorted[120];
    let tall: Vec<usize> = (0..cpu.len()).filter(|&i| cpu[i] >= 2 * median).collect();
    assert_eq!(tall, [236], "exactly the slow frame stands out: median {median}, {cpu:?}");
}

#[test]
fn asset_script_tuning_and_shader_errors_reach_the_panel() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game(true);
    h.step();
    assert!(h.engine.error_panel_lines().is_empty());
    assert!(pixels(&h, MESSAGE).is_empty(), "no errors, no panel");
    bad_asset(&mut h, "missing_sheet_xyz");
    bad_script(&mut h);
    bad_tuning(&mut h);
    bad_shader(&mut h, "broken_panel_pass.wgsl");
    h.step();
    let lines = h.engine.error_panel_lines();
    let expect = if cfg!(feature = "lua") { ["ASSET", "SCRIPT", "TUNE", "SHADER"].to_vec() } else { ["ASSET", "TUNE", "SHADER"].to_vec() };
    let heads: Vec<&str> = lines.iter().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(heads, expect, "{lines:#?}");
    assert!(lines[0].contains("missing_sheet_xyz"), "the asset line names the sheet: {}", lines[0]);
    assert!(lines.iter().all(|l| l.chars().count() <= 88), "{lines:#?}");
    assert!(h.engine.error_panel_button().is_some());
    let drawn = pixels(&h, MESSAGE);
    let rows: std::collections::BTreeSet<u32> = drawn.iter().map(|p| p.1 / (10 * 2)).collect();
    assert_eq!(rows.len(), lines.len(), "one row of text for each line");
}

#[test]
fn clearing_hides_old_errors_and_shows_new_ones() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game(true);
    bad_asset(&mut h, "first_missing_sheet");
    h.step();
    let button = h.engine.error_panel_button().expect("the panel shows its button");
    assert_eq!(h.engine.error_panel_lines().len(), 1);
    h.click_mouse(button.centre(), MouseButton::Left);
    h.step();
    assert!(h.engine.error_panel_lines().is_empty(), "clicking clear hid the line");
    assert!(h.engine.error_panel_button().is_none());
    assert!(pixels(&h, MESSAGE).is_empty(), "and the panel is gone from the picture");
    bad_asset(&mut h, "second_missing_sheet");
    h.step();
    let lines = h.engine.error_panel_lines();
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains("second_missing_sheet"), "{}", lines[0]);
    assert!(!pixels(&h, MESSAGE).is_empty());
    h.engine.clear_error_panel();
    assert!(h.engine.error_panel_lines().is_empty(), "the call clears as the click does");
}

#[test]
fn clearing_does_not_drain_the_sinks() {
    if skip_without_gpu() {
        return;
    }
    let mut h = game(true);
    bad_asset(&mut h, "kept_missing_sheet");
    bad_script(&mut h);
    bad_tuning(&mut h);
    bad_shader(&mut h, "kept_panel_pass.wgsl");
    h.step();
    let before = (h.engine.assets.errors().len(), h.engine.tuning.errors().len(), h.engine.renderer.shader_errors().len());
    #[cfg(feature = "lua")]
    let scripts = h.engine.scripts.errors();
    assert!(before.0 > 0 && before.1 > 0 && before.2 > 0);
    h.engine.clear_error_panel();
    h.step();
    assert!(h.engine.error_panel_lines().is_empty());
    assert_eq!((h.engine.assets.errors().len(), h.engine.tuning.errors().len(), h.engine.renderer.shader_errors().len()), before);
    #[cfg(feature = "lua")]
    assert_eq!(h.engine.scripts.errors(), scripts);
    assert_eq!(h.engine.assets.take_errors().len(), before.0, "a game that drains the sink still gets every line");
    h.step();
    assert!(h.engine.error_panel_lines().is_empty(), "draining after a clear shows nothing new");
    bad_asset(&mut h, "after_drain_sheet");
    assert_eq!(h.engine.error_panel_lines().len(), 1, "a drained sink does not hide the next error");
}

#[test]
fn the_overlay_off_records_nothing() {
    if skip_without_gpu() {
        return;
    }
    let mut off = game(false);
    let mut clean = game(false);
    for h in [&mut off, &mut clean] {
        steps(h, 60);
    }
    bad_asset(&mut off, "off_missing_sheet");
    bad_script(&mut off);
    steps(&mut off, 3);
    steps(&mut clean, 3);
    assert!(off.engine.error_panel_lines().is_empty());
    assert!(off.engine.error_panel_button().is_none());
    assert_eq!(off.engine.renderer.gpu_times.history().len(), 0, "no GPU time is kept while stats are off");
    assert_eq!(off.engine.renderer.gpu_times.frames(), 0);
    assert_eq!(off.read_output().2, clean.read_output().2, "errors in the sinks change no pixel while stats are off");
    off.engine.renderer.settings.show_stats = true;
    steps(&mut off, 2);
    assert_eq!(off.engine.error_panel_lines().len(), if cfg!(feature = "lua") { 2 } else { 1 }, "turning stats on shows what was reported while they were off");
}
