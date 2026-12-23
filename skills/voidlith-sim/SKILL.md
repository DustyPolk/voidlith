---
name: voidlith-sim
description: Deterministic CPU simulation and gameplay mechanics on voidlith. Use when working with Actors, collisions, Moving Solids, Crush, destructible terrain, Anchors and Fragments, Terrain Liquids, Buoyancy, Wave Fields, Push Fields, Foresight, rewind, time bubbles, walk maps, or optional Luau scripting.
---

# voidlith-sim

Keep all gameplay truth on the CPU inside `SimState` and your `Game` struct. Every simulation subsystem—actors, **Moving Solid**s, destructible `Terrain`, **Terrain Liquid**s, **Wave Field**s, **Push Field**s, weather, time bubbles, and pathfinding—runs deterministically at the fixed tick rate with zero GPU readbacks, so replays, gameplay rewind, **World Save**, and pure-CPU tests produce identical `StateHash` results.

## Subsystem selection

| Mechanic | Engine primitive | Key invariant |
| --- | --- | --- |
| Entities with physics, sensing, hearing, fire, tags | `Actors` (`sim-actors`) | Fixed-capacity pool (`Config::max_actors`); `Actor::pos` is **feet center** |
| Elevators, sliding doors, pistons, falling rock chunks | **Moving Solid**s (`World::solids`) | Whole-pixel movement, never rotates; carries riders, pushes actors, reports **Crush** |
| Carvable ground, sand, water/lava/oil/acid, fire, heat, electricity | `Terrain` (`sim-world`) | Pixel-grid materials with heat/moisture/charge fields and **Anchor**/**Fragment** detachment |
| Swimming, floating, liquid entry events, pool ripples | **Terrain Liquid** + **Buoyancy** + **Wave Field** | Density-driven upward push, `Contact::depth`, `Actors::splashes`, `World::waves` |
| Wind/wake/blast forces shared by ropes and `.sway()` foliage | **Push Field** (`sim::PushField`) + `sim::Rope` | `Copy` fixed-capacity (`MAX_PUSHES = 32`) impulses; rewinds and hashes cleanly |
| Previewing a world action while time is held | **Foresight** (`Ctx::foresee` / `Ctx::commit_foresight`) | Films world-only physics via plain `Action` `fn`; game cannot read the film |
| Rewinding gameplay, echoes, slow-mo zones | `Time::rewind`, `Time::bubble`, `Actors::set_input` | Snapshotted via `Clone::clone_from` (`rewind` feature); bubbles scale local rates |
| AI navigation across destructible terrain & tilemaps | `WalkMap` & `Paths` (`World::enable_walk_map`) | Dirty-region incremental rebuilds at 4×4 px cells (`WALK_CELL`); A* and flow fields |
| Hot-reloaded designer-authored entity behaviours | Optional Luau (`Scripts`, feature `lua`) | Opt-in only; stay Rust-first by default (`game-2d` excludes C++ Luau) |

## Detailed references

Read the reference file matching your task:

- [`Actors`, **Moving Solid**s, **Crush**, and walk maps/paths](references/actors-and-solids.md) — `Actor` physics/sensing/burning/hearing, `MovingSolids` carrying/pushing/**Crush**, and `WalkMap` / `Paths` / `Flow`.
- [Destructible `Terrain`, **Fragment**s, **Terrain Liquid**s, **Wave Field**, and **Push Field**](references/terrain-liquids-fields.md) — materials, reactions, **Anchor**/**Fragment** physics, **Buoyancy**/**Depth**/**Splash**, **Wave Impulse**s, **Push Field**, and `Rope`.
- [**Foresight**, rewind, echoes, and time bubbles](references/time-and-foresight.md) — `Ctx::foresee`/`Ctx::commit_foresight` contracts, gameplay rewind hooks, echo `InputTrack`s, and `Bubbles`.
- [Optional Luau scripting (`lua` feature)](references/luau-scripting.md) — when to opt in, loading/attaching behaviours, hook table, `WorldCtx` parity, and snapshot rules.
