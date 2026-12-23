# `HeadlessGame::without_gpu`, pure-CPU `HeadlessSim`, GPU `HeadlessGame`, and windowed env captures

## Tier 1: the whole game with no GPU (`HeadlessGame::without_gpu`)

`HeadlessGame::without_gpu(&cfg, scale, init)` runs your `Game` on a device that draws nothing. The boot closure, `update`, `draw`, and every hook run as they do in the window, `ctx.gfx` and asset loading work, and the game's state comes out the same as on a GPU. It loads no graphics driver and passes under `VOIDLITH_NO_GPU=1`.

```rust
use my_game::App;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

#[test]
fn walking_into_the_coin_scores() {
    let mut cfg = App::config();
    cfg.gfx = GfxConfig::headless_test((320, 180));

    let mut game = HeadlessGame::without_gpu(&cfg, 2, App::boot).unwrap();
    game.hold_key(Key::D, 60);

    assert_eq!(game.engine.game.score, 1);
    assert!(game.engine.game.coin.is_none());
    game.engine.assert_no_errors().unwrap();
}
```

- Read the game through `game.engine.game` (make the fields a test reads `pub`) and the engine through `game.engine` (`actors`, `world`, `time`, `state_hash()`, `scene_summary()`).
- Every `HeadlessGame` driver helper below works: `step`, `step_ticks`, `step_until`, `tap_key`, `hold_key`, `move_mouse`, `click_mouse`.
- Reading pixels panics: `read_output`, `save_output`, `save_final`, `save_buffers`, `Renderer::read_final`, `Renderer::read_buffer`. Assert pixels in Tier 2.
- Particles, **Fluid**, and paint live on the graphics card and are not simulated. Game state must not depend on them.

## Tier 1: Pure-CPU `HeadlessSim` (zero GPU)

Use `HeadlessSim` when there is no `Game` to run: a world rule, an actor, or a script on its own.

`HeadlessSim` (`voidlith::headless::HeadlessSim`) wraps `SimState`, CPU-only `Assets`, `Input`, silent `Audio`, `Tuning`, and (under `lua`) `Scripts` with zero `wgpu` initialization. It dereferences to `SimState` and passes cleanly under `VOIDLITH_NO_GPU=1`.

```rust
use glam::Vec2;
use voidlith::headless::HeadlessSim;
use voidlith::input::Key;

#[test]
fn player_walks_right_deterministically() {
    let mut sim = HeadlessSim::new(60, 42, 128);
    // Setup actors, terrain, or sheet metadata via sim.world / sim.actors / sim.load_sheet_metadata
    sim.hold_key(Key::D, 30);
    let reached = sim.step_until(120, |s| s.time.tick >= 60);
    assert!(reached);

    let hash_a = sim.state_hash();
    // Re-running with the same seed and inputs yields the exact same state_hash().
    assert_ne!(hash_a, 0);
}
```

### `HeadlessSim` API

- Constructors: `HeadlessSim::new(tick_rate, seed, max_actors)`, `HeadlessSim::from_config(&cfg)`, `HeadlessSim::default()`.
- Stepping:
  - `HeadlessSim::step()` — runs one full fixed tick (world, weather, scripts, actors, audio) in engine tick order.
  - `HeadlessSim::step_with(|ctx| ...)` — runs one tick and invokes your closure with a pure-CPU `WorldCtx` (`gfx: None`) at the exact `Game::update` point.
  - `HeadlessSim::step_ticks(n)` — steps `n` ticks.
  - `HeadlessSim::step_until(max_ticks, |sim| ...)` — checks predicate before stepping; returns `true` if matched within budget.
- Input injection: `HeadlessSim::set_key`, `HeadlessSim::set_mouse_button`, `HeadlessSim::mouse_virtual` (sets 1:1 `mouse_window` and `mouse_world`), `HeadlessSim::tap_key`, `HeadlessSim::hold_key`.
- Direct world access & metadata: `HeadlessSim::world_ctx()`, `HeadlessSim::state_hash()` (matches `Engine::state_hash`), and (with `aseprite`) `HeadlessSim::load_sheet_metadata(name, path, opts)` to register sheet frames, **Tag**s, slices, panels, and frame events with placeholder `Sprite` IDs.
- Luau helpers (under `lua` feature): `HeadlessSim::with_scripts`, `HeadlessSim::spawn_scripted`, `HeadlessSim::attach_script`, `HeadlessSim::attach_solid_script`.

Run pure-CPU suites on GPU-less runners or CI with:

