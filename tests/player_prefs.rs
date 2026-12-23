//! Integration tests for **Player Prefs** persistence, corruption recovery, World Save
//! non-interference, ADR-0015 determinism invariance, and presentation-only comfort overrides.
//!

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voidlith::audio::{Audio, Bus, Play, Sound};
use voidlith::engine::{AudioPrefs, ComfortPrefs, PREFS_BAD_FILE, PREFS_FILE, WindowMode};
use voidlith::headless::{HeadlessGame, skip_without_gpu};
use voidlith::input::{Button, Key, PadButton};
use voidlith::prelude::*;
use voidlith::sim::weather::Readings;
use voidlith::world::cycles::Cycle;

fn unique_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-prefs-{tag}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        Self(unique_temp_dir(tag))
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Default)]
struct InitSnapshot {
    audio_prefs: AudioPrefs,
    master_vol: f32,
    music_vol: f32,
    effects_vol: f32,
    interface_vol: f32,
    window_mode: WindowMode,
    vsync: bool,
    language: Option<String>,
    comfort_prefs: ComfortPrefs,
    renderer_comfort: ComfortPrefs,
    jump_binding: Option<Vec<Button>>,
    subtitles: Option<bool>,
    hud_scale: Option<i64>,
    unknown_flag: Option<String>,
}

#[derive(Clone, Default)]
struct PrefsProbe {
    seen_at_init: InitSnapshot,
}

impl PrefsProbe {
    fn init(ctx: &mut Ctx) -> Self {
        let seen_at_init = InitSnapshot {
            audio_prefs: ctx.prefs().audio(),
            master_vol: ctx.audio.master_volume(),
            music_vol: ctx.audio.bus_volume(Bus::Music),
            effects_vol: ctx.audio.bus_volume(Bus::Effects),
            interface_vol: ctx.audio.bus_volume(Bus::Interface),
            window_mode: ctx.window().mode(),
            vsync: ctx.window().vsync(),
            language: ctx.prefs().language().map(str::to_owned),
            comfort_prefs: ctx.prefs().comfort(),
            renderer_comfort: ctx.gfx.comfort(),
            jump_binding: ctx.prefs().binding("jump").map(|b| b.to_vec()),
            subtitles: ctx.prefs().game().get_bool("subtitles"),
            hud_scale: ctx.prefs().game().get_i64("hud_scale"),
            unknown_flag: ctx.prefs().unknown_fields().get_str("custom_launcher_flag").map(str::to_owned),
        };
        PrefsProbe { seen_at_init }
    }
}

impl Game for PrefsProbe {
    fn update(&mut self, _ctx: &mut Ctx) {}
    fn draw(&self, _frame: &mut Frame) {}
}

fn base_cfg() -> Config {
    let mut cfg = Config::new("prefs-test");
    cfg.gfx = GfxConfig::headless_test((64, 36));
    cfg.audio = false;
    cfg
}

