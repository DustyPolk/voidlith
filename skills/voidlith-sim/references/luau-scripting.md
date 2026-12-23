# Optional Luau scripting (`lua` feature)

## Stay Rust-first by default

`voidlith` is designed for Rust-first games (`game-2d` deliberately excludes `lua` to avoid compiling C++ Luau and crossing a language boundary). Opt into `lua` only when you specifically need:

- Live hot-reloading of actor or **Moving Solid** behaviours while the game stays running (`HotReload` / `Scripts::reload_now`), or
- Designer-authored / moddable entity scripts tied directly to Tiled `spawn` and `solid` object `behaviour` properties.

Enable it in `Cargo.toml`:

```toml
voidlith = { git = "https://github.com/DustyPolk/voidlith", default-features = false, features = ["game-2d", "lua"] }
```

## Loading and attaching scripts

- Load behaviours at boot or level setup with `ctx.scripts.load_file("guard", "scripts/guard.luau")?` (watches for hot reload), `Scripts::load_source(name, src)`, or precompiled `Scripts::compile(src)` + `Scripts::load_bytecode(name, bytes)`.
- Spawn a scripted actor directly with `ctx.spawn_scripted("guard", Actor::at(pos))`, attach to an existing actor via `Scripts::attach(&mut wctx, actor_id, "guard")`, or attach to a **Moving Solid** via `ctx.attach_solid(solid_id, "lift", &props)`.
- Tiled `spawn` and `solid` objects with a non-empty `behaviour` property attach automatically during `Ctx::spawn_object`, `Ctx::spawn_from_map`, `Ctx::spawn_solid_object`, and `Ctx::enter_level`.

## Behaviour hooks and execution model

A Luau behaviour script returns a table of optional hooks:

| Hook | Applies to | Behaviour |
| --- | --- | --- |
| `spawn(self)` | Actor / Moving Solid | Runs immediately on attach |
| `update(self)` | Actor / Moving Solid | Runs once per tick (respecting `ActorTime` under time bubbles) |
| `run(self)` | Actor | Coroutine resumed across ticks |
| `heard(self, ...)` | Actor | Automatically enables `Actor::hearing` if 0 (`DEFAULT_HEARING`) |
| `shocked`, `touched_fire`, `entered_liquid`, `left_liquid` | Actor | Automatically enables `Actor::senses = true` |
| `frame_event(self, name)` | Actor | Automatically enables `Actor::frame_events = true` |
| `crush` / `crushed` | Moving Solid / Actor | Fired when a **Moving Solid** reports a **Crush** |
| Custom `actor:send("name", ...)` | Actor | Invoked by `Actors::broadcast` or other scripts |

- **Shared `WorldCtx` parity**: Luau engine calls (`world.light_at`, `world.noise`, `world.impact`, `world.carve`, `world.burst`) go through the exact same `WorldCtx` methods as Rust, so scripted and Rust gameplay stay identical.
- **Snapshots & saves**: `Scripts` packs every actor's `vars` table and behaviour binding into snapshots (`rewind`) and **World Save** (`save`). Store persistent script state inside `self.vars` rather than module-level globals so rewind and `.vlsave` restore cleanly.
- **Guardrails & diagnostics**: stop runaway scripts with a per-call step limit via `Scripts::budget`, inspect timings with `Scripts::timing` (`ScriptTiming`), and always drain/assert `ctx.scripts.errors()` / `ctx.scripts.take_errors()` in tests so runtime script errors never go silent.
