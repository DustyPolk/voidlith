//! Pure-CPU `.vlsave` (**World Save**) and `.vlbug` (**Bug Report**) container reader,
//! header inspection, framed-section decoding, and structured summaries
//! (SPEC.md 15.2, 18.6, ADR-0004, ADR-0013).
//!
//! Layout:
//! - Uncompressed fixed header starting at byte 0 (little-endian):
//!   - `[0..4]` magic: `b"VLSV"` (`SaveKind::WorldSave`) or `b"VLBG"` (`SaveKind::BugReport`)
//!   - `[4..8]` `format_version: u32`
//!   - `[8..12]` `flags: u32` (`FLAG_HAS_GPU`, `FLAG_HAS_GAME_STATE`, `FLAG_BUG_REPORT`)
//!   - `[12..20]` `tick: u64`
//!   - `[20..28]` `played: u64`
//!   - `[28..32]` `payload_crc32: u32` (`flate2::Crc` over the compressed payload bytes)
//!   - `[32..34]` `game_version_len: u16` (at most 256 bytes)
//!   - `[34..34 + game_version_len]` UTF-8 `game_version` bytes
//! - Compressed payload (`flate2` zlib stream immediately after the header):
//!   - Sequence of framed sections `(tag: [u8; 4], len: u64 LE, bytes)`.

use crate::input::InputLog;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;

/// Current World Save container/schema version: the version of every save the engine makes.
/// Version 7 added each player's pad, the seats and the screen mouse to a recorded input
/// frame (`InputFrameSave`), and `TimeSave::hitstop_off`. A save without them is the same in
/// versions 6 and 7 but for this number.
pub const SAVE_FORMAT_VERSION: u32 = 7;

/// The oldest World Save version that still loads. Version 5 holds no Moving Solids; it is
/// read as a world whose store was never used.
pub const OLDEST_SAVE_FORMAT_VERSION: u32 = 5;

/// Can this version of the engine read a save of `version`?
pub fn is_readable_version(version: u32) -> bool {
    (OLDEST_SAVE_FORMAT_VERSION..=SAVE_FORMAT_VERSION).contains(&version)
}

/// Reads the `INPT` section of a bug report: the input from its checkpoint to its trigger.
/// The error says why a log cannot be played, such as one recorded by an older engine.
pub fn read_bug_input(inpt: &[u8]) -> Result<InputLog, String> {
    InputLog::from_bytes(inpt).map_err(|e| format!("bug report input log cannot be played: {e}"))
}

/// Magic bytes for a persistent `.vlsave` world save file.
pub const MAGIC_SAVE: [u8; 4] = *b"VLSV";
/// Magic bytes for a self-contained `.vlbug` bug report file.
pub const MAGIC_BUG: [u8; 4] = *b"VLBG";

/// `SaveHeader::flags` bit 0: container includes visuals-only GPU state (`GpuSave`).
pub const FLAG_HAS_GPU: u32 = 1 << 0;
/// `SaveHeader::flags` bit 1: container includes opaque game state (`GAME` section).
pub const FLAG_HAS_GAME_STATE: u32 = 1 << 1;
/// `SaveHeader::flags` bit 2: container is a bug report (`SaveKind::BugReport`).
pub const FLAG_BUG_REPORT: u32 = 1 << 2;

/// Fixed uncompressed header byte length before the UTF-8 `game_version` bytes.
pub const FIXED_HEADER_LEN: usize = 34;
/// Maximum byte length of `SaveHeader::game_version`.
pub const MAX_GAME_VERSION_LEN: usize = 256;
/// Maximum allowed byte length of any single framed section.
pub const MAX_SECTION_LEN: u64 = 256 * 1024 * 1024;
/// Maximum allowed decompressed byte length of a container payload.
pub const MAX_DECOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;

