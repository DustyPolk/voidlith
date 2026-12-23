# `Actors`, **Moving Solid**s, **Crush**, and walk maps/paths

## `Actors` and collisions (feature `sim-actors`)

`ctx.actors` (`Actors`) is a fixed-capacity generational pool sized by `Config::max_actors` (default `4096`).

### `Actor` geometry and movement

- `Actor::pos` is the **bottom-center (feet)** of the actor's AABB; `Actor::bounds()` returns `(min, max)` using `half_width` and `height`.
- Standard physics fields: `vel`, `gravity`, `collides` (collides against solid terrain, solid tiles, and **Moving Solid**s), `step_up` (auto-climbs ledges up to `step_up` pixels while walking; a standing actor also steps down ground up to `step_up` pixels lower and stays on the ground, and `step_up` 0 turns off both), `on_ground`, `hit_wall`.
- Rendering & lifecycle fields: `sheet`, `anim`, `layer`, `flip`, `flash`, `visible`, `survives_level` (set `true` on the player so `Ctx::enter_level` keeps and relocates them), plus optional carried light (`light_radius`, `light_color`, `light_intensity`, `light_angle`, `light_dir`).
- Pool operations: `Actors::spawn`, `Actors::despawn`, `Actors::get`, `Actors::get_mut`, `Actors::alive`, `Actors::iter`, `Actors::nearest(pos, tags, radius, exclude)`, `Actors::overlap(a, b)`, `Actors::pick(at)`.
- **Tags**: register up to 32 bitmask tags with `Actors::tag("enemy")` / `Actors::try_tag("enemy")` and store bits on `Actor::tags`.

### Sensing, hearing, burning, and broadcasts

- **Element sensing**: set `Actor::senses = true` to populate `Actor::contact` (`Contact`) each tick and emit `SensedEvent`s (`Actors::sensed()`, `MAX_SENSED = 256`) on liquid entry/exit, fire contact, or electric shock (`Sensed`).
- **Frame events**: set `Actor::frame_events = true` to emit `Sensed::FrameEvent` as Aseprite animation frames advance.
- **Hearing & noise**: set `Actor::hearing > 0.0` (threshold loudness; `0.0` disables hearing at zero cost) and emit world noises via `Ctx::noise(pos, loudness)` (`MAX_NOISES = 64`; loudness `1.0` = footstep heard ~64 px away in open air, attenuated by walls and rain/thunder). Heard actors receive `Sensed::Heard`.
- **Fire & burning**: set `Actor::flammability` (`0.0..=1.0`; `0.0` never burns), `Actor::ignition_heat` (default `48`), and `Actor::burn_ticks` (default `240`). Inspect `Actor::burn` (`Burn::burning()`, `ticks_left`, `strength`), ignite/extinguish via `Actors::ignite` / `Actors::extinguish`, and tune fire particles via `Actors::burn_look` (`BurnLook`).
- **Broadcasts**: send tagged messages across actors/scripts via `Actors::hook(name)` + `Actors::broadcast(hook, args)` (`MAX_BROADCASTS = 64`, up to `Broadcast::MAX_ARGS = 4` `HookArg`s).

## **Moving Solid**s and **Crush** (`World::solids`, feature `sim-world`)

A **Moving Solid** is a rigid pixel-aligned collider (`World::solids: MovingSolids`) that moves in **whole pixels without rotating**. It carries actors standing on top of it and pushes actors in its path.

### Creating and moving solids

```rust
let lift = ctx.world.solids.add_box(IVec2::new(64, 120), UVec2::new(32, 8))?;
ctx.world.solids.set_layer(lift, 100);
ctx.world.solids.set_color(lift, [110, 120, 140]);
ctx.world.solids.set_velocity(lift, Vec2::new(0.0, -0.5)); // pixels per tick; accumulates sub-pixel remainder
```

- Shapes: `MovingSolids::add_box(pos, size)`, `MovingSolids::add_pixels(pos, w, h, rgba)`, or `MovingSolids::add_pixels_with(pos, size, fn)` (up to `MAX_MOVING_SOLIDS = 64`, `MAX_SOLID_PIXELS = 65_536`).
- Query state via `MovingSolids::get(id)` → `Option<MovingSolid>` (`MovingSolid::bounds()`, `MovingSolid::blocked()` → `Option<Blocker>`). Remove with `MovingSolids::remove(id)`.
- Limits & errors: `SolidError` reports capacity overflow or invalid shape.

### Handling **Crush** reports

When a **Moving Solid** pushes an actor into solid ground or another **Moving Solid**, the engine does **not** kill or damage the actor automatically—it records a `Crush` report in `ctx.world.solids.crushes()` (`MAX_CRUSHES = 64`). Inspect `crushes()` each tick in `Game::update` to decide the game rule (damage, knockback, instant death, or bounce).

## Walk maps and pathfinding (`WalkMap` & `Paths`)

Enable incremental navigation grids on `ctx.world` once (e.g. in `Game::level_entered` or boot) with up to `MAX_WALK_KINDS = 4` actor footprints (`WALK_CELL = 4` px cells, `WALK_REGION = 32` cell dirty regions):

```rust
let kinds = [WalkKind::new(10.0, 14.0), WalkKind::of(boss_actor)];
ctx.world.enable_walk_map(&kinds);
```

- Dirty regions rebuild lazily whenever `Terrain` or tilemaps change—only when `World::walk_map()` or `World::paths()` is queried.
- **Single-target A*** (`Paths::find(kind_idx, from, to)` → `Option<Path>`, up to `MAX_WAYPOINTS = 64`, `MAX_SEARCH_CELLS = 65_536`): follow with `Path::steer(&mut next_idx, pos, speed)` → `Option<Vec2>`.
- **Shared horde flow fields** (`Paths::toward(kind_idx, target)` → `Option<Flow>`, cached up to `MAX_FLOWS = 4`, radius `FLOW_RADIUS = 64` cells): steer many enemies toward one target in O(1) each via `Flow::steer(pos, speed)` or `Flow::next(pos)`.
