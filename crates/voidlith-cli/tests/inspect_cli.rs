//! Black-box CLI subprocess tests for `voidlith inspect <file> [--json]`.

use voidlith_sim::input::{Input, InputLog, Key};
use voidlith_sim::save_container::{BugDiagnostics, FLAG_BUG_REPORT, FLAG_HAS_GAME_STATE, SAVE_FORMAT_VERSION, SaveKind, TAG_DIAG, TAG_GAME, TAG_INPT, TAG_META, encode_raw_container};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-inspect-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voidlith")).args(args).output().expect("spawn voidlith")
}

fn sample_meta(tick: u64, played: u64, has_game_state: bool) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "time": { "tick": tick, "played": played, "world": tick, "tick_rate": 60, "scale": 1.0, "hitstop": 0, "world_paused": false, "rewinding": false, "rewind_speed": 1, "bubbles": [] },
        "rng_state": 777u64,
        "actors": { "slots": [[1, { "pos": [4.0, 8.0] }]] },
        "scripts": null,
        "lights": { "slots": [] },
        "level": { "path": "assets/level1.tmj", "entry": "spawn" },
        "terrain": null,
        "tilemaps": [],
        "gpu": null,
        "has_game_state": has_game_state
    }))
    .unwrap()
}

#[test]
fn inspect_real_resave_fixture_human_and_json() {
    let fixture = repo_root().join("tests/assets/saves/format5.vlsave");
    let fixture_str = fixture.to_str().unwrap();

    let human = run_cli(&["inspect", fixture_str]);
    assert!(human.status.success(), "stderr: {}", String::from_utf8_lossy(&human.stderr));
    let out = String::from_utf8_lossy(&human.stdout);
    assert!(out.contains("world save (.vlsave)"), "stdout: {out}");
    assert!(out.contains("META"), "stdout: {out}");

    let json_out = run_cli(&["inspect", fixture_str, "--json"]);
    assert!(json_out.status.success(), "stderr: {}", String::from_utf8_lossy(&json_out.stderr));
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["command"], "inspect");
    assert_eq!(val["inspection"]["header"]["kind"], "world_save");
    assert_eq!(val["inspection"]["header"]["format_version"], 5);
    assert!(val["inspection"]["sections"].as_array().unwrap().iter().any(|s| s["tag"] == "META"));
}

#[test]
fn inspect_rebug_reports_diagnostics_and_input_summary() {
    let dir = temp_dir("vlbug");
    let bug_path = dir.join("crash.vlbug");

    let meta = sample_meta(40, 40, true);
    let mut log = InputLog::with_capacity(32);
    let mut input = Input::default();
    input.set_key(Key::Space, true);
    input.begin_tick();
    let frame = input.frame();
    for t in 40..52 {
        log.record(t, 1234, frame);
    }
    let inpt_bytes = log.to_bytes();
    let diag = BugDiagnostics {
        engine_version: "0.1.0".into(),
        game_version: "0.9".into(),
        os: "linux".into(),
        arch: "x86_64".into(),
        adapter_name: "DummyAdapter".into(),
        checkpoint_tick: 40,
        checkpoint_played: 40,
        trigger_tick: 52,
        trigger_played: 52,
        asset_errors: vec!["missing boss.png".into()],
        script_errors: vec![],
        tuning_errors: vec!["bad bloom value".into()],
        shader_errors: vec![],
        panic: Some("panicked at src/lib.rs:12:9:\nthe boss has no arena".into()),
        input_error: Some("the input log is full at 4628197 ticks (21.4 hours at 60 a second) and records no tick from 4628197 on".into()),
    };
    let diag_bytes = serde_json::to_vec(&diag).unwrap();
    let bytes = encode_raw_container(
        SaveKind::BugReport,
        SAVE_FORMAT_VERSION,
        FLAG_BUG_REPORT | FLAG_HAS_GAME_STATE,
        40,
        40,
        "0.9",
        &[(TAG_META, &meta), (TAG_GAME, b"{}"), (TAG_INPT, &inpt_bytes), (TAG_DIAG, &diag_bytes)],
    )
    .unwrap();
    std::fs::write(&bug_path, bytes).unwrap();
    let path_str = bug_path.to_str().unwrap();

    let human = run_cli(&["inspect", path_str]);
    assert!(human.status.success(), "stderr: {}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("bug report (.vlbug)"), "{text}");
    assert!(text.contains("DummyAdapter"), "{text}");
    assert!(text.contains("missing boss.png"), "{text}");
    assert!(text.contains("bad bloom value"), "{text}");
    assert!(text.contains("assets/level1.tmj"), "{text}");
    assert!(text.contains("Panic:        panicked at src/lib.rs:12:9: the boss has no arena"), "{text}");
    assert!(text.contains("Input:        the input log is full at 4628197 ticks"), "{text}");

    let json_out = run_cli(&["--json", "inspect", path_str]);
    assert!(json_out.status.success(), "stderr: {}", String::from_utf8_lossy(&json_out.stderr));
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["inspection"]["header"]["kind"], "bug_report");
    assert_eq!(val["inspection"]["input"]["start_tick"], 40);
    assert_eq!(val["inspection"]["input"]["end_tick"], 52);
    assert_eq!(val["inspection"]["input"]["frames"], 12);
    assert_eq!(val["inspection"]["diagnostics"]["adapter_name"], "DummyAdapter");
    assert_eq!(val["inspection"]["diagnostics"]["asset_errors"][0], "missing boss.png");
    assert_eq!(val["inspection"]["diagnostics"]["panic"], "panicked at src/lib.rs:12:9:\nthe boss has no arena");
    assert!(val["inspection"]["diagnostics"]["input_error"].as_str().is_some_and(|e| e.starts_with("the input log is full")));
    assert_eq!(val["inspection"]["meta"]["actor_count"], 1);
}

#[test]
fn inspect_corrupt_or_missing_file_exits_nonzero_with_structured_error() {
    let dir = temp_dir("corrupt");
    let bad_path = dir.join("bad.vlbug");
    std::fs::write(&bad_path, b"NOT_A_VALID_SAVE_FILE").unwrap();

    let human = run_cli(&["inspect", bad_path.to_str().unwrap()]);
    assert!(!human.status.success());
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(stderr.contains("error:"), "expected error on stderr, got: {stderr}");

    let json_out = run_cli(&["inspect", bad_path.to_str().unwrap(), "--json"]);
    assert!(!json_out.status.success());
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid error JSON");
    assert_eq!(val["ok"], false);
    assert_eq!(val["command"], "inspect");
    assert!(val["error"].as_str().unwrap().contains("magic"));
}
