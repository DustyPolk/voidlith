//! Pure-CPU seam tests for **Player Prefs** (`voidlith_sim::prefs`, ADR-0015).

use voidlith_sim::input::{Button, Key, MouseButton, PadButton};
use voidlith_sim::prefs::{
    AudioPrefs, ComfortPrefs, PREFS_BAD_FILE, PREFS_FILE, PlayerPrefs, PrefsLoadOutcome, PrefsObject, PrefsValue, WindowMode, WindowPrefs,
};

#[test]
fn button_token_round_trips_keys_mouse_and_pad() {
    let samples = [
        (Button::Key(Key::Space), "key:space"),
        (Button::Key(Key::Escape), "key:escape"),
        (Button::Key(Key::A), "key:a"),
        (Button::Key(Key::Num9), "key:9"),
        (Button::Key(Key::F12), "key:f12"),
        (Button::Key(Key::Delete), "key:delete"),
        (Button::Mouse(MouseButton::Left), "mouse:left"),
        (Button::Mouse(MouseButton::Right), "mouse:right"),
        (Button::Mouse(MouseButton::Middle), "mouse:middle"),
        (Button::Pad(PadButton::South), "pad:south"),
        (Button::Pad(PadButton::L2), "pad:l2"),
        (Button::Pad(PadButton::LeftStick), "pad:left_stick"),
        (Button::Pad(PadButton::DPadRight), "pad:dpad_right"),
    ];
    for (button, expected) in samples {
        assert_eq!(button.to_pref_token(), expected);
        assert_eq!(Button::from_pref_token(expected), Some(button));
        assert_eq!(Button::from_pref_token(&expected.to_ascii_uppercase()), Some(button));
    }
    assert_eq!(Button::from_pref_token("key:esc"), Some(Button::Key(Key::Escape)));
    assert_eq!(Button::from_pref_token("unknown:foo"), None);
    assert_eq!(Button::from_pref_token("key:not_a_key"), None);
}

#[test]
fn player_prefs_json_round_trip_preserves_all_fields_and_game_extension() {
    assert_eq!(PREFS_FILE, "prefs.json");
    assert_eq!(PREFS_BAD_FILE, "prefs.json.bad");

    let mut prefs = PlayerPrefs::default();
    prefs.set_master_volume(0.75);
    prefs.set_music_volume(0.4);
    prefs.set_effects_volume(0.85);
    prefs.set_interface_volume(0.6);
    prefs.set_window_mode(WindowMode::Fullscreen);
    prefs.set_vsync(false);
    prefs.set_language("ja");
    prefs.set_reduce_flashes(true);
    prefs.set_shake_scale(0.35);
    prefs.set_binding("jump", vec![Button::Key(Key::W), Button::Pad(PadButton::South)]);
    prefs.set_binding("attack", vec![Button::Mouse(MouseButton::Left), Button::Pad(PadButton::West)]);
    prefs.set_game("subtitles", true);
    prefs.set_game("minimap_opacity", 0.65_f64);
    prefs.set_game("profile_name", "Ünï 名前");
    let mut nested = PrefsObject::new();
    nested.set("scale", 2_i64);
    prefs.set_game("hud", nested);

    let json = prefs.to_json_pretty();
    let parsed = PlayerPrefs::from_json(&json, WindowPrefs::default()).expect("parse valid prefs JSON");

    assert_eq!(parsed.audio(), AudioPrefs { master: 0.75, music: 0.4, effects: 0.85, interface: 0.6 });
    assert_eq!(parsed.window(), WindowPrefs { mode: WindowMode::Fullscreen, vsync: false });
    assert_eq!(parsed.language(), Some("ja"));
    assert_eq!(parsed.comfort(), ComfortPrefs { reduce_flashes: true, shake_scale: 0.35 });
    assert_eq!(parsed.binding("jump"), Some(&[Button::Key(Key::W), Button::Pad(PadButton::South)][..]));
    assert_eq!(parsed.binding("attack"), Some(&[Button::Mouse(MouseButton::Left), Button::Pad(PadButton::West)][..]));
    assert_eq!(parsed.game().get_bool("subtitles"), Some(true));
    assert_eq!(parsed.game().get_f64("minimap_opacity"), Some(0.65));
    assert_eq!(parsed.game().get_str("profile_name"), Some("Ünï 名前"));
    assert_eq!(parsed.game().get_object("hud").and_then(|h| h.get_i64("scale")), Some(2));
}

