//! `voidlith sheet <action> ... [--json]` — pure-CPU sprite sheet and Aseprite JSON
//! **Sidecar** inspection, authoring, strip/grid packing, and palette quantization
//! (SPEC.md, ADR-0010, ADR-0013).

use crate::cli::{OutputMode, next_val, parse_i32, parse_pair_i32, parse_u16, parse_u32, parse_usize};
use crate::output;
use voidlith_sim::assets::{
    AnimDirection, Grid, LoadOpts, PackFrame, PackOpts, Rect, SheetEdit, SheetOrigin, SidecarBuilder, SidecarSlice, SidecarSliceKey, decode_sheet_with, edit_sidecar, load_palette_colors, pack_png_strip,
    quantize_png, sidecar_path, pack_sheet,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const SHEET_USAGE: &str = "\
voidlith sheet — inspect, author, pack, and quantize sprite sheets and Aseprite JSON Sidecars

USAGE:
    voidlith sheet <action> [options] [--json]

ACTIONS:
    inspect <png-or-aseprite>
        Print dimensions, frame count, grid, tags, durations, pivot, slices, and frame events.

    new <png> --frames N --frame-w W --frame-h H [--columns C] [--duration MS] [--pivot X,Y] [--force]
        Create a placeholder sheet to draw over: N frames of W x H pixels, each a flat colour with
        a darker border so the cells are told apart, packed in a strip (or C columns), with its
        Sidecar beside it. Refuses to replace a <png> that exists unless --force.

    init <png> --frame-w W --frame-h H [--margin M] [--spacing S] [--duration MS] [--pivot X,Y]
        Create a validated Aseprite JSON Sidecar beside <png> via SidecarBuilder.

    grid <png> --frame-w W --frame-h H [--margin M] [--spacing S]
        Re-cut <png>'s Sidecar grid while preserving compatible tags and durations.

    tag <png> <op> ...
        Edit animation Tags in <png>'s Sidecar:
          add <name> --from F --to T
          rename <name> --to <new-name>
          delete <name>
          range <name> --from F --to T
          direction <name> <forward|reverse|pingpong|pingpong_reverse>
          repeat <name> <count>
          duration <name> --ms <ms>
          event <name> [--event <text> | --clear]

    duration <png> --frame N --ms MS
        Set frame N's duration in milliseconds (1..=65535).

    pivot <png> --x X --y Y
        Set the sheet's pivot point in untrimmed frame pixels.

    slice <png> <set|add|remove> <name> ...
        Edit named slices (hitboxes, 9-slice panels, keyed slices):
          set <name> --bounds X,Y,W,H [--center X,Y,W,H] [--pivot X,Y] [--frame N] [--data TEXT]
          add <name> --bounds X,Y,W,H [--center X,Y,W,H] [--pivot X,Y] [--frame N] [--data TEXT]
          remove <name>

    event <png> <set|add|clear> --frame N [--event TEXT]
        Set, append, or clear frame userData events on frame N.

    pack --out <png> [--columns N] [--margin M] [--spacing S] [--sidecar] <frame1.png> <frame2.png> ...
        Pack frame PNGs into a strip or grid PNG (and optional matching Sidecar).

    quantize <src.png> --palette <palette-file> --out <dst.png>
        Quantize <src.png> onto a .hex, .gpl, .png, or .aseprite palette.

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information";

/// Parsed options for `voidlith sheet init`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetInitOpts {
    pub png: PathBuf,
    pub frame_w: u32,
    pub frame_h: u32,
    pub margin: u32,
    pub spacing: u32,
    pub duration_ms: Option<u32>,
    pub pivot: Option<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetNewOpts {
    pub png: PathBuf,
    pub frames: u32,
    pub frame_w: u32,
    pub frame_h: u32,
    pub columns: Option<u32>,
    pub duration_ms: Option<u32>,
    pub pivot: Option<(i32, i32)>,
    pub force: bool,
}

/// Parsed options for `voidlith sheet pack`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetPackOpts {
    pub out: PathBuf,
    pub columns: Option<u32>,
    pub margin: u32,
    pub spacing: u32,
    pub sidecar: bool,
    pub inputs: Vec<PathBuf>,
}

/// Parsed `voidlith sheet` action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetCommand {
    Inspect {
        path: PathBuf,
    },
    New(SheetNewOpts),
    Init(SheetInitOpts),
    Grid {
        png: PathBuf,
        frame_w: u32,
        frame_h: u32,
        margin: u32,
        spacing: u32,
    },
    Tag {
        png: PathBuf,
        op: TagOp,
    },
    Duration {
        png: PathBuf,
        frame: usize,
        ms: u32,
    },
    Pivot {
        png: PathBuf,
        x: i32,
        y: i32,
    },
    Slice {
        png: PathBuf,
        op: SliceOp,
    },
    Event {
        png: PathBuf,
        op: EventOp,
    },
    Pack(SheetPackOpts),
    Quantize {
        src: PathBuf,
        palette: PathBuf,
        out: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagOp {
    Add { name: String, from: usize, to: usize },
    Rename { name: String, to: String },
    Delete { name: String },
    Range { name: String, from: usize, to: usize },
    Direction { name: String, direction: AnimDirection },
    Repeat { name: String, repeat: u16 },
    Duration { name: String, ms: u32 },
    Event { name: String, event: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SliceOp {
    Set(SidecarSlice),
    Add(SidecarSlice),
    Remove { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventOp {
    Set { frame: usize, event: String },
    Add { frame: usize, event: String },
    Clear { frame: usize },
}

// ================================================================================================
// Argument Parsing
// ================================================================================================

pub fn parse_sheet_args(args: &[String]) -> Result<Option<SheetCommand>, String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        return Ok(None);
    }
    let action = args[0].as_str();
    let tail = &args[1..];
    if tail.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }

    let cmd = match action {
        "inspect" => parse_inspect(tail)?,
        "new" => parse_new(tail)?,
        "init" => parse_init(tail)?,
        "grid" => parse_grid(tail)?,
        "tag" => parse_tag(tail)?,
        "duration" => parse_duration(tail)?,
        "pivot" => parse_pivot(tail)?,
        "slice" => parse_slice(tail)?,
        "event" => parse_event(tail)?,
        "pack" => parse_pack(tail)?,
        "quantize" => parse_quantize(tail)?,
        other => return Err(format!("unknown sheet action '{other}'. Run `voidlith sheet --help` for usage.")),
    };
    Ok(Some(cmd))
}

fn parse_rect(s: &str, flag: &str) -> Result<Rect, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("invalid {flag} '{s}': expected X,Y,W,H"));
    }
    Ok(Rect {
        x: parse_i32(parts[0].trim(), flag)?,
        y: parse_i32(parts[1].trim(), flag)?,
        w: parse_i32(parts[2].trim(), flag)?,
        h: parse_i32(parts[3].trim(), flag)?,
    })
}

