# PNG packing, palette quantization, and `voidlith check`

Assemble raw frame PNGs into clean sprite sheets, snap generated or imported pixel art onto the game's palette in perceptual OKLab space, and batch-validate the entire asset tree on the CPU before booting the engine.

## Packing frame PNGs into a strip or grid sheet

### CLI (`voidlith sheet pack`)

```bash
# Horizontal strip + matching validated Sidecar in one command
voidlith sheet pack --out assets/hero.png --sidecar \
  raw/hero_0.png raw/hero_1.png raw/hero_2.png raw/hero_3.png

# 4-column grid with 1 px spacing and outer margin
voidlith sheet pack --out assets/tiles.png --columns 4 --margin 0 --spacing 1 \
  raw/tile_*.png
```

Every cell is the size of the largest input frame, and a smaller frame sits at its cell's top-left corner. Passing `--sidecar` writes a validated `<out-stem>.json` matching the exact packed cell layout.

### Pure-CPU Rust (`voidlith::assets` / `voidlith_sim::assets`)

```rust
use std::path::Path;
use voidlith::assets::{PackFrame, PackOpts, SidecarBuilder, pack_png_strip, pack_sheet};

// Pack from PNG paths on disk
let packed = pack_png_strip(
    &[Path::new("raw/f0.png"), Path::new("raw/f1.png")],
    PackOpts::strip().spacing(1),
)?;
packed.write_png(Path::new("assets/hero.png"))?;

// Build a matching Sidecar directly from the PackedSheet
SidecarBuilder::from_packed("hero.png", &packed)?
    .tag("idle", 0, 1)
    .write_for_png(Path::new("assets/hero.png"))?;

// Or pack procedural RGBA buffers in memory
let frame = PackFrame::new(16, 16, vec![255u8; 16 * 16 * 4])?;
let sheet = pack_sheet(&[frame], PackOpts::default().columns(4).margin(1))?;
let png_bytes = sheet.encode_png()?;
```

Available packing items:

- `PackFrame::new(width, height, rgba)` — validates non-zero size and exact `width * height * 4` byte length.
- `PackOpts::strip()`, `PackOpts::columns`, `PackOpts::margin`, `PackOpts::spacing`.
- `PackedSheet` fields (`width`, `height`, `rgba`, `frame_size`, `columns`, `rows`, `grid`, `frames`) and methods `PackedSheet::encode_png`, `PackedSheet::write_png`.
- Free functions: `pack_sheet`, `pack_png_strip`, `encode_png`, `write_png`.

## Palette loading and OKLab quantization

Every quantization helper preserves each pixel's original alpha channel (`a == 0` stays transparent) and snaps RGB to the nearest palette entry in perceptual OKLab space.

### Supported palette formats (1 to 256 colours)

- **`.hex`**: one `RRGGBB` (optional leading `#`) per line; supports `ramp RRGGBB RRGGBB ...` lines.
- **`.gpl`**: GIMP Palette format (first line `GIMP Palette`; supports `# ramp ...` comment lines).
- **`.png`**: palette strip or grid image (square cells of any size; pixels with alpha `< 128` ignored).
- **`.aseprite` / `.ase`**: embedded palette (with `aseprite` feature enabled).

### CLI (`voidlith sheet quantize`)

```bash
voidlith sheet quantize raw/hero.png --palette assets/palette.hex --out assets/hero.png
```

### Pure-CPU Rust (`voidlith::assets` / `voidlith_sim::assets`)

```rust
use std::path::Path;
use voidlith::assets::{
    load_palette_colors, quantize_png_with_palette_file, quantize_rgba,
};

// Direct PNG-to-PNG quantization against any supported palette file
let (w, h) = quantize_png_with_palette_file(
    Path::new("raw/hero.png"),
    Path::new("assets/hero.png"),
    Path::new("assets/palette.hex"),
)?;

// In-memory RGBA quantization
let colors = load_palette_colors(Path::new("assets/palette.hex"))?;
let snapped_rgba = quantize_rgba(&raw_rgba, &colors)?;
```

Full pure-CPU palette API:

- Parsers: `parse_palette_hex`, `parse_palette_gpl`, `parse_palette_png`, `parse_palette_aseprite` (behind `aseprite`), `load_palette_colors`.
- Quantizers: `quantize_rgba`, `quantize_png`, `quantize_png_with_palette_file`; plus `voidlith::assets::quantize_rgba_palette` and `voidlith::assets::quantize_png_palette` when you already hold a `Palette`.

## Batch asset validation (`voidlith check`)

Run `voidlith check [path] [--json]` as the fast zero-GPU gate after authoring or modifying any asset:

```bash
voidlith check
voidlith check assets/ --json
```

`voidlith check` recursively walks `path` (default `.`, skipping `.git`, `target`, `node_modules`, `.agents`, `.claude`, `.t3`), checks the files on every core, and validates (`voidlith check --help` prints the same list):

| File extension | Validation performed |
| --- | --- |
| `.tmj`, `.tmx` | Full `TiledMap::read` parse (layers, tileset references, objects, properties), and every layer cell's gid is a tile of one of the map's tilesets (`TiledMap::unknown_tiles`) |
| `.tsj`, `.tsx` | `Tileset::read` parse and referenced image checks |
| `.world` | `TiledWorld::read` parse and referenced map existence |
| `.aseprite`, `.ase` | Full `decode_aseprite` parse |
| `.png` (+ sibling `<stem>.json`) | `decode_png` plus Aseprite JSON **Sidecar** validation when present |
| `.hex`, `.gpl` | Palette syntax and 1..=256 color bounds |
| `.wav`, `.ogg` | Decoded as `Sound::load` decodes them (WAV or Ogg Vorbis, picked by the file's first four bytes); a corrupt, truncated or non-PCM file is a `sound` error that says to export it again as 16-bit PCM WAV or Ogg Vorbis |
| `.json` | Tuning JSON schema or valid JSON syntax |
| `.wgsl` | WGSL syntax and type validation via `naga` (supports `#include`, custom `fn custom`, and custom `fn material`) |
| `.luau` | Luau syntax/bytecode check when `voidlith-cli` is built with `--features lua` (otherwise reported in `summary.skipped`) |

A single file of a kind it does not validate, such as `voidlith check Cargo.toml`, is an error rather than a pass of nothing. Exit code is `0` when `summary.failed == 0`, and `1` otherwise, with structured per-file diagnostics `{ path, kind, severity, message }` in `--json` mode.
