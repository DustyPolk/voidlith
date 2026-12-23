//! Black-box CLI subprocess tests for `voidlith check [path] [--json]`.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-check-{label}-{}-{id}", std::process::id()));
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

fn write_rgba_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
    }
    std::fs::write(path, out).unwrap();
}

fn write_valid_project(dir: &Path) {
    // 1. Tiled tileset (.tsj) + map (.tmj) + world (.world)
    write_rgba_png(&dir.join("maps/tiles.png"), 16, 8, &vec![200u8; 16 * 8 * 4]);
    std::fs::write(
        dir.join("maps/tiles.tsj"),
        r#"{
  "type": "tileset",
  "name": "tiles",
  "image": "tiles.png",
  "imagewidth": 16,
  "imageheight": 8,
  "tilewidth": 8,
  "tileheight": 8,
  "tilecount": 2,
  "columns": 2
}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("maps/room.tmj"),
        r#"{
  "type": "map",
  "orientation": "orthogonal",
  "width": 2,
  "height": 2,
  "tilewidth": 8,
  "tileheight": 8,
  "infinite": false,
  "tilesets": [{ "firstgid": 1, "source": "tiles.tsj" }],
  "layers": [{
    "type": "tilelayer",
    "name": "ground",
    "width": 2,
    "height": 2,
    "data": [1, 2, 0, 1]
  }]
}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("maps/overworld.world"),
        r#"{
  "maps": [{ "fileName": "room.tmj", "x": 0, "y": 0 }],
  "type": "world"
}"#,
    )
    .unwrap();

    // Also include XML Tiled (.tsx and .tmx)
    std::fs::write(
        dir.join("maps/xml_tiles.tsx"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<tileset name="xml_tiles" tilewidth="8" tileheight="8" tilecount="2" columns="2">
 <image source="tiles.png" width="16" height="8"/>
</tileset>"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("maps/xml_room.tmx"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<map orientation="orthogonal" width="2" height="1" tilewidth="8" tileheight="8">
 <tileset firstgid="1" source="xml_tiles.tsx"/>
 <layer name="ground" width="2" height="1">
  <data encoding="csv">1,2</data>
 </layer>
</map>"#,
    )
    .unwrap();

    // 2. PNG + Aseprite JSON Sidecar sheet
    write_rgba_png(&dir.join("sprites/hero.png"), 16, 8, &vec![255u8; 16 * 8 * 4]);
    std::fs::write(
        dir.join("sprites/hero.json"),
        r#"{
  "frames": [
    { "filename": "hero 0", "frame": { "x": 0, "y": 0, "w": 8, "h": 8 }, "rotated": false, "trimmed": false, "spriteSourceSize": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 },
    { "filename": "hero 1", "frame": { "x": 8, "y": 0, "w": 8, "h": 8 }, "rotated": false, "trimmed": false, "spriteSourceSize": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 120 }
  ],
  "meta": {
    "app": "voidlith",
    "image": "hero.png",
    "size": { "w": 16, "h": 8 },
    "frameTags": [{ "name": "idle", "from": 0, "to": 1, "direction": "forward" }]
  }
}"#,
    )
    .unwrap();

    // 3. Real .aseprite file from repo
    std::fs::copy(repo_root().join("assets/slime.aseprite"), dir.join("sprites/slime.aseprite")).unwrap();

    // 4. Palettes (.hex and .gpl)
    std::fs::create_dir_all(dir.join("palettes")).unwrap();
    std::fs::write(dir.join("palettes/dawn.hex"), "141013\n3b1725\n73172d\nramp 141013 3b1725 73172d\n").unwrap();
    std::fs::write(
        dir.join("palettes/dusk.gpl"),
        "GIMP Palette\nName: Dusk\n# ramp 101018 404060\n16 16 24 Dark\n64 64 96 Mid\n",
    )
    .unwrap();

    // 5. Tuning JSON
    std::fs::create_dir_all(dir.join("tuning")).unwrap();
    std::fs::write(
        dir.join("tuning/game.json"),
        r##"{
  "settings": { "bloom": 0.4, "ambient": "#303040", "lighting": true },
  "tune": { "hero.speed": 120.0, "hero.godmode": false, "hero.tint": "#ff8800" }
}"##,
    )
    .unwrap();

    // 6. WGSL shaders: standalone, custom pass with #include, and custom material
    std::fs::create_dir_all(dir.join("shaders")).unwrap();
    std::fs::write(
        dir.join("shaders/standalone.wgsl"),
        "@fragment fn fs_main() -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("shaders/helper.wgsl"),
        "fn boost(c: vec3f) -> vec3f { return c * 1.1; }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("shaders/tint_pass.wgsl"),
        "#include \"helper.wgsl\"\nstruct Params { tint: vec4f };\nfn custom(in: PassIn) -> vec4f { return vec4f(boost(in.color.rgb) * params.tint.rgb, in.color.a); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("shaders/shiny_mat.wgsl"),
        "struct Params { amount: vec4f };\nfn material(in: MaterialIn) -> MaterialOut { var out = standard(in); out.emissive = params.amount.x; return out; }\n",
    )
    .unwrap();

    // 7. Luau script
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("scripts/hero.luau"),
        "return { tick = function(a) a.vx = 1 end }\n",
    )
    .unwrap();
}

