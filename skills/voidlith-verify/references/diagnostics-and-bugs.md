# Unified diagnostics, `scene_summary`, `voidlith inspect`, and **Bug Report** replay

Inspect engine health and structured world state directly instead of guessing from pixels.

## Unified non-destructive diagnostics (`Engine::diagnostics`)

`Engine::diagnostics()` snapshots all seven runtime error sinks without draining any subsystem's own `errors()` / `take_errors()` queue:

```rust
// Fail fast in any test whenever any asset, script, tuning, shader, audio, Foresight, input, or prefs error occurred
game.engine.assert_no_errors().unwrap();

// Or inspect individual sinks structurally
let report = game.engine.diagnostics();
assert!(report.is_empty());
assert_eq!(report.total_errors(), 0);
let flat: Vec<String> = game.engine.all_errors(); // tagged [asset], [script], [tuning], [shader], [audio], [foresight], [input], [prefs]
```

`DiagnosticReport` fields (always present regardless of Cargo features; disabled sinks stay empty/`None`):

- `DiagnosticReport::asset_errors` (`Assets::errors`)
- `DiagnosticReport::script_errors` (`Scripts::errors`, when `lua` is enabled)
- `DiagnosticReport::tuning_errors` (`Tuning::errors`, when `tuning` is enabled)
- `DiagnosticReport::shader_errors` (`Renderer::shader_errors`, when `gfx-custom-shaders` is enabled)
- `DiagnosticReport::audio_errors` (sound settings that cannot take effect, such as `hearing.around` with the walk map off, when `audio` and `sim-world` are enabled)
- `DiagnosticReport::foresight_error` (`Engine::foresight_error`, when `foresight` is enabled)
- `DiagnosticReport::input_error` (`InputLog::error` of the shared input log: it is full, or its typed text was cut)
- `DiagnosticReport::prefs_errors` (**Player Prefs** load/parse/save diagnostics)
- Methods: `DiagnosticReport::is_empty`, `DiagnosticReport::total_errors`, `DiagnosticReport::all_errors`, `Display`, and (under `save`) `DiagnosticReport::to_json`.

## Structured scene summary (`Engine::scene_summary`)

Use `Engine::scene_summary()` to inspect or snapshot live gameplay state in human-readable text or JSON:

```rust
let summary = game.engine.scene_summary();
println!("{summary}");
#[cfg(feature = "save")]
let json = summary.to_json().unwrap();
```

`SceneSummary` captures:

- `SceneSummary::tick`, `SceneSummary::played_ticks`, `SceneSummary::state_hash`
- `SceneSummary::level` (active **Level** path if entered)
- `SceneSummary::camera` (`CameraSummary`: `center`, `viewport`, `zoom`)
- `SceneSummary::actors` (`Vec<ActorSummary>`: `id`, `pos`, `vel`, `active_tag`, `tags`)
- `SceneSummary::solids` (`Vec<SolidSummary>`: `id`, `pos`, `size`, `vel`, `fragment`)
- `SceneSummary::light_count`, `SceneSummary::error_count`

Use `SceneSummary` in assertions (e.g. actor reached target position, active animation **Tag** switched to `"jump"`, **Level** transitioned, zero errors) and print it on failure to debug in one run.

## Offline validation and container inspection (`voidlith` CLI)

### Batch asset check

```bash
voidlith check --json
voidlith check assets/
```

Catches broken Tiled maps/tilesets/worlds, invalid PNGs or **Sidecar**s, bad palettes, malformed tuning JSON, invalid WGSL shaders, and (when built with `--features lua`) Luau syntax errors before compiling or booting the game.

### Inspecting `.vlbug` **Bug Report**s and `.vlsave` **World Save**s

```bash
# Inspect any .vlbug or .vlsave without compiling or launching a GPU
voidlith inspect bugs/bug-001.vlbug
voidlith inspect bugs/bug-001.vlbug --json
voidlith inspect saves/slot1.vlsave --json
```

