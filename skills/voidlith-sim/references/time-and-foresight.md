# **Foresight**, rewind, echoes, and time bubbles

## **Foresight** (feature `foresight`)

**Foresight** shows a film of how the frozen world (`World`: terrain, materials, **Fragment**s, **Moving Solid**s, **Wave Field**) would play out if a given action happened right now—leaving the real world untouched until the player commits.

### Core contract

1. **Hold the world**: call `ctx.time.pause_world(true)` while aiming.
2. **Define a plain `Action` function**: `fn(&mut WorldSlot, &V, &Tuning)`—zero closures, zero captured state, deterministic from `(world, value, tuning)` alone. Define it once as a non-generic function so its function pointer stays stable.
3. **Ask every held tick**: call `ctx.foresee(my_action, quantized_value, Playback::ticks(180))`.
   - Quantize `value` (e.g. integer aim coordinates; never `NaN`) so `PartialEq` stays equal while the aim rests—otherwise the rest timer (`Playback::rest`, default `8` ticks) keeps resetting and the film never starts.
   - `Playback` defaults: `ticks = DEFAULT_TICKS` (`210`, max `MAX_TICKS = 300`), `speed = 3` (max `MAX_SPEED = 8`), `rest = 8`, `end = End::Loop { hold: 16, gap: 10 }` (or `End::Stay`), `present: Option<PaletteId>` (optional cold palette slot for unchanged pixels).
4. **Commit on release**: in a tick that is still held, call `ctx.commit_foresight(my_action, quantized_value)` and lift the hold (`ctx.time.pause_world(false)`).
   - **Foresight** is display-only: nothing on `Ctx` reads the film, and with the `foresight` feature compiled out, `Ctx::foresee` is a no-op while `Ctx::commit_foresight` still executes `my_action` identically.
   - **Keep commit parity exact**: beside `commit_foresight`, only run world-preserving feedback (`ctx.fx.shake`, `ctx.fx.flash`, `ctx.audio.play`, GPU particles, `ctx.time.hitstop`). Put any terrain carve, **Wave Impulse**, or **Moving Solid** mutation inside `my_action` itself (avoid `Ctx::impact` outside the action because `impact` emits a **Wave Impulse** into `World::waves`).

## Gameplay rewind and echoes (feature `rewind`)

Enable the rewind ring with `Config::rewind_ticks(n)` (or `Engine::keep_rewind(n)`):

- **Instant jump back**: call `ctx.time.rewind(ticks)` inside `Game::update` (query available history with `ctx.time.rewind_range()`). Immediately after restoring the older snapshot, the engine calls `Game::rewound(&mut self, before: &Self)` so you can carry forward state that survives rewind (remaining rewind charges, recorded echo tracks, HUD counters).
- **Held scrub rewind**: call `ctx.time.rewinding(true)` and optionally `ctx.time.set_rewind_speed(1..=4)` (`REWIND_SPEED_RANGE`). While active, the engine calls `Game::while_rewinding(&mut self, ctx: &mut Ctx)` instead of `update` each tick; call `ctx.time.rewinding(false)` when the player releases the button so gameplay resumes cleanly from that exact tick.
- **Echoes** (`MAX_ECHOES = 32`):
  1. Enable input history with `ctx.input.keep_history(ticks)` at boot.
  2. Before or inside `Game::rewound`, slice the recorded play window with `ctx.input.track(from_played, to_played)` → `InputTrack`.
  3. Spawn an echo actor and attach the track via `ctx.actors.set_input(echo_id, track)` (or `Actors::set_input_next_tick`). Query an echo's per-tick input frame with `Actors::input(echo_id)` and iterate active echoes with `Actors::echoes()`.
- **Global time feel**: use `ctx.time.hitstop(ticks)` for crisp impact freeze frames and `ctx.time.set_scale(scale)` (`TIME_SCALE_RANGE = 0.05..=4.0`) for global slow-motion or speed-up.

## Time bubbles (`Bubbles`)

Up to `MAX_BUBBLES = 16` localized regions can speed up, slow down, or freeze time (`BUBBLE_RATE_RANGE = 0.0..=4.0`) across `Actors` (`ActorTime`), `Terrain` materials, `MovingSolids`, `WaveField`, `PushField`, `WaterSurface`, `Rope`, `Footsteps`, particles, and spatial audio pitch:

```rust
ctx.time.bubble(1, BubbleShape::circle(center, 48.0), 0.25); // 25% speed bubble
ctx.time.bubble_visual(1, BubbleVisual { ..Default::default() });
ctx.time.bubble_palette(1, cold_palette_id); // optional alternate palette inside bubble
```

- Remove with `ctx.time.pop_bubble(id)` (`BubbleShape::rect(a, b)` is also supported).
- Query the combined local time rate at any world position with `ctx.time.rate_at(pos)` or `Bubbles::rate_at(pos)`.
- Actors accumulate fractional steps automatically in `Actor::time` (`ActorTime`); inside a `0.0` bubble an actor freezes, and inside a `2.0` bubble it takes two steps per tick (up to `MAX_SPEED = 16.0`).
