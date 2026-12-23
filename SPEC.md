# voidlith: design specification

This document records the design, the contracts and the limits of the voidlith engine. A change to any of them updates this file in the same commit.

## 1. What this is

voidlith is a Rust library for 2D pixel-art games. A game implements one trait, `Game`, and calls `run`. There is no editor.

The world is drawn into a small image, for example 320×180, and scaled up at the end. That is about 58,000 pixels, so techniques too costly at window resolution (ray-marched shadows, global illumination, fluid, an exact palette search for every pixel) are affordable. Effects are computed at that resolution and snapped to the game's palette, so they look like part of the art.

### 1.1 Goals

- **Speed.** An opaque sprite costs the CPU one 16-byte write, draw calls grow with passes and not with sprites, and a warm frame allocates nothing.
- **Effects that compose**, all on one pixel grid and one palette unless the game asks otherwise.
- **A library, not a framework.** The game owns its data; no entity system or scene graph is forced on it.
- **Fast iteration.** Art, palettes, maps, shaders and scripts reload while the game runs.
- **Scriptable behaviour** in Lua, optional.

### 1.2 Non-goals

- An editor with its own level format, or visual scripting. Levels are Tiled files (8.8). The in-game Object Editor (18.7) and Sheet Editor (18.8) write existing formats.
- 3D, skeletal animation and vector graphics.
- Mixing sprite resolutions in one scene.
- General rigid-body physics: no rotation, joints, stacking solver, bounce or friction. Moving Solids move by whole pixels and never turn (15.3).
- Hardware below the WebGPU class, such as WebGL2, and networking.
- The same rendered bits on every GPU. The simulation is deterministic; pictures are compared with a tolerance.

## 2. Design rules

Code comments cite these rules by number.

| Rule | Statement |
| --- | --- |
| R1 | All world rendering happens at the internal low resolution. Only the final upscale, the optional screen filters (9.12) and the debug layer (18.4) run at window resolution. |
| R2 | The last world pass is the quantizer. When a palette is set, its output holds only palette colours, mixed by the chosen dither pattern. |
| R3 | Offsets are whole pixels. Distortion, raster shifts and snapped sprite positions are rounded before sampling. Smooth motion comes only from the sub-pixel camera in the upscale. |
| R4 | The frame path makes no heap allocation once warm. `tests/no_alloc.rs` enforces it (19.3). |
| R5 | The CPU cost of an opaque sprite is constant and tiny: one instance write, no sort, no draw call of its own. |
| R6 | GPU objects are created at start-up, when an asset changes or when a feature is first used, never per frame. |
| R7 | The simulation runs at a fixed tick and never reads back from the GPU. What is drawn depends on the simulation, never the reverse. |
| R8 | Each feature states its cost at the reference resolutions (19.1). |
| R9 | Every expensive stage is optional and costs nothing when off. |
| R10 | A failure during development never crashes the game. A bad shader, sprite or script leaves the last good version in place and shows the error on screen. |

R7 has one exception. A World Save may read back GPU particles, paint layers and fluid, once on `Engine::save_world` or asynchronously for rolling clip and bug checkpoints (`Renderer::begin_gpu_save`, `Renderer::poll_gpu_save`). They are opaque visual payloads: the CPU simulation and `StateHash` never look inside them (`docs/adr/0004-world-save-gpu-readback-and-hybrid-format.md`).

## 3. Platforms and dependencies

### 3.1 Targets

| Platform | Graphics API |
| --- | --- |
| Linux | Vulkan |
| Windows | Vulkan, DX12 |
| macOS | Metal |
| Web | WebGPU |

The GPU baseline is core WebGPU: compute shaders, storage buffers, eight colour attachments and renderable `rgba16float`. Full-screen simulation stages are fragment passes, to stay clear of storage-texture limits; only particles use compute. `r32float` cannot be filtered on every device, so filtered single-channel data uses `r16float`. Timestamp queries are used where the device has them.

**Web.** `voidlith web` builds a game crate for `wasm32-unknown-unknown`, runs wasm-bindgen, packs `assets/` and any `--include` folder into `assets.pack`, and writes a page; `scripts/build-web.sh` does it for the engine's examples. Lua on the web needs `WASI_SDK_PATH` to name WASI SDK 34. In a browser the simulation starts no helper threads, panics go to the console, and sound uses Web Audio.

**Window.** `Config::window` chooses the starting `WindowMode`: `Windowed` (the default) or `Fullscreen`. `Config::fullscreen_key` is the chord that switches between them, Alt+Enter by default. The engine keeps that key press from the game; `None` leaves the chord to the game. `Config::vsync` is on by default.

A running game changes them through `ctx.window()`, a `WindowState`. Mode requests go to the window one at a time. If it has not answered after 2 seconds, the mode it shows counts as its answer. A change the window makes by itself, such as a compositor key, becomes the mode asked for. A browser always waits for the display's refresh, so vsync has no effect there.

### 3.2 Dependencies

The main crates are `wgpu` 30 (whose `noop` backend serves tests that need no GPU), `winit` 0.30, `glam` 0.34, `png` 0.18 and `asefile` 0.3 for art, `serde_json`, `roxmltree`, `flate2` and `ruzstd` for data files, `notify` 9, `mlua` 0.12 (`luau-jit` on the desktop, `luau` on the web), `gilrs` 0.11 for gamepads, and `cpal` 0.18 with `lewton` for sound. On Linux `gilrs` needs libudev and `cpal` the ALSA development files.

`asefile` refuses tags that play in reversed ping-pong order, so the loader reads tag directions itself (17.1).

A new dependency needs a reason in its commit. Two hundred lines of our own beat a crate with a large tree.

### 3.3 Cargo features

Features are on by default except the two named below. A smaller build turns the defaults off and names what it needs, or uses a preset.

| Feature | What it adds |
| --- | --- |
| `wgpu-*`, `winit-*` | Graphics backends, the WGSL front end, window systems |
| `lua` | Scripting; implies `sim-world`, `sim-actors`, `sim-weather` |
| `gamepad`, `audio`, `ogg` | Gamepads, the sound device (the mixer is always built), Ogg decoding |
| `tiled`, `aseprite` | Tiled levels, Aseprite files |
| `tuning` | Tuned values (18.4); without it every `tune` call returns its default |
| `save`, `clips`, `bugs`, `rewind` | World Saves, clips, bug reports, the rewind ring; `clips` and `bugs` imply `save` |
| `sim-world`, `sim-actors`, `sim-weather` | Parts of the simulation |
| `foresight` | Foresight (6); without it `Ctx::foresee` does nothing and `Ctx::commit_foresight` still runs the action |
| `gfx-*` | One renderer pass each, such as `gfx-gi`, `gfx-fluid`, `gfx-water`; one left out becomes a zero-size stand-in and its WGSL is not built in |
| `debug-overlay` | The debug layer (18); implies `tuning` and `gfx-inspect` |
| `hot-reload-notices` | File-system notices; without them files are polled |

Two features are off by default. `gfx-precompiled-spirv` compiles the engine's shaders to SPIR-V at build time for Vulkan devices that accept them, and falls back to WGSL. `dynamic-linking` links the engine as a shared library for faster development builds, best with `--profile dev-fast`. It is an error on wasm, and `voidlith package` and `voidlith web` refuse it.

Presets: `platform-headless` has the desktop graphics backends and no window, so `run` returns an error; `platform-desktop` adds the window systems; `game-2d` is a desktop game without Lua.

Hot reload is switched at run time by `HotReload::enabled`, on by default in debug builds.

### 3.4 Versions and releases

A release is a git tag `v<version>` on a commit whose workspace version is exactly that version. Between releases `main` carries the next version with `-dev`, such as `0.2.0-dev`.

`voidlith new` depends on the tag of its own version, so a new game stays on that release until its author changes the tag. A `-dev` build of the CLI has no tag and writes a dependency that follows `main`, which matches the code it was built from. `--path` uses a local checkout instead.

## 4. Repository layout

```text
src/lib.rs               the `voidlith` crate: re-exports voidlith-internal
crates/
  voidlith-sim/          CPU simulation, asset decoding, Tiled, world, actors
  voidlith-gfx/          the wgpu renderer
  voidlith-sound/        WAV and Ogg decoding
  voidlith-internal/     the runtime: loop, engine, audio, scripts, saves, tools
  voidlith-dylib/        the shared library behind `dynamic-linking`
  voidlith-cli/          the `voidlith` command, which needs no GPU
shaders/                 the engine's WGSL
examples/                game.rs, scripted.rs, showcase.rs, hourglass/, topdown/
assets/                  files the examples and tests load
tests/                   integration tests, with golden pictures in golden/
docs/adr/                decision records
docs/media/              the README's video
scripts/                 checks, test runners, web build
skills/                  instructions for coding agents that build games
web/index.html           the page used by the web build
SPEC.md, GLOSSARY.md, README.md, AGENTS.md
```

Dependencies point one way:

```text
voidlith -> voidlith-internal -> voidlith-gfx -> voidlith-sim
                             \-> voidlith-sound
voidlith-cli -> voidlith-sim, voidlith-sound
```

`voidlith-sim` depends on no graphics, window, audio-device, gamepad or Lua crate. Gameplay code and tests can run a world with no device. The runtime erases the game's type early, so the heavy code compiles once and not in each game.

`node scripts/check.mjs` runs every check. `scripts/doc-refs.mjs` fails when a doc comment or this file names an item or path the code no longer has.

## 5. Public API

### 5.1 Shape

```rust
use voidlith::prelude::*;

#[derive(Clone)]
struct Demo {
    hero: Sprite,
    prev: Vec2,
    pos: Vec2,
}

impl Demo {
    fn init(ctx: &mut Ctx) -> Demo {
        ctx.gfx.settings.lighting = true;
        ctx.input.bind_axis("move_x", Key::A, Key::D);
        let hero = ctx.assets.load_png(ctx.gfx, "assets/hero.png", Pivot::BottomCenter).expect("hero");
        let pos = Vec2::new(160.0, 90.0);
        Demo { hero, prev: pos, pos }
    }
}

impl Game for Demo {
    fn update(&mut self, ctx: &mut Ctx) {
        self.prev = self.pos;
        self.pos.x += ctx.input.value("move_x") * 1.5;
        if ctx.input.key_pressed(Key::Space) {
            ctx.impact(Impact::at(self.pos));
        }
    }

    fn draw(&self, frame: &mut Frame) {
        let pos = self.prev.lerp(self.pos, frame.alpha());
        frame.camera(pos);
        frame.sprite(self.hero, pos).layer(10);
        frame.light(Light::point(pos, 96.0).color(Color::hex(0xffd28a)));
    }
}

fn main() -> Result<(), String> {
    run(Config::new("Demo").pixel_art(320, 180), Demo::init)
}
```

`update` runs once a tick. `draw` runs once a displayed frame, takes `&self`, and only records what to show.

### 5.2 Types

`Game` requires `update` and `draw`. With the matching features it also has defaulted hooks: `rewound`, `while_rewinding`, `map_reloaded`, `level_entered`, `save_state` and `load_state`. With `rewind` on, a game must be `Clone`.

`Ctx` is what a game may touch in its constructor and in `update`. It dereferences to `SimState`, so `ctx.world`, `ctx.actors`, `ctx.lights`, `ctx.weather`, `ctx.wind`, `ctx.time`, `ctx.fx` and `ctx.rng` work directly. Beside those it holds `gfx`, `input`, `assets`, `arena`, `audio`, `tuning`, `hot_reload` and `scripts`. To borrow two parts of the state at once, go through `ctx.sim`.

`Frame` records one picture. `Sprite` is a `Copy` 16-bit id. A layer is a plain `u8`. `Color` is linear; `Color::hex` and `Color::rgb8` convert from sRGB.

`Config` defaults: 60 ticks a second, window scale 1, vsync on, windowed, seed 1, audio on, 4,096 actors, a 64 KiB arena and `View::Side`.

### 5.3 The sprite builder

`frame.sprite(sprite, pos)` writes an instance and returns a builder that edits it. Its methods cost by group:

- **In the instance**, at no extra cost: `layer`, `order`, `flip_x`, `flip_y`, `opacity`, `unlit`, `casts_shadow`.
- **In an effect entry (8.4)**, allocated by the first one used on a sprite: `tint`, `flash`, `outline`, `outline_inner`, `dissolve`, `swap`, `silhouette`, `wobble`, `sway`, `sway_with`, `transform`, `rotate`, `scale`, `rot90`, `clean_rotation`, `emissive`, `trail`, `crop`, `gloss`.
- **In a side list:** `translucent`, `material`, `contact_shadow`, `treads`.

`Frame::distort` returns a `DistortBuilder`, which has only `layer`, `flip_x` and `flip_y`.

### 5.4 Capacities

Buffers are sized once, from `GfxConfig`. Past a capacity the extra items are dropped and counted in `Renderer::dropped`; nothing reallocates and nothing panics.

| Capacity | Default |
| --- | --- |
| Virtual size | 1920×1080 |
| Guard band | 32 px |
| Sprites in a frame | 262,144 |
| Effect entries | 16,384 (at most 65,536) |
| Translucent sprites | 16,384; the rest are drawn opaque and counted |
| Sprites with a custom material | 16,384 |
| Sprite ids | 16,384 (at most 65,536) |
| Atlas | 2 pages of 4096² |
| Lights | 1,024 (at most 65,536), 64 to a tile |
| Particles; streaks | 262,144; 16,384 |
| Distortion sprites | 1,024 |
| Paint | 64 chunks of 256 KiB, 4,096 stamps |

Fixed limits, such as 16 custom materials or 64 static batches, stand in the sections below.

Three presets cover the common cases:

- `GfxConfig::pixel_art`: 320×180, 2048² atlas pages, the pixel-art settings.
- `GfxConfig::compact`: 320×180, 2,048 sprites, 1,024 effect entries, 64 lights, 4,096 particles, one 2048² page.
- `GfxConfig::headless_test`: a given size, guard 8, 512 sprites, 1,024 particles, 32 lights, one 512² page.

## 6. Main loop and time

The simulation runs in ticks of `1 / Config::tick_rate` seconds. A displayed frame runs as many ticks as real time asks for, at most 5; the rest are dropped, so a slow machine slows the game. `Frame::alpha()` is how far the frame lies between the last tick and the next. The game blends its own positions with it.

`Engine::tick` runs one tick of both game time and real time. GPU simulations advance once for each tick, at most 3 steps in a displayed frame.

**Determinism.** The same binary on the same machine with the same recorded input reaches the same states, tick for tick.

**Speed.** `ctx.time.set_scale` holds the scale between 0.05 and 4 and ignores a value that is not finite. It applies from the next displayed frame. Ticks stay whole; slow motion runs fewer of them.

**Counters.** There are three:

- `Time::tick` counts game ticks, and a restore or rewind turns it back. `update`, scripts, the rewind ring and input use it.
- `Time::played()` is never turned back. The input log and the time controls are keyed by it.
- `Time::world_ticks()` counts ticks in which the world moved. Materials, rain, burning, waves, animated tiles, gusts and colour cycles use it.

**Hit-stop.** `ctx.time.hitstop(n)` skips `update` for `n` game ticks. The longest request wins. Effects keep animating, and the next `update` sees input pressed meanwhile.

**Held world.** `ctx.time.pause_world(true)` holds the world from the next tick. Input and `update` still run and `Time::tick` goes on. Weather, scripts, actors, materials, particles and game-time effects stand still, and `Frame::alpha()` is 1. Sound, `.unscaled()` effects and drawing by `Frame::time` (wobble, water, custom materials) continue. `world_paused()` reads the flag, which is part of snapshots and the state hash.

**Time held going back.** With a rewind ring, `ctx.time.rewinding(true)` steps the world back each tick. `update` and scripts do not run while it does, and `Frame::alpha()` is 1.

**Real time.** Effects marked `.unscaled()` run on a second accumulator that ignores the time scale, hit-stop and the hold. It moves after the game ticks.

**Time bubbles.** `ctx.time.bubble(id, shape, rate)` makes a circle or rectangle in which time runs at another rate (`BubbleShape::circle`, `BubbleShape::rect`). Up to 16 exist at once. The rate is held between 0 and 4 and NaN is refused. Overlapping rates multiply, again held to 4. `rate_at(p)` reads the result and `pop_bubble` removes a bubble. Bubbles act on actors (in whole steps), particles, materials, fluid cells, the pitch of placed sounds, `sim::Rope` nodes and `sim::WaterSurface` columns. They are part of snapshots and the state hash.

**Foresight** shows what an action would do before the player commits to it (`docs/adr/0012-foresight-looks-ahead-at-the-world-only.md`). While the world is held, the game calls each tick, from the tick that asks for the hold onward:

```rust
ctx.foresee(action, value, playback);
```

`action` is a plain `fn(&mut World, &V, &Tuning)` and `value` is plain data that can be compared. The engine copies the world, runs the action on the copy and moves it with `step_world` (13). The result plays as a film over the held present. `ctx.commit_foresight(action, value)` ends the film, runs the action on the real world and lifts the hold. A held tick that does not ask ends the film.

The call returns nothing, and game code cannot read the film: it is display data, in no snapshot, save or hash (`Engine::foresight_film()` is a view for tools). Asking while the world is not held shows `FORESIGHT ASKED FOR WITH THE WORLD NOT HELD`, which stays up for 240 ticks (`Engine::foresight_error`). Rolling checkpoints wait meanwhile.

**What it films.** Only the world. It leaves out `update`, scripts, actors, rain, lightning, particles, fluid and sound. Tall grass belongs to the frame, so a film shows the present's.

**What it promises.** With no weather, and no actor or game code changing the world, a commit plays out as the film did, tick for tick; with weather, about so. Shake, flashes, sound, particles and hit-stop are safe to add after a commit. `ctx.impact` is not: it sends a wave through the world.

`Playback` controls the showing. `ticks` filmed is 210, at most 300. `speed` is 3 film ticks in each held tick, at most 8. `rest` is 8 held ticks before the film starts. `end` is `End::Loop { hold: 16, gap: 10 }` or `End::Stay`. `present` is a palette for the held present, none by default.

