# **Level** lifecycle and **World Save**

## **Level** lifecycle (feature `tiled`)

A **Level** is one unit of world content—a single Tiled map (`.tmj`/`.tmx`) or a Tiled `.world` placing multiple maps—that the engine enters and leaves as a whole. Exactly one **Level** is active at a time.

### Entering a **Level**

Call `Ctx::enter_level(path, entry)` inside the boot closure or `Game::update`:

1. **Immediate validation**: files are read and checked right away. Missing files, parse failures, or missing/duplicate `entry` objects return `Err`, record the message in `Assets::take_errors`, and leave the current **Level** untouched.
2. **Deferred transition**: a valid request executes at the end of the current tick (or when the boot closure returns). If called multiple times in one tick, the last call wins. Pass `""` for `entry` to enter without placing survivors at an entry point.
3. **Teardown & load**: leaving clears everything the prior **Level** owned, loads the new maps stacked from `level::BASE_LAYER`, generates destructible `Terrain` from tile layers marked with the `terrain` property, places actors with `Actor::survives_level` at the named entry point, spawns `spawn` objects via `Ctx::spawn_from_map` and `solid` objects via `Ctx::spawn_solids_from_map`, and invokes `Game::level_entered`.
4. **Custom terrain materials**: define non-built-in `Terrain` materials inside `Game::level_entered`; right after `Game::level_entered` returns, the engine remaps any terrain tiles naming those custom materials from temporary rock before the first material tick runs.

### What resets vs what stays across **Level** changes

| Cleared on **Level** leave | Preserved across **Level** changes |
| --- | --- |
| All tilemaps (`World::tilemaps`) and map file watches | `Renderer::settings`, active `Palette`, `StaticBatch`es |
| Destructible `Terrain` and **Moving Solid**s (`World::solids`) | `WeatherSim` and music / loaded `Sound`s |
| Every actor with `Actor::survives_level == false` | Actors with `Actor::survives_level == true` |
| Placed lights (`SimState::lights`), timed `FxPool` effects | Loaded sprite sheets (`Assets`) and `Scripts` |
| GPU particles, **Fluid**, and paint layers | Active screen `Transition`, time `Bubbles` |

### Querying the active **Level** and map objects

- `World::level()` returns `Option<&Level>` (active path, entry name, and loaded `LevelMap`s).
- `World::level_bounds()` returns the union world bounding box `(min, max)` across all maps in the **Level**.
- `World::entry_point(name)` finds a named `entry` object's world position.
- `player` class objects are intentionally left for the game to spawn via `Ctx::spawn_object` so the game retains the player's `ActorId` and sets `Actor::survives_level = true`.
- When a watched map hot-reloads on disk, the engine rebuilds the map at its existing index, respawns non-surviving `spawn` actors and `solid`s, and calls `Game::map_reloaded(ctx, map)`.

## **World Save** (feature `save`)

A **World Save** (`.vlsave`) is a self-contained snapshot of all CPU simulation state, renderer settings, terrain, tilemaps, optional visuals-only GPU state (`Particles`, `PaintLayers`, `Fluid`), and optional game-owned state—designed to restore a freshly initialized process across restarts. It is distinct from transient in-session `Snapshot`s (`Engine::snapshot` / `Engine::save` / `Engine::restore`) which rely on edit-log marks inside one session.

### Wiring game state

1. Set `Config::save_version` to tag every save and **Bug Report** with the build that wrote it. `voidlith new` scaffolds `save_version: env!("CARGO_PKG_VERSION").into()`, so raising `version` in `Cargo.toml` for a release also changes it; `voidlith inspect` prints it as `Game version`.
2. Implement `Game::save_state` and `Game::load_state` using `save::to_json` / `save::from_json` (or your own binary bytes):

```rust
#[cfg(feature = "save")]
impl Game for MyGame {
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        voidlith::save::to_json(&self.progress).map(Some)
    }

    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String> {
        if game_version != "1" {
            return Err(format!("unsupported save version: {game_version}"));
        }
        self.progress = voidlith::save::from_json(bytes)?;
        Ok(())
    }
    // ... update & draw
}
```

### Saving and loading at runtime

- **Inside `Game::update`**: queue tick-end file I/O with `Ctx::save_game(path)` and `Ctx::load_game(path)`. Inspect `Ctx::last_save_result()` on the following tick to confirm success or surface errors to the player.
- **Direct `Engine` API** (tests, tools, menus):
  - `Engine::save_game(path)` / `Engine::load_game(path)` read and write `.vlsave` files directly.
  - `Engine::save_world()` produces an in-memory `WorldSave` including visuals-only GPU state; `Engine::save_world_cpu()` captures CPU state only (zero GPU readback).
  - `Engine::load_world(&save)` validates format version (`SAVE_FORMAT_VERSION`..`OLDEST_SAVE_FORMAT_VERSION`) and every subsystem payload atomically before mutating live state—a rejected save leaves the running game intact.
  - `save::peek_header` inspects a `.vlsave` header without loading the full save.
