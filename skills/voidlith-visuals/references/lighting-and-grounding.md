# Lighting, GI, **Light Cookie**s, volumetrics, grounding, and **Fog of War**

## Direct lighting

Turn on real-time lighting with `ctx.gfx.settings.lighting = true` (`Settings::lighting` defaults to `false`) and tune `Settings`:

- `Settings::ambient` (linear `Color`, default `0.25, 0.25, 0.3`) and optional `Settings::ambient_bottom` (vertical ambient gradient, default `None`).
- `Settings::sky_top` / `Settings::sky_bottom`: background sky gradient where nothing opaque drew (default `Color::BLACK`).
- `Settings::light_bands`: `0.0` (default) for smooth falloff; `> 0.0` steps brightness into pixel-art bands.
- `Settings::penetration`: pixels that light reaches into solid occluders (default `14.0`).
- `Settings::specular_strength` (default `1.0`), `Settings::specular_shininess` (default `24.0`), `Settings::rim_strength` (default `0.0`), `Settings::wet_gloss` (default `0.65`): 2.5D normal-mapped specular glints and grazing rim highlights.

### Placing lights: `Lights::place` vs `Frame::light`

- **`ctx.lights.place(light)`** (up to `MAX_PLACED_LIGHTS = 256`) stores the light in deterministic `SimState::lights`: it snapshots, rewinds, saves, and is read by `Ctx::light_at`.
- **`frame.light(light)`** is visual-only for the current frame (not in snapshots or `Ctx::light_at`).
- Light constructors:
  - `Light::point(pos, radius)` — omnidirectional.
  - `Light::spot(pos, radius, dir, half_angle).edge(0.25)` — cone with soft outer fade.
  - `Light::directional(dir)` — view-wide sun/moon rays (e.g. `Vec2::new(1.0, 1.0)` from upper-left).
- Builders: `.color(Color)`, `.intensity(f32)`, `.height(f32)`, `.shadow(Shadow::None | Shadow::Hard | Shadow::Soft(radius))`.
- Mark sprites that block light and cast shadows with `SpriteBuilder::casts_shadow()`.
- Tile binning holds up to `MAX_TILE_LIGHTS = 64` lights per 16×16 tile (`LIGHT_TILE`); check `Renderer::light_tile_overflow()`.

## **Light Cookie**s

A **Light Cookie** projects an atlas `Sprite` through a point, spot, or directional light (and its volumetric god rays) to modulate projected colour and intensity (no separate cookie texture needed):

```rust
let grate = Light::spot(pos, 160.0, Vec2::new(0.0, 1.0), 0.6)
    .cookie(grate_sprite)
    .cookie_angle(0.2)
    .cookie_scale(1.0)
    .cookie_offset(Vec2::ZERO);
```

- For `LightKind::Point` / `LightKind::Spot`: `cookie_scale` is a UV multiplier (default `1.0`) and `cookie_offset` is a local UV offset.
- For `LightKind::Directional`: `cookie_scale` is the world-space tile size in pixels (default `64.0`) and `cookie_offset` scrolls the pattern in world pixels (great for drifting cloud shadows).

## Global illumination (`gfx-gi`)

Enable Radiance Cascades GI on `Settings` (requires `Settings::lighting = true`):

```rust
ctx.gfx.settings.gi = Gi::radiance_cascades(); // 5 cascades, interval 1.0, strength 3.0, bounce 0.8
```

- Every emissive sprite (`SpriteBuilder::emissive`), emissive particle, glowing terrain pixel, and glowing **Fluid** dye emits real shadowed light, and lit surfaces bounce tinted light (`bounce` in `0.0..=1.0`).
- Reach equals `interval * (4^cascades - 1) / 3` pixels (341 px at 5 cascades; up to `MAX_CASCADES = 6` for 1,365 px).
- Setting `Gi::Off` skips GI completely with zero VRAM and zero pipeline cost.

## Volumetric SDF god rays (`gfx-volumetrics`)

Opt specific lights into SDF-marched light shafts with `Light::volumetric(strength)` (up to `MAX_VOLUMETRIC_LIGHTS = 32` per frame):

- Global tuning lives on `Settings::volumetrics` (`VolumetricSettings`): `enabled` (default `true`), `steps` (`8..=48`, default `24`), `density`, `dust_strength`, `dust_scale`, `dust_speed`, `bands`, `sun_volumetric`, `moon_volumetric`.
- Zero lights with `.volumetric() > 0.0` skips the pass at zero GPU cost.

## Grounding: **Contact Shadow** and **Cavity AO**

Use both tools for distinct visual jobs:

- **Contact Shadow** anchors characters and props onto floors/walls with depth-tested, sky-clipped multiplicative darkening (up to `MAX_CONTACT_SHADOWS = 256` per frame):
  - Automatic on a sprite: `frame.sprite(hero, pos).contact_shadow(0.55)` anchors at the sprite's bottom-center on `layer.saturating_sub(1)` and respects chained `.layer()`, `.flip_x()`, `.scale()`, and `.crop()`.
  - Standalone: `frame.contact_shadow(pos, Vec2::new(7.0, 3.0)).strength(0.5).softness(0.5).layer(layer)`.
- **Cavity AO** darkens crevices on non-occluder surfaces near solid occluders using the scene SDF:
  - Set `Settings::ao_strength` (`0.0..=1.0`; `0.0` is off and free), `Settings::ao_radius` (`1.0..=32.0`, default `8.0`), and `Settings::ao_bias` (e.g. `Vec2::new(0.0, -3.0)` to darken beneath overhangs and ceilings).

## **Fog of War** (`gfx-fog`)

**Fog of War** splits deterministic CPU explored memory (`sim::FogMap`, `FOG_MAP_SIZE = 128` grid) from GPU SDF-marched live sight (`FogSettings` + `FogViewer`):

1. Store `sim::FogMap::new(origin, cell_size)` in your `Game` struct and reveal explored cells each tick with `FogMap::reveal_los(&ctx.world, pos, radius)` or `FogMap::reveal_cone_los(...)` (or `FogMap::reveal_circle`).
2. Enable `ctx.gfx.settings.fog.enabled = true` and tune `FogSettings` (`unexplored_color`, `explored_tint`, `explored_desaturate`, etc.).
3. In `Game::draw`, pass `frame.fog_map(&self.fog_map)` and up to `MAX_FOG_VIEWERS = 8` live viewers with `frame.fog_viewer(FogViewer::circle(pos, radius).soft_edge(6.0))` or `FogViewer::cone(...)`.
