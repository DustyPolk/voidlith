use crate::cli::{OutputMode, next_nonempty};
use crate::game_crate::{Features, GameCrate, Target, capture, list, pack_files, run_echoing_to_stderr, walk_files};
use crate::output;
use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "wasm32-unknown-unknown";
const PAGE: &str = include_str!("../../../web/index.html");
const WASI_SDK_VAR: &str = "WASI_SDK_PATH";
const WASI_SDK_DOWNLOAD: &str = "https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34";

pub const WEB_USAGE: &str = "\
voidlith web — build a game for the browser (WebGPU)

USAGE:
    voidlith web [options] [--json]

Builds the game crate in --dir for wasm32-unknown-unknown in release, runs wasm-bindgen,
packs the game's files into assets.pack (the engine reads its assets from it in the
browser, by the same paths as on a desktop), and writes index.html. Serve the folder over
http, e.g. `python3 -m http.server -d dist/web 8000`; a browser will not load it from file://.

OPTIONS:
    --dir <path>          The game crate (default: .)
    --out <path>          Where to write the page (default: <dir>/dist/web)
    --bin <name>          The binary to build, when the crate has several
    --example <name>      Build an example of the crate instead of a binary
    --features <list>     Cargo features to turn on, comma-separated; repeat for more
    --no-default-features Leave the crate's default features off
    --include <path>      A folder of files the game loads, relative to --dir; repeat for
                          more (default: assets)

NEEDS:
    the wasm32-unknown-unknown target (added with rustup if missing) and the wasm-bindgen
    command of the version in the game's Cargo.lock (the error names the install command).
    A game that turns on voidlith's `lua` feature also needs WASI SDK 34, which compiles
    Luau's C++: unpack it and set WASI_SDK_PATH to its folder (the error names the download).

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebCommand {
    pub dir: PathBuf,
    pub out: Option<PathBuf>,
    pub target: Option<Target>,
    pub include: Vec<PathBuf>,
    pub features: Features,
}

pub fn parse_web_args(args: &[String]) -> Result<Option<WebCommand>, String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }
    let mut cmd = WebCommand { dir: PathBuf::from("."), out: None, target: None, include: Vec::new(), features: Features::default() };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => cmd.dir = PathBuf::from(next_nonempty(args, &mut i, "--dir")?),
            "--out" => cmd.out = Some(PathBuf::from(next_nonempty(args, &mut i, "--out")?)),
            "--bin" | "--example" if cmd.target.is_some() => return Err("give one of --bin and --example, once".into()),
            "--bin" => cmd.target = Some(Target::Bin(next_nonempty(args, &mut i, "--bin")?.to_string())),
            "--example" => cmd.target = Some(Target::Example(next_nonempty(args, &mut i, "--example")?.to_string())),
            "--features" => cmd.features.list.extend(next_nonempty(args, &mut i, "--features")?.split(',').map(str::trim).filter(|f| !f.is_empty()).map(String::from)),
            "--no-default-features" => cmd.features.no_default = true,
            "--include" => cmd.include.push(PathBuf::from(next_nonempty(args, &mut i, "--include")?)),
            other if other.starts_with('-') => return Err(format!("unknown option '{other}' for 'web'")),
            other => return Err(format!("unexpected argument '{other}' for 'web'; the game crate is given with --dir")),
        }
        i += 1;
    }
    Ok(Some(cmd))
}

#[derive(Serialize)]
struct WebOutput {
    ok: bool,
    command: &'static str,
    out: String,
    name: String,
    wasm_bytes: u64,
    pack_files: usize,
    pack_bytes: usize,
    serve: String,
}

pub fn run(cmd: &WebCommand, mode: OutputMode) -> i32 {
    match build(cmd) {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => {
                    println!(
                        "wrote {} (index.html, {}.js, {}_bg.wasm {} KiB, assets.pack {} files {} KiB)",
                        out.out,
                        out.name,
                        out.name,
                        out.wasm_bytes / 1024,
                        out.pack_files,
                        out.pack_bytes / 1024
                    );
                    println!("serve it: {}", out.serve);
                }
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "web", &err);
            1
        }
    }
}

