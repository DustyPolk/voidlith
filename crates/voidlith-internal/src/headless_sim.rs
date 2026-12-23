//! Pure-CPU simulation harness (`HeadlessSim`) for zero-GPU testing and tooling.
//!
//! Wraps `SimState`, CPU-only `Assets`, `Input`, silent `Audio`, `Tuning`, and (under `lua`)
//! `Scripts` without initializing `wgpu` or a `Renderer`, keeping `Ctx::gfx` non-optional for
//! full games.

#[cfg(feature = "sim-actors")]
use crate::actors::{Actor, ActorId};
#[cfg(feature = "sim-actors")]
use crate::behaviour::ScriptHost;
use crate::assets::Assets;
#[cfg(feature = "aseprite")]
use crate::assets::{LoadOpts, SheetId, decode_sheet_with};
use crate::audio::Audio;
use crate::engine::Config;
#[cfg(feature = "aseprite")]
use crate::gfx::Sprite;
use crate::input::{Input, Key, MouseButton};
#[cfg(feature = "lua")]
use crate::script::Scripts;
use crate::sim::StateHash;
use crate::sim_state::SimState;
#[cfg(feature = "lua")]
use crate::solids::SolidId;
use crate::tick::{HostTick, UpdateParts};
use crate::tuning::Tuning;
#[cfg(feature = "lua")]
use crate::world::tilemap::Prop;
use crate::world_ctx::WorldCtx;
use glam::Vec2;
use voidlith_sim::step_sim::{forward_tick, step_sim_or_held};
#[cfg(feature = "aseprite")]
use std::path::Path;

/// Pure-CPU deterministic simulation harness with zero GPU initialization.
///
/// Derefs to [`SimState`] so `world`, `actors`, `time`, `rng`, `lights`, `fx`, `weather`, and
/// `wind` are reachable directly, while disjoint borrows can split through `self.sim`.
pub struct HeadlessSim {
    /// All snapshottable pure-CPU simulation subsystems.
    pub sim: SimState,
    /// CPU-only asset metadata store (sprite sheets, tags, slices, frame events).
    pub assets: Assets,
    /// Keyboard, mouse, and gamepad input state.
    pub input: Input,
    /// Sound host (silent by default; can be connected via `Audio::connect_offline`).
    pub audio: Audio,
    /// Live-tunable values (`Tuning::tune`, `Tuning::tune_bool`, `Tuning::tune_color`).
    pub tuning: Tuning,
    /// Luau scripting host (present when the `lua` feature is enabled), with the Rust behaviours.
    #[cfg(feature = "lua")]
    pub scripts: Scripts,
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    pub(crate) scripts: crate::behaviour::Behaviours,
    /// Virtual viewport size used for weather rain-probe bounds and deterministic thunder FX
    /// geometry (default `(320.0, 180.0)`, matching `GfxConfig::default().virtual_size`).
    virtual_size: Vec2,
}

impl std::ops::Deref for HeadlessSim {
    type Target = SimState;

    fn deref(&self) -> &SimState {
        &self.sim
    }
}

impl std::ops::DerefMut for HeadlessSim {
    fn deref_mut(&mut self) -> &mut SimState {
        &mut self.sim
    }
}

impl Default for HeadlessSim {
    fn default() -> Self {
        HeadlessSim::new(60, 1, 256)
    }
}

impl HeadlessSim {
    /// Creates a pure-CPU simulation harness with the given fixed tick rate, RNG seed, and
    /// actor capacity, with zero GPU initialization.
    pub fn new(tick_rate: u32, seed: u64, max_actors: usize) -> HeadlessSim {
        HeadlessSim::over(SimState::new(tick_rate, seed, max_actors))
    }

    fn over(sim: SimState) -> HeadlessSim {
        let mut audio = Audio::silent();
        audio.set_tick_rate(sim.time.tick_rate);
        HeadlessSim {
            #[cfg(feature = "lua")]
            scripts: Scripts::new(sim.actors.capacity()).expect("the Lua host failed to start"),
            #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
            scripts: ScriptHost::new(sim.actors.capacity()),
            sim,
            assets: Assets::default(),
            input: Input::default(),
            audio,
            tuning: Tuning::default(),
            virtual_size: Vec2::new(320.0, 180.0),
        }
    }

