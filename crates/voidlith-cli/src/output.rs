//! Structured JSON and human-readable output helpers shared by all CLI subcommands.

use crate::cli::OutputMode;
use serde::Serialize;

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    command: &'a str,
    error: &'a str,
}

/// Prints a serializable value as pretty JSON to stdout.
pub fn print_json<T: Serialize>(value: &T) {
    let text = serde_json::to_string_pretty(value).expect("CLI output serialization cannot fail");
    println!("{text}");
}

/// Prints an error in either JSON (stdout) or human (stderr) format.
pub fn print_error(mode: OutputMode, command: &str, error: &str) {
    match mode {
        OutputMode::Json => print_json(&ErrorEnvelope { ok: false, command, error }),
        OutputMode::Human => eprintln!("error: {error}"),
    }
}