`voidlith inspect` (backed by pure-CPU `voidlith::save::inspect_save_file` / `inspect_save_bytes` returning `SaveInspection`) prints:

- File kind (`SaveKind`), format version, game version, flags (`gpu`, `game_state`, `bug_report`), CRC32, and compressed/decompressed sizes.
- Clocks (`tick`, `played`, `world_ticks`, `tick_rate`), RNG state, active **Level** and entry point, actor/light/solid/tilemap/terrain counts.
- Section table (`META`, `GAME`, `INPT`, `DIAG`, etc.).
- For `.vlbug` files: `InputLogSummary` tick range and `BugDiagnostics` (engine/game versions, OS/arch, GPU adapter, checkpoint/trigger clocks, and captured subsystem errors).

## Capturing and replaying `.vlbug` **Bug Report**s (feature `bugs`)

A **Bug Report** (`.vlbug`) bundles a rolling **World Save** checkpoint, the trailing `InputLog` leading to the trigger tick, and `BugDiagnostics` for exact deterministic reproduction.

### Enabling capture in a game

```rust
let mut cfg = Config::new("my-game");
cfg.bug_seconds = 15; // rolling checkpoint window (0 = off, zero per-frame cost)
```

- At runtime, press `F4` (`BugKeys::save`), call `Engine::keep_bugs(seconds)`, queue `Ctx::save_bug_report()` / `Ctx::save_bug_report_to(path)` inside `Game::update`, or call `Engine::save_bug_report(path)` / `Engine::save_bug_report_auto()` directly.
- Direct calls still succeed when rolling checkpoints are off by capturing an immediate **World Save** snapshot.
- **A panic leaves a report.** With the `bugs` feature, a desktop game that panics writes the next `bugs/bug-NNN.vlbug` before it exits, and stderr names it. A game run from its source folder (`assets/` and `Cargo.toml`) writes it there; a packaged game writes it under the player's folder (`$XDG_DATA_HOME/<game>/bugs/`, else `$HOME/.local/share/<game>/bugs/` on Linux), and with no player folder it saves none and prints one line. `voidlith inspect` prints the panic and where it happened (`BugDiagnostics::panic`). With `Config::bugs(seconds)` on, the report's input runs through the tick that panicked, so replaying it panics again at that tick: catch it in a test with `std::panic::catch_unwind` around `replay_bug_report`, fix the bug, then assert the replay reaches `trigger_played`. Without rolling checkpoints the report holds only the world as the panic left it. It needs the default `panic = "unwind"`.

### Deterministic regression replay in tests

Turn any player-reported `.vlbug` into an automated headless regression test:

```rust
use voidlith::engine::bugs::BugReport;
use voidlith::engine::Config;
use voidlith::gfx::GfxConfig;
use voidlith::headless::HeadlessGame;

#[test]
fn replay_bug_001() {
    let report = BugReport::load("bugs/bug-001.vlbug").expect("valid .vlbug");
    let mut cfg = Config::new("repro");
    cfg.gfx = GfxConfig::headless_test((320, 180));

    let mut game = HeadlessGame::new(&cfg, 1, |ctx| MyGame::boot(ctx)).unwrap();
    let final_played = game.engine.replay_bug_report(&report).unwrap();
    assert_eq!(final_played, report.diagnostics.trigger_played);
    game.engine.assert_no_errors().unwrap();
}
```

- `Engine::load_bug_report(&report)` loads the embedded checkpoint atomically and queues the trailing `InputLog` for step-by-step playback (auto-pausing at `BugDiagnostics::trigger_played` when time controls are active).
- `Engine::replay_bug_report(&report)` loads and synchronously runs every trailing tick up to `BugDiagnostics::trigger_played`, returning the final `Time::played` tick.
- Pass `Config::bug_report = Some(BugReport::load(path)?)` to replay a `.vlbug` visually inside a normal windowed run.
