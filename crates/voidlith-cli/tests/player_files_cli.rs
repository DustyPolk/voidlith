use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CRATE: &str = "player_files_pkg";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn scratch() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("player-files-cli")
}

fn has_display() -> bool {
    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn set_writable(dir: &Path, writable: bool) {
    let status = Command::new("chmod").arg("-R").arg(if writable { "u+w" } else { "a-w" }).arg(dir).status().expect("spawn chmod");
    assert!(status.success());
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_voidlith"))
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", scratch().join("target"))
        .args(args)
        .output()
        .expect("spawn voidlith");
    assert!(out.status.success(), "voidlith {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}

fn scaffold(game: &Path) {
    std::fs::create_dir_all(scratch()).unwrap();
    cli(&scratch(), &["new", CRATE, "--path", repo_root().to_str().unwrap()]);
    std::fs::copy(repo_root().join("crates/voidlith-cli/tests/fixtures/player_files.rs"), game.join("src/main.rs")).unwrap();
    let manifest = game.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("features = [\"game-2d\"]"), "Cargo.toml:\n{text}");
    let text = text.replace("features = [\"game-2d\"]", "features = [\"game-2d\", \"bugs\"]").replace(
        "[dependencies]\n",
        "[features]\ndefault = [\"bugs\"]\nbugs = [\"voidlith/bugs\"]\n\n[dependencies]\nweb-time = \"1\"\n",
    );
    std::fs::write(manifest, text).unwrap();
}

struct Package(PathBuf);

impl Package {
    fn build() -> Package {
        let game = scratch().join(CRATE);
        let package = scratch().join("package");
        for old in [&game, &package] {
            if old.exists() {
                set_writable(old, true);
                std::fs::remove_dir_all(old).unwrap();
            }
        }
        scaffold(&game);
        cli(&game, &["package", "--out", package.to_str().unwrap()]);
        assert!(package.join(CRATE).is_file() && package.join("assets").is_dir(), "the package folder: {package:?}");
        let package = Package(package);
        set_writable(&package.0, false);
        package
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = Command::new("chmod").arg("-R").arg("u+w").arg(&self.0).status();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn run(package: &Path, env: &[(&str, &Path)], extra: &[&str]) -> (Output, String) {
    let mut cmd = Command::new(package.join(CRATE));
    cmd.current_dir(package).env_clear().env("VOIDLITH_FRAMES", "150").args(extra);
    for name in ["DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    for (name, value) in env {
        cmd.env(name, value);
    }
    let out = cmd.output().expect("spawn the packaged game");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    println!("{stderr}");
    (out, stderr)
}

#[test]
fn a_packaged_game_in_a_read_only_folder_saves_its_bug_report_only_in_the_player_folder() {
    if !has_display() || !cfg!(unix) {
        println!("SKIPPED a_packaged_game_in_a_read_only_folder_saves_its_bug_report_only_in_the_player_folder: it needs a display and chmod");
        return;
    }
    let package = Package::build();
    saves_its_bug_report_in_the_player_folder(&package.0);
    with_no_player_folder_writes_nothing_beside_its_binary(&package.0);
}

fn saves_its_bug_report_in_the_player_folder(package: &Path) {
    let before = names(package);
    let player = scratch().join("player-with-folder");
    let _ = std::fs::remove_dir_all(&player);
    std::fs::create_dir_all(&player).unwrap();

    let (out, stderr) = run(package, &[("XDG_DATA_HOME", &player)], &["--bug-at", "30"]);

    let saved = player.join("player_files/bugs/bug-001.vlbug");
    assert!(out.status.success(), "the game failed: {stderr}");
    assert!(stderr.contains("voidlith: BUG SAVED: "), "{stderr}");
    assert!(saved.is_file(), "no bug report at {}: {stderr}", saved.display());
    assert_eq!(std::fs::read_to_string(player.join("player_files/visits.txt")).ok().as_deref(), Some("1"));
    assert_eq!(names(package), before, "nothing was written beside the binary");
}

fn with_no_player_folder_writes_nothing_beside_its_binary(package: &Path) {
    let before = names(package);
    let (out, stderr) = run(package, &[], &["--bug-at", "30"]);

    assert!(out.status.success(), "the game failed: {stderr}");
    assert!(stderr.contains("XDG_DATA_HOME") && stderr.contains("HOME"), "{stderr}");
    assert!(stderr.contains("BUG NOT SAVED: this game has no player folder"), "{stderr}");
    assert!(!stderr.contains("BUG SAVED"), "{stderr}");
    assert_eq!(names(package), before, "nothing was written beside the binary");
}