pub const TAG_META: [u8; 4] = *b"META";
pub const TAG_GAME: [u8; 4] = *b"GAME";
pub const TAG_TERR: [u8; 4] = *b"TERR";
pub const TAG_TBAK: [u8; 4] = *b"TBAK";
pub const TAG_SOLD: [u8; 4] = *b"SOLD";
pub const TAG_TMAT: [u8; 4] = *b"TMAT";
pub const TAG_TFLD: [u8; 4] = *b"TFLD";
pub const TAG_TTHR: [u8; 4] = *b"TTHR";
pub const TAG_TILE: [u8; 4] = *b"TILE";
pub const TAG_PART: [u8; 4] = *b"PART";
pub const TAG_PANT: [u8; 4] = *b"PANT";
pub const TAG_FLUD: [u8; 4] = *b"FLUD";
pub const TAG_INPT: [u8; 4] = *b"INPT";
pub const TAG_DIAG: [u8; 4] = *b"DIAG";

/// Discriminator for files stored in the hybrid compressed container format.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveKind {
    /// Persistent world save (`.vlsave`, magic `VLSV`).
    WorldSave,
    /// Self-contained bug report (`.vlbug`, magic `VLBG`).
    BugReport,
}

impl SaveKind {
    /// Four-byte file magic for this container kind.
    pub fn magic(self) -> [u8; 4] {
        match self {
            SaveKind::WorldSave => MAGIC_SAVE,
            SaveKind::BugReport => MAGIC_BUG,
        }
    }

    /// Parses a four-byte container magic into a [`SaveKind`].
    pub fn from_magic(magic: [u8; 4]) -> Option<Self> {
        match magic {
            MAGIC_SAVE => Some(SaveKind::WorldSave),
            MAGIC_BUG => Some(SaveKind::BugReport),
            _ => None,
        }
    }

    /// Human-readable label for this container kind.
    pub fn label(self) -> &'static str {
        match self {
            SaveKind::WorldSave => "world save (.vlsave)",
            SaveKind::BugReport => "bug report (.vlbug)",
        }
    }
}

/// Uncompressed header stored at byte 0 of every `.vlsave` and `.vlbug` file.
///
/// Returned by [`peek_header`] and [`peek_header_bytes`] without reading or decompressing
/// the payload, so title screens and tools can inspect save metadata cheaply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveHeader {
    pub kind: SaveKind,
    pub format_version: u32,
    pub flags: u32,
    pub tick: u64,
    pub played: u64,
    pub game_version: String,
    /// CRC32 (`flate2::Crc`) computed over the compressed payload bytes immediately following
    /// the uncompressed header. Checked strictly before decompression on read.
    pub payload_crc32: u32,
}

impl SaveHeader {
    /// Whether `FLAG_HAS_GPU` is set.
    pub fn has_gpu(&self) -> bool {
        (self.flags & FLAG_HAS_GPU) != 0
    }

    /// Whether `FLAG_HAS_GAME_STATE` is set.
    pub fn has_game_state(&self) -> bool {
        (self.flags & FLAG_HAS_GAME_STATE) != 0
    }

    /// Whether `FLAG_BUG_REPORT` is set.
    pub fn is_bug_report(&self) -> bool {
        (self.flags & FLAG_BUG_REPORT) != 0
    }
}

/// Diagnostic metadata embedded inside the `DIAG` section of a `.vlbug` bug report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BugDiagnostics {
    pub engine_version: String,
    pub game_version: String,
    pub os: String,
    pub arch: String,
    pub adapter_name: String,
    pub checkpoint_tick: u64,
    pub checkpoint_played: u64,
    pub trigger_tick: u64,
    pub trigger_played: u64,
    pub asset_errors: Vec<String>,
    pub script_errors: Vec<String>,
    pub tuning_errors: Vec<String>,
    pub shader_errors: Vec<String>,
    /// The panic that ended the game, with where it happened, for a report written because of
    /// one. From a rolling checkpoint (`Config::bugs`) its input runs through the tick that
    /// panicked, so replaying the report panics again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panic: Option<String>,
    /// Why the input log the game was recording lacked input it was given when the report was
    /// written (`InputLog::error`): it was full, or its typed text was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_error: Option<String>,
}

/// Name and uncompressed byte size of one framed section inside a `.vlsave` or `.vlbug` payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionSummary {
    pub tag: String,
    pub bytes: usize,
}

