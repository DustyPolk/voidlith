---
name: voidlith
description: Rust-first game architecture on voidlith. Use when structuring a Game trait loop, configuring Config or Cargo feature presets, managing World and Level lifecycles, wiring Input, Camera, Audio, or World Save, or routing to specialized voidlith skills.
---

# voidlith

Build pixel-art games in Rust first. Every gameplay rule, state machine, and draw call belongs in Rust implementing `Game`; optional Luau scripting is reserved for data-driven or hot-reloaded entity behaviours.

## Core architecture

A game is one plain Rust struct implementing `Game`, booted with `voidlith::run`:

- **`Game::update(&mut self, ctx: &mut Ctx)`** runs at a fixed tick rate (`Config::tick_rate`, default 60 Hz). All gameplay logic, physics, input reads, audio triggers, and world mutations happen here.
- **`Game::draw(&self, frame: &mut Frame)`** runs once per displayed frame with `&self` (read-only game state). Record sprites, lights, camera, effects, and UI onto `Frame`, interpolating motion with `Frame::alpha`.
- **`Ctx`** dereferences to `SimState` (`ctx.world`, `ctx.actors`, `ctx.lights`, `ctx.weather`, `ctx.time`, `ctx.fx`, `ctx.rng`, `ctx.wind`) and exposes `ctx.gfx`, `ctx.input`, `ctx.assets`, `ctx.audio`, `ctx.arena`, `ctx.tuning`, and `ctx.hot_reload`. Borrow through `ctx.sim` directly when you need two disjoint `SimState` fields at once.
- **Determinism**: drive every random choice from `ctx.rng` (`Rng`), every clock from `ctx.time` (`Time::tick` / `Time::played` / `Time::world_ticks`), and keep transient scratch allocations in `ctx.arena` (`FrameArena`, reset before each tick).

## Testing gameplay

Prove each gameplay rule with a test that plays the game. `HeadlessGame::without_gpu` runs the boot closure, `update`, and `draw` with no GPU and no window, so the test passes in plain `cargo test` on any machine:

```rust
let mut game = HeadlessGame::without_gpu(&cfg, 2, App::boot).unwrap();
game.hold_key(Key::D, 60);
assert_eq!(game.engine.game.score, 1);
```

Keep the game in a library crate (`src/lib.rs`) with the fields a test reads `pub`, so `tests/` can build and read it. What the player sees needs a GPU (`HeadlessGame::new`); see `voidlith-verify`.

## The player's files

A shipped game never writes into its install folder. Keep what the player makes (settings, saves) with `ctx.user_files().write("settings.json", &bytes)` and `.read(..)`: they go to the player's folder on a desktop and to `localStorage` in a browser. Set `Config::app_id` once, so that renaming the game keeps the players' files. A `HeadlessGame` has no player folder unless the test gives one with `Config::user_dir`. A packaged game's bug reports and clips go under the player's folder too (`bugs/`, `clips/`).

## Rewind and `Clone::clone_from` ergonomics

When the `rewind` feature is enabled (part of `default`), `Game` requires `Clone` so the engine can snapshot game state before every tick into its rewind ring (`Config::rewind_ticks` / `Config::time_controls_ticks`).

- Plain `#[derive(Clone)]` allocates new `Vec` and `String` buffers on every snapshot because the default `clone_from` calls `clone()`.
- For games holding heap collections, write `Clone::clone_from` field by field (`self.items.clone_from(&other.items)`) so snapshots reuse existing capacity with zero per-tick allocations.
- Omit `rewind` via `default-features = false` (such as with `game-2d`) when a game does not need in-session snapshots; `Game` then drops its `Clone` bound.

## Cargo setup in a game repository

Start a Rust-first 2D game on the `game-2d` preset (includes desktop windowing/GPU, Tiled and its tile pass, Aseprite, audio/ogg, tuning, save, world, actors, and debug overlay; omits C++ Luau):

