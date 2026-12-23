# Runtime `Assets` loading, side files, auto-normals, and hot reload

Load every runtime asset through `ctx.assets` (`Assets`) rather than hand-uploading raw buffers so sprite handles, sheets, tilesets, fonts, palettes, and file-watch stamps stay unified and surface errors through `Engine::diagnostics()`.

## Loading assets through `Assets`

| Asset | Call | Notes |
| --- | --- | --- |
| Sprite sheet (`.aseprite`, PNG+**Sidecar**, or grid PNG) | `Assets::load_sheet` / `Assets::load_sheet_with` | Registers by name (`SheetId`); lookup later with `Assets::find` / `Assets::sheet` |
| Single sprite PNG | `Assets::load_png` / `Assets::load_png_with` | Returns `Sprite`; watches the PNG and all five side files |
| Palette (`.hex`, `.gpl`, `.png`, `.aseprite`) | `Assets::load_palette` | Sets the active `Palette` on `Renderer` and watches for edits |
| Bitmap grid font / BMFont `.fnt` (text, XML or binary) | `Assets::load_font` / `Assets::load_bmfont` | Returns `FontId`; reload preserves `FontId` and glyph sprite IDs |
| Standalone Tiled map | `Assets::load_tiled` | Adds to `World::tilemaps` and watches map, tilesets, images, and lighting files; prefer `Ctx::enter_level` for full **Level**s |
| Unloading | `Assets::unload_sheet`, `Assets::unload_sprite`, `Assets::unload_tiled`, `Assets::unload_font` | Frees atlas space and removes file watches; drop copied IDs first |

### `LoadOpts` and bare PNG grid cutting

```rust
use voidlith::assets::{Grid, LoadOpts, Normals, Pivot};

let opts = LoadOpts::new(Pivot::BottomCenter)
    .normals(Normals::Bevel(2))
    .grid(Grid::new(16, 16));

let sheet_id = ctx.assets.load_sheet_with(ctx.gfx, "hero", "assets/hero.png", opts)?;
```

- When a `.png` has a sibling `<stem>.json` **Sidecar** (or is an `.aseprite` file), `LoadOpts::grid` is ignored and the **Sidecar** drives frames, durations, **Tag**s, slices, and events.
- When a `.png` has no **Sidecar**, `LoadOpts::grid` cuts it into frames with automatic `row<n>` **Tag**s at 100 ms/frame; without `grid`, it loads as one still frame.

## Lighting side files and Aseprite data layers

For a plain PNG `hero.png`, `side_files` automatically checks five optional sibling images (matched in exact `(width, height)`):

| Side file | Aseprite layer name | Meaning |
| --- | --- | --- |
| `hero_n.png` | `normal` | Hand-painted normal map (`R` = right, `G` = up, `(128, 128)` = flat) |
| `hero_e.png` | `emissive` | Emissive glow intensity from layer brightness |
| `hero_o.png` | `occluder` | Opaque pixels mark light-blocking occluders |
| `hero_h.png` | `height` | Grayscale height map for automatic Sobel normal generation |
| `hero_g.png` | `gloss` | Per-pixel specular gloss (`0..255` packed into 7-bit gloss alongside 1-bit occluder) |

In `.aseprite` files, layers named `normal`, `emissive`, `occluder`, `height`, and `gloss` are read as data layers and excluded from base colour even when toggled invisible in Aseprite.

## Automatic normal generation (`Normals`)

Configure `LoadOpts::normals` (or Tiled tileset/tile `normals` property) to generate normals without painting `_n.png` by hand:

- `Normals::Flat` (default, Tiled `"flat"`): flat normals unless a `_h.png`/`height` layer or painted `_n.png`/`normal` layer is present.
- `Normals::Bevel(px)` (Tiled `"bevel:1..16"`): rounded edge normals derived from opaque silhouette distance (`1..=16` px deep).
- `Normals::FromHeight { strength }` (Tiled `"height"` or `"height:S"`): 3×3 Sobel gradient from `_h.png` or the Aseprite `height` layer.

Hand-painted `_n.png` / `normal` pixels overlay generated normals per pixel, so you can combine auto-bevel with hand-painted accents.

## Hot reload behavior and gotchas

`HotReload` (`ctx.hot_reload` / `engine.hot_reload`) coordinates file watching across `Assets`, custom/engine WGSL shaders, Tiled maps, Luau scripts, and tuning JSON from a single frame clock:

- **Off by default in `--release`**: `HotReload::enabled` defaults to `cfg!(debug_assertions)`. When disabled, polling performs zero syscalls and zero allocations. Toggle explicitly with `HotReload::set_enabled(true)` if you need live reload in an optimized dev build.
- **Polling interval**: checks every `POLL_INTERVAL_FRAMES` (`30` displayed frames, ~2×/sec at 60 fps), tunable via `HotReload::set_interval`. Uses `(mtime, len)` file stamps so same-mtime edits with changed length, newly created side files/sidecars, and deletions are all detected.
- **CWD-relative paths**: paths passed to `Assets` loaders (`Assets::load_sheet`, `Assets::load_png`, `Assets::load_tiled`) and `Ctx::enter_level` resolve relative to the process current working directory (not the executable path). Run games and tests from the project root or resolve paths relative to `CARGO_MANIFEST_DIR` in tests.
- **Sounds are not hot-reloaded**: `Audio::load` / `Sound::load` decode audio eagerly into memory and are not registered in `HotReload`. Restart or reload explicitly after changing `.wav`/`.ogg` audio files.
- **Stable IDs and safe failures**: a successful reload keeps existing `Sprite`, `SheetId`, `FontId`, and tilemap indices valid (matching playing animation **Tag**s by name and firing `Game::map_reloaded` for maps). A broken save keeps the previous good asset live and records the error in `Assets::errors` (surfaced by `Engine::diagnostics`).
