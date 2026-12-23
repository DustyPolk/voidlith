---
name: voidlith-new-game
description: Bootstrap a new voidlith game project from scaffold to first passing headless tests.
disable-model-invocation: true
---

# voidlith-new-game

Follow these steps in order to create, configure, and verify a new standalone `voidlith` game repository. Consult [the starter checklist and templates](references/starter-checklist.md) when customizing `Cargo.toml`, starter tests, or initial assets.

## Step 1: Scaffold the project

Run `voidlith new` with the target crate name (pass `--path <local-voidlith-dir>` when developing against a local checkout instead of GitHub):

```bash
voidlith new <game-name>
# Local engine checkout override:
voidlith new <game-name> --path /path/to/voidlith
```

If the `voidlith` CLI binary is not yet installed, install it from the `voidlith-cli` crate or create the crate manually using the template in [starter-checklist.md](references/starter-checklist.md).

**Done when**: `<game-name>/Cargo.toml`, `<game-name>/src/lib.rs`, `<game-name>/src/main.rs`, `<game-name>/AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, and the starter tests (`tests/smoke.rs`) exist on disk.

## Step 2: Install and verify portable skills

Ensure the portable `voidlith*` skills are installed for Gemini (Antigravity `.agents/skills` and Gemini CLI `.gemini/skills`) and Claude Code (`.claude/skills`). By default `voidlith skills install` installs all three targets plus `AGENTS.md`, `CLAUDE.md` (`@AGENTS.md`), and `GEMINI.md` (`@AGENTS.md`); pass `--agents`, `--claude`, `--gemini`, `--both`, `--all`, or `--dir <path>` to target specific harnesses:

```bash
cd <game-name>
voidlith skills install
```

Add `--no-agents-md` if you already customized `AGENTS.md`, `CLAUDE.md`, or `GEMINI.md`.

**Done when**: the target skills directories (`.agents/skills`, `.claude/skills`, `.gemini/skills`) contain `voidlith`, `voidlith-visuals`, `voidlith-sim`, `voidlith-assets`, `voidlith-verify`, and `voidlith-new-game`, and `AGENTS.md` / `CLAUDE.md` / `GEMINI.md` are present at the repo root.

## Step 3: Confirm lean Cargo features and fast build profiles

Inspect `Cargo.toml` and verify both blocks:

1. **Dependency features**: start on `default-features = false, features = ["game-2d"]` (desktop GPU/windowing, Tiled and its tile pass, Aseprite, audio/ogg, tuning, save, world, actors, debug overlay—no C++ Luau). Add optional features (`rewind`, `bugs`, `clips`, `foresight`, `sim-weather`, `gfx-gi`, `gfx-water`, `gfx-volumetrics`, `lua`) only when the game uses them.
2. **Workspace profiles**: confirm the root `Cargo.toml` includes:
   - `[profile.dev] opt-level = 1`
   - `[profile.dev.package."*"] opt-level = 3` and `debug = "line-tables-only"`
   - `[profile.dev-fast]` (pair with `--features voidlith/dynamic-linking` on the CLI for sub-second incremental rebuilds)
   - `[profile.release] lto = "thin"`

**Done when**: `cargo check --tests` succeeds with zero warnings and `Cargo.toml` contains all three profile settings.

## Step 4: Author and validate initial standard-format assets

Create the game's first palette, sprite sheet + Aseprite JSON **Sidecar**, and Tiled **Level** (`.tsj` + `.tmj`) using standard formats:

```bash
mkdir -p assets/art assets/maps
# Example: initialize a Sidecar and Tag on a sprite sheet PNG
voidlith sheet init assets/art/hero.png --frame-w 16 --frame-h 16 --duration 100 --pivot 8,16
voidlith sheet tag assets/art/hero.png add idle --from 0 --to 3

# Example: create a tileset and starter Level map with an entry point
voidlith map tileset assets/maps/tiles.tsj \
  --name tiles --image ../art/tiles.png --tile-w 16 --tile-h 16 --columns 4 --count 16 --solid 0
voidlith map create assets/maps/level1.tmj \
  --width 20 --height 12 --tile-w 16 --tile-h 16 \
  --tileset 1:tiles.tsj --solid-layer walls --object-layer entities
voidlith map fill assets/maps/level1.tmj --layer walls --gid 1 --rect 0,11,20,1
voidlith map object assets/maps/level1.tmj add entry --name start --x 48 --y 176

