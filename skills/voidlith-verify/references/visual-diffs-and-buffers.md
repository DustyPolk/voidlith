# Visual diffs, golden PNGs, and scene buffer inspection

All image comparison and assertion helpers live in `voidlith::headless` (re-exported from `voidlith_sim::image_diff`) and run purely on CPU RGBA buffers.

## Capturing **Virtual Frame** vs **Player Output**

| Capture target | What it contains | Headless readback / save | Windowed env var |
| --- | --- | --- | --- |
| **Virtual Frame** | Virtual-resolution world at `GfxConfig::virtual_size` (tone-mapped or palette-quantized; no HUD, no debug overlay) | `game.engine.renderer.read_final()`, `HeadlessGame::save_final`, `Headless::save_final` | `VOIDLITH_SCREENSHOT` |
| **Player Output** | Upscaled output at `virtual_size * scale` including HUD (`ui_*`), `ScreenFilters`, and debug layer | `HeadlessGame::read_output`, `HeadlessGame::save_output`, `Headless::read_output`, `capture_output` | `VOIDLITH_OUTPUT_SCREENSHOT` |

Always read **Player Output** when testing HUD text, menus, **Rich Text**, **UI Clip**, or Pass 15 debug overlays; read **Virtual Frame** when testing pixel-exact world rendering, palettes, lighting, or shader passes.

## Built-in visual assertions (`voidlith::headless`)

### Golden PNG assertions (`assert_golden_png` & `GoldenOptions`)

```rust
use voidlith::headless::{GoldenOptions, assert_golden_png};

let (w, h, rgba) = game.engine.renderer.read_final();
let opts = GoldenOptions::exact()
    .channel_tolerance(2)            // allow minor GPU driver rounding
    .max_changed_ratio(0.001)        // <= 0.1% pixels may exceed tolerance
    .diff_output("target/diffs/room1_diff.png");

assert_golden_png("tests/goldens/room1.png", w, h, &rgba, &opts).unwrap();
```

- **Updating goldens intentionally**: re-run tests with `VOIDLITH_UPDATE_GOLDENS=1` (`UPDATE_GOLDENS_ENV`; accepts `"1"`, `"true"`, `"yes"`), or override per call via `GoldenOptions::update_golden(true)`. Inspect every updated PNG before committing.
- **Mismatch diagnostics**: on failure, `assert_golden_png` returns a formatted `ImageDiff` (`changed_pixels`, `total_pixels`, `changed_ratio`, `max_channel_delta`, `mean_abs_error`, `first_mismatch`) and writes a red/magenta-over-dimmed-grayscale diff PNG when `GoldenOptions::diff_output` is set.
- **Direct comparisons**:
  - `diff_rgba(actual_size, actual_rgba, expected_size, expected_rgba, channel_tolerance) -> ImageDiff`
  - `diff_rgba_image(...) -> Option<(u32, u32, Vec<u8>)>` (produces the visual diff RGBA buffer)
  - `diff_png(actual_path, expected_path, channel_tolerance) -> Result<ImageDiff, String>`
  - `ImageDiff::size_matches()`, `ImageDiff::is_match()`, `ImageDiff::within(max_pixels, max_ratio)`.

### Non-blank and color-region assertions

Use region assertions when you want resilient visual checks that survive art iteration without maintaining brittle full-frame goldens:

```rust
use voidlith::headless::{
    ColorBounds, PixelRect, assert_not_blank,
    assert_region_color_bounds, assert_region_mean_color, region_stats,
};

let (w, h, rgba) = game.read_output();
assert_not_blank(w, h, &rgba).unwrap();

// Verify a torch-lit region has warm average color
let torch_box = PixelRect::new(140, 80, 32, 32);
assert_region_mean_color(w, h, &rgba, torch_box, ColorBounds::rgb([140, 80, 20], [255, 220, 140]))
    .unwrap();

// Verify a sky bar stays strictly within dark blue bounds on every pixel
let sky_bar = PixelRect::new(0, 0, w, 16);
let stats = assert_region_color_bounds(
    w, h, &rgba, sky_bar, ColorBounds::rgba([0, 0, 20, 255], [40, 60, 120, 255]),
).unwrap();
assert!(!stats.uniform || stats.pixel_count > 0);
```

- `is_blank(w, h, rgba)` / `assert_not_blank(w, h, rgba)` — detects empty or single-color frames.
- `region_stats(w, h, rgba, rect) -> Result<RegionStats, String>` — returns `pixel_count`, `min_rgba`, `max_rgba`, `mean_rgba`, and `uniform`.
- `ColorBounds::rgba(min, max)` / `ColorBounds::rgb(min, max)` with `ColorBounds::contains` and `ColorBounds::contains_mean`.
- `save_png(path, w, h, rgba)` writes any RGBA8 buffer to disk (creating parent directories automatically).

## Inspecting intermediate GPU buffers (`save_buffers` & `BufferView::ALL`)

When a rendered scene looks wrong (black screen, wrong normals, missing shadows, broken bloom, or invisible fog), dump every scene buffer at virtual resolution to isolate which pass diverged:

```rust
// Writes target/debug/room1_albedo.png, room1_normal.png, ..., room1_fog.png
game.save_buffers("target/debug", "room1_").unwrap();

// Or inspect a single buffer directly in Rust
let (w, h, normal_rgba) = game.engine.renderer.read_buffer(voidlith::gfx::BufferView::Normal);
```

`BufferView::ALL` exports all 15 diagnostic views (requires `gfx-inspect`, included in `debug-overlay` / `game-2d`):

| Buffer | What to check |
| --- | --- |
| `BufferView::Albedo` | Base sprite/tile/terrain color before lighting |
| `BufferView::Normal` | Surface normal `(128, 128, 255)` = flat; verify auto-bevel and `_n.png` |
| `BufferView::Material` | R = emissive, G = occluder, B = lit amount |
| `BufferView::Depth` | Layer depth ordering (brighter = nearer, black = empty) |
| `BufferView::Sdf` | Scene signed distance field (orange inside occluders, blue outside, 8 px bands) |
| `BufferView::Light` | Accumulated direct lighting (white when lighting is off) |
| `BufferView::Lit` | Pre-quantizer HDR lit image after bloom and distortion |
| `BufferView::Gi` | Isolated global illumination contribution |
| `BufferView::History` | Flagged `.trail()` sprite history |
| `BufferView::Distortion` | Screen-space displacement vectors (grey = neutral) |
| `BufferView::Fluid` | Smoke/heat dye field |
| `BufferView::Volumetrics` | Isolated volumetric god-ray scatter |
| `BufferView::Gloss` | Per-pixel specular gloss `0..255` |
| `BufferView::FrameHistory` | Previous frame HDR **Frame History** |
| `BufferView::Fog` | **Fog of War** mask (`0` unexplored, `0.5` explored, `1.0` visible) |
