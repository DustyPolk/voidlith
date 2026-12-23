use crate::cli::{OutputMode, next_nonempty};
use crate::game_crate::{Features, GameCrate, Target, game_folders, pack_files, walk_files};
use crate::output;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const PACKAGE_USAGE: &str = "\
voidlith package — build a game for the desktop as a folder to ship

USAGE:
    voidlith package [options] [--json]

Builds the game crate in --dir with `cargo build --release` and copies the binary and the
game's files into one folder, dist/<name>-<version>-<os>, with name and version from the
crate's Cargo.toml. The binary runs from any working folder: a game started where there is
no assets/ folder runs from its executable's folder. Zip or copy the folder to ship it.

OPTIONS:
    --dir <path>          The game crate (default: .)
    --out <path>          Where to write the folder (default: <dir>/dist/<name>-<version>-<os>)
    --bin <name>          The binary to build, when the crate has several
    --include <path>      A folder of files the game loads, relative to --dir; repeat for
                          more (default: assets)
    --embed               Build the game's files into the binary as one asset pack instead
                          of copying them: the folder holds the binary alone, and the binary
                          runs alone from anywhere

Packaging again replaces the binary and the copied folders, so files deleted from the game
are gone from the package too. With --embed the copied folders are removed.

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageCommand {
    pub dir: PathBuf,
    pub out: Option<PathBuf>,
    pub bin: Option<String>,
    pub include: Vec<PathBuf>,
    pub embed: bool,
}

pub fn parse_package_args(args: &[String]) -> Result<Option<PackageCommand>, String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }
    let mut cmd = PackageCommand { dir: PathBuf::from("."), out: None, bin: None, include: Vec::new(), embed: false };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => cmd.dir = PathBuf::from(next_nonempty(args, &mut i, "--dir")?),
            "--out" => cmd.out = Some(PathBuf::from(next_nonempty(args, &mut i, "--out")?)),
            "--bin" => cmd.bin = Some(next_nonempty(args, &mut i, "--bin")?.to_string()),
            "--include" => cmd.include.push(PathBuf::from(next_nonempty(args, &mut i, "--include")?)),
            "--embed" => cmd.embed = true,
            other if other.starts_with('-') => return Err(format!("unknown option '{other}' for 'package'")),
            other => return Err(format!("unexpected argument '{other}' for 'package'; the game crate is given with --dir")),
        }
        i += 1;
    }
    Ok(Some(cmd))
}

#[derive(Serialize)]
struct PackageOutput {
    ok: bool,
    command: &'static str,
    out: String,
    name: String,
    version: String,
    os: &'static str,
    binary: String,
    binary_bytes: u64,
    folders: Vec<String>,
    files: usize,
    embedded: bool,
}

pub fn run(cmd: &PackageCommand, mode: OutputMode) -> i32 {
    match package(cmd) {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => {
                    let how = if out.embedded { "inside it" } else { "beside it" };
                    println!("wrote {} ({} {} KiB, {} files from {} {how})", out.out, out.binary, out.binary_bytes / 1024, out.files, out.folders.join(", "));
                    println!("run it: {}", Path::new(&out.out).join(&out.binary).display());
                }
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "package", &err);
            1
        }
    }
}

fn package(cmd: &PackageCommand) -> Result<PackageOutput, String> {
    let game = GameCrate::resolve(&cmd.dir, cmd.bin.clone().map(Target::Bin).as_ref(), &Features::default(), None)?;
    if game.engine_has_feature("dynamic-linking")? {
        return Err(
            "the game turns on voidlith's `dynamic-linking` feature, which is for local development only and links against an unshipped shared library; remove `dynamic-linking` from Cargo.toml and pass `--features voidlith/dynamic-linking` on the command line during development instead"
                .into(),
        );
    }
    let folders = game_folders(&cmd.dir, &cmd.include)?;
    let os = std::env::consts::OS;
    let out = cmd.out.clone().unwrap_or_else(|| cmd.dir.join("dist").join(format!("{}-{}-{os}", game.name, game.version)));

    let embed_pack = if cmd.embed {
        let pack = pack_files(&cmd.dir, &cmd.include)?;
        let path = game.target_dir.join("voidlith-embed").join(format!("{}.pack", game.target.name()));
        std::fs::create_dir_all(path.parent().expect("a file in a folder")).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::write(&path, pack.to_bytes()?).map_err(|e| format!("{}: {e}", path.display()))?;
        Some((path, pack.len()))
    } else {
        None
    };
    match &embed_pack {
        Some((path, _)) => game.build_release(&[], &[("VOIDLITH_EMBED_PACK", path)], &[])?,
        None => game.build_release(&[], &[("VOIDLITH_EMBED_PACK", Path::new(""))], &[])?,
    }
    let binary = format!("{}{}", game.target.name(), std::env::consts::EXE_SUFFIX);
    let built = game.artifact(None, &binary);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let binary_bytes = copy(&built, &out.join(&binary))?;

    for folder in &folders {
        let old = out.join(folder);
        if old.exists() {
            std::fs::remove_dir_all(&old).map_err(|e| format!("{}: cannot replace the old copy: {e}", old.display()))?;
        }
    }
    let files = match &embed_pack {
        Some((_, count)) => *count,
        None => {
            let mut files = Vec::new();
            for folder in &folders {
                walk_files(&cmd.dir, folder, &mut files)?;
            }
            for file in &files {
                let to = out.join(file);
                std::fs::create_dir_all(to.parent().expect("a file in a folder")).map_err(|e| format!("{}: {e}", to.display()))?;
                copy(&cmd.dir.join(file), &to)?;
            }
            files.len()
        }
    };

    Ok(PackageOutput {
        ok: true,
        command: "package",
        out: out.display().to_string(),
        name: game.name,
        version: game.version,
        os,
        binary,
        binary_bytes,
        folders: folders.iter().map(|f| f.display().to_string()).collect(),
        files,
        embedded: cmd.embed,
    })
}

fn copy(from: &Path, to: &Path) -> Result<u64, String> {
    std::fs::copy(from, to).map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_parse_and_unknown_ones_are_refused() {
        let cmd = parse_package_args(&args(&["--dir", "game", "--out", "ship", "--bin", "g", "--include", "music", "--embed"])).unwrap().unwrap();
        assert_eq!(cmd, PackageCommand { dir: "game".into(), out: Some("ship".into()), bin: Some("g".into()), include: vec!["music".into()], embed: true });
        let bare = parse_package_args(&args(&[])).unwrap().unwrap();
        assert_eq!(bare.dir, PathBuf::from("."));
        assert!(!bare.embed);
        assert_eq!(parse_package_args(&args(&["-h"])).unwrap(), None);
        assert_eq!(parse_package_args(&args(&["--zip"])).unwrap_err(), "unknown option '--zip' for 'package'");
        assert!(parse_package_args(&args(&["game"])).unwrap_err().contains("--dir"));
    }

    #[test]
    fn a_folder_with_no_crate_is_refused_with_what_to_pass() {
        let cmd = PackageCommand { dir: std::env::temp_dir().join("voidlith-package-no-crate"), out: None, bin: None, include: Vec::new(), embed: false };
        let err = package(&cmd).err().expect("no Cargo.toml");
        assert!(err.ends_with("no Cargo.toml; pass the game crate with --dir"), "{err}");
    }
}
