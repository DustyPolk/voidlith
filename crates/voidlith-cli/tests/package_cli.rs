use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-package-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn shared_target() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("e2e-package-cargo-target");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_voidlith"))
        .current_dir(dir)
        .args(args)
        .env("CARGO_TARGET_DIR", shared_target())
        .output()
        .expect("spawn voidlith")
}

fn cannot_open_a_window() -> Option<&'static str> {
    if std::env::var_os("VOIDLITH_NO_GPU").is_some() {
        return Some("VOIDLITH_NO_GPU is set");
    }
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Some("neither DISPLAY nor WAYLAND_DISPLAY is set");
    }
    None
}

fn scaffold(work: &Path, name_unique_among_tests: &str) -> PathBuf {
    let repo = repo_root();
    let out = cli(work, &["new", name_unique_among_tests, "--path", repo.to_str().unwrap(), "--skills", "none", "--json"]);
    assert!(out.status.success(), "voidlith new: {}", String::from_utf8_lossy(&out.stderr));
    work.join(name_unique_among_tests)
}

fn package(game: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["package", "--dir", game.to_str().unwrap(), "--json"];
    args.extend_from_slice(extra);
    let out = cli(game, &args);
    assert!(out.status.success(), "voidlith package {extra:?}: {}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    serde_json::from_slice(&out.stdout).expect("package prints JSON")
}

fn binary_in(package: &Value) -> PathBuf {
    Path::new(package["out"].as_str().unwrap()).join(package["binary"].as_str().unwrap())
}

fn run_game(binary: &Path, from: &Path, shot: &Path) -> Output {
    Command::new(binary)
        .current_dir(from)
        .env("VOIDLITH_FRAMES", "60")
        .env("VOIDLITH_SCREENSHOT", shot)
        .output()
        .expect("spawn the packaged game")
}

fn boot_line(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).lines().find(|l| l.contains("to the first frame")).unwrap_or_default().to_string()
}

fn folder_entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

const PROBE_SCRIPT: &str = "assets/probe.luau";

fn add_script_probe(game: &Path) {
    std::fs::write(game.join(PROBE_SCRIPT), "local Probe = {}\nreturn Probe\n").unwrap();
    let manifest = game.join("Cargo.toml");
    let toml = std::fs::read_to_string(&manifest).unwrap();
    assert!(toml.contains("features = [\"game-2d\"]"), "the scaffold's dependency changed");
    std::fs::write(manifest, toml.replacen("features = [\"game-2d\"]", "features = [\"game-2d\", \"lua\", \"rewind\"]", 1)).unwrap();
    let lib = game.join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).unwrap();
    let probe = format!(
        "let loaded = voidlith::script::Scripts::new(16).unwrap().load_file(\"probe\", \"{PROBE_SCRIPT}\");\n        std::fs::write(\"probe.txt\", format!(\"{{loaded:?}}\")).unwrap();\n        Self {{ pos:"
    );
    assert!(source.contains("Self { pos:"), "the scaffold's boot changed");
    std::fs::write(lib, source.replacen("Self { pos:", &probe, 1)).unwrap();
}

#[test]
fn an_embedded_game_starts_alone_in_an_empty_folder() {
    if let Some(why) = cannot_open_a_window() {
        eprintln!("SKIPPED an_embedded_game_starts_alone_in_an_empty_folder: {why}");
        return;
    }
    let work = temp_dir("embedded-alone");
    let game = scaffold(&work, "alone_game");
    add_script_probe(&game);
    let packaged = package(&game, &["--embed"]);
    assert_eq!(packaged["embedded"], true);
    assert!(packaged["files"].as_u64().unwrap() >= 1);
    let binary = binary_in(&packaged);
    assert_eq!(folder_entries(binary.parent().unwrap()), vec![binary.file_name().unwrap().to_string_lossy().into_owned()], "the folder holds the binary alone");

    let empty = work.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let alone = empty.join(binary.file_name().unwrap());
    std::fs::hard_link(&binary, &alone).unwrap();
    let elsewhere = work.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let shot = elsewhere.join("first-frame.png");
    let out = run_game(&alone, &elsewhere, &shot);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let boot = boot_line(&out);
    assert!(boot.contains("asset pack"), "boot line: {boot:?}");
    assert!(shot.is_file(), "no first frame was written");
    assert_eq!(std::fs::read_to_string(empty.join("probe.txt")).unwrap(), "Ok(())", "the script loaded from the pack, and the game wrote beside its binary");
    assert!(!elsewhere.join("probe.txt").exists(), "the game wrote into the folder it was started from");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("asset error"), "stderr: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_plain_package_after_an_embedded_one_carries_no_pack() {
    if let Some(why) = cannot_open_a_window() {
        eprintln!("SKIPPED a_plain_package_after_an_embedded_one_carries_no_pack: {why}");
        return;
    }
    let work = temp_dir("plain-after-embed");
    let game = scaffold(&work, "plain_after_game");
    let embedded = package(&game, &["--embed"]);
    let embedded_bytes = embedded["binary_bytes"].as_u64().unwrap();
    let plain = package(&game, &[]);
    assert_eq!(plain["embedded"], false);
    let binary = binary_in(&plain);
    let entries = folder_entries(binary.parent().unwrap());
    assert!(entries.contains(&"assets".to_string()), "assets/ is back beside the binary: {entries:?}");
    assert!(plain["binary_bytes"].as_u64().unwrap() <= embedded_bytes, "the plain binary is not larger than the embedded one");

    let shot = work.join("plain.png");
    let out = run_game(&binary, binary.parent().unwrap(), &shot);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let boot = boot_line(&out);
    assert!(boot.contains("to the first frame") && !boot.contains("asset pack"), "boot line: {boot:?}");
}

#[test]
fn package_and_web_refuse_dynamic_linking() {
    let work = temp_dir("refuse-dylib");
    let game = scaffold(&work, "dylib_game");
    let manifest = game.join("Cargo.toml");
    let toml = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, toml.replacen("features = [\"game-2d\"]", "features = [\"game-2d\", \"dynamic-linking\"]", 1)).unwrap();

    let pkg = cli(&game, &["package", "--dir", game.to_str().unwrap(), "--json"]);
    assert!(!pkg.status.success(), "package must refuse dynamic-linking");
    let pv: Value = serde_json::from_slice(&pkg.stdout).expect("package error JSON");
    assert_eq!(pv["ok"], false);
    assert!(pv["error"].as_str().unwrap_or_default().contains("dynamic-linking"), "unexpected error: {pv}");

    let web = cli(&game, &["web", "--dir", game.to_str().unwrap(), "--json"]);
    assert!(!web.status.success(), "web must refuse dynamic-linking");
    let wv: Value = serde_json::from_slice(&web.stdout).expect("web error JSON");
    assert_eq!(wv["ok"], false);
    assert!(wv["error"].as_str().unwrap_or_default().contains("dynamic-linking"), "unexpected error: {wv}");
}
