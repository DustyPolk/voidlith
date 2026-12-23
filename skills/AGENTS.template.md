# Working in this `voidlith` game repository

This game is built on `voidlith` (Rust-first pixel-art game engine). Keep gameplay state, rules, and rendering in Rust implementing `Game`, keep assets in standard external formats, and verify every change through the two-tier headless loop.

## Build and Cargo rules

- Keep `[profile.dev] opt-level = 1`, `[profile.dev.package."*"] opt-level = 3` + `debug = "line-tables-only"`, `[profile.dev-fast]`, and `[profile.release] lto = "thin"` in the root `Cargo.toml` (Cargo ignores profiles inside dependency crates). For fast iterative dev runs, pass `cargo run --profile dev-fast --features voidlith/dynamic-linking` on the command line (never commit `dynamic-linking` in `Cargo.toml`; `voidlith package` and `voidlith web` refuse it).
- Start from `default-features = false, features = ["game-2d"]` and enable extra features (`rewind`, `bugs`, `clips`, `foresight`, `sim-weather`, `gfx-*`, `lua`) only when the game uses them.
- Always measure frame timings, simulation throughput, and GPU pass budgets with `--release` (`Engine::stats`, `Renderer::gpu_times`).
- If `rewind` is enabled, implement field-wise `Clone::clone_from` on your `Game` struct so per-tick snapshots reuse heap capacity.

## Closed-loop verification

Run the narrowest checks that prove your change before finishing:

1. **Offline asset validation (zero GPU)**: `voidlith check` (add `--json` for structured diagnostics).
2. **Gameplay tests (zero GPU)**: `VOIDLITH_NO_GPU=1 cargo test`. `HeadlessGame::without_gpu` runs the whole `Game` with no GPU: hold keys, step, and assert on the game's own fields and `Engine::state_hash()`. Write one for each gameplay rule. `HeadlessSim` steps the simulation alone, with no `Game`.
3. **Full headless GPU tests**: `cargo test` using `HeadlessGame::new` with `GfxConfig::headless_test((w, h))`:
   - Start each with `if skip_without_gpu() { return; }`. A run that prints `SKIPPED` lines has not checked the picture.
   - Always assert `engine.assert_no_errors().unwrap()`.
   - Inspect structured state with `engine.scene_summary()`.
   - Capture **Virtual Frame** (`Renderer::read_final` / `HeadlessGame::save_final` / `VOIDLITH_SCREENSHOT`) for world visuals (excludes HUD and debug overlay), and **Player Output** (`HeadlessGame::read_output` / `HeadlessGame::save_output` / `VOIDLITH_OUTPUT_SCREENSHOT`) when verifying HUD, menus, or debug overlays.
   - Assert a region for each thing the frame must show with `assert_region_mean_color` or `assert_region_color_bounds`, or match a golden with `assert_golden_png` (`VOIDLITH_UPDATE_GOLDENS=1` only when intentionally updating goldens). `assert_not_blank` alone passes when a whole layer, such as a map's tiles, is missing. Use `save_buffers` (`BufferView::ALL`) to diagnose rendering passes.

## Companion CLI (`voidlith`)

Every command supports `--json` and exits `0` on success / `1` on validation error or refusal (leaving files untouched) / `2` on usage error:

- `voidlith check [path]` — batch-validate Tiled `.tmj`/`.tsj`/`.world`, `.aseprite`, PNG + Aseprite JSON **Sidecar**s, palettes, `.wav`/`.ogg` sounds (decoded), tuning JSON, and `.wgsl` shaders without a GPU.
- `voidlith sheet <inspect|new|init|grid|tag|duration|pivot|slice|event|pack|quantize>` — author, pack, and palette-quantize sprite sheets and **Sidecar**s.
- `voidlith map <inspect|tileset|create|world|fill|layer-prop|object>` — create and edit validated Tiled `.tsj`/`.tmj`/`.world` **Level** files.
- `voidlith inspect <file>` — inspect `.vlbug` **Bug Report**s and `.vlsave` **World Save**s without a GPU.
- `voidlith skills install` — refresh installed portable `voidlith*` skills offline.
- `voidlith web` — build the game for the browser into `dist/web` (wasm, page, and `assets.pack`).
- `voidlith package` — build the release binary and copy it with `assets/` into `dist/<name>-<version>-<os>/`, a folder to zip and ship; the binary runs from any working folder.

## Installed `voidlith` skills

Reach for the matching skill when working on a subsystem:

- **`voidlith`** — `Game` loop, `Config`, `Ctx`, Cargo feature presets, **Level** lifecycle, **World Save**, input, camera, and audio.
- **`voidlith-visuals`** — palettes, ramps, lighting, GI, **Light Cookie**s, volumetrics, **Contact Shadow**s, **Cavity AO**, **Meadow**s, particles, weather, **Water Volume**s, **Fluid**, **Feedback**, custom shaders, **Rich Text**, and **UI Clip**.
- **`voidlith-sim`** — `Actors`, collisions, **Moving Solid**s, **Crush**, destructible `Terrain`, **Fragment**s, **Terrain Liquid**s, **Buoyancy**, **Wave Field**s, **Push Field**s, **Foresight**, rewind, time bubbles, walk maps, and optional Luau scripting.
- **`voidlith-assets`** — text/code-first sprite sheets, **Sidecar**s, **Tag**s, slices/9-slices/events, PNG packing, palette quantization, Tiled **Level**s, `Assets` loading, side files, auto-normals, and hot reload.
- **`voidlith-verify`** — gameplay tests with no GPU (`HeadlessGame::without_gpu`), two-tier `HeadlessSim` + `HeadlessGame` verification, **Virtual Frame** vs **Player Output** captures, golden diffs, buffer inspection, `Engine::diagnostics`, `Engine::scene_summary`, **Bug Report** replay, and release performance budgets.
- **`voidlith-new-game`** (user-invoked) — step-by-step new-game bootstrap workflow.
