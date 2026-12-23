//! Hybrid compressed `.vlsave` / `.vlbug` disk container and fast header inspection
//! (SPEC.md section 15.2, ADR-0004).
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
//!   - Sequence of framed sections `(tag: [u8; 4], len: u64 LE, bytes)`:
//!     - `META`: JSON-serialized structured CPU/GPU/terrain/tilemap metadata
//!     - `GAME`: optional raw opaque `Game::save_state` bytes
//!     - `TERR`, `TBAK`, `TMAT`, `TFLD`, `TTHR`: raw terrain pixels, optional back-wall pixels,
//!       material IDs, sparse field chunks, and thrown pixels
//!     - `TILE`: raw little-endian `u32` tilemap chunk cells
//!     - `PART`, `PANT`, `FLUD`: optional raw visuals-only GPU particle, paint chunk, and fluid blobs
//!     - Extra caller-supplied sections (e.g. `INPT`, `DIAG` for `.vlbug` bug reports)

#[cfg(feature = "sim-actors")]
use crate::save::cpu::ActorsSave;
#[cfg(feature = "sim-weather")]
use crate::save::cpu::WeatherSave;
#[cfg(feature = "sim-world")]
use crate::save::cpu::{FieldChunkSave, FlyingSave, TerrainMeta, TerrainSave, TileChunkSave, TileLayerSave, TilemapSave, WaveFieldSave};
use crate::save::cpu::{CpuSave, FxSave, InputHistorySave, LightsSave, ScriptsSave, SettingsSave, TimeSave};
#[cfg(feature = "sim-world")]
use crate::save::solids::PIXEL_BYTES;
#[cfg(feature = "sim-world")]
use crate::save::{CrushSave, SolidSlotSave, SolidsSave};
use crate::save::{FluidSave, GpuSave, PaintChunkSave, PaintSave, ParticlesSave, WorldSave};
use crate::sim::{SimSave, View};
#[cfg(feature = "sim-world")]
use voidlith_sim::world::WorldStateSave;
use flate2::Compression;
use flate2::write::ZlibEncoder;
pub use voidlith_sim::save_container::{
    FLAG_BUG_REPORT, FLAG_HAS_GAME_STATE, FLAG_HAS_GPU, MAGIC_BUG, MAGIC_SAVE, SaveHeader, SaveKind, peek_header, peek_header_bytes,
};
use voidlith_sim::save_container::{
    MAX_GAME_VERSION_LEN, TAG_FLUD, TAG_GAME, TAG_META, TAG_PANT, TAG_PART, TAG_SOLD, TAG_TBAK, TAG_TERR, TAG_TFLD, TAG_TILE, TAG_TMAT, TAG_TTHR, decode_raw_container, finish_container, is_core_tag,
    tag_display, write_section, write_section_header,
};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(feature = "sim-world")]
const FLYING_RECORD_BYTES: usize = 21;

// ================================================================================================
// Structured META JSON payloads (bulk pixel/cell/GPU arrays live in raw LE binary sections)
// ================================================================================================

#[derive(Serialize)]
struct MetaPayloadRef<'a> {
    time: &'a TimeSave,
    rng_state: u64,
    #[cfg(feature = "sim-actors")]
    actors: &'a ActorsSave,
    scripts: Option<&'a ScriptsSave>,
    fx: &'a FxSave,
    lights: &'a LightsSave,
    #[cfg(feature = "sim-weather")]
    weather: &'a WeatherSave,
    settings: &'a SettingsSave,
    input_history: Option<&'a InputHistorySave>,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<&'a crate::save::LevelSave>,
    #[serde(skip_serializing_if = "View::is_side")]
    view: View,
    #[cfg(feature = "sim-world")]
    #[serde(skip_serializing_if = "Option::is_none")]
    solids: Option<SolidsMetaPayloadRef<'a>>,
    #[cfg(feature = "sim-world")]
    #[serde(skip_serializing_if = "WaveFieldSave::is_empty")]
    waves: &'a WaveFieldSave,
    #[cfg(feature = "sim-world")]
    terrain: Option<TerrainMetaPayloadRef<'a>>,
    #[cfg(feature = "sim-world")]
    tilemaps: Vec<TilemapMetaPayload>,
    gpu: Option<GpuMetaPayload>,
    has_game_state: bool,
}

#[derive(Deserialize)]
struct MetaPayload {
    time: TimeSave,
    rng_state: u64,
    #[cfg(feature = "sim-actors")]
    actors: ActorsSave,
    scripts: Option<ScriptsSave>,
    fx: FxSave,
    lights: LightsSave,
    #[cfg(feature = "sim-weather")]
    weather: WeatherSave,
    settings: SettingsSave,
    input_history: Option<InputHistorySave>,
    /// Absent in a save of format 5: a game that never entered a level.
    #[serde(default)]
    level: Option<crate::save::LevelSave>,
    /// Absent in a save of a side-view game, and so in every save from before there was a view.
    #[serde(default)]
    view: View,
    #[cfg(feature = "sim-world")]
    #[serde(default)]
    solids: Option<SolidsMetaPayload>,
    #[cfg(feature = "sim-world")]
    #[serde(default)]
    waves: WaveFieldSave,
    #[cfg(feature = "sim-world")]
    terrain: Option<TerrainMetaPayload>,
    #[cfg(feature = "sim-world")]
    tilemaps: Vec<TilemapMetaPayload>,
    gpu: Option<GpuMetaPayload>,
    has_game_state: bool,
}

