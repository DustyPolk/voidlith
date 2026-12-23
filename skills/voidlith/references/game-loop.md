# Game loop, `Config`, `Ctx`, and `Game` hooks

## Booting a game

Import everyday types with `use voidlith::prelude::*;`, build a `Config`, and pass a boot closure to `voidlith::run`:

```rust
use voidlith::prelude::*;

#[derive(Clone)]
struct MyGame {
    camera: Camera,
    player: ActorId,
}

impl Game for MyGame {
    fn update(&mut self, ctx: &mut Ctx) {
        if let Some(p) = ctx.actors.get_mut(self.player) {
            p.vel.x = ctx.input.value("move_x") * 1.5;
        }
        if let Some(p) = ctx.actors.get(self.player) {
            self.camera.follow(p.pos, None);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(self.camera.at(frame.alpha()));
    }
}

fn main() -> Result<(), String> {
    let cfg = Config::new("My Game").pixel_art(320, 180);
    voidlith::run(cfg, |ctx| {
        ctx.input.bind_axis("move_x", Key::A, Key::D);
        let player = ctx.actors.spawn(Actor::at(Vec2::new(160.0, 120.0))).unwrap();
        let mut camera = Camera::new(Vec2::new(320.0, 180.0), Vec2::new(160.0, 120.0)).pixel_snap(true);
        camera.cut(Vec2::new(160.0, 120.0), None);
        MyGame { camera, player }
    })
}
```

The boot closure is `Fn(&mut Ctx) -> G + Send + Sync + 'static` (not `FnOnce`) so background clip workers (`Config::clips`) can re-instantiate the game identically when replaying from tick 0.

## `Config` key fields and builders

| Field / builder | Default | Purpose |
| --- | --- | --- |
| `Config::new(title)` | — | Creates default config with window title |
| `Config::virtual_size(w, h)` | `(1920, 1080)` | Sets `GfxConfig::virtual_size`; the HD look (linear filtering, `Fit`, no pixel snap) |
| `Config::pixel_art(w, h)` | — | A pixel-art game of that size: sets the size, 2048×2048 atlas pages, `GfxConfig::settings = Settings::pixel_art()` (nearest, `Integer`, pixel snap) and a `window_scale` about 1280 pixels wide. Use it in place of `virtual_size` |
| `Config::gfx` | `GfxConfig::default()` | GPU capacities and the start-up look (`GfxConfig::settings`); `GfxConfig::compact()` is a 320×180 pixel-art single-screen preset |
| `Config::tick_rate` | `60` | Fixed simulation ticks per second |
| `Config::window_scale` | `1` | Initial window multiple of virtual size; `Config::pixel_art(w, h)` sets `(1280 / w).max(1)`, so set your own scale after it |
| `Config::vsync` | `true` | Surface present mode (`AutoVsync` vs `AutoNoVsync`) |
| `Config::seed` | `1` | Initial seed for `Rng` and `WeatherSim` |
| `Config::audio` | `true` | Opens system audio device on boot; `false` stays silent |
| `Config::max_actors` | `4096` | Fixed `Actors` pool capacity |
| `Config::arena_bytes` | `65_536` | Byte capacity of per-tick `Ctx::arena` |
| `Config::show_stats` | `false` | Shows timing/count overlay and enables GPU pass timings |
| `Config::save_version` | `""` | Game schema tag stamped into every **World Save** and **Bug Report** (`save` feature); `voidlith new` sets it to `env!("CARGO_PKG_VERSION")` |
| `Config::icon` | `None` | A PNG for the window icon, read when the window opens; X11 and Windows show it, Wayland, macOS and the web ignore it. `voidlith new` writes `assets/icon.png` (32×32) and names it |
| `Config::rewind_ticks(n)` | `0` | Enables gameplay rewind ring for `n` ticks (`rewind` feature) |
| `Config::time_controls(n)` | `0` | Enables debug time scrubbing for `n` ticks (`rewind` feature) |
| `Config::clips(secs)` | `0` | Rolling clip capture window (`clips` feature) |
| `Config::bugs(secs)` | `0` | Rolling **Bug Report** window (`bugs` feature) |
| `Config::replay_input(log)` | `None` | Plays a recorded `InputLog` from tick 0 |
| `Config::bug_report(report)` | `None` | Loads a `.vlbug` **Bug Report** on boot (`bugs` feature) |