#[test]
fn check_passes_on_valid_project_directory_human_and_json() {
    let dir = temp_dir("valid");
    write_valid_project(&dir);
    let dir_str = dir.to_str().unwrap();

    let human = run_cli(&["check", dir_str]);
    assert!(
        human.status.success(),
        "expected check to pass.\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&human.stdout),
        String::from_utf8_lossy(&human.stderr)
    );
    let text = String::from_utf8_lossy(&human.stdout);
    assert!(text.contains("OK") || text.contains("0 failed"), "{text}");

    let json_out = run_cli(&["check", dir_str, "--json"]);
    assert!(json_out.status.success(), "stdout: {}", String::from_utf8_lossy(&json_out.stdout));
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["command"], "check");
    assert_eq!(val["summary"]["failed"], 0);
    assert!(val["summary"]["checked"].as_u64().unwrap() >= 14, "expected all assets checked: {val}");
    assert_eq!(val["diagnostics"].as_array().unwrap().len(), 0);

    #[cfg(feature = "lua")]
    {
        assert_eq!(val["lua_enabled"], true);
        assert_eq!(val["summary"]["skipped"], 0);
    }
    #[cfg(not(feature = "lua"))]
    {
        assert_eq!(val["lua_enabled"], false);
        assert_eq!(val["summary"]["skipped"], 1);
    }
}