/// The Moving Solids in META: everything but the two pools, which go in `SOLD`.
#[cfg(feature = "sim-world")]
#[derive(Serialize)]
struct SolidsMetaPayloadRef<'a> {
    slots: &'a [SolidSlotSave],
    free: &'a [u16],
    crushes: &'a [CrushSave],
    mask_words: u64,
    pixel_count: u64,
}

#[cfg(feature = "sim-world")]
#[derive(Deserialize)]
struct SolidsMetaPayload {
    slots: Vec<SolidSlotSave>,
    free: Vec<u16>,
    crushes: Vec<CrushSave>,
    mask_words: u64,
    pixel_count: u64,
}

#[cfg(feature = "sim-world")]
#[derive(Serialize)]
struct TerrainMetaPayloadRef<'a> {
    meta: &'a TerrainMeta,
    has_back_pixels: bool,
}

#[cfg(feature = "sim-world")]
#[derive(Deserialize)]
struct TerrainMetaPayload {
    meta: TerrainMeta,
    has_back_pixels: bool,
}

#[cfg(feature = "sim-world")]
#[derive(Serialize, Deserialize)]
struct TileChunkMetaPayload {
    chunk_index: u32,
    cell_count: u32,
}

#[cfg(feature = "sim-world")]
#[derive(Serialize, Deserialize)]
struct TileLayerMetaPayload {
    name: String,
    visible: bool,
    opacity: f32,
    parallax: [f32; 2],
    offset: [f32; 2],
    chunks: Vec<TileChunkMetaPayload>,
}

#[cfg(feature = "sim-world")]
#[derive(Serialize, Deserialize)]
struct TilemapMetaPayload {
    index: usize,
    origin: [f32; 2],
    size: (u32, u32),
    tile_size: (u32, u32),
    start: (i32, i32),
    layers: Vec<TileLayerMetaPayload>,
    /// `TilemapSave::tiles`; absent from saves made before it.
    #[serde(default)]
    tiles: Vec<u16>,
}

#[derive(Serialize, Deserialize)]
struct ParticlesMetaPayload {
    capacity: u32,
    max_streaks: u32,
    cursor: u32,
    streak_cursor: u32,
    live_chunks_len: u32,
    raw_bytes_len: u64,
}

#[derive(Serialize, Deserialize)]
struct PaintChunkMetaPayload {
    layer: u8,
    cx: i32,
    cy: i32,
    used: u64,
    rgba_len: u32,
}

#[derive(Serialize, Deserialize)]
struct PaintMetaPayload {
    chunks: Vec<PaintChunkMetaPayload>,
}

#[derive(Serialize, Deserialize)]
struct FluidMetaPayload {
    size: (u32, u32),
    scale: u32,
    origin: Option<[f32; 2]>,
    vel_format: u32,
    dye_format: u32,
    pressure_format: u32,
    vel_len: u64,
    dye_len: u64,
    pressure_len: u64,
}

#[derive(Serialize, Deserialize)]
struct GpuMetaPayload {
    particles: Option<ParticlesMetaPayload>,
    paint: Option<PaintMetaPayload>,
    fluid: Option<FluidMetaPayload>,
}

fn write_u32_le_slice(out: &mut impl Write, values: &[u32]) -> Result<(), String> {
    #[cfg(target_endian = "little")]
    {
        out.write_all(bytemuck::cast_slice(values)).map_err(|e| format!("failed to write u32 slice: {e}"))
    }
    #[cfg(not(target_endian = "little"))]
    {
        for &v in values {
            out.write_all(&v.to_le_bytes()).map_err(|e| format!("failed to write u32 value: {e}"))?;
        }
        Ok(())
    }
}

fn read_u32_le_vec(bytes: &[u8], count: usize) -> Result<Vec<u32>, String> {
    let expected = count.checked_mul(4).ok_or("u32 slice byte length overflow")?;
    if bytes.len() != expected {
        return Err(format!("expected {expected} bytes for {count} u32 values, got {}", bytes.len()));
    }
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.chunks_exact(4) {
        out.push(u32::from_le_bytes(chunk.try_into().unwrap()));
    }
    Ok(out)
}