    /// Creates a pure-CPU simulation harness using `cfg.tick_rate`, `cfg.seed`, `cfg.max_actors`,
    /// `cfg.view` and `cfg.gfx.virtual_size` without creating any GPU device or `Renderer`.
    pub fn from_config(cfg: &Config) -> HeadlessSim {
        let mut sim = HeadlessSim::over(SimState::new(cfg.tick_rate, cfg.seed, cfg.max_actors).in_view(cfg.view));
        sim.virtual_size = Vec2::new(cfg.gfx.virtual_size.0 as f32, cfg.gfx.virtual_size.1 as f32);
        sim
    }

    /// Borrows a pure-CPU [`WorldCtx`] with `gfx: None` for calling shared gameplay operations
    /// (`light_at`, `noise`, `impact`, `carve`, `burst`) outside a tick.
    pub fn world_ctx(&mut self) -> WorldCtx<'_> {
        WorldCtx {
            sim: &mut self.sim,
            gfx: None,
            assets: &self.assets,
            input: &mut self.input,
            audio: &mut self.audio,
            tuning: &mut self.tuning,
        }
    }

    /// Advances the simulation by one fixed tick, running all CPU world, weather, script,
    /// actor, and audio steps in engine tick order.
    pub fn step(&mut self) {
        self.step_with(|_| {});
    }

    /// Advances the simulation by one fixed tick, invoking `on_update` with a pure-CPU
    /// [`WorldCtx`] (`gfx: None`) at the exact `Game::update` point of the engine tick.
    pub fn step_with(&mut self, on_update: impl FnOnce(&mut WorldCtx<'_>)) {
        self.audio.update();
        let virtual_size = self.virtual_size;
        let assets = &mut self.assets;
        let input = &mut self.input;
        let audio = &mut self.audio;
        let tuning = &mut self.tuning;
        #[cfg(feature = "sim-actors")]
        let scripts = &mut self.scripts;
        forward_tick(&mut self.sim, |sim, held| {
            let played = sim.time.played();
            input.begin_tick();
            input.remember(played);
            let mut host = HostTick {
                assets,
                input,
                audio,
                tuning,
                #[cfg(feature = "sim-actors")]
                scripts,
                gfx: None,
                on_update: Some(|parts: &mut UpdateParts<'_>| {
                    let mut ctx = WorldCtx {
                        sim: parts.sim,
                        gfx: None,
                        assets: parts.assets,
                        input: parts.input,
                        audio: parts.audio,
                        tuning: parts.tuning,
                    };
                    on_update(&mut ctx);
                }),
            };
            step_sim_or_held(sim, held, virtual_size, &mut host);
        });
        self.sim.fx.tick(true);
        self.audio.keep_time(&self.sim.time);
    }

    /// Advances the simulation by `ticks` fixed ticks.
    pub fn step_ticks(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.step();
        }
    }

    /// Steps fixed ticks until `predicate(self)` returns `true` or `max_ticks` ticks have run.
    /// Returns `true` if `predicate` matched within the budget (including at tick 0 before
    /// stepping), or `false` if the budget expired.
    pub fn step_until(&mut self, max_ticks: u32, mut predicate: impl FnMut(&HeadlessSim) -> bool) -> bool {
        if predicate(self) {
            return true;
        }
        for _ in 0..max_ticks {
            self.step();
            if predicate(self) {
                return true;
            }
        }
        false
    }

    /// Sets the raw state of keyboard key `key` for subsequent ticks.
    pub fn set_key(&mut self, key: Key, down: bool) {
        self.input.set_key(key, down);
    }

    /// Sets the raw state of mouse button `button` for subsequent ticks.
    pub fn set_mouse_button(&mut self, button: MouseButton, down: bool) {
        self.input.set_mouse_button(button, down);
    }

    /// Moves the virtual cursor to `pos` (setting `input.mouse_window`, `input.mouse_screen`,
    /// and `input.mouse_world` in 1:1 pure-CPU coordinates).
    pub fn mouse_virtual(&mut self, pos: Vec2) {
        self.input.set_cursor(Some(pos));
        self.input.set_mouse_screen(pos);
        self.input.mouse_world = pos;
    }

    /// Presses `key`, steps one tick so scripts and simulation see `key_pressed`, and then
    /// releases `key` (so the following tick sees `key_released`).
    pub fn tap_key(&mut self, key: Key) {
        self.hold_key(key, 1);
    }

    /// Holds `key` down for `ticks` fixed ticks, then releases it (so the following tick sees
    /// `key_released`). Does nothing when `ticks == 0`.
    pub fn hold_key(&mut self, key: Key, ticks: u32) {
        if ticks == 0 {
            return;
        }
        self.input.set_key(key, true);
        self.step_ticks(ticks);
        self.input.set_key(key, false);
    }

    /// Deterministic 64-bit hash of all CPU simulation state (and Luau actor vars when `lua` is
    /// enabled), matching `Engine::state_hash`.
    pub fn state_hash(&self) -> u64 {
        let mut hash = StateHash::new();
        self.sim.hash_into(&mut hash);
        #[cfg(feature = "sim-actors")]
        self.scripts.hash_into(&self.sim.actors, &mut hash);
        hash.finish()
    }

    /// Decodes a sprite sheet's metadata (frames, durations, tags, slices, panels, and frame
    /// events) purely on CPU from an `.aseprite` file, PNG + Sidecar, or grid PNG and registers
    /// it in `self.assets` under `name` using placeholder `Sprite` IDs (no GPU upload).
    #[cfg(feature = "aseprite")]
    pub fn load_sheet_metadata(&mut self, name: &str, path: impl AsRef<Path>, opts: LoadOpts) -> Result<SheetId, String> {
        let decoded = decode_sheet_with(path.as_ref(), opts)?.decoded;
        if decoded.images.len() > u16::MAX as usize {
            return Err(format!("{}: too many sprites ({}) for placeholder IDs", path.as_ref().display(), decoded.images.len()));
        }
        let ids: Vec<Sprite> = (0..decoded.images.len()).map(|i| Sprite(i as u16)).collect();
        let sheet = decoded.sheet(&ids);
        Ok(self.assets.add_sheet(name, sheet))
    }
}