fn parse_direction(s: &str) -> Result<AnimDirection, String> {
    match s.to_ascii_lowercase().as_str() {
        "forward" => Ok(AnimDirection::Forward),
        "reverse" => Ok(AnimDirection::Reverse),
        "pingpong" | "ping-pong" => Ok(AnimDirection::PingPong),
        "pingpong_reverse" | "ping-pong-reverse" | "pingpongreverse" => Ok(AnimDirection::PingPongReverse),
        _ => Err(format!(
            "invalid direction '{s}': expected forward, reverse, pingpong, or pingpong_reverse"
        )),
    }
}

fn direction_name(d: AnimDirection) -> &'static str {
    match d {
        AnimDirection::Forward => "forward",
        AnimDirection::Reverse => "reverse",
        AnimDirection::PingPong => "pingpong",
        AnimDirection::PingPongReverse => "pingpong_reverse",
    }
}

fn parse_inspect(args: &[String]) -> Result<SheetCommand, String> {
    let mut path = None;
    for a in args {
        if a.starts_with('-') {
            return Err(format!("unknown option '{a}' for 'sheet inspect'"));
        }
        if path.is_some() {
            return Err(format!("unexpected extra argument '{a}' for 'sheet inspect'"));
        }
        path = Some(PathBuf::from(a));
    }
    let path = path.ok_or_else(|| "missing required <png-or-aseprite> argument for 'sheet inspect'".to_string())?;
    Ok(SheetCommand::Inspect { path })
}

fn parse_new(args: &[String]) -> Result<SheetCommand, String> {
    let mut png = None;
    let (mut frames, mut frame_w, mut frame_h, mut columns, mut duration_ms, mut pivot) = (None, None, None, None, None, None);
    let mut force = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frames" => frames = Some(parse_u32(next_val(args, &mut i, "--frames")?, "--frames")?),
            "--frame-w" => frame_w = Some(parse_u32(next_val(args, &mut i, "--frame-w")?, "--frame-w")?),
            "--frame-h" => frame_h = Some(parse_u32(next_val(args, &mut i, "--frame-h")?, "--frame-h")?),
            "--columns" => columns = Some(parse_u32(next_val(args, &mut i, "--columns")?, "--columns")?),
            "--duration" => duration_ms = Some(parse_u32(next_val(args, &mut i, "--duration")?, "--duration")?),
            "--pivot" => pivot = Some(parse_pair_i32(next_val(args, &mut i, "--pivot")?, "--pivot")?),
            "--force" => force = true,
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet new'")),
            a => {
                if png.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet new'"));
                }
                png = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let png = png.ok_or_else(|| "missing required <png> argument for 'sheet new'".to_string())?;
    let frames = frames.ok_or_else(|| "missing required --frames N for 'sheet new'".to_string())?;
    let frame_w = frame_w.ok_or_else(|| "missing required --frame-w W for 'sheet new'".to_string())?;
    let frame_h = frame_h.ok_or_else(|| "missing required --frame-h H for 'sheet new'".to_string())?;
    Ok(SheetCommand::New(SheetNewOpts { png, frames, frame_w, frame_h, columns, duration_ms, pivot, force }))
}

fn parse_init(args: &[String]) -> Result<SheetCommand, String> {
    let mut png = None;
    let mut frame_w = None;
    let mut frame_h = None;
    let mut margin = 0u32;
    let mut spacing = 0u32;
    let mut duration_ms = None;
    let mut pivot = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frame-w" => frame_w = Some(parse_u32(next_val(args, &mut i, "--frame-w")?, "--frame-w")?),
            "--frame-h" => frame_h = Some(parse_u32(next_val(args, &mut i, "--frame-h")?, "--frame-h")?),
            "--margin" => margin = parse_u32(next_val(args, &mut i, "--margin")?, "--margin")?,
            "--spacing" => spacing = parse_u32(next_val(args, &mut i, "--spacing")?, "--spacing")?,
            "--duration" => duration_ms = Some(parse_u32(next_val(args, &mut i, "--duration")?, "--duration")?),
            "--pivot" => pivot = Some(parse_pair_i32(next_val(args, &mut i, "--pivot")?, "--pivot")?),
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet init'")),
            a => {
                if png.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet init'"));
                }
                png = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let png = png.ok_or_else(|| "missing required <png> argument for 'sheet init'".to_string())?;
    let frame_w = frame_w.ok_or_else(|| "missing required --frame-w W for 'sheet init'".to_string())?;
    let frame_h = frame_h.ok_or_else(|| "missing required --frame-h H for 'sheet init'".to_string())?;
    Ok(SheetCommand::Init(SheetInitOpts {
        png,
        frame_w,
        frame_h,
        margin,
        spacing,
        duration_ms,
        pivot,
    }))
}

fn parse_grid(args: &[String]) -> Result<SheetCommand, String> {
    let mut png = None;
    let mut frame_w = None;
    let mut frame_h = None;
    let mut margin = 0u32;
    let mut spacing = 0u32;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frame-w" => frame_w = Some(parse_u32(next_val(args, &mut i, "--frame-w")?, "--frame-w")?),
            "--frame-h" => frame_h = Some(parse_u32(next_val(args, &mut i, "--frame-h")?, "--frame-h")?),
            "--margin" => margin = parse_u32(next_val(args, &mut i, "--margin")?, "--margin")?,
            "--spacing" => spacing = parse_u32(next_val(args, &mut i, "--spacing")?, "--spacing")?,
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet grid'")),
            a => {
                if png.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet grid'"));
                }
                png = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let png = png.ok_or_else(|| "missing required <png> argument for 'sheet grid'".to_string())?;
    let frame_w = frame_w.ok_or_else(|| "missing required --frame-w W for 'sheet grid'".to_string())?;
    let frame_h = frame_h.ok_or_else(|| "missing required --frame-h H for 'sheet grid'".to_string())?;
    Ok(SheetCommand::Grid { png, frame_w, frame_h, margin, spacing })
}