/// Encodes a [`WorldSave`] plus optional extra framed sections into the hybrid compressed
/// `.vlsave` / `.vlbug` binary container format.
pub fn encode_container(kind: SaveKind, save: &WorldSave, extra_sections: &[([u8; 4], &[u8])]) -> Result<Vec<u8>, String> {
    if save.game_version.len() > MAX_GAME_VERSION_LEN {
        return Err(format!("game_version length {} exceeds maximum {MAX_GAME_VERSION_LEN}", save.game_version.len()));
    }
    for &(tag, _) in extra_sections {
        if is_core_tag(tag) {
            return Err(format!("extra section tag '{}' collides with reserved core section", tag_display(tag)));
        }
    }

    #[cfg(feature = "sim-world")]
    let (tilemap_metas, total_tile_cells) = {
        let mut tilemap_metas = Vec::with_capacity(save.cpu.sim.world.tilemaps.len());
        let mut total_tile_cells: u64 = 0;
        for tm in &save.cpu.sim.world.tilemaps {
            let mut layers = Vec::with_capacity(tm.layers.len());
            for layer in &tm.layers {
                let mut chunks = Vec::with_capacity(layer.chunks.len());
                for chunk in &layer.chunks {
                    let cell_count = u32::try_from(chunk.cells.len()).map_err(|_| "tile chunk cell count exceeds u32::MAX".to_string())?;
                    total_tile_cells = total_tile_cells.checked_add(cell_count as u64).ok_or("tile cell count overflow")?;
                    chunks.push(TileChunkMetaPayload { chunk_index: chunk.chunk_index, cell_count });
                }
                layers.push(TileLayerMetaPayload {
                    name: layer.name.clone(),
                    visible: layer.visible,
                    opacity: layer.opacity,
                    parallax: layer.parallax,
                    offset: layer.offset,
                    chunks,
                });
            }
            tilemap_metas.push(TilemapMetaPayload {
                index: tm.index,
                origin: tm.origin,
                size: tm.size,
                tile_size: tm.tile_size,
                start: tm.start,
                layers,
                tiles: tm.tiles.clone(),
            });
        }
        (tilemap_metas, total_tile_cells)
    };

    let gpu_meta = match &save.gpu {
        Some(gpu) => {
            let particles = match &gpu.particles {
                Some(p) => Some(ParticlesMetaPayload {
                    capacity: p.capacity,
                    max_streaks: p.max_streaks,
                    cursor: p.cursor,
                    streak_cursor: p.streak_cursor,
                    live_chunks_len: u32::try_from(p.live_chunks.len()).map_err(|_| "particles live_chunks length exceeds u32::MAX".to_string())?,
                    raw_bytes_len: p.raw_bytes.len() as u64,
                }),
                None => None,
            };
            let paint = match &gpu.paint {
                Some(p) => {
                    let mut chunks = Vec::with_capacity(p.chunks.len());
                    for c in &p.chunks {
                        let rgba_len = u32::try_from(c.rgba.len()).map_err(|_| "paint chunk RGBA length exceeds u32::MAX".to_string())?;
                        chunks.push(PaintChunkMetaPayload {
                            layer: c.layer,
                            cx: c.cx,
                            cy: c.cy,
                            used: c.used,
                            rgba_len,
                        });
                    }
                    Some(PaintMetaPayload { chunks })
                }
                None => None,
            };
            let fluid = gpu.fluid.as_ref().map(|f| FluidMetaPayload {
                size: f.size,
                scale: f.scale,
                origin: f.origin,
                vel_format: f.vel_format,
                dye_format: f.dye_format,
                pressure_format: f.pressure_format,
                vel_len: f.vel_bytes.len() as u64,
                dye_len: f.dye_bytes.len() as u64,
                pressure_len: f.pressure_bytes.len() as u64,
            });
            Some(GpuMetaPayload { particles, paint, fluid })
        }
        None => None,
    };

    #[cfg(feature = "sim-world")]
    if let Some(solids) = &save.cpu.sim.world.solids
        && solids.pixels.len() % PIXEL_BYTES != 0
    {
        return Err(format!("Moving Solid pixel bytes ({}) are not a multiple of {PIXEL_BYTES}", solids.pixels.len()));
    }
    let adjusted_settings;
    let settings_ref = if save.cpu.settings.wind == save.cpu.sim.wind {
        &save.cpu.settings
    } else {
        adjusted_settings = SettingsSave {
            wind: save.cpu.sim.wind,
            ..save.cpu.settings.clone()
        };
        &adjusted_settings
    };
    let meta_ref = MetaPayloadRef {
        time: &save.cpu.sim.time,
        rng_state: save.cpu.sim.rng_state,
        #[cfg(feature = "sim-actors")]
        actors: &save.cpu.sim.actors,
        scripts: save.cpu.scripts.as_ref(),
        fx: &save.cpu.sim.fx,
        lights: &save.cpu.sim.lights,
        #[cfg(feature = "sim-weather")]
        weather: &save.cpu.sim.weather,
        settings: settings_ref,
        input_history: save.cpu.input_history.as_ref(),
        level: save.cpu.sim.level(),
        view: save.cpu.sim.view(),
        #[cfg(feature = "sim-world")]
        solids: save.cpu.sim.world.solids.as_ref().map(|s| SolidsMetaPayloadRef {
            slots: &s.slots,
            free: &s.free,
            crushes: &s.crushes,
            mask_words: s.masks.len() as u64,
            pixel_count: (s.pixels.len() / PIXEL_BYTES) as u64,
        }),
        #[cfg(feature = "sim-world")]
        waves: &save.cpu.sim.world.waves,
        #[cfg(feature = "sim-world")]
        terrain: save.cpu.sim.world.terrain.as_ref().map(|t| TerrainMetaPayloadRef {
            meta: &t.meta,
            has_back_pixels: t.back_pixels.is_some(),
        }),
        #[cfg(feature = "sim-world")]
        tilemaps: tilemap_metas,
        gpu: gpu_meta,
        has_game_state: save.game_state.is_some(),
    };
    let meta_json = serde_json::to_vec(&meta_ref).map_err(|e| format!("failed to serialize save META JSON: {e}"))?;

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    write_section(&mut enc, TAG_META, &meta_json)?;

    if let Some(game_state) = &save.game_state {
        write_section(&mut enc, TAG_GAME, game_state)?;
    }

    #[cfg(feature = "sim-world")]
    if let Some(solids) = &save.cpu.sim.world.solids
        && !(solids.masks.is_empty() && solids.pixels.is_empty())
    {
        write_section_header(&mut enc, TAG_SOLD, (solids.masks.len() * 8 + solids.pixels.len()) as u64)?;
        for word in &solids.masks {
            enc.write_all(&word.to_le_bytes()).map_err(|e| format!("failed to write SOLD mask word: {e}"))?;
        }
        enc.write_all(&solids.pixels).map_err(|e| format!("failed to write SOLD pixels: {e}"))?;
    }

    #[cfg(feature = "sim-world")]
    if let Some(terrain) = &save.cpu.sim.world.terrain {
        write_section(&mut enc, TAG_TERR, &terrain.pixels)?;
        if let Some(back) = &terrain.back_pixels {
            write_section(&mut enc, TAG_TBAK, back)?;
        }
        write_section(&mut enc, TAG_TMAT, &terrain.materials)?;

        // TFLD: u32 count, followed by (region: u32, len: u32, bytes) per chunk.
        let mut tfld_len: u64 = 4;
        for chunk in &terrain.field_chunks {
            let chunk_len = u32::try_from(chunk.bytes.len()).map_err(|_| "terrain field chunk length exceeds u32::MAX".to_string())?;
            tfld_len = tfld_len.checked_add(8 + chunk_len as u64).ok_or("TFLD section length overflow")?;
        }
        let field_count = u32::try_from(terrain.field_chunks.len()).map_err(|_| "terrain field chunk count exceeds u32::MAX".to_string())?;
        write_section_header(&mut enc, TAG_TFLD, tfld_len)?;
        enc.write_all(&field_count.to_le_bytes()).map_err(|e| format!("failed to write TFLD count: {e}"))?;
        for chunk in &terrain.field_chunks {
            enc.write_all(&chunk.region.to_le_bytes()).map_err(|e| format!("failed to write TFLD region: {e}"))?;
            enc.write_all(&(chunk.bytes.len() as u32).to_le_bytes()).map_err(|e| format!("failed to write TFLD len: {e}"))?;
            enc.write_all(&chunk.bytes).map_err(|e| format!("failed to write TFLD bytes: {e}"))?;
        }

        // TTHR: u32 count, followed by 21-byte LE records per FlyingSave.
        let flying_count = u32::try_from(terrain.flying.len()).map_err(|_| "terrain flying pixel count exceeds u32::MAX".to_string())?;
        let tthr_len = 4u64
            .checked_add((flying_count as u64).checked_mul(FLYING_RECORD_BYTES as u64).ok_or("TTHR length overflow")?)
            .ok_or("TTHR length overflow")?;
        write_section_header(&mut enc, TAG_TTHR, tthr_len)?;
        enc.write_all(&flying_count.to_le_bytes()).map_err(|e| format!("failed to write TTHR count: {e}"))?;
        for f in &terrain.flying {
            let mut rec = [0u8; FLYING_RECORD_BYTES];
            rec[0..4].copy_from_slice(&f.pos[0].to_le_bytes());
            rec[4..8].copy_from_slice(&f.pos[1].to_le_bytes());
            rec[8..12].copy_from_slice(&f.vel[0].to_le_bytes());
            rec[12..16].copy_from_slice(&f.vel[1].to_le_bytes());
            rec[16] = f.material;
            rec[17..21].copy_from_slice(&f.rgba);
            enc.write_all(&rec).map_err(|e| format!("failed to write TTHR record: {e}"))?;
        }
    }

    #[cfg(feature = "sim-world")]
    if !save.cpu.sim.world.tilemaps.is_empty() {
        let tile_bytes_len = total_tile_cells.checked_mul(4).ok_or("TILE section length overflow")?;
        write_section_header(&mut enc, TAG_TILE, tile_bytes_len)?;
        for tm in &save.cpu.sim.world.tilemaps {
            for layer in &tm.layers {
                for chunk in &layer.chunks {
                    write_u32_le_slice(&mut enc, &chunk.cells)?;
                }
            }
        }
    }

    if let Some(gpu) = &save.gpu {
        if let Some(particles) = &gpu.particles {
            let live_bytes = (particles.live_chunks.len() as u64).checked_mul(4).ok_or("PART section length overflow")?;
            let part_len = live_bytes.checked_add(particles.raw_bytes.len() as u64).ok_or("PART section length overflow")?;
            write_section_header(&mut enc, TAG_PART, part_len)?;
            write_u32_le_slice(&mut enc, &particles.live_chunks)?;
            enc.write_all(&particles.raw_bytes).map_err(|e| format!("failed to write PART raw bytes: {e}"))?;
        }
        if let Some(paint) = &gpu.paint {
            let mut pant_len: u64 = 0;
            for chunk in &paint.chunks {
                pant_len = pant_len.checked_add(chunk.rgba.len() as u64).ok_or("PANT section length overflow")?;
            }
            write_section_header(&mut enc, TAG_PANT, pant_len)?;
            for chunk in &paint.chunks {
                enc.write_all(&chunk.rgba).map_err(|e| format!("failed to write PANT chunk bytes: {e}"))?;
            }
        }
        if let Some(fluid) = &gpu.fluid {
            let flud_len = (fluid.vel_bytes.len() as u64)
                .checked_add(fluid.dye_bytes.len() as u64)
                .and_then(|n| n.checked_add(fluid.pressure_bytes.len() as u64))
                .ok_or("FLUD section length overflow")?;
            write_section_header(&mut enc, TAG_FLUD, flud_len)?;
            enc.write_all(&fluid.vel_bytes).map_err(|e| format!("failed to write FLUD vel bytes: {e}"))?;
            enc.write_all(&fluid.dye_bytes).map_err(|e| format!("failed to write FLUD dye bytes: {e}"))?;
            enc.write_all(&fluid.pressure_bytes).map_err(|e| format!("failed to write FLUD pressure bytes: {e}"))?;
        }
    }

    for &(tag, data) in extra_sections {
        write_section(&mut enc, tag, data)?;
    }

    let compressed = enc.finish().map_err(|e| format!("failed to finish zlib compression: {e}"))?;

    let mut flags = 0u32;
    if save.gpu.is_some() {
        flags |= FLAG_HAS_GPU;
    }
    if save.game_state.is_some() {
        flags |= FLAG_HAS_GAME_STATE;
    }
    if kind == SaveKind::BugReport {
        flags |= FLAG_BUG_REPORT;
    }

    finish_container(kind, save.format_version, flags, save.tick(), save.played(), &save.game_version, &compressed)
}

