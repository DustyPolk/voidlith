//! `voidlith check [path] [--json]` — pure-CPU batch asset validation for a project
//! directory or single file (ADR-0013).
//!
//! Validates:
//! - Tiled maps (`.tmj`, `.tmx`), tilesets (`.tsj`, `.tsx`), and worlds (`.world`)
//! - Aseprite sheets (`.aseprite`, `.ase`), PNGs (`.png`), and PNG + Aseprite JSON **Sidecar**s
//! - Palettes (`.hex`, `.gpl`)
//! - BMFont files (`.fnt`) and flat per-locale JSON tables (`lang/*.json`: schema, missing keys vs
//!   default locale, and BMFont glyph coverage via `voidlith_sim::locale::validate_locales`)
//! - Tuning `.json` files (and JSON syntax of any other `.json` file)
//! - WGSL shaders (`.wgsl`), including `#include`, custom passes (`fn custom`), and custom materials (`fn material`)
//! - Luau scripts (`.luau`) when built with `--features lua` (otherwise reported as skipped)

use crate::cli::OutputMode;
use crate::output;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use voidlith_sim::assets::bmfont::{BmFont, parse_bmfont};
use voidlith_sim::assets::{LoadOpts, Pivot, SheetOrigin, decode_aseprite, decode_sheet_with, is_aux_side_file, parse_palette_gpl, parse_palette_hex};
use voidlith_sim::locale::{DEFAULT_LOCALE, LocaleTable, locale_code_from_filename, validate_locales};
use voidlith_sim::setting_names::validate_tuning_value;
use voidlith_sim::shader_prep::{Expanded, PreparedShader, expand_file, prepare_wgsl_for_check};
use voidlith_sim::tiled::{TiledMap, TiledWorld, Tileset};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", ".agents", ".claude", ".t3"];

#[derive(Clone, Debug, Serialize)]
struct Diagnostic {
    path: String,
    kind: &'static str,
    severity: &'static str,
    message: String,
}

#[derive(Clone, Debug, Default, Serialize)]
struct CheckSummary {
    checked: usize,
    passed: usize,
    failed: usize,
    skipped: usize,
}

#[derive(Serialize)]
struct CheckOutput<'a> {
    ok: bool,
    command: &'static str,
    target: String,
    lua_enabled: bool,
    summary: CheckSummary,
    diagnostics: &'a [Diagnostic],
}

pub fn run(target: &Path, mode: OutputMode) -> i32 {
    if !target.exists() {
        output::print_error(mode, "check", &format!("{}: path does not exist", target.display()));
        return 1;
    }

    let mut files = Vec::new();
    if let Err(err) = collect_files(target, &mut files) {
        output::print_error(mode, "check", &err);
        return 1;
    }

    let walked: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
    let mut outcomes: Vec<Outcome> = par_map(&files, |path| check_file(path, &walked)).into_iter().flatten().collect();
    outcomes.extend(check_locales(&files));
    if target.is_file() && outcomes.is_empty() {
        let msg = format!("{}: check does not validate this kind of file; run `voidlith check --help` for the kinds it does", target.display());
        output::print_error(mode, "check", &msg);
        return 1;
    }

    let mut summary = CheckSummary::default();
    let mut diagnostics = Vec::new();
    for outcome in outcomes {
        match outcome {
            #[cfg(not(feature = "lua"))]
            Outcome::Skipped => summary.skipped += 1,
            Outcome::Checked { path, kind, result } => {
                summary.checked += 1;
                match result {
                    Ok(()) => summary.passed += 1,
                    Err(message) => {
                        summary.failed += 1;
                        diagnostics.push(Diagnostic { path: path.display().to_string(), kind, severity: "error", message });
                    }
                }
            }
        }
    }

    let ok = summary.failed == 0;
    match mode {
        OutputMode::Json => {
            output::print_json(&CheckOutput {
                ok,
                command: "check",
                target: target.display().to_string(),
                lua_enabled: cfg!(feature = "lua"),
                summary,
                diagnostics: &diagnostics,
            });
        }
        OutputMode::Human => {
            for diag in &diagnostics {
                println!("ERROR [{}] {}: {}", diag.kind, diag.path, diag.message);
            }
            let status = if ok { "OK" } else { "FAILED" };
            let skip_note = if summary.skipped > 0 {
                format!(", {} skipped (build with --features lua for .luau checks)", summary.skipped)
            } else {
                String::new()
            };
            println!(
                "check {status}: {} checked, {} passed, {} failed{skip_note}",
                summary.checked, summary.passed, summary.failed
            );
        }
    }

    if ok { 0 } else { 1 }
}

