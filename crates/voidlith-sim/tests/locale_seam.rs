//! Pure-CPU seam tests for flat pixel-font localization and offline locale/BMFont validation
//! (ADR-0016).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voidlith_sim::assets::bmfont::parse_bmfont;
use voidlith_sim::input::{Input, InputDevice, Key, PadButton};
use voidlith_sim::locale::{
    LocaleIssue, LocaleTable, Localization, strip_markup_and_placeholders, validate_locales, validate_localization,
};

fn unique_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voidlith-locale-{tag}-{}-{id}", std::process::id()));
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

fn minimal_ascii_bmfont() -> voidlith_sim::assets::bmfont::BmFont {
    let mut text = String::from("info face=\"test\" size=8\ncommon lineHeight=8 base=6 scaleW=128 scaleH=128 pages=1\npage id=0 file=\"font.png\"\n");
    for code in 32u32..=126 {
        text.push_str(&format!("char id={code} x=0 y=0 width=4 height=6 xoffset=0 yoffset=0 xadvance=5 page=0 chnl=15\n"));
    }
    parse_bmfont(text.as_bytes()).expect("valid ASCII BMFont")
}

#[test]
fn loads_flat_json_locales_from_disk_and_switches_live_with_fallback_chain() {
    let dir = TempDir::new("disk");
    let lang_dir = dir.path().join("assets/lang");
    std::fs::create_dir_all(&lang_dir).unwrap();

    std::fs::write(
        lang_dir.join("en.json"),
        r#"{
  "menu.play": "Play",
  "menu.quit": "Quit",
  "hud.greeting": "Hello, {name}! Score: {score}",
  "only.english": "Fallback Copy"
}"#,
    )
    .unwrap();
    std::fs::write(
        lang_dir.join("fr.json"),
        r#"{
  "menu.play": "Jouer",
  "menu.quit": "Quitter",
  "hud.greeting": "Bonjour, {name} ! Score : {score}"
}"#,
    )
    .unwrap();
    // Non-JSON files in the directory must be ignored cleanly.
    std::fs::write(lang_dir.join("README.txt"), "not a locale").unwrap();

    let mut loc = Localization::load_dir(&lang_dir, "en").expect("load locales from disk");
    assert_eq!(loc.default_locale(), "en");
    assert_eq!(loc.active_locale(), "en");
    assert_eq!(loc.available_locales(), vec!["en", "fr"]);

    // Default locale lookup and {name} placeholder substitution.
    assert_eq!(loc.tr("menu.play", &[]), "Play");
    assert_eq!(
        loc.tr("hud.greeting", &[("name", "Ada"), ("score", "42")]),
        "Hello, Ada! Score: 42"
    );

    // Live language switch updates translations immediately.
    loc.set_language("fr");
    assert_eq!(loc.active_locale(), "fr");
    assert_eq!(loc.tr("menu.play", &[]), "Jouer");
    assert_eq!(
        loc.tr("hud.greeting", &[("name", "Ada"), ("score", "42")]),
        "Bonjour, Ada ! Score : 42"
    );

    // Fallback chain: active locale ("fr") -> default locale ("en") -> raw key string.
    assert_eq!(loc.tr("only.english", &[]), "Fallback Copy");
    assert_eq!(loc.tr("missing.key", &[]), "missing.key");

    // Switching to an unloaded locale still falls back to default locale then raw key.
    loc.set_language("ja");
    assert_eq!(loc.active_locale(), "ja");
    assert_eq!(loc.tr("menu.play", &[]), "Play");
    assert_eq!(loc.tr("missing.key", &[]), "missing.key");

    // Clearing language returns to default locale.
    loc.clear_language();
    assert_eq!(loc.active_locale(), "en");
    assert_eq!(loc.tr("menu.play", &[]), "Play");
}