/// Decodes and strictly validates a `.vlsave` or `.vlbug` binary container.
///
/// Refuses wrong magic/kind, unsupported `format_version`, CRC32 mismatches, truncated or
/// corrupt zlib streams, oversized section lengths, missing/duplicate core sections, and
/// mismatched binary lengths without panicking (rule R10).
pub fn decode_container(bytes: &[u8], expected_kind: SaveKind) -> Result<(SaveHeader, WorldSave, Vec<([u8; 4], Vec<u8>)>), String> {
    let raw = decode_raw_container(bytes, Some(expected_kind))?;
    let header = raw.header.clone();

    let mut meta_sec: Option<&[u8]> = None;
    let mut game_sec: Option<&[u8]> = None;
    let mut terr_sec: Option<&[u8]> = None;
    let mut tbak_sec: Option<&[u8]> = None;
    let mut sold_sec: Option<&[u8]> = None;
    let mut tmat_sec: Option<&[u8]> = None;
    let mut tfld_sec: Option<&[u8]> = None;
    let mut tthr_sec: Option<&[u8]> = None;
    let mut tile_sec: Option<&[u8]> = None;
    let mut part_sec: Option<&[u8]> = None;
    let mut pant_sec: Option<&[u8]> = None;
    let mut flud_sec: Option<&[u8]> = None;
    let mut extra: Vec<([u8; 4], Vec<u8>)> = Vec::new();

    for (tag, body) in raw.sections() {
        let slot = match tag {
            TAG_META => Some(&mut meta_sec),
            TAG_GAME => Some(&mut game_sec),
            TAG_TERR => Some(&mut terr_sec),
            TAG_TBAK => Some(&mut tbak_sec),
            TAG_SOLD => Some(&mut sold_sec),
            TAG_TMAT => Some(&mut tmat_sec),
            TAG_TFLD => Some(&mut tfld_sec),
            TAG_TTHR => Some(&mut tthr_sec),
            TAG_TILE => Some(&mut tile_sec),
            TAG_PART => Some(&mut part_sec),
            TAG_PANT => Some(&mut pant_sec),
            TAG_FLUD => Some(&mut flud_sec),
            _ => None,
        };
        if let Some(slot) = slot {
            if slot.is_some() {
                return Err(format!("duplicate '{}' section in save payload", tag_display(tag)));
            }
            *slot = Some(body);
        } else {
            extra.push((tag, body.to_vec()));
        }
    }

    let meta_bytes = meta_sec.ok_or("save payload is missing required 'META' section")?;
    let meta: MetaPayload = serde_json::from_slice(meta_bytes).map_err(|e| format!("failed to deserialize save META JSON: {e}"))?;

    if meta.time.tick != header.tick || meta.time.played != header.played {
        return Err(format!(
            "save header clocks (tick {}, played {}) do not match META payload (tick {}, played {})",
            header.tick, header.played, meta.time.tick, meta.time.played
        ));
    }
    if header.has_game_state() != meta.has_game_state {
        return Err("save header FLAG_HAS_GAME_STATE disagrees with META payload".into());
    }
    if header.has_gpu() != meta.gpu.is_some() {
        return Err("save header FLAG_HAS_GPU disagrees with META payload".into());
    }

    let game_state = match (meta.has_game_state, game_sec) {
        (true, Some(bytes)) => Some(bytes.to_vec()),
        (false, None) => None,
        (true, None) => return Err("save payload is missing 'GAME' section declared by META".into()),
        (false, Some(_)) => return Err("unexpected 'GAME' section not declared by META".into()),
    };

    #[cfg(not(feature = "sim-world"))]
    if terr_sec.is_some() || tbak_sec.is_some() || sold_sec.is_some() || tmat_sec.is_some() || tfld_sec.is_some() || tthr_sec.is_some() || tile_sec.is_some() {
        return Err("save contains terrain, tilemap, or Moving Solid sections, but this build was compiled without the 'sim-world' feature".into());
    }

    #[cfg(feature = "sim-world")]
    let solids = decode_solids(meta.solids, sold_sec)?;

    #[cfg(feature = "sim-world")]
    let terrain = match meta.terrain {
        Some(tmeta) => {
            let pixels = terr_sec.ok_or("save payload is missing 'TERR' section")?.to_vec();
            let back_pixels = match (tmeta.has_back_pixels, tbak_sec) {
                (true, Some(b)) => Some(b.to_vec()),
                (false, None) => None,
                (true, None) => return Err("save payload is missing 'TBAK' section declared by META".into()),
                (false, Some(_)) => return Err("unexpected 'TBAK' section not declared by META".into()),
            };
            let materials = tmat_sec.ok_or("save payload is missing 'TMAT' section")?.to_vec();
            let tfld = tfld_sec.ok_or("save payload is missing 'TFLD' section")?;
            let field_chunks = decode_tfld(tfld)?;
            let tthr = tthr_sec.ok_or("save payload is missing 'TTHR' section")?;
            let flying = decode_tthr(tthr)?;
            Some(TerrainSave {
                meta: tmeta.meta,
                pixels,
                back_pixels,
                materials,
                field_chunks,
                flying,
            })
        }
        None => {
            if terr_sec.is_some() || tbak_sec.is_some() || tmat_sec.is_some() || tfld_sec.is_some() || tthr_sec.is_some() {
                return Err("unexpected terrain section in save without terrain metadata".into());
            }
            None
        }
    };

    #[cfg(feature = "sim-world")]
    let tilemaps = decode_tilemaps(meta.tilemaps, tile_sec)?;
    let gpu = decode_gpu(meta.gpu, part_sec, pant_sec, flud_sec)?;

    let wind = meta.settings.wind;
    let world_save = WorldSave {
        format_version: header.format_version,
        game_version: header.game_version.clone(),
        cpu: CpuSave {
            sim: SimSave {
                time: meta.time,
                rng_state: meta.rng_state,
                #[cfg(feature = "sim-actors")]
                actors: meta.actors,
                fx: meta.fx,
                lights: meta.lights,
                #[cfg(feature = "sim-weather")]
                weather: meta.weather,
                wind,
                #[cfg(feature = "sim-world")]
                world: WorldStateSave {
                    terrain,
                    tilemaps,
                    solids,
                    waves: meta.waves,
                    level: meta.level,
                    view: meta.view,
                },
                #[cfg(not(feature = "sim-world"))]
                level: meta.level,
                #[cfg(not(feature = "sim-world"))]
                view: meta.view,
            },
            scripts: meta.scripts,
            settings: meta.settings,
            input_history: meta.input_history,
        },
        gpu,
        game_state,
    };

    Ok((header, world_save, extra))
}

