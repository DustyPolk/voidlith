---
status: accepted
---

# Moving Solids move in whole pixels and never turn

The engine gains one physics concept, the **Moving Solid**: a rigid shape that blocks movement, moves one whole pixel at a time, and never rotates. It carries an actor that stands on it and pushes an actor in its way. When it pushes an actor into something solid, the engine reports a **Crush** and the game decides what it means. A **Fragment**, terrain that lost its **Anchor**, is a Moving Solid whose pixels are lifted out of the terrain while it falls and stamped back where it lands. This replaces the non-goal "no rigid bodies" with a narrower one: no general-purpose physics engine, so no rotation, joints, stacking solver, bounce or friction.

The Hourglass **Tech Demo** showed the need: rock cut free did not fall, and the demo faked it three ways. The same work gives games moving platforms, lifts and crushers, which nothing in the engine could express before.

## Considered Options

- **Cut-free rock crumbles to sand.** Nearly free, since sand already falls. Rejected as the main answer: a pocket of sand moves as a slab and drains a few grains a tick, which the demo found unconvincing, and it gives games no platforms. Kept as the fallback for pieces that are too small or that are cut while the store is full.
- **Rigid bodies that rotate, or an external physics library.** Rotation puts pixels off the grid (rule R3), needs floating-point contact solving that is hard to keep identical across replays and rewinds, and adds a second collision model beside the actors' pixel-by-pixel one.
- **Fragments stay in the terrain grid and are shifted each step.** Light, particles, heat and fire would see them with no extra work. Rejected: each pixel moved costs two edit-log entries per step, the material simulation would act on a falling rock, and platforms need a separate object in any case.
- **Moving Solids as a kind of actor.** Reuses sprites, scripts and snapshots. Rejected: an actor is a box that is pushed, a fragment is an arbitrary shape of thousands of pixels that pushes, and one type for both blurs the order in which things move.
- **Whole-pixel Moving Solids in their own fixed-size store, with carry, push and crush (chosen).**

## Consequences

- Moving Solids are simulation state: deterministic, in snapshots, rewind, the state hash and **World Saves**, and stepped by time bubbles as actors are.
- The world's solid queries, the occluder mask and the distance field must include Moving Solids, so they block actors, cast shadows and stop particles.
- A fragment in the air does not burn, conduct heat or take part in the material simulation. It does again once it lands.
- Moving Solids block each other and never carry each other. A lift that meets a fragment stops and reports that it is blocked.
- Finding cut-free terrain is opt-in per terrain and costs nothing when off (rule R9). Areas where solid pixels were removed are checked on a fixed budget each tick, so a fragment may start to fall a few ticks after the cut, the same on every replay. Terrain larger than the search budget counts as held, which also bounds a fragment's size.
- A fragment sinks through liquid and moves the liquid it would cover upward. Nothing floats in the first version.
- A rotating boulder, a toppling tower or a swinging crate cannot be built on this. A game that needs one draws a sprite and fakes it.