```toml
[dependencies]
voidlith = { git = "https://github.com/DustyPolk/voidlith", default-features = false, features = ["game-2d"] }

[profile.dev]
opt-level = 1

[profile.dev.package."*"]
opt-level = 3

[profile.release]
lto = "thin"
```

The `voidlith` line follows `main`. Add `tag = "v<version>"` to stay on a release; `voidlith new` from a released CLI does. To move a game to another release, change the tag.

Cargo ignores library `[profile.*]` tables in dependencies, so every game workspace sets these profile lines itself for smooth dev frame rates and full release throughput.

## Shipping a release

- **Package**: `voidlith package` builds in release and copies the binary with `assets/` into `dist/<name>-<version>-<os>/`. Zip that folder to ship it. The binary runs from any working folder, because a game started where there is no `assets/` moves into its executable's folder. `voidlith package --embed` builds `assets/` into the binary instead, so the folder holds the binary alone and the player gets one file. Load files by paths relative to the game folder (`assets/...`), embedded or not.
- **Version**: set `Config::save_version` from `env!("CARGO_PKG_VERSION")` (`voidlith new` does), and raise `version` in `Cargo.toml` for each release. Saves and **Bug Report**s carry it, and `voidlith inspect` prints it.
- **Crash reports**: turn on the `bugs` feature and `Config::bugs(seconds)`. A panic then writes `bugs/bug-NNN.vlbug` before the game exits; `voidlith inspect` shows the panic, and replaying the report reproduces it (`voidlith-verify`).
- **Icon**: `Config::icon` names a PNG (32×32 suits most desktops); `voidlith new` writes `assets/icon.png`. X11 and Windows show it. Wayland, macOS and the web ignore it.

## Specialized sibling skills

Route domain-specific work to the matching skill:

| Need | Skill |
| --- | --- |
| Palettes, ramps, lighting, GI, **Light Cookie**s, **Contact Shadow**s, **Cavity AO**, **Meadow**s, particles, weather, **Water Volume**s, **Fluid**, **Feedback**, custom shaders, **Rich Text**, **UI Clip** | `voidlith-visuals` |
| `Actors`, collisions, **Moving Solid**s, **Crush**, destructible terrain, **Anchor**s/**Fragment**s, **Terrain Liquid**s/**Buoyancy**/**Wave Field**, **Push Field**, **Foresight**, rewind, time bubbles, walk maps, optional Luau | `voidlith-sim` |
| Text/code-first sprite sheets, **Sidecar**s, **Tag**s, slices, Tiled **Level**s, palettes, runtime asset loading, hot reload | `voidlith-assets` |
| Two-tier verification (gameplay with no GPU through `HeadlessGame::without_gpu`, pure-CPU `HeadlessSim`, GPU `HeadlessGame`), **Virtual Frame** vs **Player Output** captures, golden diffs, unified diagnostics, **Bug Report** replay | `voidlith-verify` |
| Guided new-game bootstrap workflow (user-invoked) | `voidlith-new-game` |

## Detailed references

Read the matching reference file when working on that branch:

- [Game loop, `Config`, `Ctx`, and `Game` hooks](references/game-loop.md) — implementing `Game`, boot closures, `WorldCtx`, determinism, and zero-allocation `clone_from`.
- [Cargo feature presets and build profiles](references/features-and-profiles.md) — choosing between `game-2d`, `platform-desktop`, `platform-headless`, individual features, and `GfxConfig::compact`.
- [**Level** lifecycle and **World Save**](references/levels-and-saves.md) — entering/leaving Tiled **Level**s, surviving actors, hot map reload, and atomic `.vlsave` persistence.
- [Tuning: `ctx.tune`, `ctx.load_tuning`, the tuning file, and the engine's `settings` names](references/tuning.md) — change numbers, switches and colours while the game runs, keep them in a JSON file, and have `voidlith check` reject a misspelt setting.
- [Input, `Camera`, and `Audio`](references/input-camera-audio.md) — action/axis bindings, device-aware prompts, smooth or pixel-snapped camera follow, and spatial/bus audio.