A new action, value, playback or tuned value restarts the film, as do changed bubbles. Actions are compared by function pointer. Round values to pixels so that a still hand does not restart it, and never pass NaN, which equals nothing.

**The picture.** The held present is drawn cold: in the `present` palette, or tinted blue-grey and then quantized. What the film changed appears in its own colours: terrain pixels that hold another material than the present's, with their four neighbours; pixels in the air; Fragments and Moving Solids that the present does not have there; and tile cells that hold another tile. Pixels that are gone, and smoke and steam, stay the present's. A bar at the bottom shows progress. The game's own palette masks and regions win over the `present` palette.

**Pin.** With `debug-overlay` and `rewind` on, F2 (`set_foresight_pin_key`) or a row of the tuning panel pins the film. A pin is the time controls' pause, with the film advancing one step in each displayed frame. `foresight_pin()` returns `Pin::Ready`, `Pin::Pinned` or `Pin::Refused`. The first tick after an unpin sees the keys released meanwhile. A clip or bug report made after a pin may show the film at another of its frames than the screen did.

## 7. Coordinates and camera

One world unit is one pixel. +x points right and +y points down. Positions are `f32`; keep them within ±1,000,000.

`Config::view` says how the world is seen: `View::Side`, the default, or `View::TopDown`, where +y is south. It is read once, when the engine is made, and `World::view` returns it. It is a setting, in no snapshot or hash; a World Save loads only into the view it was made in. The top-down view changes how actors move (15.4), what stops a walker (15.3), the walk map (15.6) and how materials fall (13.3). Weather still acts as in the side view.

The **virtual size** is what the player sees, 1920×1080 by default. `Config::pixel_art(w, h)` sets another size together with the pixel-art settings, and opens a window about 1,280 pixels wide.

The scene is drawn larger than that, with a **guard band** of `G` pixels on every side (32 by default). The internal image is `(W + 2G, H + 2G)`, so 384×244 for 320×180. No internal side may exceed 2,048 pixels (`MAX_INTERNAL_SIZE`), because the distance field keeps coordinates in 16 bits; `Renderer::new` refuses a larger one.

320×180 fits 720p, 1080p, 1440p and 4K at whole scales (×4, ×6, ×8, ×12), as does 640×360 (×2, ×3, ×4, ×6). 384×216 and 480×270 fit 1080p and 4K.

### 7.1 Sub-pixel camera

1. Split the camera position `p` into `cam_i = floor(p)` and `cam_f = p - cam_i`.
2. Draw the scene at `cam_i`, on whole pixels.
3. Sample the internal image in the upscale from `G + cam_f`.

The picture slides by fractions of a pixel, and no sprite shimmers against another.

### 7.2 Snapping

With `Settings::pixel_snap` a sprite is drawn at `floor(pos + 0.5) - cam_i`. `Camera::pixel_snap` makes a following camera track the snapped position too. Without it the target jitters.

Patterns that must stay still in the world, such as dither, use `world_px = internal_px + cam_i - G`.

### 7.3 Scaling modes

- `Scaling::Integer`: the largest whole scale, letterboxed.
- `Scaling::Fit`: the largest scale that fits, letterboxed. The default.
- `Scaling::Stretch`: fills the window.

With `pixel_snap` on, the upscale filter is sharp-bilinear: pixels keep hard edges and only their borders blend. With it off the filter is bilinear.

### 7.4 Following

`Camera` is `Copy` data the game keeps. Call `follow(target, look)` each tick, then pass `at(alpha)` to `frame.camera` and `zoom_at(alpha)` to `frame.camera_zoom`. Zoom is held between 0.05 and 64.

The camera covers a share of the remaining distance each tick (`ease`, 0.1) once the target leaves `dead_zone` (zero). It looks ahead by `lead` (0.2), up to `lead_max` (32 px). A target that moves more than `jump` (32 px) in one tick is a cut. `bounds` is applied last, and a world smaller than the view is centred.

The camera settles once it is within 1/64 of a pixel. `cut` jumps to the target and `hold` keeps the camera where it is.

## 8. Sprites, atlas and layers

### 8.1 Instance format (16 bytes)

```text
pos      f32 x 2   world position
sprite   u16       sprite id
fx       u16       effect entry, 0 for none
layer    u8
order    u8        within the layer
flags    u8
opacity  u8
```

| Flag | Value | Flag | Value |
| --- | --- | --- | --- |
| flip x | 1 | unlit | 16 |
| flip y | 2 | casts shadow | 32 |
| wobble | 4 | sway | 64 |
| transform | 8 | outline | 128 |

There is no vertex buffer: the vertex shader builds the quad from a storage buffer.

### 8.2 Opaque pass: depth instead of sorting

Opaque sprites are not sorted. Each gets a depth from its layer and order, and the depth buffer decides:

```text
depth = (layer + frac) / 256
frac  = order / 256                                   normal layer
frac  = 0.5 + 0.3 * (row / height - 0.5)              y-sorted layer; order breaks ties
```

Transparent texels are discarded. At equal depth the sprite recorded later wins. Opacity below 255 is a 4×4 dither; use `translucent` (8.7) for true blending.

`Frame::split_sprites(count, per_item, draw)` records many sprites on several threads. `GfxConfig::record_threads` sets how many: 1, the default, runs in turn; 0 takes as many as the simulation uses; 8 is the most. The picture is the same bit for bit. `draw` may run twice for an item, so it must not change what it captures. Fewer than 8,192 sprites are recorded in turn, as is everything in a browser.

### 8.3 Layer table

There are 256 layers. `Renderer::set_layer` gives one a `LayerCfg`:

- `parallax`: how far the layer moves with the camera, applied in the vertex shader.
- `y_sort`: a sprite further down the screen is in front.
- `paint`: lets the layer take paint (13). At most 4 layers can (`MAX_PAINT_LAYERS`).

Being lit and casting shadows belong to the sprite, not to its layer.

### 8.4 Effect table

A sprite with an effect points to a 128-byte entry; entry 0 is the identity. An entry holds every effect, so they combine.

- **Tint and flash.** Tint multiplies the colour; flash mixes towards one.
- **Outline.** One pixel, over the four neighbours, outside or inside the shape. A flash covers it; a tint does not.
- **Swap.** Up to 16 exact colour pairs (`Renderer::add_swap_set`), in at most 256 sets.
- **Silhouette.** One colour where something in front hides the sprite, from a second draw with the depth test reversed. At most 1,024 in a frame; not for the overlay or text.
- **Wobble.** Shifts each row by `amplitude × sin(2π(frequency × row + speed × time))`, rounded to whole pixels.
- **Sway.** Bends a sprite in the wind. The top row moves by `amount × wind_at(base)`, a row at height share `h` by `h^stiffness` of that, in whole pixels. `stiffness` runs from 1 (linear) to 4, and `stir` (0 to 1) adds the sprite's own motion. `Sway::plant` uses 2 and 0.3.
- **Transform.** A 2×2 matrix about the pivot, sampled by nearest texel. `rotate` and `scale` multiply into it, and it wins over a sway. Normals are not turned.
- **Clean rotation.** `Settings::clean_rotation`, or the builder for one sprite, rebuilds edges from a 3×3 neighbourhood of exact texels while turning, and turns the normals. Quarter turns bypass it. Off by default.
- **Dissolve** (by noise, with a burning edge), **trail** (9.8), **gloss** and **crop** (the top-left part).
- **Emissive.** The larger of the effect's value and the aux map's (8.5) wins.

`Panel` is a nine-slice picture read from an Aseprite slice, drawn with `Frame::panel` or `Frame::ui_panel`. Its edges and middle repeat, the last copy cropped; nothing is stretched.

### 8.5 Atlas and sprite table

Art lives in a texture array, `rgba8unorm-srgb` with premultiplied alpha and up to 4 mip levels, filled by a shelf packer. It starts with one page and grows when a sprite is loaded, up to `GfxConfig::atlas_pages`. After that a load fails with "the atlas is full" and names the settings to raise.

A second array holds **aux data** in `rgba8unorm`: the normal in red and green, emissive strength in blue, and in alpha an occluder bit (bit 7) with 7 bits of gloss.

An entry of the sprite table is 16 bytes: rectangle, page, pivot and flags. `TextureFilter` is `Linear` by default; the pixel-art settings use `Nearest`.

A reload keeps the sprite's id. A freed sprite gives back its id and space; ids carry no generation, and a freed one shows the placeholder until it is reused.

### 8.6 Static batches

Scenery that never changes is recorded once: fill a `StaticBatch`, pass it to `Renderer::static_batch` and keep the `BatchId` for `remove_batch`.

- At most 64 batches, each with up to 65,536 effect entries.
- Every sprite effect and custom material works. Text and the overlay do not.
- Batches are cut into 256×256 chunks and culled with parallax and sway taken into account.
- Batches draw after terrain and tile maps and before the frame's own sprites, so a frame sprite wins a tie.
- Between two batched sprites in different chunks, a tie falls by chunk. Give them `order` values where it matters.

**Tall grass.** `Meadow::bake` plants tufts from a `MeadowPlan`, `Renderer::add_meadow` uploads them (at most 8 meadows, on y-sorted layers) and `Frame::grass(id, GrassLook)` draws them. Tufts lean in the wind and bend away from up to 8 sprites marked with `SpriteBuilder::treads`. A tuft right in front of a body keeps 0.45 of its height (`GrassLook::squash`). All bends are whole pixels, and base rows never move. `Footsteps` keeps 96 prints, 12 for each of 8 tracks.

### 8.7 Translucent pass

`SpriteBuilder::translucent(blend)` moves a sprite to a pass that blends over the lit scene. With `pixel_snap` off, a sprite whose art has soft alpha goes there by itself, as `Blend::Alpha`.

| Blend | Result |
| --- | --- |
| `Alpha` | `sprite × a + behind × (1 − a)` |
| `Additive` | `behind + sprite × a` |
| `Multiply` | `behind × mix(1, sprite, a)`, never lit |

These sprites are radix-sorted by depth, and equal depths keep the order they were recorded in. They test depth and do not write it. The light buffer lights them unless they are `unlit`.

They write nothing to the scene buffers, so shadows, paint, trails, outline, dissolve and custom materials do not apply.

**Primitives** are drawn without art: `Frame::line`, `rect`, `rect_outline`, `circle`, `ring`, `polyline`, `polygon` (over 256 vertices it falls back to a plain fan) and `ribbon`. Each returns a `PrimBuilder`. They are opaque by default and draw in this pass when given a blend. `sim::Rope` simulates a chain of up to 64 nodes to draw. Scripts have `draw.*`, up to 512 shapes in a frame.

### 8.8 Tilemaps

Levels are Tiled files: `.tmx`, `.tmj` and `.world` (`docs/adr/0006-a-level-is-data-and-tiled-is-the-level-format.md`).

**Storage and drawing.** A layer is cut into chunks of 256×256 tiles. A chunk with no tiles takes no memory, and a chunk's cells are uploaded when it first comes into view. Each visible chunk is one triangle scissored to it. Infinite maps may have negative coordinates; `Tilemap::start` says where the map begins. Changing cells uploads the smallest rectangle that covers them.

**Layers.** Tiled's groups are folded into their layers: offset, parallax, opacity and visibility combine.

- A layer with parallax other than 1 is scenery. It neither collides nor casts shadows.
- A layer with an offset collides on its own shifted grid.
- Opacity is dithered. Tint colours multiply in sRGB and their alpha multiplies the opacity.
- A hidden layer draws nothing and still collides.

Map layers are numbered from the base layer (`level::BASE_LAYER`, 10) in file order, with object and image layers counted. A `layer` property overrides the number; −1 means by place.

**Collision.** A tile is solid by its `solid` property, or its layer's. `passable` on a tile, tileset or layer overrides `solid`, and such a tile casts no shadow for being solid. A solid tile with shapes from Tiled's collision editor collides by a pixel mask of them: a pixel counts when its centre is inside, polygons fill even-odd, and an ellipse has 16 sides. Animated tiles collide by the whole cell.

**Animated tiles.** The frame comes from the tile clock, `world_ticks × 1000 / tick_rate` milliseconds. Solidity follows the frame shown. The sky line does not: a tile with any solid frame always counts as solid there.

**Large pictures.** A picture larger than its cell is anchored bottom-left and drawn whole, up to 7 cells up or to the right (`MAX_REACH`). A lower row is in front.

**Aux data.** Tilesets take the same side files as sprites (17). A tileset's `normals` property makes normals from its picture.

**Objects.**

- Tile objects are drawn as Tiled draws them, after the tiles, so they win ties. They collide by their tile's shapes or by `solid`. Boxes stay where they were loaded when the game moves the object.
- Image layers become `MapImage`s, with repeat and parallax, in at most 4,096 pieces. An unreadable one is skipped and reported.
- `light` objects are lit each frame. They are those found when the map was built.
- A `solid` object is a Moving Solid whose shape is its rectangle or its tile's picture. Rotation is ignored. `path` names a polyline or polygon to follow at `speed` pixels a second (60 by default, at most 16 pixels a tick). `mode` is `back_and_forth`, `loop` or `once`, and `wait` is in milliseconds.

`assets/tiled/voidlith.tiled-project` defines the classes the engine reads, so Tiled offers their fields: `tile`, `tile_layer`, `object_layer`, `player`, `entry`, `spawn`, `light`, `sound`, `door`, `bubble` and `solid`. A member the file leaves out takes the class's default. The game reads other properties as `Prop` values, the map property `view` among them; the engine does not switch views by it.

**Without a GPU.** `TiledMap::read`, `TiledWorld::read` and `Tileset::read` parse files only. `TiledMapBuilder`, `TilesetBuilder` and `TiledWorldBuilder` validate before they write. The file-name patterns of a `.world` need two capture groups and may use literals, `\d`, `\w`, `\.`, `\-`, classes, groups, `*`, `+`, `?`, `^` and `$`.

**Entering a level.** `ctx.enter_level(path, entry)` checks the files at the call. An error refuses the call and changes nothing. The change happens at the end of the tick; the last call wins.

- A level is built from its files each time it is entered. Rewind cannot cross an entry.
- Leaving removes tile maps, terrain, Moving Solids, placed lights, particles, fluid, paint and timed effects, and every actor without `Actor::survives_level`.
- Settings, palette, weather, music, art, scripts, a running transition, time bubbles, static batches and sounds stay.
- Survivors stand with their feet at the entry point. Then `spawn` and `solid` objects are made, and `Game::level_entered` runs.
- A map saved in Tiled reloads in place. A `.world` file is not watched.

**Streaming.** A `.world` with `onlyShowAdjacentMaps` is streamed around a focus the game sets with `World::set_level_focus`.

- It loads the map at the focus, the maps that touch it, and those within a margin of half the screen's diagonal, at least 64 px (`STREAM_MARGIN`). It unloads past 1.25 margins.
- The current map changes only once the focus is past its edge by the smaller of the margin and a quarter of the map's shorter side.
- The choice is made at the end of a tick, from the simulation alone. A thread reads files ahead; `Stats::stream_waits` counts the times the simulation waited for it.
- A reloaded map is fresh from its file. Rewind across a load or unload is refused.
- A map that cannot be read becomes a solid wall.
- A world holds at most 65,535 maps. Terrain layers are refused in a streamed world.

**Terrain layers.** A tile layer with the `terrain` property becomes one destructible terrain (13.1), at most 8,192 pixels on a side. A pixel is filled when its alpha is at least 128. Its material comes from the `material` of the tile or tileset, `rock` by default. Reloading the map does not rebuild it.

### 8.9 Text

`Assets::load_font` cuts a picture into a grid of glyphs (`FontGrid`, with `FontGrid::ASCII` for the usual layout). `load_bmfont` reads BMFont files as text, XML or version 3 binary, with packed channels. `FontId::BUILTIN` is a 3×5 font that advances 4 pixels, with lines 6 pixels apart. A missing glyph shows `?`.

`Frame::text` draws in the world and `Frame::ui_text` on the overlay. `text_box` and `ui_text_box` wrap and take an `Align`.

**Rich text** (`Frame::rich_text_box`, `Frame::ui_rich_text_box`) reads markup: `{color:#rrggbb}` (or `{c:}`), `{wave:amp,freq,speed}`, `{shake:amp}` and `{icon:name}`, for up to 64 icons from `Renderer::register_icon`. `{/}` closes the last one, and doubled braces are literal.

`RichTextStyle` has `reveal` for typewriter text. The full text is wrapped first, so words do not jump lines.

`Frame::ui_clip`, `ui_unclip` and `with_ui_clip` cut the overlay to a rectangle, nested up to 8 deep, with 128 regions in a frame.

**Menus.** `Menu::column` or `Menu::row` runs in `update`, and `Frame::menu_column` or `menu_row` draws the same items in `draw`. `MenuState` keeps the focus and holds up to 64 items, from buttons and sliders to key capture and text fields. Menus answer to the actions `ui_up`, `ui_down`, `ui_left`, `ui_right`, `ui_accept` and `ui_back`.

## 9. Render pipeline

### 9.1 Scene buffers

All are at the internal size unless noted.

| Buffer | Format | Contents |
| --- | --- | --- |
| albedo | `rgba8unorm-srgb` | Colour; alpha is 1 − trail |
| normal | `rgba8unorm` | Normal in rg, ground flag in b, gloss in a |
| material | `rgba8unorm` | Emissive, occluder, lit, coverage |
| depth | `depth24plus` | |
| sdf | `r16float` | Distance to the nearest occluder |
| light | `rgba16float` | Direct light; alpha is 1 − specular lift |
| gi | `rgba16float` | Bounced light, with a working pair |
| lit | `rgba16float` × 2 | The composited scene, before quantizing |
| volumetrics | `rgba16float` | Light in the air |
| fog | `r8unorm` | 0 unseen, 0.5 explored, 1 seen |
| palette mask | `r8uint` | Palette slot for each pixel |
| distortion | `rgba16float` | Offsets and brightening |
| trail history | `rgba16float` × 2, `r16float` depths | |
| frame history | `rgba16float` × 2 | The previous frame |
| fluid | `rg32float`, `rgba16float`, `r32float` | Velocity, dye, pressure; full or half size |
| final | `rgba8unorm-srgb` | After the quantizer |
| ui | `rgba8unorm-srgb` | The overlay, at the virtual size |

