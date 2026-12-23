//! `voidlith new <name> [options] [--json]` — standalone game project scaffolding
//! with fast Cargo profiles, compiling starter `Game`, two-tier smoke tests, starter `AGENTS.md`,
//! and optional offline embedded skill installation (SPEC.md, ADR-0013).

use crate::cli::{OutputMode, next_nonempty};
use crate::output;
use crate::skills::{self, SkillTarget};
use voidlith_sim::assets::encode_png;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_GIT_URL: &str = "https://github.com/DustyPolk/voidlith";

pub const NEW_USAGE: &str = "\
voidlith new — scaffold a standalone voidlith game project

USAGE:
    voidlith new <name> [options] [--json]

OPTIONS:
    --path <voidlith-dir>       Depend on a local voidlith checkout instead of this version's GitHub release
    --dir <path>                  Destination directory (default: ./<name>)
    --skills <all|agents|claude|gemini|both|none>
                                  Install embedded portable skills (default: all)
    --no-skills                   Do not install embedded skills (alias for --skills none)
    --no-agents-md                Do not write AGENTS.md, CLAUDE.md, or GEMINI.md

GLOBAL OPTIONS:
    --json                        Emit machine-readable JSON to stdout
    -h, --help                    Print help information";

/// Skill installation mode selected for `voidlith new`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NewSkillsMode {
    All,
    None,
    Agents,
    Claude,
    Gemini,
    Both,
}

impl NewSkillsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::None => "none",
            Self::Agents => "agents",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Both => "both",
        }
    }

    fn to_skill_target(self) -> Option<SkillTarget> {
        match self {
            Self::All => Some(SkillTarget::All),
            Self::None => None,
            Self::Agents => Some(SkillTarget::Agents),
            Self::Claude => Some(SkillTarget::Claude),
            Self::Gemini => Some(SkillTarget::Gemini),
            Self::Both => Some(SkillTarget::Both),
        }
    }
}

/// Parsed `voidlith new` arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCommand {
    pub name: String,
    pub engine_path: Option<PathBuf>,
    pub dir: Option<PathBuf>,
    pub skills: NewSkillsMode,
    pub no_agents_md: bool,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DependencySummary {
    Git {
        url: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
        features: &'static [&'static str],
    },
    Path { path: String, features: &'static [&'static str] },
}

#[derive(Serialize)]
struct NewOutput {
    ok: bool,
    command: &'static str,
    name: String,
    crate_ident: String,
    dir: String,
    dependency: DependencySummary,
    skills_mode: &'static str,
    skills_targets: Vec<String>,
    agents_md: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_md: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gemini_md: Option<&'static str>,
    files_written: Vec<String>,
}

const RUST_KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in",
    "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "union", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Validates that `name` is a valid Rust/Cargo crate name.
pub fn validate_crate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("crate name cannot be empty".into());
    }
    let bytes = name.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return Err(format!("invalid crate name '{name}': must start with an ASCII letter or '_'"));
    }
    for &b in bytes {
        if !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(format!("invalid crate name '{name}': only ASCII letters, digits, '-', and '_' are allowed"));
        }
    }
    let ident = name.replace('-', "_");
    if RUST_KEYWORDS.contains(&name) || RUST_KEYWORDS.contains(&ident.as_str()) {
        return Err(format!("invalid crate name '{name}': cannot be a Rust keyword"));
    }
    Ok(())
}