/// What checking one walked file found. A PNG can also check the **Sidecar** beside it.
enum Outcome {
    Checked { path: PathBuf, kind: &'static str, result: Result<(), String> },
    #[cfg(not(feature = "lua"))]
    Skipped,
}

fn checked(path: &Path, kind: &'static str, result: Result<(), String>) -> Outcome {
    Outcome::Checked { path: path.to_path_buf(), kind, result }
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Checks one file. `walked` is every file this run checks: a `.json` **Sidecar** in it is
/// checked as itself, so a PNG checks its sibling only when the walk did not reach it (as in
/// `check hero.png`), and each Sidecar is counted once whichever file a thread reaches first.
fn check_file(path: &Path, walked: &HashSet<&Path>) -> Vec<Outcome> {
    let one = |kind, result| vec![checked(path, kind, result)];
    match extension(path).as_str() {
        "tmj" | "tmx" => one("tiled_map", check_tiled_map(path)),
        "tsj" | "tsx" => one("tiled_tileset", check_tiled_tileset(path)),
        "world" => one("tiled_world", check_tiled_world(path)),
        "aseprite" | "ase" => one("aseprite", decode_aseprite(path, Pivot::Center).map(|_| ())),
        "png" => {
            let mut out = one("png", check_png(path));
            let sidecar_json = path.with_extension("json");
            if !is_aux_side_file(path)
                && !walked.contains(sidecar_json.as_path())
                && sidecar_json.is_file()
                && let Some(res) = check_sibling_sidecar(path, &sidecar_json)
            {
                out.push(checked(&sidecar_json, "sidecar", res));
            }
            out
        }
        "json" => {
            if is_locale_path(path) {
                return Vec::new();
            }
            let (kind, res) = check_json_file(path);
            one(kind, res)
        }
        "fnt" => one("bmfont", check_bmfont(path)),
        "wav" | "ogg" => one("sound", check_sound(path)),
        "hex" => one("palette", check_hex_palette(path)),
        "gpl" => one("palette", check_gpl_palette(path)),
        "wgsl" => one("wgsl", check_wgsl(path)),
        "luau" => vec![check_luau(path)],
        _ => Vec::new(),
    }
}

/// `f` over `items` on every core, results in the order of `items`. Threads take the next
/// unclaimed item, so one large PNG does not hold up the files after it.
fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(items.len());
    if threads <= 1 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let mut indexed: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        done.push((i, f(item)));
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().expect("check worker panicked")).collect()
    });
    indexed.sort_unstable_by_key(|(i, _)| *i);
    indexed.into_iter().map(|(_, r)| r).collect()
}

fn collect_files(target: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if target.is_file() {
        out.push(target.to_path_buf());
        return Ok(());
    }
    let read_err = |e: std::io::Error| format!("{}: {e}", target.display());
    let mut entries = std::fs::read_dir(target).map_err(read_err)?.collect::<Result<Vec<_>, _>>().map_err(read_err)?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let ty = entry.file_type().map_err(read_err)?;
        let (is_dir, is_file) = if ty.is_symlink() { (path.is_dir(), path.is_file()) } else { (ty.is_dir(), ty.is_file()) };
        if is_dir {
            let name = entry.file_name();
            if SKIP_DIRS.iter().any(|d| name == *d) {
                continue;
            }
            collect_files(&path, out)?;
        } else if is_file {
            out.push(path);
        }
    }
    Ok(())
}

// ================================================================================================
// PNGs
// ================================================================================================

/// Decodes `path` as `decode_png` does and fails where it fails, a row at a time: a whole
/// image buffer per PNG makes the threads wait on each other's page faults.
fn check_png(path: &Path) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| err(&e))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| err(&e))?;
    reader.output_buffer_size().ok_or_else(|| err(&"image is too large"))?;
    while reader.next_row().map_err(|e| err(&e))?.is_some() {}
    Ok(())
}

fn check_sound(path: &Path) -> Result<(), String> {
    const FIX: &str = "export it again as 16-bit PCM WAV or Ogg Vorbis";
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    voidlith_sound::decode(&bytes).map(|_| ()).map_err(|e| format!("{e}; {FIX}"))
}

// ================================================================================================
// Tiled Tilesets & Worlds
// ================================================================================================

fn check_tiled_map(path: &Path) -> Result<(), String> {
    let map = TiledMap::read(path)?;
    let mut unknown = map.unknown_tiles();
    let Some((layer, (col, row), gid)) = unknown.next() else { return Ok(()) };
    let more = unknown.count();
    let others = if more > 0 { format!(" (and {more} more cells)") } else { String::new() };
    Err(format!(
        "layer '{layer}' cell ({col}, {row}) has gid {}, which no tileset of the map holds{others}; tile gids: {}",
        gid.id(),
        map.tile_gids()
    ))
}

fn check_tiled_tileset(path: &Path) -> Result<(), String> {
    let ts = Tileset::read(path)?;
    if ts.image.is_none() && ts.tiles.is_empty() {
        return Err(format!("{}: tileset has neither an image nor any tile images", path.display()));
    }
    Ok(())
}

