---
status: accepted
---

# Terrain Liquid surfaces use procedural idle/wind waves plus a deterministic CPU Wave Field

We give settled **Terrain Liquids** living surfaces by combining shader-evaluated idle and wind waves with a fixed-capacity, `Copy`, deterministic CPU **Wave Field** of decaying **Wave Impulses** (parallel to **Push Field** in ADR-0002) uploaded to `terrain.wgsl`, rather than moving settled terrain pixels or tracking dynamic per-pool 1D spring-column spans on CPU.

## Considered Options

- **Move settled terrain pixels in the cellular simulation:** Breaks region sleeping, wastes CPU/GPU dirty-rect uploads on still pools, risks sloshing liquid over 1 px ledges, and perturbs **Depth**/**Buoyancy** readings every frame.
- **Auto-detected CPU 1D spring-wave spans per contiguous pool:** Gives exact standing-wave wall reflection, but must continuously re-detect, split, and merge spans whenever players carve terrain, pour liquid, or stack pools in caves.
- **Procedural ambient/wind surface waves + fixed-capacity deterministic CPU Wave Field (chosen):** Works instantaneously on arbitrary terrain shapes, stacked cave pools, carved pits, and layered liquids (such as Oil on Water) at O(1) CPU cost with zero allocations; procedural idle/wind waves advance on global world time (`TerrainU::wave_time` / `world_tick`), while **Wave Field** impulses and **Water Volume** columns obey local **Time Bubbles** on CPU; snapshots cleanly into `SimState` (`Snapshot`, `Rewind`, `StateHash`, and **World Save**), and renders whole-pixel waterline displacement, wave-tilted normals, and meniscus glints without touching settled `PixelGrid` cells.

## Consequences

- Settled terrain regions stay asleep and `PixelGrid` collision, **Buoyancy**, and **Depth** stay completely stable while pools visibly ripple and shimmer.
- Rewinds, replays, clips, and **World Saves** reproduce both ambient and reactive liquid waves deterministically.
- Reactive waves check solid terrain boundaries in `terrain.wgsl` so ripples stop at walls rather than bleeding into adjacent dry or separated basins, though true multi-bounce standing-wave wall reflections remain the domain of **Water Volumes** (`WaterSurface`).
- Because **Terrain Liquids** gain default surface motion (and calm **Water Volumes** gain configurable idle ambient motion), golden images showing liquid surfaces will update to reflect the new default look, while `0.0` settings preserve mirror-still water when desired.