fn parse_tag(args: &[String]) -> Result<SheetCommand, String> {
    if args.len() < 2 {
        return Err("usage: voidlith sheet tag <png> <add|rename|delete|range|direction|repeat|duration|event> ...".into());
    }
    let png = PathBuf::from(&args[0]);
    let op_name = args[1].as_str();
    let tail = &args[2..];

    let op = match op_name {
        "add" => {
            let mut name = None;
            let mut from = None;
            let mut to = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--from" => from = Some(parse_usize(next_val(tail, &mut i, "--from")?, "--from")?),
                    "--to" => to = Some(parse_usize(next_val(tail, &mut i, "--to")?, "--to")?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag add'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag add'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag add'".to_string())?;
            let from = from.ok_or_else(|| "missing required --from F for 'sheet tag add'".to_string())?;
            let to = to.ok_or_else(|| "missing required --to T for 'sheet tag add'".to_string())?;
            TagOp::Add { name, from, to }
        }
        "rename" => {
            let mut name = None;
            let mut to = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--to" => to = Some(next_val(tail, &mut i, "--to")?.to_string()),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag rename'")),
                    a => {
                        if name.is_none() {
                            name = Some(a.to_string());
                        } else if to.is_none() {
                            to = Some(a.to_string());
                        } else {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag rename'"));
                        }
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag rename'".to_string())?;
            let to = to.ok_or_else(|| "missing required --to <new-name> for 'sheet tag rename'".to_string())?;
            TagOp::Rename { name, to }
        }
        "delete" => {
            let mut name = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag delete'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag delete'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag delete'".to_string())?;
            TagOp::Delete { name }
        }
        "range" => {
            let mut name = None;
            let mut from = None;
            let mut to = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--from" => from = Some(parse_usize(next_val(tail, &mut i, "--from")?, "--from")?),
                    "--to" => to = Some(parse_usize(next_val(tail, &mut i, "--to")?, "--to")?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag range'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag range'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag range'".to_string())?;
            let from = from.ok_or_else(|| "missing required --from F for 'sheet tag range'".to_string())?;
            let to = to.ok_or_else(|| "missing required --to T for 'sheet tag range'".to_string())?;
            TagOp::Range { name, from, to }
        }
        "direction" => {
            let mut name = None;
            let mut direction = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--direction" | "--dir" => direction = Some(parse_direction(next_val(tail, &mut i, "--direction")?)?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag direction'")),
                    a => {
                        if name.is_none() {
                            name = Some(a.to_string());
                        } else if direction.is_none() {
                            direction = Some(parse_direction(a)?);
                        } else {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag direction'"));
                        }
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag direction'".to_string())?;
            let direction = direction.ok_or_else(|| "missing direction for 'sheet tag direction'".to_string())?;
            TagOp::Direction { name, direction }
        }
        "repeat" => {
            let mut name = None;
            let mut repeat = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--repeat" | "--count" => repeat = Some(parse_u16(next_val(tail, &mut i, "--repeat")?, "--repeat")?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag repeat'")),
                    a => {
                        if name.is_none() {
                            name = Some(a.to_string());
                        } else if repeat.is_none() {
                            repeat = Some(parse_u16(a, "repeat")?);
                        } else {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag repeat'"));
                        }
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag repeat'".to_string())?;
            let repeat = repeat.ok_or_else(|| "missing repeat count for 'sheet tag repeat'".to_string())?;
            TagOp::Repeat { name, repeat }
        }
        "duration" => {
            let mut name = None;
            let mut ms = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--ms" => ms = Some(parse_u32(next_val(tail, &mut i, "--ms")?, "--ms")?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag duration'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag duration'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag duration'".to_string())?;
            let ms = ms.ok_or_else(|| "missing required --ms MS for 'sheet tag duration'".to_string())?;
            TagOp::Duration { name, ms }
        }
        "event" => {
            let mut name = None;
            let mut event: Option<String> = None;
            let mut clear = false;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--event" => event = Some(next_val(tail, &mut i, "--event")?.to_string()),
                    "--clear" => clear = true,
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet tag event'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet tag event'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing tag <name> for 'sheet tag event'".to_string())?;
            if clear && event.is_some() {
                return Err("cannot pass both --event and --clear for 'sheet tag event'".into());
            }
            if !clear && event.is_none() {
                return Err("missing --event TEXT or --clear for 'sheet tag event'".into());
            }
            TagOp::Event { name, event: if clear { None } else { event } }
        }
        other => {
            return Err(format!(
                "unknown tag action '{other}': expected add, rename, delete, range, direction, repeat, duration, or event"
            ));
        }
    };
    Ok(SheetCommand::Tag { png, op })
}

fn parse_duration(args: &[String]) -> Result<SheetCommand, String> {
    let mut png = None;
    let mut frame = None;
    let mut ms = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--frame" => frame = Some(parse_usize(next_val(args, &mut i, "--frame")?, "--frame")?),
            "--ms" => ms = Some(parse_u32(next_val(args, &mut i, "--ms")?, "--ms")?),
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet duration'")),
            a => {
                if png.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet duration'"));
                }
                png = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let png = png.ok_or_else(|| "missing required <png> argument for 'sheet duration'".to_string())?;
    let frame = frame.ok_or_else(|| "missing required --frame N for 'sheet duration'".to_string())?;
    let ms = ms.ok_or_else(|| "missing required --ms MS for 'sheet duration'".to_string())?;
    Ok(SheetCommand::Duration { png, frame, ms })
}

fn parse_pivot(args: &[String]) -> Result<SheetCommand, String> {
    let mut png = None;
    let mut x = None;
    let mut y = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--x" => x = Some(parse_i32(next_val(args, &mut i, "--x")?, "--x")?),
            "--y" => y = Some(parse_i32(next_val(args, &mut i, "--y")?, "--y")?),
            "--at" => {
                let (px, py) = parse_pair_i32(next_val(args, &mut i, "--at")?, "--at")?;
                x = Some(px);
                y = Some(py);
            }
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet pivot'")),
            a => {
                if png.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet pivot'"));
                }
                png = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let png = png.ok_or_else(|| "missing required <png> argument for 'sheet pivot'".to_string())?;
    let x = x.ok_or_else(|| "missing required --x X for 'sheet pivot'".to_string())?;
    let y = y.ok_or_else(|| "missing required --y Y for 'sheet pivot'".to_string())?;
    Ok(SheetCommand::Pivot { png, x, y })
}