#[test]
fn prefs_persist_across_restart_apply_before_init_and_preserve_unknown_fields() {
    let dir = TempDir::new("restart");

    // Seed an unknown top-level field before the first boot.
    std::fs::write(
        dir.path().join(PREFS_FILE),
        r#"{ "custom_launcher_flag": "keep-me", "future_num": 42 }"#,
    )
    .unwrap();

    // Boot 1: mutate every category of Player Prefs through Ctx::prefs_mut().
    {
        let cfg = base_cfg().user_dir(dir.path());
        let mut h = HeadlessGame::without_gpu(&cfg, 1, PrefsProbe::init).unwrap();
        assert!(h.engine.assert_no_errors().is_ok());
        assert_eq!(h.engine.game.seen_at_init.unknown_flag.as_deref(), Some("keep-me"));

        h.engine
            .ctx()
            .prefs_mut()
            .set_master_volume(0.5)
            .set_bus_volume(Bus::Music, 0.4)
            .set_bus_volume(Bus::Effects, 0.8)
            .set_bus_volume(Bus::Interface, 0.6)
            .set_window_mode(WindowMode::Fullscreen)
            .set_vsync(false)
            .set_language("ja")
            .set_reduce_flashes(true)
            .set_shake_scale(0.25)
            .set_binding("jump", vec![Button::Key(Key::W), Button::Pad(PadButton::South)])
            .set_game("subtitles", true)
            .set_game("hud_scale", 2_i64);

        assert!(h.engine.assert_no_errors().is_ok());
        assert!(dir.path().join(PREFS_FILE).is_file(), "prefs.json must be written on mutation");
    }

    // Boot 2: fresh engine against the same user_dir with opposite Config window defaults,
    // plus an offline audio mixer to verify bus volumes actually reach the mixer.
    let cfg = base_cfg().user_dir(dir.path());
    assert_eq!(cfg.window, WindowMode::Windowed);
    assert!(cfg.vsync);
    let (audio, mut output) = Audio::offline(48_000);
    let mut h2 = HeadlessGame::with_audio(&cfg, 1, audio, |ctx| {
        let probe = PrefsProbe::init(ctx);
        // Play a full-scale DC tone on Bus::Music during init to confirm volumes applied BEFORE init!
        let dc = Sound::from_samples(48_000, 1, vec![1.0; 4800]).unwrap();
        ctx.audio.play(Play::new(&dc).bus(Bus::Music));
        probe
    });
    // Fallback to without_gpu if running under VOIDLITH_NO_GPU (audio mixer check uses with_audio only when GPU exists).
    let (seen, rendered_peak) = match h2 {
        Ok(ref mut game) => {
            assert!(game.engine.assert_no_errors().is_ok());
            // Render 2048 stereo frames (42ms, well past the 5ms volume ramp) to measure steady-state gain.
            let mut buf = vec![0.0f32; 2048 * 2];
            output.render(&mut buf);
            let steady_sample = buf[buf.len() - 2].abs();
            (game.engine.game.seen_at_init.clone(), Some(steady_sample))
        }
        Err(_) => {
            let game = HeadlessGame::without_gpu(&cfg, 1, PrefsProbe::init).unwrap();
            assert!(game.engine.assert_no_errors().is_ok());
            (game.engine.game.seen_at_init.clone(), None)
        }
    };

    assert_eq!(seen.audio_prefs, AudioPrefs { master: 0.5, music: 0.4, effects: 0.8, interface: 0.6 });
    assert!((seen.master_vol - 0.5).abs() < 1e-5);
    assert!((seen.music_vol - 0.4).abs() < 1e-5);
    assert!((seen.effects_vol - 0.8).abs() < 1e-5);
    assert!((seen.interface_vol - 0.6).abs() < 1e-5);
    assert_eq!(seen.window_mode, WindowMode::Fullscreen);
    assert!(!seen.vsync);
    assert_eq!(seen.language.as_deref(), Some("ja"));
    assert_eq!(seen.comfort_prefs, ComfortPrefs { reduce_flashes: true, shake_scale: 0.25 });
    assert_eq!(seen.renderer_comfort, ComfortPrefs { reduce_flashes: true, shake_scale: 0.25 });
    assert_eq!(seen.jump_binding, Some(vec![Button::Key(Key::W), Button::Pad(PadButton::South)]));
    assert_eq!(seen.subtitles, Some(true));
    assert_eq!(seen.hud_scale, Some(2));
    assert_eq!(seen.unknown_flag.as_deref(), Some("keep-me"));

    if let Some(peak) = rendered_peak {
        // Expected gain: master (0.5) * music (0.4) = 0.20
        assert!((peak - 0.20).abs() < 0.02, "expected rendered music amplitude ~0.20 (master 0.5 * music 0.4), got {peak}");
    }
}

