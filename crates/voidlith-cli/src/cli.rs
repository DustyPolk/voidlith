//! Command-line argument parser for the `voidlith` companion CLI.

use crate::map::{MAP_USAGE, MapCommand, parse_map_args};
use crate::new::{NEW_USAGE, NewCommand, parse_new_args};
use crate::package::{PACKAGE_USAGE, PackageCommand, parse_package_args};
use crate::sheet::{SHEET_USAGE, SheetCommand, parse_sheet_args};
use crate::skills::{SKILLS_USAGE, SkillsCommand, parse_skills_args};
use crate::web::{WEB_USAGE, WebCommand, parse_web_args};
use glam::Vec2;
use std::path::PathBuf;

// ================================================================================================
// Shared Argument-Parsing Helpers
// ================================================================================================

pub fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i).map(String::as_str).ok_or_else(|| format!("missing value for {flag}"))
}

pub fn next_nonempty<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    let val = next_val(args, i, flag)?;
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(val)
}

pub fn looks_like_negative_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else { return false };
    rest.bytes().next().is_some_and(|b| b.is_ascii_digit() || b == b'.')
}

pub fn parse_u32(s: &str, label: &str) -> Result<u32, String> {
    s.parse::<u32>().map_err(|_| format!("invalid {label} '{s}': expected a non-negative integer"))
}

pub fn parse_usize(s: &str, label: &str) -> Result<usize, String> {
    s.parse::<usize>().map_err(|_| format!("invalid {label} '{s}': expected a non-negative integer"))
}

pub fn parse_u16(s: &str, label: &str) -> Result<u16, String> {
    s.parse::<u16>().map_err(|_| format!("invalid {label} '{s}': expected an integer 0..=65535"))
}

pub fn parse_i32(s: &str, label: &str) -> Result<i32, String> {
    s.parse::<i32>().map_err(|_| format!("invalid {label} '{s}': expected an integer"))
}

pub fn parse_f32(s: &str, label: &str) -> Result<f32, String> {
    let v = s.parse::<f32>().map_err(|_| format!("invalid {label} '{s}': expected a number"))?;
    if !v.is_finite() {
        return Err(format!("invalid {label} '{s}': expected a finite number"));
    }
    Ok(v)
}

pub fn parse_pair_u32(s: &str, flag: &str) -> Result<(u32, u32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("invalid {flag} '{s}': expected A,B"));
    }
    Ok((parse_u32(parts[0].trim(), flag)?, parse_u32(parts[1].trim(), flag)?))
}

pub fn parse_pair_i32(s: &str, flag: &str) -> Result<(i32, i32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("invalid {flag} '{s}': expected X,Y"));
    }
    Ok((parse_i32(parts[0].trim(), flag)?, parse_i32(parts[1].trim(), flag)?))
}

pub fn parse_pair_f32(s: &str, flag: &str) -> Result<Vec2, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("invalid {flag} '{s}': expected X,Y"));
    }
    Ok(Vec2::new(parse_f32(parts[0].trim(), flag)?, parse_f32(parts[1].trim(), flag)?))
}

pub fn parse_rect_u32(s: &str, flag: &str) -> Result<(u32, u32, u32, u32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("invalid {flag} '{s}': expected X,Y,W,H"));
    }
    Ok((
        parse_u32(parts[0].trim(), flag)?,
        parse_u32(parts[1].trim(), flag)?,
        parse_u32(parts[2].trim(), flag)?,
        parse_u32(parts[3].trim(), flag)?,
    ))
}

/// Global output mode shared by every subcommand.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OutputMode {
    Human,
    Json,
}

/// Parsed top-level command invocation.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Help { usage: &'static str },
    Version,
    Inspect { path: PathBuf },
    Check { path: PathBuf },
    Sheet(SheetCommand),
    Map(MapCommand),
    Skills(SkillsCommand),
    New(NewCommand),
    Web(WebCommand),
    Package(PackageCommand),
}

/// Parsed CLI invocation (command + output mode).
#[derive(Clone, Debug, PartialEq)]
pub struct Cli {
    pub mode: OutputMode,
    pub command: Command,
}

pub const USAGE: &str = "\
voidlith — companion CLI for voidlith authoring, validation, and inspection

USAGE:
    voidlith <command> [options]

COMMANDS:
    inspect <file>        Inspect a .vlbug Bug Report or .vlsave World Save
    check [path]          Validate project assets without a GPU (default: .)
    sheet <action> ...    Inspect, author, pack, and quantize sprite sheets & Sidecars
    map <action> ...      Inspect, create, fill, and edit Tiled maps, tilesets & worlds
    skills install ...    Install embedded portable voidlith skills offline
    new <name> ...        Scaffold a standalone voidlith game crate
    web [options]         Build a game for the browser (wasm + WebGPU) with its assets
    package [options]     Build a game for the desktop as a folder to ship, with its assets

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information
    -V, --version         Print version information

Run `voidlith <command> --help` for subcommand options.";

pub const CHECK_USAGE: &str = "\
voidlith check — validate project assets without a GPU