#[test]
fn check_reports_structured_diagnostics_for_every_broken_asset_kind() {
    let dir = temp_dir("broken");

    // 1. Broken Tiled map (missing tileset)
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::write(
        dir.join("maps/broken.tmj"),
        r#"{ "type": "map", "width": 2, "height": 2, "tilewidth": 8, "tileheight": 8, "tilesets": [{ "firstgid": 1, "source": "nope.tsj" }], "layers": [] }"#,
    )
    .unwrap();
    // 2. Broken Tiled world (references missing map)
    std::fs::write(
        dir.join("maps/broken.world"),
        r#"{ "maps": [{ "fileName": "ghost.tmj", "x": 0, "y": 0 }] }"#,
    )
    .unwrap();

    // 3. Broken Sidecar (tag out of bounds)
    write_rgba_png(&dir.join("sprites/bad.png"), 8, 8, &vec![255u8; 8 * 8 * 4]);
    std::fs::write(
        dir.join("sprites/bad.json"),
        r#"{
  "frames": [{ "frame": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 }],
  "meta": { "image": "bad.png", "frameTags": [{ "name": "oops", "from": 0, "to": 5 }] }
}"#,
    )
    .unwrap();

    // 4. Broken palettes (.hex and .gpl)
    std::fs::create_dir_all(dir.join("palettes")).unwrap();
    std::fs::write(dir.join("palettes/bad.hex"), "not_hex\n").unwrap();
    std::fs::write(dir.join("palettes/bad.gpl"), "Wrong Header\n255 0 0 Red\n").unwrap();

    // 5. Broken tuning JSON
    std::fs::create_dir_all(dir.join("tuning")).unwrap();
    std::fs::write(dir.join("tuning/bad.json"), r#"{ "tune": { "speed": [1, 2, 3] } }"#).unwrap();

    // 6. Broken WGSL shader
    std::fs::create_dir_all(dir.join("shaders")).unwrap();
    std::fs::write(dir.join("shaders/bad.wgsl"), "@fragment fn fs_main() -> @location(0) vec4f { return vec4f(unknown_var); }\n").unwrap();

    // 7. Syntax-broken Luau script
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("scripts/bad.luau"), "function broken( return end\n").unwrap();

    let dir_str = dir.to_str().unwrap();

    let human = run_cli(&["check", dir_str]);
    assert!(!human.status.success(), "check must fail on broken assets");
    let human_out = format!("{}{}", String::from_utf8_lossy(&human.stdout), String::from_utf8_lossy(&human.stderr));
    assert!(human_out.contains("broken.tmj"), "{human_out}");
    assert!(human_out.contains("bad.wgsl"), "{human_out}");

    let json_out = run_cli(&["check", dir_str, "--json"]);
    assert!(!json_out.status.success(), "check --json must exit non-zero on broken assets");
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON even on failure");
    assert_eq!(val["ok"], false);
    assert_eq!(val["command"], "check");
    let diags = val["diagnostics"].as_array().expect("diagnostics array");

    let has = |needle: &str, kind: &str| {
        diags
            .iter()
            .any(|d| d["path"].as_str().unwrap_or("").ends_with(needle) && d["kind"].as_str() == Some(kind) && d["severity"].as_str() == Some("error"))
    };
    assert!(has("broken.tmj", "tiled_map"), "missing tiled_map diagnostic: {diags:?}");
    assert!(has("broken.world", "tiled_world"), "missing tiled_world diagnostic: {diags:?}");
    assert!(has("bad.json", "sidecar"), "missing sidecar diagnostic: {diags:?}");
    assert!(has("bad.hex", "palette"), "missing hex palette diagnostic: {diags:?}");
    assert!(has("bad.gpl", "palette"), "missing gpl palette diagnostic: {diags:?}");
    assert!(has("tuning/bad.json", "tuning"), "missing tuning diagnostic: {diags:?}");
    assert!(has("bad.wgsl", "wgsl"), "missing wgsl diagnostic: {diags:?}");

    #[cfg(feature = "lua")]
    assert!(has("bad.luau", "luau"), "missing luau diagnostic under --features lua: {diags:?}");
    #[cfg(not(feature = "lua"))]
    assert!(!has("bad.luau", "luau"), "luau should be skipped without --features lua: {diags:?}");
}

#[test]
fn check_validates_single_file_and_rejects_missing_target() {
    let dir = temp_dir("single");
    let shader = dir.join("ok.wgsl");
    std::fs::write(&shader, "@fragment fn fs() -> @location(0) vec4f { return vec4f(0.0); }\n").unwrap();

    let ok = run_cli(&["check", shader.to_str().unwrap(), "--json"]);
    assert!(ok.status.success());
    let val: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(val["ok"], true);
    assert_eq!(val["summary"]["checked"], 1);
    assert_eq!(val["summary"]["passed"], 1);

    let missing = run_cli(&["check", dir.join("does-not-exist").to_str().unwrap(), "--json"]);
    assert!(!missing.status.success());
    let val: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(val["ok"], false);
}

fn run_cli_in(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voidlith")).args(args).current_dir(dir).output().expect("spawn voidlith")
}