### 9.2 Pass order

| Pass | Work |
| --- | --- |
| 1 | Opaque: sprites, tile maps, terrain, solids, paint, grass, silhouettes, primitives |
| 2 | Distance field (9.3) |
| 3 | Fluid and particle simulation |
| 4 | Particle draw |
| 5 | Direct light (9.4) |
| 6 | Global illumination (9.5) |
| 7 | Palette mask, then composite: albedo × light + emissive, cavity occlusion, ramp lighting; then trails and contact shadows |
| 8 | Fluid draw |
| 9 | Translucent sprites and additive particles |
| 9b, 9c, 9d | Volumetrics, water, fog of war |
| 11a | Bloom, run before distortion |
| 10 | Distortion |
| 10b, 10c | Raster effects, frame feedback |
| 12 | Quantizer and transitions |
| 13 | Overlay |
| 14 | Upscale and screen filters |
| 15 | Debug layer |

Custom passes (10.2) run at five points: after pass 4, between 6 and 7, before 12, between 12 and 13, and between 14 and 15.

A pass that has nothing to do is skipped. Without lighting, the composite copies the albedo. Without a palette, transition or anything else that needs it, pass 12 does not run and the upscale reads `lit` directly.

Optional passes share one contract (`docs/adr/0008-optional-passes-share-a-lifecycle-contract.md`): their textures and pipelines are made on first use, and one that is off costs nothing.

**Fog of War** (`Settings::fog`) shows what the player sees now and has explored. `Frame::fog_viewer` adds up to 8 viewers (`FogViewer::circle`, `FogViewer::cone`), whose sight occluders block. What is explored is `sim::FogMap`, a CPU grid of 128×128 cells that the game owns and passes to `Frame::fog_map` (`docs/adr/0003-fog-of-war-cpu-explored-gpu-sight.md`).

### 9.3 Distance field

The signed distance field, or SDF, gives each pixel its distance to the nearest occluder. A jump flood builds it from the occluder mask in material.g: `ceil(log2(longest side))` passes and a resolve.

It is built only in frames where something reads it: lighting, cavity occlusion, fog, moving particles, volumetrics, water, fluid, the inspector, or a custom pass that names `Buf::Sdf`.

### 9.4 Direct lighting

`Settings::lighting` turns lighting on; it is off by default. The game adds lights in `draw` with `frame.light`: `Light::point`, `Light::spot` or `Light::directional`. Falloff is `(1 − (d/r)²)²`. A light's height above the scene, 12 by default, sets how strongly normals shade.

Tiles of 16×16 pixels hold 64 lights each (`MAX_TILE_LIGHTS`); `Renderer::light_tile_overflow` counts those left out.

`Shadow` is `None`, `Hard` or `Soft(softness)`. A shadow ray walks the distance field for at most 40 steps, or 96 for a directional light. `Settings::penetration` (14 px) is how far light reaches into an occluder, so its lit face shows.

**Lights in the simulation.** `ctx.lights` holds up to 256 placed lights, with `place`, `set`, `move_to` and `remove`. A `LightId` carries a generation. Placed lights are part of snapshots, hashes and saves, and are not blended between ticks. An actor can carry a light; `light_angle` and `light_dir` make it a spot.

**`ctx.light_at(pos)`** tells gameplay how bright a place is. It is computed on the CPU from game state alone:

- It counts sky ambient, sun and moon, placed and carried lights, fires, lightning and effect flashes, map lights, and glowing terrain and tiles within 256 px (`GLOW_REACH`). The sky's shadow is followed for 512 px.
- It leaves out lights from `frame.light`, bounced light, the glow of sprites, particles and fluid, and `ambient_bottom`.
- Its shadows are all or nothing, sampled every 2 px.
- A lightning flash's brightness is the renderer's, so a rewind to within 13 ticks of a strike may read differently.

**Liquids absorb light.** `MaterialDef::light_absorb` is the share lost for each pixel and channel, at most 0.99. Water uses `[0.06, 0.03, 0.012]`. After `n` pixels `(1 − a)^n` remains. The light pass and `light_at` agree.

**Look.** Fields of `Settings`:

- `light_bands` (0, off) cuts light into steps; `ambient_bottom` (none) is another ambient colour towards the bottom of the view.
- `specular_strength` (1.0) and `specular_shininess` (24, from 2 to 128) shape highlights on pixels with gloss; `wet_gloss` (0.65) is the gloss of wet surfaces.
- `rim_strength` (0) lights edges that face a light.

**Cavity occlusion** darkens corners from the distance field. Its strength is 0 by default and its radius 8 px (1 to 32).

**Contact shadows.** `Frame::contact_shadow(pos, radius)` or the sprite builder puts a soft ellipse under a body, clipped to drawn geometry: strength 0.45, softness 0.5, at most 256 in a frame.

**Cookies.** `Light::cookie` shapes a light with a sprite from the atlas, with an angle, scale and offset. A directional light repeats it every 64 px (`docs/adr/0001-light-cookies-use-sprite-atlas.md`).

**Volumetrics.** `Light::volumetric` makes a light visible in the air, for up to 32 lights. It marches 24 steps by default and can carry drifting dust.

### 9.5 Global illumination

`Settings::gi` is `Gi::Off` by default. `Gi::radiance_cascades()` turns on bounced light and light from glowing pixels, and needs lighting.

It starts with 5 cascades (at most 6), a 1 px interval, strength 3 and bounce 0.8.

Level `n` has a probe every `2^(n+1)` pixels and `4^(n+1)` directions, each covering a ring of distance further out than the last level. Five levels reach 341 pixels and six reach 1,365. Merging skips probes behind a wall. Rays stop at occluders and at glowing pixels.

Bounce reads the previous frame's light, shifted by the camera. The lowest three levels are anchored to the world, against shimmer. Liquids dim it as they do direct light.

Known limits: `light_bands` does not apply to it. Glowing pixels block light from behind them. Light leaks past small, far occluders, and glows one or two pixels wide light unevenly. Nothing outside the internal image contributes. Liquid slightly darkens the air just above it.

### 9.6 Emissive and bloom

A pixel's own light is `albedo × emissive × emissive_scale`. It feeds global illumination.

`Settings::bloom` (0, off, by default) spreads whatever is brighter than `bloom_threshold` (1.2). Bloom runs before the quantizer, so it too comes out in palette colours.

### 9.7 Distortion

Two sources write offsets: up to 16 rings (`Frame::distort_ring(center, radius, width, strength)`) and up to 1,024 sprites (`Frame::distort`). `Distort::Haze` makes rising heat; `Distort::Map` reads offsets from the sprite's own picture.

Offsets add up and are rounded to whole pixels before the scene is sampled. Distortion ignores depth and never bends the overlay.

### 9.8 History and trails

`SpriteBuilder::trail(amount)` makes a sprite leave a fading trail. `Settings::trail_ticks` is how long it lasts; 0, the default, is off. The trail is fixed to the world, tested against depth, and dithers away by ticks, not frames.

The **frame history** is the finished previous frame, kept only while something reads it: a custom pass that names `Buf::History`, or feedback. `Feedback` mixes it back in, with presets for echo, bright trails, zoom and smear.

### 9.9 Raster effects

Each row of the picture has a `RasterRow`: a whole-pixel `shift_x`, a `tint`, and `src_y`, the row to read instead. Rows are virtual rows, from 0 to the virtual height. Set them with `Frame::raster_row`, `set_raster_row` or `raster_rows`, or use `Frame::raster` with `RasterPreset::Wave`, `HeatShimmer` or `Waterline`.

**Water volumes** are separate. `Frame::water(min, size)` draws up to 16 rectangles of water with reflection and refraction. `sim::WaterSurface` gives one a moving surface of up to 128 columns, with an idle wave of 0.02.

### 9.10 Transitions

`ctx.fx.transition(t)` runs a `Transition`: `fade`, `mosaic` or `wipe`. A `Wipe` is `Dither`, `Circle` or `Mask`, the last with a picture set by `Renderer::set_transition_mask`. `.and_fade`, `.hold`, `.ease` and `.color` adjust it, and `.unscaled()` and `.after(n)` work as for other effects.

`ctx.fx.transition_half_way()` is the moment to change the scene: the screen is covered. A new transition replaces the running one.

Transitions run in the quantizer. They stay on the palette and never cover the overlay.

### 9.11 Quantizer

With a palette set, each pixel is matched in OKLab, a colour space where distance follows what the eye sees. The shader finds the nearest palette colour and the second colour that mixes best with it, and the dither pattern picks between them. A 32³ lookup table would be cheaper, but it dithers colours that are already in the palette.

`dither` is 1.0 and `dither_bias` 0.03 by default. The pattern is `DitherPattern::Bayer4`; the others are `Bayer2`, `Bayer8`, `BlueNoise` (64×64) and `Custom` (`Renderer::set_dither_texture`). It is anchored to the world (`DitherAnchor::World`) or to the `Screen`.

A palette has up to 256 colours. `Palette::from_hex` and `Palette::from_colors` build one, `Palette::load` reads `.hex`, `.gpl`, a PNG strip or an Aseprite file, and `Renderer::set_palette_from_assets` derives one from the loaded art. `Renderer::set_palette(None)` turns quantizing off.

**Several palettes.** Up to 8 can be registered (`register_palette`, `PaletteId::DEFAULT`). `Frame::palette_circle` and `palette_rect` give part of the screen another palette, 32 regions in a frame, and the last one wins. `Frame::palette_mask` does it with a sprite's shape, 1,024 in a frame.

### 9.12 Upscale and screen filters

The upscale applies the sub-pixel camera (7.1) and the scaling mode (7.3). `ScreenFilters` then adds scanlines, a phosphor mask, curvature, chromatic aberration and a vignette, all 0 by default. `affect_ui`, on by default, includes the overlay. The debug layer is drawn after the filters. Shake is a whole-pixel camera offset, not a filter.

### 9.13 Ramp-aware lighting

A ramp is a row of palette colours from dark to light, often shifting in hue. With `Settings::ramp_lighting` (0 to 1) the composite moves a pixel's hue along its colour's ramp to the lightness the light gave it. Brightness does not change.

`Palette::ramps` returns the ramps. Declare them with `with_ramps` or with `ramp` lines in a `.hex` file; otherwise they are guessed from hue, saturation and lightness. Ramps hold at most 512 entries together. A colour in several ramps uses the first.

### 9.14 Stable dither

A slowly changing light makes dithered pixels flicker between two colours. `Settings::dither_hold` lets a pixel keep its colours until the scene has moved by more than that distance in OKLab. 0 turns it off, and 0.02 is about the smallest difference one can see.

It is measured from the colour at which the choice was made, not from the last frame. The memory moves with the world and is forgotten when the palette changes. It does not hide a steady drift.

### 9.15 Colour cycling

`Settings::cycles` animates still art by moving colours along a palette ramp: `Cycle::new(ramp, speed)`, with `.reversed()` and `.blended()`. There may be 8 cycles over 128 colours together.

Colours match exactly. The change applies to sprites, tile layers and terrain before lighting, so lights and glow follow it. Translucent sprites, the overlay, particles, fluid and outlines are not cycled. Cycles run on world ticks, so they stop with a held world. When the player asks for reduced flashes, the speed is held to 1.5 and blending is forced on.

## 10. Effects API

### 10.1 Effect objects

`tween(from, to, ticks)` makes a `Tween` over any `Lerp` value, shaped by an `Ease`: linear, quadratic and cubic in, out and both, `OutBack`, or `Steps(n)`.

`ctx.fx` plays timed effects:

- `shockwave`: a growing distortion ring 5 px wide. `ripple`: a softer one, 3 px wide.
- `flash`: a fading light. `shake`: camera shake in whole pixels.
- `haze`: heat haze in a sprite's shape. `trail`: a sprite that streaks across.
- `burst`: particles. `shatter`: a sprite breaking up (11.3).

Each returns a handle. `.after(n)` delays it and `.unscaled()` puts it on real time. Each clock holds 64 effects (`EFFECTS_PER_CLOCK`) and ignores more. An effect is first drawn one tick into its life. Game-time effects are part of snapshots and the state hash.

`ctx.impact(Impact::at(pos))` combines them for a hit: a ring to 48 px, a flash, 3 px of shake and 3 ticks of hit-stop, over 24 ticks. `.power(k)` scales size, push, brightness and shake by `k`, and hit-stop and length by its square root. The impact also acts on the world and returns the pieces it broke loose.

### 10.2 Custom passes

A game can add full-screen passes in WGSL. `Renderer::custom_pass(CustomPass { shader, stage, reads })` loads one from a file and `custom_pass_wgsl` takes its source. Both return a `PassId` or an error. There may be 16, and they cannot be removed.

```wgsl
struct Params { strength: f32 }

fn custom(in: PassIn) -> vec4f {
    return vec4f(in.color.rgb * params.strength, 1.0);
}
```

`PassIn` holds `pixel`, `uv`, `scene`, `world` and `color`. `src_at` samples the image being changed, and each buffer named in `reads` gets a function such as `normal_at(scene)`. `Params` is optional, at most 256 bytes, and set each frame with `frame.pass(id).uniform(value)`. A pass the frame does not ask for costs nothing.

| Stage | Changes | May read |
| --- | --- | --- |
| `AfterOpaque` | albedo | normal, material, depth, sdf |
| `AfterLighting` | light | the above and albedo. Skipped when lighting is off |
| `BeforeQuantize` | lit | the above and light |
| `AfterQuantize` | final | the above and lit |
| `Screen` | the window | the above and final |

Every stage may read `Buf::History`. A pass that reads `Buf::Sdf` makes the engine build the field.

A shader that does not compile is refused with an error. It is also printed and shown on screen, and `Renderer::shader_errors` keeps the last 8. Each pass has its own row in the timings.

### 10.3 Custom materials

A custom material replaces how a sprite's or tile layer's pixels are made, before lighting:

```wgsl
fn material(in: MaterialIn) -> MaterialOut {
    var out = standard(in);
    out.emissive = max(out.emissive, 0.5 + 0.5 * sin(in.time));
    return out;
}
```

`MaterialIn` has the engine's `color` (after swap, cycle, tint, flash and paint), the stored `texel` and `aux`, the pixel's place as `world`, `local` and `size`, `time` in seconds, and what the engine would write: `normal`, `emissive`, `occluder`, `lit` and `gloss`. `MaterialOut` has `albedo` and those last five. `standard(in)` is the engine's own look. The function may discard.

`Renderer::material(path)` and `material_wgsl` load up to 16. An optional `struct Params` of at most 256 bytes sits at `@group(3) @binding(0)`. `Renderer::set_material_uniform` sets it for good and `Frame::material_uniform` for one frame. It works on sprites, tile layers and static batches, and each material is one more draw. Translucent sprites and the overlay ignore it.

Scripts have `material.load`, `material.wgsl`, `material.set` and `self.material`. They share the 16 slots, and their paths, with every include, must stay inside the game's folder. What scripts set is saved, hashed and rewound.

### 10.4 Shader hot reload

`#include "file.wgsl"` pulls in a file relative to the one that includes it, once each. There are no macros. An error names the file and line it came from.

While `HotReload::enabled` is set, changed files are found by file-system notices and by a poll every 30 displayed frames. `Renderer::reload_shaders()` reloads at once. A shader that fails to compile leaves the old pipeline running and shows the error (R10).

In a checkout of the engine its own shaders reload too, from `shaders/` or the folder given to `set_engine_shader_dir`. They change together or not at all. Browsers have no hot reload.

## 11. Particles

### 11.1 Simulation

Particles live on the GPU, 32 bytes each, and a compute shader moves them. They are visual only: the simulation never reads them (R7), and `Renderer::read_particles` exists for tests.

A game registers up to 64 kinds (`MAX_KINDS`), with these fields:

- `gravity` 0.12, `drag` 0.01 (the share of speed lost each tick), `bounce` 0.35, `friction` 0.3, `collide` true;
- `layer` 128, `emissive` 0, `fade_ticks` 20 at the end of life;
- `wind` and `fluid` 0: the share of their speed taken on each tick; `flutter` 0: sideways sway in pixels;
- `streak` 0: the length of a line behind it; `hit_life` 0: the most ticks left after a hit, 0 for no change;
- `ramp` none: up to 4 colours over its life; `additive` false: adds light in pass 9.

A `Burst` emits from a point, circle, ring, cone or box (`BurstShape`), 32 in a frame. The buffer is a ring, so new particles overwrite the oldest.

Collision uses the distance field, so particles hit only occluders inside the internal image.

**Wind** is one formula shared by CPU and GPU, which agree within 1e-4:

```text
wind_at(x) = wind * (1 + gust * (2 * noise(x / gust_length - tick * gust_speed * sign(wind.x)) - 1))
```

`gust_length` is 160 and `gust_speed` 0.01 by default. The clock wraps after 2^24 ticks.

**Pushes.** `sim::PushField` holds up to 32 pushes, computed on the CPU and passed to the frame with `Frame::push_field`. `push_wake` and `push_blast` are short forms (`docs/adr/0002-deterministic-cpu-push-field.md`).

Time bubbles scale a particle's step. The buffer is handled in chunks of 1,024 slots, and only chunks that may hold a living particle are simulated.

### 11.2 Drawing

A particle is one pixel. Opaque kinds are drawn into the scene buffers in pass 4 and are lit like anything else. Additive kinds draw in pass 9. Streaks are lines, kept in a ring of their own.

Particles are drawn as points. From 32 living chunks on, a compute pass keeps the winning particle for each pixel with `atomicMax` and one triangle draws the result, for an identical picture; a buffer of 2^24 slots or more keeps to points. The cost follows the living particles, not the buffer.

### 11.3 Shatter

`Renderer::shatter(Shatter::sprite(sprite, pos))` replaces a sprite with one particle for each texel that is at least half opaque. At most 16 run in a frame. A piece is of kind 0 and lives 90 ticks unless the call says otherwise.

The `Impulse` is `Explode` (away from a point), `Slice` (two halves slide apart along a cut), `Crumble` (from the bottom up) or `BlowAway` (carried off by a wind).

