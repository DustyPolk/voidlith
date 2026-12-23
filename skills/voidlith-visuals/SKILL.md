---
name: voidlith-visuals
description: Pixel-art rendering and effects on voidlith. Use when configuring palettes, ramps, lighting, GI, Light Cookies, volumetrics, Contact Shadows, Cavity AO, Meadows, particles, weather, Water Volumes, Fluid, Feedback, custom shaders, Rich Text, UI Clip, or Optional Pass budgets.
---

# voidlith-visuals

Craft cohesive 2D and pixel-art scenes on `voidlith`'s virtual-resolution HDR pipeline: opaque geometry, real-time lighting, volumetrics, water, and temporal **Feedback** all compute in linear HDR at `GfxConfig::virtual_size` (default `1920×1080` with smooth HD defaults; opt into low-resolution pixel art via `Config::pixel_art(w, h)` or `GfxConfig::pixel_art`), then tone-map in true colour (default) or quantize onto an optional `Palette` before upscaling.

## Rendering pipeline invariants

- **Coordinates**: `+x` points right, `+y` points **down** (clockwise rotation is positive radians).
- **Virtual Frame vs Player Output**:
  - The **Virtual Frame** (`GfxConfig::virtual_size`, default `1920×1080`, `320×180` with `Config::pixel_art(320, 180)` or `GfxConfig::pixel_art`, padded by `GfxConfig::guard` up to `MAX_INTERNAL_SIZE = 2048` px/side) holds the pixel-exact virtual-resolution world (`Renderer::read_final`, tone-mapped or palette-quantized when a `Palette` is active) **without** HUD (`Frame::ui_sprite`, `Frame::ui_text`, `Frame::ui_rich_text_box`, `Frame::ui_panel`) or Pass 15 debug overlays.
  - The **Player Output** is the window-upscaled result (`Settings::scaling` defaults to `Scaling::Fit`, `Settings::pixel_snap` defaults to `false`, and `Settings::default_filter` defaults to `TextureFilter::Linear`; `Settings::pixel_art`, which `GfxConfig::settings` carries for pixel-art games, uses `Scaling::Integer`, `pixel_snap = true`, and `TextureFilter::Nearest`) with HUD, `ScreenFilters`, and debug overlay composited on top.
- **Crisp sprite transforms**:
  - Draw sprites at native 1:1 scale for crisp pixel density; author dedicated art sizes instead of arbitrary `SpriteBuilder::scale` factors outside intentional squash-and-stretch.
  - Use `SpriteBuilder::rot90` for exact 90° turns. For arbitrary angles, enable **Clean Rotation** (`Settings::clean_rotation = true` or per-sprite `SpriteBuilder::clean_rotation(true)`) so slope-reconstructing sampling preserves crisp pixel diagonals with zero off-palette blending.
- **Layers & sorting**: 256 layers (`0..=255`, higher draws in front). Configure per-layer parallax, y-sorting (`LayerCfg::y_sort` or `Renderer::y_sort_layer`), and paint layers with `Renderer::set_layer`.
- **Optional Pass zero-cost rule**: every **Optional Pass** (`gfx-gi`, `gfx-fluid`, `gfx-water`, `gfx-fog`, `gfx-volumetrics`, `gfx-trails`, `gfx-feedback`, `gfx-palette-regions`, `gfx-custom-shaders`, plus lazy passes like **Meadow**s and **Contact Shadow**s) skips at 0.000 ms GPU cost and allocates zero VRAM until active in a frame or setting.

## Choosing the right water / mist system

| Visual goal | Use | Why |
| --- | --- | --- |
| Dedicated reflective lake/pond with caustics, refraction, and shoreline foam | **Water Volume** (`Frame::water` + `sim::WaterSurface`) | Rectangular HDR pass driven by a 1D spring-wave surface |
| Settled pixel-grid water, lava, oil, or acid that pours, pools, reacts, and floats actors | **Terrain Liquid** (`Phase::Liquid` + `World::waves`) | Simulated on CPU in destructible `Terrain` with **Wave Field** ripples |
| Swirling smoke, fire plumes, poison gas, or atmospheric mist | **Fluid** (`Settings::fluid` + `Frame::fluid_emit`) | GPU Eulerian velocity/dye solver—never for settled water pools |

## Detailed references

Read the reference file matching your task:

- [Lighting, GI, **Light Cookie**s, volumetrics, grounding, and **Fog of War**](references/lighting-and-grounding.md) — `Settings::lighting`, `Light`, `Gi::RadianceCascades`, `VolumetricSettings`, **Contact Shadow**, **Cavity AO**, and **Fog of War**.
- [Palettes, ramps, sprite FX, **Feedback**, and screen filters](references/palettes-and-effects.md) — `Palette`, ramps, dithering, palette regions, colour cycling, `SpriteBuilder` effects, **Frame History**/**Feedback**, distortion, raster rows, and `ScreenFilters`.
- [Particles, **Meadow**s, weather, **Water Volume**s, and **Fluid**](references/particles-weather-water.md) — **Particle Burst**, **Particle Ramp**, shatter/assemble, **Meadow**/**Tuft**/**Treader**/**Foot Cut**, weather look, **Water Volume**s, and **Fluid**.
- [Custom shaders, **Material Uniform**s, **Rich Text**, **UI Clip**, and budgets](references/shaders-and-ui.md) — `CustomPass`, custom materials, **Rich Text** markup, 9-slice `Panel`, **UI Clip**, and per-frame capacity limits.