#[test]
fn corrupt_prefs_backs_up_as_bad_reports_one_diagnostic_and_falls_back_to_defaults() {
    let dir = TempDir::new("corrupt");
    let corrupt_bytes = b"{ \"audio\": { \"master\": 0.5, NOT VALID JSON";
    std::fs::write(dir.path().join(PREFS_FILE), corrupt_bytes).unwrap();

    let mut cfg = base_cfg().user_dir(dir.path());
    cfg.window = WindowMode::Fullscreen;
    cfg.vsync = false;

    let mut h = HeadlessGame::without_gpu(&cfg, 1, PrefsProbe::init).unwrap();

    // Backup preserves unreadable bytes verbatim.
    let backup = std::fs::read(dir.path().join(PREFS_BAD_FILE)).expect("prefs.json.bad backup must be written");
    assert_eq!(backup.as_slice(), corrupt_bytes);

    // Exactly one diagnostic reported and visible through Engine::diagnostics().
    assert_eq!(h.engine.prefs_errors().len(), 1, "expected 1 prefs diagnostic, got {:?}", h.engine.prefs_errors());
    let report = h.engine.diagnostics();
    assert_eq!(report.prefs_errors.len(), 1);
    assert!(report.all_errors().iter().any(|e| e.starts_with("[prefs] ") && e.contains(PREFS_BAD_FILE)));

    // Engine booted cleanly with defaults (honouring Config window defaults).
    assert_eq!(h.engine.prefs().audio(), AudioPrefs::default());
    assert_eq!(h.engine.prefs().comfort(), ComfortPrefs::default());
    assert_eq!(h.engine.window.mode(), WindowMode::Fullscreen);
    assert!(!h.engine.window.vsync());

    // Draining prefs_errors leaves diagnostics clean.
    assert_eq!(h.engine.take_prefs_errors().len(), 1);
    assert!(h.engine.assert_no_errors().is_ok());
}

#[test]
fn world_save_never_overwrites_local_player_prefs() {
    let dir_a = TempDir::new("save-a");
    let dir_b = TempDir::new("save-b");

    // Engine A: author settings with reduce_flashes = false, one set of Player Prefs.
    let cfg_a = base_cfg().user_dir(dir_a.path());
    let mut a = HeadlessGame::without_gpu(&cfg_a, 1, PrefsProbe::init).unwrap();
    a.engine.renderer.settings.reduce_flashes = false;
    a.engine
        .prefs_mut()
        .set_master_volume(0.3)
        .set_bus_volume(Bus::Music, 0.2)
        .set_window_mode(WindowMode::Fullscreen)
        .set_vsync(false)
        .set_language("fr")
        .set_reduce_flashes(false)
        .set_shake_scale(0.9)
        .set_game("subtitles", false);
    a.step_ticks(3);
    let save_from_a = a.engine.save_world_cpu().expect("capture WorldSave CPU");

    // Engine B: completely different local Player Prefs.
    let cfg_b = base_cfg().user_dir(dir_b.path());
    let mut b = HeadlessGame::without_gpu(&cfg_b, 1, PrefsProbe::init).unwrap();
    b.engine
        .prefs_mut()
        .set_master_volume(0.85)
        .set_bus_volume(Bus::Music, 0.75)
        .set_window_mode(WindowMode::Windowed)
        .set_vsync(true)
        .set_language("es")
        .set_reduce_flashes(true)
        .set_shake_scale(0.15)
        .set_game("subtitles", true);
    let prefs_before = b.engine.prefs().clone();

    b.engine.load_world(&save_from_a).expect("load WorldSave from A into B");

    // Local Player Prefs and applied audio/window/comfort overrides MUST stay untouched!
    assert_eq!(b.engine.prefs(), &prefs_before, "loading a World Save must never overwrite Player Prefs");
    assert!((b.engine.audio.master_volume() - 0.85).abs() < 1e-5);
    assert!((b.engine.audio.bus_volume(Bus::Music) - 0.75).abs() < 1e-5);
    assert_eq!(b.engine.window.mode(), WindowMode::Windowed);
    assert!(b.engine.window.vsync());
    assert_eq!(b.engine.renderer.comfort(), ComfortPrefs { reduce_flashes: true, shake_scale: 0.15 });
    assert!(b.engine.renderer.effective_reduce_flashes(), "author(false) || player(true) must stay true");

    // Conversely, if a save has author Settings::reduce_flashes = true and B has player reduce_flashes = false,
    // effective_reduce_flashes evaluates author || player == true without mutating B's Player Prefs.
    a.engine.renderer.settings.reduce_flashes = true;
    let save_author_reduced = a.engine.save_world_cpu().expect("capture save with author reduce_flashes");
    b.engine.prefs_mut().set_reduce_flashes(false);
    assert!(!b.engine.renderer.effective_reduce_flashes());
    b.engine.load_world(&save_author_reduced).expect("load author-reduced save");
    assert!(!b.engine.prefs().reduce_flashes(), "player pref stays false");
    assert!(b.engine.renderer.settings.reduce_flashes, "author setting loaded from save");
    assert!(b.engine.renderer.effective_reduce_flashes(), "effective = author || player");
}