#[test]
fn a_pattern_world_named_from_its_own_folder_places_its_pattern_maps() {
    let patterns = repo_root().join("tests/assets/tiled/patterns");
    for world in ["grid.world", "mixed.world"] {
        let out = run_cli_in(&patterns, &["check", world]);
        assert!(out.status.success(), "{world}: {}", String::from_utf8_lossy(&out.stdout));
    }
    let out = run_cli_in(&patterns, &["map", "inspect", "mixed.world", "--json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let val: Value = serde_json::from_slice(&out.stdout).unwrap();
    let maps: Vec<(&str, &Value)> = val["maps"].as_array().unwrap().iter().map(|m| (m["path"].as_str().unwrap(), &m["pos"])).collect();
    let pos = |x: f32, y: f32| serde_json::json!([x, y]);
    assert_eq!(maps, [("map_1_0.tmj", &pos(200.0, 100.0)), ("map_0_0.tmj", &pos(0.0, 0.0)), ("map_0_1.tmj", &pos(0.0, 48.0)), ("map_1_1.tmj", &pos(64.0, 48.0))]);
}

#[test]
fn a_pattern_world_named_from_its_own_folder_that_matches_nothing_names_the_folder_dot() {
    let dir = temp_dir("pattern-no-match");
    std::fs::write(dir.join("empty.world"), r#"{"patterns": [{"regexp": "map_(\\d+)_(\\d+)\\.tmj"}], "type": "world"}"#).unwrap();
    let out = run_cli_in(&dir, &["check", "empty.world"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("no file in '.' matches a pattern") && !text.contains("''"), "{text}");
}

#[test]
fn check_refuses_a_single_file_of_a_kind_it_does_not_validate() {
    let dir = temp_dir("unsupported");
    let toml = dir.join("Cargo.toml");
    std::fs::write(&toml, "[package]\n").unwrap();

    let out = run_cli(&["check", toml.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(val["ok"], false);
    assert!(val["error"].as_str().unwrap().contains("check does not validate this kind of file"), "{val}");
}

#[test]
fn check_reports_a_map_cell_whose_gid_no_tileset_holds() {
    let dir = temp_dir("unknown_gid");
    write_valid_project(&dir);
    let room = dir.join("maps/room.tmj");
    let text = std::fs::read_to_string(&room).unwrap().replace("[1, 2, 0, 1]", "[1, 2, 0, 9]");
    std::fs::write(&room, text).unwrap();

    let out = run_cli(&["check", room.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let val: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diag = &val["diagnostics"][0];
    assert_eq!(diag["kind"], "tiled_map");
    assert_eq!(diag["message"], "layer 'ground' cell (1, 1) has gid 9, which no tileset of the map holds; tile gids: 1..=2");
}

#[test]
fn check_help_lists_what_check_validates() {
    for args in [&["check", "--help"][..], &["help", "check"][..]] {
        let out = run_cli(args);
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.starts_with("voidlith check"), "{text}");
        assert!(text.contains(".tmj") && text.contains("EXIT CODES"), "{text}");
    }
}

#[test]
fn check_counts_png_and_sidecar_pairs_once_without_duplicate_diagnostics() {
    // 1. Valid PNG + Sidecar pair (`.json` sorts alphabetically before `.png`).
    let valid_dir = temp_dir("pair_valid");
    write_rgba_png(&valid_dir.join("hero.png"), 16, 8, &vec![255u8; 16 * 8 * 4]);
    std::fs::write(
        valid_dir.join("hero.json"),
        r#"{
  "frames": [
    { "filename": "hero 0", "frame": { "x": 0, "y": 0, "w": 8, "h": 8 }, "rotated": false, "trimmed": false, "spriteSourceSize": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 },
    { "filename": "hero 1", "frame": { "x": 8, "y": 0, "w": 8, "h": 8 }, "rotated": false, "trimmed": false, "spriteSourceSize": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 }
  ],
  "meta": { "app": "voidlith", "image": "hero.png", "size": { "w": 16, "h": 8 } }
}"#,
    )
    .unwrap();

    let out = run_cli(&["check", valid_dir.to_str().unwrap(), "--json"]);
    assert!(out.status.success(), "stdout: {}", String::from_utf8_lossy(&out.stdout));
    let val: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["summary"]["checked"], 2, "expected 1 png + 1 sidecar checked once: {val}");
    assert_eq!(val["summary"]["passed"], 2, "{val}");
    assert_eq!(val["summary"]["failed"], 0, "{val}");
    assert_eq!(val["diagnostics"].as_array().unwrap().len(), 0);

    // Single-file check on the PNG still validates its sibling Sidecar once.
    let single_png = run_cli(&["check", valid_dir.join("hero.png").to_str().unwrap(), "--json"]);
    assert!(single_png.status.success());
    let sv: Value = serde_json::from_slice(&single_png.stdout).expect("valid JSON");
    assert_eq!(sv["summary"]["checked"], 2);
    assert_eq!(sv["summary"]["passed"], 2);
    assert_eq!(sv["summary"]["failed"], 0);

    // 2. Broken PNG + Sidecar pair (bad tag range): must report exactly ONE diagnostic and failed == 1!
    let broken_dir = temp_dir("pair_broken");
    write_rgba_png(&broken_dir.join("bad.png"), 8, 8, &vec![255u8; 8 * 8 * 4]);
    std::fs::write(
        broken_dir.join("bad.json"),
        r#"{
  "frames": [{ "frame": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 }],
  "meta": { "image": "bad.png", "frameTags": [{ "name": "oops", "from": 0, "to": 5 }] }
}"#,
    )
    .unwrap();

    let out = run_cli(&["check", broken_dir.to_str().unwrap(), "--json"]);
    assert!(!out.status.success());
    let val: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], false);
    assert_eq!(val["summary"]["checked"], 2, "expected 1 png + 1 sidecar checked once: {val}");
    assert_eq!(val["summary"]["passed"], 1, "{val}");
    assert_eq!(val["summary"]["failed"], 1, "broken sidecar must fail once, not twice: {val}");
    let diags = val["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1, "expected exactly 1 diagnostic, got: {diags:?}");
    assert_eq!(diags[0]["kind"], "sidecar");
    assert!(diags[0]["path"].as_str().unwrap().ends_with("bad.json"));

    // 3. Invalid JSON syntax in sibling sidecar: must also report exactly ONE diagnostic!
    let syntax_dir = temp_dir("pair_syntax");
    write_rgba_png(&syntax_dir.join("corrupt.png"), 8, 8, &vec![255u8; 8 * 8 * 4]);
    std::fs::write(syntax_dir.join("corrupt.json"), "{ not valid json").unwrap();

    let out = run_cli(&["check", syntax_dir.to_str().unwrap(), "--json"]);
    assert!(!out.status.success());
    let val: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(val["summary"]["checked"], 2, "{val}");
    assert_eq!(val["summary"]["passed"], 1, "{val}");
    assert_eq!(val["summary"]["failed"], 1, "{val}");
    assert_eq!(val["diagnostics"].as_array().unwrap().len(), 1, "{val}");
    assert_eq!(val["diagnostics"][0]["kind"], "sidecar");

    // 4. Palette validation delegates cleanly to voidlith_sim::assets for both .hex and .gpl.
    let pal_dir = temp_dir("palettes_sim");
    std::fs::write(pal_dir.join("ok.hex"), "#101018\nramp 202030 404060\n").unwrap();
    std::fs::write(pal_dir.join("ok.gpl"), "GIMP Palette\nName: Ok\n16 16 24 Dark\n# ramp 202030 404060\n").unwrap();
    std::fs::write(pal_dir.join("empty.hex"), "\n").unwrap();
    std::fs::write(pal_dir.join("bad_row.gpl"), "GIMP Palette\n999 0 0 OutOfRange\n").unwrap();

    let out = run_cli(&["check", pal_dir.to_str().unwrap(), "--json"]);
    assert!(!out.status.success());
    let val: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(val["summary"]["checked"], 4, "{val}");
    assert_eq!(val["summary"]["passed"], 2, "{val}");
    assert_eq!(val["summary"]["failed"], 2, "{val}");
    assert_eq!(val["diagnostics"].as_array().unwrap().len(), 2, "{val}");
}

fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(22050u32.to_le_bytes());
    out.extend(44100u32.to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn check_decodes_sounds_and_reports_a_broken_one_by_name() {
    let dir = temp_dir("sounds");
    std::fs::write(dir.join("blip.wav"), wav_bytes(&[0, 8000, -8000, 0])).unwrap();
    std::fs::copy(repo_root().join("assets/hourglass/sfx/pick.ogg"), dir.join("pick.ogg")).unwrap();
    let dir_str = dir.to_str().unwrap();

    let ok = run_cli(&["check", dir_str, "--json"]);
    let val: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert!(ok.status.success(), "{val}");
    assert_eq!(val["summary"]["checked"], 2, "both sounds are checked: {val}");

    std::fs::write(dir.join("broken.wav"), b"this is not a sound at all").unwrap();
    let mut cut = wav_bytes(&[0, 1, 2, 3]);
    cut.truncate(30);
    std::fs::write(dir.join("cut.wav"), cut).unwrap();
    std::fs::write(dir.join("music.ogg"), b"OggS and then nothing a decoder can read").unwrap();
    std::fs::write(dir.join("float.wav"), {
        let mut b = wav_bytes(&[0, 1]);
        b[20] = 85;
        b
    })
    .unwrap();

    let bad = run_cli(&["check", dir_str, "--json"]);
    assert!(!bad.status.success());
    let val: Value = serde_json::from_slice(&bad.stdout).unwrap();
    let diags = val["diagnostics"].as_array().unwrap();
    for name in ["broken.wav", "cut.wav", "music.ogg", "float.wav"] {
        let found = diags.iter().find(|d| d["path"].as_str().unwrap().ends_with(name));
        let d = found.unwrap_or_else(|| panic!("no diagnostic for {name}: {diags:?}"));
        assert_eq!(d["kind"], "sound");
        assert!(d["message"].as_str().unwrap().contains("export it again"), "{d}");
    }
    assert!(!diags.iter().any(|d| d["path"].as_str().unwrap().ends_with("blip.wav") || d["path"].as_str().unwrap().ends_with("pick.ogg")), "{diags:?}");

    let one = run_cli(&["check", dir.join("broken.wav").to_str().unwrap()]);
    assert!(!one.status.success());
    assert!(String::from_utf8_lossy(&one.stdout).contains("ERROR [sound]"));
}

#[test]
fn check_rejects_a_settings_name_the_engine_does_not_claim() {
    let dir = temp_dir("setting_names");
    let file = dir.join("game.tuning.json");
    std::fs::write(&file, r##"{ "settings": { "lighting": true, "bloom": 0.3, "gi.cascades": 3, "cycle2.speed": 4 }, "tune": { "hero.jump": 4 } }"##).unwrap();
    let ok = run_cli(&["check", file.to_str().unwrap()]);
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stdout));

    std::fs::write(&file, r#"{ "settings": { "lightnig": true, "zzzz_nothing": 1 }, "tune": {} }"#).unwrap();
    let bad = run_cli(&["check", file.to_str().unwrap(), "--json"]);
    assert!(!bad.status.success());
    let val: Value = serde_json::from_slice(&bad.stdout).unwrap();
    let message = val["diagnostics"][0]["message"].as_str().unwrap();
    assert_eq!(val["diagnostics"][0]["kind"], "tuning");
    assert!(message.contains("settings.lightnig") && message.contains("did you mean 'lighting'?"), "{message}");
    assert!(message.contains("settings.zzzz_nothing") && message.contains("tuning.md"), "{message}");
}

#[test]
fn the_tuning_reference_lists_every_setting_name_check_accepts() {
    let doc = std::fs::read_to_string(repo_root().join("skills/voidlith/references/tuning.md")).unwrap();
    for name in voidlith_sim::setting_names::SETTING_NAMES {
        assert!(doc.split_whitespace().any(|w| w == *name), "skills/voidlith/references/tuning.md does not list '{name}'");
    }
}

#[test]
fn check_rejects_wrong_setting_types_unknown_choices_and_material_symbol_collisions() {
    let dir = temp_dir("parity");
    let tuning = dir.join("bad.tuning.json");
    std::fs::write(&tuning, r#"{ "settings": { "bloom": "potato", "dither_pattern": "bogus" } }"#).unwrap();

    let out = run_cli(&["check", tuning.to_str().unwrap(), "--json"]);
    assert!(!out.status.success());
    let val: Value = serde_json::from_slice(&out.stdout).unwrap();
    let msg = val["diagnostics"][0]["message"].as_str().unwrap();
    assert!(msg.contains("settings.bloom should be a number, not text"), "{msg}");
    assert!(msg.contains("settings.dither_pattern should be one of") && msg.contains("bayer4") && msg.contains("bogus"), "{msg}");

    // Custom material using `paint_read.wgsl` helpers passes.
    let ok_mat = dir.join("paint_ok.wgsl");
    std::fs::write(
        &ok_mat,
        "fn material(in: MaterialIn) -> MaterialOut {\n\
             var out = standard(in);\n\
             out.albedo = painted(out.albedo, 1u, vec2i(in.world));\n\
             return out;\n\
         }\n",
    )
    .unwrap();
    let ok = run_cli(&["check", ok_mat.to_str().unwrap(), "--json"]);
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stdout));

    // Custom material colliding with `sprite.wgsl` or `tilemap.wgsl` fails offline.
    for (file, body, target) in [
        ("collide_sprite.wgsl", "fn sprite_in(x: f32) -> f32 { return x; }\nfn material(in: MaterialIn) -> MaterialOut { return standard(in); }\n", "sprite"),
        ("collide_tile.wgsl", "fn tile_in(x: f32) -> f32 { return x; }\nfn material(in: MaterialIn) -> MaterialOut { return standard(in); }\n", "tilemap"),
    ] {
        let p = dir.join(file);
        std::fs::write(&p, body).unwrap();
        let bad = run_cli(&["check", p.to_str().unwrap(), "--json"]);
        assert!(!bad.status.success(), "{file} must fail voidlith check");
        let val: Value = serde_json::from_slice(&bad.stdout).unwrap();
        assert_eq!(val["diagnostics"][0]["kind"], "wgsl");
        let msg = val["diagnostics"][0]["message"].as_str().unwrap();
        assert!(msg.contains(target) || msg.contains("redefinition") || msg.contains("already defined"), "{file}: {msg}");
    }
}

fn write_ascii_bmfont(path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut text = String::from(
        "info face=\"ui\" size=8\ncommon lineHeight=8 base=6 scaleW=128 scaleH=128 pages=1\npage id=0 file=\"ui.png\"\n",
    );
    for code in 32u32..=126 {
        text.push_str(&format!(
            "char id={code} x=0 y=0 width=4 height=6 xoffset=0 yoffset=0 xadvance=5 page=0 chnl=15\n"
        ));
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn check_validates_locales_and_flags_missing_keys_and_missing_bmfont_glyphs() {
    let dir = temp_dir("locales");
    let lang_dir = dir.join("assets/lang");
    std::fs::create_dir_all(&lang_dir).unwrap();
    write_ascii_bmfont(&dir.join("assets/fonts/ui.fnt"));

    // 1. Clean matching locales using Rich Text markup & {name} placeholders pass.
    std::fs::write(
        lang_dir.join("en.json"),
        r#"{
  "menu.play": "{color:#ffdd00}Play{/} {player}",
  "menu.options": "[color:#aabbcc]Options[/color] [icon:gear]",
  "menu.quit": "Quit"
}"#,
    )
    .unwrap();
    std::fs::write(
        lang_dir.join("fr.json"),
        r#"{
  "menu.play": "{color:#ffdd00}Jouer{/} {player}",
  "menu.options": "[color:#aabbcc]Options[/color] [icon:gear]",
  "menu.quit": "Quitter"
}"#,
    )
    .unwrap();

    let ok_human = run_cli(&["check", dir.to_str().unwrap()]);
    assert!(
        ok_human.status.success(),
        "valid locales + BMFont must pass.\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&ok_human.stdout),
        String::from_utf8_lossy(&ok_human.stderr)
    );
    let ok_json = run_cli(&["check", dir.to_str().unwrap(), "--json"]);
    assert!(ok_json.status.success());
    let val: Value = serde_json::from_slice(&ok_json.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["summary"]["failed"], 0);
    assert_eq!(val["diagnostics"].as_array().unwrap().len(), 0);

    // 2. Break fr.json: omit "menu.quit" AND introduce 'é' and 'ç' absent from ASCII ui.fnt.
    std::fs::write(
        lang_dir.join("fr.json"),
        r#"{
  "menu.play": "{color:#ffdd00}Démarrer{/} {player}",
  "menu.options": "[color:#aabbcc]Aperçu[/color] [icon:gear]"
}"#,
    )
    .unwrap();

    let bad_human = run_cli(&["check", dir.to_str().unwrap()]);
    assert!(!bad_human.status.success(), "missing key + missing glyph must fail check");
    let human_text = String::from_utf8_lossy(&bad_human.stdout);
    assert!(human_text.contains("ERROR [locale]"), "{human_text}");
    assert!(human_text.contains("fr.json"), "{human_text}");
    assert!(human_text.contains("menu.quit"), "must flag missing key: {human_text}");
    assert!(human_text.contains('é') && human_text.contains('ç'), "must flag missing BMFont glyphs: {human_text}");

    let bad_json = run_cli(&["check", dir.to_str().unwrap(), "--json"]);
    assert!(!bad_json.status.success());
    let val: Value = serde_json::from_slice(&bad_json.stdout).expect("valid JSON");
    assert_eq!(val["ok"], false);
    let diags = val["diagnostics"].as_array().expect("diagnostics array");
    let fr_diags: Vec<&Value> = diags
        .iter()
        .filter(|d| d["kind"] == "locale" && d["severity"] == "error" && d["path"].as_str().unwrap_or("").ends_with("fr.json"))
        .collect();
    assert!(
        fr_diags.iter().any(|d| d["message"].as_str().unwrap_or("").contains("menu.quit")),
        "expected missing key diagnostic for fr.json: {diags:?}"
    );
    assert!(
        fr_diags.iter().any(|d| {
            let m = d["message"].as_str().unwrap_or("");
            m.contains('é') && m.contains('ç')
        }),
        "expected missing BMFont glyph diagnostic for fr.json: {diags:?}"
    );
    // en.json must have zero diagnostics (markup and {player} stripped cleanly).
    assert!(
        !diags.iter().any(|d| d["path"].as_str().unwrap_or("").ends_with("en.json")),
        "en.json should not produce false positives: {diags:?}"
    );

    // 3. Nested (non-flat) locale JSON is rejected as a locale error.
    let nested_dir = temp_dir("locales_nested");
    std::fs::create_dir_all(nested_dir.join("assets/lang")).unwrap();
    std::fs::write(nested_dir.join("assets/lang/en.json"), r#"{ "menu": { "play": "Play" } }"#).unwrap();
    let nested_out = run_cli(&["check", nested_dir.to_str().unwrap(), "--json"]);
    assert!(!nested_out.status.success());
    let nested_val: Value = serde_json::from_slice(&nested_out.stdout).expect("valid JSON");
    assert_eq!(nested_val["diagnostics"][0]["kind"], "locale");
}
