---
status: accepted
---

# Light cookies reuse the sprite atlas

We store Light Cookies as regular `Sprite`s in the existing sprite atlas (`Light::cookie(Sprite)`) and bind the atlas texture array and `SpriteInfo` table in both the direct lighting pass (`light.wgsl`) and the volumetric god-ray pass (`volumetrics.wgsl`), clamping or wrapping UVs strictly inside each sprite's atlas rectangle rather than introducing a separate `CookieId` texture array.

## Considered Options

- **Dedicated `CookieId` texture array (`Renderer::add_cookie`):** Fixed-resolution `texture_2d_array` (e.g. 64×64 × N slots) with native hardware `Repeat`/`ClampToEdge` sampling and no atlas-growth rebind coupling, at the cost of a new upload/reload API and fixed cookie dimensions.
- **Reuse existing `Sprite`s in the sprite atlas (chosen):** Zero new asset types or loaders; PNGs, animated Aseprite frames, procedural sprites, and hot-reload work automatically, and any cookie dimensions are supported.

## Consequences

- `LightPass` and `VolumetricsPass` must rebind their bind groups whenever `Atlas` grows a page (matching `sprite_bg` inside `Renderer::render` under `if self.atlas.take_rebind()`).
- Cookie sampling in `light.wgsl` and `volumetrics.wgsl` must clamp (Point/Spot) or tile-wrap (Directional) bilinear taps strictly inside `SpriteInfo.xy .. xy + wh` so neighbouring atlas sprites never bleed into projected light.
- `LightRaw` and `VolLightRaw` carry a compact sprite ID (`u32`, `0` or sentinel for no cookie) plus projection parameters, adding zero GPU cost on lights without a cookie.
