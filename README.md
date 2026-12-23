# voidlith

voidlith is a Rust library for making 2D pixel-art games. The game draws into a small image, 320×180 for example, so the GPU can afford lighting, shadows, fluid and particles for every pixel, and the result is snapped to your palette before it is scaled up.

[![Hourglass, the tech demo: a burning cliff in a storm, collapsing sand, a flooding cave, time turned back, sunrise](docs/media/hourglass.webp)](docs/media/hourglass.mp4)

*Hourglass, the tech demo in this repository, playing itself. [Watch it with sound](docs/media/hourglass.mp4), or play it: `cargo run --release --example hourglass`.*

- **Rendering** (`wgpu`): palettes and dithering, 2D lights with shadows, global illumination, fluid, particles, weather, custom WGSL shaders.
- **Simulation**: a deterministic fixed tick with destructible terrain, liquids, fire and heat, actors, moving solids, rewind and replays.
- **Assets**: Aseprite and PNG sheets, Tiled levels, hot reload while the game runs.
- **Scripting**: optional Luau.
- **Tools**: an in-game tuning panel, headless tests, one-file bug reports, and a command-line tool that needs no GPU.

There is no editor. A game is a Rust program that implements the `Game` trait and calls `run`. It runs on Linux, and has backends for Windows, macOS and the web (WebGPU).

