//! Black-box CLI subprocess tests for `voidlith map <action> ... [--json]` and end-to-end
//! `voidlith check` validation of assets authored with `voidlith sheet` and `voidlith map`.

use voidlith_sim::assets::{PackFrame, PackOpts, pack_sheet};
use voidlith_sim::tiled::TiledMap;
use voidlith_sim::world::tilemap::Prop;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-map-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_voidlith")).args(args).output().expect("spawn voidlith")
}

fn write_tileset_png(path: &Path, w: u32, h: u32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let frame = PackFrame::new(w, h, [140, 120, 100, 255].repeat((w * h) as usize)).unwrap();
    let packed = pack_sheet(&[frame], PackOpts::strip()).unwrap();
    packed.write_png(path).unwrap();
}

#[test]
fn map_help_is_self_documenting_in_human_and_json_modes() {
    let human = run_cli(&["map", "--help"]);
    assert!(human.status.success(), "stderr: {}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8_lossy(&human.stdout);
    for needle in ["inspect", "tileset", "create", "world", "fill", "object"] {
        assert!(text.contains(needle), "map --help missing '{needle}':\n{text}");
    }

    let json_out = run_cli(&["map", "--help", "--json"]);
    assert!(json_out.status.success());
    let val: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    assert_eq!(val["ok"], true);
    assert_eq!(val["command"], "help");
    assert!(val["usage"].as_str().unwrap().contains("set-prop"));
}

#[test]
fn map_tileset_create_fill_object_world_and_inspect_round_trip() {
    let dir = temp_dir("roundtrip");
    let tiles_png = dir.join("tiles.png");
    write_tileset_png(&tiles_png, 32, 16);

    let tsj = dir.join("tiles.tsj");
    let tsj_str = tsj.to_str().unwrap();

    // 1. Create tileset with per-tile solid & material
    let out = run_cli(&[
        "map", "tileset", tsj_str, "--name", "dungeon", "--image", "tiles.png", "--tile-w", "16", "--tile-h", "16", "--columns", "2", "--count", "2", "--solid", "0", "--material", "0:stone", "--material", "1:dirt", "--json",
    ]);
    assert!(
        out.status.success(),
        "tileset failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let tv: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(tv["ok"], true);
    assert_eq!(tv["command"], "map tileset");
    assert_eq!(tv["tile_count"], 2);

    // Inspect tileset
    let ins_ts = run_cli(&["map", "inspect", tsj_str, "--json"]);
    assert!(ins_ts.status.success(), "inspect tsj: {}", String::from_utf8_lossy(&ins_ts.stdout));
    let itv: Value = serde_json::from_slice(&ins_ts.stdout).expect("valid JSON");
    assert_eq!(itv["ok"], true);
    assert_eq!(itv["kind"], "tileset");
    assert_eq!(itv["tile_count"], 2);
    assert_eq!(itv["tile_size"], serde_json::json!([16, 16]));

    // 2. Create map with tileset, tile layers, and object layer
    let room1 = dir.join("room1.tmj");
    let room1_str = room1.to_str().unwrap();
    let out = run_cli(&[
        "map", "create", room1_str, "--width", "6", "--height", "4", "--tile-w", "16", "--tile-h", "16", "--tileset", "1:tiles.tsj", "--tile-layer", "ground", "--object-layer", "entities", "--json",
    ]);
    assert!(
        out.status.success(),
        "create failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mv: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(mv["ok"], true);
    assert_eq!(mv["command"], "map create");
    assert_eq!(mv["size"], serde_json::json!([6, 4]));
    assert_eq!(mv["tile_size"], serde_json::json!([16, 16]));

    // 3. Fill rect + single cell on tile layer
    let out = run_cli(&["map", "fill", room1_str, "--layer", "ground", "--gid", "1", "--rect", "0,3,6,1", "--json"]);
    assert!(out.status.success(), "fill rect: {}", String::from_utf8_lossy(&out.stdout));
    let fv: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(fv["cells_written"], 6);

    let out = run_cli(&["map", "fill", room1_str, "--layer", "ground", "--gid", "2", "--cell", "2,2", "--json"]);
    assert!(out.status.success(), "fill cell: {}", String::from_utf8_lossy(&out.stdout));
    let fv: Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(fv["cells_written"], 1);

    // 4. Object edits: add light + solid, move, resize, set-prop (float, color, string), delete
    let add_light = run_cli(&["map", "object", room1_str, "add", "light", "--x", "32", "--y", "16", "--json"]);
    assert!(add_light.status.success(), "add light: {}", String::from_utf8_lossy(&add_light.stdout));
    let lv: Value = serde_json::from_slice(&add_light.stdout).expect("valid JSON");
    let light_id = lv["id"].as_u64().expect("assigned id");
    assert_eq!(light_id, 1);

    let move_light = run_cli(&["map", "object", room1_str, "move", "1", "--x", "48", "--y", "24", "--json"]);
    assert!(move_light.status.success(), "move light: {}", String::from_utf8_lossy(&move_light.stdout));

    let prop_rad = run_cli(&["map", "object", room1_str, "set-prop", "1", "radius", "96", "--json"]);
    assert!(prop_rad.status.success(), "set-prop radius: {}", String::from_utf8_lossy(&prop_rad.stdout));

    let prop_col = run_cli(&["map", "object", room1_str, "set-prop", "1", "color", "#ff8844", "--json"]);
    assert!(prop_col.status.success(), "set-prop color: {}", String::from_utf8_lossy(&prop_col.stdout));

    let add_solid = run_cli(&["map", "object", room1_str, "add", "solid", "--x", "16", "--y", "32", "--json"]);
    assert!(add_solid.status.success(), "add solid: {}", String::from_utf8_lossy(&add_solid.stdout));
    let sv: Value = serde_json::from_slice(&add_solid.stdout).expect("valid JSON");
    assert_eq!(sv["id"], 2);

    let resize_solid = run_cli(&["map", "object", room1_str, "resize", "2", "--w", "48", "--h", "16", "--json"]);
    assert!(resize_solid.status.success(), "resize solid: {}", String::from_utf8_lossy(&resize_solid.stdout));

    let add_tmp = run_cli(&["map", "object", room1_str, "add", "spawn", "--x", "8", "--y", "8", "--json"]);
    assert!(add_tmp.status.success());
    let del_tmp = run_cli(&["map", "object", room1_str, "delete", "3", "--json"]);
    assert!(del_tmp.status.success(), "delete tmp: {}", String::from_utf8_lossy(&del_tmp.stdout));

    // 5. Inspect map (human + JSON)
    let human = run_cli(&["map", "inspect", room1_str]);
    assert!(human.status.success(), "inspect human: {}", String::from_utf8_lossy(&human.stderr));
    let htxt = String::from_utf8_lossy(&human.stdout);
    assert!(htxt.contains("6x4") && htxt.contains("16x16"), "{htxt}");
    assert!(htxt.contains("ground") && htxt.contains("entities"), "{htxt}");
    assert!(htxt.contains("light") && htxt.contains("solid"), "{htxt}");

    let ins_map = run_cli(&["map", "inspect", room1_str, "--json"]);
    assert!(ins_map.status.success(), "inspect map json: {}", String::from_utf8_lossy(&ins_map.stdout));
    let imv: Value = serde_json::from_slice(&ins_map.stdout).expect("valid JSON");
    assert_eq!(imv["ok"], true);
    assert_eq!(imv["kind"], "map");
    assert_eq!(imv["size"], serde_json::json!([6, 4]));
    assert_eq!(imv["pixel_size"], serde_json::json!([96, 64]));
    assert_eq!(imv["tile_layers"][0]["name"], "ground");
    assert_eq!(imv["tile_layers"][0]["non_empty_cells"], 7);
    let objs = imv["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 2);
    assert_eq!(objs[0]["id"], 1);
    assert_eq!(objs[0]["class"], "light");
    assert_eq!(objs[0]["pos"], serde_json::json!([48.0, 24.0]));
    assert_eq!(objs[1]["id"], 2);
    assert_eq!(objs[1]["class"], "solid");
    assert_eq!(objs[1]["size"], serde_json::json!([48.0, 16.0]));

    // 6. Create second room + world with negative coordinates and explicit size
    let room2 = dir.join("room2.tmj");
    assert!(
        run_cli(&[
            "map", "create", room2.to_str().unwrap(), "--width", "6", "--height", "4", "--tile-w", "16", "--tile-h", "16", "--tileset", "1:tiles.tsj", "--tile-layer", "ground",
        ])
        .status
        .success()
    );

    let world = dir.join("overworld.world");
    let world_str = world.to_str().unwrap();
    let refused = run_cli(&["map", "world", world_str, "--map", "room1.tmj:0,0", "--map", "room9.tmj:96,0"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("map 'room9.tmj' does not exist"), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(!world.exists(), "a refused world writes nothing");

    let wout = run_cli(&[
        "map", "world", world_str, "--map", "room1.tmj:0,0:96,64", "--map", "room2.tmj:-96,0", "--json",
    ]);
    assert!(
        wout.status.success(),
        "world failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&wout.stdout),
        String::from_utf8_lossy(&wout.stderr)
    );
    let wv: Value = serde_json::from_slice(&wout.stdout).expect("valid JSON");
    assert_eq!(wv["ok"], true);
    assert_eq!(wv["command"], "map world");
    assert_eq!(wv["maps"].as_array().unwrap().len(), 2);

    // Inspect world
    let ins_world = run_cli(&["map", "inspect", world_str, "--json"]);
    assert!(ins_world.status.success(), "inspect world: {}", String::from_utf8_lossy(&ins_world.stdout));
    let iwv: Value = serde_json::from_slice(&ins_world.stdout).expect("valid JSON");
    assert_eq!(iwv["kind"], "world");
    assert_eq!(iwv["maps"][0]["pos"], serde_json::json!([0.0, 0.0]));
    assert_eq!(iwv["maps"][1]["pos"], serde_json::json!([-96.0, 0.0]));

    // Whole-layer fill (no --rect or --cell) + negative object coords + explicit --type string
    let fill_all = run_cli(&["map", "fill", room2.to_str().unwrap(), "--layer", "ground", "--gid", "1", "--json"]);
    assert!(fill_all.status.success(), "fill all: {}", String::from_utf8_lossy(&fill_all.stdout));
    let fav: Value = serde_json::from_slice(&fill_all.stdout).expect("valid JSON");
    assert_eq!(fav["cells_written"], 24);

    let neg_move = run_cli(&["map", "object", room1_str, "move", "1", "--x", "-16", "--y", "-8", "--json"]);
    assert!(neg_move.status.success(), "neg move: {}", String::from_utf8_lossy(&neg_move.stdout));
    let custom_str = run_cli(&["map", "object", room1_str, "set-prop", "1", "tag", "42", "--type", "string", "--json"]);
    assert!(custom_str.status.success(), "set-prop string: {}", String::from_utf8_lossy(&custom_str.stdout));
    let neg_num = run_cli(&["map", "object", room1_str, "set-prop", "1", "offset_x", "-5", "--json"]);
    assert!(neg_num.status.success(), "set-prop neg num: {}", String::from_utf8_lossy(&neg_num.stdout));
}

#[test]
fn map_refuses_invalid_edits_without_modifying_files() {
    let dir = temp_dir("refusals");
    let tiles_png = dir.join("tiles.png");
    write_tileset_png(&tiles_png, 16, 16);

    let tsj = dir.join("tiles.tsj");
    assert!(
        run_cli(&[
            "map", "tileset", tsj.to_str().unwrap(), "--name", "t", "--image", "tiles.png", "--tile-w", "16", "--tile-h", "16", "--columns", "1", "--count", "1",
        ])
        .status
        .success()
    );

    let map = dir.join("room.tmj");
    let map_str = map.to_str().unwrap();
    assert!(
        run_cli(&[
            "map", "create", map_str, "--width", "4", "--height", "4", "--tile-w", "16", "--tile-h", "16", "--tileset", "1:tiles.tsj", "--tile-layer", "ground", "--object-layer", "entities",
        ])
        .status
        .success()
    );
    assert!(run_cli(&["map", "object", map_str, "add", "light", "--x", "16", "--y", "16"]).status.success());

    let before_map = std::fs::read_to_string(&map).unwrap();

    // Missing layer name
    let bad_layer = run_cli(&["map", "fill", map_str, "--layer", "nonexistent", "--gid", "1", "--json"]);
    assert!(!bad_layer.status.success());
    let v: Value = serde_json::from_slice(&bad_layer.stdout).expect("valid error JSON");
    assert_eq!(v["ok"], false);
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Out-of-bounds rect
    let bad_rect = run_cli(&["map", "fill", map_str, "--layer", "ground", "--gid", "1", "--rect", "2,2,4,4", "--json"]);
    assert!(!bad_rect.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Out-of-bounds cell
    let bad_cell = run_cli(&["map", "fill", map_str, "--layer", "ground", "--gid", "1", "--cell", "9,0", "--json"]);
    assert!(!bad_cell.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Invalid object class
    let bad_class = run_cli(&["map", "object", map_str, "add", "not_a_class", "--x", "0", "--y", "0", "--json"]);
    assert!(!bad_class.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Nonexistent object id
    let bad_id = run_cli(&["map", "object", map_str, "move", "999", "--x", "0", "--y", "0", "--json"]);
    assert!(!bad_id.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Resizing a point object (light) is refused
    let bad_resize = run_cli(&["map", "object", map_str, "resize", "1", "--w", "16", "--h", "16", "--json"]);
    assert!(!bad_resize.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Invalid enum value on light.shadow
    let bad_prop = run_cli(&["map", "object", map_str, "set-prop", "1", "shadow", "fuzzy", "--json"]);
    assert!(!bad_prop.status.success());
    assert_eq!(std::fs::read_to_string(&map).unwrap(), before_map);

    // Creating a tileset referencing a missing image must not write output file
    let bad_tsj = dir.join("missing_img.tsj");
    let bad_ts = run_cli(&[
        "map", "tileset", bad_tsj.to_str().unwrap(), "--name", "bad", "--image", "missing.png", "--tile-w", "16", "--tile-h", "16", "--columns", "1", "--count", "1", "--json",
    ]);
    assert!(!bad_ts.status.success());
    assert!(!bad_tsj.exists());
}

#[test]
fn end_to_end_sheet_and_map_authored_project_passes_voidlith_check() {
    let dir = temp_dir("e2e_check");
    std::fs::create_dir_all(dir.join("sprites")).unwrap();
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("palettes")).unwrap();

    // Palette
    let pal = dir.join("palettes/main.hex");
    std::fs::write(&pal, "#181425\n#e43b44\n#63c74d\n#0099db\n").unwrap();

    // Create two frame PNGs, pack them with --sidecar, quantize, and author tags/slices/events
    let f0 = dir.join("sprites/f0.png");
    let f1 = dir.join("sprites/f1.png");
    write_tileset_png(&f0, 16, 16);
    write_tileset_png(&f1, 16, 16);

    let hero = dir.join("sprites/hero.png");
    assert!(
        run_cli(&[
            "sheet", "pack", "--out", hero.to_str().unwrap(), "--sidecar", f0.to_str().unwrap(), f1.to_str().unwrap(),
        ])
        .status
        .success()
    );
    assert!(
        run_cli(&[
            "sheet", "quantize", hero.to_str().unwrap(), "--palette", pal.to_str().unwrap(), "--out", hero.to_str().unwrap(),
        ])
        .status
        .success()
    );
    assert!(run_cli(&["sheet", "tag", hero.to_str().unwrap(), "add", "idle", "--from", "0", "--to", "1"]).status.success());
    assert!(run_cli(&["sheet", "pivot", hero.to_str().unwrap(), "--x", "8", "--y", "16"]).status.success());
    assert!(
        run_cli(&["sheet", "slice", hero.to_str().unwrap(), "set", "panel", "--bounds", "0,0,16,16", "--center", "4,4,8,8"])
            .status
            .success()
    );
    assert!(run_cli(&["sheet", "event", hero.to_str().unwrap(), "set", "--frame", "1", "--event", "step"]).status.success());

    // Create tileset, map, fill tiles, place objects, and create .world
    let tiles_png = dir.join("maps/tiles.png");
    write_tileset_png(&tiles_png, 32, 16);
    let tsj = dir.join("maps/tiles.tsj");
    assert!(
        run_cli(&[
            "map", "tileset", tsj.to_str().unwrap(), "--name", "tiles", "--image", "tiles.png", "--tile-w", "16", "--tile-h", "16", "--columns", "2", "--count", "2", "--solid", "0",
        ])
        .status
        .success()
    );

    let level = dir.join("maps/level1.tmj");
    assert!(
        run_cli(&[
            "map", "create", level.to_str().unwrap(), "--width", "8", "--height", "6", "--tile-w", "16", "--tile-h", "16", "--tileset", "1:tiles.tsj", "--tile-layer", "ground", "--object-layer", "entities",
        ])
        .status
        .success()
    );
    assert!(run_cli(&["map", "fill", level.to_str().unwrap(), "--layer", "ground", "--gid", "1", "--rect", "0,5,8,1"]).status.success());
    assert!(run_cli(&["map", "object", level.to_str().unwrap(), "add", "player", "--x", "16", "--y", "64"]).status.success());
    assert!(run_cli(&["map", "object", level.to_str().unwrap(), "add", "light", "--x", "64", "--y", "32"]).status.success());
    assert!(run_cli(&["map", "object", level.to_str().unwrap(), "set-prop", "2", "radius", "80"]).status.success());

    let world = dir.join("maps/game.world");
    assert!(run_cli(&["map", "world", world.to_str().unwrap(), "--map", "level1.tmj:0,0"]).status.success());

    // Now run `voidlith check` across the entire generated directory!
    let check = run_cli(&["check", dir.to_str().unwrap(), "--json"]);
    assert!(
        check.status.success(),
        "voidlith check failed on CLI-authored assets:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let cv: Value = serde_json::from_slice(&check.stdout).expect("valid JSON");
    assert_eq!(cv["ok"], true);
    assert_eq!(cv["summary"]["failed"], 0);
    assert!(cv["summary"]["passed"].as_u64().unwrap() >= 8, "expected all authored assets validated: {cv}");
}

#[test]
fn map_layer_props_and_named_entry_objects_round_trip_through_tiled_map_read() {
    let dir = temp_dir("layer_props_and_entries");
    let tiles_png = dir.join("tiles.png");
    write_tileset_png(&tiles_png, 32, 16);
    let tsj = dir.join("tiles.tsj");
    assert!(
        run_cli(&[
            "map", "tileset", tsj.to_str().unwrap(), "--name", "tiles", "--image", "tiles.png", "--tile-w", "16", "--tile-h", "16", "--columns", "2", "--count", "2",
        ])
        .status
        .success()
    );

    let map_path = dir.join("dungeon.tmj");
    let map_str = map_path.to_str().unwrap();

    // 1. Create map with --layer-prop on tile layers
    let create = run_cli(&[
        "map",
        "create",
        map_str,
        "--width",
        "8",
        "--height",
        "6",
        "--tile-w",
        "16",
        "--tile-h",
        "16",
        "--tileset",
        "1:tiles.tsj",
        "--tile-layer",
        "bg",
        "--solid-layer",
        "walls",
        "--terrain-layer",
        "ground",
        "--layer-prop",
        "walls:layer=10",
        "--layer-prop",
        "walls:zone=crypt",
        "--object-layer",
        "entities",
        "--json",
    ]);
    assert!(
        create.status.success(),
        "create with --layer-prop failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&create.stdout),
        String::from_utf8_lossy(&create.stderr)
    );

    // 2. Edit tile-layer custom properties in place via `map layer-prop`
    let lp1 = run_cli(&["map", "layer-prop", map_str, "--layer", "bg", "layer", "2", "--type", "int", "--json"]);
    assert!(lp1.status.success(), "layer-prop int: {}", String::from_utf8_lossy(&lp1.stdout));
    let v1: Value = serde_json::from_slice(&lp1.stdout).expect("valid JSON");
    assert_eq!(v1["ok"], true);
    assert_eq!(v1["command"], "map layer-prop");
    assert_eq!(v1["changed"], true);

    let lp2 = run_cli(&[
        "map", "layer-prop", map_str, "--layer", "ground", "material", "shaders/moss.wgsl", "--type", "file", "--json",
    ]);
    assert!(lp2.status.success(), "layer-prop file: {}", String::from_utf8_lossy(&lp2.stdout));

    let lp3 = run_cli(&["map", "layer-prop", map_str, "--layer", "ground", "friction", "0.75", "--json"]);
    assert!(lp3.status.success(), "layer-prop float: {}", String::from_utf8_lossy(&lp3.stdout));

    // Re-setting same value is a no-op (`changed == false`)
    let lp_noop = run_cli(&["map", "layer-prop", map_str, "--layer", "ground", "friction", "0.75", "--json"]);
    assert!(lp_noop.status.success());
    let vn: Value = serde_json::from_slice(&lp_noop.stdout).expect("valid JSON");
    assert_eq!(vn["changed"], false);

    // 3. Author named `entry` objects via `--name` on `object add` and via `object rename`
    let add_start = run_cli(&[
        "map", "object", map_str, "add", "entry", "--name", "start", "--x", "48", "--y", "64", "--json",
    ]);
    assert!(add_start.status.success(), "add entry --name: {}", String::from_utf8_lossy(&add_start.stdout));
    let av: Value = serde_json::from_slice(&add_start.stdout).expect("valid JSON");
    assert_eq!(av["id"], 1);
    assert_eq!(av["name"], "start");

    let add_second = run_cli(&["map", "object", map_str, "add", "entry", "--x", "112", "--y", "64", "--json"]);
    assert!(add_second.status.success(), "add second entry: {}", String::from_utf8_lossy(&add_second.stdout));
    let ren = run_cli(&["map", "object", map_str, "rename", "2", "east", "--json"]);
    assert!(ren.status.success(), "rename entry: {}", String::from_utf8_lossy(&ren.stdout));
    let rv: Value = serde_json::from_slice(&ren.stdout).expect("valid JSON");
    assert_eq!(rv["action"], "rename");
    assert_eq!(rv["name"], "east");
    assert_eq!(rv["changed"], true);

    // 4. Verify directly through `TiledMap::read`!
    let parsed = TiledMap::read(&map_path).expect("TiledMap::read should succeed");
    let bg = parsed.layer("bg").expect("bg layer");
    assert_eq!(bg.prop("layer"), Some(&Prop::Number(2.0)));

    let walls = parsed.layer("walls").expect("walls layer");
    assert_eq!(walls.prop("solid"), Some(&Prop::Bool(true)));
    assert_eq!(walls.prop("layer"), Some(&Prop::Number(10.0)));
    assert_eq!(walls.prop("zone"), Some(&Prop::Text("crypt".into())));

    let ground = parsed.layer("ground").expect("ground layer");
    assert_eq!(ground.prop("terrain"), Some(&Prop::Bool(true)));
    assert_eq!(ground.prop("friction"), Some(&Prop::Number(0.75)));
    assert!(matches!(ground.prop("material"), Some(Prop::File(p)) if p.ends_with("shaders/moss.wgsl")));

    assert_eq!(parsed.objects.len(), 2);
    assert_eq!(parsed.objects[0].class, "entry");
    assert_eq!(parsed.objects[0].name, "start");
    assert_eq!(parsed.objects[1].class, "entry");
    assert_eq!(parsed.objects[1].name, "east");

    // 5. Refusals leave disk byte-for-byte untouched
    let before = std::fs::read_to_string(&map_path).unwrap();
    let bad_lp = run_cli(&["map", "layer-prop", map_str, "--layer", "entities", "solid", "true", "--json"]);
    assert!(!bad_lp.status.success());
    assert_eq!(std::fs::read_to_string(&map_path).unwrap(), before);

    let bad_ren = run_cli(&["map", "object", map_str, "rename", "999", "ghost", "--json"]);
    assert!(!bad_ren.status.success());
    assert_eq!(std::fs::read_to_string(&map_path).unwrap(), before);

    let bad_create_path = dir.join("never.tmj");
    let bad_create = run_cli(&[
        "map",
        "create",
        bad_create_path.to_str().unwrap(),
        "--width",
        "4",
        "--height",
        "4",
        "--tile-w",
        "16",
        "--tile-h",
        "16",
        "--tile-layer",
        "bg",
        "--layer-prop",
        "missing:layer=1",
        "--json",
    ]);
    assert!(!bad_create.status.success());
    assert!(!bad_create_path.exists());
}

const GAME_PROJECT: &str = r##"{
    "propertyTypes": [
        {
            "id": 1,
            "name": "coin",
            "type": "class",
            "useAs": ["object"],
            "members": [
                {"name": "value", "type": "int", "value": 1},
                {"name": "chime", "type": "file", "value": ""}
            ]
        }
    ]
}"##;

fn object_map(dir: &Path) -> PathBuf {
    let map = dir.join("level.tmj");
    let made = run_cli(&["map", "create", map.to_str().unwrap(), "--width", "4", "--height", "4", "--tile-w", "16", "--tile-h", "16", "--object-layer", "things"]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    map
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_game_declares_its_own_object_classes_in_its_tiled_project() {
    let dir = temp_dir("game_classes");
    let map = object_map(&dir);
    let m = map.to_str().unwrap();

    let refused = run_cli(&["map", "object", m, "add", "coin", "--x", "16", "--y", "16"]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("player, spawn"), "{}", stderr(&refused));

    std::fs::write(dir.join("game.tiled-project"), GAME_PROJECT).unwrap();
    let added = run_cli(&["map", "object", m, "add", "coin", "--x", "16", "--y", "16", "--name", "first", "--json"]);
    assert!(added.status.success(), "{}", stderr(&added));
    assert!(std::fs::read_to_string(&map).unwrap().contains("\"coin\""));

    let value = run_cli(&["map", "object", m, "set-prop", "1", "value", "5"]);
    assert!(value.status.success(), "{}", stderr(&value));
    let parsed = TiledMap::read(&map).unwrap();
    assert_eq!(parsed.objects[0].prop("value"), Some(&Prop::Number(5.0)), "typed as the game's int member");

    let typo = run_cli(&["map", "object", m, "add", "coinn", "--x", "0", "--y", "0"]);
    assert!(!typo.status.success());
    let message = stderr(&typo);
    assert!(message.contains("'coinn' is not an object class") && message.contains("coin"), "{message}");

    std::fs::write(dir.join("game.tiled-project"), "{bad").unwrap();
    let broken = run_cli(&["map", "object", m, "add", "coin", "--x", "0", "--y", "0"]);
    assert!(!broken.status.success());
    assert!(stderr(&broken).contains("game.tiled-project: is not JSON"), "{}", stderr(&broken));
}

#[test]
fn an_object_takes_a_file_property_like_a_layer_does() {
    let dir = temp_dir("object_file_prop");
    let map = object_map(&dir);
    let m = map.to_str().unwrap();
    assert!(run_cli(&["map", "object", m, "add", "sound", "--x", "16", "--y", "16"]).status.success());

    let set = run_cli(&["map", "object", m, "set-prop", "1", "file", "../audio/blip.wav", "--type", "file"]);
    assert!(set.status.success(), "{}", stderr(&set));
    let text = std::fs::read_to_string(&map).unwrap();
    assert!(text.contains("\"type\":\"file\"") && text.contains("../audio/blip.wav"), "{text}");

    let again = run_cli(&["map", "object", m, "set-prop", "1", "file", "../audio/blip.wav", "--json"]);
    let json: Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(json["changed"], false, "the same file again changes nothing");

    let wrong = run_cli(&["map", "object", m, "set-prop", "1", "volume", "../audio/blip.wav", "--type", "file"]);
    assert!(!wrong.status.success(), "a file is not a float");
}
