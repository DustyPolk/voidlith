---
status: accepted
---

# Fog of War splits CPU explored memory from GPU SDF live visibility

We split 2D **Fog of War** cleanly at the engine's determinism boundary (rule R7): a fixed-capacity, `Copy`, zero-allocation CPU bitset (`sim::FogMap`, `128 × 128` cells = 2 KB) tracks permanently explored world cells, while Pass 9d (`FogPass`, `shaders/fog.wgsl`) sphere-traces live pixel-accurate line-of-sight against the existing `sdf` texture and runs right before Pass 11a `bloom`.

## Considered Options

- **GPU-only persistent explored render target:** Stores explored state in a screen- or world-sized GPU texture updated each frame. Breaks rewind/replay bit-exactness, loses explored history when scrolling off-screen unless allocated at full world resolution, and cannot answer `is_explored(pos)` queries on the CPU without GPU readback (violating rule R7).
- **CPU-only visibility rasterization:** Fully deterministic, but produces blocky cell-sized live sight edges unless raycast at pixel resolution on the CPU.
- **CPU `sim::FogMap` explored bitset + GPU SDF-marched live visibility (chosen):** Gives pixel-accurate live sight (including wall-face `penetration` and directional cones) via the existing `sdf` texture with zero CPU pixel raycasting, while keeping explored memory 2 KB `Copy`, `StateHash`-covered, rewind-exact, and queryable on CPU (`is_explored`, `explored_ratio`) with dirty-tracked `128 × 128` `R8Unorm` GPU upload.

## Consequences

- Running Pass 9d `fog` right after Pass 9c `water` and before Pass 11a `bloom` prevents hidden emissive props inside unexplored fog from leaking bloom halos across walls, while keeping unexplored and explored-dim colours strictly palette-snapped by Pass 12 `quantize`.
- `Renderer::sdf_read()` includes `Settings::fog.enabled`, so live SDF visibility works even when `Settings::lighting` is `false`, and skips completely at `0.000 ms` when disabled (rule R9).
- `FogMap::generation` tracks bitset mutations for zero-upload static frames and is intentionally excluded from `PartialEq` and `StateHash` so identical explored states always compare and hash identically.
