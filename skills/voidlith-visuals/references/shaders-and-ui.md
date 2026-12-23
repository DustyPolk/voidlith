# Custom shaders, **Material Uniform**s, **Rich Text**, **UI Clip**, and budgets

## Custom fullscreen passes (`gfx-custom-shaders`)

Register up to `MAX_CUSTOM_PASSES = 16` WGSL passes defining `fn custom(in: PassIn) -> vec4f`:

```rust
let pass_id = ctx.gfx.custom_pass(CustomPass {
    shader: "shaders/underwater.wgsl",
    stage: Stage::BeforeQuantize,
    reads: &[Buf::Depth, Buf::History],
})?;
```

Or compile from an inline string with `Renderer::custom_pass_wgsl(name, source, stage, reads)`.

### Pipeline stages (`Stage`)

| Stage | Target buffer | Notes |
| --- | --- | --- |
| `Stage::AfterOpaque` | `albedo` (`Rgba8UnormSrgb`) | After opaque sprites/particles, before lighting |
| `Stage::AfterLighting` | `light` (`Rgba16Float`) | After direct light & GI; skipped when `Settings::lighting` is off |
| `Stage::BeforeQuantize` | `lit` (`Rgba16Float`) | After bloom, trails, water, distortion, and **Feedback**; output quantizes to the palette |
| `Stage::AfterQuantize` | `final` (`Rgba8UnormSrgb`) | After quantization, before HUD overlay; output bypasses palette quantization |
| `Stage::Screen` | Window surface | After upscale, at window resolution, before Pass 15 debug overlay |

- Readable buffers (`Buf`): `Albedo`, `Normal`, `Material`, `Depth`, `Sdf` (forces SDF build even if lighting is off), `Light`, `Lit`, `Final`, and `History` (**Frame History**—readable at every stage via `history_at(scene)` world-locked or `history_raw_at(scene)` screen-locked). Check stage validity with `Stage::can_read`.
- Activate per frame in `Game::draw` with `frame.pass(pass_id).uniform(my_pod_params)` (up to `PASS_UNIFORM_BYTES = 256` bytes, `bytemuck::Pod`).

## Custom materials and **Material Uniform**s (`gfx-custom-shaders`)

Register up to `MAX_MATERIALS = 16` WGSL materials defining `fn material(in: MaterialIn) -> MaterialOut` via `Renderer::material(path)` or `Renderer::material_wgsl(name, source)` → `MaterialId`:

- Attach to sprites with `SpriteBuilder::material(id)` (works on `Frame::sprite` and `StaticBatch`; ignored on translucent or overlay sprites) or to Tiled layers via the `material` layer property.
- **Material Uniform**: when the WGSL declares `struct Params`, each `MaterialId` binds a preallocated 256-byte (`MATERIAL_UNIFORM_BYTES`) uniform buffer at `@group(3) @binding(0)` shared across frame sprites, tile layers, and `StaticBatch` chunks.
- Update the **Material Uniform** persistently via `Renderer::set_material_uniform(id, params)` or per frame via `Frame::material_uniform(id, params)`.
- Hot-reload modified `.wgsl` files with `Renderer::reload_shaders()` (`gfx-hot-reload`); inspect compilation failures via `Renderer::shader_errors()` / `Renderer::take_shader_errors()` (invalid shaders keep their last working pipeline).

## **Rich Text**, fonts, 9-slice panels, and **UI Clip**

- **Fonts**: use the built-in crisp pixel font (`Renderer::small_font`) or load custom fonts with `Renderer::font_from_rgba` (grid sheet) or `Renderer::font_from_bmfont`.
- **Plain text**: `Frame::text` / `Frame::text_in` / `Frame::text_box` draw in world space; `Frame::ui_text` / `Frame::ui_text_in` / `Frame::ui_text_box` draw on the Pass 13 HUD overlay (**Player Output**, unlit, excluded from **Virtual Frame**).
- **Rich Text**: zero-allocation inline markup via `Frame::rich_text_box` and `Frame::ui_rich_text_box` with `RichTextStyle::new().color(...).outline(...).layer(...).unlit().reveal(n)`:
  - Colour tags: `{color:#ff6644}text{/}` or `{c:#ff6644}text{/c}`.
  - Per-glyph pixel motion: `{wave}` / `{wave:amp,freq,speed}` and deterministic tick-locked `{shake}` / `{shake:amp}` (scaled by `RichTextStyle::wave_scale` / `shake_scale`).
  - Inline atlas icons: register up to `MAX_TEXT_ICONS = 64` icons with `Renderer::register_icon("coin", sprite)` and embed `{icon:coin}`.
  - Escape literal braces as `{{` and `}}`.
  - Word wrapping always runs on the **full** text before `.reveal(n)` slices characters, so typewriter dialogue never jumps lines mid-word. Measure layout on CPU with `Renderer::measure_rich_text(font, width, text)` → `RichTextMetrics`.
- **9-slice panels**: draw Aseprite 9-slice `Panel`s with `Frame::panel(&panel, rect)` (world) or `Frame::ui_panel(&panel, rect)` (HUD).
- **UI Clip**: hardware scissor rectangles on Pass 13 (`overlay`) for scrollable lists, health bars, and dialogue boxes with zero shader overhead (`MAX_UI_CLIPS = 128` regions, `MAX_UI_CLIP_DEPTH = 8` nesting):

```rust
frame.with_ui_clip(Vec2::new(8.0, 8.0), Vec2::new(140.0, 64.0), |f| {
    f.ui_rich_text_box(font, Vec2::new(10.0, 10.0 - scroll), 136.0, Align::Left, text, style);
});
```

(Or push/pop manually with `Frame::ui_clip` / `Frame::ui_unclip` / `Frame::reset_ui_clips`.)

## **Optional Pass** budgets and frame capacity limits

| Resource | Limit / default | How to monitor or size |
| --- | --- | --- |
| Internal target size | `MAX_INTERNAL_SIZE = 2048` px/side | `virtual_size + 2 * guard <= 2048` |
| Sprites / overlay / particles / lights | `GfxConfig::default()` or `GfxConfig::compact()` | `Renderer::dropped()` counts overflows |
| Lights per 16×16 tile | `MAX_TILE_LIGHTS = 64` | `Renderer::light_tile_overflow()` |
| Volumetric lights | `MAX_VOLUMETRIC_LIGHTS = 32` | Only set `.volumetric()` on hero shafts |
| Contact Shadows | `MAX_CONTACT_SHADOWS = 256` | Shared by `.contact_shadow()` and `Frame::contact_shadow` |
| Meadows / Treaders | `MAX_MEADOWS = 8`, `MAX_TREADERS = 8` per meadow | Draw the player sprite before NPCs |
| Particle Bursts / Shatters | `MAX_BURSTS = 32`, `MAX_SHATTERS = 16` | Prefer `Burst` over CPU spawn loops |
| Water Volumes / Fluid splats | `MAX_WATER_VOLUMES = 16`, `MAX_FLUID_SPLATS = 32` | Unused passes cost 0.000 ms |
| Custom passes / Materials | `MAX_CUSTOM_PASSES = 16`, `MAX_MATERIALS = 16` | 256-byte uniform cap each |
| GPU profiling & buffer inspection | `Settings::gpu_timings`, `Settings::buffer_view` | Inspect intermediate buffers with `BufferView` (`gfx-inspect`) |
