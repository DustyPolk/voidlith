//! `voidlith inspect <file> [--json]` — pure-CPU inspection of `.vlbug` **Bug Report**
//! and `.vlsave` **World Save** files.

use crate::cli::OutputMode;
use crate::output;
use voidlith_sim::save_container::{BugDiagnostics, SaveInspection, inspect_save_file};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
struct InspectOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    inspection: &'a SaveInspection,
}

pub fn run(path: &Path, mode: OutputMode) -> i32 {
    let info = match inspect_save_file(path) {
        Ok(info) => info,
        Err(err) => {
            output::print_error(mode, "inspect", &err);
            return 1;
        }
    };

    match mode {
        OutputMode::Json => {
            output::print_json(&InspectOutput {
                ok: true,
                command: "inspect",
                path: path.display().to_string(),
                inspection: &info,
            });
        }
        OutputMode::Human => print_human(path, &info),
    }
    0
}

fn print_human(path: &Path, info: &SaveInspection) {
    let h = &info.header;
    let m = &info.meta;

    println!("File:           {}", path.display());
    println!("Kind:           {}", h.kind.label());
    println!("Format version: {}", h.format_version);
    println!("Game version:   {}", if h.game_version.is_empty() { "(empty)" } else { &h.game_version });

    let mut flags = Vec::new();
    if h.has_gpu() {
        flags.push("gpu");
    }
    if h.has_game_state() {
        flags.push("game_state");
    }
    if h.is_bug_report() {
        flags.push("bug_report");
    }
    println!("Flags:          {} ({:#x})", if flags.is_empty() { "none".to_string() } else { flags.join(", ") }, h.flags);
    println!("Clocks:         tick={} played={} world_ticks={} tick_rate={}Hz", m.tick, m.played, m.world_ticks, m.tick_rate);
    println!("RNG state:      {:#018x}", m.rng_state);
    println!("Payload CRC32:  {:#010x}", h.payload_crc32);
    println!("Sizes:          file={} B, compressed={} B, decompressed={} B", info.file_bytes, info.compressed_bytes, info.decompressed_bytes);

    match (&m.level_path, &m.level_entry) {
        (Some(lvl), Some(entry)) => println!("Level:          {lvl} (entry: {entry})"),
        (Some(lvl), None) => println!("Level:          {lvl}"),
        (None, _) => println!("Level:          none"),
    }

    let terrain_str = match (m.has_terrain, m.terrain_size) {
        (true, Some((w, h))) => format!("{w}x{h}"),
        (true, None) => "present".to_string(),
        (false, _) => "none".to_string(),
    };
    println!(
        "World summary:  actors={} lights={} solids={} tilemaps={} terrain={} scripts={}",
        m.actor_count, m.light_count, m.solid_count, m.tilemap_count, terrain_str, m.has_scripts
    );

    println!("Sections ({}):", info.sections.len());
    for sec in &info.sections {
        println!("  {:<6} {} B", sec.tag, sec.bytes);
    }

    if let Some(inpt) = &info.input {
        match inpt.seed {
            Some(seed) => println!("Input log:      ticks [{}..{}) ({} frames, seed={seed})", inpt.start_tick, inpt.end_tick, inpt.frames),
            None => println!("Input log:      ticks [{}..{}) ({} frames)", inpt.start_tick, inpt.end_tick, inpt.frames),
        }
    }

    if let Some(diag) = &info.diagnostics {
        print_diagnostics(diag);
    }
}

fn print_diagnostics(diag: &BugDiagnostics) {
    println!("Diagnostics:");
    println!("  Engine:       {} (game {})", diag.engine_version, diag.game_version);
    println!("  Platform:     {}/{}", diag.os, diag.arch);
    println!("  GPU adapter:  {}", diag.adapter_name);
    if let Some(panic) = &diag.panic {
        println!("  Panic:        {}", panic.replace('\n', " "));
    }
    if let Some(input) = &diag.input_error {
        println!("  Input:        {input}");
    }
    println!(
        "  Clocks:       checkpoint(tick={}, played={}) -> trigger(tick={}, played={})",
        diag.checkpoint_tick, diag.checkpoint_played, diag.trigger_tick, diag.trigger_played
    );
    let total_errors = diag.asset_errors.len() + diag.script_errors.len() + diag.tuning_errors.len() + diag.shader_errors.len();
    println!("  Errors ({total_errors}):");
    for (label, list) in [
        ("asset", &diag.asset_errors),
        ("script", &diag.script_errors),
        ("tuning", &diag.tuning_errors),
        ("shader", &diag.shader_errors),
    ] {
        for msg in list {
            println!("    [{label}] {msg}");
        }
    }
}