/// Rebuilds the Moving Solids from META and the `SOLD` section: the mask words as u64 LE,
/// then the pixels. The section is written only when a pool is not empty, and it must be there
/// exactly when META says a pool holds something.
#[cfg(feature = "sim-world")]
fn decode_solids(meta: Option<SolidsMetaPayload>, sold: Option<&[u8]>) -> Result<Option<SolidsSave>, String> {
    let Some(meta) = meta else {
        if sold.is_some() {
            return Err("unexpected 'SOLD' section in save without Moving Solids metadata".into());
        }
        return Ok(None);
    };
    let expected = meta
        .mask_words
        .checked_mul(8)
        .zip(meta.pixel_count.checked_mul(PIXEL_BYTES as u64))
        .and_then(|(m, p)| m.checked_add(p))
        .ok_or("corrupt Moving Solids metadata: pool sizes overflow")?;
    let bytes: &[u8] = match (expected, sold) {
        (0, None) => &[],
        (0, Some(_)) => return Err("unexpected 'SOLD' section not declared by META".into()),
        (_, None) => return Err("save payload is missing 'SOLD' section declared by META".into()),
        (_, Some(b)) => b,
    };
    if bytes.len() as u64 != expected {
        return Err(format!("corrupt 'SOLD' section: expected {expected} bytes, got {}", bytes.len()));
    }
    let (masks, pixels) = bytes.split_at(meta.mask_words as usize * 8);
    Ok(Some(SolidsSave {
        slots: meta.slots,
        free: meta.free,
        crushes: meta.crushes,
        masks: masks.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap())).collect(),
        pixels: pixels.to_vec(),
    }))
}