#[cfg(feature = "sim-actors")]
impl HeadlessSim {
    /// Borrows `self.scripts` disjointly alongside a pure-CPU [`WorldCtx`] (`gfx: None`).
    pub fn with_scripts<R>(&mut self, f: impl FnOnce(&mut ScriptHost, &mut WorldCtx<'_>) -> R) -> R {
        let mut ctx = WorldCtx {
            sim: &mut self.sim,
            gfx: None,
            assets: &self.assets,
            input: &mut self.input,
            audio: &mut self.audio,
            tuning: &mut self.tuning,
        };
        f(&mut self.scripts, &mut ctx)
    }

    /// Defines an actor behaviour written in Rust, as `Ctx::define_behaviour` does.
    pub fn define_behaviour<B: crate::behaviour::Behaviour>(&mut self, name: &str, behaviour: B) -> Result<(), String> {
        self.scripts.define_behaviour(name, behaviour)
    }

    /// Spawns an actor and attaches the behaviour `behaviour`, Rust's or a loaded Luau one,
    /// running its `spawn` hook immediately. Returns `None` when the actor pool is full.
    pub fn spawn_scripted(&mut self, behaviour: &str, actor: Actor) -> Option<ActorId> {
        let id = self.sim.actors.spawn(actor)?;
        self.attach_script(id, behaviour);
        Some(id)
    }

    /// Attaches the behaviour `behaviour`, Rust's or a loaded Luau one, to `actor` and runs its
    /// `spawn` hook. An actor that had a behaviour keeps its place in the run order.
    pub fn attach_script(&mut self, actor: ActorId, behaviour: &str) {
        self.with_scripts(|scripts, ctx| scripts.attach_named(ctx, actor, behaviour));
    }
}

#[cfg(feature = "lua")]
impl HeadlessSim {
    /// Attaches the loaded Luau behaviour `behaviour` to Moving Solid `solid` with `props` and
    /// runs its `spawn` hook.
    pub fn attach_solid_script(&mut self, solid: SolidId, behaviour: &str, props: &[(String, Prop)]) {
        self.with_scripts(|scripts, ctx| scripts.attach_solid(ctx, solid, behaviour, props));
    }
}