`Renderer::assemble(shatter, ticks)` runs it the other way: particles fly in and land exactly on the sprite's pixels after `ticks`. They pass through solids on the way.

Limits: only layers with parallax 1 work, pieces take the texel's plain colour without the sprite's effects, and a frame advances them by at most 3 steps.

### 11.4 Without compute

Particles need compute shaders, which the GPU baseline (3.1) includes. There is no CPU fallback, and nothing in the simulation depends on them.

## 12. Fluid

`Settings::fluid` turns on a grid fluid for smoke, fire and magic. It is visual only and needs no readback. It runs in fragment passes over the internal image, or over half of it in each direction.

`FluidSettings` starts at full resolution (`half` false), 20 pressure `iterations`, `buoyancy` 0.05, `keep_dye` 0.995 and `keep_velocity` 0.999 for each tick, `wind` 0.02 (the share of the wind's flow taken on), `liquid_push` 0.1 and the fire `look`. `FluidLook` also has presets for smoke, poison and magic.

A frame shifts the grid with the camera and adds the splats. Then, for each tick (at most 3), it carries the velocity along itself, applies buoyancy, carries the dye, and solves for pressure by Jacobi iteration.

Cells within half a pixel of an occluder are walls. The edges of the grid are open. Time bubbles set the rate for each cell.

**Feeding it.** `Frame::fluid_impulse` and `Frame::fluid_emit` work while drawing; the same methods of `Renderer`, and `fluid_burst`, queue from `update`. A frame takes 32 splats. The world feeds it as well:

- burning terrain emits smoke and heat (`Fire::fluid_smoke` 0.08, `Fire::fluid_heat` 0.06);
- impacts and blasts push it outward;
- terrain liquid at rest is a wall, and moving liquid pushes the fluid by at most 2 px a step;
- wind carries it along.

**Look.** A `FluidLook` maps dye and heat to colours. The fluid can be lit by the scene (`lit`), give light to global illumination (`gi_emit`) and block it (`smoke_occlude`). It is drawn in pass 8, before translucent sprites, and quantized with everything else.

## 13. World pixel layers

The state of the world lives on the CPU in `World` (`crates/voidlith-sim/src/world.rs`). It owns the destructible `Terrain`, the loaded tile maps, the Moving Solids (15.3), the Wave Field that ripples liquids, the sky line, the walk map with its paths, and the spatial queries over all of them. It does not depend on `wgpu`, so tests need no graphics device. A game reaches it as `ctx.world`.

The renderer keeps GPU copies and uploads what changed when it draws. The simulation never reads back from the GPU.

`step_world` (`crates/voidlith-sim/src/world_step.rs`) is the only list of the world's own steps. The live tick and Foresight's film (6) both run it. The full tick around it, `step_sim`, runs in this order:

1. The kept sky line is brought up to date.
2. The Wave Field moves.
3. The weather steps, then `Game::update` runs, then lightning strikes the game called for land. The actors' clocks are set.
4. The Moving Solids' clocks are set.
5. Scripts run. Actors then sense the elements, burn and press snow.
6. The materials move, and the blasts the game made are dropped after they have been shown.
7. The animated tiles' clock is set.
8. The Moving Solids and the Fragments move.
9. The actors move, and then hear this tick's noises.

### 13.1 Destructible terrain

A world-space pixel grid that a game can carve, scorch and add to while it runs. A world has at most one terrain. It is one texture, so at most 8,192 pixels on a side.

Each pixel has four bytes, colour and solidity, and a material (13.3). The fourth byte means:

| Alpha | Meaning |
|---|---|
| 0 | Empty |
| 1 | Liquid or gas: drawn, but no obstacle to anything |
| 2 to 254 | Solid and glowing, with emissive strength `1 - alpha / 255` |
| 255 | Solid |

A solid pixel asked for with an alpha below 2 is stored with 2.

**Back wall.** `Terrain::generate_back` sets an optional second surface, shown where the front is empty. It is lit and blocks nothing.

**Drawing.** Solid pixels write the occluder mask, so they cast shadows and collide with GPU particles. Edge normals come from neighbouring solidity.

**Editing.** `Terrain::generate`, `Terrain::carve_circle`, `Terrain::scorch_circle`, `Terrain::paint_circle` and the material calls of 13.3 change the CPU copy. `carve_circle` reports each removed pixel, so a game can turn it into debris.

**Queries.** `Terrain::solid`, `Terrain::overlaps`, `Terrain::raycast`, `Terrain::liquid_at` and `Terrain::gas_at`, among others.

#### Fragments

A Fragment is a piece of terrain that nothing holds any more and that falls as a Moving Solid. Detection is a setting of each terrain and off by default: `Terrain::set_fragments` takes a `FragmentSettings`, or `None`.

Terrain is held while solid pixels connect it, side to side and not by a corner, to an **anchor**: an edge of the terrain, a solid tile it lies on or beside, or a material whose `MaterialDef::anchor` is true. Of the built-in materials only bedrock is one. A Moving Solid is never an anchor.

A search starts where a solid pixel has gone, whether carved, burnt, melted or fallen away. Making terrain with `generate`, loading a save, redefining a material and removing a tile start none, so what is made floating stays until something beside it goes.

| Setting | Default | Range | Meaning |
|---|---|---|---|
| `search_pixels` | 16,000 | 64 to 65,536 | The most pixels one search reaches. A larger piece counts as held, so this is also the largest Fragment. |
| `min_pixels` | 8 | 1 to `search_pixels` | A smaller free piece crumbles to sand of the same colours. |
| `gravity` | 0.15 | 0 to 16 | Added to the downward speed each step, in pixels a tick. |

`search_pixels` also bounds the cost. A tick visits at most about twice that many pixels. A piece can come loose a few ticks after the cut, on the same tick in every replay. The memory, a quarter of a byte for each terrain pixel and 12 bytes for each of `search_pixels`, is taken when detection is turned on.

A piece also crumbles when the Moving Solid store has no room for it, or when its box is too large for one shape (15.3). A piece that is all powder is left to the material simulation.

A falling Fragment keeps its pixels' colours and materials. While it falls they do not burn or pass heat on. When the ground first stops it, on either axis, it is written back into the terrain in the same tick. A blast pushes the pieces it cuts free away from its centre.

Nothing floats. Liquid slows a Fragment by the liquid's `drag` for the share of its pixels in it, and the Fragment sinks to the ground beneath. When it lands, the liquid, gas and loose powder in its outline move to the nearest free places, above it first, so a pool rises by the room the Fragment took. They are lost only when no free place is left.

### 13.2 Persistent paint layers

World-space textures that keep what is stamped into them, such as scorch marks.

`gfx.paint(layer, Paint::sprite(sprite, pos))` queues a stamp, drawn at the next render. Call it from `update`: `draw` runs zero or more times a tick. There are four paint layers, numbered 1 to `MAX_PAINT_LAYERS`. A scene layer shows one by naming it in `LayerCfg::paint`; 0 is none.

| Mode | Effect of a stamp with coverage `a` |
|---|---|
| `PaintMode::Draw` (default) | Lays the sprite's colour over the paint |
| `PaintMode::Erase` | Removes a share `a` of the paint |
| `PaintMode::Darken` | Lays black over the paint |
| `PaintMode::Tint` | Moves the colour of existing paint toward the stamp's; bare places stay bare |

Paint is lit like the surface it is on. It is stored in chunks of 256 by 256 pixels, 256 KiB each, in a pool of `GfxConfig::max_paint_chunks` (64 by default, 16 in `GfxConfig::compact`). A stamp on a new place takes a free chunk, or the least recently used one, **whose paint is lost**. Up to `GfxConfig::max_paint_stamps` stamps (4,096) wait between renders. `Renderer::paint_dropped` counts what did not fit.

Limits:

- Paint is not in snapshots. A rewind keeps it, and replayed ticks stamp again. A World Save made with its GPU part does hold it (15.2).
- When scene layers with different parallax share a paint layer, it follows the lowest-numbered of them.

### 13.3 Materials that move

Terrain pixels can be sand that piles, water that levels or wood that burns. It is a cellular simulation on the terrain's own grid, run on the CPU once a tick. Terrain at rest costs nothing.

#### The material table

A material is a row of plain data, a `MaterialDef`, and the rules read only the table. Each terrain has its own table of up to `Material::MAX` (64) rows. The first 22 are built in, so a game's own start at 22.

| Rows | Phase | Notes |
|---|---|---|
| `Rock`, `Glass` | Static | |
| `Bedrock` | Static | Cannot be dug or loosened; an anchor (13.1) |
| `Wood`, `Grass` | Static | Catch at 48 and 33; soak up water |
| `Fire`, `BurningGrass`, `BurningOil` | Flame | Keep themselves at 100, 90 and 90; `BurningOil` is a liquid, and water does not put it out |
| `Ice` | Static | Melts at 7 |
| `Metal` | Static | Carries heat and current best; glows from 70 |
| `Dirt` | Static | Turns to mud when soaked; grass grows on it |
| `Sand` | Powder | Turns to glass at 215 |
| `Mud` | Powder | Dries to dirt |
| `Powder` | Powder | Explodes at 30 |
| `Snow` | Powder | Piles twice as steep as sand; melts at 6 |
| `Water` | Liquid | Density 100; boils at 18, freezes at 4 |
| `Oil` | Liquid | Density 80, so it floats on water; catches at 30 |
| `Acid` | Liquid | Density 110; eats what it touches |
| `Lava` | Liquid | Density 220, made at 150; becomes rock at 110 |
| `Steam`, `Smoke` | Gas | Rise; steam condenses at 17, smoke fades |
| `Fumes` | Gas | Sink and fade; made by acid |

`Terrain::define_material` adds a row and returns `None` when the table is full. Define materials before making terrain of them, since the phase decides how a pixel is stored. `Terrain::redefine_material` changes any row.

To place materials, use `Terrain::generate_materials`, `Terrain::paint_material`, `Terrain::loosen_circle` (rock to sand) and `Terrain::pour`, which fills the nearest empty places it can reach.

#### How things move

`Terrain::material_steps` (1) is the number of steps in a tick. Falling matter moves one pixel a step.

- **Powder** falls straight down, or down to one side. Sand piles one in one. `MaterialDef::stands` lets a powder stand steeper: snow is 2. Powder sinks in lighter liquid and rests on heavier.
- **Liquid** falls the same way. Where it cannot, liquid standing above pushes it sideways, or it looks up to 512 pixels along its row for a place to fall. A heavier liquid sinks through a lighter one.
- **Gas** lighter than `MaterialDef::AIR` (30) rises and spreads under ceilings; a heavier gas sinks and pools. A gas vanishes with the chance `fade` a step.

Liquid **never moves up and has no pressure**: two pools joined below their surfaces do not level out. A surface comes level to within a pixel over 512 pixels. Powder and liquid do not see tiles, so a level whose floor is tiles needs bedrock behind them.

#### Heat

Every pixel also has heat, moisture and charge, one byte each, in `Terrain::fields`. They are stored only where they differ from rest, in chunks of 16 by 16 pixels from a fixed pool of 4,096 (`Terrain::set_field_capacity`). A full pool refuses the write and counts it.

Heat is in steps of 8 °C from -40 °C, so 5 is 0 °C and 18 is about 100 °C. It rests at the ambient heat, 7 by default. `Terrain::set_ambient_heat` changes that, and the weather does so while it runs (15.5).

Each tick heat flows between neighbours by the smaller of their `heat_flow` values, faster upward through air, and across a gap of one empty pixel from something hot. What touches air drifts back to the ambient heat. Heat moves with matter. At most 4,096 pixels change material by heat in a tick; the rest wait for the next.

A row turns into `hot_to` at `hot_at` or above, and into `cold_to` at `cold_at` or below. A liquid freezes only from its surface down.

The heat step uses several threads once 64 chunks are in use, up to 8 by default (`sim::workers::set_threads`). The result is identical, bit for bit, on any number of threads.

#### Fire

A pixel catches when its heat reaches `ignite_at` and becomes its `burns_as` flame. A flame keeps itself hot, heats the first thing in each direction (up to two pixels away to the sides, three up and one down), and burns away with the chance `burn` a step. Fire therefore climbs, and crosses a gap of one pixel but not two.

Water beside a flame puts it out. The flame becomes char, which is rock, and the water becomes steam. `Terrain::fire` holds the look and two rules that are off by default:

- `Fire::smoke`: the chance a step that a flame fills an empty pixel beside it with smoke.
- `Fire::needs_air`: a flame with no empty pixel round it neither spreads nor burns away, and in time turns to char.

#### Water, current and growth

- **Moisture.** A row with `absorbs` drinks water lying on it and passes the wet on. More than half soaked it becomes `wet_to`; below an eighth it becomes `dry_to`. While wet it cannot pass boiling heat.
- **Electricity.** `Terrain::discharge` walks from a point through everything that conducts: water, metal, lava and anything wet. It charges and heats what it reaches, 65,536 pixels at most (`MAX_DISCHARGE`). Charge falls by a quarter each tick.
- **Growth.** A row's `grows` spreads over it where it is damp and open to the air. The engine looks at 4 regions a tick, whatever the terrain's size.
- **Reactions.** A `Reaction` says what two touching materials become, and the chance. The table holds 16 (`MAX_REACTIONS`), five of them built in: acid eats rock, dirt, sand, mud and wood. At least one of the two materials must be able to move.

#### Blasts and thrown matter

`Terrain::explode` carves a disc, heats the ground out to 2.5 times its radius, and throws loose matter and a quarter of the solids as flying pixels. They land as terrain again. At most 4,096 fly at once. Bedrock is untouched.

A row with a `blast` radius explodes when it catches, up to 64 blasts a tick. `Terrain::blasts` lists those of the last tick.

#### Wind

`Settings::wind`, which the weather sets while it runs, drifts gas, carries thrown matter, and makes flames heat more downwind than upwind. Shelter is not modelled.

#### Liquid surfaces

Liquids are drawn with a moving surface, which moves no terrain pixels. `Settings::liquid_waves` scales it, and 0 draws flat liquid.

Ripples are part of the simulation. The Wave Field (`World::waves`) holds up to 64 impulses (`MAX_WAVES`), and when full drops the weakest. Actors, solids, blasts, digging and rain add impulses; a game adds its own with `World::wave`.

#### Footprints

`Actors::set_press` says how many pixels deep an actor presses snow, 0 by default. The snow is moved to the sides, not lost. This works only in a side view.

#### Seen from above

In a `View::TopDown` world (7) there is no down, and the terrain takes its world's view:

- Powder and liquid stay where they lie. Liquid spreads only as it is poured with `Terrain::pour`.
- Gas spreads every way.
- A flame heats the four ways alike, about as much in all as from the side. Growth and drinking work from any side.
- Thrown pixels fly outward, slow down and land.
- Fragments are off.

#### Material events

`Terrain::events` reports what the simulation did in the last tick, for sounds and for noises actors hear (15.4, 16.5). There are eight kinds of `MaterialEvent`: `CaughtFire`, `Burning`, `Flowed`, `Landed`, `Boiled`, `Froze`, `Dissolved` and `Blast`. Each has a total and up to 4 groups (`MAX_EVENT_GROUPS`) with a count, a middle and the most common material. What the game does itself is not counted.

#### Regions, time and determinism

The terrain is divided into regions of 16 by 16 pixels, and a step looks only at those where, or next to where, a pixel changed. Each runs at the rate of the time bubbles at its middle, 0 to 4 steps for each of the world's. Matter in flight from a blast is not slowed.

Chances are worked out from position and tick, not from a random generator, so the same terrain at the same tick always moves the same way. Each moved pixel writes two entries to the terrain's edit log (15.2), so size `World::keep_edits` for falling matter.

The materials do not see actors: a heap can bury one, though liquid lifts and slows them (15.4).

### 13.4 Sky line

For every column of world pixels, the height of the first solid pixel from the top, in the terrain or a solid tile. Liquids and gases do not count.

- `World::sky_y` gives the height at which the sky ends in a column, infinity where nothing is solid.
- `World::exposed` says whether a point is above it.
- `World::eaves` lists up to 64 roof edges in a stretch, each at least 6 pixels above its neighbour.

Without `World::enable_sky_line` a query scans its column there and then, and `eaves` gives nothing. Turned on, the line is kept for up to 16,384 columns (`MAX_SKY_COLUMNS`); past them is open sky. Rain and lightning turn it on.

Moving Solids are not in it.

---

## 14. Lua scripting (feature `lua`)

The `lua` feature is on by default. Without it, actors can still run behaviours written in Rust (15.4).

### 14.1 Choice of Lua

The language is **Luau**, through `mlua`.

| Reason | Detail |
|---|---|
| Speed without a JIT requirement | A fast interpreter everywhere, with native code generation on x86-64 and ARM64 desktops |
| Vector value type | `vector` is a built-in value, so positions and velocities do not allocate |
| Sandboxing | Made to run untrusted scripts; there is no file or process access |

The trade-off: Luau is based on Lua 5.1, so some Lua 5.4 syntax and third-party libraries do not work.

**In a browser.** A web build of a game with `lua` needs WASI SDK 34. `voidlith web` finds it through `WASI_SDK_PATH`. A game that uses `mlua` directly must let the engine make its own Luau state first.

### 14.2 Model

Scripts drive actors (15.4) and Moving Solids (15.3). They run only inside the fixed tick, never in `draw`. A **behaviour** is a script that returns a table of optional hooks:

```lua
local Slime = {}

function Slime.spawn(self)
    self.vars.hp = 3
    self:play("idle")
end

function Slime.update(self)                 -- once a tick
    local target = world.nearest(self.pos, "player", 96)
    if target then
        local dir = math.sign(target.pos.x - self.pos.x)
        self.vel = vec2(dir * 0.6, self.vel.y)
    end
end

function Slime.hit(self)                    -- another script: slime:send("hit")
    self.vars.hp -= 1
    self.flash = 1
    if self.vars.hp <= 0 then
        self:shatter()
        self:despawn()
    end
end

return Slime
```

Load one with `Scripts::load_file`, `Scripts::load_source` or `Scripts::load_bytecode`, and give it to an actor with `Ctx::spawn_scripted` or `Ctx::attach`.

**Hooks.** The engine calls these when a behaviour defines them:

| Hook | When |
|---|---|
| `spawn(self)` | At once, when the behaviour is attached |
| `update(self)` | Once for each step of the actor's own time, normally once a tick |
| `run(self)` | A coroutine, resumed after `update` |
| `shocked`, `touched_fire`, `entered_liquid`, `left_liquid` | The elements touched the actor (15.4) |
| `ignited`, `extinguished`, `crackled` | The actor's own fire (15.4) |
| `heard(self, x, y, loudness)` | A noise reached it (15.4) |
| `frame_event(self, name)` | Its animation reached a frame event (17.1) |
| `lightning(self, pos, distance)` | Lightning struck the ground (15.5) |
| `crushed(self, solid, dir, against)` | A Moving Solid pressed it against something (15.3) |

Another script can call any other hook with `actor:send(name, ...)`.

**`self.vars` is the actor's own state.** A behaviour has up to 16 named vars, each a number, a boolean, a vector or an actor. It is the only Lua state that snapshots and World Saves hold.

The first write of a name is checked: a seventeenth name, or a value of another kind, is a script error on that line. Later writes are not checked; a bad value is reported and left out when a snapshot is taken. Vars start empty when a behaviour is attached.

**Coroutines.** `run(self)` is for sequences such as patrols and boss patterns. `wait(ticks)`, `wait_until(fn)` and `self:move_to(pos, speed)` yield until they are done.

**Broadcasts.** `Actors::broadcast` in Rust and `world.broadcast(hook, ...)` in Lua run a hook on every actor whose behaviour defines it, in run order, with up to four arguments. Up to 64 broadcasts wait for the scripts' next run, and more are refused. A broadcast from `Game::update` arrives in the same tick; one from a script arrives in the next. The queue is in snapshots.

Within a tick, broadcasts come first, then sensed events, then every `update` and `run`, then the solids' scripts.

**Rust behaviours.** `Ctx::define_behaviour` registers a type that implements `Behaviour` under a name (15.4). It shares the run order, vars and saves of Lua behaviours.

### 14.3 Bindings

| Table | Access |
|---|---|
| `self` (an actor) | Fields `pos`, `vel`, `half_width`, `height`, `gravity`, `flash`, `layer`, `density`, `health`, `flip`, `visible`, `collides`, `senses`, `ignores_liquid`, `flammability`, `hearing`, `frame_events`, `survives_level`, `material`, `vars`. Read only: `center`, `on_ground`, `hit_wall`, `facing`, `burning`, `burned`, `echo`, `anim_finished`. Methods `play`, `tag`, `has_tag`, `light`, `aim_light`, `shatter`, `overlaps`, `distance`, `send`, `move_to`, `follow`, `alive`, `despawn` |
| `world` | `spawn`, `nearest`, `find`, `solid`, `contact`, `carve`, `ignite`, `wave`, `noise`, `light_at`, `lights`, `path`, `toward`, `broadcast`, `ignite_actor`, `extinguish_actor`, `set_input`, `clear_input` |
| `solids` | `add` and `get` for Moving Solids (15.3) |
| `input` | `down`, `pressed`, `released` and `axis`, by action or key name. In the hooks of an echo, the input of its track (15.4) |
| `fx` | `shockwave`, `flash`, `shake`, `ripple`, `haze`, `trail`, `hitstop`, `impact`, `burst` |
| `draw` | `line`, `circle`, `ring` and `rect` in the world, for a number of ticks |
| `tween`, `ease` | Tweens and the curves of 10.1 |
| `material` | `load`, `wgsl` and `set` for custom materials (10.3); `self.material` draws an actor with one |
| `audio` | Sounds, music, buses, listener, reverb and material sounds (16) |
| `rng` | `range` and `chance`, from the engine's generator. `math.random` uses the same one |
| `time` | `tick`, `scale`, `set_scale`, `played`, `history_range`, rewinding (15.2) and time bubbles (15.4) |
| `weather` | The readings, read only, with `exposed` and `wind_at` (15.5) |
| `tune`, `tune_bool`, `tune_color` | Values set in the tuning panel (18.4) |

`vec2(x, y)` makes a vector. Colours are numbers, `0xRRGGBB`.

**Tweens.** `tween.new(from, to, ticks, ease)` holds no clock. Count the ticks in `self.vars` and ask `:at(age)` and `:done(age)`, so that a rewind replays it exactly. A Lua tween equals a Rust one bit for bit when both get the same `f32` numbers.

**Solids.** `solids.add(pos, size, opts)` makes a box and returns the solid, or nil and the reason. A solid has `vel`, `layer` and `color` to set, and `pos`, `size`, `pixels` and `blocked` to read. A behaviour given in `opts.behaviour`, by a map object, or with `Ctx::attach_solid` may define `spawn(self)`, `update(self)` and `crush(self, actor, dir, against)`. Solids have no `run`, `vars` or `send`.

A value of the wrong type is a script error with a file and line. Reading a field of an actor that is gone is one too; `alive()` tells.

### 14.4 Performance rules

- One call from Rust into Lua covers all the actors of a tick.
- Most actor fields are read and written without a call into Rust (14.7).
- A name passed to the engine, such as a tag, goes as a number after its first use.
- Luau's own incremental garbage collector runs with its default settings.

### 14.5 Baking and hot reload

**Development.** Scripts loaded with `Scripts::load_file` are watched. A save replaces the hooks of running actors. Their vars are kept, and `run` coroutines start again. If the file does not compile, the previous version keeps running.

**Release.** `Scripts::load_source` takes text embedded with `include_str!`. `Scripts::compile` makes bytecode for `Scripts::load_bytecode`. Bytecode must come from `Scripts::compile`: other compilers would freeze the readings of `weather` at load.

**Errors.** An error names the script, the hook and the line, and disables only the actor it happened on. The game reads errors with `Scripts::take_errors`. Attaching or reloading the behaviour starts the actor again.

### 14.6 Limits to know

**A rewind covers `self.vars` and nothing else in Lua.** A snapshot holds each actor's vars, its behaviour, its place in the run order and whether an error stopped it. It does not hold:

- **Running coroutines.** Luau cannot copy one. After a restore every `run` starts again from the top. One that must resume keeps its progress in `self.vars`. Behaviours without `run` replay exactly.
- **Variables of the script file**. They keep the values they have at the moment of the restore.

Two replays from the same snapshot and input agree, coroutines included.

**Determinism.** The order of iterating a table with keys that are not an array is not guaranteed.

**Globals.** Scripts share one global scope, so a global one script assigns changes for every script.

**In a browser:**

- Luau runs in its interpreter only.
- Scripts come from the asset pack and do not reload.
- `print` and script errors go to the console.
- A Rust panic in a function a script called stops the game.
- The browser must support WebAssembly exceptions in the `exnref` form: Chrome 137, Firefox 131 or Safari 18.4, or later.

### 14.7 Limits and costs of scripts

**Field access.** Each actor has a 64-byte row in a Luau buffer. The engine copies every row in before scripts run, and copies back the rows a script wrote. Most fields therefore cost a buffer access. `hearing`, `material`, the fields of a Moving Solid and the engine's functions call into Rust.

**The step budget.** `Scripts::budget` (1,000,000) is how many steps one call from Rust into Lua may take. The actors' hooks of a tick are one call.

A step is a loop iteration, a function call or a return. Work those do not show takes extra steps, one for about as much work as an ordinary step costs, 50 to 90 ns on the reference desktop:

| Work | One step for each |
|---|---|
| `world.carve`, `world.ignite` | 8 pixels of the box round the disc |
| `world.contact` | 32 pixels of the box |
| `world.nearest`, `world.find`, `world.light_at` | 8 actors, or 8 placed lights, passed over |
| Light, sky and liquid searches | 8 points of the terrain looked at |
| `fx.burst`, `self:shatter` | 8 particles |
| `world.set_input` | 8 ticks of input |
| `world.path`, `world.toward` | 1 cell looked at |
| Memory taken in pieces of 1,024 bytes or more | 128 bytes |
| `table.sort`; `table.find` | 1 element; 8 elements |
| `table.move`, `table.insert`, `table.remove` | 64 elements shifted |

A script over its budget is stopped and reported, and a `pcall` round the loop does not save it. The hooks after it get a fresh budget. The stop falls on the same step in every replay, unless the script was charged for memory.

Library calls can hide work that the count misses, so a call into Lua is also stopped after one second of CPU time, at a step that differs from run to run. One long library call is not interrupted. A budget of `u64::MAX` turns off both limits.

**Other limits:**

- An actor has at most 16 vars, and a game at most 32 tags.
- Names built while the game runs (`"enemy" .. i`) are each kept for good.
- Var slots are numbered in the order names are first written since the program started. Another order gives another state hash.
- Taking a snapshot costs about 0.14 µs for each scripted actor, whether or not its vars changed.
- From the fifth query of a tick, `world.nearest` uses a grid of 32-pixel cells and still returns what a full scan would. `world.find` always scans.
- Rust behaviours have `spawn` and `update` only. Alternating Lua and Rust actors in the run order is slow.

---

## 15. Simulation kit

Optional helpers for game state (`crates/voidlith-sim`).

### 15.1 Building blocks

| Type | Purpose |
|---|---|
| `Pool<T>` | Fixed-capacity storage with generational handles |
| `FrameArena` | Scratch memory emptied every tick |
| `Rng` | A small, seedable, plain-data generator |
| `Anim` | Animation playback state (17) |
| `Rewind<W>` | A ring of saved copies of a world (15.2) |
| `EditLog<T>` | The old values of a large grid's changed elements (15.2) |
| `StateHash` | A 64-bit hash for tests and replay checks |

**`Pool<T>`** takes all its memory in `Pool::new`. `Pool::insert` returns a `Handle`, or `None` when the pool is full. Handles to a removed item answer `None`, even after its slot is reused. `clone_from` copies into existing memory, which makes a pool cheap to snapshot.

**`FrameArena`** hands out `Copy` values that live until `FrameArena::reset`, or `None` when it is full. The engine owns one, `ctx.arena`, of `Config::arena_bytes` (64 KiB), and empties it before every `update`.

### 15.2 Snapshots, rewind, replays

| | Lives | Holds | For |
|---|---|---|---|
| `Snapshot` | In memory, in this session | Copies, and marks in edit logs | Rewind, scrubbing, retries |
| `InputLog` (16.1) | Memory or file | The input of each tick | Replays, tests, bug reports |
| `WorldSave` | Memory or file | Everything, self-contained | Saved games |

**The rule for a game.** Keep all state in the `Game` value and the engine, and use the engine's random generator. The game then replays exactly from the same input. Snapshots need `Game: Clone`. A game that writes `clone_from` to reuse its `Vec`s saves without allocating, as `Cave` in `examples/game.rs` does.

#### `Rewind<W>`

A ring of the newest `capacity` copies of any `Clone` world, each with its tick. `Rewind::restore` goes back to the newest copy at or before a tick.

#### Engine snapshots

`Engine::snapshot` makes a snapshot, `Engine::save` overwrites one in place, and `Engine::restore` puts one back. `Engine::record` and `Engine::rewind` do the same through a ring. A restore checks everything first; one that fails returns an error and changes nothing.

| State | How it is kept |
|---|---|
| Clocks, time scale, hit-stop, time bubbles, random generator, wind | Copied |
| Weather | Copied: one plain value of 552 bytes, thunder on its way included |
| Actors, with waiting broadcasts, events, noises and echoes | Copied: the slots ever used |
| Placed lights, timed effects | Copied |
| Lua and Rust behaviours | 272 bytes for each actor slot: behaviour, run order, error flag, 16 vars |
| Terrain pixels, tile cells, pixels of Moving Solids | A mark in an edit log |
| Heat, moisture and charge; flying pixels; Wave Field; Moving Solids' records; Fragment search | Copied |
| Sky line, walk map | Worked out again from the world |
| The game | `Clone::clone_from` |

Terrain is megabytes, so a restore undoes the logged edits since the mark. `World::keep_edits` sizes the logs, in entries: 12 bytes each for terrain, 8 for a tile map. **The default is none**, and without a long enough log a restore across an edit fails. Making the terrain again, replacing a tile map, or streaming a map in or out also cuts off older snapshots.

Not in a snapshot: particles, paint, the fluid, the camera, settings other than the wind, assets, input, and Lua state outside `self.vars` (14.6).

`Engine::state_hash` hashes the engine's part, for tests.

#### Rewind as part of play

`Config::rewind_ticks`, or `Engine::keep_rewind`, keeps a ring of that many ticks. It is off by default.

- `Time::rewind` asks to go back a number of ticks. The engine does it after the current tick. The furthest request in a tick wins.
- `Time::rewind_range` says how far back a request can reach. A request past it lands on the oldest moment.
- `Time::rewinding` holds time going back, 1 to 4 snapshots a tick (`Time::set_rewind_speed`). `Game::while_rewinding` then runs in place of `update`, and turns it off when the player lets go; the same tick plays on. The effects bus is paused meanwhile.
- `Game::rewound` gets the game as it was before, to carry over what should survive.

`Time::tick` goes back with a rewind; `Time::played` never does. Input is recorded by the second, so a session with rewinds replays like any other.

#### World Saves

A `WorldSave` holds the whole world without edit logs, so it loads in a new process: all simulation state, settings, each actor's behaviour and vars, and what `Game::save_state` returns. `Engine::save_world` also reads back the particles, paint and fluid from the GPU, which are only seen. `Engine::save_world_cpu` leaves them out.

`Engine::load_world` checks the save before it changes anything. If the save names a level, that level is entered before the tile maps are compared and `Game::load_state` runs, so a refusal by those two leaves the engine in that level with nothing else of the save. A load clears the rewind rings, and `run` coroutines start from the top.

`Ctx::save_game` and `Ctx::load_game` write and read a file at the end of the tick; `Ctx::last_save_result` reports the outcome. Writing is atomic. A `.vlsave` file is a header readable without decompression (`save::peek_header`), then a zlib payload of tagged sections with a CRC-32.

The format version is 7 (`SAVE_FORMAT_VERSION`), and versions 5 and 6 still load, except a version 5 save with a level or Moving Solids. Version 6 added levels and Moving Solids; version 7 added each player's pad to recorded input. `Config::save_version` is the game's own version string, passed back to `Game::load_state` for migration.

### 15.3 Collision

Actors are axis-aligned boxes that collide with solid terrain, solid tiles and Moving Solids (15.4). `World::blocks_walker` is what stops an actor. In a side view it equals `World::solid_box`. Seen from above, lying snow does not block an actor. Actors that collide are not solid to each other; `Actors::overlap` tests two.

A colliding actor climbs ledges of up to `Actor::step_up` pixels (2) as it walks. It steps down as far, so it stays on the ground down a slope.

#### Moving Solids

A Moving Solid is a rigid shape that blocks movement as terrain does, moves in whole pixels and never turns: a platform, a lift, a crusher. There are no joints, bounce or friction. They live in `World::solids`.

| Limit | Value |
|---|---|
| Solids at once (`MAX_MOVING_SOLIDS`) | 64 |
| Pixels of all pixel shapes (`MAX_SOLID_PIXELS`) | 65,536 |
| Bounding box of a pixel shape | 256 by 256 pixels |
| Side of a box | 65,536 pixels |
| Speed on each axis | 16 pixels a tick |
| Points on a path (`MAX_PATH_POINTS`) | 1,024 |
| Crush reports a tick (`MAX_CRUSHES`) | 64 |

`MovingSolids::add_box` makes a box, and `MovingSolids::add_pixels` and `MovingSolids::add_pixels_with` a shape of pixels. One that does not fit is refused with a `SolidError`.

**Motion.** `MovingSolids::set_velocity` holds until set again. `MovingSolids::set_path` makes the solid follow a `SolidPath`: points, a speed, a wait at each point, and `PathMode::BackAndForth`, `PathMode::Loop` or `PathMode::Once`. A solid with a path refuses a velocity.

**What stops it.** Terrain, solid tiles and other Moving Solids. A blocked solid tries again each tick, and its path waits for it.

**Actors.** A solid pushes actors in its way and carries falling actors that stand on it. Seen from above it pushes and never carries. If a pushed actor has something solid behind it, the solid does not move into it, and a `Crush` is reported each tick it presses. What happens to the actor is the game's choice: it reads `MovingSolids::crushes` in the next `update`, or scripts define `crush` and `crushed`.

**Solids move one after another, in slot order.** Two that move together are not one body: a rider that only just fits between a floor and a ceiling made as two solids is crushed. Make them one shape of pixels.

**Who sees them.** Solid queries, actors, light, particles, sound and hearing do. The materials, rain, the sky line and the walk map do not.

Time bubbles slow a solid by the rate at its centre, and it moves actors at its own rate. Solids are in snapshots, the state hash and World Saves. A rewind across the making or removal of a pixel shape needs `World::keep_edits`.

### 15.4 Actors

`Actors` is a ready-made pool of game objects, needed for Lua and optional otherwise.

An `Actor` has a position at its feet, a velocity, a box (`half_width`, `height`), a sheet and animation, a layer, up to 32 tags, an optional carried light, `health` for the game's own use. `Ctx::spawn_object` and `Ctx::spawn_from_map` make actors from Tiled objects (8.8).

#### Movement

Each tick an actor gains `Actor::gravity` (0.22 by default) and moves a pixel at a time, sideways and then up or down. Speed is held to 16 pixels a tick on each axis. `on_ground` and `hit_wall` report the result. An actor whose box is in solid ground at the start of its move is lifted to the first free place above, up to its own height.

In a `View::TopDown` world (7) the mover is another one. Gravity and `step_up` are not used, and `on_ground` is always true. The actor slides along walls. `Actor::height` is then the depth of its footprint. Its `Facing`, one of eight, follows its velocity; `Actors::face` turns it by hand.

#### Rust behaviours

A type that implements `Behaviour` has `spawn` and `update` and up to 16 named vars. Its hooks reach the actor and the world through a `Me`. A hook that panics is reported and stops only its actor, unless the program is built with `panic = "abort"`.

#### The elements

`Terrain::contact` reports what a box touches: the share in liquid and which, the depth above the feet (at most 64), whether a flame touches it, the highest heat and charge, and the gas.

An actor with `Actor::senses` set reports changes as `Sensed` events: `Sensed::Shocked`, `Sensed::TouchedFire`, `Sensed::EnteredLiquid` and `Sensed::LeftLiquid`. Rust reads them in the next `update` with `Actors::sensed`; scripts get them as hooks. A Lua behaviour that defines such a hook turns `senses` on. At most 256 events wait (`MAX_SENSED`).

Actors float unless `Actor::ignores_liquid` is set. Liquid pushes up by its density over `Actor::density` (60; water is 100) and takes a share of the speed by its `drag`. `Actors::splashes` lists up to 64 surface crossings a tick. The engine does no damage.

#### Fire

An actor with `Actor::flammability` above 0 can burn. It catches from a flame it touches, with that chance each tick; from heat at `Actor::ignition_heat` (48); from lava; from a burning actor it overlaps; or from `Actors::ignite`. It goes out after `Actor::burn_ticks` (240), in a liquid that does not burn, in rain above 0.3 under open sky, or by `Actors::extinguish`. It reports `Sensed::Ignited`, `Sensed::Extinguished` and, while it burns, `Sensed::Crackled`.

`Actors::burn_look` sets how it looks and how it spreads fire.

#### Time bubbles

A time bubble is a circle or rectangle in which time runs at a rate from 0 to 4 (6). Up to 16 exist at once, and where they overlap the rates multiply. Each actor gathers time at the rate at its centre and takes one step for each whole unit, 0 to 4 a tick. A step is its gravity, movement, animation, and `update` and `run`. Sensing and burning stay once a tick.

#### Hearing

A noise is game state, not sound, so a replay hears the same. `Ctx::noise` and `world.noise` make one; a footstep has a loudness of 1. The materials make their own from their events (13.3). A tick holds 64 noises (`MAX_NOISES`); more are dropped and counted.

A noise loses one unit of loudness every 64 pixels. Solid ground on the straight line between muffles it, down to 0.3 of itself at 16 pixels or more. Rain and arriving thunder raise a floor that drowns quieter noises. At the end of the tick, each actor with `Actor::hearing` above 0 gets one `Sensed::Heard` for the loudest noise that reaches it above both its hearing and the floor. A behaviour that defines `heard` gives its actor a hearing of 0.25 if it has none. `NoiseRules` holds the numbers and is not in snapshots.

#### Echoes

An echo is an actor driven by recorded input: a past self, or a ghost.

1. `Input::keep_history` keeps the input of the last ticks, 232 bytes each, taken at start-up. It is off by default.
2. `Input::track` copies a stretch of it into an `InputTrack`, which can loop.
3. `Actors::set_input` gives the track to an actor. Up to 32 actors have one (`MAX_ECHOES`).

While the actor's Lua `update` and `run` hooks run, `input` reads the track. Rust reads the frame with `Actors::input`. Tracks are in snapshots; the history is not.

#### Placed lights and frame events

A light placed in the world is game state: up to 256, in snapshots and saves (9.4). An actor with `Actor::frame_events` set reports the frame events its animation reaches (17.1) as `Sensed::FrameEvent`.

### 15.5 Weather

Weather that runs by itself from a climate the game picks. It is off by default, and has two parts:

- `WeatherSim` (`ctx.weather`) changes the world and is in snapshots. It needs no GPU.
- `WeatherLook` (`ctx.gfx.weather_look`) is only seen: sky tint, rain and snow particles, bolts, flashes, drips and debris. It is not in snapshots.

The weather has random generators of its own, so it does not change the game's sequence.

#### Readings and states

The engine reads seven smoothed numbers, never the state's name:

| Reading | Range | Meaning |
|---|---|---|
| `cover` | 0 to 1 | Cloud |
| `rain` | 0 to 1 | 0.2 is drizzle, 1 a downpour; none while cover is below 0.5 |
| `wind` | Vector, pixels a tick | 0.3 a breeze, 1.2 strong, 2.5 a storm |
| `gust` | 0 to 1 | How much the wind varies |
| `storm` | 0 to 1 | How often lightning strikes; limited by rain |
| `wetness` | 0 to 1 | Rises over 20 seconds of rain, falls over 60 when dry |
| `cold` | 0 to 1 | 0 at 16 °C, 0.5 at 0 °C, 1 at -16 °C |

`WeatherState` is `Clear`, `Cloudy`, `Rain` or `Storm`. A `Climate` sets the readings, length and successors of each state. `Climate::temperate`, `Climate::stormy`, `Climate::dry` and `Climate::wintry` are built in.

`WeatherSim::set_climate` turns the weather on. `WeatherSim::force` goes to a state, `WeatherSim::hold` stops changes, `WeatherSim::set` fixes the readings, `WeatherSim::strike` calls down lightning, and `WeatherSim::off` ends it. **The game must call `WeatherSim::set_focus` from its camera**, since lightning and rain fall round the focus.

#### Day, night and cold

`WeatherSim::set_day` starts a day clock: 0 is midnight, 0.25 sunrise, 0.5 noon. The sun and the moon become directional lights, and the sky takes a tint. The game's own light settings are never overwritten.

A climate has a mean temperature and a day swing. The air's temperature sets the terrain's ambient heat while the weather runs. In `Climate::wintry` still water freezes at night. From 1.6 °C down, some rain falls as snow, and at 0 °C all of it.

#### What weather does to the world

Up to 32 probes a tick, by the rain, fall along the wind over the focus's screen and one to each side. Where they land, `Rainfall` decides:

- Rain puts out burning pixels and soaks what absorbs water.
- It adds water, up to `Rainfall::max_rain_cells` (20,000) pixels at once. That water evaporates in clear weather; water the game made does not.
- Snowfall adds pixels of `Snow`, counted in the same budget.

Seven in ten strikes seek the ground and the rest are flashes in the sky. A ground strike lands on the highest open ground within 48 pixels, scorches and heats it, and discharges into it (13.3). Thunder arrives later by distance, at 4 pixels a tick, and `Strikes` holds the numbers. The weather does not push or hurt actors.

#### What it looks like

- Rain and snow fall in three depths, and none is emitted under a roof. They use particle kinds 26 to 28 and 32 to 34; bolts, drips and debris use 29 to 31. A game that uses the weather must leave those kinds to it.
- While `wetness` is above 0, ground under open sky darkens to a depth of 4 pixels and mirrors what stands on it.
- A ground strike draws a bolt and lights the scene. With a palette, an **impact frame** draws the whole picture in four of its colours for two ticks.

**Safety.** At most three flash pulses start in any second, across all strikes. `Settings::reduce_flashes`, or the player's own preference, makes each flash one soft rise and fall at 35% brightness, and turns impact frames off.

### 15.6 Walk map

A coarse grid over the terrain and solid tiles that says where an actor of a given size fits and which way it can go. It serves actors seen from above and fliers. It has no links for jumps and drops, so it does not serve walkers in a side view.

`World::enable_walk_map` turns it on for up to 4 kinds of actor (`MAX_WALK_KINDS`). A `WalkKind` is a box and `liquid_cost`, what a step in liquid costs against 1 on dry ground: 2 by default, and infinity keeps the kind out.

| Limit | Value |
|---|---|
| Cell (`WALK_CELL`) | 4 pixels square |
| Largest kind (`MAX_KIND_CELLS`) | 8 cells, 32 pixels; a bigger box is taken as 8 |
| Cells (`MAX_WALK_CELLS`) | 4,194,304; a bigger world is cut off at the bottom |
| Memory | 1 byte a cell, and 2 more for each kind |

A cell is blocked if any pixel in it is solid terrain, or a tile can collide there. A kind fits at a cell when no cell under its box is blocked. Links go to the eight neighbours, and a diagonal is open only when both cells beside the corner fit too, so a path never cuts a corner.

The map is brought up to date when it is read, only in the regions of 32 by 32 pixels that changed. It depends only on the world at that moment, so it is not in snapshots.

**Paths.** `World::paths` returns a `Paths`, or `None` while the map is off.

- `Paths::find` gives a cheapest `Path`, or `None` when there is no way or the search passes 65,536 cells (`MAX_SEARCH_CELLS`). A path keeps up to 64 waypoints; if `Path::complete` is false, search again at its end.
- `Paths::toward` gives a `Flow`, a field that leads any number of actors to one target from up to 64 cells (256 pixels) away. Up to 4 fields are kept. A field is made again when its target changes cell or the world near it changes, so replays agree.

Costs are whole numbers, 100 a straight step and 141 a diagonal, so a path is the same on every machine.

In Lua, `world.path(kind, from, to)` returns waypoints for `self:follow(path, speed)`, and `world.toward(kind, target, pos)` the next point. `kind` counts from 0.

---

## 16. Input and audio

### 16.1 Input

Games bind physical controls to named actions and read the actions. State is sampled once per tick, so `pressed` and `released` are true for exactly one tick however many frames are displayed. A tap that begins and ends between two ticks still reads as pressed, held and released for one tick. During hit-stop nothing is sampled, and presses wait for the next tick.

```rust
ctx.input.bind("jump", [Key::Space, Key::Up]);
ctx.input.bind("jump", [PadButton::South]);
ctx.input.bind_axis("move", Key::A, Key::D);
ctx.input.bind_pad_axis("move", PadAxis::LeftX);

if ctx.input.pressed("jump") { /* ... */ }
let x = ctx.input.value("move"); // -1 to 1
```

Actions are strings, not an enum, so that Rust and Lua share one set. In Lua, a name that is neither an action nor a key is a script error.

When the window loses focus, every key and mouse button is let go, and `Input::focus_lost` is true for that one tick. Pad buttons are left alone.

**Rebinding.** `Input::capture` waits for the next button press and returns it, keeping it from the game. `Input::rebind` puts a button in an action's slot and returns a `RebindConflict`, changing nothing, when another slot already holds it; `Input::swap_rebind` exchanges the two. `Ctx::rebind` and `Ctx::swap_rebind` do the same and store the result in Player Prefs (17.5), which are laid over the game's defaults after its boot closure runs.

**Players and gamepads.** Reading pads needs the `gamepad` feature (on by default, through `gilrs`).

- Up to four players (`MAX_PLAYERS`) are told apart. `input.player(n)` reads the same actions for one player. Player 0 has the keyboard, the mouse and its own pad; players 1 to 3 have a pad each.
- A connected pad is given the lowest free player when one of its buttons first goes down, or a stick or trigger first passes half way. It keeps that player until it is unplugged. A fifth pad is not read.
- A press gives a player a seat. `joined` and `left` are true for the tick in which the seat is taken or lost.
- Readers that name no player see a merged view in which all pads count as one. Lua reads only this view.
- Stick axes run from -1 to 1 with right and down positive; triggers run from 0 to 1.
- `Input::rumble(player, strong, weak, ticks)` drives force feedback. Overlapping requests keep the stronger level of each motor. Rumble stops on pause, rewind, restore and focus loss, is silent in replays, and is never game state.

**Prompts.** `input.hint("{move} MOVE  {jump} JUMP")` replaces each action with the name of its control on the device used last: `A/D MOVE  SPACE JUMP` on a keyboard, `LS MOVE  A JUMP` on an Xbox pad. `Ctx::set_button_icons` makes hints draw pictures instead. The device in use is display state: logic in `update` must not branch on it, because a replay does not reproduce it.

**Text.** `Input::text` is the text typed in this tick, at most 1,024 bytes, without control characters. `Input::composing` is the live pre-edit text of an input method and, like the device, is for display only. `TextField` is a single-line Unicode editor over these.

**Recording and replay.** `InputFrame` is everything a game can read in one tick except typed text: 232 bytes of plain data holding the merged view, the mouse, the seats and each player's pad. `InputLog` is a run of frames with typed text, the first tick and the state of the random generator at that tick.

- `Engine::record_input` starts a log and `Engine::play_input` plays one. A covered tick ignores live input; control returns by itself when the log ends.
- Playback must start from the state the recording started from: a fresh game, or a restored snapshot. Bindings are not in a log, so they must be the same.
- Logs are counted in ticks played, which a rewind does not turn back (15.2).
- The file format is `VLINPUT2`. Files that are damaged, from another format or with unknown flags are refused with a reason, never a panic.
- A log holds at most 1 GiB of frames (4,628,197 ticks, 21.4 hours at 60 ticks a second) and 1 MiB of typed text. `Engine::diagnostics` reports a log that reached a limit.

**Echoes.** `Input::keep_history` keeps the input of the last ticks, and `Input::track` copies a stretch of it into an `InputTrack` that can drive an actor (15.4).

### 16.2 Audio

Sound is mixed on the CPU into 64 voices (`MAX_VOICES`). With the `audio` feature the mixer runs in the system device's callback, through `cpal`; the game sends it commands through a queue and never waits for it. The audio thread neither allocates, frees nor locks: ended sounds are handed back to the game thread to be dropped.

Sound is not game state. It is not in snapshots, and nothing in `update` can depend on it. A replay plays its sounds again.

**Sounds.**

| Kind | Made by | Notes |
|---|---|---|
| Decoded | `Sound::load`, `Sound::from_bytes`, `Sound::from_samples` | WAV (PCM of 8, 16, 24 or 32 bits, or 32-bit float) and Ogg Vorbis, told apart by content. Of more than two channels the first two are kept. |
| Streamed | `Sound::load_stream`, `Sound::stream_ogg` | Ogg Vorbis decoded while it plays, for music. Each play has a ring of half a second. |
| Chip voice | `Sound::tone` | A pulse, a triangle or noise computed in the mixer. |
| Song | `Song::load` | Patterns of notes on chip voices and recordings, played as one voice. |

Ogg needs the `ogg` feature (on by default). A cut short, damaged or chained Ogg file is an error. A streamed voice whose ring runs dry is silent, keeps its place, and is counted by `Mixer::underruns`. Without a sound device, and in a browser, streams are decoded by the game's frame, so a game that stops running frames falls silent after half a second. Starting a stream decodes a quarter of a second on the calling thread, so short effects belong decoded.

**Playing.** `ctx.audio.play(&sound)` returns a `VoiceId` at once. `Play` sets the details:

```rust
let id = ctx.audio.play(Play::new(&sound).volume(0.5).pan(-0.3).pitch(1.2));
ctx.audio.play_music(Play::new(&theme).loop_from(88_200), 2.0);
```

- Volume is 0 to 16, with 1 as recorded; pitch is 0.01 to 16. Pan is a balance: towards one side, the other is turned down.
- `Play::loop_between` and `Play::loop_from` loop part of a sound, in frames; what lies before the loop plays once as an introduction.
- There are three buses, `Bus::Music`, `Bus::Effects` (the default) and `Bus::Interface`, and a master volume. The sum is clamped to full scale.
- Changes of volume, stops and pauses are spread over 5 ms so that they do not click. A sound's first sample is exact.
- One sound, one bus or everything can be paused, independently.
- With all voices in use, a new sound replaces the oldest one that does not loop, or the oldest loop if all do.
- The command queue holds 1,024 commands. Past that a command is dropped and counted by `Audio::dropped_commands`.
- With no device, every call returns normally and does nothing.

`Audio::play_music` cross-fades linearly from the piece playing; `Audio::cross_fade` uses equal-power fades.

**Chip voices and envelopes.** `Tone::pulse(duty)`, `Tone::triangle()` (32 levels), `Tone::noise(hertz)` and `Tone::short_noise(hertz)` (a 15-bit shift register, as in the NES) hold no samples. `Play::note` sets the pitch by note number: 60 is middle C and the sound's own pitch, 69 is A at 440 Hz for a tone. `Play::envelope` gives any voice an attack, decay, sustain and release, and `Play::hold` lets the note go by itself. An unlooped tone with no hold lasts a quarter of a second.

**Songs.** `Audio::play_song` plays a `Song` on the music bus. The song is worked out into a table when it is read, so any place in it can be reached with one lookup. It is kept in time with the game's ticks: after a rewind, a scrub or a restore the engine moves it to that tick's place, and it plays the same samples again. A song that has stopped is forgotten, so a rewind does not bring it back.

A song file is text, read from the `tune 1` format:

```
tune 1
speed 6                      # game ticks a row, 1 to 255
voice lead pulse duty 0.25 release 0.05
voice drum noise volume 0.2
pattern a
C-4 v12  | F-1
...      | ...
E-4 u50  | ---
order a a
loop 0                       # back to entry 0 of the order; leave out to end
```

- There are 1 to 16 voices, all declared before the first pattern. The waves are `pulse`, `triangle`, `noise`, `noise-short` and `sample <name>`, a decoded sound already added to the `Audio`. Options are `duty`, `attack`, `decay`, `sustain`, `release` and `volume` (0.25 by default).
- A cell is a note (`C-4` is 60, `F#3`), `...` for nothing, `---` to let go or `===` to cut, then an optional `@voice` and one optional effect.
- Effects: `v<0-15>` level, `a<x><y>` arpeggio, `u<n>` and `d<n>` slides in hundredths of a semitone a tick, `b<s><d>` vibrato.
- A bad file is refused with its line, column and what was expected.

**Lua.** The `audio` table mirrors these calls. Its sounds are named with `ctx.audio.add` or `ctx.audio.load`.

**Testing.** `Audio::offline(rate)` returns an `Audio` and an `AudioOutput` the caller renders, through the same queue a device uses and without the `audio` feature.

### 16.3 Sound with a place in the world

`ctx.audio.play_at(play, pos)` starts a sound at a world position and `Audio::set_position` moves it. The game sets the listener each tick with `Audio::set_listener`. Until it does, sounds are heard as if from their own place. At most 64 sounds with a place are followed.

At the end of each tick the engine works out what is heard of each one, from `ctx.audio.hearing`:

| Field of `Hearing` | Default | Meaning |
|---|---|---|
| `near`, `far` | 48, 420 px | Full volume within `near`, silent from `far`, a straight line between |
| `pan_width` | 240 px | Horizontal offset at which a sound is wholly on one side |
| `walls`, `wall` | on, 16 px | Solid ground on the line to the listener that muffles as far as it goes |
| `wall_volume`, `wall_cutoff` | 0.3, 500 Hz | What is left of a fully muffled sound |
| `around`, `bend` | off, 160 px | Hear round corners by this walk kind; the detour that muffles as much as `wall` does |
| `reverb`, `room` | off, 160 px | Set the reverb from the space around the listener; the distance that counts as large |
| `reverb_amount`, `reverb_seconds` | 0.35, 1.8 s | The reverb of a large, closed room |

**Walls.** `World::solid_between` walks the straight line and counts the pixels of solid terrain and tiles. This uses the CPU's copy of the world (rule R7), so digging a wall away lets the sound out. Muffling of a playing sound changes by at most a tenth a tick, so a wall that comes or goes is heard over ten ticks.

**Round corners.** With `around` set to a walk kind and the walk map on (15.6), a muffled sound is also looked for along the open way round, and the louder of the two is heard. The way must lie within 256 pixels of the listener. Sound uses one of the four flow-field slots (`MAX_FLOWS`), so a game with four chasing targets makes fields anew every tick. An actor does not block the way.

**Reverb.** There is one reverb for the whole mix. `Audio::set_reverb(amount, seconds)` sets it by hand; with `hearing.reverb` on, eight rays from the listener set it from the size and openness of the room. The effects bus feeds it whole and the other buses not at all, which `Audio::set_bus_reverb` changes; `Play::reverb` adds a send of its own, from -1 to 1. At an amount of 0 the mix is untouched.

**Time bubbles.** A sound with a place plays at its pitch times the rate of the time bubble it is in (6), and is held in a frozen one. Sounds without a place are not affected.

There is no Doppler shift and the listener has no facing.

### 16.4 Weather sound

`ctx.audio.weather` is a `WeatherSounds`. It is empty by default, and then nothing plays and no ray is cast. `WeatherSounds::made()` fills it with loops the engine makes from noise.

- **Rain.** A light and a heavy loop, at `rain_volume` (0.6) times the rain reading, cross over between rain 0.25 and 0.75. The share of rain that falls as snow is silent.
- **Wind.** One loop follows the wind at the listener, gusts included, at full `wind_volume` (0.5) from `WIND_FULL` (2.5 pixels a tick).
- **Thunder.** A clap plays when the sound of a strike arrives (15.5), panned to its side, and duller and lower with distance.
- **Shelter.** Three rays of 160 pixels (`SHELTER_REACH`), up and 45 degrees to each side, find how covered the listener is. Under full cover the weather keeps 0.3 of its volume and is low-passed at 600 Hz.

The listener is the one of 16.3, or the weather's focus while none is set.

### 16.5 Material sound

The materials can be heard from where they act. `ctx.audio.materials` is a `MaterialSounds`, empty by default; `MaterialSounds::made()` or `set_made(true)` fills every kind that has no sound with one the engine makes from noise. The sounds come from what the materials report each tick (`Terrain::events()`, 13.3) and are sounds with a place (16.3).

| Kind of `MaterialEvent` | Plays as | Volume | Full at | Least | Gap |
|---|---|---|---|---|---|
| `Burning` | loop | 0.5 | 160 | 4 | |
| `Flowed` | loop | 0.4 | 200 | 12 | |
| `Dissolved` | loop | 0.4 | 40 | 2 | |
| `CaughtFire` | brief | 0.6 | 24 | 1 | 6 |
| `Landed` | brief | 0.35 | 24 | 1 | 4 |
| `Boiled` | brief | 0.5 | 16 | 1 | 5 |
| `Froze` | brief | 0.4 | 16 | 1 | 6 |
| `Blast` | brief | 0.8 | 4 | 1 | 8 |

"Full at" and "Least" count the pixels in a group of events: the count that gives the whole volume, and the count under which nothing is heard. Volume grows with the square root of the count. "Gap" is the fewest ticks between two plays of one brief sound, so poured sand patters rather than buzzes.

- Lasting kinds are loops, at most two a kind (`LOOPS_A_KIND`), at the groups nearest the listener. A loop follows its group.
- A kind can have a sound of its own on one material: `set((MaterialEvent::Burning, Material::BurningOil), sound)`. Other materials use the kind's.
- `set_splash` gives a sound to every Splash, an actor crossing a liquid's surface (15.4), and `set_splash_in` to those in one liquid. Volume follows the speed of the crossing.
- Material sounds hold at most 16 voices (`MATERIAL_VOICES`). A sound that finds them taken is not played.
- Each start varies in pitch by up to 8%, from a generator separate from the game's.

---

## 17. Assets

### 17.1 Formats

| Asset | Source |
|---|---|
| Sprites and sheets | `.aseprite`; `.png` alone, with an Aseprite JSON sidecar, or cut as a grid |
| Animations | Aseprite tags with direction, repeat count and frame durations; events from user data |
| Pivots, boxes, panels | Aseprite slices |
| Lighting data | Aseprite layers, or side files beside a PNG or tileset image |
| Tile maps | Tiled `.tmj`, `.tsj`, `.tmx`, `.tsx`, templates `.tx` and `.tj`, `.world` |
| Palettes | `.hex`, `.gpl`, PNG strip, Aseprite palette |
| Fonts | Glyph grid in PNG or Aseprite; BMFont `.fnt` |
| Shaders | `.wgsl` |
| Scripts | `.luau`, `.lua` |
| Audio | `.wav`, `.ogg`, tracker songs (16.2) |
| Tuned values | `.json` (18.4) |

The `aseprite` and `tiled` features gate those loaders; both are on by default.

**PNG sheets.** `Assets::load_sheet` reads a PNG's `<stem>.json` when it is an Aseprite sidecar naming that image: frames in the array or hash layout, trimming, tags, slices and events. A sidecar with rotated frames is refused. Otherwise, with `LoadOpts::grid`, the PNG is cut into cells; clear cells are dropped, and grid row *n* becomes a looping tag `row<n>` at 100 ms a frame. Otherwise the PNG is one still frame.

**Aseprite layers.** A layer named `normal`, `emissive`, `occluder`, `height` or `gloss`, in any letter case, is data and never part of the picture.

- `normal`: red is right, green is up, (128, 128) is flat. Unpainted pixels are flat.
- `emissive`: the pixel glows in its own colour, as strongly as the layer's brightest channel.
- `occluder`: a painted pixel blocks light and collides particles.
- `height` is the source for generated normals (17.2), and `gloss` the strength of specular highlights.

Hide the data layers when saving. With every one hidden, the picture comes from the file's own flattening with all blend modes; with one visible, colour layers are stacked with plain alpha blending.

**Side files.** `name.png` takes the same data from `name_n.png`, `name_e.png`, `name_o.png`, `name_h.png` and `name_g.png`, each of the image's size. A Tiled tileset image does too.

**Tags and events.** A tag plays as Aseprite plays it: forward, reverse, ping-pong or ping-pong reverse, for its repeat count (0 is forever; each way of a ping-pong is one pass). A cel's user data text is an event on that frame, and a tag's an event at the start of each pass. `Anim::events` lists the events the last tick reached, none skipped by a long tick. An actor with `frame_events` on reports them as `Sensed::FrameEvent` (15.4).

**Slices.** A slice named `pivot` sets the pixel that lands on the draw position. Every slice is kept with its user data and its key for each frame, relative to the pivot; `SpriteSheet::hitbox` and `SpriteSheet::hurtbox` read the usual two. A slice with nine-slice data makes a `Panel` (8.4), found with `SpriteSheet::panel`.

**Tiled.** Maps can be fixed or infinite, with layer data in CSV, XML or base64, plain or compressed with zlib, gzip or zstd. `assets/tiled/voidlith.tiled-project` declares the classes the engine reads. 8.8 covers how maps are drawn and entered.

**Palettes.** `Palette::load` reads 1 to 256 colours, in file order, with the ramps the file declares (9.13); ramps are guessed when it declares none.

| Kind | Ramps |
|---|---|
| `.hex` | A line `ramp RRGGBB RRGGBB ...` |
| `.gpl` | A comment `# ramp RRGGBB ...` |
| PNG strip | Each row of cells, when there is more than one row and column |
| Aseprite | `ramp` lines in the sprite's user data |

The decoders are in `voidlith-sim` and need no GPU.

### 17.2 Automatic normals

Normals can be generated when an image loads, at no cost while drawing. `LoadOpts::normals` chooses how, and a Tiled tileset or tile takes the same as a `normals` string.

| `Normals` | Tiled | Result |
|---|---|---|
| `Normals::Flat` (default) | `flat` | Flat, unless there is a height or painted normal map |
| `Normals::Bevel(px)` | `bevel:N` | A rounded edge from the silhouette, 1 to 16 pixels deep |
| `Normals::FromHeight` | `height:S` | A gradient of the `height` layer or `_h.png` |

A painted normal wins at every pixel that has one. Normals turn with a rotated sprite.

### 17.3 Two modes

| | Development | Release |
|---|---|---|
| Files | Loose, in `assets/` | Loose beside the binary, or one pack inside it |
| Hot reload | On in debug builds | Off |

`voidlith package` builds the game in release mode and copies the binary and `assets/` into `dist/<name>-<version>-<os>/`. `voidlith package --embed` puts the files inside the executable instead.

In a release build the embedded pack wins over loose files. In a debug build a loose file wins, so editing still works. A web build does not use it; `voidlith web` writes an `assets.pack` that the page fetches (3). The atlas is packed at start-up and scripts ship as source in every mode.

### 17.4 Compile-time handles

The engine does not generate typed constants for assets. Files are named by path at load, and `voidlith check` finds broken ones before a game runs: maps, sheets, palettes, tuning files, shaders, sounds and, with its `lua` feature, scripts.

### 17.5 Errors

Loaders return a `Result` whose error names the file and the reason. A failed reload keeps the last good version and is reported through `Assets::errors`; `Engine::diagnostics` gathers the errors of every subsystem, and `Engine::assert_no_errors` lets a test end on them.

**Where a game finds its files.** Paths are relative to the folder that holds `assets/`. When `voidlith::run` starts in a folder without `assets/`, and the executable's folder has one or the files are embedded, it moves there first. A shipped game therefore runs from any folder.

**The player's folder.** What the player makes is kept apart from the game's files:

| System | Folder |
|---|---|
| Linux | `$XDG_DATA_HOME/<game>` or `$HOME/.local/share/<game>` |
| Windows | `%APPDATA%\<game>` |
| macOS | `$HOME/Library/Application Support/<game>` |
| Browser | `localStorage`, keyed `<game>/<name>`, about 5 MB for an origin |

`<game>` is `Config::app_id`, or the title when it is not set. Changing it loses every player's files. `ctx.user_files()` reads, writes and removes files there. Names are plain relative paths, and desktop writes are atomic. `HeadlessGame` and `Engine::new` never choose a folder, so tests cannot touch real files.

A game started where both `assets/` and `Cargo.toml` are found is in its source folder, and bug reports and clips go beside it. Anywhere else, their relative folders lie in the player's folder; with no such folder they are refused with a reason.

**Player Prefs.** `PlayerPrefs`, stored as `prefs.json`, holds volumes, window mode and vsync, language, comfort settings, control bindings and an object of the game's own. It is applied before the boot closure runs and is separate from World Saves, so loading a save never changes a player's settings (ADR-0015). `Ctx::prefs` reads it, and changes made through `Ctx::prefs_mut` are applied and saved. Unknown keys are kept. An unreadable file is copied to `prefs.json.bad` and defaults are used.

The comfort settings `reduce_flashes` and `shake_scale` act only on the picture, never on the simulation. Flashes are reduced when either the game or the player asks.

**Localization.** String tables are flat JSON files, `assets/lang/<code>.json`. `Ctx::tr` and `Frame::tr` look a key up in the active language, then the default (`en`), then return the key itself, and fill in `{name}` placeholders. `validate_locales` finds missing keys and characters the fonts lack. Plural rules, right-to-left text and font fallback are out of scope (ADR-0016).

### 17.6 Asset limits

**Hot reload.** `HotReload` watches art, maps, palettes, shaders, scripts and the tuning file behind one switch, `hot_reload.enabled`. It is on by default in debug builds only. Off, it makes no file system call.

- Files are looked at every 30 displayed frames. With the `hot-reload-notices` feature (on by default, not on the web) a save is seen on the next frame. Both work while the game is paused.
- A file is decoded completely before anything is replaced, so a broken file changes nothing. Each subsystem keeps a bounded list of errors: 64 for assets and for scripts, 8 for shaders and for tuning.
- Sprites and frames keep their ids. Playing animations of live actors find their tag again by name; a tag that is gone falls back to the sheet's first and is reported.
- A reloaded map keeps its index. `Game::map_reloaded` is called before the next `update`, so the game can rebuild what it made from the map's objects. Tiles changed with `set_cell` are lost.
- Reloads are not in the input log. A replay uses the files as they are now.
- Only assets loaded through the store (`ctx.assets`) are watched, not those from the free functions `load_png` and `load_aseprite`.

**Ids and memory.**

- Sprite and sheet ids have no generation. A freed id shows the placeholder, and after reuse shows the new owner's image.
- The atlas never moves sprites, so a long session of loading and freeing mixed sizes can fragment it. When it is full, loaders return an error and give back what they took. If it fills during a reload, what was already rewritten stays rewritten.
- The lighting atlas has the size of the colour atlas (16 MiB for each page of 2,048 by 2,048) once any sprite needs it.
- `World::tilemaps` keeps an empty place for an unloaded map until another takes it. A rewind cannot bring the map back.

**Tiled maps.**

- A map is at most 65,535 tiles on a side, and a layer at most 2^28 cells.
- Chunks of a tile layer stay on the GPU once seen, 256 KiB each, until the map is unloaded.
- An infinite map covers only the chunks it was saved with; `set_cell` outside them does nothing.
- A tile's picture reaches at most 7 cells (`MAX_REACH`) past its own to the right and up.
- Not read: `renderorder`, `tileoffset`, `tilerendersize`, `fillmode`, `objectalignment`, parallax on object layers, and custom properties of groups.
- A tile object with a polygon collides over its bounding box, and collision boxes do not follow an object the game moves.
- The `aseprite` property lights only tilesets made from one image. It replaces the image's side files.

**Sheets and palettes.**

- Frame events share the queue of 256 sensed events a tick (`MAX_SENSED`); what does not fit is dropped and counted.
- A panel is cut from one frame, the first with nine-slice data. Edges and middle repeat; they are not stretched.
- A PNG palette of several rows always reads its rows as ramps, and an indexed PNG's own colour table is not read.

---

## 18. Debug tooling (feature `debug-overlay`)

| Tool | Default key | Section |
|---|---|---|
| Stats, frame graph and error panel | game's choice | 18 |
| GPU time per pass | with the stats | 18.1 |
| Buffer inspector | game's choice | 18.2 |
| Time controls and rewind scrubber | F5 to F11 | 18.3 |
| Tuning panel and actor inspector | F3 | 18.4 |
| Clips | F12 | 18.5 |
| Bug reports | F4 | 18.6 |
| Object Editor, Sheet Editor | tabs of the tuning panel | 18.7, 18.8 |

The panels need `debug-overlay`; time controls, clips and bug reports have features of their own (`rewind`, `clips`, `bugs`). All are on by default, and each does nothing until a game turns it on or opens it.

`Settings::show_stats` shows frame, update and draw times, GPU times and counts, with a graph of the last 240 frames. An average hides a slow frame, so `Engine::stats` keeps the last 1,024 samples of each measure whole in a `TimeRing`, which gives p50, p99 and maximum.

Under the graph, the error panel lists up to eight errors from assets, scripts, tuning and shaders, with a count of the rest and a `clear` button.

`VOIDLITH_FRAMES=n` runs a windowed game for *n* frames and prints both reports. With it, `VOIDLITH_SCREENSHOT` saves the final image at virtual size, without the overlay, and `VOIDLITH_OUTPUT_SCREENSHOT` the upscaled picture with it.

### 18.1 GPU time per pass

While `Settings::show_stats` or `Settings::gpu_timings` is on, each pass writes a timestamp when it begins and ends. `Renderer::gpu_times` has a row for each of 24 stages in pipeline order, from `opaque` to `debug`, then one for each custom pass, at most 16. A stage that did not run reads zero.

Results are read back without waiting, a few frames late; `Renderer::flush_gpu_times` waits, for benchmarks. On an adapter without timestamp queries nothing is reported and passes run as usual.

### 18.2 Buffer inspector

`Settings::buffer_view` shows one of the renderer's buffers in place of the finished image. The quantizer does not run, so palette and dither never touch a debug view; every other pass runs as usual. `buffer_view.next()` steps through the views; the engine reserves no key for it.

| `BufferView` | Shows |
|---|---|
| `Albedo` | Base colour as stored |
| `Normal` | x and y as stored; a flat surface is (128, 128, 255) |
| `Material` | Red is emissive strength, green occluder, blue lit amount |
| `Depth` | Brighter for higher layers, black where nothing was drawn; not linear |
| `Sdf` | Distance to solids: orange inside, blue outside, a band every 8 pixels |
| `Light` | Direct and global light; white while lighting is off |
| `Lit` | The image the quantizer receives |
| `Gi` | The light global illumination added |
| `History` | Sprite trails |
| `Distortion` | Red is push along x, green along y, mid grey none, full range at 8 pixels |
| `Fluid` | Smoke and heat |
| `Volumetrics` | Light shafts |
| `Gloss` | Specular gloss |
| `FrameHistory` | The stored previous frame |
| `Fog` | Fog of war: black unexplored, grey explored, white visible |

A buffer whose feature did not run is black, or grey for `Distortion`. `HeadlessGame::save_buffers` writes every view as a PNG file.

### 18.3 Time controls and the rewind scrubber

`Config::time_controls(ticks)` keeps that many ticks of history: a snapshot before each tick (15.2) and its input. Off, the cost is one test a tick.

| Key | Action | Call |
|---|---|---|
| F5 | Pause and resume | `Engine::pause`, `Engine::resume` |
| F6 | Step one tick | `Engine::step_tick` |
| F7, F8 | Slower, faster: 1, 0.5, 0.25, 0.1 | `Engine::set_debug_speed` |
| F9, F10 | Scrub back and forward; with Shift, five ticks a frame | `Engine::scrub_by`, `Engine::scrub_to` |
| F11 | Replay the recorded input from here | `Engine::replay_recorded` |

The keys act once for each press since the last frame, also while paused. They are in `engine.timeline.controls.keys`, can be turned off, and reach the game as ordinary input. A line at the bottom of the screen shows the state and the place in the history.

- **Scrubbing** pauses the game and shows it exactly as it stood. Nothing is dropped, so every kept moment can be reached again, forwards too, across a rewind the game made itself.
- **Resuming** goes on from the moment shown, and replaces the old future tick by tick. An edit made through `Engine::edit_state` drops that future at once.
- **Replaying** runs the same input through the code as it is now.

The game cannot see the debug speed.

A game that edits terrain or tiles must keep an undo log long enough for the history (`keep_edits`, 15.2), or scrubbing across an edit fails with a message. Particles in flight and Lua coroutines are not in snapshots, and neither is a camera the game keeps outside its state. Entering a level cannot be scrubbed past.

### 18.4 The tuning panel

F3, or Select and Start together on a pad, opens a panel for changing numbers while the game runs. It stands on the right of the window, or on the left with `Engine::set_tune_side`. A press that begins on the panel, and keys typed into it, never reach the game or a recording.

**The game's values** are registered where they are used, from Rust or Lua:

```rust
let jump = ctx.tune("hero.jump", 4.0, 0.0..=10.0);
let glow = frame.tune_color("lamp.colour", Color::WHITE);
```

The first call registers the name, default and range; later calls read the present value. Names are grouped by what comes before the first dot. There are at most 256 (`MAX_TUNED`). Past that, or when a name is asked for as another type, the call returns its default and reports an error once. Without the `tuning` feature the calls return their defaults.

**The engine's settings** come next, every field of `Settings` in groups. Settings and tuned values are like code: they are not in snapshots, and scrubbing does not undo them. The `world` group (weather, wind, time of day) is state, so an edit there goes through `Engine::edit_state` and drops the recorded future.

**The actor inspector.** With the panel open, a click in the world selects the front actor under the mouse. Its fields and Lua variables, up to 16, can be edited, and while the game is paused it can be dragged. These edits are state.

**The tuning file.** `ctx.load_tuning(path)` applies a JSON file; call it last in the boot closure. Its `settings` section uses the engine's names and its `tune` section the game's. It works without `debug-overlay`, so tuned values can ship. Edits to the file apply while the game runs, and only to names whose values changed in it.

The panel's Save row writes back what differs from the code's defaults, keeping the order and any keys it does not know. A number out of range is clamped, and an unknown name or a wrong type is skipped, each with a message.

**The debug layer** is what the tools draw on, and games can use it. `Frame::debug_rect` and `Frame::debug_text` draw in window pixels after the upscale, never quantized or scaled. The layer holds `GfxConfig::max_debug` rectangles and glyphs a frame (8,192 by default); the rest are dropped and counted. Up to 256 boxes and 256 labels can also be anchored in the world. Without `debug-overlay` the calls compile and do nothing.

### 18.5 Clips of the last seconds

`Config::clips(seconds)` lets a game save its last seconds as a looping GIF, after the fact: with F12, `Engine::save_clip`, or `Ctx::save_clip` from `update`. A clip goes to `clips/clip-NNN/` (17.5 says where).

A clip is not a recording of the screen. A worker thread builds a second, headless engine, loads a recent checkpoint, replays the input since, and draws the frames.

Checkpoints are World Saves kept in memory, taken every 2 to 5 seconds with a GPU readback that does not stall (ADR-0004). Three are kept, or more for windows over ten seconds. Input older than the window is dropped, so memory and drawing time do not grow with the session. Before the first checkpoint, a clip is replayed from the first tick.

- Clips have a frame for every second tick, 30 a second.
- A clip shows the world without the HUD or debug layer.
- `ClipOptions` has `scale` (3 by default), `seamless` (off), which ends the clip where it best meets its first frame, and `keep_frames` (off), which keeps the PNG frames.
- The palette is the GIF's colour table, so no colour is lost. With the palette off, or a colour outside it, the clip is saved as PNG frames and says why.
- Setup outside `Config` must go through `Engine::setup`, so that the worker's engine gets it too.
- A clip can differ from what was seen if something outside the recorded input changed the world after the checkpoint, such as a reloaded file.
- One clip is drawn at a time. Clips are not available in a browser.

### 18.6 Bug reports

A bug report is one `.vlbug` file that plays a bug again. It holds a World Save from a little before the bug, the input from there to the moment of the report, and diagnostics: versions, system, GPU, ticks and the current errors.

- `Config::bugs(seconds)` keeps the rolling checkpoints of 18.5. Without it a report can still be written, but holds only the present moment.
- F4, `Engine::save_bug_report` or `Ctx::save_bug_report` writes one, by default to the next free `bugs/bug-NNN.vlbug` (17.5). Writes are atomic.
- When a desktop game panics, `voidlith::run` writes a report with the panic's message and then lets the panic go on. Replayed from a checkpoint, it panics again at the same tick. A build with `panic = "abort"`, and a web build, write none.
- `BugReport::load` reads a file and `Engine::load_bug_report` restores it and queues its input, pausing at the reported tick when the time controls are on. `Engine::replay_bug_report` runs it to the end at once.

A report needs the game version that made it, or one whose saves and input formats are compatible.

### 18.7 The Object Editor

The Object Editor, the `objects` tab of the tuning panel, moves, resizes, adds, deletes and changes the objects of the entered level (8.8) in the running game. It does not paint tiles. It needs the `tiled` feature.

**The file is the only truth.** An edit is written to the map's Tiled file, and the map is loaded again from it, as if saved from Tiled (ADR-0009). There is no level format of the engine's own.

- One gesture is one write and one undo step. Ctrl+Z undoes up to 64 edits; entering a level empties the list.
- The file is read before each write, so a save made in Tiled meanwhile is kept. Only the edited fields change; order and layout stay.
- An undo that would overwrite a later save from Tiled is refused, and so is an edit whose result would not load. A refused edit changes nothing.
- `.tmj` and `.json` maps can be edited. `.tmx` maps are read-only.

**In the tab** every object is drawn as a box with its class name. A click picks the smallest object under the mouse, and another click at the same place the next. Drags snap to the tile grid, or to pixels with Shift. Numbers, switches, colours and enum choices are edited in place; other strings, files and object references are shown only.

Classes come from the engine's Tiled project and from the game's own: the first `.tiled-project` file in the map's folder or a folder above it.

**From code**, `Ctx::move_object`, `Ctx::resize_object`, `Ctx::add_object`, `Ctx::delete_object`, `Ctx::set_property` and `Ctx::undo_edit` do the same without `debug-overlay`.

### 18.8 The Sheet Editor

The `sheets` tab of the tuning panel cuts and times PNG sheets. It lists the sheets the game has loaded and draws the chosen one with its frames outlined, while the chosen tag plays in the world, lit and on the palette. It needs the `aseprite` feature.

It edits the grid (frame size, margin, spacing), tags (add, rename, delete, range, direction, repeat), frame durations (1 to 65,535 ms) and the pivot.

Edits are written to the sheet's JSON sidecar (17.1, ADR-0010) and the sheet is loaded again at once. A PNG without a sidecar gains one on its first edit. Only sidecars the engine wrote can be edited: one from Aseprite or another exporter is read-only, because its next export would overwrite the change.

Writes, refusals and undo follow the rules of 18.7, and both editors share one undo list. The same edits can be made from code, starting with `Ctx::set_sheet_grid`.

---

## 19. Performance and testing

### 19.1 Reference setups

| Name | Virtual size | Internal size, with the guard band |
|---|---|---|
| R1 | 320×180 | 384×244 |
| R2 | 640×360 | 704×424 |

### 19.2 Budgets (all targets)

These are the targets the engine is designed to. 19.5 has what was measured; the integrated-GPU targets have not been measured.

| Measure | Target |
|---|---|
| Engine overhead for an empty frame, CPU | ≤ 0.2 ms |
| Recording 100,000 dynamic sprites, one thread | ≤ 1 ms |
| The same split across threads (8.2) | at least 1.5 times faster |
| 1,000,000 moving sprites, desktop | 60 frames a second |
| Full pipeline at R1, integrated GPU | ≤ 4 ms GPU |
| Full pipeline at R2, integrated GPU | ≤ 8 ms GPU |
| 1,000,000 particles with collision, desktop | ≤ 2 ms GPU |
| Draw calls in a typical frame | under 40, whatever the sprite count |
| Heap allocations per frame after warm-up | 0 |
| 100,000 pixels of moving material, CPU | ≤ 2 ms a tick |

The allocation target covers the engine's own code, simulation, scripts, tools and mixer included. `wgpu` allocates when a frame is submitted, and that is not counted.

### 19.3 Tests

`node scripts/check.mjs` runs everything a change must pass: the workspace build, lean builds of the feature combinations, documentation checks, a model check of the rolling checkpoints, and the tests. The tests run through `scripts/run-tests.mjs`, which runs several test programs at a time. With `VOIDLITH_NO_GPU=1` tests that need a GPU are skipped, each with a line saying so. GitHub Actions runs the script that way on every pull request and on `main`; the tests that need a GPU run only on a machine that has one.

| Test | Method |
|---|---|
| Golden images | Fixed scenes rendered off screen and compared with `tests/golden`. At most 2/255 of difference per channel, on at most 0.1% of the pixels. |
| Zero allocation | A counting allocator asserts that warm frames and ticks do not allocate (`tests/no_alloc.rs`). |
| Determinism | A recorded session, played again in a fresh game, must give the same state hash at every frame (`tests/game.rs`). |
| Capacity | Buffers are overflowed on purpose; drops are counted and nothing panics. |
| Hot reload | A broken file must leave the last good version active. |
| Shaders | Every engine shader is compiled when the renderer is made; `voidlith check` validates a game's with `naga`. |

State hashes are compared within one platform. The day clock and the screen shake use the platform's `sin` and `cos`, so a hash may differ between platforms, and none is stored as a golden value.

A game has the same tools. `HeadlessSim` steps the simulation alone, `HeadlessGame::without_gpu` plays the whole game with no GPU, and `HeadlessGame` renders it too.

The examples run in a window, or as a scripted run that writes screenshots:

```
cargo run --release --example game
cargo run --release --example game -- --headless <dir>
cargo run --release --example game -- --replay <dir>/game_input.rein
cargo run --release --example showcase -- --room 9
```

### 19.4 Benchmarks

Measurements that are not checks are ignored tests, run by hand in a release build:

```
cargo test --release --test chip -- --ignored --nocapture cost
```

`audio_stream`, `song` and `sound_round_corners` have a `cost` test as well, and `echoes` has `what_echoes_cost`. Tests with a time budget, such as those of `light_at` and `fragments_limits`, hold it in release builds. The scripted run of the `game` example prints the GPU time of each pass, and `game -- --bench-save` times World Saves and clips.

**Build profiles.**

| Profile | Use |
|---|---|
| `release` | Thin LTO. Every figure in 19.5 comes from a release build unless it says otherwise. |
| `release-min` | The smallest stripped executable: size optimization, fat LTO, one codegen unit, `panic = "abort"` (so no panic reports, 18.6) |
| `profiling` | `release` with line tables, for a profiler |
| `dev-fast` | Fast rebuilds, with the `dynamic-linking` feature |

`release` does not use a single codegen unit. That made falling sand and water 3 to 4% faster but `light_at` 27% slower, to the edge of its budget of 5 µs a call.

A library's profile does not reach a game built in its own workspace, so the game sets it too, as `voidlith new` does:

```toml
[profile.release]
lto = "thin"
```

### 19.5 Measurements

Unless a row says otherwise, these were measured in release builds on one desktop: an Intel i7-12700KF (8 performance and 4 efficiency cores, 20 threads) and an AMD Radeon RX 6900 XT with Mesa RADV on Linux. R1 and R2 are the sizes of 19.1. No integrated GPU has been measured. Read the figures for scale: other work was often running on the machine, and they are not repeated for each release.

**Drawing, CPU**

| Measure | Cost |
|---|---|
| Recording 100,000 moving sprites, one thread | 0.90 to 1.01 ms |
| The same with `Frame::split_sprites` on 1, 2, 4 and 8 threads | 1.19, 0.69, 0.39 and 0.31 ms |
| A frame of 1,000,000 moving sprites | 12.0 ms, of which 9.1 ms is the benchmark's own loop |
| Thin LTO against none, recording sprites | 0.95 against 1.06 ms, 10% faster |
| The tuning panel, open | about 0.01 ms a frame |

The split was held to four performance cores with eight threads. On one thread it costs 18% more than a loop of `Frame::sprite`, so it pays only with `GfxConfig::record_threads` above 1.

**GPU time per pass.** A demo scene at R1 with terrain, about 45 lights with soft shadows, bloom and particles, and a benchmark of one million 6×6 sprites, unlit:

| Pass | Demo scene | 1,000,000 sprites |
|---|---|---|
| `opaque` | 0.013 ms | 0.664 ms |
| `sdf` | 0.062 ms | 0.061 ms, skipped since when nothing reads it |
| `particles` (262,144) | 0.029 ms | |
| `light` | 0.015 ms | |
| `bloom` | 0.011 ms | |
| `quantize`, with and without a palette | 0.025 ms | 0.003 ms |
| `upscale`, to 1280×720 | 0.014 ms | 0.014 ms |
| All passes | 0.19 ms | 0.75 ms |

| Added by | Size | Cost |
|---|---|---|
| Global illumination, five cascades | R1 | 0.17 to 0.22 ms |
| The same | R2 | 0.34 ms |
| 4,096 translucent sprites | R1 | 0.008 ms |
| Ramp-aware lighting | R1 | 0.006 to 0.009 ms |

**Start-up and loading**

| Measure | Cost |
|---|---|
| Making the renderer, shader cache warm | 13.3 ms |
| The same, shader cache off, on 1, 2, 4, 8 and 16 threads | 279, 146, 78, 49 and 47 ms |

Building pipelines gets no faster past eight threads, which is the limit the engine uses.

**Simulation, CPU, per tick unless noted**

| Measure | Cost |
|---|---|
| 102,400 pixels of falling sand | 1.3 to 1.6 ms |
| 10,000 Lua actors with a simple `update` | 1.85 to 1.95 ms |
| 100 burning actors | 0.02 ms |
| The same with `spread_heat` at 50 on rock | 0.74 ms |
| 32 actors driven as echoes, over driving them live | about 0.1 µs each |
| 100 hearing actors and 64 noises | 0.10 ms |
| A path across a 640 by 360 cave | 0.35 ms a search |
| A flow field, made anew, and read once made | 0.19 ms, 0.13 µs |
| `Engine::light_at` with 64 lights in reach | 3.5 to 4.0 µs a call |
| Weather, clear | 0.3 µs |
| Weather, full storm; with a strike every second | 25 µs; 0.62 ms |

The sky line (13.4) passes over tile maps that cannot be solid in a column. Before it did, two decorative maps raised a tick of one scene from 3.7 to 5.9 ms; after, that tick took 3.3 ms.

**Fragments and Moving Solids (13.1, 15.3).** A search for loose terrain looks at no more than `search_pixels`, 16,000 by default, and a Fragment has at least `min_pixels`, 8.

| Measure | Cost |
|---|---|
| Detection on, nothing cut | 12 ns a tick |
| A search that uses the whole budget | 74 µs, at R1 and R2 alike |
| The most a tick can do, about twice the budget | 0.18 ms |
| The same with a tile map in the world | 0.87 ms |
| A slab of 15,840 pixels: coming loose, landing | 0.5 ms, 0.26 ms |

Doubling the budget doubles these times. The least size comes from the 64 places for solids, not from cost: chips smaller than 8 pixels would take places from larger pieces.

**State, saves and clips**

| Measure | Cost |
|---|---|
| A snapshot with 50 actors, and with 4,000 | 0.5 µs, 24 µs |
| Time controls on, reference game | 1.6 µs a tick |
| Recording a tick of input | 40 ns, 232 bytes |
| World Save in memory, CPU only, and with the GPU's state | 0.1 ms, 1.4 to 2.0 ms |
| `.vlsave` file: size, write, load | 82 to 302 KiB, 18 to 34 ms, 8 to 10 ms |
| A frame that starts a checkpoint, against others | 1.1 ms against 0.78 ms on average |
| Drawing a 5-second clip, 30 seconds and 10 minutes into a session | 1.0 s, 1.3 s |
| Live frames while a clip is drawn | 1.1 to 1.7 ms on average, 7 ms at worst, against 0.5 ms |
| GIF, 960×540: 10 s of the showcase, 5 s of a scrolling level | 0.8 MB, 3.5 to 6.3 MB |

**Foresight (6)**, R1, a world of 1,024 by 512 pixels:

| Measure | Cost |
|---|---|
| Copying the held world for a new aim | 0.31 ms, 2.9 ms the first time |
| One future tick | 0.35 ms |
| A whole frame, no hold | 0.22 ms |
| A whole frame while the aim moves every tick | 0.8 ms, 1.5 ms at worst |
| A whole frame while a film loops | 1.4 ms, 4.5 ms at worst |

**Audio, CPU.** A block is 512 frames at 48,000 Hz, 10.7 ms of sound.

| Measure | Cost |
|---|---|
| A decoded voice | 2 µs a block |
| All 64 voices | about 0.12 ms a block, 1.2% of its length |
| A chip voice; an envelope on top | 1.7 to 2.0 µs; 0.06 to 0.2 µs |
| A streamed voice | about a fifth more than a decoded one |
| Starting a sound; starting a streamed one | 11 ns; 0.5 ms or more |
| A song of four channels | about 3 to 4.5 µs a block |
| Three minutes of stereo Ogg, decoded whole | 0.37 s to load, 63.5 MB |
| The same streamed | 6 ms to load, 1.4 MB, and a ring of 176 KB for each play |
| 16 sounds with a place | 9.4 µs a tick |
| Hearing round corners, on a tick that makes a flow field | about 50 µs in a simple room, 80 µs more in the reference game |
