#![cfg(feature = "save")]

use voidlith_sim::input::{Input, InputLog, Key};
use voidlith_sim::save_container::{
    BugDiagnostics, FLAG_BUG_REPORT, FLAG_HAS_GAME_STATE, SAVE_FORMAT_VERSION, SaveKind, TAG_DIAG, TAG_GAME, TAG_INPT, TAG_META, TAG_TERR, encode_raw_container, inspect_save_bytes,
    inspect_save_file, peek_header, peek_header_bytes,
};
use serde_json::json;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn sample_meta(tick: u64, played: u64, has_game_state: bool) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "time": {
            "tick": tick,
            "played": played,
            "world": tick,
            "tick_rate": 60,
            "scale": 1.0,
            "hitstop": 0,
            "world_paused": false,
            "rewinding": false,
            "rewind_speed": 1,
            "bubbles": []
        },
        "rng_state": 987654321u64,
        "actors": {
            "slots": [
                [1, { "pos": [10.0, 20.0] }],
                [2, null],
                [1, { "pos": [30.0, 40.0] }]
            ]
        },
        "scripts": null,
        "lights": {
            "slots": [
                { "generation": 1, "light": { "pos": [16.0, 16.0] } },
                { "generation": 1, "light": null }
            ]
        },
        "level": {
            "path": "assets/room1.tmj",
            "entry": "door_west"
        },
        "solids": {
            "slots": [
                { "generation": 1, "solid": { "pos": [0, 0] } }
            ],
            "free": [],
            "crushes": [],
            "mask_words": 0,
            "pixel_count": 0
        },
        "terrain": {
            "meta": { "size": [128, 72] },
            "has_back_pixels": false
        },
        "tilemaps": [
            { "index": 0, "size": [16, 9] }
        ],
        "gpu": null,
        "has_game_state": has_game_state
    }))
    .unwrap()
}

#[test]
fn inspects_real_engine_format5_resave_fixture_pure_cpu() {
    let fixture = repo_root().join("tests/assets/saves/format5.vlsave");
    let header = peek_header(&fixture).expect("peek_header on format5.vlsave");
    assert_eq!(header.kind, SaveKind::WorldSave);
    assert_eq!(header.format_version, 5);

    let info = inspect_save_file(&fixture).expect("inspect_save_file on format5.vlsave");
    assert_eq!(info.header, header);
    assert_eq!(info.meta.tick, header.tick);
    assert_eq!(info.meta.played, header.played);
    assert_eq!(info.meta.tick_rate, 60);
    assert!(info.sections.iter().any(|s| s.tag == "META" && s.bytes > 0));
    assert!(info.file_bytes > 0 && info.compressed_bytes > 0 && info.decompressed_bytes > 0);
    assert!(info.input.is_none());
    assert!(info.diagnostics.is_none());
}

#[test]
fn inspects_world_save_sections_and_meta_summary() {
    let meta = sample_meta(120, 145, true);
    let game_bytes = br#"{"score":42}"#;
    let terr_bytes = vec![0u8; 64];
    let bytes = encode_raw_container(
        SaveKind::WorldSave,
        SAVE_FORMAT_VERSION,
        FLAG_HAS_GAME_STATE,
        120,
        145,
        "1.2.0",
        &[(TAG_META, &meta), (TAG_GAME, game_bytes), (TAG_TERR, &terr_bytes)],
    )
    .expect("encode world save");

    let header = peek_header_bytes(&bytes).expect("peek_header_bytes");
    assert_eq!(header.kind, SaveKind::WorldSave);
    assert_eq!(header.game_version, "1.2.0");
    assert!(header.has_game_state() && !header.has_gpu() && !header.is_bug_report());

    let info = inspect_save_bytes(&bytes).expect("inspect_save_bytes");
    assert_eq!(info.header, header);
    assert_eq!(info.file_bytes, bytes.len());
    assert_eq!(info.meta.tick, 120);
    assert_eq!(info.meta.played, 145);
    assert_eq!(info.meta.tick_rate, 60);
    assert_eq!(info.meta.rng_state, 987654321);
    assert_eq!(info.meta.level_path.as_deref(), Some("assets/room1.tmj"));
    assert_eq!(info.meta.level_entry.as_deref(), Some("door_west"));
    assert_eq!(info.meta.actor_count, 2);
    assert_eq!(info.meta.light_count, 1);
    assert_eq!(info.meta.solid_count, 1);
    assert_eq!(info.meta.tilemap_count, 1);
    assert!(info.meta.has_terrain);
    assert_eq!(info.meta.terrain_size, Some((128, 72)));
    assert!(info.meta.has_game_state);
    assert!(!info.meta.has_gpu);
    assert_eq!(info.sections.len(), 3);
    assert_eq!(info.sections[0].tag, "META");
    assert_eq!(info.sections[1].tag, "GAME");
    assert_eq!(info.sections[1].bytes, game_bytes.len());
    assert_eq!(info.sections[2].tag, "TERR");
    assert_eq!(info.sections[2].bytes, terr_bytes.len());
}