fn build(cmd: &WebCommand) -> Result<WebOutput, String> {
    let game = GameCrate::resolve(&cmd.dir, cmd.target.as_ref(), &cmd.features, Some(TARGET))?;
    let needs = web_needs(&game)?;
    let sdk = WasiSdk::for_game(needs.lua, |var| std::env::var_os(var))?;
    let out = cmd.out.clone().unwrap_or_else(|| cmd.dir.join("dist/web"));
    let pack = pack_files(&cmd.dir, &cmd.include)?;
    check_wasm_bindgen(&needs.wasm_bindgen)?;
    add_target()?;

    let sdk_config = sdk.as_ref().map(WasiSdk::cargo_config).unwrap_or_default();
    let cargo_args: Vec<&str> = ["--target", TARGET].into_iter().chain(sdk_config.iter().map(String::as_str)).collect();
    game.build_release(&cargo_args, &[("VOIDLITH_EMBED_PACK", Path::new(""))], &sdk.as_ref().map(WasiSdk::link_args).unwrap_or_default())?;
    let name = game.target.name();
    let wasm = game.artifact(Some(TARGET), &format!("{name}.wasm"));
    let bound = wasm.with_extension("bindgen");
    let _ = std::fs::remove_dir_all(&bound);
    run_echoing_to_stderr(
        Command::new("wasm-bindgen")
            .args(["--target", "web", "--no-typescript", "--remove-name-section", "--remove-producers-section", "--out-name", name, "--out-dir"])
            .arg(&bound)
            .arg(&wasm),
    )?;
    if sdk.is_some() {
        let glue = bound.join(format!("{name}.js"));
        refuse_unserved_imports(&std::fs::read_to_string(&glue).map_err(|e| format!("{}: {e}", glue.display()))?)?;
    }
    let mut bound_files = Vec::new();
    walk_files(&bound, Path::new(""), &mut bound_files)?;
    for file in bound_files {
        let to = out.join(&file);
        std::fs::create_dir_all(to.parent().expect("a file in the folder"))
            .and_then(|()| std::fs::copy(bound.join(&file), &to))
            .map_err(|e| format!("{}: {e}", to.display()))?;
    }

    let pack_bytes = pack.to_bytes()?;
    write(&out.join("assets.pack"), &pack_bytes)?;
    write(&out.join("index.html"), PAGE.replace("@EXAMPLE@", name).as_bytes())?;
    let module = out.join(format!("{name}_bg.wasm"));
    let wasm_bytes = std::fs::metadata(&module).map_err(|e| format!("{}: {e}", module.display()))?.len();
    Ok(WebOutput {
        ok: true,
        command: "web",
        serve: format!("python3 -m http.server -d {} 8000", out.display()),
        out: out.display().to_string(),
        name: name.to_string(),
        wasm_bytes,
        pack_files: pack.len(),
        pack_bytes: pack_bytes.len(),
    })
}

struct WebNeeds {
    wasm_bindgen: String,
    lua: bool,
}

fn web_needs(game: &GameCrate) -> Result<WebNeeds, String> {
    if game.engine_has_feature("dynamic-linking")? {
        return Err("the game turns on voidlith's `dynamic-linking` feature, which is for native development only and is not supported on wasm32; remove `dynamic-linking` from Cargo.toml or pass --no-default-features with the features you need".into());
    }
    let meta = &game.meta;
    let packages = meta["packages"].as_array().ok_or("cargo metadata has no packages")?;
    let node = |id: &str| meta["resolve"]["nodes"].as_array().into_iter().flatten().find(|n| n["id"] == id);
    let engine = packages.iter().find(|p| p["name"] == "voidlith").ok_or("the game does not depend on voidlith")?;
    let engine_id = engine["id"].as_str().unwrap_or_default();
    let lua = node(engine_id).is_some_and(|n| n["features"].as_array().is_some_and(|f| f.iter().any(|f| f == "lua")));
    let wasm_bindgen = packages
        .iter()
        .find(|p| p["name"] == "wasm-bindgen")
        .and_then(|p| p["version"].as_str())
        .ok_or("the game's dependencies have no wasm-bindgen for the web")?
        .to_string();
    Ok(WebNeeds { wasm_bindgen, lua })
}

#[derive(Debug, PartialEq, Eq)]
struct WasiSdk {
    root: PathBuf,
}

