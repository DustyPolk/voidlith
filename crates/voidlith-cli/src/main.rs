//! `voidlith` — pure-Rust, zero-GPU companion CLI for authoring, validation, and inspection
//! (SPEC.md, ADR-0013).

mod check;
mod cli;
mod game_crate;
mod inspect;
mod map;
mod new;
mod output;
mod package;
mod sheet;
mod skills;
mod web;

use cli::{Command, OutputMode, parse_args};
use serde::Serialize;
use std::process::ExitCode;

#[derive(Serialize)]
struct VersionOutput<'a> {
    ok: bool,
    command: &'a str,
    version: &'a str,
    lua_enabled: bool,
}

#[derive(Serialize)]
struct HelpOutput<'a> {
    ok: bool,
    command: &'a str,
    usage: &'a str,
}

fn main() -> ExitCode {
    let parsed = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err((mode, msg)) => {
            output::print_error(mode, "cli", &msg);
            return ExitCode::from(2);
        }
    };

    let code = match parsed.command {
        Command::Help { usage } => {
            match parsed.mode {
                OutputMode::Human => println!("{usage}"),
                OutputMode::Json => output::print_json(&HelpOutput { ok: true, command: "help", usage }),
            }
            0
        }
        Command::Version => {
            let version = env!("CARGO_PKG_VERSION");
            let lua_enabled = cfg!(feature = "lua");
            match parsed.mode {
                OutputMode::Human => {
                    if lua_enabled {
                        println!("voidlith {version} (+lua)");
                    } else {
                        println!("voidlith {version}");
                    }
                }
                OutputMode::Json => output::print_json(&VersionOutput { ok: true, command: "version", version, lua_enabled }),
            }
            0
        }
        Command::Inspect { path } => inspect::run(&path, parsed.mode),
        Command::Check { path } => check::run(&path, parsed.mode),
        Command::Sheet(ref cmd) => sheet::run(cmd, parsed.mode),
        Command::Map(ref cmd) => map::run(cmd, parsed.mode),
        Command::Skills(ref cmd) => skills::run(cmd, parsed.mode),
        Command::New(ref cmd) => new::run(cmd, parsed.mode),
        Command::Web(ref cmd) => web::run(cmd, parsed.mode),
        Command::Package(ref cmd) => package::run(cmd, parsed.mode),
    };

    ExitCode::from(code as u8)
}
