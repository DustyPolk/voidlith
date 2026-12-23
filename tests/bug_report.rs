//! One-file `.vlbug` bug reports (`Key::F4`, `Engine::keep_bugs`, `BugReport::load`,
//! `Engine::load_bug_report` / `replay_bug_report`) and `examples/game.rs` Pause-Save /
//! Title-Continue integration tests.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::assets::SpriteSheet;
use voidlith::engine::bugs::{BugKeys, BugReport};
use voidlith::gfx::custom::Stage;
use voidlith::gfx::particles::ParticleKind;
use voidlith::save::{SaveKind, from_json, peek_header, to_json};
use voidlith::world::tilemap::{MapObject, Prop};
use voidlith::save::io::encode_container;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "lua")]
#[path = "../examples/game.rs"]
#[allow(dead_code)]
mod game;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bug-report-{label}-{pid}-{id}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct BugSceneDto {
    score: u64,
    runner: f64,
    digs: u32,
}

#[derive(Clone)]
struct BugScene {
    score: u64,
    runner: ActorId,
    digs: u32,
    deferred_bug: Option<PathBuf>,
}

fn make_sheet(frames: usize, ms: u32) -> SpriteSheet {
    SpriteSheet {
        frames: vec![Sprite::WHITE; frames],
        durations_ms: vec![ms; frames],
        size: (8, 8),
        ..Default::default()
    }
}

impl BugScene {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.assets.add_sheet("runner", make_sheet(2, 100));
        let sheet = ctx.assets.find("runner").unwrap();

        let t = ctx.world.create_terrain(128, 72, Vec2::ZERO, 10);
        t.generate_materials(|x, y| {
            if y >= 56 {
                Some(([90, 88, 96, 255], Material::Rock))
            } else if (50..80).contains(&x) && (36..56).contains(&y) {
                Some(([140, 96, 52, 255], Material::Rock))
            } else {
                None
            }
        });

        ctx.gfx.particles.set_kind(
            0,
            ParticleKind { gravity: 0.06, bounce: 0.4, emissive: 1.4, fade_ticks: 20.0, collide: true, layer: 20, ..Default::default() },
        );

        let tag = ctx.actors.tag("runner");
        let runner = ctx
            .sim
            .actors
            .spawn(Actor {
                sheet: Some(sheet),
                anim: ctx.assets.sheet(sheet).all(),
                tags: tag,
                half_width: 4.0,
                height: 8.0,
                ..Actor::at(Vec2::new(24.0, 48.0))
            })
            .expect("spawn runner");

        BugScene { score: 0, runner, digs: 0, deferred_bug: None }
    }
}

impl Game for BugScene {

    fn update(&mut self, ctx: &mut Ctx) {
        self.score += 1;
        let dir = ctx.input.axis(Key::A, Key::D);
        let jump = ctx.input.key_pressed(Key::Space);
        let dig = ctx.input.key_pressed(Key::J);
        let mut dig_at = None;
        if let Some(a) = ctx.actors.get_mut(self.runner) {
            a.vel.x = dir * 1.2;
            if jump && a.on_ground {
                a.vel.y = -2.5;
            }
            if dig {
                dig_at = Some(a.pos + Vec2::new(8.0, -4.0));
            }
        }
        if let Some(at) = dig_at {
            self.digs += 1;
            ctx.carve(at, 5.0, Some(0));
            ctx.burst(at, 8, 1.4, [255, 190, 80], 0, 30.0);
        }
        if let Some(path) = self.deferred_bug.take() {
            ctx.save_bug_report_to(path);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let dto = BugSceneDto {
            score: self.score,
            runner: self.runner.to_number(),
            digs: self.digs,
        };
        Ok(Some(to_json(&dto)?))
    }

    fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
        let dto: BugSceneDto = from_json(bytes)?;
        self.score = dto.score;
        self.runner = ActorId::from_number(dto.runner);
        self.digs = dto.digs;
        Ok(())
    }
}

fn scene_cfg(seed: u64, version: &str) -> Config {
    let mut cfg = Config::new("bug-report-test");
    cfg.seed = seed;
    cfg.save_version = version.into();
    cfg.gfx = GfxConfig {
        virtual_size: (128, 72),
        guard: 8,
        max_sprites: 128,
        max_particles: 1024,
        ..Default::default()
    };
    cfg
}