impl WasiSdk {
    const FILES: [&str; 7] = [
        "bin/clang",
        "bin/clang++",
        "bin/llvm-ar",
        "share/wasi-sysroot/lib/wasm32-wasip1/libc.a",
        "share/wasi-sysroot/lib/wasm32-wasip1/libwasi-emulated-process-clocks.a",
        "share/wasi-sysroot/lib/wasm32-wasip1/eh/libc++abi.a",
        "share/wasi-sysroot/lib/wasm32-wasip1/eh/libunwind.a",
    ];

    fn for_game(lua: bool, env_var: impl Fn(&str) -> Option<OsString>) -> Result<Option<WasiSdk>, String> {
        if !lua {
            return Ok(None);
        }
        let Some(root) = env_var(WASI_SDK_VAR).filter(|v| !v.is_empty()) else {
            return Err(format!(
                "the game turns on voidlith's `lua` feature (it is in voidlith's default features too), and Luau, being C++, needs WASI SDK 34 to build for the web. Download it from {WASI_SDK_DOWNLOAD}, unpack it, and set {WASI_SDK_VAR} to the unpacked folder. A game with no scripts needs none: use `default-features = false, features = [\"game-2d\"]`, or pass --no-default-features with the features you need"
            ));
        };
        WasiSdk::at(PathBuf::from(root)).map(Some)
    }

    fn at(root: PathBuf) -> Result<WasiSdk, String> {
        if root.to_str().is_none() {
            return Err(format!("{WASI_SDK_VAR}={}: the path must be UTF-8", root.display()));
        }
        match Self::FILES.iter().find(|file| !root.join(file).is_file()) {
            Some(missing) => Err(format!("{WASI_SDK_VAR}={} is not WASI SDK 34: it has no {missing}. Download the SDK from {WASI_SDK_DOWNLOAD} and unpack it", root.display())),
            None => Ok(WasiSdk { root }),
        }
    }

    /// The compiler settings are mlua's for `wasm32-unknown-unknown` (mlua's
    /// tests/wasm/setup.sh).
    fn cargo_config(&self) -> Vec<String> {
        let root = self.root();
        let text = |s: &str| serde_json::Value::from(s).to_string();
        let luau_flags = "--target=wasm32-wasip1 -fexceptions -fwasm-exceptions -mllvm -wasm-use-legacy-eh=false";
        let env = [
            ("CC_wasm32_unknown_unknown", format!("{root}/bin/clang")),
            ("CXX_wasm32_unknown_unknown", format!("{root}/bin/clang++")),
            ("AR_wasm32_unknown_unknown", format!("{root}/bin/llvm-ar")),
            ("CXXSTDLIB_wasm32_unknown_unknown", "c++".to_string()),
            ("CFLAGS_wasm32_unknown_unknown", "--target=wasm32-wasip1".to_string()),
            ("LUAU_CXXFLAGS", luau_flags.to_string()),
        ];
        let mut args = Vec::new();
        for (name, value) in env {
            args.extend(["--config".to_string(), format!("env.{name}.value={}", text(&value)), "--config".to_string(), format!("env.{name}.force=true")]);
        }
        args
    }

    /// The libraries mlua's setup links, given to the game's own crate alone: a rustflags
    /// value for the target would make cargo drop the game's `[build] rustflags`.
    fn link_args(&self) -> Vec<String> {
        let lib = format!("{}/share/wasi-sysroot/lib/wasm32-wasip1", self.root());
        [format!("-L{lib}/eh"), format!("-L{lib}"), "-lc++abi".into(), "-lunwind".into(), "-lwasi-emulated-process-clocks".into(), "-lc".into()].iter().map(|arg| format!("-Clink-arg={arg}")).collect()
    }

    fn root(&self) -> &str {
        self.root.to_str().expect("checked when the SDK was found")
    }
}

/// `wasm-bindgen` writes a module import it does not provide as a JavaScript import from
/// the bare module name, and a browser refuses to load a page that imports a bare name.
fn refuse_unserved_imports(glue: &str) -> Result<(), String> {
    let mut unserved: Vec<&str> = glue
        .lines()
        .filter(|line| line.starts_with("import "))
        .filter_map(|line| line.trim_end_matches(';').rsplit_once(" from "))
        .map(|(_, module)| module.trim_matches(['"', '\'']))
        .filter(|module| !module.starts_with('.') && !module.starts_with('/'))
        .collect();
    unserved.sort_unstable();
    unserved.dedup();
    if unserved.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the built module imports from {}, which a web page cannot give it. The engine serves the system calls of the C library in WASI SDK 34; check that {WASI_SDK_VAR} is that SDK ({WASI_SDK_DOWNLOAD})",
        list(&unserved)
    ))
}