#[cfg(feature = "sim-world")]
fn decode_tfld(bytes: &[u8]) -> Result<Vec<FieldChunkSave>, String> {
    if bytes.len() < 4 {
        return Err("truncated 'TFLD' section: missing chunk count".into());
    }
    let count = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let mut off = 4usize;
    // Each chunk takes at least 8 bytes (region + len), so guard capacity against corrupt counts.
    if count.checked_mul(8).is_none_or(|min| min > bytes.len() - off) {
        return Err(format!("corrupt 'TFLD' section: chunk count {count} exceeds section size {}", bytes.len()));
    }
    let mut chunks = Vec::with_capacity(count);
    for i in 0..count {
        if bytes.len() - off < 8 {
            return Err(format!("truncated 'TFLD' chunk {i} header"));
        }
        let region = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let len = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        off += 8;
        if len > bytes.len() - off {
            return Err(format!("truncated 'TFLD' chunk {i}: expected {len} bytes, got {}", bytes.len() - off));
        }
        chunks.push(FieldChunkSave { region, bytes: bytes[off..off + len].to_vec() });
        off += len;
    }
    if off != bytes.len() {
        return Err(format!("trailing bytes in 'TFLD' section ({} unread)", bytes.len() - off));
    }
    Ok(chunks)
}