/// Parses arguments after `voidlith new`. Returns `Ok(None)` when help was requested.
pub fn parse_new_args(args: &[String]) -> Result<Option<NewCommand>, String> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }

    let mut name: Option<String> = None;
    let mut engine_path: Option<PathBuf> = None;
    let mut dir: Option<PathBuf> = None;
    let mut skills_opt: Option<NewSkillsMode> = None;
    let mut no_skills = false;
    let mut no_agents_md = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--path" => {
                let val = next_nonempty(args, &mut i, "--path")?;
                engine_path = Some(PathBuf::from(val));
            }
            "--dir" => {
                let val = next_nonempty(args, &mut i, "--dir")?;
                dir = Some(PathBuf::from(val));
            }
            "--skills" => {
                let val = next_nonempty(args, &mut i, "--skills")?;
                let parsed = match val {
                    "all" => NewSkillsMode::All,
                    "none" => NewSkillsMode::None,
                    "agents" => NewSkillsMode::Agents,
                    "claude" => NewSkillsMode::Claude,
                    "gemini" => NewSkillsMode::Gemini,
                    "both" => NewSkillsMode::Both,
                    other => {
                        return Err(format!("invalid value '{other}' for --skills (expected all, agents, claude, gemini, both, or none)"));
                    }
                };
                if skills_opt.is_some() {
                    return Err("duplicate --skills option".into());
                }
                skills_opt = Some(parsed);
            }
            "--no-skills" => {
                no_skills = true;
            }
            "--no-agents-md" => {
                no_agents_md = true;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' for 'new'"));
            }
            positional => {
                if name.is_some() {
                    return Err(format!("unexpected extra argument '{positional}' for 'new'"));
                }
                name = Some(positional.to_string());
            }
        }
        i += 1;
    }

    let name = name.ok_or_else(|| "missing required <name> argument for 'new'".to_string())?;
    validate_crate_name(&name)?;

    if no_skills {
        if let Some(mode) = skills_opt {
            if mode != NewSkillsMode::None {
                return Err("conflicting options: cannot combine --no-skills with --skills <target>".into());
            }
        }
    }
    let skills = if no_skills {
        NewSkillsMode::None
    } else {
        skills_opt.unwrap_or(NewSkillsMode::All)
    };

    Ok(Some(NewCommand {
        name,
        engine_path,
        dir,
        skills,
        no_agents_md,
    }))
}

/// The release tag a new game pins, for a CLI of this version. A pre-release version such as
/// `0.2.0-dev` is a build of `main` and has no tag, so its games follow `main` (SPEC.md section 3.4).
fn release_tag(version: &str) -> Option<String> {
    (!version.contains('-')).then(|| format!("v{version}"))
}

fn check_destination(dest: &Path) -> Result<(), String> {
    if !dest.exists() {
        return Ok(());
    }
    if !dest.is_dir() {
        return Err(format!("{}: destination exists and is not a directory", dest.display()));
    }
    let mut entries = std::fs::read_dir(dest).map_err(|e| format!("failed to read {}: {e}", dest.display()))?;
    if entries.next().is_some() {
        return Err(format!("{}: destination directory is not empty; refusing to overwrite", dest.display()));
    }
    Ok(())
}

