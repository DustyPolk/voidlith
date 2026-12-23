//! Black-box CLI subprocess tests for `voidlith sheet <action> ... [--json]`.

use voidlith_sim::assets::{PackFrame, PackOpts, decode_png, load_palette_colors, pack_sheet};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-sheet-{label}-{}-{id}", std::process::id()));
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

fn write_solid_png(path: &Path, w: u32, h: u32, rgba: [u8; 4]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let frame = PackFrame::new(w, h, rgba.repeat((w * h) as usize)).unwrap();
    let packed = pack_sheet(&[frame], PackOpts::strip()).unwrap();
    packed.write_png(path).unwrap();
}

fn write_four_frame_strip(path: &Path, fw: u32, fh: u32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let colors = [[220, 40, 40, 255], [40, 220, 40, 255], [40, 40, 220, 255], [220, 220, 40, 255]];
    let frames: Vec<PackFrame> = colors.iter().map(|&c| PackFrame::new(fw, fh, c.repeat((fw * fh) as usize)).unwrap()).collect();
    let packed = pack_sheet(&frames, PackOpts::strip()).unwrap();
    packed.write_png(path).unwrap();
}

#[test]
fn sheet_help_is_self_documenting_in_human_and_json_modes() {
    let top = run_cli(&["--help"]);
    assert!(top.status.success());
    let top_text = String::from_utf8_lossy(&top.stdout);
    assert!(top_text.contains("sheet") && top_text.contains("map"), "{top_text}");

    let human = run_cli(&["sheet", "--help"]);
    assert!(human.status.success(), "stderr: {}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8_lossy(&human.stdout);
    for needle in ["inspect", "new", "init", "grid", "tag", "duration", "pivot", "slice", "event", "pack", "quantize"] {
        assert!(text.contains(needle), "sheet --help missing '{needle}':\n{text}");
    }

    let json_out = run_cli(&["sheet", "--help", "--json"]);
    assert!(json_out.status.success());
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["command"], "help");
    assert!(val["usage"].as_str().unwrap().contains("quantize"));

    // Usage error returns exit code 2
    let usage_err = run_cli(&["sheet", "init", "--json"]);
    assert_eq!(usage_err.status.code(), Some(2));
    let ev: Value = serde_json::from_slice(&usage_err.stdout).expect("valid error JSON");
    assert_eq!(ev["ok"], false);
    assert_eq!(ev["command"], "cli");
}