/// High-level summary decoded purely on the CPU from the `META` JSON section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaSummary {
    pub tick: u64,
    pub played: u64,
    pub tick_rate: u32,
    pub world_ticks: u64,
    pub rng_state: u64,
    pub level_path: Option<String>,
    pub level_entry: Option<String>,
    pub actor_count: usize,
    pub light_count: usize,
    pub solid_count: usize,
    pub tilemap_count: usize,
    pub has_terrain: bool,
    pub terrain_size: Option<(u32, u32)>,
    pub has_scripts: bool,
    pub has_gpu: bool,
    pub has_game_state: bool,
}

/// High-level summary of the `INPT` trailing input log embedded in a `.vlbug` container.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputLogSummary {
    pub start_tick: u64,
    pub end_tick: u64,
    pub frames: usize,
    pub seed: Option<u64>,
}

/// Complete pure-CPU inspection result for a `.vlsave` (**World Save**) or `.vlbug` (**Bug Report**).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveInspection {
    pub header: SaveHeader,
    pub file_bytes: usize,
    pub compressed_bytes: usize,
    pub decompressed_bytes: usize,
    pub sections: Vec<SectionSummary>,
    pub meta: MetaSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<InputLogSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<BugDiagnostics>,
}

/// Validated, decompressed raw container sections returned by [`decode_raw_container`].
#[derive(Clone, Debug)]
pub struct RawContainer {
    pub header: SaveHeader,
    pub compressed_bytes: usize,
    pub decompressed: Vec<u8>,
    ranges: Vec<([u8; 4], Range<usize>)>,
}

impl RawContainer {
    /// Iterates over every framed `(tag, body_bytes)` section in container order.
    pub fn sections(&self) -> impl Iterator<Item = ([u8; 4], &[u8])> {
        self.ranges.iter().map(|(tag, r)| (*tag, &self.decompressed[r.clone()]))
    }
}

/// Whether `tag` is one of the engine's reserved core World Save section tags.
pub fn is_core_tag(tag: [u8; 4]) -> bool {
    matches!(tag, TAG_META | TAG_GAME | TAG_TERR | TAG_TBAK | TAG_SOLD | TAG_TMAT | TAG_TFLD | TAG_TTHR | TAG_TILE | TAG_PART | TAG_PANT | TAG_FLUD)
}

/// Formats a four-byte section tag for display in error messages and summaries.
pub fn tag_display(tag: [u8; 4]) -> String {
    match std::str::from_utf8(&tag) {
        Ok(s) if s.bytes().all(|b| b.is_ascii_graphic()) => s.to_string(),
        _ => format!("{tag:?}"),
    }
}

/// Writes a framed section header (`tag: [u8; 4]`, `len: u64 LE`) to `out`.
pub fn write_section_header(out: &mut impl Write, tag: [u8; 4], len: u64) -> Result<(), String> {
    out.write_all(&tag).map_err(|e| format!("failed to write section tag: {e}"))?;
    out.write_all(&len.to_le_bytes()).map_err(|e| format!("failed to write section length: {e}"))
}

/// Writes a complete framed section `(tag, len, data)` to `out`.
pub fn write_section(out: &mut impl Write, tag: [u8; 4], data: &[u8]) -> Result<(), String> {
    write_section_header(out, tag, data.len() as u64)?;
    out.write_all(data).map_err(|e| format!("failed to write section '{}': {e}", tag_display(tag)))
}

/// Wraps an already-compressed zlib payload with the uncompressed container header and CRC32.
pub fn finish_container(kind: SaveKind, format_version: u32, flags: u32, tick: u64, played: u64, game_version: &str, compressed: &[u8]) -> Result<Vec<u8>, String> {
    if game_version.len() > MAX_GAME_VERSION_LEN {
        return Err(format!("game_version length {} exceeds maximum {MAX_GAME_VERSION_LEN}", game_version.len()));
    }
    let mut crc = Crc::new();
    crc.update(compressed);
    let payload_crc32 = crc.sum();

    let header_len = FIXED_HEADER_LEN + game_version.len();
    let mut out = Vec::with_capacity(header_len + compressed.len());
    out.extend_from_slice(&kind.magic());
    out.extend_from_slice(&format_version.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&tick.to_le_bytes());
    out.extend_from_slice(&played.to_le_bytes());
    out.extend_from_slice(&payload_crc32.to_le_bytes());
    out.extend_from_slice(&(game_version.len() as u16).to_le_bytes());
    out.extend_from_slice(game_version.as_bytes());
    out.extend_from_slice(compressed);
    Ok(out)
}