const ROCK: [u8; 4] = [90, 80, 70, 255];
const PALETTE: [u32; 10] = [
    0x0b0d1a, 0x2d3350, 0x4a5a8c, 0x6d7a99, 0xcdd6e3, 0x5c3a22, 0xb0834a, 0x2f7336, 0xf07b23, 0x8fb8ff,
];

#[derive(Clone, Default)]
struct StormImpactGame {
    trigger_impacts: bool,
    trigger_shakes: bool,
}

impl StormImpactGame {
    fn init(ctx: &mut Ctx, trigger_impacts: bool, trigger_shakes: bool) -> Self {
        ctx.gfx.set_palette(Some(Palette::from_hex(&PALETTE)));
        ctx.gfx.settings.lighting = true;
        ctx.gfx.settings.ambient = Color::linear(0.03, 0.03, 0.05);
        ctx.gfx.settings.sky_top = Color::hex(0x0b0d1a);
        ctx.gfx.settings.sky_bottom = Color::hex(0x2d3350);
        // Author explicitly leaves reduce_flashes OFF.
        ctx.gfx.settings.reduce_flashes = false;
        ctx.world
            .create_terrain(160, 90, Vec2::ZERO, 10)
            .generate_materials(|_, y| (y >= 72).then_some((ROCK, Material::Rock)));
        if let Some(t) = ctx.world.terrain.as_mut() {
            t.back_dim = 1.0;
            t.generate_back(|_, _| Some([0x5c, 0x3a, 0x22]));
        }
        ctx.weather.set(Readings { cover: 0.2, rain: 0.4, storm: 1.0, ..Default::default() });
        ctx.weather.set_focus(Vec2::new(80.0, 45.0));
        StormImpactGame { trigger_impacts, trigger_shakes }
    }
}

impl Game for StormImpactGame {
    fn update(&mut self, ctx: &mut Ctx) {
        let t = ctx.time.tick;
        if t == 5 || t == 25 {
            ctx.weather.strike(Vec2::new(80.0, 0.0));
        }
        if self.trigger_impacts && t == 15 {
            ctx.impact(Impact::at(Vec2::new(80.0, 45.0)).power(1.5));
        }
        if self.trigger_shakes && t == 10 {
            ctx.fx.shake(8.0, 12);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(80.0, 45.0));
    }
}

#[test]
fn opposite_comfort_prefs_produce_bit_identical_state_hash_and_bug_report_replay() {
    let mut cfg = Config::new("comfort-determinism").bugs(2);
    cfg.seed = 99;
    cfg.audio = false;
    cfg.gfx = GfxConfig::headless_test((160, 90));

    let make = || {
        HeadlessGame::without_gpu(&cfg, 1, |ctx| StormImpactGame::init(ctx, true, true)).unwrap()
    };

    let mut run_full = make();
    run_full.engine.prefs_mut().set_reduce_flashes(false).set_shake_scale(1.0);

    let mut run_comfort = make();
    run_comfort.engine.prefs_mut().set_reduce_flashes(true).set_shake_scale(0.0);

    let mut hashes_full = Vec::new();
    let mut hashes_comfort = Vec::new();
    for tick in 0..45 {
        run_full.step();
        run_comfort.step();
        let hf = run_full.engine.state_hash();
        let hc = run_comfort.engine.state_hash();
        assert_eq!(hf, hc, "SimState::state_hash() diverged at tick {tick} under opposite comfort prefs");
        hashes_full.push(hf);
        hashes_comfort.push(hc);
    }

    // Capture a Bug Report from the full-intensity run and replay it under comfort overrides.
    let bug_dir = TempDir::new("bug-replay");
    let bug_path = bug_dir.path().join("comfort.vlbug");
    run_full.engine.save_bug_report(&bug_path).expect("capture bug report");
    let report = voidlith::engine::bugs::BugReport::load(&bug_path).expect("load saved bug report");

    let mut replay = make();
    replay.engine.prefs_mut().set_reduce_flashes(true).set_shake_scale(0.0);
    let final_played = replay.engine.replay_bug_report(&report).expect("replay bug report");
    assert_eq!(final_played, run_full.engine.time.played());
    assert_eq!(
        replay.engine.state_hash(),
        run_full.engine.state_hash(),
        "Bug Report replay must reach bit-identical state_hash() regardless of local Player Prefs"
    );
}