#[cfg(feature = "sim-world")]
fn decode_tthr(bytes: &[u8]) -> Result<Vec<FlyingSave>, String> {
    if bytes.len() < 4 {
        return Err("truncated 'TTHR' section: missing count".into());
    }
    let count = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let expected = count
        .checked_mul(FLYING_RECORD_BYTES)
        .and_then(|n| n.checked_add(4))
        .ok_or("corrupt 'TTHR' section: count overflow")?;
    if bytes.len() != expected {
        return Err(format!("corrupt 'TTHR' section: expected {expected} bytes for {count} records, got {}", bytes.len()));
    }
    let mut flying = Vec::with_capacity(count);
    for rec in bytes[4..].chunks_exact(FLYING_RECORD_BYTES) {
        flying.push(FlyingSave {
            pos: [f32::from_le_bytes(rec[0..4].try_into().unwrap()), f32::from_le_bytes(rec[4..8].try_into().unwrap())],
            vel: [f32::from_le_bytes(rec[8..12].try_into().unwrap()), f32::from_le_bytes(rec[12..16].try_into().unwrap())],
            material: rec[16],
            rgba: rec[17..21].try_into().unwrap(),
        });
    }
    Ok(flying)
}

#[cfg(feature = "sim-world")]
fn decode_tilemaps(metas: Vec<TilemapMetaPayload>, tile_sec: Option<&[u8]>) -> Result<Vec<TilemapSave>, String> {
    if metas.is_empty() {
        if tile_sec.is_some() {
            return Err("unexpected 'TILE' section in save without tilemap metadata".into());
        }
        return Ok(Vec::new());
    }
    let tile_bytes = tile_sec.ok_or("save payload is missing 'TILE' section for tilemap cells")?;
    let mut total_cells: usize = 0;
    for tm in &metas {
        for layer in &tm.layers {
            for chunk in &layer.chunks {
                total_cells = total_cells.checked_add(chunk.cell_count as usize).ok_or("tilemap cell count overflow")?;
            }
        }
    }
    let expected_bytes = total_cells.checked_mul(4).ok_or("tilemap byte length overflow")?;
    if tile_bytes.len() != expected_bytes {
        return Err(format!("corrupt 'TILE' section: expected {expected_bytes} bytes for {total_cells} cells, got {}", tile_bytes.len()));
    }
    let mut off = 0usize;
    let mut out = Vec::with_capacity(metas.len());
    for tm in metas {
        let mut layers = Vec::with_capacity(tm.layers.len());
        for layer in tm.layers {
            let mut chunks = Vec::with_capacity(layer.chunks.len());
            for chunk in layer.chunks {
                let count = chunk.cell_count as usize;
                let byte_len = count * 4;
                let cells = read_u32_le_vec(&tile_bytes[off..off + byte_len], count)?;
                off += byte_len;
                chunks.push(TileChunkSave { chunk_index: chunk.chunk_index, cells });
            }
            layers.push(TileLayerSave {
                name: layer.name,
                visible: layer.visible,
                opacity: layer.opacity,
                parallax: layer.parallax,
                offset: layer.offset,
                chunks,
            });
        }
        out.push(TilemapSave {
            index: tm.index,
            origin: tm.origin,
            size: tm.size,
            tile_size: tm.tile_size,
            start: tm.start,
            layers,
            tiles: tm.tiles,
        });
    }
    Ok(out)
}

