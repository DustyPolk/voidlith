---
status: accepted
---

# Interactive foliage and ropes share a deterministic CPU Push Field

We model dynamic actor wakes, blasts, and localized wind gusts as a fixed-capacity, `Copy`, deterministic CPU **Push Field** (`sim::PushField`, `MAX_PUSHES = 32`) rather than reading back the GPU fluid velocity grid or requiring games to enable `Settings::fluid` to get reactive foliage.

## Considered Options

- **GPU fluid-grid only (with or without readback):** Couples parting grass and vines to enabling the full Navier-Stokes fluid solver, and cannot feed `sim::Rope` without either breaking deterministic replay/rewind (rule R7) or duplicating separate manual impulse APIs.
- **Coarse CPU 2D velocity grid:** Rewind-compatible, but ties resolution to world/camera bounds and adds ~18+ KB per snapshot for a coarse grid.
- **Deterministic CPU Push Field (`sim::PushField`) uploaded to `sprite.wgsl`, with optional GPU fluid velocity sampling (chosen):** Tiny (~1.5 KB inline `Copy`), world-space, `Bubbles`-aware, `StateHash`-covered, and zero-allocation; `sim::Rope::tick_with_pushes` reads it directly on CPU while `.sway()` sprites read it via a small uniform buffer (`@group(1) @binding(6)`) and additionally sample the GPU fluid velocity texture (`@binding(7)`) whenever `Settings::fluid` is active.

## Consequences

- Games get interactive parting grass, swaying banners, and swinging ropes out of the box with `Settings::fluid = None` and zero GPU readback.
- `sim::Rope` remains 100% deterministic and rewind-exact across replays (rule R7).
- `Layouts::sprite` binds both the `PushField` uniform (`@binding(6)`) and the fluid velocity texture (or a 1×1 zero stand-in when fluid is off, `@binding(7)`), rebinding cleanly when fluid turns on or off.
- Pure wind sway (`wind_at`) stays bit-identical to existing golden tests, while added push-field and fluid displacements are clamped to `±max(sprite_height, 16.0)` px so close blasts never tear quads.