```bash
VOIDLITH_NO_GPU=1 cargo test
```

Under `VOIDLITH_NO_GPU=1`, `Gpu::headless` returns an explicit error instead of probing adapters, so `HeadlessGame::new` fails there. Begin each GPU test with `skip_without_gpu()`:

```rust
if voidlith::headless::skip_without_gpu() {
    return;
}
```

Under that variable `cargo test` shows `SKIPPED <test> (<file>:<line>): it needs a GPU and VOIDLITH_NO_GPU is set` and counts the test as passed.

## Tier 2: Full GPU `HeadlessGame` with `GfxConfig::headless_test`

Use `HeadlessGame` (`voidlith::headless::HeadlessGame`) to exercise your complete `Game` struct, `Renderer`, shaders, **Level** transitions, palettes, and HUD offscreen without opening a window. Always size tests with `GfxConfig::headless_test((w, h))` so parallel tests boot fast and use minimal VRAM (512 sprites, 1,024 particles, 32 lights, one 512×512 atlas page, guard 8):

```rust
use voidlith::engine::Config;
use voidlith::gfx::GfxConfig;
use voidlith::headless::{HeadlessGame, assert_not_blank, skip_without_gpu};
use voidlith::input::{Key, MouseButton};
use glam::Vec2;

#[test]
fn smoke_test_renders_and_moves_player() {
    if skip_without_gpu() {
        return;
    }
    let mut cfg = Config::new("smoke");
    cfg.gfx = GfxConfig::headless_test((320, 180));

    let mut game = HeadlessGame::new(&cfg, 2, |ctx| MyGame::boot(ctx)).expect("headless GPU");
    game.step_ticks(5);
    game.tap_key(Key::Space);
    game.hold_key(Key::D, 20);
    game.move_mouse(Vec2::new(160.0, 90.0));
    game.click_mouse(Vec2::new(160.0, 90.0), MouseButton::Left);

    assert!(game.step_until(60, |e| e.sim.time.tick >= 30));
    game.engine.assert_no_errors().unwrap();

    let (w, h, rgba) = game.read_output();
    assert_not_blank(w, h, &rgba).unwrap();
}
```

### `HeadlessGame` driver helpers

- Construction: `HeadlessGame::new(&cfg, scale, init)` (silent audio), `HeadlessGame::with_audio(&cfg, scale, audio, init)` (pass `Audio::offline` to assert synthesized audio output), or `HeadlessGame::without_gpu(&cfg, scale, init)` (no GPU, no pixels).
- Stepping: `HeadlessGame::step`, `HeadlessGame::step_ticks(n)`, `HeadlessGame::step_until(max_ticks, |engine| ...)`, `HeadlessGame::render()` (redraws without advancing ticks, e.g. after restoring a snapshot).
- Input:
  - `HeadlessGame::tap_key(key)` — presses `key`, steps 1 tick (`key_pressed` + `key_down`), then releases (next tick sees `key_released`).
  - `HeadlessGame::hold_key(key, ticks)` — holds `key` for `ticks` stepped frames, then releases.
  - `HeadlessGame::move_mouse(pos)` — sets cursor in output/window pixels matching **Player Output** dimensions (does not step).
  - `HeadlessGame::click_mouse(pos, button)` — moves cursor, presses `button`, steps 1 tick, then releases.
- Standalone renderer tests without a `Game`: use `Headless::new(GfxConfig::headless_test((320, 180)), 2)` with `Headless::render`, `Headless::read_output`, `Headless::save_final`, `Headless::save_output`, and `Headless::save_buffers`.

## Automated windowed captures (environment variables)

When running a real game binary (`voidlith::run`) in automated scripts or visual spot-checks, control duration and screenshots with environment variables:

| Env var | Behavior |
| --- | --- |
| `VOIDLITH_FRAMES=N` | Runs exactly `N` displayed frames and exits cleanly |
| `VOIDLITH_SCREENSHOT=out.png` | Saves the HUD-less **Virtual Frame** on the final frame |
| `VOIDLITH_OUTPUT_SCREENSHOT=hud.png` | Saves the upscaled **Player Output** (with HUD and active debug layer) on the final frame |
| `VOIDLITH_KEEP_KEYS=1` | Keeps held keys across focus loss when external automation drives the window |

Example capturing both views in one automated run:

```bash
VOIDLITH_FRAMES=120 \
VOIDLITH_SCREENSHOT=target/virtual.png \
VOIDLITH_OUTPUT_SCREENSHOT=target/output.png \
cargo run --release
```