# Validate every asset offline with zero GPU
voidlith check assets/ --json
```

**Done when**: `voidlith check` exits `0` with `summary.failed == 0`.

## Step 5: Reach the first green two-tier verification run

Confirm both verification tiers pass:

1. **Tier 1 (no GPU)**: `tests/smoke.rs` plays the starter game with `HeadlessGame::without_gpu`. `walking_into_the_coin_scores` holds a key and asserts the score. Write a test like it for each gameplay rule you add:
   ```bash
   VOIDLITH_NO_GPU=1 cargo test
   ```
   The GPU test prints `SKIPPED the_frame_shows_the_floor (tests/smoke.rs:...)` and counts as passed.
2. **Tier 2 (GPU `HeadlessGame::new`)**: `the_frame_shows_the_floor` renders the game and asserts the colour of the floor's tiles with `assert_region_mean_color`. Assert a region for each thing the frame must show; `assert_not_blank` passes when a map's tiles are missing:
   ```bash
   cargo test
   ```

**Done when**: `voidlith check`, `VOIDLITH_NO_GPU=1 cargo test`, and `cargo test` on a machine with a GPU all exit `0`, and the last prints no `SKIPPED` line.

## Step 6: Build for the web

```bash
voidlith web                  # writes dist/web: index.html, <game>.js, <game>_bg.wasm, assets.pack
python3 -m http.server -d dist/web 8000   # then open http://localhost:8000 in a browser with WebGPU
```

`voidlith web` builds the game for `wasm32-unknown-unknown` in release, runs `wasm-bindgen`, and packs every file under `assets/` into `assets.pack` (add folders with `--include <dir>`). In the browser the engine fetches the pack before `boot` runs, and every loader (`load_sheet`, `load_palette`, `enter_level`, `audio.load`, `load_tuning`, custom shaders) reads from it by the same relative paths as on a desktop. Load assets by paths relative to the game folder, such as assets/art/hero.png: a file outside the packed folders is not found in the browser. A game that turns on voidlith's `lua` feature also needs WASI SDK 34 for this build: download it from https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34, unpack it, and set `WASI_SDK_PATH` to the unpacked folder (without it `voidlith web` stops and says so). Its scripts load from the pack, `print` goes to the browser's console, and a script error goes to the console's errors. `game-2d` leaves `lua` off, and such a game needs no SDK. A panic's message goes to the browser's console.

**Done when**: `voidlith web` exits `0` and the page plays in a browser with no errors in its console.

## Step 7: Package for the desktop

```bash
voidlith package --json       # writes dist/<name>-<version>-<os>/: the release binary and assets/
voidlith package --embed      # the binary alone, with assets/ built into it
cd /tmp && VOIDLITH_FRAMES=30 VOIDLITH_SCREENSHOT=$PWD/shot.png <game-dir>/dist/<name>-<version>-<os>/<bin>
```

`voidlith package` runs `cargo build --release` and copies the binary and `assets/` (or the `--include` folders) into one folder, named from the `name` and `version` in `Cargo.toml`. Zip that folder to ship it. With `--embed` the files go inside the binary as one asset pack and the folder holds the binary alone; a release build reads that pack, so a loose `assets/` beside it is ignored, and a debug build reads loose files first, so hot reload still works. The binary runs from any working folder: started where there is no `assets/` (an embedded game always counts its executable's folder as its own), the game moves into its executable's folder, so `assets/...` paths and any other relative path the game opens resolve beside the binary. What the player makes goes to the player's folder instead (`$XDG_DATA_HOME/<game>` or `$HOME/.local/share/<game>` on Linux, `%APPDATA%\<game>` on Windows, `$HOME/Library/Application Support/<game>` on macOS): read and write it through `ctx.user_files()`, and bug reports and clips of a packaged game land there too. A path the game passes itself, such as `save_game(path)`, is used as given, so a packaged game keeps those files out of its install folder by writing through `ctx.user_files()`. A bare `target/release/<bin>` has no `assets/` beside it and finds none from another folder; ship the packaged folder. Raise `version` in `Cargo.toml` before each release: it names the folder, and the scaffold stamps it into saves and bug reports through `Config::save_version`. `assets/icon.png` is the window icon (`Config::icon`; X11 and Windows show it). For crash reports from players, add the `bugs` feature and `.bugs(10)` to the `Config`: a panic then leaves `bugs/bug-NNN.vlbug` in the player's folder (beside the game only when it runs from its source folder), which `voidlith inspect` reads. With no player folder, a shipped game saves no bug report and prints one line on stderr.

**Done when**: the packaged binary, started from a folder other than the game's, runs 30 frames and its screenshot shows the game.