fn check_wasm_bindgen(want: &str) -> Result<(), String> {
    let install = format!("cargo install wasm-bindgen-cli --version {want}");
    let have = capture(Command::new("wasm-bindgen").arg("--version")).map_err(|_| format!("the wasm-bindgen command is not installed; run: {install}"))?;
    match have.split_whitespace().nth(1) {
        Some(v) if v == want => Ok(()),
        other => Err(format!("wasm-bindgen {want} is needed to match the game's Cargo.lock, found {}; run: {install}", other.unwrap_or("an unknown version"))),
    }
}

fn add_target() -> Result<(), String> {
    let installed = capture(Command::new("rustup").args(["target", "list", "--installed"])).map_err(|_| format!("rustup is not installed; add the {TARGET} target to your Rust toolchain"))?;
    if installed.lines().any(|l| l.trim() == TARGET) {
        return Ok(());
    }
    eprintln!("web: adding the {TARGET} target with rustup");
    run_echoing_to_stderr(Command::new("rustup").args(["target", "add", TARGET]))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_parse_and_unknown_ones_are_refused() {
        let cmd = parse_web_args(&args(&["--dir", "game", "--out", "site", "--bin", "g", "--include", "music", "--include", "levels", "--features", "a, b", "--features", "c", "--no-default-features"])).unwrap().unwrap();
        let features = Features { list: vec!["a".into(), "b".into(), "c".into()], no_default: true };
        assert_eq!(cmd, WebCommand { dir: "game".into(), out: Some("site".into()), target: Some(Target::Bin("g".into())), include: vec!["music".into(), "levels".into()], features });
        assert_eq!(cmd.features.args(), ["--no-default-features", "--features", "a,b,c"]);
        assert_eq!(parse_web_args(&args(&["--example", "demo"])).unwrap().unwrap().target, Some(Target::Example("demo".into())));
        assert_eq!(parse_web_args(&args(&["--bin", "g", "--example", "demo"])).unwrap_err(), "give one of --bin and --example, once");
        assert_eq!(parse_web_args(&args(&[])).unwrap().unwrap().dir, PathBuf::from("."));
        assert_eq!(parse_web_args(&args(&["--help"])).unwrap(), None);
        assert_eq!(parse_web_args(&args(&["--outt", "x"])).unwrap_err(), "unknown option '--outt' for 'web'");
        assert!(parse_web_args(&args(&["game"])).unwrap_err().contains("--dir"));
    }

    fn fake_sdk(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("voidlith-web-sdk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in WasiSdk::FILES {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), "").unwrap();
        }
        root
    }

    fn vars<'a>(set: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn lua_without_wasi_sdk_is_refused_with_the_fix() {
        for set in [&[][..], &[("WASI_SDK_PATH", "")]] {
            let err = WasiSdk::for_game(true, vars(set)).unwrap_err();
            assert!(err.contains("WASI_SDK_PATH") && err.contains("WASI SDK 34") && err.contains("https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34"), "{err}");
        }

        let root = fake_sdk("refused");
        std::fs::remove_file(root.join("share/wasi-sysroot/lib/wasm32-wasip1/eh/libunwind.a")).unwrap();
        let path = root.to_str().unwrap();
        let err = WasiSdk::for_game(true, vars(&[("WASI_SDK_PATH", path)])).unwrap_err();
        assert!(err.contains(path) && err.contains("eh/libunwind.a") && err.contains("wasi-sdk-34"), "a folder that is not the SDK is refused by the file it lacks: {err}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lua_with_wasi_sdk_sets_the_compiler_and_link_args() {
        let root = fake_sdk("found");
        let path = root.to_str().unwrap();
        let sdk = WasiSdk::for_game(true, vars(&[("WASI_SDK_PATH", path)])).unwrap().expect("a game with lua gets the SDK");
        let args = sdk.cargo_config();

        assert!(args.chunks(2).all(|pair| pair[0] == "--config"), "every argument is a cargo --config value: {args:?}");
        let values: Vec<&str> = args.chunks(2).map(|pair| pair[1].as_str()).collect();
        let lib = format!("{path}/share/wasi-sysroot/lib/wasm32-wasip1");
        let expected = [
            format!("env.CC_wasm32_unknown_unknown.value=\"{path}/bin/clang\""),
            "env.CC_wasm32_unknown_unknown.force=true".to_string(),
            format!("env.CXX_wasm32_unknown_unknown.value=\"{path}/bin/clang++\""),
            "env.CXX_wasm32_unknown_unknown.force=true".to_string(),
            format!("env.AR_wasm32_unknown_unknown.value=\"{path}/bin/llvm-ar\""),
            "env.AR_wasm32_unknown_unknown.force=true".to_string(),
            "env.CXXSTDLIB_wasm32_unknown_unknown.value=\"c++\"".to_string(),
            "env.CXXSTDLIB_wasm32_unknown_unknown.force=true".to_string(),
            "env.CFLAGS_wasm32_unknown_unknown.value=\"--target=wasm32-wasip1\"".to_string(),
            "env.CFLAGS_wasm32_unknown_unknown.force=true".to_string(),
            "env.LUAU_CXXFLAGS.value=\"--target=wasm32-wasip1 -fexceptions -fwasm-exceptions -mllvm -wasm-use-legacy-eh=false\"".to_string(),
            "env.LUAU_CXXFLAGS.force=true".to_string(),
        ];
        assert_eq!(values, expected);
        assert_eq!(
            sdk.link_args(),
            [
                format!("-Clink-arg=-L{lib}/eh"),
                format!("-Clink-arg=-L{lib}"),
                "-Clink-arg=-lc++abi".to_string(),
                "-Clink-arg=-lunwind".to_string(),
                "-Clink-arg=-lwasi-emulated-process-clocks".to_string(),
                "-Clink-arg=-lc".to_string(),
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn games_without_lua_need_no_wasi_sdk() {
        assert_eq!(WasiSdk::for_game(false, vars(&[])), Ok(None));
        assert_eq!(WasiSdk::for_game(false, vars(&[("WASI_SDK_PATH", "/no/such/folder")])), Ok(None), "the variable is not looked at");
    }

    #[test]
    fn glue_that_imports_a_module_no_page_serves_is_refused() {
        let served = "import * as snippet from './snippets/audio-0/worklet.js';\nlet wasm;\nexport default __wbg_init;\n";
        assert_eq!(refuse_unserved_imports(served), Ok(()));

        let unserved = "import * as import1 from \"wasi_snapshot_preview1\"\nimport * as import2 from \"wasi_snapshot_preview1\"\nimport * as import3 from \"env\";\nlet wasm;\n";
        let err = refuse_unserved_imports(unserved).unwrap_err();
        assert!(err.contains("'env', 'wasi_snapshot_preview1'") && err.contains("WASI_SDK_PATH") && err.contains("wasi-sdk-34"), "{err}");
    }

    #[test]
    fn the_pack_holds_the_included_folders_by_paths_relative_to_the_game() {
        let dir = std::env::temp_dir().join(format!("voidlith-web-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, body) in [("assets/art/hero.png", "png"), ("assets/.hidden", "x"), ("music/theme.ogg", "ogg"), ("src/main.rs", "fn main() {}")] {
            std::fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.join(path), body).unwrap();
        }

        let default = pack_files(&dir, &[]).unwrap();
        assert_eq!(default.paths().collect::<Vec<_>>(), ["assets/art/hero.png"]);
        assert_eq!(default.get("assets/art/hero.png"), Some(&b"png"[..]));

        let both = pack_files(&dir, &["assets".into(), "music".into()]).unwrap();
        assert_eq!(both.paths().collect::<Vec<_>>(), ["assets/art/hero.png", "music/theme.ogg"]);

        assert!(pack_files(&dir, &["levels".into()]).unwrap_err().contains("no such folder"));
        assert!(pack_files(&dir, &["../elsewhere".into()]).unwrap_err().contains("inside the game"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(pack_files(&dir, &[]).unwrap().is_empty(), "a game with no assets folder packs nothing");
    }
}