#[test]
fn sheet_init_edit_tags_durations_pivot_slices_events_and_inspect_round_trip() {
    let dir = temp_dir("roundtrip");
    let png = dir.join("hero.png");
    let png_str = png.to_str().unwrap();
    write_four_frame_strip(&png, 16, 16);

    // 1. init with grid, duration, and pivot
    let init = run_cli(&[
        "sheet", "init", png_str, "--frame-w", "16", "--frame-h", "16", "--duration", "120", "--pivot", "8,16", "--json",
    ]);
    assert!(
        init.status.success(),
        "init failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&init.stdout),
        String::from_utf8_lossy(&init.stderr)
    );
    let val: Value = serde_json::from_slice(&init.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["command"], "sheet init");
    assert_eq!(val["frame_count"], 4);
    assert_eq!(val["frame_size"], serde_json::json!([16, 16]));
    assert_eq!(val["pivot"], serde_json::json!([8, 16]));
    assert!(dir.join("hero.json").is_file());

    // 2. tag add, rename, range, direction, repeat, duration, event, and delete
    let out = run_cli(&["sheet", "tag", png_str, "add", "idle", "--from", "0", "--to", "1", "--json"]);
    assert!(out.status.success(), "tag add: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "add", "tmp", "--from", "2", "--to", "3"]);
    assert!(out.status.success(), "tag add tmp: {}", String::from_utf8_lossy(&out.stderr));
    let out = run_cli(&["sheet", "tag", png_str, "rename", "tmp", "--to", "attack", "--json"]);
    assert!(out.status.success(), "tag rename: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "range", "attack", "--from", "1", "--to", "3", "--json"]);
    assert!(out.status.success(), "tag range: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "direction", "attack", "pingpong", "--json"]);
    assert!(out.status.success(), "tag direction: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "repeat", "attack", "2", "--json"]);
    assert!(out.status.success(), "tag repeat: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "duration", "attack", "--ms", "80", "--json"]);
    assert!(out.status.success(), "tag duration: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "event", "attack", "--event", "swing", "--json"]);
    assert!(out.status.success(), "tag event: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "tag", png_str, "add", "throwaway", "--from", "0", "--to", "0", "--json"]);
    assert!(out.status.success());
    let out = run_cli(&["sheet", "tag", png_str, "delete", "throwaway", "--json"]);
    assert!(out.status.success(), "tag delete: {}", String::from_utf8_lossy(&out.stdout));

    // 3. frame duration & pivot
    let out = run_cli(&["sheet", "duration", png_str, "--frame", "0", "--ms", "200", "--json"]);
    assert!(out.status.success(), "duration: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "pivot", png_str, "--x", "7", "--y", "15", "--json"]);
    assert!(out.status.success(), "pivot: {}", String::from_utf8_lossy(&out.stdout));

    // 4. slices: set (hitbox with frame + pivot + data), set 9-slice panel, add duplicate, remove
    let out = run_cli(&[
        "sheet", "slice", png_str, "set", "hitbox", "--bounds", "2,2,12,10", "--pivot", "6,5", "--frame", "1", "--data", "melee", "--json",
    ]);
    assert!(out.status.success(), "slice set hitbox: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&[
        "sheet", "slice", png_str, "set", "panel", "--bounds", "0,0,16,16", "--center", "4,4,8,8", "--json",
    ]);
    assert!(out.status.success(), "slice set panel: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "slice", png_str, "add", "extra", "--bounds", "1,1,4,4", "--json"]);
    assert!(out.status.success(), "slice add extra: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "slice", png_str, "remove", "extra", "--json"]);
    assert!(out.status.success(), "slice remove extra: {}", String::from_utf8_lossy(&out.stdout));

    // 5. frame events: set, add, clear
    let out = run_cli(&["sheet", "event", png_str, "set", "--frame", "1", "--event", "step", "--json"]);
    assert!(out.status.success(), "event set: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "event", png_str, "add", "--frame", "1", "--event", "dust", "--json"]);
    assert!(out.status.success(), "event add: {}", String::from_utf8_lossy(&out.stdout));
    let out = run_cli(&["sheet", "event", png_str, "set", "--frame", "3", "--event", "temp", "--json"]);
    assert!(out.status.success());
    let out = run_cli(&["sheet", "event", png_str, "clear", "--frame", "3", "--json"]);
    assert!(out.status.success(), "event clear: {}", String::from_utf8_lossy(&out.stdout));

    // 6. inspect (human + JSON)
    let human = run_cli(&["sheet", "inspect", png_str]);
    assert!(human.status.success(), "inspect human: {}", String::from_utf8_lossy(&human.stderr));
    let htxt = String::from_utf8_lossy(&human.stdout);
    assert!(htxt.contains("64x16") && htxt.contains("16x16"), "{htxt}");
    assert!(htxt.contains("attack") && htxt.contains("pingpong"), "{htxt}");
    assert!(htxt.contains("panel") && htxt.contains("center"), "{htxt}");
    assert!(htxt.contains("step") && htxt.contains("dust"), "{htxt}");

    let inspect = run_cli(&["sheet", "inspect", png_str, "--json"]);
    assert!(inspect.status.success(), "inspect json: {}", String::from_utf8_lossy(&inspect.stdout));
    let v: Value = serde_json::from_slice(&inspect.stdout).expect("valid JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "sheet inspect");
    assert_eq!(v["origin"], "sidecar");
    assert_eq!(v["image_size"], serde_json::json!([64, 16]));
    assert_eq!(v["frame_size"], serde_json::json!([16, 16]));
    assert_eq!(v["frame_count"], 4);
    assert_eq!(v["pivot"], serde_json::json!([7, 15]));
    assert_eq!(v["durations_ms"], serde_json::json!([200, 80, 80, 80]));

    let tags = v["tags"].as_array().unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(tags[0]["name"], "idle");
    assert_eq!(tags[1]["name"], "attack");
    assert_eq!(tags[1]["from"], 1);
    assert_eq!(tags[1]["to"], 3);
    assert_eq!(tags[1]["direction"], "pingpong");
    assert_eq!(tags[1]["repeat"], 2);
    assert_eq!(tags[1]["event"], "swing");

    let slices = v["slices"].as_array().unwrap();
    let hitbox = slices.iter().find(|s| s["name"] == "hitbox").expect("hitbox slice");
    assert_eq!(hitbox["data"], "melee");
    assert_eq!(hitbox["keys"][0]["frame"], 1);
    assert_eq!(hitbox["keys"][0]["bounds"], serde_json::json!({ "x": 2, "y": 2, "w": 12, "h": 10 }));
    assert_eq!(hitbox["keys"][0]["pivot"], serde_json::json!([6, 5]));

    let panel = slices.iter().find(|s| s["name"] == "panel").expect("panel slice");
    assert_eq!(panel["keys"][0]["bounds"], serde_json::json!({ "x": 0, "y": 0, "w": 16, "h": 16 }));
    assert_eq!(panel["keys"][0]["center"], serde_json::json!({ "x": 4, "y": 4, "w": 8, "h": 8 }));

    let events = v["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], serde_json::json!({ "frame": 1, "event": "step" }));
    assert_eq!(events[1], serde_json::json!({ "frame": 1, "event": "dust" }));

    // 7. Clear tag event & re-cut grid via `sheet grid`
    let clear_ev = run_cli(&["sheet", "tag", png_str, "event", "attack", "--clear", "--json"]);
    assert!(clear_ev.status.success());
    let regrid = run_cli(&["sheet", "grid", png_str, "--frame-w", "32", "--frame-h", "16", "--json"]);
    assert!(regrid.status.success(), "regrid: {}", String::from_utf8_lossy(&regrid.stdout));
    let after = run_cli(&["sheet", "inspect", png_str, "--json"]);
    assert!(after.status.success());
    let av: Value = serde_json::from_slice(&after.stdout).expect("valid JSON");
    assert_eq!(av["frame_count"], 2);
    assert_eq!(av["frame_size"], serde_json::json!([32, 16]));
    let attack_after = av["tags"].as_array().unwrap().iter().find(|t| t["name"] == "attack").expect("attack tag kept");
    assert!(attack_after["event"].is_null());
}

#[test]
fn sheet_inspect_works_on_real_aseprite_file() {
    let ase = repo_root().join("assets/slime.aseprite");
    let out = run_cli(&["sheet", "inspect", ase.to_str().unwrap(), "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(v["ok"], true);
    assert_eq!(v["origin"], "aseprite");
    assert!(v["frame_count"].as_u64().unwrap() >= 1);
}

#[test]
fn sheet_pack_and_quantize_produce_valid_assets() {
    let dir = temp_dir("pack_quantize");
    let f1 = dir.join("f1.png");
    let f2 = dir.join("f2.png");
    let f3 = dir.join("f3.png");
    write_solid_png(&f1, 8, 8, [205, 35, 45, 255]);
    write_solid_png(&f2, 8, 8, [45, 200, 55, 255]);
    write_solid_png(&f3, 8, 8, [50, 50, 210, 255]);

    let packed_png = dir.join("packed.png");
    let pack = run_cli(&[
        "sheet",
        "pack",
        "--out",
        packed_png.to_str().unwrap(),
        "--columns",
        "2",
        "--margin",
        "1",
        "--spacing",
        "2",
        "--sidecar",
        f1.to_str().unwrap(),
        f2.to_str().unwrap(),
        f3.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        pack.status.success(),
        "pack failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack.stdout),
        String::from_utf8_lossy(&pack.stderr)
    );
    let pv: Value = serde_json::from_slice(&pack.stdout).expect("valid JSON");
    assert_eq!(pv["ok"], true);
    assert_eq!(pv["command"], "sheet pack");
    // width = 1 + 8 + 2 + 8 + 1 = 20, height = 1 + 8 + 2 + 8 + 1 = 20
    assert_eq!(pv["image_size"], serde_json::json!([20, 20]));
    assert_eq!(pv["frame_size"], serde_json::json!([8, 8]));
    assert_eq!(pv["frame_count"], 3);
    assert_eq!(pv["columns"], 2);
    assert_eq!(pv["rows"], 2);
    assert!(dir.join("packed.json").is_file());

    // Quantize packed sheet onto a .hex palette
    let pal_path = dir.join("game.hex");
    std::fs::write(&pal_path, "#dc2828\n#28be3c\n#2832dc\n").unwrap();
    let quant_png = dir.join("quantized.png");
    let quant = run_cli(&[
        "sheet",
        "quantize",
        packed_png.to_str().unwrap(),
        "--palette",
        pal_path.to_str().unwrap(),
        "--out",
        quant_png.to_str().unwrap(),
        "--json",
    ]);
    assert!(
        quant.status.success(),
        "quantize failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&quant.stdout),
        String::from_utf8_lossy(&quant.stderr)
    );
    let qv: Value = serde_json::from_slice(&quant.stdout).expect("valid JSON");
    assert_eq!(qv["ok"], true);
    assert_eq!(qv["command"], "sheet quantize");
    assert_eq!(qv["image_size"], serde_json::json!([20, 20]));
    assert_eq!(qv["palette_colors"], 3);

    let colors = load_palette_colors(&pal_path).unwrap();
    let (qw, qh, qrgba) = decode_png(&quant_png).unwrap();
    assert_eq!((qw, qh), (20, 20));
    for px in qrgba.chunks_exact(4) {
        if px[3] > 0 {
            assert!(colors.contains(&[px[0], px[1], px[2]]), "pixel {px:?} not in palette");
        }
    }

    // Pack without --sidecar should omit sidecar file
    let strip_png = dir.join("strip.png");
    let strip = run_cli(&["sheet", "pack", "--out", strip_png.to_str().unwrap(), f1.to_str().unwrap(), f2.to_str().unwrap(), "--json"]);
    assert!(strip.status.success());
    let sv: Value = serde_json::from_slice(&strip.stdout).expect("valid JSON");
    assert!(sv["sidecar"].is_null());
    assert!(!dir.join("strip.json").exists());
}

#[test]
fn sheet_refuses_invalid_edits_without_modifying_files() {
    let dir = temp_dir("refusals");
    let png = dir.join("hero.png");
    let sc = dir.join("hero.json");
    let png_str = png.to_str().unwrap();
    write_four_frame_strip(&png, 16, 16);

    assert!(run_cli(&["sheet", "init", png_str, "--frame-w", "16", "--frame-h", "16"]).status.success());
    let before = std::fs::read_to_string(&sc).unwrap();

    // Out-of-bounds tag range
    let bad_tag = run_cli(&["sheet", "tag", png_str, "add", "bad", "--from", "0", "--to", "99", "--json"]);
    assert!(!bad_tag.status.success());
    let v: Value = serde_json::from_slice(&bad_tag.stdout).expect("valid error JSON");
    assert_eq!(v["ok"], false);
    assert_eq!(std::fs::read_to_string(&sc).unwrap(), before);

    // Out-of-frame pivot
    let bad_pivot = run_cli(&["sheet", "pivot", png_str, "--x", "100", "--y", "0", "--json"]);
    assert!(!bad_pivot.status.success());
    assert_eq!(std::fs::read_to_string(&sc).unwrap(), before);

    // Invalid 9-slice center outside bounds
    let bad_slice = run_cli(&[
        "sheet", "slice", png_str, "set", "bad9", "--bounds", "0,0,8,8", "--center", "4,4,8,8", "--json",
    ]);
    assert!(!bad_slice.status.success());
    assert_eq!(std::fs::read_to_string(&sc).unwrap(), before);

    // Invalid frame duration (0 ms)
    let bad_dur = run_cli(&["sheet", "duration", png_str, "--frame", "0", "--ms", "0", "--json"]);
    assert!(!bad_dur.status.success());
    assert_eq!(std::fs::read_to_string(&sc).unwrap(), before);

    // Out-of-range frame event
    let bad_ev = run_cli(&["sheet", "event", png_str, "set", "--frame", "10", "--event", "boom", "--json"]);
    assert!(!bad_ev.status.success());
    assert_eq!(std::fs::read_to_string(&sc).unwrap(), before);

    // Invalid quantize palette must not touch existing output file
    let dst = dir.join("existing.png");
    std::fs::write(&dst, b"SENTINEL").unwrap();
    let bad_pal = dir.join("bad.hex");
    std::fs::write(&bad_pal, "not_a_hex\n").unwrap();
    let bad_q = run_cli(&[
        "sheet",
        "quantize",
        png_str,
        "--palette",
        bad_pal.to_str().unwrap(),
        "--out",
        dst.to_str().unwrap(),
        "--json",
    ]);
    assert!(!bad_q.status.success());
    assert_eq!(std::fs::read(&dst).unwrap(), b"SENTINEL");

    // Refuses to overwrite a sidecar exported by another app (e.g. Aseprite)
    let ext_png = dir.join("ext.png");
    let ext_sc = dir.join("ext.json");
    write_solid_png(&ext_png, 8, 8, [255, 0, 0, 255]);
    let ext_json = r#"{ "frames": [{ "frame": { "x": 0, "y": 0, "w": 8, "h": 8 }, "sourceSize": { "w": 8, "h": 8 }, "duration": 100 }], "meta": { "app": "http://www.aseprite.org/", "image": "ext.png", "size": { "w": 8, "h": 8 } } }"#;
    std::fs::write(&ext_sc, ext_json).unwrap();
    let refused = run_cli(&["sheet", "tag", ext_png.to_str().unwrap(), "add", "idle", "--from", "0", "--to", "0", "--json"]);
    assert!(!refused.status.success());
    assert_eq!(std::fs::read_to_string(&ext_sc).unwrap(), ext_json);
}

#[test]
fn sheet_init_and_pack_sidecar_refuse_external_app_sidecar_without_partial_writes() {
    let dir = temp_dir("external_guard");
    let f1 = dir.join("f1.png");
    let f2 = dir.join("f2.png");
    write_solid_png(&f1, 8, 8, [220, 40, 40, 255]);
    write_solid_png(&f2, 8, 8, [40, 220, 40, 255]);

    // 1. Existing Aseprite sidecar + PNG: `sheet init` and `sheet pack --sidecar` both refuse and leave BOTH files byte-for-byte untouched.
    let ext_png = dir.join("ext.png");
    let ext_sc = dir.join("ext.json");
    write_solid_png(&ext_png, 8, 8, [10, 20, 30, 255]);
    let orig_png_bytes = std::fs::read(&ext_png).unwrap();
    let ext_json = b"{ \"frames\": [{ \"frame\": { \"x\": 0, \"y\": 0, \"w\": 8, \"h\": 8 }, \"sourceSize\": { \"w\": 8, \"h\": 8 }, \"duration\": 100 }], \"meta\": { \"app\": \"http://www.aseprite.org/\", \"image\": \"ext.png\", \"size\": { \"w\": 8, \"h\": 8 } } }";
    std::fs::write(&ext_sc, ext_json).unwrap();

    let init_refused = run_cli(&["sheet", "init", ext_png.to_str().unwrap(), "--frame-w", "8", "--frame-h", "8", "--json"]);
    assert_eq!(init_refused.status.code(), Some(1));
    assert_eq!(std::fs::read(&ext_sc).unwrap(), ext_json, "sheet init must not touch external sidecar");

    let pack_refused = run_cli(&[
        "sheet",
        "pack",
        "--out",
        ext_png.to_str().unwrap(),
        "--sidecar",
        f1.to_str().unwrap(),
        f2.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(pack_refused.status.code(), Some(1));
    let pv: Value = serde_json::from_slice(&pack_refused.stdout).expect("valid error JSON");
    assert_eq!(pv["ok"], false);
    assert_eq!(std::fs::read(&ext_sc).unwrap(), ext_json, "sheet pack --sidecar must not touch external sidecar");
    assert_eq!(std::fs::read(&ext_png).unwrap(), orig_png_bytes, "sheet pack --sidecar must not overwrite existing PNG when sidecar is refused");

    // 2. Existing Pixl sidecar with no PNG yet: `sheet pack --sidecar` must NOT write a partial PNG!
    let pixl_png = dir.join("pixl_sheet.png");
    let pixl_sc = dir.join("pixl_sheet.json");
    let pixl_json = b"{ \"frames\": [{ \"frame\": { \"x\": 0, \"y\": 0, \"w\": 8, \"h\": 8 }, \"sourceSize\": { \"w\": 8, \"h\": 8 }, \"duration\": 100 }], \"meta\": { \"app\": \"Pixl\", \"image\": \"pixl_sheet.png\", \"size\": { \"w\": 8, \"h\": 8 } } }";
    std::fs::write(&pixl_sc, pixl_json).unwrap();

    let pixl_refused = run_cli(&[
        "sheet",
        "pack",
        "--out",
        pixl_png.to_str().unwrap(),
        "--sidecar",
        f1.to_str().unwrap(),
        f2.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(pixl_refused.status.code(), Some(1));
    assert!(!pixl_png.exists(), "sheet pack --sidecar must not create a partial PNG when sidecar ownership is refused");
    assert_eq!(std::fs::read(&pixl_sc).unwrap(), pixl_json, "Pixl sidecar must stay byte-for-byte untouched");
}

#[test]
fn sheet_new_makes_a_placeholder_sheet_that_passes_check() {
    let dir = temp_dir("new_sheet");
    let png = dir.join("hero.png");
    let png_str = png.to_str().unwrap();

    let made = run_cli(&["sheet", "new", png_str, "--frames", "6", "--frame-w", "16", "--frame-h", "24", "--duration", "80", "--pivot", "8,24", "--json"]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let val: Value = serde_json::from_slice(&made.stdout).unwrap();
    assert_eq!(val["command"], "sheet new");
    assert_eq!(val["frame_count"], 6);
    assert_eq!(val["image_size"], serde_json::json!([96, 24]));

    let (width, height, rgba) = decode_png(&png).unwrap();
    assert_eq!((width, height), (96, 24));
    let pixel = |x: usize, y: usize| rgba[(y * 96 + x) * 4..][..4].to_vec();
    assert_eq!(pixel(8, 12)[3], 255, "opaque to draw over");
    assert_ne!(pixel(8, 12), pixel(16 + 8, 12), "each frame has its own colour");
    assert_ne!(pixel(0, 0), pixel(8, 12), "a darker border marks the cell");

    let inspect = run_cli(&["sheet", "inspect", png_str, "--json"]);
    let info: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(info["frame_count"], 6, "{info}");

    let check = run_cli(&["check", dir.to_str().unwrap()]);
    assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stdout));

    let before = std::fs::read(&png).unwrap();
    let again = run_cli(&["sheet", "new", png_str, "--frames", "2", "--frame-w", "8", "--frame-h", "8"]);
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("--force"), "{}", String::from_utf8_lossy(&again.stderr));
    assert_eq!(std::fs::read(&png).unwrap(), before, "a refusal changes nothing");

    let forced = run_cli(&["sheet", "new", png_str, "--frames", "2", "--frame-w", "8", "--frame-h", "8", "--columns", "1", "--force", "--json"]);
    assert!(forced.status.success());
    let val: Value = serde_json::from_slice(&forced.stdout).unwrap();
    assert_eq!((val["columns"].as_u64(), val["rows"].as_u64()), (Some(1), Some(2)));

    let none = run_cli(&["sheet", "new", dir.join("none.png").to_str().unwrap(), "--frames", "0", "--frame-w", "8", "--frame-h", "8"]);
    assert!(!none.status.success());
    assert!(!dir.join("none.png").exists());
}
