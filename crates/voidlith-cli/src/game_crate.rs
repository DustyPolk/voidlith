use voidlith_sim::files::Pack;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Bin(String),
    Example(String),
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Target::Bin(n) | Target::Example(n) => n,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Target::Bin(_) => "bin",
            Target::Example(_) => "example",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub list: Vec<String>,
    pub no_default: bool,
}

impl Features {
    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if self.no_default {
            args.push("--no-default-features".to_string());
        }
        if !self.list.is_empty() {
            args.push("--features".to_string());
            args.push(self.list.join(","));
        }
        args
    }
}

pub struct GameCrate {
    pub name: String,
    pub version: String,
    pub target: Target,
    pub features: Features,
    pub target_dir: PathBuf,
    pub manifest: PathBuf,
    pub meta: Value,
}

impl GameCrate {
    pub fn resolve(dir: &Path, want: Option<&Target>, features: &Features, target_triple: Option<&str>) -> Result<GameCrate, String> {
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            return Err(format!("{}: no Cargo.toml; pass the game crate with --dir", dir.display()));
        }
        let mut cmd = Command::new("cargo");
        cmd.args(["metadata", "--format-version", "1"]);
        if let Some(triple) = target_triple {
            cmd.args(["--filter-platform", triple]);
        }
        let text = capture(cmd.arg("--manifest-path").arg(&manifest).args(features.args()))?;
        let meta: Value = serde_json::from_str(&text).map_err(|e| format!("cargo metadata: {e}"))?;
        let root_id = meta["resolve"]["root"].as_str().ok_or("the crate in --dir is a workspace with no package of its own; pass the game's own folder")?;
        let root = meta["packages"].as_array().into_iter().flatten().find(|p| p["id"] == root_id).ok_or("cargo metadata has no root package")?;

        let targets = |kind: &str| -> Vec<&str> {
            root["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == kind)))
                .filter_map(|t| t["name"].as_str())
                .collect()
        };
        let bins = targets("bin");
        let target = match (want, bins.as_slice()) {
            (Some(Target::Example(e)), _) => {
                let examples = targets("example");
                if !examples.contains(&e.as_str()) {
                    return Err(format!("the crate has no example '{e}'; it has {}", list(&examples)));
                }
                Target::Example(e.clone())
            }
            (Some(Target::Bin(b)), _) if bins.contains(&b.as_str()) => Target::Bin(b.clone()),
            (Some(Target::Bin(b)), _) => return Err(format!("the crate has no binary '{b}'; it has {}", list(&bins))),
            (None, [one]) => Target::Bin(one.to_string()),
            (None, []) => return Err("the crate has no binary; add src/main.rs that calls voidlith::run".into()),
            (None, many) => return Err(format!("the crate has several binaries ({}); choose one with --bin", list(many))),
        };
        let name = root["name"].as_str().ok_or("cargo metadata has no package name")?.to_string();
        let version = root["version"].as_str().ok_or("cargo metadata has no package version")?.to_string();
        let target_dir = PathBuf::from(meta["target_directory"].as_str().ok_or("cargo metadata has no target directory")?);
        Ok(GameCrate { name, version, target, features: features.clone(), target_dir, manifest, meta })
    }

    /// `rustc` goes to the game's own crate alone, through `cargo rustc`, on top of the
    /// flags cargo gives every crate.
    pub fn build_release(&self, extra: &[&str], env: &[(&str, &Path)], rustc: &[String]) -> Result<(), String> {
        let target = format!("--{}", self.target.kind());
        let mut cmd = Command::new("cargo");
        cmd.envs(env.iter().copied())
            .args([if rustc.is_empty() { "build" } else { "rustc" }, "--release", &target, self.target.name()])
            .args(self.features.args())
            .args(extra)
            .arg("--manifest-path")
            .arg(&self.manifest);
        if !rustc.is_empty() {
            cmd.arg("--").args(rustc);
        }
        run_echoing_to_stderr(&mut cmd)
    }

    pub fn artifact(&self, target_triple: Option<&str>, file: &str) -> PathBuf {
        let release = target_triple.map_or_else(|| self.target_dir.join("release"), |p| self.target_dir.join(p).join("release"));
        match self.target {
            Target::Bin(_) => release.join(file),
            Target::Example(_) => release.join("examples").join(file),
        }
    }

    pub fn engine_has_feature(&self, feat: &str) -> Result<bool, String> {
        let packages = self.meta["packages"].as_array().ok_or("cargo metadata has no packages")?;
        let engine = packages.iter().find(|p| p["name"] == "voidlith").ok_or("the game does not depend on voidlith")?;
        let engine_id = engine["id"].as_str().unwrap_or_default();
        let node = self.meta["resolve"]["nodes"].as_array().into_iter().flatten().find(|n| n["id"] == engine_id);
        Ok(node.is_some_and(|n| n["features"].as_array().is_some_and(|f| f.iter().any(|f| f == feat))))
    }
}

pub fn game_folders(dir: &Path, include: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if include.is_empty() {
        return Ok(Some(PathBuf::from("assets")).filter(|f| dir.join(f).is_dir()).into_iter().collect());
    }
    for folder in include {
        if folder.is_absolute() || folder.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!("--include {}: give a folder inside the game, relative to --dir", folder.display()));
        }
        if !dir.join(folder).is_dir() {
            return Err(format!("--include {}: no such folder in {}", folder.display(), dir.display()));
        }
    }
    Ok(include.to_vec())
}

pub fn pack_files(dir: &Path, include: &[PathBuf]) -> Result<Pack, String> {
    let mut files = Vec::new();
    for folder in game_folders(dir, include)? {
        walk_files(dir, &folder, &mut files)?;
    }
    let mut pack = Pack::new();
    for file in files {
        let path = dir.join(&file);
        pack.insert(&file, std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(pack)
}

pub fn walk_files(dir: &Path, rel: &Path, found: &mut Vec<PathBuf>) -> Result<(), String> {
    let abs = dir.join(rel);
    let read_err = |e: std::io::Error| format!("{}: {e}", abs.display());
    for entry in std::fs::read_dir(&abs).map_err(read_err)? {
        let entry = entry.map_err(read_err)?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let child = rel.join(entry.file_name());
        let path = entry.path();
        if path.is_dir() {
            walk_files(dir, &child, found)?;
        } else if path.is_file() {
            found.push(child);
        }
    }
    Ok(())
}

pub fn list(items: &[&str]) -> String {
    items.iter().map(|b| format!("'{b}'")).collect::<Vec<_>>().join(", ")
}

pub fn run_echoing_to_stderr(cmd: &mut Command) -> Result<(), String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.stdout(Stdio::piped()).stderr(Stdio::inherit()).output().map_err(|e| format!("{name}: {e}"))?;
    eprint!("{}", String::from_utf8_lossy(&out.stdout));
    if out.status.success() { Ok(()) } else { Err(format!("{name} failed ({}); its output is above", out.status)) }
}

pub fn capture(cmd: &mut Command) -> Result<String, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.stderr(Stdio::piped()).output().map_err(|e| format!("{name}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{name} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{name} printed text that is not UTF-8"))
}
