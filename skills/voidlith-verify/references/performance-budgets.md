# Release performance budgets and GPU pass timing

## Release-mode timing discipline

Always measure CPU frame budgets, simulation throughput, and GPU pass timings with `--release` (debug builds include overflow checks, unoptimized game code, and enabled `HotReload` polling):

```bash
cargo test --release -- --nocapture
cargo run --release
```

Ensure the game workspace's root `Cargo.toml` sets `[profile.release] lto = "thin"` (and fast dev profiles `[profile.dev] opt-level = 1` with `[profile.dev.package."*"] opt-level = 3`).

## CPU frame timing (`Engine::stats`)

`Engine::stats` (`Stats`) tracks smoothed frame timings and exact 1,024-frame rolling windows (`TimeRing`, zero heap allocation):

- Smoothed figures (for HUD/logs): `Stats::frame_ms`, `Stats::update_ms`, `Stats::draw_ms`.
- Exact percentile rings (`TimeRing::spread` -> `Spread { p50, p99, max }`):
  - `Stats::frames.spread()` — real wall time between displayed frames.
  - `Stats::updates.spread()` — total fixed-tick update time per displayed frame.
  - `Stats::draws.spread()` — `Game::draw` + GPU submission time per displayed frame.
- Startup breakdown: `Stats::boot` (`Boot::total_ms()`).

```rust
let upd = game.engine.stats.updates.spread();
let drw = game.engine.stats.draws.spread();
assert!(upd.p99 < 4.0, "update p99 regressed: {:.2} ms (max {:.2} ms)", upd.p99, upd.max);
assert!(drw.p99 < 4.0, "draw p99 regressed: {:.2} ms (max {:.2} ms)", drw.p99, drw.max);
```

Check `p99` and `max`, not only `p50` or smoothed averages—smoothed numbers hide single-frame allocation spikes and terrain rebuild stalls.

## GPU per-pass timing (`Renderer::gpu_times`)

Enable GPU timestamp queries without needing the debug overlay by setting `Settings::gpu_timings = true`, warm up a few frames, reset the counters, run the measured window, flush pending readbacks, and inspect `Renderer::gpu_times` (`GpuTimer`):

```rust
game.engine.renderer.settings.gpu_timings = true;
game.step_ticks(16); // warm up pipelines and query ring
game.engine.renderer.gpu_times.reset();

game.step_ticks(60);
game.engine.renderer.flush_gpu_times();

let timer = &game.engine.renderer.gpu_times;
if timer.supported() {
    println!("GPU mean total: {:.3} ms ({} frames)", timer.mean_total_ms(), timer.frames());
    for pass in timer.passes().iter().filter(|p| p.mean_ms > 0.0) {
        println!("  {:20} {:.3} ms (smoothed {:.3} ms)", pass.name, pass.mean_ms, pass.ms);
    }
}
```

- `GpuTimer::supported()` returns `false` on adapters without timestamp queries; guard assertions accordingly so CI software adapters pass cleanly.
- `GpuTimer::total_ms()` returns smoothed total pass time; `GpuTimer::mean_total_ms()` returns the mean since `GpuTimer::reset()`.
- Every disabled or inactive **Optional Pass** (`gfx-gi`, `gfx-fluid`, `gfx-water`, `gfx-fog`, `gfx-volumetrics`, `gfx-trails`, `gfx-feedback`, `gfx-palette-regions`, `gfx-custom-shaders`) stays at `0.000 ms` until used.

## Capacity and overflow checks

Silent buffer drops corrupt visuals or gameplay without returning `Err`. Assert zero overflows in stress and soak tests:

| Counter | What overflowed | Fix |
| --- | --- | --- |
| `Renderer::dropped()` | Sprite, overlay, debug, particle, primitive, or light ring capacity exceeded | Raise the specific capacity on `GfxConfig` (`GfxConfig::max_sprites`, `GfxConfig::max_particles`, `GfxConfig::max_lights`, etc.) |
| `Renderer::light_tile_overflow()` | More lights overlapped one light-culling tile than its per-tile slot limit | Reduce overlapping light radii or count in that screen tile |
| `Actors::dropped_broadcasts()` | Actor hook broadcast queue saturated in one tick | Reduce broadcast fan-out or drain promptly |
| `Actors::dropped_sensed()` | Sense event ring saturated in one tick | Narrow sensor ranges or actor density |
| `Actors::dropped_splashes()` | **Terrain Liquid** **Splash** event buffer saturated | Reduce simultaneous splashers |
| `MovingSolids::dropped_crushes()` | **Crush** report buffer saturated | Handle crush events each tick |

## Sizing `GfxConfig` for the workload

| Workload | Recommended `GfxConfig` |
| --- | --- |
| Headless unit & integration tests | `GfxConfig::headless_test((320, 180))` — compact buffers, 512×512 atlas, fast parallel boot |
| Single-screen or moderate 2D game | `GfxConfig::compact()` — 2,048 sprites, 4,096 particles, 64 lights, one 2048×2048 atlas page |
| Large stress scene / high sprite counts | `GfxConfig::default()` or start from `compact()` and raise only the capacities you exceed |