fn sample_diag() -> BugDiagnostics {
    BugDiagnostics {
        engine_version: "0.1.0".into(),
        game_version: "2.0".into(),
        os: "linux".into(),
        arch: "x86_64".into(),
        adapter_name: "Test GPU".into(),
        checkpoint_tick: 60,
        checkpoint_played: 60,
        trigger_tick: 75,
        trigger_played: 75,
        asset_errors: vec!["missing hero.png".into()],
        script_errors: vec!["slime.luau:3: nil index".into()],
        tuning_errors: vec![],
        shader_errors: vec!["glow.wgsl:9: unknown ident".into()],
        panic: None,
        input_error: None,
    }
}

fn bug_report(inpt: &[u8], diag: &BugDiagnostics) -> Vec<u8> {
    let (meta, diag_bytes) = (sample_meta(60, 60, false), serde_json::to_vec(diag).unwrap());
    encode_raw_container(SaveKind::BugReport, SAVE_FORMAT_VERSION, FLAG_BUG_REPORT, 60, 60, "2.0", &[(TAG_META, &meta), (TAG_INPT, inpt), (TAG_DIAG, &diag_bytes)]).expect("encode bug report")
}

#[test]
fn a_bug_report_from_before_players_says_to_record_it_again() {
    let mut old = b"VLINPUT1".to_vec();
    old.extend(88u32.to_le_bytes());
    old.extend(1u32.to_le_bytes());
    for n in [60u64, 4242, 15] {
        old.extend(n.to_le_bytes());
    }
    old.extend(15u32.to_le_bytes());
    old.extend([0; 88]);
    assert_eq!(
        inspect_save_bytes(&bug_report(&old, &sample_diag())).unwrap_err(),
        "bug report input log cannot be played: not an input log this engine can play: it was recorded before players were told apart (VLINPUT1); record it again"
    );
    let damaged = &InputLog::with_capacity(0).to_bytes()[..20];
    assert_eq!(inspect_save_bytes(&bug_report(damaged, &sample_diag())).unwrap_err(), "bug report input log cannot be played: not an input log: it ends in the middle of its header");
}

#[test]
fn inspects_rebug_container_with_diagnostics_and_input_log() {
    let mut log = InputLog::with_capacity(64);
    let mut input = Input::default();
    input.set_key(Key::D, true);
    input.begin_tick();
    let frame = input.frame();
    for tick in 60..75 {
        log.record(tick, 4242, frame);
    }
    let diag = sample_diag();
    let bytes = bug_report(&log.to_bytes(), &diag);

    let info = inspect_save_bytes(&bytes).expect("inspect bug report");
    assert_eq!(info.header.kind, SaveKind::BugReport);
    assert!(info.header.is_bug_report());
    let inpt = info.input.expect("input summary");
    assert_eq!(inpt.start_tick, 60);
    assert_eq!(inpt.end_tick, 75);
    assert_eq!(inpt.frames, 15);
    assert_eq!(inpt.seed, Some(4242));
    assert_eq!(info.diagnostics.as_ref(), Some(&diag));
}

#[test]
fn rejects_corrupt_truncated_and_inconsistent_containers_cleanly() {
    assert!(inspect_save_bytes(b"NOPE").is_err(), "bad magic");
    assert!(inspect_save_bytes(b"VLSV\x06\x00").is_err(), "truncated header");

    let meta = sample_meta(10, 10, false);
    let valid = encode_raw_container(SaveKind::WorldSave, SAVE_FORMAT_VERSION, 0, 10, 10, "1", &[(TAG_META, &meta)]).unwrap();

    // Flip a byte in the compressed payload -> CRC32 mismatch.
    let mut bad_crc = valid.clone();
    let last = bad_crc.len() - 1;
    bad_crc[last] ^= 0xff;
    let err = inspect_save_bytes(&bad_crc).unwrap_err();
    assert!(err.contains("CRC32"), "expected CRC32 error, got: {err}");

    // Truncated payload.
    assert!(inspect_save_bytes(&valid[..valid.len() - 4]).is_err());

    // Unsupported format version.
    let future = encode_raw_container(SaveKind::WorldSave, 99, 0, 10, 10, "1", &[(TAG_META, &meta)]).unwrap();
    let err = inspect_save_bytes(&future).unwrap_err();
    assert!(err.contains("version"), "expected version error, got: {err}");

    // Bug report missing INPT/DIAG sections.
    let missing_bug_secs = encode_raw_container(SaveKind::BugReport, SAVE_FORMAT_VERSION, FLAG_BUG_REPORT, 10, 10, "1", &[(TAG_META, &meta)]).unwrap();
    assert!(inspect_save_bytes(&missing_bug_secs).is_err());

    // Header clock disagrees with META clock.
    let bad_clock = encode_raw_container(SaveKind::WorldSave, SAVE_FORMAT_VERSION, 0, 999, 10, "1", &[(TAG_META, &meta)]).unwrap();
    assert!(inspect_save_bytes(&bad_clock).is_err());
}
