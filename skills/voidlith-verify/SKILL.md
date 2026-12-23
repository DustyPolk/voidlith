---
name: voidlith-verify
description: Closed-loop verification, visual testing, diagnostics, and profiling on voidlith. Use when testing gameplay with no GPU (HeadlessGame::without_gpu), writing HeadlessSim pure-CPU tests or HeadlessGame GPU tests, capturing Virtual Frame vs Player Output screenshots, asserting golden PNGs or image diffs, inspecting scene buffers, reading Engine diagnostics or scene_summary, replaying .vlbug Bug Reports, or checking release performance budgets.
---

# voidlith-verify

Prove every gameplay, asset, rendering, and UI change with a deterministic two-tier loop before handing work back.

## Two-tier verification loop

| Tier | Harness | GPU needed? | Use for |
| --- | --- | --- | --- |
| **0 — Offline assets** | `voidlith check [path] [--json]` | No | Tiled `.tmj`/`.tsj`/`.world`, PNG+**Sidecar**, `.aseprite`, palettes, `.wav`/`.ogg` sounds, tuning JSON, `.wgsl` shaders |
| **1 — Game with no GPU** | `HeadlessGame::without_gpu` + `GfxConfig::headless_test` | No | The whole `Game`: boot closure, `update`, `draw`, hooks, **Level** loading. Assert on the game's own state, `Engine::state_hash`, `Engine::scene_summary`, `Engine::assert_no_errors` |
| **1 — Pure-CPU sim** | `HeadlessSim` | No | World rules with no `Game`: physics, collisions, **Moving Solid**s, `Terrain`, **Terrain Liquid**s, determinism (`HeadlessSim::state_hash`), input & script logic |
| **2 — Headless GPU** | `HeadlessGame::new` + `GfxConfig::headless_test` | Yes (headless adapter) | The picture: lighting, shaders, **Virtual Frame** & **Player Output** HUD captures, golden PNG diffs |

Run Tier 0 and Tier 1 on every edit (`VOIDLITH_NO_GPU=1 cargo test` runs Tier 1 alone); run Tier 2 whenever rendering, shaders, palettes, or HUD change.

Write one Tier 1 test with `HeadlessGame::without_gpu` for each gameplay rule: hold keys, step, assert on the game's fields. It plays the game as Tier 2 does and has no pixels: `read_output` and the other pixel readers panic there.

Start every Tier 2 test with `if skip_without_gpu() { return; }`. Under `VOIDLITH_NO_GPU=1` it prints `SKIPPED <test> (<file>:<line>)` and the test counts as passed, so a run with `SKIPPED` lines has not checked the picture.

## **Virtual Frame** vs **Player Output**

Choosing the right capture target avoids false visual test failures:

- **Virtual Frame** (`Renderer::read_final`, `HeadlessGame::save_final`, `VOIDLITH_SCREENSHOT`, clips): pixel-exact virtual-resolution scene at `GfxConfig::virtual_size` (tone-mapped or palette-quantized when a `Palette` is active) **excluding** HUD (`Frame::ui_sprite`, `Frame::ui_text`, `Frame::ui_rich_text_box`, `Frame::ui_panel`) and Pass 15 debug overlays.
- **Player Output** (`HeadlessGame::read_output`, `HeadlessGame::save_output`, `VOIDLITH_OUTPUT_SCREENSHOT`, `capture_output`): upscaled player-facing frame **including** HUD overlays, `ScreenFilters`, and any active debug layer.

Check world visuals against **Virtual Frame** and UI/menus/debug overlays against **Player Output**.

## Every headless GPU test checks three invariants

1. **Zero engine errors**: `game.engine.assert_no_errors().unwrap()` (covers asset, script, tuning, shader, and **Foresight** sinks non-destructively).
2. **Expected state**: assert on `game.engine.scene_summary()` (tick, active **Level**, camera, actors, **Moving Solid**s, light count, `state_hash`).
3. **Visible pixels**: assert a region for each thing the frame must show (`assert_region_mean_color` / `assert_region_color_bounds`), or a golden PNG match (`assert_golden_png`). `assert_not_blank` alone passes when a whole layer is missing: any one sprite makes the frame not blank.

## Detailed references

Read the matching reference file for your verification task:

- [`HeadlessGame::without_gpu`, pure-CPU `HeadlessSim`, GPU `HeadlessGame`, and windowed env captures](references/headless-sim-and-game.md) — driver helpers (`step_ticks`, `step_until`, `tap_key`, `hold_key`, `click_mouse`, `move_mouse`), `GfxConfig::headless_test`, `VOIDLITH_NO_GPU=1`, and `VOIDLITH_FRAMES` captures.
- [Visual diffs, golden PNGs, and scene buffer inspection](references/visual-diffs-and-buffers.md) — **Virtual Frame** vs **Player Output**, `ImageDiff`, `GoldenOptions`, `VOIDLITH_UPDATE_GOLDENS`, region assertions, and `save_buffers` (`BufferView::ALL`).
- [Unified diagnostics, `scene_summary`, `voidlith inspect`, and **Bug Report** replay](references/diagnostics-and-bugs.md) — `Engine::diagnostics`, `Engine::assert_no_errors`, `Engine::scene_summary`, `.vlbug`/`.vlsave` inspection, and `Engine::replay_bug_report`.
- [Release performance budgets and GPU pass timing](references/performance-budgets.md) — `--release` discipline, `Engine::stats`, `TimeRing::spread`, `Renderer::gpu_times`, overflow counters, and **Optional Pass** / VRAM sizing.
