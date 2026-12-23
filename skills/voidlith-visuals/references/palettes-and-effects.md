# Palettes, ramps, sprite FX, **Feedback**, and screen filters

## Palettes, ramps, and dithering

- Load or build a `Palette` via `Palette::load(path)` (`.hex`, `.gpl`, `.png`, `.aseprite`), `Palette::from_hex(&[...])`, `Palette::from_hex_file`, `Palette::from_gpl`, `Palette::from_png`, `Palette::from_aseprite`, or derive from uploaded sprites with `Renderer::set_palette_from_assets(max_colors)`.
- Apply globally with `Renderer::set_palette(Some(palette))` (default `None` renders true-color HDR tone-mapped without palette snapping).
- **Ramp-aware lighting**: define artist-painted dark-to-light hue ramps with `Palette::with_ramps(&[&[dark, mid, light]])` and set `Settings::ramp_lighting` (`0.0..=1.0`; needs `Settings::lighting = true` and a palette) so shadows and highlights shift hue along each ramp instead of scaling RGB linearly.
- **Dithering controls** on `Settings`:
  - `Settings::dither` (`0.0..=1.0`, default `1.0`; `0.0` = nearest colour only) and `Settings::dither_bias` (default `0.03`; higher = flatter areas, lower = smoother gradients).
  - `Settings::dither_pattern`: `DitherPattern::Bayer2`, `DitherPattern::Bayer4` (default), `DitherPattern::Bayer8`, `DitherPattern::BlueNoise` (built-in tileable 64×64 void-and-cluster), or `DitherPattern::Custom` (`Renderer::set_dither_texture`).
  - `Settings::dither_anchor`: `DitherAnchor::World` (default, locked to world pixels during camera scroll) or `DitherAnchor::Screen`.
  - `Settings::dither_hold`: OKLab hysteresis threshold (e.g. `0.02`–`0.04`) to eliminate shimmer under slowly changing light (`0.0` = off).

## Alternate palette regions and masks (`gfx-palette-regions`)

Register up to `MAX_PALETTES = 8` palette slots (`PaletteId::DEFAULT` is slot 0; slots `1..8` via `Renderer::register_palette` / `Renderer::set_palette_slot` / `Renderer::remove_palette`):

- Spatial regions (up to `MAX_PALETTE_REGIONS = 32` per frame): `frame.palette_circle(center, radius, id).feather(px).rim(color)` and `frame.palette_rect(min, max, id).feather(px).rim(color)`.
- Sprite-shaped masks (up to `MAX_PALETTE_MASKS = 1024` per frame): `frame.palette_mask(sprite, pos, id)` with `.layer()`, `.flip_x()`, `.rotate()`, `.scale()`, and `.clean_rotation()`.

## Colour cycling and palette swaps

- **Colour cycling**: push up to `MAX_CYCLES = 8` (`MAX_CYCLE_COLOURS = 128` total colours) entries of `cycles::Cycle::new(ramp_index, speed_entries_per_sec)` (with `.reversed()` and `.blended()` for world-anchored dithered transitions) onto `Settings::cycles`. Cycles advance from `Time::world_ticks`, so they freeze under pause and reverse on rewind.
- **Per-sprite colour swaps**: register up to `MAX_SWAP_SETS = 256` swap tables (`MAX_SWAP_PAIRS = 16` hex pairs each) via `Renderer::add_swap_set(&[(from_hex, to_hex)])` and apply with `SpriteBuilder::swap(set)` for enemy variants and team colours from one sheet.

## `SpriteBuilder` effects

Chain modifiers on `frame.sprite(sprite, pos)`:

- **Depth & visibility**: `.layer(u8)`, `.order(u8)`, `.flip_x(bool)`, `.flip_y(bool)`, `.unlit()`, `.casts_shadow()`, `.opacity(f32)`, `.translucent(Blend)` (`Blend::Alpha`, `Blend::Additive`, `Blend::Multiply`).
- **Transforms**: `.rot90(turns)`, `.rotate(radians)`, `.scale(x, y)`, `.transform(a, b, c, d)`, `.clean_rotation(bool)`.
- **Styling**: `.tint(Color)`, `.flash(Color, amount)`, `.emissive(strength)`, `.outline(Color)` (1 px outer outline), `.dissolve(amount)`, `.silhouette(Color)` (drawn where nearer geometry hides the sprite; up to `MAX_SILHOUETTES = 1024`), `.swap(SwapSet)`.
- **Motion & foliage**: `.wobble(amp, freq, speed)`, `.sway(amount)` or `.sway_with(Sway::plant(amount))` (reacts to wind and **Push Field**), `.trail(amount)` (requires `Settings::trail_ticks > 0.0` and `gfx-trails`).

## **Frame History**, **Feedback**, bloom, distortion, raster, and screen filters

- **Feedback** (`gfx-feedback`): blends camera-aligned **Frame History** (previous frame's HDR `lit` image) into the current `lit` image before quantization using nearest whole-pixel sampling. Set persistently via `Settings::feedback` or per-frame via `Frame::feedback`:
  - `Feedback::off()` (default, zero GPU cost).
  - `Feedback::echo(decay)` — world-locked temporal echo (`FeedbackBlend::Mix`).
  - `Feedback::bright_trails(threshold, decay)` — luminance-gated trails (`FeedbackBlend::Max`).
  - `Feedback::zoom(zoom, decay)` — screen-locked radial tunnel (`world_locked = false`).
  - `Feedback::smear(offset, decay)` — directional pixel smear (`FeedbackBlend::Max`).
- **Bloom**: set `Settings::bloom` (`0.0` = off) and `Settings::bloom_threshold` (default `1.2`).
- **Distortion**: `frame.distort_ring(center, radius, width, strength)` (up to `MAX_DISTORT_RINGS = 16`) or sprite-driven `frame.distort(sprite, pos, Distort::haze(strength) | Distort::map(strength))`.
- **Raster rows**: per-scanline horizontal shifts and tints via `Frame::raster(preset)`, `Frame::raster_row(vy, shift_x, tint)`, or `Frame::raster_rows(|vy, row| ...)`.
- **Window-resolution screen filters**: configure `Settings::screen_filters` (`ScreenFilters`: `crt_scanlines`, `crt_mask`, `crt_curvature`, `chromatic_aberration`, `vignette`, `affect_ui`). All default to `0.0` (zero-cost fast path); Pass 15 debug overlay always stays crisp above filters.