USAGE:
    voidlith check [path] [--json]

Walks `path` (default: .) recursively, skipping .git, target, node_modules, .agents,
.claude and .t3, and validates on every core:
    .tmj .tmx             Tiled maps, their tilesets and templates, and that every
                          layer cell's gid is a tile of one of the map's tilesets
    .tsj .tsx .world      Tiled tilesets and worlds (a world's maps must exist)
    .aseprite .ase .png   sprite sheets; a PNG with a <stem>.json Sidecar is checked as a pair
    .json                 Sidecars, tuning files (settings/tune; a settings name the engine does not
                          claim is an error), lang/*.json locale tables (flat string schema, missing
                          keys vs default locale, BMFont glyph coverage), and JSON syntax of the rest
    .fnt                  BMFont files (text, XML, or binary)
    .hex .gpl             palettes
    .wav .ogg             sounds, decoded as the engine decodes them (a broken file is an error)
    .wgsl                 shaders, with #include and custom pass/material preludes
    .luau                 scripts (only in a build with --features lua; skipped otherwise)

EXIT CODES:
    0  every checked file passed
    1  a file failed (each is listed with its kind and message), or the path is unusable
    2  bad command-line arguments";

pub const INSPECT_USAGE: &str = "\
voidlith inspect — summarize a .vlbug Bug Report or .vlsave World Save

USAGE:
    voidlith inspect <file> [--json]

Prints the header (kind, format and game versions, flags, clocks, CRC), sizes, the
level, a world summary, the payload sections, the input log and, for a Bug Report,
its diagnostics. Decodes no GPU state.";

/// Parses command-line arguments (excluding argv[0]).
pub fn parse_args<I, S>(args: I) -> Result<Cli, (OutputMode, String)>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut mode = OutputMode::Human;
    let mut rest = Vec::with_capacity(raw.len());

    for arg in raw {
        if arg == "--json" {
            mode = OutputMode::Json;
        } else {
            rest.push(arg);
        }
    }

    if rest.is_empty() || rest[0] == "-h" || rest[0] == "--help" {
        return Ok(Cli { mode, command: Command::Help { usage: USAGE } });
    }
    if rest[0] == "help" {
        let usage = match rest.get(1).map(String::as_str) {
            Some("sheet") => SHEET_USAGE,
            Some("map") => MAP_USAGE,
            Some("skills") => SKILLS_USAGE,
            Some("new") => NEW_USAGE,
            Some("check") => CHECK_USAGE,
            Some("inspect") => INSPECT_USAGE,
            Some("web") => WEB_USAGE,
            Some("package") => PACKAGE_USAGE,
            _ => USAGE,
        };
        return Ok(Cli { mode, command: Command::Help { usage } });
    }
    if rest[0] == "-V" || rest[0] == "--version" {
        return Ok(Cli { mode, command: Command::Version });
    }

    let sub = rest[0].as_str();
    let tail = &rest[1..];

    match sub {
        "inspect" => {
            if tail.iter().any(|a| a == "-h" || a == "--help") {
                return Ok(Cli { mode, command: Command::Help { usage: INSPECT_USAGE } });
            }
            let mut positional = Vec::new();
            for a in tail {
                if a.starts_with('-') {
                    return Err((mode, format!("unknown option '{a}' for 'inspect'")));
                }
                positional.push(a.as_str());
            }
            if positional.is_empty() {
                return Err((mode, "missing required <file> argument for 'inspect'".into()));
            }
            if positional.len() > 1 {
                return Err((mode, format!("unexpected extra argument '{}' for 'inspect'", positional[1])));
            }
            Ok(Cli {
                mode,
                command: Command::Inspect { path: PathBuf::from(positional[0]) },
            })
        }
        "check" => {
            if tail.iter().any(|a| a == "-h" || a == "--help") {
                return Ok(Cli { mode, command: Command::Help { usage: CHECK_USAGE } });
            }
            let mut positional = Vec::new();
            for a in tail {
                if a.starts_with('-') {
                    return Err((mode, format!("unknown option '{a}' for 'check'")));
                }
                positional.push(a.as_str());
            }
            if positional.len() > 1 {
                return Err((mode, format!("unexpected extra argument '{}' for 'check'", positional[1])));
            }
            let path = positional.first().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            Ok(Cli { mode, command: Command::Check { path } })
        }
        "sheet" => match parse_sheet_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::Sheet(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: SHEET_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        "map" => match parse_map_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::Map(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: MAP_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        "skills" => match parse_skills_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::Skills(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: SKILLS_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        "new" => match parse_new_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::New(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: NEW_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        "web" => match parse_web_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::Web(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: WEB_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        "package" => match parse_package_args(tail) {
            Ok(Some(cmd)) => Ok(Cli { mode, command: Command::Package(cmd) }),
            Ok(None) => Ok(Cli { mode, command: Command::Help { usage: PACKAGE_USAGE } }),
            Err(msg) => Err((mode, msg)),
        },
        other => Err((mode, format!("unknown command '{other}'. Run `voidlith --help` for usage."))),
    }
}