fn check_tiled_world(path: &Path) -> Result<(), String> {
    let world = TiledWorld::read(path)?;
    for entry in &world.maps {
        if !entry.path.is_file() {
            return Err(format!("world references missing map '{}'", entry.path.display()));
        }
    }
    Ok(())
}

// ================================================================================================
// PNG + Aseprite JSON Sidecars & Tuning JSON
// ================================================================================================

fn looks_like_sidecar_value(val: &Value) -> bool {
    let Some(obj) = val.as_object() else { return false };
    if obj.contains_key("frames") {
        return true;
    }
    obj.get("meta").and_then(Value::as_object).is_some_and(|meta| {
        meta.contains_key("image") || meta.contains_key("frameTags") || meta.contains_key("slices")
    })
}

/// Validates `<stem>.json` beside `<stem>.png` if it is a Sidecar (or broken JSON beside a PNG).
/// Returns `None` when the sibling JSON is clearly unrelated metadata (e.g. PixelLab raw metadata).
fn check_sibling_sidecar(png_path: &Path, json_path: &Path) -> Option<Result<(), String>> {
    let text = match std::fs::read_to_string(json_path) {
        Ok(t) => t,
        Err(e) => return Some(Err(format!("failed to read sidecar: {e}"))),
    };
    let val: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return Some(Err(format!("invalid JSON syntax in sidecar: {e}"))),
    };
    if !looks_like_sidecar_value(&val) {
        return None;
    }
    Some(validate_sidecar_pair(png_path, &val))
}

fn validate_sidecar_pair(png_path: &Path, val: &Value) -> Result<(), String> {
    let png_name = png_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let meta = val.get("meta").and_then(Value::as_object).ok_or("sidecar is missing 'meta' object")?;
    let image = meta.get("image").and_then(Value::as_str).ok_or("sidecar is missing 'meta.image'")?;
    let image_file = image.rsplit(['/', '\\']).next().unwrap_or("");
    if image_file != png_name {
        return Err(format!("sidecar meta.image '{image}' does not match PNG '{png_name}'"));
    }
    if !png_path.is_file() {
        return Err(format!("sidecar references missing PNG '{}'", png_path.display()));
    }
    let sheet = decode_sheet_with(png_path, LoadOpts::default())?;
    match sheet.origin {
        SheetOrigin::Sidecar { .. } => Ok(()),
        _ => Err("file did not decode as an Aseprite JSON sidecar (missing valid 'frames' array or object)".into()),
    }
}

fn is_tuning_path(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    if name == "tuning.json" || name.ends_with(".tuning.json") {
        return true;
    }
    path.ancestors()
        .skip(1)
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .any(|seg| seg.eq_ignore_ascii_case("tuning"))
}

fn is_tuning_value(val: &Value) -> bool {
    let Some(obj) = val.as_object() else { return false };
    if obj.contains_key("frames") || obj.contains_key("tilesets") || obj.contains_key("layers") || obj.contains_key("propertyTypes") {
        return false;
    }
    obj.contains_key("settings") || obj.contains_key("tune")
}

fn check_json_file(path: &Path) -> (&'static str, Result<(), String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return ("json", Err(e.to_string())),
    };
    let val: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            let kind = if path.with_extension("png").is_file() {
                "sidecar"
            } else if is_tuning_path(path) {
                "tuning"
            } else {
                "json"
            };
            return (kind, Err(format!("invalid JSON syntax: {e}")));
        }
    };

    if looks_like_sidecar_value(&val) {
        let png_path = path.with_extension("png");
        return ("sidecar", validate_sidecar_pair(&png_path, &val));
    }

    if is_tuning_path(path) || is_tuning_value(&val) {
        return ("tuning", validate_tuning_value(&val));
    }

    ("json", Ok(()))
}

// ================================================================================================
// Palettes (.hex, .gpl) — delegates to voidlith_sim::assets
// ================================================================================================

fn check_hex_palette(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse_palette_hex(&text).map(|_| ())
}

fn check_gpl_palette(path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse_palette_gpl(&text).map(|_| ())
}

// ================================================================================================
// BMFonts (.fnt) & Flat Localization Tables (lang/*.json) — delegates to voidlith_sim
// ================================================================================================

fn check_bmfont(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_bmfont(&bytes).map(|_| ())
}

fn is_locale_path(path: &Path) -> bool {
    if extension(path) != "json" || path.with_extension("png").is_file() || is_tuning_path(path) {
        return false;
    }
    let in_lang_dir = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|dir| dir.eq_ignore_ascii_case("lang"));
    in_lang_dir && path.file_name().and_then(|n| n.to_str()).and_then(locale_code_from_filename).is_some()
}