#[test]
fn interpolation_preserves_rich_text_tags_escaped_braces_and_single_pass_values() {
    let mut loc = Localization::new("en");
    let table = LocaleTable::from_json(
        r#"{
  "styled": "{color:#ffdd00}HP:{/} {hp}/{max} {{literal}}",
  "single_pass": "{a} and {b}",
  "unbound": "Keep {missing} intact"
}"#,
    )
    .unwrap();
    loc.add_table("en", table);

    assert_eq!(
        loc.tr("styled", &[("hp", "7"), ("max", "10"), ("literal", "NOPE")]),
        "{color:#ffdd00}HP:{/} 7/10 {{literal}}"
    );
    // Replacement text containing another placeholder must NOT be re-expanded.
    assert_eq!(
        loc.tr("single_pass", &[("a", "{b}"), ("b", "END")]),
        "{b} and END"
    );
    assert_eq!(loc.tr("unbound", &[]), "Keep {missing} intact");
}

#[test]
fn locale_table_rejects_non_object_or_non_string_values() {
    assert!(LocaleTable::from_json(r#"["not", "an", "object"]"#).is_err());
    let err = LocaleTable::from_json(r#"{ "ok": "yes", "bad": 123 }"#).unwrap_err();
    assert!(err.contains("bad"), "expected offending key name in error: {err}");
    let nested = LocaleTable::from_json(r#"{ "menu": { "play": "Play" } }"#).unwrap_err();
    assert!(nested.contains("menu"), "flat tables must reject nested objects: {nested}");
}

#[test]
fn localized_hint_templates_resolve_keys_and_inline_tr_refs_for_active_device() {
    let mut input = Input::default();
    input.bind_axis("move", Key::A, Key::D);
    input.bind_pad_axis("move", voidlith_sim::input::PadAxis::LeftX);
    input.bind("jump", [Key::Space]);
    input.bind("jump", [PadButton::South]);

    let mut loc = Localization::new("en");
    loc.add_table(
        "en",
        LocaleTable::from_json(
            r#"{
  "hint.controls": "{move} Move  {jump} Jump",
  "hint.with_count": "{jump} Jump ({count} left)",
  "action.move": "Move",
  "action.jump": "Jump"
}"#,
        )
        .unwrap(),
    );
    loc.add_table(
        "fr",
        LocaleTable::from_json(
            r#"{
  "hint.controls": "{move} Bouger  {jump} Sauter",
  "hint.with_count": "{jump} Sauter ({count} restants)",
  "action.move": "Bouger",
  "action.jump": "Sauter"
}"#,
        )
        .unwrap(),
    );

    // Passing a locale key as the template expands both translation and device control labels.
    assert_eq!(loc.hint(&input, "hint.controls"), "A/D Move  SPACE Jump");
    assert_eq!(loc.hint_on(&input, "hint.controls", InputDevice::Gamepad), "LS Move  A Jump");
    assert_eq!(input.hint_localized(&loc, "hint.controls"), "A/D Move  SPACE Jump");

    // Inline {tr:key} references inside a literal hint template also resolve.
    assert_eq!(
        loc.hint(&input, "{move} {tr:action.move}  {jump} {tr:action.jump}"),
        "A/D Move  SPACE Jump"
    );

    // Switching language live immediately updates both forms.
    loc.set_language("fr");
    assert_eq!(loc.hint(&input, "hint.controls"), "A/D Bouger  SPACE Sauter");
    assert_eq!(loc.hint_on(&input, "hint.controls", InputDevice::Gamepad), "LS Bouger  A Sauter");
    assert_eq!(
        loc.hint(&input, "{move} {tr:action.move}  {jump} {tr:action.jump}"),
        "A/D Bouger  SPACE Sauter"
    );
    assert_eq!(
        loc.hint_with(&input, "hint.with_count", &[("count", "3")]),
        "SPACE Sauter (3 restants)"
    );

    // Missing locale key stays visible as the raw key string.
    assert_eq!(loc.hint(&input, "hint.missing"), "hint.missing");
}

#[test]
fn validator_flags_missing_keys_and_missing_bmfont_glyphs_while_stripping_markup_and_placeholders() {
    assert_eq!(
        strip_markup_and_placeholders("[color:#ff0000]Hi[/color] {color:#00ff00}{icon:heart} {name}{/} [icon:coin] [OK] {{x}}"),
        "Hi    [OK] {x}"
    );

    let mut tables = BTreeMap::new();
    tables.insert(
        "en".to_string(),
        LocaleTable::from_json(
            r#"{
  "menu.play": "{color:#ffdd00}Play{/} {player}",
  "menu.options": "[color:#aabbcc]Options[/color] [icon:gear]",
  "menu.quit": "Quit"
}"#,
        )
        .unwrap(),
    );
    tables.insert(
        "fr".to_string(),
        LocaleTable::from_json(
            r#"{
  "menu.play": "{color:#ffdd00}Jouer{/} {player}",
  "menu.options": "[color:#aabbcc]Paramètres[/color] — {icon:gear}"
}"#,
        )
        .unwrap(),
    );

    let ascii_font = minimal_ascii_bmfont();
    let issues = validate_locales(&tables, "en", &[ascii_font]);

    // 1. Missing key "menu.quit" in "fr" compared to default "en".
    let missing_keys = issues.iter().find_map(|issue| match issue {
        LocaleIssue::MissingKeys { locale, default_locale, keys } => Some((locale.as_str(), default_locale.as_str(), keys.as_slice())),
        _ => None,
    });
    assert_eq!(
        missing_keys,
        Some(("fr", "en", &["menu.quit".to_string()][..])),
        "expected missing key menu.quit in fr, got: {issues:?}"
    );

    // 2. Missing BMFont glyphs: 'è' (U+00E8) and '—' (U+2014) in "fr" ONLY;
    //    markup tags and {player} placeholder must NOT trigger false glyph errors in "en" or "fr"!
    let missing_glyphs: Vec<_> = issues
        .iter()
        .filter_map(|issue| match issue {
            LocaleIssue::MissingGlyphs { locale, missing } => Some((locale.as_str(), missing)),
            _ => None,
        })
        .collect();
    assert_eq!(missing_glyphs.len(), 1, "only fr should have missing glyphs: {issues:?}");
    assert_eq!(missing_glyphs[0].0, "fr");
    let chars: Vec<char> = missing_glyphs[0].1.iter().map(|m| m.ch).collect();
    assert_eq!(chars, vec!['è', '—'], "expected exactly è and — missing: {missing_glyphs:?}");
    assert_eq!(missing_glyphs[0].1[0].keys, vec!["menu.options"]);

    // 3. Passing validate_localization with a font that covers è and — produces no glyph errors.
    let mut loc = Localization::new("en");
    loc.add_table("en", tables["en"].clone());
    let mut fr_complete = tables["fr"].clone();
    fr_complete.insert("menu.quit", "Quitter");
    loc.add_table("fr", fr_complete);

    let mut extended_text = String::from("common lineHeight=8\npage id=0 file=\"f.png\"\n");
    for code in 32u32..=126 {
        extended_text.push_str(&format!("char id={code} x=0 y=0 width=4 height=6 xadvance=5 page=0\n"));
    }
    extended_text.push_str("char id=232 x=0 y=0 width=4 height=6 xadvance=5 page=0\n"); // 'è'
    extended_text.push_str("char id=8212 x=0 y=0 width=4 height=6 xadvance=5 page=0\n"); // '—'
    let extended_font = parse_bmfont(extended_text.as_bytes()).unwrap();

    assert!(
        validate_localization(&loc, &[extended_font]).is_empty(),
        "complete locales + full glyph coverage must validate cleanly"
    );
}

#[test]
fn locale_code_from_filename_handles_multibyte_utf8_and_write_tr_matches_tr() {
    use voidlith_sim::locale::locale_code_from_filename;
    // Non-.json filenames whose multi-byte UTF-8 spans len - 5 must return None without panicking.
    assert_eq!(locale_code_from_filename("éé.txt"), None);
    assert_eq!(locale_code_from_filename("日本語.txt"), None);
    assert_eq!(locale_code_from_filename("日本語.json"), Some("日本語"));
    assert_eq!(locale_code_from_filename("en.JSON"), Some("en"));
    assert_eq!(locale_code_from_filename(".json"), None);

    let mut loc = Localization::new("en");
    let mut table = LocaleTable::new();
    table.insert("end.time", "Time {sec}.{tenths}s {{lit}} {color:#fff}ok{/}");
    loc.add_table("en", table);
    let mut buf = String::new();
    loc.write_tr("end.time", &[("sec", "12"), ("tenths", "4")], &mut buf);
    assert_eq!(buf, loc.tr("end.time", &[("sec", "12"), ("tenths", "4")]));
    assert_eq!(buf, "Time 12.4s {{lit}} {color:#fff}ok{/}");
}