fn parse_slice(args: &[String]) -> Result<SheetCommand, String> {
    if args.len() < 2 {
        return Err("usage: voidlith sheet slice <png> <set|add|remove> <name> ...".into());
    }
    let png = PathBuf::from(&args[0]);
    let op_name = args[1].as_str();
    let tail = &args[2..];

    let op = match op_name {
        "set" | "add" => {
            let mut name = None;
            let mut bounds = None;
            let mut center = None;
            let mut pivot = None;
            let mut frame = 0usize;
            let mut data = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--bounds" => bounds = Some(parse_rect(next_val(tail, &mut i, "--bounds")?, "--bounds")?),
                    "--center" => center = Some(parse_rect(next_val(tail, &mut i, "--center")?, "--center")?),
                    "--pivot" => pivot = Some(parse_pair_i32(next_val(tail, &mut i, "--pivot")?, "--pivot")?),
                    "--frame" => frame = parse_usize(next_val(tail, &mut i, "--frame")?, "--frame")?,
                    "--data" => data = Some(next_val(tail, &mut i, "--data")?.to_string()),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet slice {op_name}'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet slice {op_name}'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| format!("missing slice <name> for 'sheet slice {op_name}'"))?;
            let bounds = bounds.ok_or_else(|| format!("missing required --bounds X,Y,W,H for 'sheet slice {op_name}'"))?;
            let mut key = SidecarSliceKey::new(frame, bounds);
            if let Some(c) = center {
                key = key.with_center(c);
            }
            if let Some((px, py)) = pivot {
                key = key.with_pivot(px, py);
            }
            let mut slice = SidecarSlice::keyed(name, vec![key]);
            if let Some(d) = data {
                slice = slice.with_data(d);
            }
            if op_name == "set" { SliceOp::Set(slice) } else { SliceOp::Add(slice) }
        }
        "remove" => {
            let mut name = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet slice remove'")),
                    a => {
                        if name.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'sheet slice remove'"));
                        }
                        name = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let name = name.ok_or_else(|| "missing slice <name> for 'sheet slice remove'".to_string())?;
            SliceOp::Remove { name }
        }
        other => return Err(format!("unknown slice action '{other}': expected set, add, or remove")),
    };
    Ok(SheetCommand::Slice { png, op })
}

fn parse_event(args: &[String]) -> Result<SheetCommand, String> {
    if args.len() < 2 {
        return Err("usage: voidlith sheet event <png> <set|add|clear> --frame N [--event TEXT]".into());
    }
    let png = PathBuf::from(&args[0]);
    let op_name = args[1].as_str();
    let tail = &args[2..];

    let mut frame = None;
    let mut event = None;
    let mut i = 0;
    while i < tail.len() {
        match tail[i].as_str() {
            "--frame" => frame = Some(parse_usize(next_val(tail, &mut i, "--frame")?, "--frame")?),
            "--event" => event = Some(next_val(tail, &mut i, "--event")?.to_string()),
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet event {op_name}'")),
            a => return Err(format!("unexpected positional argument '{a}' for 'sheet event {op_name}'")),
        }
        i += 1;
    }
    let frame = frame.ok_or_else(|| format!("missing required --frame N for 'sheet event {op_name}'"))?;
    let op = match op_name {
        "set" => {
            let event = event.ok_or_else(|| "missing required --event TEXT for 'sheet event set'".to_string())?;
            EventOp::Set { frame, event }
        }
        "add" => {
            let event = event.ok_or_else(|| "missing required --event TEXT for 'sheet event add'".to_string())?;
            EventOp::Add { frame, event }
        }
        "clear" => {
            if event.is_some() {
                return Err("'sheet event clear' does not accept --event".into());
            }
            EventOp::Clear { frame }
        }
        other => return Err(format!("unknown event action '{other}': expected set, add, or clear")),
    };
    Ok(SheetCommand::Event { png, op })
}

fn parse_pack(args: &[String]) -> Result<SheetCommand, String> {
    let mut out = None;
    let mut columns = None;
    let mut margin = 0u32;
    let mut spacing = 0u32;
    let mut sidecar = false;
    let mut inputs = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(PathBuf::from(next_val(args, &mut i, "--out")?)),
            "--columns" => columns = Some(parse_u32(next_val(args, &mut i, "--columns")?, "--columns")?),
            "--margin" => margin = parse_u32(next_val(args, &mut i, "--margin")?, "--margin")?,
            "--spacing" => spacing = parse_u32(next_val(args, &mut i, "--spacing")?, "--spacing")?,
            "--sidecar" => sidecar = true,
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet pack'")),
            a => inputs.push(PathBuf::from(a)),
        }
        i += 1;
    }
    let out = out.ok_or_else(|| "missing required --out <png> for 'sheet pack'".to_string())?;
    if inputs.is_empty() {
        return Err("missing input frame PNGs for 'sheet pack'".into());
    }
    Ok(SheetCommand::Pack(SheetPackOpts {
        out,
        columns,
        margin,
        spacing,
        sidecar,
        inputs,
    }))
}

fn parse_quantize(args: &[String]) -> Result<SheetCommand, String> {
    let mut src = None;
    let mut palette = None;
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--palette" => palette = Some(PathBuf::from(next_val(args, &mut i, "--palette")?)),
            "--out" | "-o" => out = Some(PathBuf::from(next_val(args, &mut i, "--out")?)),
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'sheet quantize'")),
            a => {
                if src.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'sheet quantize'"));
                }
                src = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }
    let src = src.ok_or_else(|| "missing required <src.png> argument for 'sheet quantize'".to_string())?;
    let palette = palette.ok_or_else(|| "missing required --palette <palette-file> for 'sheet quantize'".to_string())?;
    let out = out.ok_or_else(|| "missing required --out <dst.png> for 'sheet quantize'".to_string())?;
    Ok(SheetCommand::Quantize { src, palette, out })
}

// ================================================================================================
// Execution & Output Schemas
// ================================================================================================

#[derive(Serialize)]
struct RectJson {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl From<Rect> for RectJson {
    fn from(r: Rect) -> Self {
        Self { x: r.x, y: r.y, w: r.w, h: r.h }
    }
}

#[derive(Serialize)]
struct GridJson {
    frame: [u32; 2],
    columns: u32,
    rows: u32,
    margin: u32,
    spacing: u32,
}

#[derive(Serialize)]
struct TagJson<'a> {
    name: &'a str,
    from: usize,
    to: usize,
    direction: &'static str,
    repeat: u16,
    event: Option<&'a str>,
}