/// Validates flat per-locale JSON tables under each walked `lang/` directory against the default
/// locale and all walked `.fnt` BMFont glyph sets via `voidlith_sim::locale::validate_locales`.
fn check_locales(files: &[PathBuf]) -> Vec<Outcome> {
    let mut by_dir: BTreeMap<PathBuf, Vec<(String, PathBuf)>> = BTreeMap::new();
    for path in files {
        if !is_locale_path(path) {
            continue;
        }
        let Some(code) = path.file_name().and_then(|n| n.to_str()).and_then(locale_code_from_filename) else {
            continue;
        };
        let parent = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        by_dir.entry(parent).or_default().push((code.to_owned(), path.clone()));
    }
    if by_dir.is_empty() {
        return Vec::new();
    }

    let bmfonts: Vec<BmFont> = files
        .iter()
        .filter(|p| extension(p) == "fnt")
        .filter_map(|p| std::fs::read(p).ok().and_then(|b| parse_bmfont(&b).ok()))
        .collect();

    let mut outcomes = Vec::new();
    for (dir, entries) in by_dir {
        let mut valid_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut valid_tables: BTreeMap<String, LocaleTable> = BTreeMap::new();

        for (code, path) in entries {
            let parsed = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| LocaleTable::from_json(&text));
            match parsed {
                Ok(table) => {
                    valid_paths.insert(code.clone(), path);
                    valid_tables.insert(code, table);
                }
                Err(err) => {
                    outcomes.push(checked(&path, "locale", Err(err)));
                }
            }
        }

        if valid_tables.is_empty() {
            continue;
        }

        let default_locale = if valid_tables.contains_key(DEFAULT_LOCALE) {
            DEFAULT_LOCALE
        } else if let Some(en_var) = valid_tables.keys().find(|k| k.starts_with("en-") || k.starts_with("en_")) {
            en_var.as_str()
        } else {
            valid_tables.keys().next().map(String::as_str).unwrap_or(DEFAULT_LOCALE)
        };

        let issues = validate_locales(&valid_tables, default_locale, &bmfonts);
        let mut issues_by_locale: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut dir_issues: Vec<String> = Vec::new();
        for issue in issues {
            let code = issue.locale().to_owned();
            if valid_paths.contains_key(&code) {
                issues_by_locale.entry(code).or_default().push(issue.to_string());
            } else {
                dir_issues.push(issue.to_string());
            }
        }

        for msg in dir_issues {
            outcomes.push(checked(&dir, "locale", Err(msg)));
        }
        for (code, path) in valid_paths {
            match issues_by_locale.remove(&code) {
                Some(errs) => {
                    for msg in errs {
                        outcomes.push(checked(&path, "locale", Err(msg)));
                    }
                }
                None => outcomes.push(checked(&path, "locale", Ok(()))),
            }
        }
    }

    outcomes
}

// ================================================================================================
// WGSL Shaders — delegates `#include` and prelude assembly to `voidlith_sim::shader_prep`
// ================================================================================================

fn check_wgsl(path: &Path) -> Result<(), String> {
    let expanded = expand_file(path)?;
    for prepared in prepare_wgsl_for_check(&expanded) {
        validate_prepared_wgsl(&expanded, &prepared)?;
    }
    Ok(())
}

fn validate_prepared_wgsl(expanded: &Expanded, prepared: &PreparedShader) -> Result<(), String> {
    let full = prepared.source.as_str();
    let format_err = |line: Option<(u32, u32)>, message: String| -> String {
        if let Some((line_no, col)) = line {
            if let Some((file, orig_line)) = expanded.locate(line_no) {
                return format!("{file}:{orig_line}:{col}: {message}");
            }
            if let Some(hint) = prepared.hint {
                return format!("{}: {message} (in engine {} prelude; {hint})", expanded.name(), prepared.target);
            }
        }
        message
    };

    let module = naga::front::wgsl::parse_str(full).map_err(|err| {
        let loc = err.location(full).map(|l| (l.line_number, l.line_position));
        format_err(loc, err.message().to_string())
    })?;

    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::default());
    validator.validate(&module).map_err(|err| {
        let loc = err.spans().next().map(|(span, _)| {
            let l = span.location(full);
            (l.line_number, l.line_position)
        });
        format_err(loc, err.as_inner().to_string())
    })?;

    Ok(())
}

// ================================================================================================
// Luau Scripts (optional `--features lua`)
// ================================================================================================

#[cfg(feature = "lua")]
fn check_luau(path: &Path) -> Outcome {
    let result = std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|source| {
            let lua = mlua::Lua::new();
            lua.load(&source)
                .set_name(path.display().to_string())
                .into_function()
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    checked(path, "luau", result)
}

#[cfg(not(feature = "lua"))]
fn check_luau(_path: &Path) -> Outcome {
    Outcome::Skipped
}