/// Encodes arbitrary framed sections into a complete `.vlsave` or `.vlbug` container.
pub fn encode_raw_container(
    kind: SaveKind,
    format_version: u32,
    flags: u32,
    tick: u64,
    played: u64,
    game_version: &str,
    sections: &[([u8; 4], &[u8])],
) -> Result<Vec<u8>, String> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    for &(tag, data) in sections {
        write_section(&mut enc, tag, data)?;
    }
    let compressed = enc.finish().map_err(|e| format!("failed to finish zlib compression: {e}"))?;
    finish_container(kind, format_version, flags, tick, played, game_version, &compressed)
}

struct ParsedFixedHeader {
    kind: SaveKind,
    format_version: u32,
    flags: u32,
    tick: u64,
    played: u64,
    payload_crc32: u32,
    game_version_len: usize,
}

fn parse_header_fixed(bytes: &[u8]) -> Result<ParsedFixedHeader, String> {
    if bytes.len() < 4 {
        return Err(format!("truncated save header: expected at least {FIXED_HEADER_LEN} bytes, got {}", bytes.len()));
    }
    let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
    let kind = SaveKind::from_magic(magic).ok_or_else(|| format!("invalid save magic {magic:?} (expected VLSV or VLBG)"))?;
    if bytes.len() < FIXED_HEADER_LEN {
        return Err(format!("truncated save header: expected at least {FIXED_HEADER_LEN} bytes, got {}", bytes.len()));
    }
    let format_version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let flags = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let tick = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
    let played = u64::from_le_bytes(bytes[20..28].try_into().unwrap());
    let payload_crc32 = u32::from_le_bytes(bytes[28..32].try_into().unwrap());
    let game_version_len = u16::from_le_bytes(bytes[32..34].try_into().unwrap()) as usize;
    if game_version_len > MAX_GAME_VERSION_LEN {
        return Err(format!("save header game_version length {game_version_len} exceeds limit {MAX_GAME_VERSION_LEN}"));
    }
    Ok(ParsedFixedHeader {
        kind,
        format_version,
        flags,
        tick,
        played,
        payload_crc32,
        game_version_len,
    })
}

/// Parses the uncompressed header at byte 0 of `bytes`, returning the header and its byte length.
pub fn parse_header(bytes: &[u8]) -> Result<(SaveHeader, usize), String> {
    let parsed = parse_header_fixed(bytes)?;
    let header_len = FIXED_HEADER_LEN + parsed.game_version_len;
    if bytes.len() < header_len {
        return Err(format!("truncated save header: expected {header_len} bytes, got {}", bytes.len()));
    }
    let game_version = std::str::from_utf8(&bytes[FIXED_HEADER_LEN..header_len])
        .map_err(|e| format!("invalid UTF-8 in header game_version: {e}"))?
        .to_string();
    Ok((
        SaveHeader {
            kind: parsed.kind,
            format_version: parsed.format_version,
            flags: parsed.flags,
            tick: parsed.tick,
            played: parsed.played,
            game_version,
            payload_crc32: parsed.payload_crc32,
        },
        header_len,
    ))
}

/// Reads ONLY the uncompressed header of a `.vlsave` or `.vlbug` file from disk without
/// reading or decompressing the payload.
pub fn peek_header(path: impl AsRef<Path>) -> Result<SaveHeader, String> {
    let path = path.as_ref();
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut fixed = [0u8; FIXED_HEADER_LEN];
    let mut read = 0usize;
    while read < FIXED_HEADER_LEN {
        let n = file.read(&mut fixed[read..]).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        read += n;
    }
    let parsed = parse_header_fixed(&fixed[..read]).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut ver_buf = [0u8; MAX_GAME_VERSION_LEN];
    let ver_slice = &mut ver_buf[..parsed.game_version_len];
    file.read_exact(ver_slice)
        .map_err(|_| format!("{}: truncated save header: expected {} game_version bytes", path.display(), parsed.game_version_len))?;
    let game_version = std::str::from_utf8(ver_slice)
        .map_err(|e| format!("{}: invalid UTF-8 in header game_version: {e}", path.display()))?
        .to_string();
    Ok(SaveHeader {
        kind: parsed.kind,
        format_version: parsed.format_version,
        flags: parsed.flags,
        tick: parsed.tick,
        played: parsed.played,
        game_version,
        payload_crc32: parsed.payload_crc32,
    })
}

