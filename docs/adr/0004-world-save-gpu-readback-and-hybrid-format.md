# ADR-0004: World Save GPU Readback Exception and Hybrid Container Format

- **Date:** 2026-11-24
- **Status:** Accepted

## Context

An in-session `Snapshot` (`SPEC.md §15.2`) stores marks in the terrain and tilemap edit logs rather than full pixels/cells, and omits GPU-resident visuals (`Particles`, `PaintLayers`, `Fluid`) and renderer settings. That makes `Snapshot` fast for in-process rewind and scrubbing, but prevents restoring into a freshly started engine:

1. Games cannot save to disk and continue after a restart (`75c`, `75e`).
2. `Engine::keep_clips` must replay from tick 0 (`O(session_length)` time and RAM; `75d`).
3. Testers cannot export a self-contained `.vlbug` file that drops a developer at a bug tick (`75e`).

Two architectural constraints intersect here:
- **Rule R7** forbids simulation logic from reading back GPU state so visual quirks never steer determinism.
- **`Engine<G>`** intentionally avoids requiring `G: Clone` or `G: Serialize`, because real games store runtime GPU/audio handles (`Sprite`, `FontId`, `Sound`, `SheetId`, `Panel`) inside `G` alongside logical state.

## Decision

1. **Narrow Rule R7 exception for visuals-only GPU save readback (`75b`, `75d`):**
   - `WorldSave` may capture GPU-resident visuals (`Particles` ring buffer + cursors/chunks, allocated `PaintLayers` 256×256 chunks, and active `Fluid` velocity/dye/pressure textures) once on explicit save/bug-report (synchronous one-shot) or via non-blocking async staging readback (`PollType::Poll`, zero live-gameplay stall) for rolling `CheckpointRing` entries (`keep_clips` / `keep_bugs`).
   - Read-back bytes are strictly opaque visual payloads uploaded back to the GPU on `Engine::load_world`. CPU simulation (`update`, collision, materials, audio, scripts, `StateHash`) never inspects them, preserving Rule R7's determinism guarantee.

2. **Defaulted `Game` serialization hooks (`75a`):**
   - `trait Game` adds two optional defaulted methods:
     - `fn save_state(&self) -> Result<Option<Vec<u8>>, String> { Ok(None) }`
     - `fn load_state(&mut self, _game_version: &str, _bytes: &[u8]) -> Result<(), String> { Ok(()) }`
   - `Engine<G>` stays free of `Serialize`/`Deserialize` trait bounds. Games serialize only a clean DTO (using `save::to_json` / `save::from_json` backed by direct `serde` + `serde_json` already in `Cargo.lock`) while `Game::init` reloads runtime handles and `Engine::load_world` resolves asset sheets, actor tags, Lua behaviours, and tilemaps by name/index with atomic pre-validation (Rule R10).

3. **Hybrid compressed container format (`.vlsave` / `.vlbug`, `75c`, `75e`):**
   - Uncompressed fixed header (`VLSV` / `VLBG` magic, `u32` engine format version, flags, `tick`, `played`, `Config::save_version`, `flate2::Crc` payload checksum) enables fast `save::peek_header(path)` without decompression.
   - Single `flate2` zlib payload carries a framed `(tag, len, bytes)` section table: structured JSON (`META`, `DIAG`) alongside raw little-endian binary blobs (`TERR`, `TBAK`, `TMAT`, `TFLD`, `TTHR`, `TILE`, `PART`, `PANT`, `FLUD`, `INPT`), adding zero new third-party runtime crates while avoiding base64 bloat on pixel/GPU buffers.

## Consequences

- `WorldSave` restores a freshly initialized engine to bit-identical CPU state hashes and pixel-identical GPU frames (sparks, scorch marks, smoke included).
- `keep_clips` and `keep_bugs` share one rolling `CheckpointRing` (up to 3 async checkpoints) and prune older `InputLog` entries for O(1) memory and clip render time.
- Any engine format bump or corrupt/truncated file is rejected atomically before mutating live engine state.