#[test]
fn shake_scale_zero_suppresses_rendered_camera_shake_without_altering_fx_pool() {
    if skip_without_gpu() {
        return;
    }

    #[derive(Clone)]
    struct ShakeScene {
        do_shake: bool,
    }
    impl Game for ShakeScene {
        fn update(&mut self, ctx: &mut Ctx) {
            if self.do_shake && ctx.time.tick == 1 {
                ctx.fx.shake(10.0, 10);
            }
        }
        fn draw(&self, frame: &mut Frame) {
            frame.camera(Vec2::new(40.0, 24.0));
            frame.rect(Vec2::new(28.0, 12.0), Vec2::new(24.0, 24.0), Color::WHITE).unlit();
        }
    }

    let mut cfg = Config::new("shake-visual");
    cfg.audio = false;
    cfg.gfx = GfxConfig::headless_test((80, 48));

    let mut reference = HeadlessGame::new(&cfg, 1, |_| ShakeScene { do_shake: false }).unwrap();
    let mut scaled_zero = HeadlessGame::new(&cfg, 1, |_| ShakeScene { do_shake: true }).unwrap();
    scaled_zero.engine.prefs_mut().set_shake_scale(0.0);
    let mut scaled_full = HeadlessGame::new(&cfg, 1, |_| ShakeScene { do_shake: true }).unwrap();
    scaled_full.engine.prefs_mut().set_shake_scale(1.0);

    let mut saw_full_difference = false;
    for tick in 0..8 {
        reference.step();
        scaled_zero.step();
        scaled_full.step();
        assert_eq!(
            scaled_zero.engine.state_hash(),
            scaled_full.engine.state_hash(),
            "shake_scale must not alter SimState::state_hash() at tick {tick}"
        );
        let px_ref = reference.engine.renderer.read_final().2;
        let px_zero = scaled_zero.engine.renderer.read_final().2;
        let px_full = scaled_full.engine.renderer.read_final().2;
        assert_eq!(px_zero, px_ref, "shake_scale = 0.0 must render identically to unshaken reference at tick {tick}");
        if px_full != px_ref {
            saw_full_difference = true;
        }
    }
    assert!(saw_full_difference, "shake_scale = 1.0 must visibly displace rendered pixels during shake");
}