/// Parses ONLY the uncompressed header from an in-memory `.vlsave` or `.vlbug` byte slice
/// without reading or decompressing the payload.
pub fn peek_header_bytes(bytes: &[u8]) -> Result<SaveHeader, String> {
    parse_header(bytes).map(|(header, _)| header)
}

/// Strictly validates the container header, version, CRC32, zlib stream, and section framing,
/// returning the decompressed raw sections without requiring GPU or full engine DTOs.
pub fn decode_raw_container(bytes: &[u8], expected_kind: Option<SaveKind>) -> Result<RawContainer, String> {
    let (header, header_len) = parse_header(bytes)?;
    if let Some(expected) = expected_kind
        && header.kind != expected
    {
        return Err(format!("wrong save container kind: expected {}, found {}", expected.label(), header.kind.label()));
    }
    if !is_readable_version(header.format_version) {
        return Err(format!(
            "unsupported save format version {} (expected {} to {})",
            header.format_version, OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION
        ));
    }
    if (header.kind == SaveKind::BugReport) != header.is_bug_report() {
        return Err("save header FLAG_BUG_REPORT disagrees with file magic".into());
    }

    let compressed = &bytes[header_len..];
    if compressed.is_empty() {
        return Err("truncated save file: missing compressed payload".into());
    }
    let mut crc = Crc::new();
    crc.update(compressed);
    let actual_crc = crc.sum();
    if actual_crc != header.payload_crc32 {
        return Err(format!("save payload CRC32 mismatch (header {:#010x}, actual {:#010x})", header.payload_crc32, actual_crc));
    }

    let mut decoder = ZlibDecoder::new(compressed);
    let mut decompressed = Vec::new();
    {
        let mut limited = (&mut decoder).take(MAX_DECOMPRESSED_BYTES + 1);
        limited.read_to_end(&mut decompressed).map_err(|e| format!("failed to decompress save payload: {e}"))?;
    }
    if decompressed.len() as u64 > MAX_DECOMPRESSED_BYTES {
        return Err(format!("decompressed save payload exceeds limit of {MAX_DECOMPRESSED_BYTES} bytes"));
    }
    if decoder.total_in() as usize != compressed.len() {
        return Err("corrupt save payload: trailing bytes after zlib stream".into());
    }

    let mut ranges = Vec::new();
    let mut offset = 0usize;
    while offset < decompressed.len() {
        let remaining = decompressed.len() - offset;
        if remaining < 12 {
            return Err(format!("truncated section header at payload offset {offset} ({remaining} bytes left)"));
        }
        let tag: [u8; 4] = decompressed[offset..offset + 4].try_into().unwrap();
        let len = u64::from_le_bytes(decompressed[offset + 4..offset + 12].try_into().unwrap());
        offset += 12;

        if len > MAX_SECTION_LEN {
            return Err(format!("section '{}' length {len} exceeds maximum allowed {MAX_SECTION_LEN} bytes", tag_display(tag)));
        }
        let remaining_body = (decompressed.len() - offset) as u64;
        if len > remaining_body {
            return Err(format!("section '{}' claims {len} bytes, but only {remaining_body} bytes remain", tag_display(tag)));
        }
        let end = offset + len as usize;
        ranges.push((tag, offset..end));
        offset = end;
    }

    Ok(RawContainer {
        header,
        compressed_bytes: compressed.len(),
        decompressed,
        ranges,
    })
}