fn render_cargo_toml(name: &str, dep_line: &str) -> String {
    format!(
        "\
[workspace]

[package]
name = {name_quoted}
version = \"0.1.0\"
edition = \"2024\"

[dependencies]
voidlith = {dep_line}

[profile.dev]
opt-level = 1

[profile.dev.package.\"*\"]
opt-level = 3
debug = \"line-tables-only\"

# Fast-compile dev profile; pair with `--features voidlith/dynamic-linking`:
#   cargo run --profile dev-fast --features voidlith/dynamic-linking
[profile.dev-fast]
inherits = \"dev\"
opt-level = 0
debug = \"line-tables-only\"

[profile.dev-fast.package.\"*\"]
opt-level = 3
debug = \"line-tables-only\"

[profile.release]
lto = \"thin\"
",
        name_quoted = serde_json::to_string(name).expect("valid TOML string"),
    )
}

fn render_lib_rs(name: &str) -> String {
    format!(
        "\
use voidlith::prelude::*;
use voidlith::world::tilemap::{{LayerDesc, encode_cell}};

pub const FLOOR_TOP: f32 = 160.0;
pub const TILE: u32 = 16;
pub const FLOOR: [u8; 3] = [86, 125, 70];
const PLAYER: Vec2 = Vec2::splat(12.0);
const COIN: Vec2 = Vec2::splat(6.0);

#[derive(Clone)]
pub struct App {{
    pub pos: Vec2,
    pub coin: Option<Vec2>,
    pub score: u32,
}}

impl App {{
    pub fn boot(ctx: &mut Ctx) -> Self {{
        let tile = ctx.gfx.sprite_from_rgba(TILE, TILE, &[FLOOR[0], FLOOR[1], FLOOR[2], 255].repeat((TILE * TILE) as usize), (0, 0));
        let floor = vec![encode_cell(Some(tile), 0, true); 20];
        ctx.world.add_tilemap(Vec2::new(0.0, FLOOR_TOP), (20, 1), (TILE, TILE), vec![LayerDesc {{ name: \"floor\".into(), cells: floor, ..Default::default() }}], Vec::new());
        Self {{ pos: Vec2::new(40.0, FLOOR_TOP - PLAYER.y), coin: Some(Vec2::new(120.0, FLOOR_TOP - COIN.y)), score: 0 }}
    }}

    pub fn config() -> Config {{
        Config {{
            gfx: GfxConfig::compact(),
            save_version: env!(\"CARGO_PKG_VERSION\").into(),
            icon: Some(\"assets/icon.png\".into()),
            ..Config::new({name_quoted})
        }}
        .pixel_art(320, 180)
    }}
}}

fn overlap(a: Vec2, a_size: Vec2, b: Vec2, b_size: Vec2) -> bool {{
    a.cmplt(b + b_size).all() && b.cmplt(a + a_size).all()
}}

impl Game for App {{
    fn update(&mut self, ctx: &mut Ctx) {{
        let speed = 1.5;
        if ctx.input.key_down(Key::D) {{
            self.pos.x += speed;
        }}
        if ctx.input.key_down(Key::A) {{
            self.pos.x -= speed;
        }}
        if self.coin.is_some_and(|coin| overlap(self.pos, PLAYER, coin, COIN)) {{
            self.coin = None;
            self.score += 1;
        }}
    }}

    fn draw(&self, frame: &mut Frame) {{
        frame.camera(Vec2::new(160.0, 90.0));
        frame.rect(self.pos, PLAYER, Color::rgb8(80, 160, 242));
        if let Some(coin) = self.coin {{
            frame.rect(coin, COIN, Color::rgb8(242, 199, 64));
        }}
    }}
}}
",
        name_quoted = serde_json::to_string(name).expect("valid Rust string"),
    )
}

fn render_main_rs(crate_ident: &str) -> String {
    format!(
        "\
fn main() -> Result<(), String> {{
    voidlith::run({crate_ident}::App::config(), {crate_ident}::App::boot)
}}
"
    )
}

fn render_smoke_test_rs(crate_ident: &str) -> String {
    format!(
        "\
use {crate_ident}::{{App, FLOOR, FLOOR_TOP, TILE}};
use voidlith::headless::{{ColorBounds, HeadlessGame, PixelRect, assert_region_mean_color, skip_without_gpu}};
use voidlith::prelude::*;

const OUTPUT_SCALE: u32 = 2;

fn config() -> Config {{
    let mut cfg = App::config();
    cfg.gfx = GfxConfig::headless_test((320, 180));
    cfg
}}

fn game_without_gpu() -> HeadlessGame<App> {{
    HeadlessGame::without_gpu(&config(), OUTPUT_SCALE, App::boot).expect(\"the game boots with no GPU\")
}}

#[test]
fn walking_into_the_coin_scores() {{
    let mut game = game_without_gpu();
    assert_eq!(game.engine.game.score, 0);

    game.hold_key(Key::D, 60);

    assert_eq!(game.engine.game.score, 1);
    assert!(game.engine.game.coin.is_none());
    game.engine.assert_no_errors().unwrap();
}}

#[test]
fn the_same_keys_play_the_same_game() {{
    let play = || {{
        let mut game = game_without_gpu();
        game.hold_key(Key::D, 15);
        game.hold_key(Key::A, 5);
        (game.engine.game.pos, game.engine.game.score, game.engine.state_hash())
    }};
    assert_eq!(play(), play());
}}

#[test]
fn the_frame_shows_the_floor() {{
    if skip_without_gpu() {{
        return;
    }}
    let mut game = HeadlessGame::new(&config(), OUTPUT_SCALE, App::boot).expect(\"a GPU (set VOIDLITH_NO_GPU=1 on a machine with none)\");
    game.step_ticks(2);
    game.engine.assert_no_errors().unwrap();

    let (w, h, rgba) = game.read_output();
    let floor = PixelRect::new(0, FLOOR_TOP as u32 * OUTPUT_SCALE, w, TILE * OUTPUT_SCALE);
    let near = ColorBounds::rgb(FLOOR.map(|c| c - 4), FLOOR.map(|c| c + 4));
    assert_region_mean_color(w, h, &rgba, floor, near).expect(\"the floor's tiles are drawn\");
}}
"
    )
}

fn render_icon_png() -> Vec<u8> {
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x.min(SIZE - 1 - x), y.min(SIZE - 1 - y));
            if dx + dy < 3 {
                continue;
            }
            let color = match dx.min(dy) {
                0 => [40, 40, 50],
                10..=15 => [242, 199, 64],
                _ => [20, 20, 25],
            };
            rgba[(y * SIZE + x) * 4..][..4].copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    encode_png(SIZE as u32, SIZE as u32, &rgba).expect("a 32x32 RGBA image encodes")
}

fn write_file(path: &Path, contents: &[u8], written: &mut Vec<PathBuf>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    }
    std::fs::write(path, contents).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    written.push(path.to_path_buf());
    Ok(())
}

fn execute(cmd: &NewCommand) -> Result<NewOutput, String> {
    let dest = cmd.dir.clone().unwrap_or_else(|| PathBuf::from(&cmd.name));
    check_destination(&dest)?;

    let (dep_line, dep_summary) = match &cmd.engine_path {
        Some(raw_path) => {
            if !raw_path.is_dir() {
                return Err(format!("--path {}: directory does not exist", raw_path.display()));
            }
            let resolved = std::fs::canonicalize(raw_path)
                .map_err(|e| format!("failed to resolve --path {}: {e}", raw_path.display()))?;
            let path_str = resolved.to_string_lossy().into_owned();
            let quoted = serde_json::to_string(&path_str).expect("valid TOML string");
            let line = format!("{{ path = {quoted}, default-features = false, features = [\"game-2d\"] }}");
            let summary = DependencySummary::Path {
                path: path_str,
                features: &["game-2d"],
            };
            (line, summary)
        }
        None => {
            let tag = release_tag(env!("CARGO_PKG_VERSION"));
            let pin = tag.as_ref().map(|t| format!(", tag = \"{t}\"")).unwrap_or_default();
            let line = format!("{{ git = \"{DEFAULT_GIT_URL}\"{pin}, default-features = false, features = [\"game-2d\"] }}");
            let summary = DependencySummary::Git {
                url: DEFAULT_GIT_URL,
                tag,
                features: &["game-2d"],
            };
            (line, summary)
        }
    };

    let crate_ident = cmd.name.replace('-', "_");
    std::fs::create_dir_all(&dest).map_err(|e| format!("failed to create {}: {e}", dest.display()))?;

    let mut files_written = Vec::new();
    write_file(&dest.join("Cargo.toml"), render_cargo_toml(&cmd.name, &dep_line).as_bytes(), &mut files_written)?;
    write_file(&dest.join(".gitignore"), b"/target\n/dist\n", &mut files_written)?;
    write_file(&dest.join("src").join("lib.rs"), render_lib_rs(&cmd.name).as_bytes(), &mut files_written)?;
    write_file(&dest.join("src").join("main.rs"), render_main_rs(&crate_ident).as_bytes(), &mut files_written)?;
    write_file(&dest.join("tests").join("smoke.rs"), render_smoke_test_rs(&crate_ident).as_bytes(), &mut files_written)?;
    write_file(&dest.join("assets").join("icon.png"), &render_icon_png(), &mut files_written)?;

    let skill_target = cmd.skills.to_skill_target();
    let install = skills::install_into(&dest, skill_target.as_ref(), !cmd.no_agents_md, false)?;
    files_written.extend(install.files_written);

    Ok(NewOutput {
        ok: true,
        command: "new",
        name: cmd.name.clone(),
        crate_ident,
        dir: dest.display().to_string(),
        dependency: dep_summary,
        skills_mode: cmd.skills.as_str(),
        skills_targets: install.targets.iter().map(|p| p.display().to_string()).collect(),
        agents_md: install.agents_md.as_str(),
        claude_md: (install.claude_md != skills::AgentsMdStatus::Disabled).then_some(install.claude_md.as_str()),
        gemini_md: (install.gemini_md != skills::AgentsMdStatus::Disabled).then_some(install.gemini_md.as_str()),
        files_written: files_written.iter().map(|p| p.display().to_string()).collect(),
    })
}

pub fn run(cmd: &NewCommand, mode: OutputMode) -> i32 {
    match execute(cmd) {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => {
                    println!("Created voidlith project '{}' in {}", out.name, out.dir);
                    if !out.skills_targets.is_empty() {
                        println!("Installed portable skills to {}", out.skills_targets.join(", "));
                    }
                    println!("Next steps:\n  cd {}\n  cargo test", out.dir);
                }
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "new", &err);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::release_tag;

    #[test]
    fn a_release_pins_its_tag_and_a_development_build_follows_main() {
        assert_eq!(release_tag("0.2.0").as_deref(), Some("v0.2.0"));
        assert_eq!(release_tag("0.2.0-dev"), None);
    }
}