#[derive(Serialize)]
struct SliceKeyJson {
    frame: usize,
    bounds: RectJson,
    center: Option<RectJson>,
    pivot: Option<[i32; 2]>,
}

#[derive(Serialize)]
struct SliceJson<'a> {
    name: &'a str,
    data: Option<&'a str>,
    keys: Vec<SliceKeyJson>,
}

#[derive(Serialize)]
struct EventJson<'a> {
    frame: usize,
    event: &'a str,
}

#[derive(Serialize)]
struct SheetInspectOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    origin: &'static str,
    app: Option<&'a str>,
    sidecar: Option<String>,
    image_size: [u32; 2],
    frame_size: [u32; 2],
    frame_count: usize,
    grid: Option<GridJson>,
    pivot: [i32; 2],
    durations_ms: &'a [u32],
    tags: Vec<TagJson<'a>>,
    slices: Vec<SliceJson<'a>>,
    events: Vec<EventJson<'a>>,
}

#[derive(Serialize)]
struct SheetInitOutput {
    ok: bool,
    command: &'static str,
    png: String,
    sidecar: String,
    image_size: [u32; 2],
    frame_size: [u32; 2],
    frame_count: usize,
    margin: u32,
    spacing: u32,
    duration_ms: u32,
    pivot: Option<[i32; 2]>,
}

#[derive(Serialize)]
struct SheetGridOutput {
    ok: bool,
    command: &'static str,
    png: String,
    sidecar: String,
    changed: bool,
    frame_size: [u32; 2],
    margin: u32,
    spacing: u32,
}

#[derive(Serialize)]
struct SheetTagOutput<'a> {
    ok: bool,
    command: &'static str,
    action: &'static str,
    png: String,
    sidecar: String,
    tag: &'a str,
    changed: bool,
}

#[derive(Serialize)]
struct SheetDurationOutput {
    ok: bool,
    command: &'static str,
    png: String,
    sidecar: String,
    frame: usize,
    ms: u32,
    changed: bool,
}

#[derive(Serialize)]
struct SheetPivotOutput {
    ok: bool,
    command: &'static str,
    png: String,
    sidecar: String,
    pivot: [i32; 2],
    changed: bool,
}

#[derive(Serialize)]
struct SheetSliceOutput<'a> {
    ok: bool,
    command: &'static str,
    action: &'static str,
    png: String,
    sidecar: String,
    slice: &'a str,
    changed: bool,
}

#[derive(Serialize)]
struct SheetEventOutput<'a> {
    ok: bool,
    command: &'static str,
    action: &'static str,
    png: String,
    sidecar: String,
    frame: usize,
    event: Option<&'a str>,
    changed: bool,
}

#[derive(Serialize)]
struct SheetPackOutput {
    ok: bool,
    command: &'static str,
    out: String,
    sidecar: Option<String>,
    image_size: [u32; 2],
    frame_size: [u32; 2],
    frame_count: usize,
    columns: u32,
    rows: u32,
    margin: u32,
    spacing: u32,
}

#[derive(Serialize)]
struct SheetQuantizeOutput {
    ok: bool,
    command: &'static str,
    src: String,
    palette: String,
    out: String,
    image_size: [u32; 2],
    palette_colors: usize,
}

pub fn run(cmd: &SheetCommand, mode: OutputMode) -> i32 {
    match cmd {
        SheetCommand::Inspect { path } => run_inspect(path, mode),
        SheetCommand::New(opts) => run_new(opts, mode),
        SheetCommand::Init(opts) => run_init(opts, mode),
        SheetCommand::Grid { png, frame_w, frame_h, margin, spacing } => run_grid(png, *frame_w, *frame_h, *margin, *spacing, mode),
        SheetCommand::Tag { png, op } => run_tag(png, op, mode),
        SheetCommand::Duration { png, frame, ms } => run_duration(png, *frame, *ms, mode),
        SheetCommand::Pivot { png, x, y } => run_pivot(png, *x, *y, mode),
        SheetCommand::Slice { png, op } => run_slice(png, op, mode),
        SheetCommand::Event { png, op } => run_event(png, op, mode),
        SheetCommand::Pack(opts) => run_pack(opts, mode),
        SheetCommand::Quantize { src, palette, out } => run_quantize(src, palette, out, mode),
    }
}

fn infer_grid(frame_size: (u32, u32), cells: &[Rect], origin: &SheetOrigin) -> Option<GridJson> {
    if let SheetOrigin::Grid(g) = origin {
        let mut xs: Vec<i32> = cells.iter().map(|c| c.x).collect();
        let mut ys: Vec<i32> = cells.iter().map(|c| c.y).collect();
        xs.sort_unstable();
        xs.dedup();
        ys.sort_unstable();
        ys.dedup();
        return Some(GridJson {
            frame: [g.frame.0, g.frame.1],
            columns: xs.len().max(1) as u32,
            rows: ys.len().max(1) as u32,
            margin: g.margin,
            spacing: g.spacing,
        });
    }
    if cells.is_empty() {
        return None;
    }
    let (fw, fh) = (frame_size.0 as i32, frame_size.1 as i32);
    if fw <= 0 || fh <= 0 || cells.iter().any(|c| c.w != fw || c.h != fh || c.x < 0 || c.y < 0) {
        return None;
    }
    let mut xs: Vec<i32> = cells.iter().map(|c| c.x).collect();
    let mut ys: Vec<i32> = cells.iter().map(|c| c.y).collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();

    let margin_x = xs[0];
    let margin_y = ys[0];
    if margin_x != margin_y {
        return None;
    }
    let margin = margin_x as u32;

    let step_x = xs.windows(2).map(|w| w[1] - w[0]).min();
    let step_y = ys.windows(2).map(|w| w[1] - w[0]).min();
    let spacing_x = match step_x {
        Some(dx) if dx >= fw => Some((dx - fw) as u32),
        Some(_) => return None,
        None => None,
    };
    let spacing_y = match step_y {
        Some(dy) if dy >= fh => Some((dy - fh) as u32),
        Some(_) => return None,
        None => None,
    };
    let spacing = match (spacing_x, spacing_y) {
        (Some(sx), Some(sy)) if sx == sy => sx,
        (Some(_), Some(_)) => return None,
        (Some(s), None) | (None, Some(s)) => s,
        (None, None) => 0,
    };

    let pitch_x = fw + spacing as i32;
    let pitch_y = fh + spacing as i32;
    let mut max_col = 0u32;
    let mut max_row = 0u32;
    for c in cells {
        let rx = c.x - margin_x;
        let ry = c.y - margin_y;
        if rx % pitch_x != 0 || ry % pitch_y != 0 {
            return None;
        }
        max_col = max_col.max((rx / pitch_x) as u32);
        max_row = max_row.max((ry / pitch_y) as u32);
    }

    Some(GridJson {
        frame: [frame_size.0, frame_size.1],
        columns: max_col + 1,
        rows: max_row + 1,
        margin,
        spacing,
    })
}