/// Mean linear relative luminance (0.0..=1.0) of a rendered RGBA8 frame (WCAG luminance formula).
fn mean_linear_luminance(rgba: &[u8]) -> f32 {
    let linear = |b: u8| {
        let c = b as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let sum: f32 = rgba
        .chunks_exact(4)
        .map(|p| 0.2126 * linear(p[0]) + 0.7152 * linear(p[1]) + 0.0722 * linear(p[2]))
        .sum();
    sum / (rgba.len() / 4) as f32
}

#[test]
fn worst_case_storm_impact_and_colour_cycling_stay_below_brightness_step_limit_with_player_reduce_flashes() {
    if skip_without_gpu() {
        return;
    }

    // WCAG 2.1 general flash threshold: single brightness transition >= 0.10 (10% max relative luminance).
    const SAFETY_STEP_LIMIT: f32 = 0.10;

    let run_case = |player_reduce_flashes: bool| -> (f32, bool, u64) {
        let mut cfg = Config::new("comfort-storm");
        cfg.seed = 7;
        cfg.audio = false;
        cfg.gfx = GfxConfig {
            virtual_size: (160, 90),
            guard: 8,
            max_sprites: 256,
            max_particles: 4096,
            max_streaks: 4096,
            ..Default::default()
        };

        let mut h = HeadlessGame::new(&cfg, 1, |ctx| {
            let mut g = StormImpactGame::init(ctx, true, false);
            // High-contrast 2-colour palette ramp cycling rapidly (18 entries/s, unblended) on terrain!
            let pal = Palette::from_hex(&PALETTE).with_ramps(&[&[0x0b0d1a, 0xcdd6e3]]);
            ctx.gfx.set_palette(Some(pal));
            ctx.gfx.settings.cycles = vec![Cycle::new(0, 18.0)];
            // Paint a cycling strip across the back wall to exercise fast colour cycling too.
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.generate_back(|_, y| {
                    if (20..60).contains(&y) {
                        Some([0x0b, 0x0d, 0x1a])
                    } else {
                        Some([0x5c, 0x3a, 0x22])
                    }
                });
            }
            // Author Settings::reduce_flashes explicitly FALSE!
            assert!(!ctx.gfx.settings.reduce_flashes);
            g.trigger_impacts = true;
            g
        })
        .unwrap();

        h.engine.prefs_mut().set_reduce_flashes(player_reduce_flashes);
        assert!(!h.engine.renderer.settings.reduce_flashes, "Player Prefs must not mutate author Settings");
        assert_eq!(h.engine.renderer.effective_reduce_flashes(), player_reduce_flashes);

        // Warm up 2 frames to settle baseline luminance.
        h.step();
        h.step();
        let mut prev_luma = mean_linear_luminance(&h.engine.renderer.read_final().2);
        let mut max_step = 0.0f32;
        let mut saw_impact_frame = false;

        for _ in 0..36 {
            h.step();
            saw_impact_frame |= h.engine.renderer.impact_frame();
            let luma = mean_linear_luminance(&h.engine.renderer.read_final().2);
            let step = (luma - prev_luma).abs();
            max_step = max_step.max(step);
            prev_luma = luma;
        }
        (max_step, saw_impact_frame, h.engine.state_hash())
    };

    let (unreduced_step, unreduced_impact, hash_unreduced) = run_case(false);
    let (reduced_step, reduced_impact, hash_reduced) = run_case(true);

    assert_eq!(hash_unreduced, hash_reduced, "worst-case storm/impact state_hash() must match bit-for-bit");
    assert!(unreduced_impact, "unreduced storm must fire impact frames");
    assert!(!reduced_impact, "player reduce_flashes must suppress impact frames even when author Settings::reduce_flashes is false");
    assert!(
        unreduced_step > SAFETY_STEP_LIMIT,
        "worst-case unreduced brightness step must exceed safety limit ({SAFETY_STEP_LIMIT}): got {unreduced_step:.4}"
    );
    assert!(
        reduced_step < SAFETY_STEP_LIMIT,
        "player reduce_flashes must keep mean frame brightness steps below {SAFETY_STEP_LIMIT}: got {reduced_step:.4} (vs unreduced {unreduced_step:.4})"
    );
}

#[test]
fn default_headless_config_without_user_dir_stays_in_memory_and_alt_enter_persists_when_configured() {
    // Rule R9: Config::user_dir == None stays purely in-memory with zero errors.
    let cfg_none = base_cfg();
    assert!(cfg_none.user_dir.is_none());
    let mut h_mem = HeadlessGame::without_gpu(&cfg_none, 1, PrefsProbe::init).unwrap();
    h_mem.engine.prefs_mut().set_reduce_flashes(true).set_shake_scale(0.5);
    assert!(h_mem.engine.assert_no_errors().is_ok());
    assert!(h_mem.engine.renderer.effective_reduce_flashes());
    assert_eq!(h_mem.engine.renderer.comfort().shake_scale, 0.5);
    assert!(h_mem.engine.prefs_mut().save().is_err(), "explicit save without user_dir reports error");

    // With user_dir set, Alt+Enter persists the toggled fullscreen mode into prefs.json.
    let dir = TempDir::new("alt-enter");
    {
        let cfg = base_cfg().user_dir(dir.path());
        let mut h = HeadlessGame::without_gpu(&cfg, 1, PrefsProbe::init).unwrap();
        assert_eq!(h.engine.window.mode(), WindowMode::Windowed);
        h.engine.input.set_key(Key::Alt, true);
        h.tap_key(Key::Enter);
        h.engine.input.set_key(Key::Alt, false);
        assert_eq!(h.engine.window.mode(), WindowMode::Fullscreen);
        assert_eq!(h.engine.prefs().window_mode(), WindowMode::Fullscreen);
    }
    let cfg = base_cfg().user_dir(dir.path());
    let h2 = HeadlessGame::without_gpu(&cfg, 1, PrefsProbe::init).unwrap();
    assert_eq!(h2.engine.game.seen_at_init.window_mode, WindowMode::Fullscreen);
}