## `Game` trait hooks

| Hook | Feature | When it runs |
| --- | --- | --- |
| `Game::update(&mut self, ctx: &mut Ctx)` | always | Every fixed simulation tick |
| `Game::draw(&self, frame: &mut Frame)` | always | Every displayed frame; engine automatically draws tilemaps, terrain, actors, and timed fx alongside your calls |
| `Game::level_entered(&mut self, ctx: &mut Ctx)` | `tiled` | End of tick after `Ctx::enter_level` finishes loading maps, terrain, survivors, and map `spawn`/`solid` objects |
| `Game::map_reloaded(&mut self, ctx: &mut Ctx, map: usize)` | `tiled` | Before `update` on the tick after a watched Tiled map hot-reloads in place |
| `Game::rewound(&mut self, before: &Self)` | `rewind` | Immediately after a gameplay `Time::rewind` restores older state; copy over counters or echo tracks that survive rewind |
| `Game::while_rewinding(&mut self, ctx: &mut Ctx)` | `rewind` | Replaces `update` each tick while `Time::rewinding` is active; call `ctx.time.rewinding(false)` on release |
| `Game::save_state(&self)` | `save` | Captures optional game-owned bytes into a **World Save** |
| `Game::load_state(&mut self, game_version: &str, bytes: &[u8])` | `save` | Restores game-owned bytes from a **World Save**; returning `Err` aborts load atomically |

## `Ctx`, `SimState`, and `WorldCtx`

- `Ctx` implements `Deref`/`DerefMut` to `SimState`, exposing `world`, `actors`, `lights`, `weather`, `wind`, `time`, `fx`, and `rng` directly as `ctx.world`, `ctx.actors`, etc.
- When borrowing two `SimState` fields simultaneously (for example `&mut ctx.sim.actors` and `&ctx.sim.world`), go through `ctx.sim` so Rust sees disjoint field borrows.
- `Ctx::world_ctx` borrows a `WorldCtx` combining `&mut SimState`, `Option<&mut Renderer>`, `&Assets`, `&mut Input`, `&mut Audio`, and `&mut Tuning`. Shared gameplay helpers (`Ctx::light_at`, `Ctx::noise`, `Ctx::impact`, `Ctx::carve`, `Ctx::burst`) delegate straight to `WorldCtx` so Rust games, pure-CPU tests, and optional Luau scripts behave identically.
- `Ctx::arena` (`FrameArena`) provides bump allocation cleared automatically before every `update` tick—ideal for per-tick candidate lists without touching the heap.

## Zero-allocation `clone_from` pattern

Implement `Clone` manually on `Game` structs containing `Vec` or `String` fields when `rewind` is enabled:

```rust
impl Clone for MyGame {
    fn clone(&self) -> Self {
        Self {
            camera: self.camera,
            scores: self.scores.clone(),
            label: self.label.clone(),
        }
    }

    fn clone_from(&mut self, src: &Self) {
        self.camera = src.camera;
        self.scores.clone_from(&src.scores);
        self.label.clone_from(&src.label);
    }
}
```

## Determinism checklist

- Use `ctx.rng` (`Rng::next_u32`, `Rng::f32`, `Rng::range`, `Rng::below`, `Rng::chance`, `Rng::unit`) instead of wall-clock or OS randomness.
- Read `ctx.time.tick`, `ctx.time.played()`, `ctx.time.world_ticks()`, and `ctx.time.dt()` instead of `std::time::Instant` in gameplay logic.
- Store deterministic gameplay lights in `ctx.lights` (`Lights::place`) rather than `Frame::light` when gameplay queries `Ctx::light_at` or depends on rewind/save parity.
- Call `Engine::state_hash` in tests to assert bit-exact replay determinism across runs.