fn run_inspect(path: &Path, mode: OutputMode) -> i32 {
    let sheet = match decode_sheet_with(path, LoadOpts::default()) {
        Ok(s) => s,
        Err(err) => {
            output::print_error(mode, "sheet inspect", &err);
            return 1;
        }
    };
    let d = &sheet.decoded;
    let (origin, app, sidecar) = match &sheet.origin {
        SheetOrigin::Aseprite => ("aseprite", None, None),
        SheetOrigin::Sidecar { app } => ("sidecar", Some(app.as_str()).filter(|a| !a.is_empty()), Some(sidecar_path(path).display().to_string())),
        SheetOrigin::Grid(_) => ("grid", None, None),
        SheetOrigin::Image => ("image", None, None),
    };

    let frame_pivot = |i: usize| -> (i32, i32) {
        match (d.layout.pivots.get(i), d.layout.untrimmed.get(i)) {
            (Some(&(px, py)), Some(&(ux, uy))) => (px - ux, py - uy),
            _ => (0, 0),
        }
    };
    let (px0, py0) = frame_pivot(0);
    let grid = infer_grid(d.size, &d.layout.cells, &sheet.origin);

    let tags: Vec<TagJson<'_>> = d
        .tags
        .iter()
        .map(|t| TagJson {
            name: &t.name,
            from: t.from,
            to: t.to,
            direction: direction_name(t.direction),
            repeat: t.repeat,
            event: t.event.as_deref(),
        })
        .collect();

    let slices: Vec<SliceJson<'_>> = d
        .slices
        .iter()
        .map(|sl| {
            let mut keys = Vec::new();
            let mut prev: Option<(Rect, Option<Rect>, Option<(i32, i32)>)> = None;
            for (frame_idx, key_opt) in sl.keys.iter().enumerate() {
                let Some(k) = key_opt else {
                    prev = None;
                    continue;
                };
                let (px, py) = frame_pivot(frame_idx);
                let bounds = Rect { x: k.rect.x + px, y: k.rect.y + py, w: k.rect.w, h: k.rect.h };
                let cur = (bounds, k.center, k.pivot);
                if prev != Some(cur) {
                    keys.push(SliceKeyJson {
                        frame: frame_idx,
                        bounds: bounds.into(),
                        center: k.center.map(Into::into),
                        pivot: k.pivot.map(|(x, y)| [x, y]),
                    });
                    prev = Some(cur);
                }
            }
            SliceJson { name: &sl.name, data: sl.data.as_deref(), keys }
        })
        .collect();

    let events: Vec<EventJson<'_>> = d.events.iter().map(|(frame, event)| EventJson { frame: *frame, event: event.as_str() }).collect();

    let out = SheetInspectOutput {
        ok: true,
        command: "sheet inspect",
        path: path.display().to_string(),
        origin,
        app,
        sidecar,
        image_size: [d.layout.image.0, d.layout.image.1],
        frame_size: [d.size.0, d.size.1],
        frame_count: d.frame_count,
        grid,
        pivot: [px0, py0],
        durations_ms: &d.durations_ms,
        tags,
        slices,
        events,
    };

    match mode {
        OutputMode::Json => output::print_json(&out),
        OutputMode::Human => {
            println!("File:       {}", out.path);
            match (out.origin, out.app) {
                ("sidecar", Some(app)) => println!("Origin:     sidecar (app={app})"),
                (o, _) => println!("Origin:     {o}"),
            }
            if let Some(sc) = &out.sidecar {
                println!("Sidecar:    {sc}");
            }
            println!("Image:      {}x{}", out.image_size[0], out.image_size[1]);
            println!("Frame:      {}x{} ({} frames)", out.frame_size[0], out.frame_size[1], out.frame_count);
            if let Some(g) = &out.grid {
                println!("Grid:       {}x{} ({}x{} cells, margin={}, spacing={})", g.frame[0], g.frame[1], g.columns, g.rows, g.margin, g.spacing);
            }
            println!("Pivot:      {},{}", out.pivot[0], out.pivot[1]);
            let durs: Vec<String> = out.durations_ms.iter().map(|m| format!("{m}ms")).collect();
            println!("Durations:  {}", durs.join(", "));
            println!("Tags ({}):", out.tags.len());
            for t in &out.tags {
                let rep = if t.repeat == 0 { "loop".to_string() } else { format!("repeat={}", t.repeat) };
                let ev = t.event.map(|e| format!(" event={e:?}")).unwrap_or_default();
                println!("  {} [{}..={}] {} {}{}", t.name, t.from, t.to, t.direction, rep, ev);
            }
            println!("Slices ({}):", out.slices.len());
            for s in &out.slices {
                let data = s.data.map(|d| format!(" data={d:?}")).unwrap_or_default();
                println!("  {}{}", s.name, data);
                for k in &s.keys {
                    let center = k
                        .center
                        .as_ref()
                        .map(|c| format!(" center={},{},{}x{}", c.x, c.y, c.w, c.h))
                        .unwrap_or_default();
                    let piv = k.pivot.map(|p| format!(" pivot={},{}", p[0], p[1])).unwrap_or_default();
                    println!("    frame {}: bounds={},{},{}x{}{}{}", k.frame, k.bounds.x, k.bounds.y, k.bounds.w, k.bounds.h, center, piv);
                }
            }
            println!("Events ({}):", out.events.len());
            for e in &out.events {
                println!("  frame {}: {}", e.frame, e.event);
            }
        }
    }
    0
}

const PLACEHOLDER_COLORS: [[u8; 3]; 6] = [[224, 108, 117], [229, 192, 123], [152, 195, 121], [86, 182, 194], [97, 175, 239], [198, 120, 221]];

