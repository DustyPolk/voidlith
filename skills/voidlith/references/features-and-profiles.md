# Cargo feature presets and build profiles

## Additive presets

Use `default-features = false` with one of the composite presets to drop unused backends or C++ Luau without listing GPU/windowing flags manually:

| Preset | Includes | Intended use |
| --- | --- | --- |
| `game-2d` | `platform-desktop`, `tiled`, `gfx-world-mirrors` (draws a map's tiles), `aseprite`, `audio`, `ogg`, `tuning`, `save`, `sim-world`, `sim-actors`, `debug-overlay` | Standard Rust-first 2D desktop game (no C++ Luau build cost) |
| `platform-desktop` | `platform-headless`, `winit-wayland`, `winit-x11`, `winit-wayland-csd` | Minimal windowed game with custom feature selection |
| `platform-headless` | `wgpu-vulkan`, `wgpu-gles`, `wgpu-dx12`, `wgpu-metal`, `wgpu-wgsl` | Headless GPU runner (`HeadlessGame`) and tools without `winit` |
| `default` | Every backend, `lua`, `gamepad`, `audio`, `ogg`, `tiled`, `aseprite`, `tuning`, `save`, `clips`, `bugs`, `rewind`, `sim-*`, `foresight`, all `gfx-*` passes, `debug-overlay` | Full engine feature set |

When compiled with `platform-headless` (no `winit` feature), calling `voidlith::run` returns a descriptive error directing you to `platform-desktop` or `HeadlessGame`.

## Opt-in feature table

Add individual features on top of `game-2d` or `platform-desktop` only when the game uses them:

| Category | Features | Notes |
| --- | --- | --- |
| Simulation | `sim-world`, `sim-actors`, `sim-weather`, `foresight`, `rewind` | `sim-actors` implies `sim-world`; `foresight` implies `sim-world` |
| Content & IO | `tiled`, `aseprite`, `audio`, `ogg`, `gamepad`, `tuning` | `tiled` implies `sim-world`; without `ogg`, WAV still loads |
| Persistence & capture | `save`, `clips`, `bugs` | `clips` and `bugs` both imply `save` |
| Scripting | `lua` | Pulls in `mlua` (Luau JIT) + `sim-world`, `sim-actors`, `sim-weather` |
| Debug | `debug-overlay` | Implies `tuning` and `gfx-inspect`; compiles Pass 15 debug rect/text layer |
| Optional GPU passes | `gfx-gi`, `gfx-fluid`, `gfx-water`, `gfx-fog`, `gfx-volumetrics`, `gfx-trails`, `gfx-feedback`, `gfx-world-mirrors`, `gfx-custom-shaders`, `gfx-inspect`, `gfx-hot-reload`, `gfx-palette-regions` | Each disabled pass collapses to a zero-sized no-op and omits its WGSL shader |
| Shipping SPIR-V | `gfx-precompiled-spirv` | Not in `default`; precompiles shaders for lean Vulkan shipping builds |
| Fast dev compiles | `dynamic-linking` | Not in `default` or any preset; links the engine as a shared library (`libvoidlith_dylib`) for sub-second incremental rebuilds. Native dev only (pass on CLI, never commit in `Cargo.toml`; refused by `voidlith package` and `voidlith web`) |
| Backends | `wgpu-vulkan`, `wgpu-gles`, `wgpu-dx12`, `wgpu-metal`, `wgpu-webgpu`, `wgpu-wgsl`, `winit-wayland`, `winit-x11`, `winit-wayland-csd` | Omit `winit-wayland-csd` on Linux to drop software CSD rasterizer deps |

For a game using `game-2d` that also wants GI, water, and rewind:

```toml
voidlith = { git = "https://github.com/DustyPolk/voidlith", default-features = false, features = ["game-2d", "rewind", "gfx-gi", "gfx-water"] }
```

## Required game workspace profiles

Cargo never inherits `[profile.*]` settings from dependency crates. Include these in the game's root `Cargo.toml`:

```toml
[profile.dev]
opt-level = 1

[profile.dev.package."*"]
opt-level = 3
debug = "line-tables-only"

# Fast-compile dev profile; pair with `--features voidlith/dynamic-linking`:
#   cargo run --profile dev-fast --features voidlith/dynamic-linking
[profile.dev-fast]
inherits = "dev"
opt-level = 0
debug = "line-tables-only"

[profile.dev-fast.package."*"]
opt-level = 3
debug = "line-tables-only"

[profile.release]
lto = "thin"
```

- `opt-level = 3` and `debug = "line-tables-only"` on dependencies keep CPU terrain/pixel simulation and `wgpu` fast during debug runs while stripping hundreds of MiB of DWARF debug info from dependency crates.
- Pair `--profile dev-fast` with `--features voidlith/dynamic-linking` for Bevy-style sub-second incremental rebuilds (`cargo run --profile dev-fast --features voidlith/dynamic-linking`). Pass `dynamic-linking` on the command line rather than committing it in `Cargo.toml` (`voidlith package` and `voidlith web` refuse it so shipping builds stay statically linked).
- `lto = "thin"` improves sprite recording throughput in release builds without regressing `light_at` (avoid setting `codegen-units = 1` on `[profile.release]`).
- For size-constrained shipping builds, use a separate profile (`opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`).

## GPU buffer sizing (`GfxConfig`)

`GfxConfig::default()` preallocates stress-benchmark capacities at 1920×1080 (262,144 sprites, 262,144 particles, 1,024 lights, two 4096×4096 atlas pages, `Settings::default()`). `GfxConfig::pixel_art()` keeps those capacities at 320×180 with two 2048×2048 atlas pages and `Settings::pixel_art()`. For single-screen or moderate 2D pixel-art games, start from `GfxConfig::compact()` (320×180, 2,048 sprites, 4,096 particles, 64 lights, one 2048×2048 atlas page, `Settings::pixel_art()`) and raise only the capacities you exceed; for parallel headless tests, use `GfxConfig::headless_test((w, h))`. Monitor overflows with `Renderer::dropped` and `Renderer::light_tile_overflow`.
