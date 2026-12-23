use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EMPTY_ARCHIVE: &str = "!<arch>\n";
const SDK_FILES: [&str; 7] = [
    "bin/clang",
    "bin/clang++",
    "bin/llvm-ar",
    "share/wasi-sysroot/lib/wasm32-wasip1/libc.a",
    "share/wasi-sysroot/lib/wasm32-wasip1/libwasi-emulated-process-clocks.a",
    "share/wasi-sysroot/lib/wasm32-wasip1/eh/libc++abi.a",
    "share/wasi-sysroot/lib/wasm32-wasip1/eh/libunwind.a",
];

fn temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-web-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn require_web_tools() {
    let target = Command::new("rustup").args(["target", "list", "--installed"]).output().expect("rustup runs");
    assert!(String::from_utf8_lossy(&target.stdout).lines().any(|l| l == "wasm32-unknown-unknown"), "these tests need `rustup target add wasm32-unknown-unknown`");
    assert!(Command::new("wasm-bindgen").arg("--version").output().is_ok_and(|o| o.status.success()), "these tests need the wasm-bindgen command of the version in Cargo.lock");
}

fn lua_game(dir: &Path) {
    write(
        &dir.join("engine/Cargo.toml"),
        "[package]\nname = \"voidlith\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\ndefault = [\"lua\"]\nlua = []\n",
    );
    write(&dir.join("engine/src/lib.rs"), "");
    write(
        &dir.join("game/Cargo.toml"),
        "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nvoidlith = { path = \"../engine\" }\nwasm-bindgen = \"0.2\"\n\n[features]\nunserved = []\n\n[lints.rust]\nunexpected_cfgs = { level = \"warn\", check-cfg = [\"cfg(game_flag)\"] }\n\n[workspace]\n",
    );
    write(
        &dir.join("game/src/main.rs"),
        r#"#[cfg(not(game_flag))]
compile_error!("the game's rustflags did not reach it");

use wasm_bindgen as _;

#[cfg(feature = "unserved")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn served_by_no_page();
}

fn main() {
    #[cfg(feature = "unserved")]
    unsafe {
        served_by_no_page()
    }
}
"#,
    );
    pin_wasm_bindgen_to_the_repos(&dir.join("game"));
}

fn pin_wasm_bindgen_to_the_repos(game: &Path) {
    std::fs::copy(repo_root().join("Cargo.lock"), game.join("Cargo.lock")).unwrap();
}

fn fake_sdk(dir: &Path) -> PathBuf {
    let root = dir.join("wasi-sdk");
    for file in SDK_FILES {
        write(&root.join(file), if file.ends_with(".a") { EMPTY_ARCHIVE } else { "" });
    }
    root
}

struct Fixture {
    dir: PathBuf,
    game: PathBuf,
    sdk: PathBuf,
    kept_target: PathBuf,
}

fn fixture(label: &str) -> Fixture {
    require_web_tools();
    let dir = temp_dir(label);
    lua_game(&dir);
    Fixture { game: dir.join("game"), sdk: fake_sdk(&dir), kept_target: PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-web-{label}-target")), dir }
}

impl Fixture {
    /// Runs `voidlith web` in the game's folder, where cargo reads its
    /// `.cargo/config.toml`.
    fn web(&self, out: &Path, extra: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_voidlith"));
        cmd.args(["web", "--dir", "."]).arg("--out").arg(out).args(extra).current_dir(&self.game);
        cmd.env("WASI_SDK_PATH", &self.sdk).env("CARGO_TARGET_DIR", &self.kept_target);
        for var in ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS"] {
            cmd.env_remove(var);
        }
        cmd.envs(env.iter().copied()).output().expect("spawn voidlith")
    }
}

fn custom_sections(wasm: &[u8]) -> Vec<String> {
    let mut at = 8;
    let leb = |at: &mut usize| {
        let (mut value, mut shift) = (0usize, 0);
        loop {
            let byte = wasm[*at];
            *at += 1;
            value |= usize::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return value;
            }
        }
    };
    let mut names = Vec::new();
    while at < wasm.len() {
        let id = wasm[at];
        at += 1;
        let len = leb(&mut at);
        let end = at + len;
        if id == 0 {
            let name_len = leb(&mut at);
            names.push(String::from_utf8_lossy(&wasm[at..at + name_len]).into_owned());
        }
        at = end;
    }
    names
}

fn assert_built(output: &Output, out: &Path, how: &str) {
    assert!(output.status.success(), "{how}: {}", String::from_utf8_lossy(&output.stderr));
    for file in ["index.html", "game.js", "game_bg.wasm", "assets.pack"] {
        assert!(out.join(file).is_file(), "{how}: {file} is written");
    }
    let sections = custom_sections(&std::fs::read(out.join("game_bg.wasm")).unwrap());
    assert!(!sections.iter().any(|s| s == "name" || s == "producers"), "{how}: the module ships without function names or producers: {sections:?}");
}

#[test]
fn a_lua_game_keeps_the_rustflags_it_sets_anywhere_cargo_reads_them() {
    let f = fixture("rustflags");
    let (config, out) = (f.game.join(".cargo/config.toml"), f.dir.join("site"));

    write(&config, "[build]\nrustflags = [\"--cfg\", \"game_flag\"]\n");
    assert_built(&f.web(&out, &[], &[]), &out, "[build] rustflags");
    write(&config, "[target.wasm32-unknown-unknown]\nrustflags = [\"--cfg\", \"game_flag\"]\n");
    assert_built(&f.web(&out, &[], &[]), &out, "[target.wasm32-unknown-unknown] rustflags");
    std::fs::remove_file(&config).unwrap();
    for var in ["CARGO_BUILD_RUSTFLAGS", "RUSTFLAGS"] {
        assert_built(&f.web(&out, &[], &[(var, "--cfg game_flag")]), &out, var);
    }

    write(&config, "[build]\nrustflags = [\"--cfg\", \"game_flag\"]\n");
    write(&f.sdk.join(SDK_FILES[3]), "not an archive");
    let main = f.game.join("src/main.rs");
    std::fs::write(&main, std::fs::read(&main).unwrap()).unwrap();
    let failed = f.web(&out, &[], &[]);
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(!failed.status.success() && stderr.contains("libc.a"), "the SDK's libraries reach the link: {stderr}");
    std::fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_module_the_import_check_refuses_leaves_the_page_folder_as_it_was() {
    let f = fixture("refused");
    let out = f.dir.join("site");
    write(&f.game.join(".cargo/config.toml"), "[build]\nrustflags = [\"--cfg\", \"game_flag\"]\n");
    assert_built(&f.web(&out, &[], &[]), &out, "the first build");
    let read = || ["game.js", "game_bg.wasm"].map(|file| std::fs::read(out.join(file)).unwrap());
    let before = read();

    let refused = f.web(&out, &["--features", "unserved"], &[]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && stderr.contains("imports from 'env'"), "{stderr}");
    assert!(read() == before, "the earlier build stays whole");

    let fresh = f.dir.join("fresh");
    assert!(!f.web(&fresh, &["--features", "unserved"], &[]).status.success());
    assert!(!fresh.exists(), "a refused first build writes no folder");
    std::fs::remove_dir_all(&f.dir).unwrap();
}