fn decode_gpu(meta: Option<GpuMetaPayload>, part_sec: Option<&[u8]>, pant_sec: Option<&[u8]>, flud_sec: Option<&[u8]>) -> Result<Option<GpuSave>, String> {
    let Some(meta) = meta else {
        if part_sec.is_some() || pant_sec.is_some() || flud_sec.is_some() {
            return Err("unexpected GPU section in save without GPU metadata".into());
        }
        return Ok(None);
    };

    let particles = match (meta.particles, part_sec) {
        (Some(pm), Some(bytes)) => {
            let live_count = pm.live_chunks_len as usize;
            let live_bytes = live_count.checked_mul(4).ok_or("particles live_chunks byte length overflow")?;
            let raw_len = usize::try_from(pm.raw_bytes_len).map_err(|_| "particles raw_bytes length overflow".to_string())?;
            let expected = live_bytes.checked_add(raw_len).ok_or("particles section length overflow")?;
            if bytes.len() != expected {
                return Err(format!("corrupt 'PART' section: expected {expected} bytes, got {}", bytes.len()));
            }
            let live_chunks = read_u32_le_vec(&bytes[..live_bytes], live_count)?;
            let raw_bytes = bytes[live_bytes..].to_vec();
            Some(ParticlesSave {
                capacity: pm.capacity,
                max_streaks: pm.max_streaks,
                cursor: pm.cursor,
                streak_cursor: pm.streak_cursor,
                live_chunks,
                raw_bytes,
            })
        }
        (None, None) => None,
        (Some(_), None) => return Err("save payload is missing 'PART' section declared by META".into()),
        (None, Some(_)) => return Err("unexpected 'PART' section not declared by META".into()),
    };

    let paint = match (meta.paint, pant_sec) {
        (Some(pm), Some(bytes)) => {
            let mut total: usize = 0;
            for c in &pm.chunks {
                total = total.checked_add(c.rgba_len as usize).ok_or("paint chunks byte length overflow")?;
            }
            if bytes.len() != total {
                return Err(format!("corrupt 'PANT' section: expected {total} bytes, got {}", bytes.len()));
            }
            let mut off = 0usize;
            let mut chunks = Vec::with_capacity(pm.chunks.len());
            for c in pm.chunks {
                let len = c.rgba_len as usize;
                chunks.push(PaintChunkSave {
                    layer: c.layer,
                    cx: c.cx,
                    cy: c.cy,
                    used: c.used,
                    rgba: bytes[off..off + len].to_vec(),
                });
                off += len;
            }
            Some(PaintSave { chunks })
        }
        (None, None) => None,
        (Some(_), None) => return Err("save payload is missing 'PANT' section declared by META".into()),
        (None, Some(_)) => return Err("unexpected 'PANT' section not declared by META".into()),
    };

    let fluid = match (meta.fluid, flud_sec) {
        (Some(fm), Some(bytes)) => {
            let vel_len = usize::try_from(fm.vel_len).map_err(|_| "fluid vel_bytes length overflow".to_string())?;
            let dye_len = usize::try_from(fm.dye_len).map_err(|_| "fluid dye_bytes length overflow".to_string())?;
            let pressure_len = usize::try_from(fm.pressure_len).map_err(|_| "fluid pressure_bytes length overflow".to_string())?;
            let expected = vel_len
                .checked_add(dye_len)
                .and_then(|n| n.checked_add(pressure_len))
                .ok_or("fluid section length overflow")?;
            if bytes.len() != expected {
                return Err(format!("corrupt 'FLUD' section: expected {expected} bytes, got {}", bytes.len()));
            }
            let vel_bytes = bytes[..vel_len].to_vec();
            let dye_bytes = bytes[vel_len..vel_len + dye_len].to_vec();
            let pressure_bytes = bytes[vel_len + dye_len..].to_vec();
            Some(FluidSave {
                size: fm.size,
                scale: fm.scale,
                origin: fm.origin,
                vel_bytes,
                dye_bytes,
                pressure_bytes,
                vel_format: fm.vel_format,
                dye_format: fm.dye_format,
                pressure_format: fm.pressure_format,
            })
        }
        (None, None) => None,
        (Some(_), None) => return Err("save payload is missing 'FLUD' section declared by META".into()),
        (None, Some(_)) => return Err("unexpected 'FLUD' section not declared by META".into()),
    };

    Ok(Some(GpuSave { particles, paint, fluid }))
}

/// Atomically writes `bytes` to `path` via `<path>.tmp` + flush + rename, creating parent
/// directories if needed and removing the temporary file if any step fails.
pub(crate) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", path.display()));
    }
    Ok(())
}

impl WorldSave {
    /// Encodes this save into the hybrid compressed `.vlsave` container byte format.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        encode_container(SaveKind::WorldSave, self, &[])
    }

    /// Decodes and validates a `.vlsave` byte slice back into a [`WorldSave`].
    pub fn from_bytes(bytes: &[u8]) -> Result<WorldSave, String> {
        decode_container(bytes, SaveKind::WorldSave).map(|(_, save, _)| save)
    }

    /// Encodes and atomically writes this save to `path` via `<path>.tmp` + rename.
    pub fn write_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let bytes = self.to_bytes()?;
        write_file_atomic(path.as_ref(), &bytes)
    }

    /// Reads and validates a `.vlsave` file from `path`.
    pub fn read_file(path: impl AsRef<Path>) -> Result<WorldSave, String> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        WorldSave::from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}