**Status:** early. The API will change between 0.x versions, and it is not on crates.io yet. [Releases](https://github.com/DustyPolk/voidlith/releases) are git tags; `main` is the next version in development.

## Running Examples

```bash
# Fast iterative dev builds (prebuilt engine dylib + opt-level 0 game code):
cargo run --profile dev-fast --features dynamic-linking --example topdown
cargo run --profile dev-fast --features dynamic-linking --example game

cargo run --example showcase   # Exhaustive interactive tour of engine features
cargo run --example game       # Lantern Deep reference game
cargo run --example hourglass  # Tech demo that plays itself
cargo run --example topdown    # Small top-down starter
cargo run --example scripted   # Enemies written in Lua
```

## The CLI and agent skills

`voidlith` ships a zero-GPU companion CLI (`voidlith-cli`) with compile-time embedded Agent Skills and a two-tier headless verification loop so coding agents can build, author assets, and visually verify games without GUI editors.

### 1. Install the `voidlith` CLI

Pure-Rust, zero GPU, zero windowing, and zero C++ dependencies by default:

```bash
cargo install --git https://github.com/DustyPolk/voidlith voidlith-cli
```

From a local clone (add `--features lua` if you also want `voidlith check` to compile-check `.luau` scripts):

```bash
cargo install --path crates/voidlith-cli
```

### 2. Scaffold a new game project

```bash
voidlith new my-game
# Or depend on a local voidlith checkout instead of GitHub:
voidlith new my-game --path /path/to/voidlith
```

From 0.2.0 on, a CLI installed from a release (`cargo install` with `--tag v<version>`) pins the game to that release's tag. One installed from `main`, as above, makes games that follow `main`.

Out of the box, `voidlith new` sets up:
- **`Cargo.toml`** using the lean Rust-first `game-2d` feature preset (`default-features = false, features = ["game-2d"]`, excluding C++ Luau) plus fast build profiles (`[profile.dev]`, `[profile.dev-fast]`, `[profile.release] lto = "thin"`). Pair `--profile dev-fast` with `--features voidlith/dynamic-linking` for sub-second incremental rebuilds.
- **Release basics**: `Config::save_version` from the crate's `version`, so saves and bug reports name the build that wrote them, and a window icon at `assets/icon.png` (`Config::icon`).
- **Starter `Game` + two-tier tests** (`src/lib.rs`, `src/main.rs`, `tests/smoke.rs`): a player, a coin and a floor of tiles. Two tests play the game with no GPU (`HeadlessGame::without_gpu`: walking into the coin scores), and one renders it on a GPU (`HeadlessGame::new`) and asserts the colour of the floor's tiles with `assert_region_mean_color`.
- **Multi-harness skills & instruction files** ready with zero extra configuration:
  - **Antigravity (Gemini) & Codex**: `.agents/skills/` + `AGENTS.md`
  - **Claude Code**: `.claude/skills/` + `CLAUDE.md` (`@AGENTS.md`)
  - **Gemini CLI**: `.gemini/skills/` + `GEMINI.md` (`@AGENTS.md`)

Pass `--skills <all|agents|claude|gemini|both|none>` (or `--no-skills` / `--no-agents-md`) to customize which harnesses are populated.

### 3. Add or refresh skills in an existing game repo

Inside any game repository (works completely offline — all skills are embedded in the `voidlith` binary):

```bash
voidlith skills install
```

Useful flags:
- `--all` _(default)_: installs into `.agents/skills`, `.claude/skills`, and `.gemini/skills`, and writes `AGENTS.md`, `CLAUDE.md` (`@AGENTS.md`), and `GEMINI.md` (`@AGENTS.md`).
- `--agents` / `--claude` / `--gemini` / `--both`: install only for specific harnesses.
- `--dir <path>`: install skills into a custom directory.
- `--root <project-dir>`: target a directory other than `.`.
- `--no-agents-md`: skip creating `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md`.
- `--force`: overwrite existing `AGENTS.md`, `CLAUDE.md`, or `GEMINI.md` files (by default existing files are preserved).

### 4. What the 6 portable skills teach

| Skill | Invocation | Covers |
| --- | --- | --- |
| `voidlith` | Model-invoked | Rust-first `Game` architecture, `Config`, `Ctx`, Cargo feature presets, **Level** lifecycle, **World Save**, input, camera, audio |
| `voidlith-visuals` | Model-invoked | Pixel-art pipeline, palettes & ramps, lighting/GI/**Light Cookie**s/volumetrics, **Contact Shadow** & **Cavity AO**, **Meadow**s, particles, weather, **Water Volume**s, **Fluid**, **Feedback**, custom shaders, **Rich Text**, **UI Clip** |
| `voidlith-sim` | Model-invoked | `Actors`, collisions, **Moving Solid**s/**Crush**, destructible `Terrain`/**Fragment**s, **Terrain Liquid**s/**Buoyancy**/**Wave Field**, **Push Field**, **Foresight**, rewind, time bubbles, walk maps, optional Luau |
| `voidlith-assets` | Model-invoked | Code/CLI authoring & validation of sprite sheets, Aseprite JSON **Sidecar**s, **Tag**s, slices/9-slices/events, PNG packing, palette quantization, Tiled **Level**s (`.tmj`/`.tsj`/`.world`), runtime loading & hot reload |
| `voidlith-verify` | Model-invoked | Two-tier `HeadlessSim` + `HeadlessGame` testing, **Virtual Frame** vs **Player Output** captures, `ImageDiff` / golden PNG assertions, buffer readback, `Engine::diagnostics` & `Engine::scene_summary`, **Bug Report** replay, release budgets |
| `voidlith-new-game` | User-invoked (`disable-model-invocation: true`) | End-to-end checklist for bootstrapping a new game project from scaffold to first green tests |

### 5. Companion CLI workflow (zero GPU, `--json` everywhere)

Every subcommand supports `--json` for structured agent output and exits `0` on success, `1` on validation error or refusal (never leaving partial writes), and `2` on usage error:

```bash
# Batch-validate Tiled maps/worlds, PNG+Sidecar/.aseprite sheets, palettes, tuning JSON, WGSL (and .luau with --features lua)
voidlith check assets/ --json

# Create/edit sprite sheets and Aseprite JSON Sidecars without opening Aseprite
voidlith sheet init assets/art/hero.png --frame-w 16 --frame-h 16 --duration 100 --pivot 8,16
voidlith sheet tag assets/art/hero.png add idle --from 0 --to 3
voidlith sheet slice assets/art/hero.png set hitbox --bounds 3,2,10,14
voidlith sheet pack --out assets/art/strip.png --sidecar f0.png f1.png f2.png
voidlith sheet quantize raw.png --palette assets/palette.hex --out assets/art/clean.png

# Create/edit validated Tiled Level files (.tsj/.tmj/.world) without opening Tiled
voidlith map tileset assets/maps/tiles.tsj --name tiles --image ../art/tiles.png --tile-w 16 --tile-h 16 --columns 4 --count 16 --solid 0
voidlith map create assets/maps/level1.tmj --width 20 --height 12 --tile-w 16 --tile-h 16 --tileset 1:tiles.tsj --solid-layer walls --object-layer entities
voidlith map fill assets/maps/level1.tmj --layer walls --gid 1 --rect 0,11,20,1
voidlith map object assets/maps/level1.tmj add entry --name start --x 48 --y 176

# Inspect .vlbug Bug Reports and .vlsave World Saves without a GPU
voidlith inspect bugs/bug-001.vlbug --json

# Ship: a release folder for the desktop (binary + assets/, runs from any folder), or a web page
voidlith package --json   # dist/<name>-<version>-<os>/
voidlith package --embed  # the same, with assets/ inside the binary: one file to ship
voidlith web --json       # dist/web/
```

A shipped game keeps its player files (`ctx.user_files()`), bug reports and clips in the player's own folder, not beside the binary: `$XDG_DATA_HOME/<game>` or `$HOME/.local/share/<game>` on Linux, `%APPDATA%\<game>` on Windows, `$HOME/Library/Application Support/<game>` on macOS, and `localStorage` in a browser. A game names the folder with `Config::app_id` (SPEC 17.5). A path the game passes itself, such as `save_game(path)`, is used as given, relative to the folder the game runs in.

### 6. Two-tier headless verification

```bash
# Tier 1: gameplay and simulation tests (zero GPU, runs in CI/cloud sandboxes).
# HeadlessGame::without_gpu plays the whole game; each GPU test prints a SKIPPED line.
VOIDLITH_NO_GPU=1 cargo test

# Tier 2: full headless GPU tests (Virtual Frame & Player Output captures, golden diffs, unified diagnostics)
cargo test
```

## Documentation

- [`SPEC.md`](SPEC.md) — The design, contracts and limits of the engine
- [`GLOSSARY.md`](GLOSSARY.md) — Canonical domain terminology (**Virtual Frame**, **Player Output**, **Sidecar**, **Level**, **Bug Report**, etc.)
- [`docs/adr/`](docs/adr/) — Architectural Decision Records (including [ADR-0013](docs/adr/0013-companion-cli-for-authoring-validation-and-inspection.md) for `voidlith-cli`)

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT license ([`LICENSE-MIT`](LICENSE-MIT))

at your option.