fn parse_meta_summary(meta_bytes: &[u8]) -> Result<MetaSummary, String> {
    let root: Value = serde_json::from_slice(meta_bytes).map_err(|e| format!("failed to deserialize save META JSON: {e}"))?;
    let obj = root.as_object().ok_or("corrupt save META JSON: top-level value is not an object")?;

    let time = obj.get("time").and_then(Value::as_object).ok_or("corrupt save META JSON: missing 'time' object")?;
    let tick = time.get("tick").and_then(Value::as_u64).ok_or("corrupt save META JSON: missing 'time.tick'")?;
    let played = time.get("played").and_then(Value::as_u64).ok_or("corrupt save META JSON: missing 'time.played'")?;
    let tick_rate = time.get("tick_rate").and_then(Value::as_u64).unwrap_or(60) as u32;
    let world_ticks = time.get("world").and_then(Value::as_u64).unwrap_or(tick);
    let rng_state = obj.get("rng_state").and_then(Value::as_u64).ok_or("corrupt save META JSON: missing 'rng_state'")?;
    let has_game_state = obj.get("has_game_state").and_then(Value::as_bool).ok_or("corrupt save META JSON: missing 'has_game_state'")?;
    let has_gpu = obj.get("gpu").is_some_and(|v| !v.is_null());

    let (level_path, level_entry) = match obj.get("level").and_then(Value::as_object) {
        Some(lvl) => (
            lvl.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            lvl.get("entry").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
        ),
        None => (None, None),
    };

    // `ActorsSave::slots` serializes as `Vec<(u32, Option<ActorSave>)>`.
    let actor_count = obj
        .get("actors")
        .and_then(|a| a.get("slots"))
        .and_then(Value::as_array)
        .map(|slots| slots.iter().filter(|slot| slot.as_array().and_then(|pair| pair.get(1)).is_some_and(|v| !v.is_null())).count())
        .unwrap_or(0);

    // `LightsSave::slots` serializes as `Vec<{ generation, light: Option<LightSave> }>`.
    let light_count = obj
        .get("lights")
        .and_then(|l| l.get("slots"))
        .and_then(Value::as_array)
        .map(|slots| slots.iter().filter(|slot| slot.get("light").is_some_and(|v| !v.is_null())).count())
        .unwrap_or(0);

    // `SolidsMetaPayload::slots` serializes as `Vec<{ generation, solid: Option<SolidSave> }>`.
    let solid_count = obj
        .get("solids")
        .and_then(|s| s.get("slots"))
        .and_then(Value::as_array)
        .map(|slots| slots.iter().filter(|slot| slot.get("solid").is_some_and(|v| !v.is_null())).count())
        .unwrap_or(0);

    let tilemap_count = obj.get("tilemaps").and_then(Value::as_array).map(Vec::len).unwrap_or(0);

    let (has_terrain, terrain_size) = match obj.get("terrain").and_then(Value::as_object) {
        Some(terr) => {
            let size = terr.get("meta").and_then(|m| m.get("size")).and_then(Value::as_array).and_then(|arr| {
                if arr.len() == 2 {
                    Some((arr[0].as_u64()? as u32, arr[1].as_u64()? as u32))
                } else {
                    None
                }
            });
            (true, size)
        }
        None => (false, None),
    };

    let has_scripts = obj.get("scripts").is_some_and(|v| !v.is_null());

    Ok(MetaSummary {
        tick,
        played,
        tick_rate,
        world_ticks,
        rng_state,
        level_path,
        level_entry,
        actor_count,
        light_count,
        solid_count,
        tilemap_count,
        has_terrain,
        terrain_size,
        has_scripts,
        has_gpu,
        has_game_state,
    })
}