fn placeholder_frame(index: u32, w: u32, h: u32) -> Result<PackFrame, String> {
    let [r, g, b] = PLACEHOLDER_COLORS[index as usize % PLACEHOLDER_COLORS.len()];
    let mut rgba = Vec::with_capacity((w as usize).saturating_mul(h as usize).saturating_mul(4));
    for y in 0..h {
        for x in 0..w {
            let edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let [r, g, b] = if edge { [r / 2, g / 2, b / 2] } else { [r, g, b] };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    PackFrame::new(w, h, rgba)
}

fn run_new(opts: &SheetNewOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<SheetPackOutput, String> {
        if opts.frames == 0 {
            return Err("--frames must be at least 1".into());
        }
        if opts.frame_w == 0 || opts.frame_h == 0 {
            return Err("--frame-w and --frame-h must be at least 1".into());
        }
        if opts.png.exists() && !opts.force {
            return Err(format!("{}: already exists; draw on it, or pass --force to replace it with a new placeholder", opts.png.display()));
        }
        let frames = (0..opts.frames).map(|i| placeholder_frame(i, opts.frame_w, opts.frame_h)).collect::<Result<Vec<_>, _>>()?;
        let mut pack_opts = PackOpts::strip();
        if let Some(cols) = opts.columns {
            pack_opts = pack_opts.columns(cols);
        }
        let packed = pack_sheet(&frames, pack_opts)?;
        let name = opts.png.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: output path has no file name", opts.png.display()))?;
        let mut builder = SidecarBuilder::from_packed(name, &packed)?;
        if let Some(ms) = opts.duration_ms {
            builder = builder.default_duration_ms(ms);
        }
        if let Some((px, py)) = opts.pivot {
            builder = builder.pivot(px, py);
        }
        let _ = builder.build()?;
        builder.check_writable(&sidecar_path(&opts.png))?;
        packed.write_png(&opts.png)?;
        let sidecar = builder.write_for_png(&opts.png)?.display().to_string();
        Ok(SheetPackOutput {
            ok: true,
            command: "sheet new",
            out: opts.png.display().to_string(),
            sidecar: Some(sidecar),
            image_size: [packed.width, packed.height],
            frame_size: [packed.frame_size.0, packed.frame_size.1],
            frame_count: packed.frames.len(),
            columns: packed.columns,
            rows: packed.rows,
            margin: 0,
            spacing: 0,
        })
    })();

    match res {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!(
                    "wrote {} + {} ({} frames of {}x{}, {}x{} grid, {}x{} pixels); draw over the frames, then run `voidlith check`",
                    out.out,
                    out.sidecar.as_deref().unwrap_or(""),
                    out.frame_count,
                    out.frame_size[0],
                    out.frame_size[1],
                    out.columns,
                    out.rows,
                    out.image_size[0],
                    out.image_size[1]
                ),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet new", &err);
            1
        }
    }
}

fn run_init(opts: &SheetInitOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<SheetInitOutput, String> {
        let grid = Grid::new(opts.frame_w, opts.frame_h).margin(opts.margin).spacing(opts.spacing);
        let mut builder = SidecarBuilder::from_png(&opts.png, grid)?;
        let dur = opts.duration_ms.unwrap_or(100);
        if let Some(ms) = opts.duration_ms {
            builder = builder.default_duration_ms(ms);
        }
        if let Some((px, py)) = opts.pivot {
            builder = builder.pivot(px, py);
        }
        let sc = builder.write_for_png(&opts.png)?;
        Ok(SheetInitOutput {
            ok: true,
            command: "sheet init",
            png: opts.png.display().to_string(),
            sidecar: sc.display().to_string(),
            image_size: [builder.image_size().0, builder.image_size().1],
            frame_size: [builder.frame_size().0, builder.frame_size().1],
            frame_count: builder.frame_count(),
            margin: opts.margin,
            spacing: opts.spacing,
            duration_ms: dur,
            pivot: opts.pivot.map(|(x, y)| [x, y]),
        })
    })();

    match res {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!(
                    "wrote {} ({} frames, {}x{}, {}ms)",
                    out.sidecar, out.frame_count, out.frame_size[0], out.frame_size[1], out.duration_ms
                ),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet init", &err);
            1
        }
    }
}

fn apply_edit(png: &Path, edit: &SheetEdit) -> Result<(PathBuf, bool), String> {
    let sc = sidecar_path(png);
    let existing = match std::fs::read_to_string(&sc) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", sc.display())),
    };
    match edit_sidecar(png, LoadOpts::default(), existing.as_deref(), edit)? {
        Some(new_text) => {
            std::fs::write(&sc, new_text).map_err(|e| format!("{}: {e}", sc.display()))?;
            Ok((sc, true))
        }
        None => Ok((sc, false)),
    }
}

fn run_grid(png: &Path, frame_w: u32, frame_h: u32, margin: u32, spacing: u32, mode: OutputMode) -> i32 {
    let grid = Grid::new(frame_w, frame_h).margin(margin).spacing(spacing);
    match apply_edit(png, &SheetEdit::Grid(grid)) {
        Ok((sc, changed)) => {
            let out = SheetGridOutput {
                ok: true,
                command: "sheet grid",
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                changed,
                frame_size: [frame_w, frame_h],
                margin,
                spacing,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (grid {}x{}, margin={}, spacing={})", if changed { "updated" } else { "unchanged" }, out.sidecar, frame_w, frame_h, margin, spacing),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet grid", &err);
            1
        }
    }
}

fn run_tag(png: &Path, op: &TagOp, mode: OutputMode) -> i32 {
    let (action, tag_name, edit) = match op {
        TagOp::Add { name, from, to } => ("add", name.as_str(), SheetEdit::AddTag { name: name.clone(), from: *from, to: *to }),
        TagOp::Rename { name, to } => ("rename", to.as_str(), SheetEdit::RenameTag { name: name.clone(), to: to.clone() }),
        TagOp::Delete { name } => ("delete", name.as_str(), SheetEdit::DeleteTag { name: name.clone() }),
        TagOp::Range { name, from, to } => ("range", name.as_str(), SheetEdit::TagRange { name: name.clone(), from: *from, to: *to }),
        TagOp::Direction { name, direction } => ("direction", name.as_str(), SheetEdit::TagDirection { name: name.clone(), direction: *direction }),
        TagOp::Repeat { name, repeat } => ("repeat", name.as_str(), SheetEdit::TagRepeat { name: name.clone(), repeat: *repeat }),
        TagOp::Duration { name, ms } => ("duration", name.as_str(), SheetEdit::TagDuration { name: name.clone(), ms: *ms }),
        TagOp::Event { name, event } => ("event", name.as_str(), SheetEdit::TagEvent { name: name.clone(), event: event.clone() }),
    };

    match apply_edit(png, &edit) {
        Ok((sc, changed)) => {
            let out = SheetTagOutput {
                ok: true,
                command: "sheet tag",
                action,
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                tag: tag_name,
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (tag {action} '{tag_name}')", if changed { "updated" } else { "unchanged" }, out.sidecar),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet tag", &err);
            1
        }
    }
}