#[test]
fn unknown_top_level_json_fields_survive_load_mutation_and_save_losslessly() {
    let raw = r#"{
  "future_schema_version": 99,
  "audio": { "master": 0.5 },
  "custom_top_level": {
    "nested_list": [1, true, null, "hello\nworld"],
    "pi": 3.14159
  },
  "comfort": {
    "reduce_flashes": false,
    "shake_scale": 0.5,
    "hitstop": false
  }
}"#;

    let mut prefs = PlayerPrefs::from_json(raw, WindowPrefs::default()).expect("parse with unknown keys");
    assert_eq!(prefs.audio().master, 0.5);
    assert_eq!(prefs.audio().music, 1.0, "omitted audio bus defaults to 1.0");
    assert_eq!(prefs.comfort().shake_scale, 0.5);

    // Mutate a known field and re-serialize.
    prefs.set_reduce_flashes(true);
    let saved = prefs.to_json_pretty();

    // Parse again with serde_json (dev-dependency) as an independent RFC 8259 oracle.
    let oracle: serde_json::Value = serde_json::from_str(&saved).expect("output must be valid RFC 8259 JSON");
    assert_eq!(oracle["future_schema_version"], serde_json::json!(99));
    assert_eq!(
        oracle["custom_top_level"],
        serde_json::json!({
            "nested_list": [1, true, null, "hello\nworld"],
            "pi": 3.14159
        })
    );
    assert_eq!(oracle["comfort"]["reduce_flashes"], serde_json::json!(true));
    assert_eq!(oracle["comfort"]["shake_scale"], serde_json::json!(0.5));
    // ADR-0015: hitstop must NOT be exposed or emitted as an engine comfort preference.
    assert!(oracle["comfort"].get("hitstop").is_none());

    // Round-trip through PlayerPrefs again preserves the unknown top-level keys.
    let reloaded = PlayerPrefs::from_json(&saved, WindowPrefs::default()).expect("reload saved JSON");
    assert_eq!(reloaded.unknown_fields().get_i64("future_schema_version"), Some(99));
    assert_eq!(
        reloaded
            .unknown_fields()
            .get_object("custom_top_level")
            .and_then(|o| o.get("nested_list")),
        Some(&PrefsValue::Array(vec![
            PrefsValue::Int(1),
            PrefsValue::Bool(true),
            PrefsValue::Null,
            PrefsValue::String("hello\nworld".into()),
        ]))
    );
}

#[test]
fn shake_scale_and_audio_volumes_clamp_to_unit_range_and_reject_non_finite() {
    let mut prefs = PlayerPrefs::default();
    prefs.set_shake_scale(-2.5);
    assert_eq!(prefs.comfort().shake_scale, 0.0);
    prefs.set_shake_scale(4.2);
    assert_eq!(prefs.comfort().shake_scale, 1.0);
    prefs.set_shake_scale(f32::NAN);
    assert_eq!(prefs.comfort().shake_scale, 1.0);
    prefs.set_shake_scale(f32::INFINITY);
    assert_eq!(prefs.comfort().shake_scale, 1.0);

    prefs.set_master_volume(-0.5);
    prefs.set_music_volume(2.5);
    prefs.set_effects_volume(f32::NAN);
    prefs.set_interface_volume(f32::NEG_INFINITY);
    assert_eq!(prefs.audio(), AudioPrefs { master: 0.0, music: 1.0, effects: 1.0, interface: 1.0 });

    let raw = r#"{
        "audio": { "master": -1.0, "music": 3.0, "effects": 0.25, "interface": 1.5 },
        "comfort": { "reduce_flashes": true, "shake_scale": 9.5 }
    }"#;
    let loaded = PlayerPrefs::from_json(raw, WindowPrefs::default()).expect("clamped load");
    assert_eq!(loaded.audio(), AudioPrefs { master: 0.0, music: 1.0, effects: 0.25, interface: 1.0 });
    assert_eq!(loaded.comfort(), ComfortPrefs { reduce_flashes: true, shake_scale: 1.0 });

    let neg = PlayerPrefs::from_json(r#"{ "comfort": { "shake_scale": -0.3 } }"#, WindowPrefs::default()).expect("negative shake_scale");
    assert_eq!(neg.comfort().shake_scale, 0.0);
}

#[test]
fn malformed_bytes_recover_to_defaults_with_bad_backup_and_single_diagnostic() {
    let defaults = WindowPrefs { mode: WindowMode::Fullscreen, vsync: false };

    // Missing file -> defaults with no diagnostic.
    let missing = PlayerPrefs::load_bytes(None, defaults);
    assert!(matches!(missing, PrefsLoadOutcome::Default(_)));
    assert_eq!(missing.prefs().window(), defaults);
    assert!(missing.diagnostic().is_none());

    // Malformed JSON -> defaults, backup bytes preserved verbatim, one diagnostic message.
    let corrupt = b"{ \"audio\": { \"master\": 0.5, broken";
    let recovered = PlayerPrefs::load_bytes(Some(corrupt), defaults);
    match &recovered {
        PrefsLoadOutcome::Recovered { prefs, backup_bytes, diagnostic } => {
            assert_eq!(prefs.window(), defaults);
            assert_eq!(prefs.audio(), AudioPrefs::default());
            assert_eq!(prefs.comfort(), ComfortPrefs::default());
            assert_eq!(backup_bytes.as_slice(), corrupt);
            assert!(diagnostic.contains(PREFS_FILE), "diagnostic should name prefs file: {diagnostic}");
            assert!(diagnostic.contains(PREFS_BAD_FILE), "diagnostic should name backup file: {diagnostic}");
        }
        other => panic!("expected Recovered, got {other:?}"),
    }

    // Valid JSON but wrong root type (array instead of object) -> also recovered cleanly.
    let wrong_root = b"[1, 2, 3]";
    let recovered_arr = PlayerPrefs::load_bytes(Some(wrong_root), defaults);
    assert!(matches!(recovered_arr, PrefsLoadOutcome::Recovered { .. }));

    // Invalid UTF-8 bytes -> also recovered cleanly with exact raw bytes preserved for .bad.
    let bad_utf8 = &[0xff, 0xfe, 0x00, 0x80];
    let recovered_utf8 = PlayerPrefs::load_bytes(Some(bad_utf8), defaults);
    match recovered_utf8 {
        PrefsLoadOutcome::Recovered { backup_bytes, diagnostic, .. } => {
            assert_eq!(backup_bytes, bad_utf8);
            assert!(diagnostic.contains(PREFS_BAD_FILE));
        }
        other => panic!("expected Recovered on invalid UTF-8, got {other:?}"),
    }
}