/// Validates and inspects a `.vlsave` (**World Save**) or `.vlbug` (**Bug Report**) byte slice
/// purely on the CPU, returning its header, section list, `META` summary, and (for `.vlbug`)
/// parsed `INPT` summary and `DIAG` diagnostics JSON.
pub fn inspect_save_bytes(bytes: &[u8]) -> Result<SaveInspection, String> {
    let raw = decode_raw_container(bytes, None)?;
    let mut seen_core: Vec<[u8; 4]> = Vec::new();
    let mut meta_sec: Option<&[u8]> = None;
    let mut has_game_sec = false;
    let mut inpt_sec: Option<&[u8]> = None;
    let mut diag_sec: Option<&[u8]> = None;
    let mut sections = Vec::new();

    for (tag, body) in raw.sections() {
        if is_core_tag(tag) {
            if seen_core.contains(&tag) {
                return Err(format!("duplicate '{}' section in save payload", tag_display(tag)));
            }
            seen_core.push(tag);
        }
        match tag {
            TAG_META => meta_sec = Some(body),
            TAG_GAME => has_game_sec = true,
            TAG_INPT if raw.header.kind == SaveKind::BugReport => {
                if inpt_sec.is_some() {
                    return Err("duplicate 'INPT' section in bug report".into());
                }
                inpt_sec = Some(body);
            }
            TAG_DIAG if raw.header.kind == SaveKind::BugReport => {
                if diag_sec.is_some() {
                    return Err("duplicate 'DIAG' section in bug report".into());
                }
                diag_sec = Some(body);
            }
            _ => {}
        }
        sections.push(SectionSummary { tag: tag_display(tag), bytes: body.len() });
    }

    let meta_bytes = meta_sec.ok_or("save payload is missing required 'META' section")?;
    let meta = parse_meta_summary(meta_bytes)?;

    if meta.tick != raw.header.tick || meta.played != raw.header.played {
        return Err(format!(
            "save header clocks (tick {}, played {}) do not match META payload (tick {}, played {})",
            raw.header.tick, raw.header.played, meta.tick, meta.played
        ));
    }
    if raw.header.has_game_state() != meta.has_game_state {
        return Err("save header FLAG_HAS_GAME_STATE disagrees with META payload".into());
    }
    if raw.header.has_gpu() != meta.has_gpu {
        return Err("save header FLAG_HAS_GPU disagrees with META payload".into());
    }
    match (meta.has_game_state, has_game_sec) {
        (true, false) => return Err("save payload is missing 'GAME' section declared by META".into()),
        (false, true) => return Err("unexpected 'GAME' section not declared by META".into()),
        _ => {}
    }

    let (input, diagnostics) = if raw.header.kind == SaveKind::BugReport {
        let inpt_bytes = inpt_sec.ok_or("bug report is missing required 'INPT' section")?;
        let diag_bytes = diag_sec.ok_or("bug report is missing required 'DIAG' section")?;
        let log = read_bug_input(inpt_bytes)?;
        let diag: BugDiagnostics = serde_json::from_slice(diag_bytes).map_err(|e| format!("corrupt 'DIAG' section in bug report: {e}"))?;

        if diag.checkpoint_tick != raw.header.tick || diag.checkpoint_played != raw.header.played {
            return Err(format!(
                "bug report DIAG checkpoint clocks (tick {}, played {}) do not match embedded checkpoint (tick {}, played {})",
                diag.checkpoint_tick, diag.checkpoint_played, raw.header.tick, raw.header.played
            ));
        }
        if diag.trigger_played < raw.header.played {
            return Err(format!("bug report trigger_played {} precedes checkpoint_played {}", diag.trigger_played, raw.header.played));
        }
        if log.is_empty() {
            if diag.trigger_played != raw.header.played {
                return Err(format!(
                    "bug report has empty 'INPT' section, but trigger_played {} != checkpoint_played {}",
                    diag.trigger_played, raw.header.played
                ));
            }
        } else if log.start_tick() != raw.header.played || log.end_tick() != diag.trigger_played {
            return Err(format!(
                "bug report 'INPT' range [{}..{}) does not match checkpoint_played {}..trigger_played {}",
                log.start_tick(),
                log.end_tick(),
                raw.header.played,
                diag.trigger_played
            ));
        }

        let summary = InputLogSummary {
            start_tick: log.start_tick(),
            end_tick: log.end_tick(),
            frames: log.len(),
            seed: log.seed(),
        };
        (Some(summary), Some(diag))
    } else {
        (None, None)
    };

    Ok(SaveInspection {
        header: raw.header,
        file_bytes: bytes.len(),
        compressed_bytes: raw.compressed_bytes,
        decompressed_bytes: raw.decompressed.len(),
        sections,
        meta,
        input,
        diagnostics,
    })
}

/// Reads, validates, and inspects a `.vlsave` or `.vlbug` file from disk purely on the CPU.
pub fn inspect_save_file(path: impl AsRef<Path>) -> Result<SaveInspection, String> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    inspect_save_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}