fn run_duration(png: &Path, frame: usize, ms: u32, mode: OutputMode) -> i32 {
    match apply_edit(png, &SheetEdit::FrameDuration { frame, ms }) {
        Ok((sc, changed)) => {
            let out = SheetDurationOutput {
                ok: true,
                command: "sheet duration",
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                frame,
                ms,
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (frame {frame} = {ms}ms)", if changed { "updated" } else { "unchanged" }, out.sidecar),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet duration", &err);
            1
        }
    }
}

fn run_pivot(png: &Path, x: i32, y: i32, mode: OutputMode) -> i32 {
    match apply_edit(png, &SheetEdit::Pivot { at: (x, y) }) {
        Ok((sc, changed)) => {
            let out = SheetPivotOutput {
                ok: true,
                command: "sheet pivot",
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                pivot: [x, y],
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (pivot {x},{y})", if changed { "updated" } else { "unchanged" }, out.sidecar),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet pivot", &err);
            1
        }
    }
}

fn run_slice(png: &Path, op: &SliceOp, mode: OutputMode) -> i32 {
    let (action, name, edit) = match op {
        SliceOp::Set(s) => ("set", s.name.as_str(), SheetEdit::SetSlice(s.clone())),
        SliceOp::Add(s) => ("add", s.name.as_str(), SheetEdit::AddSlice(s.clone())),
        SliceOp::Remove { name } => ("remove", name.as_str(), SheetEdit::RemoveSlice { name: name.clone() }),
    };

    match apply_edit(png, &edit) {
        Ok((sc, changed)) => {
            let out = SheetSliceOutput {
                ok: true,
                command: "sheet slice",
                action,
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                slice: name,
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (slice {action} '{name}')", if changed { "updated" } else { "unchanged" }, out.sidecar),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet slice", &err);
            1
        }
    }
}

fn run_event(png: &Path, op: &EventOp, mode: OutputMode) -> i32 {
    let res = (|| -> Result<(PathBuf, bool, &'static str, usize, Option<&str>), String> {
        let (action, frame, ev_str, edit) = match op {
            EventOp::Set { frame, event } => {
                if event.trim().is_empty() {
                    return Err("a frame event must be non-empty text; use `clear` to remove frame events".into());
                }
                ("set", *frame, Some(event.as_str()), SheetEdit::SetFrameEvent { frame: *frame, event: Some(event.clone()) })
            }
            EventOp::Add { frame, event } => ("add", *frame, Some(event.as_str()), SheetEdit::AddFrameEvent { frame: *frame, event: event.clone() }),
            EventOp::Clear { frame } => ("clear", *frame, None, SheetEdit::SetFrameEvent { frame: *frame, event: None }),
        };
        let (sc, changed) = apply_edit(png, &edit)?;
        Ok((sc, changed, action, frame, ev_str))
    })();

    match res {
        Ok((sc, changed, action, frame, event)) => {
            let out = SheetEventOutput {
                ok: true,
                command: "sheet event",
                action,
                png: png.display().to_string(),
                sidecar: sc.display().to_string(),
                frame,
                event,
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (event {action} frame {frame})", if changed { "updated" } else { "unchanged" }, out.sidecar),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet event", &err);
            1
        }
    }
}

fn run_pack(opts: &SheetPackOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<SheetPackOutput, String> {
        let mut pack_opts = PackOpts::strip().margin(opts.margin).spacing(opts.spacing);
        if let Some(cols) = opts.columns {
            pack_opts = pack_opts.columns(cols);
        }
        let packed = pack_png_strip(&opts.inputs, pack_opts)?;

        let sidecar_builder = if opts.sidecar {
            let out_name = opts
                .out
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| format!("{}: output path has no file name", opts.out.display()))?;
            let builder = SidecarBuilder::from_packed(out_name, &packed)?;
            // Enforce ADR-0010 ownership and validate sidecar in memory BEFORE writing the PNG.
            let _ = builder.build()?;
            builder.check_writable(&sidecar_path(&opts.out))?;
            Some(builder)
        } else {
            None
        };

        packed.write_png(&opts.out)?;
        let sidecar = match sidecar_builder {
            Some(builder) => Some(builder.write_for_png(&opts.out)?.display().to_string()),
            None => None,
        };

        Ok(SheetPackOutput {
            ok: true,
            command: "sheet pack",
            out: opts.out.display().to_string(),
            sidecar,
            image_size: [packed.width, packed.height],
            frame_size: [packed.frame_size.0, packed.frame_size.1],
            frame_count: packed.frames.len(),
            columns: packed.columns,
            rows: packed.rows,
            margin: opts.margin,
            spacing: opts.spacing,
        })
    })();

    match res {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => {
                    let sc = out.sidecar.as_deref().map(|s| format!(" + {s}")).unwrap_or_default();
                    println!(
                        "packed {} frames into {}{} ({}x{}, {}x{} cells, {}x{} grid)",
                        out.frame_count, out.out, sc, out.image_size[0], out.image_size[1], out.frame_size[0], out.frame_size[1], out.columns, out.rows
                    );
                }
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet pack", &err);
            1
        }
    }
}

fn run_quantize(src: &Path, palette: &Path, out_path: &Path, mode: OutputMode) -> i32 {
    let res = (|| -> Result<SheetQuantizeOutput, String> {
        let colors = load_palette_colors(palette)?;
        let (w, h) = quantize_png(src, out_path, &colors)?;
        Ok(SheetQuantizeOutput {
            ok: true,
            command: "sheet quantize",
            src: src.display().to_string(),
            palette: palette.display().to_string(),
            out: out_path.display().to_string(),
            image_size: [w, h],
            palette_colors: colors.len(),
        })
    })();

    match res {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!(
                    "quantized {} -> {} ({}x{}, {} palette colors)",
                    out.src, out.out, out.image_size[0], out.image_size[1], out.palette_colors
                ),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "sheet quantize", &err);
            1
        }
    }
}