fn drive_scene(h: &mut HeadlessGame<BugScene>, tick: u64) {
    let phase = (tick / 50) % 2;
    h.engine.input.set_key(Key::D, phase == 0);
    h.engine.input.set_key(Key::A, phase == 1);
    h.engine.input.set_key(Key::Space, tick % 41 == 5);
    h.engine.input.set_key(Key::J, tick % 29 == 10);
}

#[test]
fn f4_hotkey_and_api_bug_report_replays_to_exact_state_hash() {
    let dir = temp_dir("f4_and_api");
    let mut h = HeadlessGame::new(&scene_cfg(77, "scene-v3"), 1, BugScene::init).unwrap();
    h.engine.bugs.dir = dir.clone();
    h.engine.keep_bugs(5); // 300 ticks -> checkpoint interval 150 ticks
    assert_eq!(h.engine.bugs_kept(), 5);
    assert_eq!(h.engine.bugs.keys, Some(BugKeys { save: Key::F4 }));

    // Trigger non-destructive diagnostic errors across subsystems so we verify BugDiagnostics
    // captures them without clearing the user's error sinks.
    let bad_obj = MapObject {
        id: 7,
        name: "broken_spawn".into(),
        class: "spawn".into(),
        layer: 10,
        props: vec![("sheet".into(), Prop::Text("missing_sheet_xyz".into()))],
        ..Default::default()
    };
    let _ = h.engine.ctx().spawn_object(&bad_obj);
    assert!(!h.engine.assets.errors().is_empty(), "asset error recorded");

    let _ = h.engine.renderer.custom_pass_wgsl("broken_bug_pass.wgsl", "this is not valid wgsl !!!", Stage::AfterQuantize, &[]);
    assert!(!h.engine.renderer.shader_errors().is_empty(), "shader error recorded");

    std::fs::create_dir_all(&dir).unwrap();
    let bad_tuning = dir.join("bad_tuning.json");
    std::fs::write(&bad_tuning, "{ not valid json").unwrap();
    h.engine.load_tuning(&bad_tuning);
    assert!(!h.engine.tuning.errors().is_empty(), "tuning error recorded");

    #[cfg(feature = "lua")]
    {
        if let Some(id) = h.engine.ctx().spawn_scripted("missing_behaviour_xyz", Actor::at(Vec2::new(10.0, 10.0))) {
            h.engine.actors.despawn(id);
        }
        assert!(!h.engine.scripts.errors().is_empty(), "script error recorded");
    }

    // Run 380 ticks (past 2 rolling checkpoints at 150 and 300), recording state_hash at every tick.
    let mut hashes: HashMap<u64, (u64, u64, u32)> = HashMap::new();
    for tick in 0..380u64 {
        drive_scene(&mut h, tick);
        h.step();
        let played = h.engine.time.played();
        hashes.insert(played, (h.engine.state_hash(), h.engine.game.score, h.engine.game.digs));
    }
    assert!(h.engine.checkpoint_count() >= 1, "at least one rolling checkpoint must have completed");

    // 1. Trigger via F4 hotkey on tick 380 (advance reads F4 before running tick 380 -> captures at played 380).
    let expected_f4_trigger = h.engine.time.played();
    h.engine.input.set_key(Key::F4, true);
    drive_scene(&mut h, 380);
    h.step();
    h.engine.input.set_key(Key::F4, false);
    hashes.insert(h.engine.time.played(), (h.engine.state_hash(), h.engine.game.score, h.engine.game.digs));

    let f4_path = dir.join("bug-001.vlbug");
    assert!(f4_path.exists(), "F4 hotkey must create bugs/bug-001.vlbug");
    assert!(h.engine.bug_message().starts_with("BUG SAVED:"), "unexpected bug_message: {}", h.engine.bug_message());
    assert_eq!(h.engine.last_bug_report(), Some(&Ok(f4_path.clone())));

    // Diagnostics capture must be non-destructive: live error sinks still hold their errors!
    assert!(!h.engine.assets.errors().is_empty(), "asset error sink must not be cleared");
    assert!(!h.engine.renderer.shader_errors().is_empty(), "shader error sink must not be cleared");
    assert!(!h.engine.tuning.errors().is_empty(), "tuning error sink must not be cleared");
    #[cfg(feature = "lua")]
    assert!(!h.engine.scripts.errors().is_empty(), "script error sink must not be cleared");

    // Verify fast peek_header and full BugReport::load on the F4 report.
    let hdr = peek_header(&f4_path).expect("peek_header on .vlbug");
    assert_eq!(hdr.kind, SaveKind::BugReport);
    assert!(hdr.is_bug_report());
    assert!(hdr.has_gpu());
    assert!(hdr.has_game_state());
    assert_eq!(hdr.game_version, "scene-v3");

    let report = BugReport::load(&f4_path).expect("BugReport::load must succeed");
    assert_eq!(report.header, hdr);
    let inspected = voidlith::save::inspect_save_file(&f4_path).expect("pure-CPU inspect_save_file on engine .vlbug");
    assert_eq!(inspected.header, report.header);
    assert_eq!(inspected.diagnostics.as_ref(), Some(&report.diagnostics));
    assert_eq!(inspected.meta.actor_count, report.checkpoint.cpu.actors.slots.iter().filter(|(_, a)| a.is_some()).count());
    assert_eq!(inspected.meta.terrain_size, Some((128, 72)));
    assert_eq!(inspected.input.as_ref().map(|i| (i.start_tick, i.end_tick, i.frames)), Some((report.input.start_tick(), report.input.end_tick(), report.input.len())));
    assert_eq!(report.diagnostics.engine_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(report.diagnostics.game_version, "scene-v3");
    assert_eq!(report.diagnostics.os, std::env::consts::OS);
    assert_eq!(report.diagnostics.arch, std::env::consts::ARCH);
    assert!(!report.diagnostics.adapter_name.is_empty(), "adapter_name must be populated");
    assert_eq!(report.diagnostics.adapter_name, h.engine.renderer.adapter_name());
    assert_eq!(report.diagnostics.trigger_played, expected_f4_trigger);
    assert!(report.diagnostics.checkpoint_played < expected_f4_trigger, "expected rolling checkpoint before trigger");
    assert!(!report.input.is_empty(), "trailing input log must cover checkpoint..trigger");
    assert_eq!(report.input.start_tick(), report.diagnostics.checkpoint_played);
    assert_eq!(report.input.end_tick(), report.diagnostics.trigger_played);
    assert!(!report.diagnostics.asset_errors.is_empty());
    assert!(!report.diagnostics.shader_errors.is_empty());
    assert!(!report.diagnostics.tuning_errors.is_empty());
    #[cfg(feature = "lua")]
    assert!(!report.diagnostics.script_errors.is_empty());

    // Step tick-by-tick in a fresh engine with time controls enabled, verifying EXACT state_hash at EVERY tick!
    let mut fresh = HeadlessGame::new(&scene_cfg(999, "scene-v3"), 1, BugScene::init).unwrap();
    fresh.engine.enable_time_controls(600);
    fresh.engine.load_bug_report(&report).expect("load_bug_report must succeed");

    let cp_played = report.diagnostics.checkpoint_played;
    assert_eq!(fresh.engine.time.played(), cp_played);
    assert_eq!((fresh.engine.state_hash(), fresh.engine.game.score, fresh.engine.game.digs), hashes[&cp_played]);
    assert!(fresh.engine.playing_input());
    assert!(fresh.engine.replaying());

    let mut replayed_ticks = 0u64;
    while fresh.engine.playing_input() {
        fresh.step();
        replayed_ticks += 1;
        let p = fresh.engine.time.played();
        assert_eq!(
            (fresh.engine.state_hash(), fresh.engine.game.score, fresh.engine.game.digs),
            hashes[&p],
            "bug replay diverged at played tick {p}"
        );
    }
    assert_eq!(replayed_ticks, expected_f4_trigger - cp_played);
    assert_eq!(fresh.engine.time.played(), expected_f4_trigger);
    assert!(fresh.engine.timeline.controls.paused, "time controls must auto-pause at trigger tick");
    assert!(!fresh.engine.replaying());

    // Stepping once more while paused must stay frozen at trigger_played!
    fresh.step();
    assert_eq!(fresh.engine.time.played(), expected_f4_trigger);

    // 2. Also verify direct API `save_bug_report` + `replay_bug_report` (and deferred `ctx.save_bug_report_to`).
    for tick in 381..410u64 {
        drive_scene(&mut h, tick);
        h.step();
        hashes.insert(h.engine.time.played(), (h.engine.state_hash(), h.engine.game.score, h.engine.game.digs));
    }
    let api_path = dir.join("custom_api.vlbug");
    let saved_path = h.engine.save_bug_report(&api_path).expect("save_bug_report");
    assert_eq!(saved_path, api_path);
    let api_report = BugReport::load(&api_path).expect("BugReport::load on api report");
    assert_eq!(api_report.diagnostics.trigger_played, 410);

    let mut fresh2 = HeadlessGame::new(&scene_cfg(1234, "scene-v3"), 1, BugScene::init).unwrap();
    let landed = fresh2.engine.replay_bug_report(&api_report).expect("replay_bug_report");
    assert_eq!(landed, 410);
    assert_eq!((fresh2.engine.state_hash(), fresh2.engine.game.score, fresh2.engine.game.digs), hashes[&410]);
    // With time controls OFF, finishing bug replay must NOT leave `controls.paused` stuck true
    // or stall `advance` accumulator catch-up!
    assert!(!fresh2.engine.timeline.controls.paused, "replay without time controls must not stay paused");
    fresh2.engine.advance(2.5 / 60.0);
    assert_eq!(fresh2.engine.time.played(), 412, "advance must run multi-tick catch-up after replay without time controls");

    let deferred_path = dir.join("deferred_ctx.vlbug");
    h.engine.game.deferred_bug = Some(deferred_path.clone());
    drive_scene(&mut h, 410);
    h.step();
    assert!(deferred_path.exists(), "ctx.save_bug_report_to must write at tick end");
    assert_eq!(peek_header(&deferred_path).unwrap().kind, SaveKind::BugReport);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bug_report_without_rolling_checkpoints_captures_immediate_snapshot() {
    let dir = temp_dir("immediate");
    let mut h = HeadlessGame::new(&scene_cfg(19, "imm-v1"), 1, BugScene::init).unwrap();
    h.engine.bugs.dir = dir.clone();
    assert_eq!(h.engine.bugs_kept(), 0);
    assert_eq!(h.engine.checkpoint_count(), 0);

    for tick in 0..45u64 {
        drive_scene(&mut h, tick);
        h.step();
    }

    // Pressing F4 while keep_bugs is off must do nothing (zero surprise bugs/ folders, rule R9).
    h.engine.input.set_key(Key::F4, true);
    h.step();
    h.engine.input.set_key(Key::F4, false);
    assert!(!dir.exists(), "F4 must not write files when keep_bugs is off");

    // Direct save_bug_report still works by capturing an immediate WorldSave with empty trailing InputLog.
    let path = dir.join("immediate.vlbug");
    h.engine.save_bug_report(&path).expect("direct save_bug_report works with keep_bugs off");
    let expected_played = h.engine.time.played();
    let expected_hash = h.engine.state_hash();
    let expected_score = h.engine.game.score;

    let report = BugReport::load(&path).expect("BugReport::load");
    assert!(report.input.is_empty(), "immediate fallback report must have empty trailing input");
    assert_eq!(report.diagnostics.checkpoint_played, expected_played);
    assert_eq!(report.diagnostics.trigger_played, expected_played);
    assert!(report.checkpoint.has_gpu());

    let mut fresh = HeadlessGame::new(&scene_cfg(888, "imm-v1"), 1, BugScene::init).unwrap();
    fresh.engine.enable_time_controls(120);
    let landed = fresh.engine.replay_bug_report(&report).expect("replay_bug_report");
    assert_eq!(landed, expected_played);
    assert_eq!(fresh.engine.state_hash(), expected_hash);
    assert_eq!(fresh.engine.game.score, expected_score);
    assert!(fresh.engine.timeline.controls.paused, "immediate bug report pauses at snapshot when time controls are on");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "lua")]
#[test]
fn reference_game_pause_save_and_title_continue_roundtrip() {
    let dir = temp_dir("game_save_continue");
    let save_path = dir.join("slot1.vlsave");

    let mut h = game::headless_with_save(&save_path).unwrap();
    assert_eq!(h.engine.game.phase, game::Phase::Title);
    assert!(!h.engine.game.has_save, "no save file exists yet");

    // Play the reference game until the hero has dug rubble and moved well into room 0.
    let mut bot = game::Bot::default();
    let hero = game::start(&mut h).unwrap();
    let mut ticks = 0u32;
    while ticks < 2400 {
        let pos = bot.drive(&mut h).unwrap();
        h.step();
        ticks += 1;
        if bot.digs >= 3 && pos.x > 290.0 {
            break;
        }
    }
    assert!(bot.digs >= 3, "hero should have dug rubble before saving");
    for key in [Key::A, Key::D, Key::J, Key::K, Key::Space] {
        h.engine.input.set_key(key, false);
    }

    // Open pause menu (Escape), wait for dim, navigate Down once to "Save" (index 1), confirm (Enter).
    h.engine.input.set_key(Key::Escape, true);
    h.step();
    h.engine.input.set_key(Key::Escape, false);
    for _ in 0..game::PAUSE_TICKS + 2 {
        h.step();
    }
    assert!(h.engine.game.pause.is_some());
    assert_eq!(h.engine.game.pause_menu.focus(), 0);

    h.engine.input.set_key(Key::Down, true);
    h.step();
    h.engine.input.set_key(Key::Down, false);
    assert_eq!(h.engine.game.pause_menu.focus(), 1, "index 1 must be Save");

    h.engine.input.set_key(Key::Enter, true);
    h.step();
    h.engine.input.set_key(Key::Enter, false);

    assert!(save_path.exists(), "pause-menu Save must write .vlsave file");
    let hdr = peek_header(&save_path).expect("peek_header on saved game");
    assert_eq!(hdr.kind, SaveKind::WorldSave);
    assert_eq!(hdr.game_version, game::SAVE_VERSION);
    assert!(hdr.has_gpu());
    assert!(hdr.has_game_state());

    let saved_engine_hash = h.engine.state_hash();
    let saved_game_hash = game::state_hash(&h);
    let saved_room = h.engine.game.room;
    let saved_player = h.engine.game.player;
    let saved_health = h.engine.game.health;
    let saved_hero_pos = h.engine.actors.get(hero).unwrap().pos;

    // Next tick shows "Saved" confirmation notice on the pause screen.
    h.step();
    assert_eq!(h.engine.game.save_notice, "Saved");

    // Start a fresh reference game pointed at the same save file: title screen must detect it!
    let mut fresh = game::headless_with_save(&save_path).unwrap();
    assert_eq!(fresh.engine.game.phase, game::Phase::Title);
    assert!(fresh.engine.game.has_save, "title screen must detect existing save via peek_header");
    assert_eq!(fresh.engine.game.title_menu.focus(), 0, "Continue must be highlighted by default");

    // Verify Down -> New game (1) and Up -> Continue (0) work without Key::Up accidentally starting play.
    fresh.engine.input.set_key(Key::Down, true);
    fresh.step();
    fresh.engine.input.set_key(Key::Down, false);
    assert_eq!(fresh.engine.game.title_menu.focus(), 1);
    assert_eq!(fresh.engine.game.phase, game::Phase::Title);

    fresh.engine.input.set_key(Key::Up, true);
    fresh.step();
    fresh.engine.input.set_key(Key::Up, false);
    assert_eq!(fresh.engine.game.title_menu.focus(), 0);
    assert_eq!(fresh.engine.game.phase, game::Phase::Title);

    // Confirm "Continue" (Enter): deferred ctx.load_game restores the saved world at tick end.
    fresh.engine.input.set_key(Key::Enter, true);
    fresh.step();
    fresh.engine.input.set_key(Key::Enter, false);

    assert_eq!(fresh.engine.game.phase, game::Phase::Play);
    assert_eq!(fresh.engine.game.room, saved_room);
    assert_eq!(fresh.engine.game.player, saved_player);
    assert_eq!(fresh.engine.game.health, saved_health);
    assert_eq!(fresh.engine.actors.get(saved_player.unwrap()).unwrap().pos, saved_hero_pos);
    assert_eq!(fresh.engine.state_hash(), saved_engine_hash, "engine state_hash must match after Continue");
    assert_eq!(game::state_hash(&fresh), saved_game_hash, "game state_hash must match after Continue");

    // Closing the pause menu resumes gameplay cleanly.
    fresh.engine.input.set_key(Key::Escape, true);
    fresh.step();
    fresh.engine.input.set_key(Key::Escape, false);
    for _ in 0..game::PAUSE_TICKS + 4 {
        fresh.step();
    }
    assert!(fresh.engine.game.pause.is_none(), "Escape must close pause menu after Continue");
    assert!(!fresh.engine.time.world_paused());
    assert!(fresh.engine.game.last_error.is_empty(), "{}", fresh.engine.game.last_error);

    // Also verify reference-game `.vlbug` capture + `replay_bug_headless` round-trip!
    // (`Cave`'s slimes/bats use `run` coroutines which restart from the top on WorldSave load per
    // SPEC.md §15.2, so we verify exact trigger tick arrival and deterministic repeatability across
    // two independent replays, plus immediate-snapshot exact hash parity.)
    fresh.engine.bugs.dir = dir.join("bugs");
    fresh.engine.keep_bugs(4);
    for _ in 0..220 {
        bot.drive(&mut fresh).unwrap();
        fresh.step();
    }
    let bug_expected_played = fresh.engine.time.played();
    let bug_path = dir.join("cave_bug.vlbug");
    fresh.engine.save_bug_report(&bug_path).expect("save Cave bug report");
    let cave_report = BugReport::load(&bug_path).expect("load Cave bug report");
    assert!(!cave_report.input.is_empty(), "Cave bug report must carry trailing input from rolling checkpoint");
    let (replayed_played_1, replayed_hash_1) = game::replay_bug_headless(&cave_report).expect("replay_bug_headless #1");
    let (replayed_played_2, replayed_hash_2) = game::replay_bug_headless(&cave_report).expect("replay_bug_headless #2");
    assert_eq!(replayed_played_1, bug_expected_played);
    assert_eq!(replayed_played_2, bug_expected_played);
    assert_eq!(replayed_hash_1, replayed_hash_2, "two bug replays must be bit-identical");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_rebug_refused_atomically() {
    let dir = temp_dir("corrupt");
    std::fs::create_dir_all(&dir).unwrap();

    let mut h = HeadlessGame::new(&scene_cfg(55, "corrupt-v1"), 1, BugScene::init).unwrap();
    for tick in 0..40u64 {
        drive_scene(&mut h, tick);
        h.step();
    }

    // 1. Passing a `.vlsave` world save file to BugReport::load must fail cleanly.
    let resave_path = dir.join("world.vlsave");
    h.engine.save_game(&resave_path).expect("save_game");
    let resave_err = BugReport::load(&resave_path).expect_err(".vlsave passed to BugReport::load must fail");
    assert!(resave_err.contains("wrong save container kind"), "unexpected error: {resave_err}");

    // 2. Capture a valid `.vlbug` and corrupt it in several ways.
    let bug_path = dir.join("valid.vlbug");
    h.engine.save_bug_report(&bug_path).expect("save_bug_report");
    let valid_bytes = std::fs::read(&bug_path).unwrap();

    // Truncated .vlbug
    let trunc_path = dir.join("truncated.vlbug");
    std::fs::write(&trunc_path, &valid_bytes[..valid_bytes.len() / 2]).unwrap();
    assert!(BugReport::load(&trunc_path).is_err(), "truncated .vlbug must fail");

    // CRC-corrupted .vlbug (flip a bit in the compressed payload)
    let mut crc_bad = valid_bytes.clone();
    let last = crc_bad.len() - 1;
    crc_bad[last] ^= 0x80;
    let crc_path = dir.join("crc_bad.vlbug");
    std::fs::write(&crc_path, &crc_bad).unwrap();
    let crc_err = BugReport::load(&crc_path).expect_err("CRC-corrupted .vlbug must fail");
    assert!(crc_err.contains("CRC32"), "expected CRC32 error, got: {crc_err}");

    // Container with VLBG magic but missing required INPT / DIAG sections
    let save = h.engine.save_world().expect("save_world");
    let missing_sections = encode_container(SaveKind::BugReport, &save, &[]).expect("encode bare VLBG");
    let miss_err = BugReport::from_bytes(&missing_sections).expect_err("missing INPT/DIAG must fail");
    assert!(miss_err.contains("INPT"), "expected missing INPT error, got: {miss_err}");

    // 3. Inconsistent BugReport passed to Engine::load_bug_report must fail atomically (rule R10).
    for tick in 40..60u64 {
        drive_scene(&mut h, tick);
        h.step();
    }
    let live_tick = h.engine.time.tick;
    let live_hash = h.engine.state_hash();
    let live_score = h.engine.game.score;

    let mut bad_report = BugReport::load(&bug_path).expect("load valid bug report");
    bad_report.checkpoint.format_version = 999;
    let load_err = h.engine.load_bug_report(&bad_report).expect_err("bad format_version must fail load_bug_report");
    assert!(!load_err.is_empty());
    assert_eq!(h.engine.time.tick, live_tick, "live tick must be untouched on failed load_bug_report");
    assert_eq!(h.engine.state_hash(), live_hash, "live state_hash must be untouched on failed load_bug_report");
    assert_eq!(h.engine.game.score, live_score, "live game state must be untouched on failed load_bug_report");

    let _ = std::fs::remove_dir_all(&dir);
}
