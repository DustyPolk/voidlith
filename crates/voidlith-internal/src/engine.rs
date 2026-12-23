//! The game trait and the fixed-tick driver shared by the window loop and headless runs.

pub use crate::app::run;
pub use crate::diagnostics::{ActorSummary, CameraSummary, DiagnosticReport, SceneSummary, SolidSummary};
pub use crate::world_ctx::WorldCtx;

/// Bug report bundles (`.vlbug`): capture, diagnostics, and replay loading.
#[cfg(feature = "bugs")]
pub mod bugs {
    pub use crate::bugs::*;
}
/// Short GIF/recording clips captured from gameplay input history.
#[cfg(feature = "clips")]
pub mod clips {
    pub use crate::clips::*;
}
/// File watching and live asset/map/shader hot reloading.
pub mod hot_reload {
    pub use crate::hot_reload::*;
}
/// Foresight: a film of how the held world would play out if an action happened now.
pub mod foresight {
    pub use crate::foresight::*;
}
/// The stats overlay's frame-time graph and error panel, for tests and benchmarks.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub mod debug_panels {
    pub use crate::debug_panels::*;
}
/// Fixed-tick timeline, rewind ring, scrubbing, and debug time controls.
pub mod timeline {
    pub use crate::timeline::*;
}
/// Live-tunable game variables and debug tuning panel.
pub mod tuning {
    pub use crate::tuning::*;
}
/// Shared gameplay/scripting world context (`WorldCtx`).
pub mod world_ctx {
    pub use crate::world_ctx::*;
}

#[cfg(feature = "sim-actors")]
use crate::actors::{Actor, ActorId};
use crate::assets::Assets;
use crate::audio::Audio;
use crate::foresight::{Action, Playback};
use crate::gfx::Renderer;
use crate::gfx::frame::Frame;
#[cfg(feature = "sim-weather")]
use crate::gfx::frame::{Light, Shadow};
use crate::hot_reload::{HotReload, ReloadTargets};
use crate::input::{Input, InputLog, Key};
#[cfg(feature = "sim-actors")]
use crate::behaviour::ScriptHost;
#[cfg(all(feature = "sim-actors", feature = "rewind"))]
use crate::behaviour::HostSnapshot;
pub use crate::prefs::{
    AudioPrefs, ComfortPrefs, PREFS_BAD_FILE, PREFS_FILE, PlayerPrefs, PrefsLoadOutcome, PrefsMut, PrefsObject, PrefsValue, WindowPrefs,
};
pub use voidlith_sim::locale::{
    DEFAULT_LANG_DIR, DEFAULT_LOCALE, LocaleIssue, LocaleTable, Localization, MissingGlyph,
    strip_markup_and_placeholders, validate_locales, validate_localization,
};
pub use crate::window::{KeyChord, WindowMode, WindowState};
#[cfg(feature = "lua")]
use crate::script::Scripts;
#[cfg(feature = "rewind")]
use crate::sim::Rewind;
use crate::sim::{FrameArena, StateHash, View};
#[cfg(feature = "rewind")]
use crate::sim_state::SimSnapshot;
use crate::sim_state::SimState;
use crate::tick::{HostTick, LiveGfx};
use voidlith_sim::step_sim::step_sim_or_held;
#[cfg(feature = "lua")]
use crate::solids::SolidId;
use crate::timeline::{ClipRequestMut, ControlsRef, TickPhase, Timeline, TimelineCore};
use crate::tuning::Tuning;
use crate::user_dir::UserFiles;
#[cfg(feature = "lua")]
use crate::world::tilemap::Prop;
use glam::Vec2;

/// Deferred tick-end world save or load queued via `Ctx::save_game` / `Ctx::load_game`.
#[cfg(feature = "save")]
#[derive(Clone, Debug)]
pub(crate) enum SaveRequest {
    Save(std::path::PathBuf),
    Load(std::path::PathBuf),
}

/// Everything a game may touch during its startup constructor closure and `Game::update`.
///
/// Borrows `&mut SimState` as a single unit (`sim`) and implements `Deref`/`DerefMut` to
/// `SimState`, so everyday accesses like `ctx.world`, `ctx.actors`, `ctx.lights`,
/// `ctx.weather`, `ctx.time`, `ctx.fx`, and `ctx.rng` work directly. When a caller needs
/// disjoint simultaneous borrows of two `SimState` fields, borrow through `ctx.sim` directly.
pub struct Ctx<'a> {
    /// All deterministic CPU simulation state (`world`, `actors`, `lights`, `weather`, `wind`,
    /// `time`, `fx`, `rng`). Also reachable directly on `Ctx` via `Deref`/`DerefMut`.
    pub sim: &'a mut SimState,
    pub gfx: &'a mut Renderer,
    /// Keys, mouse and named actions. Mutable so that the boot closure can bind actions.
    pub input: &'a mut Input,
    pub assets: &'a mut Assets,
    /// Scratch memory for this tick: emptied by the engine before every `update`.
    pub arena: &'a FrameArena,
    /// Plays sounds. Silent, but safe to call, in a headless game or with no sound device.
    pub audio: &'a mut Audio,
    /// The game's tuned values: `ctx.tune` reads them (SPEC 18.4).
    pub tuning: &'a mut Tuning,
    /// Unified file watching and hot reload toggle (SPEC 10.4, 17.6).
    pub hot_reload: &'a mut HotReload,
    #[cfg(feature = "tiled")]
    pub(crate) level: &'a mut crate::level::LevelRuntime,
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    pub(crate) edits: &'a mut crate::edits::Edits,
    user_files: &'a UserFiles,
    window: &'a mut crate::window::WindowState,
    prefs: &'a mut PlayerPrefs,
    prefs_errors: &'a mut crate::error_sink::ErrorSink,
    locale: &'a mut Localization,
    window_defaults: WindowPrefs,
    #[cfg(feature = "lua")]
    pub scripts: &'a mut Scripts,
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    pub(crate) scripts: &'a mut ScriptHost,
    /// Foresight's requests. The game cannot read the film.
    #[cfg(feature = "foresight")]
    pub(crate) foresight: &'a mut crate::foresight::Foresight,
    #[cfg(feature = "clips")]
    pub(crate) clip_request: &'a mut Option<f32>,
    #[cfg(feature = "save")]
    pub(crate) save_request: &'a mut Option<SaveRequest>,
    #[cfg(feature = "bugs")]
    pub(crate) bug_request: &'a mut Option<crate::bugs::BugRequest>,
    #[cfg(feature = "save")]
    pub(crate) last_save_result: &'a Option<Result<std::path::PathBuf, String>>,
}

impl std::ops::Deref for Ctx<'_> {
    type Target = SimState;

    fn deref(&self) -> &SimState {
        self.sim
    }
}

impl std::ops::DerefMut for Ctx<'_> {
    fn deref_mut(&mut self) -> &mut SimState {
        self.sim
    }
}

impl Ctx<'_> {
    /// The player's files (SPEC 17.5): saves, settings and the like, kept apart from the
    /// game's own files.
    pub fn user_files(&self) -> &UserFiles {
        self.user_files
    }

    /// Registers a loaded button-icon sprite sheet (`Assets::load_sheet` or `Assets::add_sheet`)
    /// with both the renderer's **Rich Text** button-icon table and `ctx.input` so `hint`,
    /// `write_hint`, `Frame::hint_box`, and `Frame::ui_hint_box` render inline button pictures
    /// for matching pad-family, keyboard, and mouse tags.
    pub fn set_button_icons(&mut self, sheet: crate::assets::SheetId) -> Result<crate::input::ButtonIconSet, String> {
        if self.assets.name_of(sheet).is_none() {
            return Err(format!("sprite sheet {} is not loaded", sheet.0));
        }
        let icons = self.gfx.set_button_icons(self.assets.sheet(sheet))?;
        self.input.set_button_icons(icons);
        Ok(icons)
    }

    /// Clears registered button icons from both the renderer and `ctx.input`, restoring plain
    /// family-accurate textual button labels in hints.
    pub fn clear_button_icons(&mut self) {
        self.gfx.clear_button_icons();
        self.input.clear_button_icons();
    }

    /// Read-only view of **Player Prefs** (ADR-0015): local audio bus volumes, window mode &
    /// vsync, language code, presentation-only comfort overrides, bindings, and game-owned
    /// extension fields persisted outside **World Save**.
    pub fn prefs(&self) -> &PlayerPrefs {
        self.prefs
    }

    /// Mutable scoped handle to **Player Prefs** (`PrefsMut`). Mutations apply immediately to
    /// audio, window, renderer comfort overrides, active localization, and live `Input` bindings,
    /// and persist automatically to `prefs.json` when the handle drops.
    pub fn prefs_mut(&mut self) -> PrefsMut<'_> {
        PrefsMut::new(self.prefs, self.audio, self.window, self.gfx, self.locale, self.input, self.user_files, self.prefs_errors, self.window_defaults)
    }

    /// Rebinds `action`'s button `slot` to `button`, immediately updating `hint` labels and
    /// persisting the change in **Player Prefs**. Returns `Err(RebindConflict)` without
    /// mutating any binding when another action or slot already holds `button`.
    pub fn rebind(&mut self, action: &str, slot: usize, button: impl Into<crate::input::Button>) -> Result<(), crate::input::RebindConflict> {
        self.prefs_mut().rebind(action, slot, button).map(|_| ())
    }

    /// Rebinds `action`'s button `slot` to `button`, cleanly swapping slots if another action
    /// or slot already holds `button`, immediately updating `hint` labels and persisting every
    /// modified action in **Player Prefs**. Returns `Some(conflict)` when a swap occurred.
    pub fn swap_rebind(&mut self, action: &str, slot: usize, button: impl Into<crate::input::Button>) -> Option<crate::input::RebindConflict> {
        self.prefs_mut().swap_rebind(action, slot, button)
    }

    /// Persists any binding changes reported by a **Menu Kit** `key_capture` row
    /// (`KeyCaptureOutcome::Rebound` or `KeyCaptureOutcome::Swapped`) into **Player Prefs**.
    /// No-op for `Idle`, `Capturing`, `Conflict`, and `Cancelled` (zero allocations when idle).
    pub fn persist_rebind(&mut self, action: &str, outcome: &crate::gfx::menu::KeyCaptureOutcome) {
        match outcome {
            crate::gfx::menu::KeyCaptureOutcome::Rebound(_) => {
                let bindings = self.input.bindings(action);
                self.prefs_mut().set_binding(action, bindings);
            }
            crate::gfx::menu::KeyCaptureOutcome::Swapped { conflict, .. } => {
                let a_bindings = self.input.bindings(action);
                let b_bindings = self.input.bindings(&conflict.action);
                let mut prefs = self.prefs_mut();
                prefs.set_binding(action, a_bindings);
                prefs.set_binding(conflict.action.clone(), b_bindings);
            }
            _ => {}
        }
    }

    /// Overlays persisted **Player Prefs** control bindings onto all matching actions currently
    /// registered in `ctx.input`. Called automatically after the boot closure runs; call again
    /// only if your game registers additional default actions lazily after start-up.
    pub fn apply_saved_bindings(&mut self) {
        self.input.apply_bindings(self.prefs.bindings());
    }

    /// Read-only view of the active localization tables and language selection (ADR-0016).
    pub fn locale(&self) -> &Localization {
        self.locale
    }

    /// Mutable access to loaded localization tables (for loading or inserting tables in-memory).
    /// Prefer `Ctx::set_language` or `Ctx::prefs_mut` when changing the active language so
    /// **Player Prefs** stay synced and persisted.
    pub fn locale_mut(&mut self) -> &mut Localization {
        self.locale
    }

    /// Loads every `<code>.json` locale table from `dir` via `voidlith_sim::files` (disk or
    /// mounted `Pack`), keeping the active language synced from **Player Prefs**.
    pub fn load_locales(&mut self, dir: impl AsRef<std::path::Path>) -> Result<usize, String> {
        self.locale.load_from_dir(dir)
    }

    /// Sets `default_locale` and loads every `<code>.json` locale table from `dir` via
    /// `voidlith_sim::files`.
    pub fn load_locales_with_default(&mut self, dir: impl AsRef<std::path::Path>, default_locale: impl Into<String>) -> Result<usize, String> {
        self.locale.set_default_locale(default_locale);
        self.locale.load_from_dir(dir)
    }

    /// Switches the active language live, updating both `Localization` and **Player Prefs**
    /// (persisted to `prefs.json` when a player folder is configured).
    pub fn set_language(&mut self, code: impl Into<String>) {
        self.prefs_mut().set_language(code);
    }

    /// Clears the active language override back to the default locale and persists **Player Prefs**.
    pub fn clear_language(&mut self) {
        self.prefs_mut().clear_language();
    }

    /// Translates `key` through active locale -> default locale -> raw key, substituting `{name}`
    /// placeholders from `args` in a single pass.
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.locale.tr(key, args)
    }

    /// Zero-allocation raw template lookup through active locale -> default locale -> raw key.
    pub fn tr_raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.locale.get(key)
    }

    /// Resolves a localized control-hint template (a locale key or literal template with inline
    /// `{tr:key}` references) for the active input device.
    pub fn hint(&self, template_or_key: &str) -> String {
        self.locale.hint(self.input, template_or_key)
    }

    /// Like `Ctx::hint`, targeting a specific `InputDevice`.
    pub fn hint_on(&self, template_or_key: &str, device: crate::input::InputDevice) -> String {
        self.locale.hint_on(self.input, template_or_key, device)
    }

    /// Like `Ctx::hint`, also substituting `{name}` placeholders from `args`.
    pub fn hint_with(&self, template_or_key: &str, args: &[(&str, &str)]) -> String {
        self.locale.hint_with(self.input, template_or_key, args)
    }

    /// Asks for Foresight's film for this tick (SPEC 6): how the held world would play
    /// out if `action` ran on it now with `value`. Call it in `update`, in every tick of a
    /// hold (`Time::pause_world`), the tick that asks for the hold included: the film then
    /// begins from the world as that tick left it. The same action, value and `playback` as
    /// in the tick before leave the film running; another of any starts it again once the aim
    /// has rested (`Playback::rest`), and so does a tuned value that changed; a tick that
    /// does not ask ends it. There is one film. It also ends when the held world is no
    /// longer the one it looked ahead from (a rewind, a restore, a loaded save, a level
    /// entered, a terrain replaced); asking on starts a film of the world as it now is.
    ///
    /// The value must compare equal from tick to tick while the aim rests, or no film
    /// starts: round an aim to whole pixels, and keep `NaN` out of it. `Action` says when two
    /// actions are the same.
    ///
    /// It returns nothing, and nothing in `Ctx` reads the film, so a game cannot come to
    /// depend on it. Asking with the world not held shows an error and no film, unless the
    /// tick itself asks for the hold, or lifts it: a cancel may ask and lift in one tick.
    /// Only a request made in `update` counts. Without the `foresight` feature it does
    /// nothing.
    #[cfg_attr(not(feature = "foresight"), allow(unused_variables))]
    pub fn foresee<V: PartialEq + 'static>(&mut self, action: Action<V>, value: V, playback: Playback) {
        #[cfg(feature = "foresight")]
        self.foresight.ask(action, value, playback);
    }

    /// Commits what Foresight showed: ends the film and runs `action` with `value` on the
    /// real world, now. Call it on release, in a tick that is still held, with the action
    /// and value the film was asked for with, and lift the hold: the world first moves on the
    /// next tick, as the film's first tick showed. It needs no film, and does the same with
    /// and without the `foresight` feature.
    ///
    /// What the game adds beside this call must leave the world as it is, or the world
    /// will not play out as shown. Safe: shake and flashes (`ctx.fx.shake`, `ctx.fx.flash`),
    /// sound, particles and hit-stop. Not safe: `ctx.impact`, which sends a wave into the
    /// Wave Field, and anything else that changes the terrain, the tile maps, the Moving
    /// Solids or the Wave Field. Put such a change in the action itself, so that the film
    /// shows it.
    pub fn commit_foresight<V>(&mut self, action: Action<V>, value: V) {
        #[cfg(feature = "foresight")]
        self.foresight.end();
        action(&mut self.sim.world, &value, self.tuning);
    }

    /// The game's state that Luau scripts act on too, lent for this borrow of the context.
    /// The operations both share (`light_at`, `noise`, `impact`, `carve`, `burst`) are
    /// defined on it once; the methods of the same names here call them.
    pub fn world_ctx(&mut self) -> WorldCtx<'_> {
        WorldCtx {
            sim: &mut *self.sim,
            gfx: Some(&mut *self.gfx),
            assets: &*self.assets,
            input: &mut *self.input,
            audio: &mut *self.audio,
            tuning: &mut *self.tuning,
        }
    }

    /// The light at a world point as a linear colour (SPEC 9.4): `luma()` gives its
    /// brightness. It reads only the game's state, so a replay reads the same: the weather's
    /// ambient light, sun and moon, placed lights, actors' lights, flashes, the maps' `light`
    /// objects, each shaded by the solid ground between it and the point, and the glow of
    /// terrain and tiles. Not the lights `draw` passes to `frame.light`. The same reading as
    /// `WorldCtx::light_at` and Lua's `world.light_at`.
    pub fn light_at(&self, pos: Vec2) -> crate::color::Color {
        self.gfx.light_at(&self.sim.world, &self.sim.lights, &self.sim.actors, &self.sim.fx, &self.sim.weather, self.sim.time.world_ticks(), pos)
    }

    /// Makes a noise at a world point (SPEC 15.4): heard at the end of this tick by every
    /// actor with `hearing` that it reaches louder than its hearing and the noise floor. A
    /// footstep is 1, heard 64 pixels away in the open. False when `MAX_NOISES` are waiting.
    #[cfg(feature = "sim-actors")]
    pub fn noise(&mut self, pos: Vec2, loudness: f32) -> bool {
        self.world_ctx().noise(pos, loudness)
    }

    /// Plays one heavy hit: shockwave, flash, camera shake, hit-stop and, if the hit carries
    /// one, a sprite shattered into pieces (`WorldCtx::impact`; the shockwave and flash last at least 1 tick). Returns the number of pieces, or 0.
    pub fn impact(&mut self, hit: crate::fx::Impact) -> u32 {
        self.world_ctx().impact(hit)
    }

    /// Digs a round hole in the destructible terrain and returns how many pixels it removed;
    /// with a particle kind for `debris`, each removed pixel flies off as a particle.
    #[cfg(feature = "sim-world")]
    pub fn carve(&mut self, center: Vec2, radius: f32, debris: Option<u8>) -> u32 {
        self.world_ctx().carve(center, radius, debris)
    }

    /// Throws `count` particles (at most 2000) out from `pos`; see `WorldCtx::burst`.
    pub fn burst(&mut self, pos: Vec2, count: u32, speed: f32, rgb: [u8; 3], kind: u8, life: f32) {
        self.world_ctx().burst(pos, count, speed, rgb, kind, life);
    }

    /// Queues a world save to `path` to run at the end of this tick (`Engine::save_game`).
    #[cfg(feature = "save")]
    pub fn save_game(&mut self, path: impl Into<std::path::PathBuf>) {
        *self.save_request = Some(SaveRequest::Save(path.into()));
    }

    /// Queues loading a world save from `path` to run at the end of this tick (`Engine::load_game`).
    #[cfg(feature = "save")]
    pub fn load_game(&mut self, path: impl Into<std::path::PathBuf>) {
        *self.save_request = Some(SaveRequest::Load(path.into()));
    }

    /// Result of the most recent `save_game` or `load_game` call, if any.
    #[cfg(feature = "save")]
    pub fn last_save_result(&self) -> Option<&Result<std::path::PathBuf, String>> {
        self.last_save_result.as_ref()
    }
}

#[cfg(feature = "tiled")]
pub use voidlith_sim::level::{MapSolid, SOLID_CLASS};
#[cfg(all(feature = "tiled", feature = "sim-actors"))]
pub use voidlith_sim::level::MapSpawn;

#[cfg(feature = "sim-actors")]
impl Ctx<'_> {
    /// Borrows `self.scripts` disjointly from a `WorldCtx` over `self.sim` and the rest of `self`.
    fn with_scripts<R>(&mut self, f: impl FnOnce(&mut ScriptHost, &mut WorldCtx) -> R) -> R {
        let mut world = WorldCtx {
            sim: &mut *self.sim,
            gfx: Some(&mut *self.gfx),
            assets: &*self.assets,
            input: &mut *self.input,
            audio: &mut *self.audio,
            tuning: &mut *self.tuning,
        };
        f(&mut *self.scripts, &mut world)
    }

    /// Defines an actor behaviour written in Rust (SPEC 14.2). It has the run order, hash,
    /// snapshots, World Saves and inspector of a Lua behaviour. A name that a script defines
    /// is refused: the reason is returned and reported in `Scripts::take_errors`. Define it
    /// where the Lua behaviour it replaces was loaded, so that behaviours keep their numbers,
    /// and name its vars in the order that behaviour first writes them.
    pub fn define_behaviour<B: crate::behaviour::Behaviour>(&mut self, name: &str, behaviour: B) -> Result<(), String> {
        self.scripts.define_behaviour(name, behaviour)
    }

    /// Gives `actor` the behaviour `name`, a Rust one if one has that name, else a Lua one, and
    /// runs its `spawn` hook now. An actor that had a behaviour keeps its place in the run
    /// order. A name nobody defines is reported.
    pub fn attach(&mut self, actor: ActorId, name: &str) {
        self.with_scripts(|scripts, world| scripts.attach_named(world, actor, name));
    }

    /// Spawns an actor and gives it the behaviour `behaviour`, as `attach` does. Returns
    /// `None` when the actor pool is full.
    pub fn spawn_scripted(&mut self, behaviour: &str, actor: Actor) -> Option<ActorId> {
        let id = self.sim.actors.spawn(actor)?;
        self.attach(id, behaviour);
        Some(id)
    }
}

#[cfg(feature = "lua")]
impl Ctx<'_> {
    /// Gives a Moving Solid a Lua behaviour and runs its `spawn` hook (SPEC 14.3). `props` are
    /// what the script reads as `self.props`; an object's are its properties. A behaviour
    /// that is not loaded is reported in `Scripts::take_errors`.
    pub fn attach_solid(&mut self, solid: SolidId, behaviour: &str, props: &[(String, Prop)]) {
        self.with_scripts(|scripts, world| scripts.attach_solid(world, solid, behaviour, props));
    }
}

/// Supertrait gating `Clone` on `Game` behind the `rewind` feature so lean builds without
/// in-session snapshots neither require `Clone` nor pay snapshot clone codegen.
#[doc(hidden)]
#[cfg(feature = "rewind")]
pub trait GameState: Clone {}
#[cfg(feature = "rewind")]
impl<T: Clone> GameState for T {}

#[doc(hidden)]
#[cfg(not(feature = "rewind"))]
pub trait GameState {}
#[cfg(not(feature = "rewind"))]
impl<T> GameState for T {}

/// Implement this and pass a constructor closure to `voidlith::run`.
///
/// With the `rewind` feature enabled (default), every `Game` is `Clone` so gameplay rewind
/// (`Config::rewind_ticks` / `Engine::keep_rewind`) and debug time controls
/// (`Config::time_controls_ticks` / `Engine::enable_time_controls`) can snapshot the game's
/// state with `clone_from` before every tick. A derived `Clone` does not write `clone_from`,
/// so each save makes the game's `Vec`s and `String`s again; a game that writes it to reuse
/// them saves without allocating (`Cave` in `examples/game.rs`, SPEC.md section 15.2).
/// With `rewind` disabled, `Clone` is not required.
pub trait Game: GameState + Sized + 'static {
    /// Called at the fixed tick rate. All game logic lives here.
    fn update(&mut self, ctx: &mut Ctx);
    /// Called once per displayed frame. Record what to show.
    fn draw(&self, frame: &mut Frame);
    /// Called after a rewind the game asked for (`Time::rewind`) has put back the game's
    /// state, with the game as it was before. Copy over what should survive the rewind: a
    /// count of rewinds left, a recording for an echo. The default does nothing.
    #[cfg(feature = "rewind")]
    fn rewound(&mut self, before: &Self) {
        let _ = before;
    }
    /// Called instead of `update` in each tick while time is held going back
    /// (`Time::rewinding`), with this tick's input and the game as the moment shown left
    /// it, before the engine steps back again. Turn the rewind off here, with
    /// `ctx.time.rewinding(false)`, when the player lets go: the same tick then plays on
    /// from the moment shown, `update` included. Change the speed with
    /// `ctx.time.set_rewind_speed`. Anything else it changes is undone by the step back
    /// that follows, unless `rewound` carries it over. The default does nothing, so time
    /// goes back until the oldest moment it can reach and holds there.
    #[cfg(feature = "rewind")]
    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        let _ = ctx;
    }
    /// Called when a map loaded with `Assets::load_tiled` was saved while the game ran and
    /// has been rebuilt under the same index, `map` in `ctx.world.tilemaps`, with its new
    /// objects. It comes in the next tick that runs `update`, before it. What the game built
    /// from the old objects is still there: despawn the actors it spawned from them and
    /// spawn again (`Ctx::spawn_from_map`). The default does nothing.
    #[cfg(feature = "tiled")]
    fn map_reloaded(&mut self, ctx: &mut Ctx, map: usize) {
        let _ = (ctx, map);
    }
    /// Called each time a level has been entered (`Ctx::enter_level`, SPEC 8.8), at the end
    /// of the tick that asked for it, or when the boot closure returns for a level asked for there:
    /// what the level before owned is gone, the new level's maps are loaded
    /// (`ctx.world.level()`, `World::level_bounds`), the actors marked
    /// `Actor::survives_level` stand at the entry point and its `spawn` objects are actors.
    /// The engine shows no loading screen: a game that wants one asks for the level half
    /// way through a transition. A level asked for here is entered at the end of the next
    /// tick. Not called for a level that could not be entered. The default does nothing.
    #[cfg(feature = "tiled")]
    fn level_entered(&mut self, ctx: &mut Ctx) {
        let _ = ctx;
    }
    /// Serializes the game's own state into a `WorldSave` (SPEC 15.2). Return `Ok(None)`
    /// if the game stores nothing outside the engine. Helpers `crate::save::to_json` and
    /// `crate::save::from_json` are available for JSON payloads.
    #[cfg(feature = "save")]
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
    /// Restores the game's own state from a `WorldSave`. `game_version` is the `Config::save_version`
    /// recorded when the save was created, for migration or rejection. Returning `Err` refuses
    /// `Engine::load_world`; when the save names a level the engine is already in that level, and
    /// the save's own state is not applied (see `Engine::load_world`).
    #[cfg(feature = "save")]
    fn load_state(&mut self, _game_version: &str, _bytes: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Start-up options.
#[derive(Clone, Debug)]
pub struct Config {
    pub title: String,
    pub gfx: crate::gfx::GfxConfig,
    /// Updates per second.
    pub tick_rate: u32,
    /// Initial window size as a multiple of the virtual size.
    pub window_scale: u32,
    /// Whether frames wait for the screen's refresh. Seeds `Engine::window`'s vsync.
    pub vsync: bool,
    /// How the window opens (SPEC 3.1).
    pub window: crate::window::WindowMode,
    /// The key the engine turns fullscreen on and off with, kept from the game. `None` leaves
    /// it to the game.
    pub fullscreen_key: Option<crate::window::KeyChord>,
    pub seed: u64,
    /// Open the sound device when the window opens. Off, the game is silent.
    pub audio: bool,
    /// Most actors alive at once.
    pub max_actors: usize,
    /// Size in bytes of `Ctx::arena`, the scratch memory that is emptied every tick.
    pub arena_bytes: usize,
    /// Show frame time and counts in the corner.
    pub show_stats: bool,
    /// A PNG for the window's icon (32×32 suits most desktops), read when the window opens.
    /// X11 and Windows show it; Wayland, macOS and the web ignore it. A file that does not
    /// load is reported and the window opens without an icon.
    pub icon: Option<std::path::PathBuf>,
    /// Names the game's folder for the player's files (SPEC 17.5) in place of its title.
    /// Set it once and keep it, since renaming the game must not lose the players' saves.
    pub app_id: Option<String>,
    /// The folder for the player's files (`Engine::user_files`). `run` fills it from the
    /// system when it is `None`; a `HeadlessGame` leaves it `None`, so a test never reads a
    /// developer's real files.
    pub user_dir: Option<std::path::PathBuf>,
    /// Game-defined version string stamped into every `WorldSave` and passed back to `Game::load_state`.
    #[cfg(feature = "save")]
    pub save_version: String,
    /// Gameplay rewind history length in ticks (`Engine::keep_rewind`); 0 disables gameplay rewind.
    #[cfg(feature = "rewind")]
    pub rewind_ticks: usize,
    /// Debug time controls history length in ticks (`Engine::enable_time_controls`); 0 disables time controls.
    #[cfg(feature = "rewind")]
    pub time_controls_ticks: usize,
    /// Hotkeys for debug time controls (`None` disables hotkeys while keeping API controls).
    #[cfg(feature = "rewind")]
    pub time_keys: Option<crate::timeline::TimeKeys>,
    /// Rolling clip capture window in seconds (`Engine::keep_clips`); 0 disables clip capture.
    #[cfg(feature = "clips")]
    pub clip_seconds: u32,
    /// Output formatting options for saved clips (`Clips::options`).
    #[cfg(feature = "clips")]
    pub clip_options: crate::clips::ClipOptions,
    /// Hotkey for clip capture (`None` disables the hotkey while keeping API capture).
    #[cfg(feature = "clips")]
    pub clip_keys: Option<crate::clips::ClipKeys>,
    /// Output directory for saved clips (`Clips::dir`, `"clips"` by default).
    #[cfg(feature = "clips")]
    pub clip_dir: std::path::PathBuf,
    /// Rolling bug report history window in seconds (`Engine::keep_bugs`); 0 disables rolling bug capture.
    #[cfg(feature = "bugs")]
    pub bug_seconds: u32,
    /// Hotkey for saving bug reports (`None` disables the hotkey while keeping API capture).
    #[cfg(feature = "bugs")]
    pub bug_keys: Option<crate::bugs::BugKeys>,
    /// Output directory for automatic `.vlbug` bug reports (`Bugs::dir`, `"bugs"` by default).
    #[cfg(feature = "bugs")]
    pub bug_dir: std::path::PathBuf,
    /// Optional recorded input log to play back automatically from tick 0 (`Engine::play_input`).
    pub replay_input: Option<InputLog>,
    /// Optional `.vlbug` bug report to load and replay on startup (`Engine::load_bug_report`).
    #[cfg(feature = "bugs")]
    pub bug_report: Option<crate::bugs::BugReport>,
    /// How the world is looked at (SPEC 7): `View::Side`, the default, or `View::TopDown`,
    /// where actors walk a floor in eight directions with no gravity. Read once, when the
    /// engine is made; the world keeps it from then on (`World::view`).
    pub view: View,
}

impl Config {
    pub fn new(title: &str) -> Config {
        Config {
            title: title.into(),
            gfx: Default::default(),
            tick_rate: 60,
            window_scale: 1,
            vsync: true,
            window: crate::window::WindowMode::Windowed,
            fullscreen_key: Some(crate::window::KeyChord { with: Some(Key::Alt), key: Key::Enter }),
            seed: 1,
            audio: true,
            max_actors: 4096,
            arena_bytes: 64 * 1024,
            show_stats: false,
            icon: None,
            app_id: None,
            user_dir: None,
            #[cfg(feature = "save")]
            save_version: String::new(),
            #[cfg(feature = "rewind")]
            rewind_ticks: 0,
            #[cfg(feature = "rewind")]
            time_controls_ticks: 0,
            #[cfg(feature = "rewind")]
            time_keys: Some(crate::timeline::TimeKeys::default()),
            #[cfg(feature = "clips")]
            clip_seconds: 0,
            #[cfg(feature = "clips")]
            clip_options: crate::clips::ClipOptions::default(),
            #[cfg(feature = "clips")]
            clip_keys: Some(crate::clips::ClipKeys::default()),
            #[cfg(feature = "clips")]
            clip_dir: std::path::PathBuf::from("clips"),
            #[cfg(feature = "bugs")]
            bug_seconds: 0,
            #[cfg(feature = "bugs")]
            bug_keys: Some(crate::bugs::BugKeys::default()),
            #[cfg(feature = "bugs")]
            bug_dir: std::path::PathBuf::from("bugs"),
            replay_input: None,
            #[cfg(feature = "bugs")]
            bug_report: None,
            view: View::Side,
        }
    }

    /// Chooses the view (`Config::view`): `View::TopDown` for a game seen from above.
    pub fn view(mut self, view: View) -> Config {
        self.view = view;
        self
    }

    pub fn virtual_size(mut self, w: u32, h: u32) -> Config {
        self.gfx.virtual_size = (w, h);
        self
    }

    /// A pixel-art game of this virtual size: `GfxConfig::pixel_art`'s atlas pages and look
    /// (`Settings::pixel_art`), keeping the rest of `gfx`, and a `window_scale` that opens the
    /// window about 1280 pixels wide. Use it in place of `virtual_size`; set a different
    /// `window_scale` after it.
    pub fn pixel_art(mut self, w: u32, h: u32) -> Config {
        let preset = crate::gfx::GfxConfig::pixel_art();
        self.gfx = crate::gfx::GfxConfig { virtual_size: (w, h), atlas_page_size: preset.atlas_page_size, settings: preset.settings, ..self.gfx };
        self.window_scale = (1280 / w.max(1)).max(1);
        self
    }

    /// Names the folder for the player's files (`Config::app_id`).
    pub fn app_id(mut self, id: impl Into<String>) -> Config {
        self.app_id = Some(id.into());
        self
    }

    /// Puts the player's files in `dir` (`Config::user_dir`), in place of the system's folder.
    pub fn user_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Config {
        self.user_dir = Some(dir.into());
        self
    }

    pub fn window_scale(mut self, scale: u32) -> Config {
        self.window_scale = scale.max(1);
        self
    }

    /// Enables gameplay rewind history (`Engine::keep_rewind`) for `ticks` ticks (0 turns it off).
    #[cfg(feature = "rewind")]
    pub fn rewind_ticks(mut self, ticks: usize) -> Config {
        self.rewind_ticks = ticks;
        self
    }

    /// Enables debug time controls (`Engine::enable_time_controls`) keeping `ticks` ticks of history.
    #[cfg(feature = "rewind")]
    pub fn time_controls(mut self, ticks: usize) -> Config {
        self.time_controls_ticks = ticks;
        self
    }

    /// Sets the hotkeys for debug time controls (`None` disables hotkeys).
    #[cfg(feature = "rewind")]
    pub fn time_keys(mut self, keys: Option<crate::timeline::TimeKeys>) -> Config {
        self.time_keys = keys;
        self
    }

    /// Enables rolling clip capture (`Engine::keep_clips`) for up to `seconds` seconds (0 turns it off).
    #[cfg(feature = "clips")]
    pub fn clips(mut self, seconds: u32) -> Config {
        self.clip_seconds = seconds;
        self
    }

    /// Sets formatting options for saved clips (`Clips::options`).
    #[cfg(feature = "clips")]
    pub fn clip_options(mut self, options: crate::clips::ClipOptions) -> Config {
        self.clip_options = options;
        self
    }

    /// Sets the hotkey for clip capture (`None` disables the hotkey).
    #[cfg(feature = "clips")]
    pub fn clip_keys(mut self, keys: Option<crate::clips::ClipKeys>) -> Config {
        self.clip_keys = keys;
        self
    }

    /// Sets the directory where clip folders are written (`Clips::dir`).
    #[cfg(feature = "clips")]
    pub fn clip_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Config {
        self.clip_dir = dir.into();
        self
    }

    /// Enables rolling bug report capture (`Engine::keep_bugs`) for up to `seconds` seconds (0 turns it off).
    #[cfg(feature = "bugs")]
    pub fn bugs(mut self, seconds: u32) -> Config {
        self.bug_seconds = seconds;
        self
    }

    /// Sets the hotkey for saving bug reports (`None` disables the hotkey).
    #[cfg(feature = "bugs")]
    pub fn bug_keys(mut self, keys: Option<crate::bugs::BugKeys>) -> Config {
        self.bug_keys = keys;
        self
    }

    /// Sets the directory where automatic `.vlbug` bug reports are written (`Bugs::dir`).
    #[cfg(feature = "bugs")]
    pub fn bug_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Config {
        self.bug_dir = dir.into();
        self
    }

    /// Plays back a recorded `InputLog` automatically from startup (`Engine::play_input`).
    pub fn replay_input(mut self, log: InputLog) -> Config {
        self.replay_input = Some(log);
        self
    }

    /// Loads a `.vlbug` `BugReport` on startup and plays its trailing input (`Engine::load_bug_report`).
    #[cfg(feature = "bugs")]
    pub fn bug_report(mut self, report: crate::bugs::BugReport) -> Config {
        self.bug_report = Some(report);
        self
    }

    /// Clones configuration metadata without retaining one-shot startup replay payloads.
    pub(crate) fn without_startup_payloads(&self) -> Config {
        Config {
            replay_input: None,
            #[cfg(feature = "bugs")]
            bug_report: None,
            ..self.clone()
        }
    }

    /// Clones configuration for a background clip worker: keeps gameplay `rewind_ticks` and
    /// rendering/simulation settings, while turning off live tools, clips, bugs, and startup payloads.
    #[cfg(feature = "clips")]
    pub(crate) fn for_worker(&self) -> Config {
        Config {
            #[cfg(feature = "rewind")]
            time_controls_ticks: 0,
            clip_seconds: 0,
            #[cfg(feature = "bugs")]
            bug_seconds: 0,
            replay_input: None,
            #[cfg(feature = "bugs")]
            bug_report: None,
            ..self.clone()
        }
    }
}

/// Frame timing: smoothed for the stats overlay, and the last `TIMED_FRAMES` frames whole,
/// whose percentiles show the slow frames a smoothed figure hides.
#[derive(Clone, Default)]
pub struct Stats {
    pub frame_ms: f32,
    /// Smoothed time of one tick.
    pub update_ms: f32,
    pub draw_ms: f32,
    /// Real time between displayed frames.
    pub frames: TimeRing,
    /// Time a frame spent in its ticks, all of them together, for each frame that ran any.
    pub updates: TimeRing,
    /// Time to draw and submit each frame.
    pub draws: TimeRing,
    pub boot: Boot,
    /// How many maps a streamed level added before their files were read, counted since the
    /// engine began. On the web build every map counts.
    pub stream_waits: u64,
    /// How many maps' files a streamed level started reading ahead, counted since the engine
    /// began.
    pub stream_reads: u64,
    /// How many maps of the streamed level the engine is in are loaded, and how many the
    /// level has; (0, 0) in a level that loads whole. The F1 overlay shows it as `MAPS`.
    pub stream_maps: (u32, u32),
}

pub use voidlith_sim::time_ring::{Spread, TIMED_FRAMES, TimeRing};

/// How long the window loop took to reach its first frame, phase by phase, in the order
/// they ran. Filled by `run`; empty for an engine made any other way.
#[derive(Copy, Clone, Debug, Default)]
pub struct Boot {
    phases: [(&'static str, f32); 8],
    len: usize,
}

impl Boot {
    #[cfg(any(target_arch = "wasm32", feature = "winit-wayland", feature = "winit-x11", feature = "winit-wayland-csd"))]
    pub(crate) fn add(&mut self, name: &'static str, ms: f32) {
        if self.len < self.phases.len() {
            self.phases[self.len] = (name, ms);
            self.len += 1;
        }
    }

    /// Each phase's name and milliseconds.
    pub fn phases(&self) -> &[(&'static str, f32)] {
        &self.phases[..self.len]
    }

    pub fn total_ms(&self) -> f32 {
        self.phases().iter().map(|p| p.1).sum()
    }
}

pub struct Engine<G: Game> {
    pub renderer: Renderer,
    pub game: G,
    pub input: Input,
    /// All snapshottable pure-CPU simulation subsystems (`time`, `rng`, `weather`, `wind`,
    /// `actors`, `lights`, `fx`, `world`). Also reachable directly on `Engine` via `Deref`.
    pub sim: SimState,
    /// Luau scripting host, kept disjoint from `SimState` so `WorldCtx` borrows `&mut SimState`
    /// cleanly while scripts run and `SimState` stays free of `mlua`.
    #[cfg(feature = "lua")]
    pub scripts: Scripts,
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    pub(crate) scripts: ScriptHost,
    pub assets: Assets,
    pub arena: FrameArena,
    /// Sound. Connected to nothing unless the engine was made with a connected `Audio`
    /// (`with_audio`), or until `Audio::open_device` or `connect_offline`.
    pub audio: Audio,
    /// The game's tuned values (SPEC 18.4). Not in snapshots: like code.
    pub tuning: Tuning,
    /// Unified file watching for art, maps, shaders, scripts, and tuning (SPEC 10.4, 17.6).
    pub hot_reload: HotReload,
    /// Host-side pending level plan and background streaming map prefetcher.
    #[cfg(feature = "tiled")]
    pub(crate) level: crate::level::LevelRuntime,
    /// Shared write-through file-edit transaction & undo history for Object Editor and Sheet Editor.
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    pub(crate) edits: crate::edits::Edits,
    pub(crate) user_files: UserFiles,
    /// Mode and vsync of the window. The window loop applies what the game or the fullscreen
    /// key asked for (SPEC 3.1).
    pub window: crate::window::WindowState,
    /// Player-owned preferences persisted in `user_dir` outside **World Save** (ADR-0015).
    pub(crate) prefs: PlayerPrefs,
    pub(crate) prefs_errors: crate::error_sink::ErrorSink,
    /// Flat pixel-font localization tables synced with `prefs.language()` (ADR-0016).
    pub(crate) locale: Localization,
    pub(crate) window_defaults: WindowPrefs,
    pub stats: Stats,
    /// Fixed-tick accumulation, debug time controls and scrubbing, gameplay rewind,
    /// replay playback, unified input recording, audio hush on rewind, and clip triggers.
    pub timeline: Timeline<G>,
    #[cfg(feature = "debug-overlay")]
    pub(crate) panel: Box<crate::tuning::Panel>,
    #[cfg(feature = "debug-overlay")]
    pub(crate) error_panel: crate::debug_panels::ErrorPanel,
    /// Clips of the last seconds (SPEC 18.5): nothing until `keep_clips`.
    #[cfg(feature = "clips")]
    pub clips: crate::clips::Clips,
    /// One-file `.vlbug` bug reports (SPEC 18.6): inactive until `keep_bugs` or explicit save.
    #[cfg(feature = "bugs")]
    pub bugs: crate::bugs::Bugs,
    /// Shared rolling async checkpoint ring serving `keep_clips` and bug reports (inactive by default, rule R9).
    #[cfg(feature = "save")]
    pub(crate) checkpoints: Box<crate::save::checkpoint::CheckpointRing>,
    /// What the engine was made with, its game constructor closure, and any optional post-boot
    /// setup (`setup`): what an engine made again for a clip is made with.
    #[cfg_attr(not(any(feature = "save", feature = "clips", feature = "bugs", feature = "rewind")), allow(dead_code))]
    pub(crate) config: Config,
    #[cfg_attr(not(feature = "clips"), allow(dead_code))]
    pub(crate) init: Init<G>,
    pub(crate) setup: Option<Setup<G>>,
    #[cfg(feature = "save")]
    pub(crate) save_request: Option<SaveRequest>,
    #[cfg(feature = "bugs")]
    pub(crate) bug_request: Option<crate::bugs::BugRequest>,
    #[cfg(feature = "save")]
    pub(crate) last_save_result: Option<Result<std::path::PathBuf, String>>,
    /// Last wind value synced between `sim.wind` and `renderer.settings.wind`, so edits on
    /// either side propagate cleanly without losing either guarantee.
    pub(crate) synced_wind: Vec2,
    /// Foresight's film (SPEC 6). Display data: in no snapshot, save or state hash.
    #[cfg(feature = "foresight")]
    pub(crate) foresight: Box<crate::foresight::Foresight>,
}

impl<G: Game> std::ops::Deref for Engine<G> {
    type Target = SimState;

    fn deref(&self) -> &SimState {
        &self.sim
    }
}

impl<G: Game> std::ops::DerefMut for Engine<G> {
    fn deref_mut(&mut self) -> &mut SimState {
        &mut self.sim
    }
}

/// Non-timeline, non-simulation runtime borrows used to construct `Ctx` from one single site.
struct TickEnv<'a> {
    renderer: &'a mut Renderer,
    assets: &'a mut Assets,
    arena: &'a mut FrameArena,
    tuning: &'a mut Tuning,
    hot_reload: &'a mut HotReload,
    #[cfg(feature = "tiled")]
    level: &'a mut crate::level::LevelRuntime,
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    edits: &'a mut crate::edits::Edits,
    user_files: &'a UserFiles,
    window: &'a mut crate::window::WindowState,
    prefs: &'a mut PlayerPrefs,
    prefs_errors: &'a mut crate::error_sink::ErrorSink,
    locale: &'a mut Localization,
    window_defaults: WindowPrefs,
    #[cfg(feature = "foresight")]
    foresight: &'a mut crate::foresight::Foresight,
    #[cfg(feature = "save")]
    save_request: &'a mut Option<SaveRequest>,
    #[cfg(feature = "bugs")]
    bug_request: &'a mut Option<crate::bugs::BugRequest>,
    #[cfg(feature = "save")]
    last_save_result: &'a Option<Result<std::path::PathBuf, String>>,
}

impl Ctx<'_> {
    /// The window's mode and vsync. Ask for a change and the window loop applies it after the
    /// frame (SPEC 3.1).
    pub fn window(&mut self) -> &mut crate::window::WindowState {
        self.window
    }
}

impl<'a> TickEnv<'a> {
    /// The single authoritative `Ctx` constructor used by boot, `Engine::ctx`, and every tick phase.
    fn into_ctx(
        self,
        sim: &'a mut SimState,
        input: &'a mut Input,
        audio: &'a mut Audio,
        #[cfg(feature = "sim-actors")] scripts: &'a mut ScriptHost,
        clip_request: ClipRequestMut<'a>,
    ) -> Ctx<'a> {
        #[cfg(not(feature = "clips"))]
        let _ = clip_request;
        Ctx {
            sim,
            gfx: self.renderer,
            input,
            assets: self.assets,
            arena: self.arena,
            audio,
            tuning: self.tuning,
            hot_reload: self.hot_reload,
            #[cfg(feature = "tiled")]
            level: self.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: self.edits,
            user_files: self.user_files,
            window: self.window,
            prefs: self.prefs,
            prefs_errors: self.prefs_errors,
            locale: self.locale,
            window_defaults: self.window_defaults,
            #[cfg(feature = "sim-actors")]
            scripts,
            #[cfg(feature = "foresight")]
            foresight: self.foresight,
            #[cfg(feature = "clips")]
            clip_request,
            #[cfg(feature = "save")]
            save_request: self.save_request,
            #[cfg(feature = "bugs")]
            bug_request: self.bug_request,
            #[cfg(feature = "save")]
            last_save_result: self.last_save_result,
        }
    }

    fn ctx<'b>(
        &'b mut self,
        sim: &'b mut SimState,
        input: &'b mut Input,
        audio: &'b mut Audio,
        #[cfg(feature = "sim-actors")] scripts: &'b mut ScriptHost,
        clip_request: ClipRequestMut<'b>,
    ) -> Ctx<'b> {
        TickEnv {
            renderer: self.renderer,
            assets: self.assets,
            arena: self.arena,
            tuning: self.tuning,
            hot_reload: self.hot_reload,
            #[cfg(feature = "tiled")]
            level: self.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: self.edits,
            user_files: self.user_files,
            window: self.window,
            prefs: self.prefs,
            prefs_errors: self.prefs_errors,
            locale: self.locale,
            window_defaults: self.window_defaults,
            #[cfg(feature = "foresight")]
            foresight: self.foresight,
            #[cfg(feature = "save")]
            save_request: self.save_request,
            #[cfg(feature = "bugs")]
            bug_request: self.bug_request,
            #[cfg(feature = "save")]
            last_save_result: self.last_save_result,
        }
        .into_ctx(
            sim,
            input,
            audio,
            #[cfg(feature = "sim-actors")]
            scripts,
            clip_request,
        )
    }
}

/// Borrowed host state passed into `run_game_tick_parts` alongside `TimelineCore`, `SimState`, and `GameDyn`.
struct TickHost<'a> {
    env: TickEnv<'a>,
    synced_wind: &'a mut Vec2,
    input: &'a mut Input,
    audio: &'a mut Audio,
    #[cfg(feature = "sim-actors")]
    scripts: &'a mut ScriptHost,
}

/// Type-erased `Game` hook seam so `EngineHost`, `TimelineCore`, `level`, `save`, `bugs`,
/// `clips`, `diagnostics`, and `tuning::panel` compile once in `voidlith-internal` instead
/// of monomorphizing per `Game` type.
pub(crate) trait GameDyn {
    #[cfg(feature = "rewind")]
    fn as_any(&self) -> &dyn std::any::Any;
    #[cfg(feature = "rewind")]
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    fn update(&mut self, ctx: &mut Ctx);
    fn draw(&self, frame: &mut Frame);
    #[cfg(feature = "rewind")]
    fn rewound(&mut self, before: &dyn std::any::Any);
    #[cfg(feature = "rewind")]
    fn while_rewinding(&mut self, ctx: &mut Ctx);
    #[cfg(feature = "tiled")]
    fn map_reloaded(&mut self, ctx: &mut Ctx, map: usize);
    #[cfg(feature = "tiled")]
    fn level_entered(&mut self, ctx: &mut Ctx);
    #[cfg(feature = "save")]
    fn save_state(&self) -> Result<Option<Vec<u8>>, String>;
    #[cfg(feature = "save")]
    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String>;
}

impl<G: Game> GameDyn for G {
    #[cfg(feature = "rewind")]
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    #[cfg(feature = "rewind")]
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn update(&mut self, ctx: &mut Ctx) {
        Game::update(self, ctx);
    }
    fn draw(&self, frame: &mut Frame) {
        Game::draw(self, frame);
    }
    #[cfg(feature = "rewind")]
    fn rewound(&mut self, before: &dyn std::any::Any) {
        let before = before.downcast_ref::<G>().expect("GameDyn::rewound type mismatch");
        Game::rewound(self, before);
    }
    #[cfg(feature = "rewind")]
    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        Game::while_rewinding(self, ctx);
    }
    #[cfg(feature = "tiled")]
    fn map_reloaded(&mut self, ctx: &mut Ctx, map: usize) {
        Game::map_reloaded(self, ctx, map);
    }
    #[cfg(feature = "tiled")]
    fn level_entered(&mut self, ctx: &mut Ctx) {
        Game::level_entered(self, ctx);
    }
    #[cfg(feature = "save")]
    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        Game::save_state(self)
    }
    #[cfg(feature = "save")]
    fn load_state(&mut self, game_version: &str, bytes: &[u8]) -> Result<(), String> {
        Game::load_state(self, game_version, bytes)
    }
}

/// Non-generic mutable borrow view over every non-`G` field of [`Engine<G>`].
pub(crate) struct EngineHost<'a> {
    pub(crate) renderer: &'a mut Renderer,
    pub(crate) input: &'a mut Input,
    pub(crate) sim: &'a mut SimState,
    #[cfg(feature = "sim-actors")]
    pub(crate) scripts: &'a mut ScriptHost,
    pub(crate) assets: &'a mut Assets,
    pub(crate) arena: &'a mut FrameArena,
    pub(crate) audio: &'a mut Audio,
    pub(crate) tuning: &'a mut Tuning,
    pub(crate) hot_reload: &'a mut HotReload,
    #[cfg(feature = "tiled")]
    pub(crate) level: &'a mut crate::level::LevelRuntime,
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    pub(crate) edits: &'a mut crate::edits::Edits,
    pub(crate) user_files: &'a UserFiles,
    pub(crate) window: &'a mut crate::window::WindowState,
    pub(crate) prefs: &'a mut PlayerPrefs,
    pub(crate) prefs_errors: &'a mut crate::error_sink::ErrorSink,
    pub(crate) locale: &'a mut Localization,
    pub(crate) window_defaults: WindowPrefs,
    pub(crate) stats: &'a mut Stats,
    pub(crate) timeline_core: &'a mut TimelineCore,
    #[cfg(feature = "rewind")]
    pub(crate) timeline_controls: &'a mut crate::timeline::TimeControls,
    #[cfg(feature = "debug-overlay")]
    pub(crate) panel: &'a mut crate::tuning::Panel,
    #[cfg(feature = "debug-overlay")]
    pub(crate) error_panel: &'a mut crate::debug_panels::ErrorPanel,
    #[cfg(feature = "clips")]
    pub(crate) clips: &'a mut crate::clips::Clips,
    #[cfg(feature = "bugs")]
    pub(crate) bugs: &'a mut crate::bugs::Bugs,
    #[cfg(feature = "save")]
    pub(crate) checkpoints: &'a mut crate::save::checkpoint::CheckpointRing,
    #[cfg_attr(not(any(feature = "save", feature = "clips", feature = "bugs", feature = "rewind")), allow(dead_code))]
    pub(crate) config: &'a mut Config,
    #[cfg(feature = "save")]
    pub(crate) save_request: &'a mut Option<SaveRequest>,
    #[cfg(feature = "bugs")]
    pub(crate) bug_request: &'a mut Option<crate::bugs::BugRequest>,
    #[cfg(feature = "save")]
    pub(crate) last_save_result: &'a mut Option<Result<std::path::PathBuf, String>>,
    pub(crate) synced_wind: &'a mut Vec2,
    #[cfg(feature = "foresight")]
    pub(crate) foresight: &'a mut crate::foresight::Foresight,
}

/// Non-generic shared borrow view over every non-`G` field of [`Engine<G>`].
pub(crate) struct EngineHostRef<'a> {
    pub(crate) renderer: &'a Renderer,
    #[cfg_attr(not(all(feature = "foresight", feature = "debug-overlay", feature = "rewind")), allow(dead_code))]
    pub(crate) input: &'a Input,
    pub(crate) sim: &'a SimState,
    #[cfg(feature = "sim-actors")]
    pub(crate) scripts: &'a ScriptHost,
    pub(crate) assets: &'a Assets,
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    pub(crate) audio: &'a Audio,
    pub(crate) tuning: &'a Tuning,
    pub(crate) prefs_errors: &'a crate::error_sink::ErrorSink,
    pub(crate) timeline_core: &'a TimelineCore,
    #[cfg(feature = "rewind")]
    #[cfg_attr(not(all(feature = "foresight", feature = "debug-overlay")), allow(dead_code))]
    pub(crate) timeline_controls: &'a crate::timeline::TimeControls,
    #[cfg_attr(not(feature = "save"), allow(dead_code))]
    pub(crate) config: &'a Config,
    pub(crate) synced_wind: Vec2,
    #[cfg(feature = "foresight")]
    pub(crate) foresight: &'a crate::foresight::Foresight,
}

struct EngineInitParts {
    input: Input,
    sim: SimState,
    #[cfg(feature = "sim-actors")]
    scripts: ScriptHost,
    assets: Assets,
    arena: FrameArena,
    tuning: Tuning,
    hot_reload: HotReload,
    #[cfg(feature = "tiled")]
    level: crate::level::LevelRuntime,
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    edits: crate::edits::Edits,
    window: crate::window::WindowState,
    prefs: PlayerPrefs,
    prefs_errors: crate::error_sink::ErrorSink,
    locale: Localization,
    window_defaults: WindowPrefs,
    timeline_core: TimelineCore,
    #[cfg(feature = "rewind")]
    timeline_controls: crate::timeline::TimeControls,
    #[cfg(feature = "clips")]
    clips: crate::clips::Clips,
    #[cfg(feature = "bugs")]
    bugs: crate::bugs::Bugs,
    config: Config,
    #[cfg(feature = "save")]
    save_request: Option<SaveRequest>,
    #[cfg(feature = "bugs")]
    bug_request: Option<crate::bugs::BugRequest>,
    #[cfg(feature = "save")]
    last_save_result: Option<Result<std::path::PathBuf, String>>,
    synced_wind: Vec2,
    #[cfg(feature = "foresight")]
    foresight: Box<crate::foresight::Foresight>,
}

impl EngineInitParts {
    #[inline(never)]
    fn build(renderer: &mut Renderer, cfg: &Config, audio: &mut Audio, user_files: &UserFiles, on_init: &mut dyn FnMut(&mut Ctx)) -> Self {
        renderer.settings.show_stats = cfg.show_stats;
        let mut sim = SimState::new(cfg.tick_rate, cfg.seed, cfg.max_actors).in_view(cfg.view);
        audio.set_tick_rate(cfg.tick_rate);
        #[cfg(feature = "tiled")]
        sim.world.set_stream_view(renderer.virtual_size().length() * 0.5);
        #[cfg(feature = "lua")]
        let mut scripts = Scripts::new(cfg.max_actors).expect("the Lua host failed to start");
        #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
        let mut scripts = ScriptHost::new(cfg.max_actors);
        let mut input = Input::default();
        let mut assets = Assets::default();
        let mut arena = FrameArena::new(cfg.arena_bytes);
        let mut tuning = Tuning::default();
        let mut hot_reload = HotReload::new();
        #[cfg(feature = "tiled")]
        let mut level = crate::level::LevelRuntime::default();
        #[cfg(any(feature = "tiled", feature = "aseprite"))]
        let mut edits = crate::edits::Edits::default();
        let window_defaults = WindowPrefs { mode: cfg.window, vsync: cfg.vsync };
        let mut window = crate::window::WindowState::new(cfg.window, cfg.vsync);
        let mut prefs_errors = crate::error_sink::ErrorSink::new(16, crate::error_sink::Overflow::DropOldest);
        let mut locale = Localization::new(DEFAULT_LOCALE);
        let mut prefs = crate::prefs::load_and_apply_prefs(user_files, window_defaults, audio, &mut window, renderer, &mut locale, &mut prefs_errors);
        #[allow(unused_mut)]
        let mut timeline_core = TimelineCore::new();
        #[cfg(feature = "rewind")]
        let timeline_controls = {
            let mut c = crate::timeline::TimeControls::default();
            c.keys = cfg.time_keys;
            c
        };
        #[cfg(feature = "clips")]
        let clips = {
            let mut clips = crate::clips::Clips::default();
            clips.options = cfg.clip_options;
            clips.keys = cfg.clip_keys;
            clips.dir = cfg.clip_dir.clone();
            clips
        };
        #[cfg(feature = "bugs")]
        let bugs = {
            let mut bugs = crate::bugs::Bugs::default();
            bugs.keys = cfg.bug_keys;
            bugs.dir = cfg.bug_dir.clone();
            bugs
        };
        #[cfg(feature = "save")]
        let mut save_request = None;
        #[cfg(feature = "bugs")]
        let mut bug_request = None;
        #[cfg(feature = "save")]
        let last_save_result = None;
        let mut synced_wind = renderer.settings.wind;
        sim.wind = synced_wind;
        #[cfg(feature = "foresight")]
        let mut foresight = Box::<crate::foresight::Foresight>::default();
        {
            let mut env = TickEnv {
                renderer,
                assets: &mut assets,
                arena: &mut arena,
                tuning: &mut tuning,
                hot_reload: &mut hot_reload,
                #[cfg(feature = "tiled")]
                level: &mut level,
                #[cfg(any(feature = "tiled", feature = "aseprite"))]
                edits: &mut edits,
                user_files,
                window: &mut window,
                prefs: &mut prefs,
                prefs_errors: &mut prefs_errors,
                locale: &mut locale,
                window_defaults,
                #[cfg(feature = "foresight")]
                foresight: &mut foresight,
                #[cfg(feature = "save")]
                save_request: &mut save_request,
                #[cfg(feature = "bugs")]
                bug_request: &mut bug_request,
                #[cfg(feature = "save")]
                last_save_result: &last_save_result,
            };
            #[cfg(feature = "clips")]
            let clip_req = &mut timeline_core.clip_request;
            #[cfg(not(feature = "clips"))]
            let clip_req = ();
            let mut ctx = env.ctx(
                &mut sim,
                &mut input,
                audio,
                #[cfg(feature = "sim-actors")]
                &mut scripts,
                clip_req,
            );
            on_init(&mut ctx);
        }
        input.apply_bindings(prefs.bindings());
        sync_wind_pair(&mut synced_wind, &mut sim, renderer);
        EngineInitParts {
            input,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            assets,
            arena,
            tuning,
            hot_reload,
            #[cfg(feature = "tiled")]
            level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits,
            window,
            prefs,
            prefs_errors,
            locale,
            window_defaults,
            timeline_core,
            #[cfg(feature = "rewind")]
            timeline_controls,
            #[cfg(feature = "clips")]
            clips,
            #[cfg(feature = "bugs")]
            bugs,
            config: cfg.without_startup_payloads(),
            #[cfg(feature = "save")]
            save_request,
            #[cfg(feature = "bugs")]
            bug_request,
            #[cfg(feature = "save")]
            last_save_result,
            synced_wind,
            #[cfg(feature = "foresight")]
            foresight,
        }
    }
}

impl EngineHostRef<'_> {
    pub(crate) fn effective_wind(&self) -> Vec2 {
        if self.renderer.settings.wind != self.synced_wind {
            self.renderer.settings.wind
        } else {
            self.sim.wind
        }
    }

    pub(crate) fn light_at(&self, pos: Vec2) -> crate::color::Color {
        self.renderer.light_at(&self.sim.world, &self.sim.lights, &self.sim.actors, &self.sim.fx, &self.sim.weather, self.sim.time.world_ticks(), pos)
    }

    pub(crate) fn state_hash(&self) -> u64 {
        let mut hash = StateHash::new();
        self.sim.hash_into_with_wind(self.effective_wind(), &mut hash);
        #[cfg(feature = "sim-actors")]
        self.scripts.hash_into(&self.sim.actors, &mut hash);
        hash.finish()
    }
}

impl<'a> EngineHost<'a> {
    pub(crate) fn into_ctx(self) -> Ctx<'a> {
        let env = TickEnv {
            renderer: self.renderer,
            assets: self.assets,
            arena: self.arena,
            tuning: self.tuning,
            hot_reload: self.hot_reload,
            #[cfg(feature = "tiled")]
            level: self.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: self.edits,
            user_files: self.user_files,
            window: self.window,
            prefs: self.prefs,
            prefs_errors: self.prefs_errors,
            locale: self.locale,
            window_defaults: self.window_defaults,
            #[cfg(feature = "foresight")]
            foresight: self.foresight,
            #[cfg(feature = "save")]
            save_request: self.save_request,
            #[cfg(feature = "bugs")]
            bug_request: self.bug_request,
            #[cfg(feature = "save")]
            last_save_result: self.last_save_result,
        };
        #[cfg(feature = "clips")]
        let clip_req = &mut self.timeline_core.clip_request;
        #[cfg(not(feature = "clips"))]
        let clip_req = ();
        env.into_ctx(
            self.sim,
            self.input,
            self.audio,
            #[cfg(feature = "sim-actors")]
            self.scripts,
            clip_req,
        )
    }

    #[cfg(any(feature = "save", all(feature = "foresight", feature = "debug-overlay", feature = "rewind")))]
    pub(crate) fn as_ref(&self) -> EngineHostRef<'_> {
        EngineHostRef {
            renderer: self.renderer,
            input: self.input,
            sim: self.sim,
            #[cfg(feature = "sim-actors")]
            scripts: self.scripts,
            assets: self.assets,
            audio: self.audio,
            tuning: self.tuning,
            prefs_errors: self.prefs_errors,
            timeline_core: self.timeline_core,
            #[cfg(feature = "rewind")]
            timeline_controls: self.timeline_controls,
            config: self.config,
            synced_wind: *self.synced_wind,
            #[cfg(feature = "foresight")]
            foresight: self.foresight,
        }
    }

    #[cfg(feature = "rewind")]
    #[inline]
    pub(crate) fn timeline_controls_ref(&self) -> ControlsRef<'_> {
        self.timeline_controls
    }

    #[cfg(not(feature = "rewind"))]
    #[inline]
    pub(crate) fn timeline_controls_ref(&self) -> ControlsRef<'_> {}

    pub(crate) fn sync_wind(&mut self) {
        sync_wind_pair(self.synced_wind, self.sim, self.renderer);
    }

    #[cfg(feature = "save")]
    pub(crate) fn apply_restored_wind(&mut self) {
        apply_restored_wind(self.synced_wind, self.sim, self.renderer);
    }

    #[cfg_attr(not(any(feature = "save", feature = "bugs")), allow(dead_code))]
    #[inline]
    pub(crate) fn in_clip_worker(&self) -> bool {
        #[cfg(feature = "clips")]
        {
            self.clips.in_worker
        }
        #[cfg(not(feature = "clips"))]
        {
            false
        }
    }

    #[cfg(any(feature = "tiled", all(feature = "debug-overlay", feature = "aseprite")))]
    pub(crate) fn ctx(&mut self) -> Ctx<'_> {
        let env = TickEnv {
            renderer: self.renderer,
            assets: self.assets,
            arena: self.arena,
            tuning: self.tuning,
            hot_reload: self.hot_reload,
            #[cfg(feature = "tiled")]
            level: self.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: self.edits,
            user_files: self.user_files,
            window: self.window,
            prefs: self.prefs,
            prefs_errors: self.prefs_errors,
            locale: self.locale,
            window_defaults: self.window_defaults,
            #[cfg(feature = "foresight")]
            foresight: self.foresight,
            #[cfg(feature = "save")]
            save_request: self.save_request,
            #[cfg(feature = "bugs")]
            bug_request: self.bug_request,
            #[cfg(feature = "save")]
            last_save_result: self.last_save_result,
        };
        #[cfg(feature = "clips")]
        let clip_req = &mut self.timeline_core.clip_request;
        #[cfg(not(feature = "clips"))]
        let clip_req = ();
        env.into_ctx(
            self.sim,
            self.input,
            self.audio,
            #[cfg(feature = "sim-actors")]
            self.scripts,
            clip_req,
        )
    }

    #[cfg(feature = "tiled")]
    pub(crate) fn enter_pending_level(&mut self, game: &mut dyn GameDyn) -> Result<(), String> {
        let mut ctx = self.ctx();
        crate::level::enter_pending(game, &mut ctx)
    }

    #[cfg(all(feature = "rewind", feature = "debug-overlay"))]
    pub(crate) fn commit_edit(&mut self, game: &dyn GameDyn) {
        self.sync_wind();
        self.timeline_core.commit_edit(
            self.timeline_controls,
            self.sim,
            #[cfg(feature = "sim-actors")]
            Some(self.scripts),
            game.as_any(),
        );
        #[cfg(feature = "save")]
        self.checkpoints.clear(self.sim.time.played());
    }

    fn sync_stream_stats(&mut self) {
        #[cfg(feature = "tiled")]
        {
            self.stats.stream_waits = self.level.prefetch.waits;
            self.stats.stream_reads = self.level.prefetch.reads;
            let total = self.sim.world.level_stream().map_or(0, |s| s.maps().len());
            let loaded = if total == 0 { 0 } else { self.sim.world.level().map_or(0, |l| l.maps.len()) };
            self.stats.stream_maps = (loaded as u32, total as u32);
        }
    }

    fn window_frame(&mut self) {
        let Some(chord) = self.config.fullscreen_key else { return };
        let pressed = match chord.with {
            Some(with) => self.input.frame_pressed_while(chord.key, with),
            None => self.input.frame_pressed(chord.key),
        };
        if pressed {
            self.window.toggle_fullscreen();
            self.prefs.set_window_mode(self.window.mode());
            crate::prefs::save_if_stored(self.prefs, self.user_files, self.prefs_errors);
            self.input.withhold(chord.key);
        }
    }
}

#[cfg(feature = "foresight")]
#[derive(Copy, Clone)]
struct UpdateRan {
    began_held: bool,
}

struct EngineTickDriver<'a, 'b, 'c> {
    game: &'a mut dyn GameDyn,
    env: &'b mut TickEnv<'c>,
    synced_wind: &'b mut Vec2,
    #[cfg(feature = "foresight")]
    update_ran: Option<UpdateRan>,
}

impl crate::timeline::TickDriver for EngineTickDriver<'_, '_, '_> {
    #[cfg(feature = "rewind")]
    fn game_any(&self) -> &dyn std::any::Any {
        self.game.as_any()
    }
    #[cfg(feature = "rewind")]
    fn game_any_mut(&mut self) -> &mut dyn std::any::Any {
        self.game.as_any_mut()
    }
    fn on_phase(
        &mut self,
        phase: TickPhase,
        sim: &mut SimState,
        scripts: crate::timeline::ScriptsMut<'_>,
        input: &mut Input,
        audio: &mut Audio,
        clip_request: ClipRequestMut<'_>,
    ) {
        #[cfg(not(feature = "sim-actors"))]
        let _ = scripts;
        let env = &mut *self.env;
        let game = &mut *self.game;
        match phase {
            #[cfg(feature = "rewind")]
            TickPhase::WhileRewinding => {
                #[cfg(feature = "foresight")]
                env.foresight.end();
                env.arena.reset();
                let mut ctx = env.ctx(
                    sim,
                    input,
                    audio,
                    #[cfg(feature = "sim-actors")]
                    scripts.expect("engine always passes scripts"),
                    clip_request,
                );
                game.while_rewinding(&mut ctx);
            }
            TickPhase::Update { held } => {
                env.arena.reset();
                #[cfg(feature = "foresight")]
                env.foresight.forget_request();
                let view_size = env.renderer.virtual_size();
                let arena = &mut *env.arena;
                let hot_reload = &mut *env.hot_reload;
                #[cfg(feature = "tiled")]
                let level = &mut *env.level;
                #[cfg(any(feature = "tiled", feature = "aseprite"))]
                let edits = &mut *env.edits;
                let user_files = env.user_files;
                let window = &mut *env.window;
                let prefs = &mut *env.prefs;
                let prefs_errors = &mut *env.prefs_errors;
                let locale = &mut *env.locale;
                let window_defaults = env.window_defaults;
                #[cfg(feature = "foresight")]
                let foresight = &mut *env.foresight;
                #[cfg(feature = "save")]
                let save_request = &mut *env.save_request;
                #[cfg(feature = "bugs")]
                let bug_request = &mut *env.bug_request;
                #[cfg(feature = "save")]
                let last_save_result = env.last_save_result;
                let mut host = HostTick {
                    assets: &mut *env.assets,
                    input,
                    audio,
                    tuning: &mut *env.tuning,
                    #[cfg(feature = "sim-actors")]
                    scripts: scripts.expect("engine always passes scripts"),
                    gfx: Some(LiveGfx { renderer: &mut *env.renderer, synced_wind: self.synced_wind }),
                    on_update: Some(|parts: &mut crate::tick::UpdateParts<'_>| {
                        let renderer = &mut *parts.gfx.as_mut().expect("live tick always carries renderer").renderer;
                        let mut ctx = TickEnv {
                            renderer,
                            assets: parts.assets,
                            arena,
                            tuning: parts.tuning,
                            hot_reload,
                            #[cfg(feature = "tiled")]
                            level,
                            #[cfg(any(feature = "tiled", feature = "aseprite"))]
                            edits,
                            user_files,
                            window,
                            prefs,
                            prefs_errors,
                            locale,
                            window_defaults,
                            #[cfg(feature = "foresight")]
                            foresight,
                            #[cfg(feature = "save")]
                            save_request,
                            #[cfg(feature = "bugs")]
                            bug_request,
                            #[cfg(feature = "save")]
                            last_save_result,
                        }
                        .into_ctx(
                            parts.sim,
                            parts.input,
                            parts.audio,
                            #[cfg(feature = "sim-actors")]
                            parts.scripts,
                            clip_request,
                        );
                        #[cfg(feature = "tiled")]
                        if ctx.assets.has_reloaded_maps() {
                            let maps = ctx.assets.take_reloaded_maps();
                            for &(map, serial) in &maps {
                                if ctx.sim.world.tilemaps.get(map).is_some_and(|m| m.serial() == serial) {
                                    crate::level::respawn_reloaded(&mut ctx, map);
                                    game.map_reloaded(&mut ctx, map);
                                }
                            }
                            ctx.assets.recycle_reloaded_maps(maps);
                        }
                        game.update(&mut ctx);
                    }),
                };
                step_sim_or_held(sim, held, view_size, &mut host);
                #[cfg(feature = "foresight")]
                {
                    self.update_ran = Some(UpdateRan { began_held: held });
                }
            }
        }
    }
    #[cfg(feature = "rewind")]
    fn on_rewound(&mut self, before: &dyn std::any::Any) {
        self.game.rewound(before);
    }
}

fn run_game_tick_parts(
    timeline_core: &mut TimelineCore,
    controls: crate::timeline::ControlsMut<'_>,
    sim: &mut SimState,
    game: &mut dyn GameDyn,
    host: &mut TickHost<'_>,
) -> Option<f32> {
    let env = &mut host.env;
    let synced_wind = &mut *host.synced_wind;
    sync_wind_pair(synced_wind, sim, env.renderer);
    let mouse_world = env.renderer.window_to_world(host.input.mouse_window);
    let mouse_screen = env.renderer.window_to_screen(host.input.mouse_window);
    #[cfg(feature = "sim-actors")]
    let host_scripts = Some(&mut *host.scripts);
    #[cfg(not(feature = "sim-actors"))]
    let host_scripts = ();
    let mut driver = EngineTickDriver {
        game,
        env,
        synced_wind,
        #[cfg(feature = "foresight")]
        update_ran: None,
    };
    #[cfg(feature = "rewind")]
    let controls_for_tick = &mut *controls;
    #[cfg(not(feature = "rewind"))]
    let controls_for_tick = controls;
    let outcome = timeline_core.run_tick(
        controls_for_tick,
        sim,
        host_scripts,
        &mut driver,
        host.input,
        host.audio,
        mouse_world,
        mouse_screen,
    );
    #[cfg(feature = "foresight")]
    let update_ran = driver.update_ran;
    drop(driver);
    if outcome.world_stepped {
        host.env.renderer.sim_steps += 1;
    }
    apply_restored_wind(host.synced_wind, sim, host.env.renderer);
    #[cfg(feature = "tiled")]
    if host.env.level.has_pending() {
        #[cfg(feature = "clips")]
        let clip_req = &mut timeline_core.clip_request;
        #[cfg(not(feature = "clips"))]
        let clip_req = ();
        let mut ctx = host.ctx(sim, clip_req);
        let _ = crate::level::enter_pending(game, &mut ctx);
        sync_wind_pair(host.synced_wind, sim, host.env.renderer);
    }
    #[cfg(feature = "tiled")]
    if sim.world.level_stream().is_some() {
        #[cfg(feature = "clips")]
        let clip_req = &mut timeline_core.clip_request;
        #[cfg(not(feature = "clips"))]
        let clip_req = ();
        let mut ctx = host.ctx(sim, clip_req);
        crate::level::stream(&mut ctx);
        sync_wind_pair(host.synced_wind, sim, host.env.renderer);
    }
    #[cfg(feature = "foresight")]
    if let Some(UpdateRan { began_held }) = update_ran {
        let wind_x = host.env.renderer.settings.wind.x;
        host.env.foresight.end_of_tick(sim, host.env.tuning, wind_x, began_held);
    }
    #[cfg(feature = "rewind")]
    let controls_ref: crate::timeline::ControlsRef<'_> = &*controls;
    #[cfg(not(feature = "rewind"))]
    let controls_ref: crate::timeline::ControlsRef<'_> = ();
    #[cfg(feature = "debug-overlay")]
    let speed = timeline_core.debug_speed(controls_ref);
    #[cfg(not(feature = "debug-overlay"))]
    let speed = 1.0;
    host.audio.keep_time_under(&sim.time, timeline_core.is_paused(controls_ref), speed);
    #[cfg(feature = "clips")]
    {
        outcome.clip
    }
    #[cfg(not(feature = "clips"))]
    {
        None
    }
}

impl EngineHost<'_> {
    pub(crate) fn tick(
        &mut self,
        game: &mut dyn GameDyn,
        #[cfg(feature = "clips")] on_clip: &mut dyn FnMut(&mut Self, f32),
    ) {
        let clip = {
            let mut host = TickHost {
                env: TickEnv {
                    renderer: self.renderer,
                    assets: self.assets,
                    arena: self.arena,
                    tuning: self.tuning,
                    hot_reload: self.hot_reload,
                    #[cfg(feature = "tiled")]
                    level: self.level,
                    #[cfg(any(feature = "tiled", feature = "aseprite"))]
                    edits: self.edits,
                    user_files: self.user_files,
                    window: self.window,
                    prefs: self.prefs,
                    prefs_errors: self.prefs_errors,
                    locale: self.locale,
                    window_defaults: self.window_defaults,
                    #[cfg(feature = "foresight")]
                    foresight: self.foresight,
                    #[cfg(feature = "save")]
                    save_request: self.save_request,
                    #[cfg(feature = "bugs")]
                    bug_request: self.bug_request,
                    #[cfg(feature = "save")]
                    last_save_result: self.last_save_result,
                },
                synced_wind: self.synced_wind,
                input: self.input,
                audio: self.audio,
                #[cfg(feature = "sim-actors")]
                scripts: self.scripts,
            };
            #[cfg(feature = "rewind")]
            let controls = &mut *self.timeline_controls;
            #[cfg(not(feature = "rewind"))]
            let controls = ();
            run_game_tick_parts(self.timeline_core, controls, self.sim, game, &mut host)
        };
        self.sync_stream_stats();
        #[cfg(feature = "clips")]
        if let Some(seconds) = clip
            && !self.clips.in_worker
        {
            on_clip(self, seconds);
        }
        #[cfg(not(feature = "clips"))]
        let _ = clip;
        self.sim.fx.tick(true);
        #[cfg(feature = "save")]
        self.drain_save_request(game);
        #[cfg(feature = "bugs")]
        self.drain_bug_request(game);
    }

    pub(crate) fn advance(
        &mut self,
        game: &mut dyn GameDyn,
        dt: f64,
        #[cfg(feature = "clips")] on_clip: &mut dyn FnMut(&mut Self, f32),
        #[cfg(feature = "clips")] make_worker: &mut dyn FnMut() -> crate::clips::WorkerFactory,
    ) {
        self.input.feed_queued_keys();
        self.window.age_request(dt);
        self.window_frame();
        self.audio.update();
        self.tuning.check_unclaimed();
        self.hot_reload.poll(ReloadTargets {
            assets: self.assets,
            gfx: self.renderer,
            world: &mut self.sim.world,
            tuning: self.tuning,
            weather_on: self.sim.weather.is_on(),
            #[cfg(feature = "lua")]
            scripts: self.scripts,
        });
        #[cfg(feature = "aseprite")]
        self.assets.refind_tags(&mut self.sim.actors);
        self.sync_wind();
        #[cfg(feature = "debug-overlay")]
        self.capture_for_panel(game, dt);
        #[cfg(feature = "rewind")]
        if self.timeline_core.time_controls_on() {
            self.timeline_core.handle_keys(
                self.timeline_controls,
                self.sim,
                #[cfg(feature = "sim-actors")]
                Some(self.scripts),
                game.as_any_mut(),
                self.input,
                Some(self.hot_reload),
            );
            apply_restored_wind(self.synced_wind, self.sim, self.renderer);
            if self.timeline_core.is_paused(self.timeline_controls) || self.timeline_controls.replaying {
                self.input.stop_rumble();
            }
        }
        #[cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind"))]
        self.pin_frame();
        #[cfg(feature = "save")]
        if self.checkpoints.needs_poll() {
            self.poll_checkpoints();
        }
        #[cfg(feature = "clips")]
        self.clip_frame(on_clip);
        #[cfg(feature = "bugs")]
        self.bug_frame(game);
        self.input.end_frame();
        #[cfg(feature = "save")]
        let played_before = self.sim.time.played();
        let t0 = web_time::Instant::now();
        let (ran, was_paused) = {
            let mut host = TickHost {
                env: TickEnv {
                    renderer: self.renderer,
                    assets: self.assets,
                    arena: self.arena,
                    tuning: self.tuning,
                    hot_reload: self.hot_reload,
                    #[cfg(feature = "tiled")]
                    level: self.level,
                    #[cfg(any(feature = "tiled", feature = "aseprite"))]
                    edits: self.edits,
                    user_files: self.user_files,
                    window: self.window,
                    prefs: self.prefs,
                    prefs_errors: self.prefs_errors,
                    locale: self.locale,
                    window_defaults: self.window_defaults,
                    #[cfg(feature = "foresight")]
                    foresight: self.foresight,
                    #[cfg(feature = "save")]
                    save_request: self.save_request,
                    #[cfg(feature = "bugs")]
                    bug_request: self.bug_request,
                    #[cfg(feature = "save")]
                    last_save_result: self.last_save_result,
                },
                synced_wind: self.synced_wind,
                input: self.input,
                audio: self.audio,
                #[cfg(feature = "sim-actors")]
                scripts: self.scripts,
            };
            #[cfg(feature = "clips")]
            let (clips, checkpoints, config, user_files) = (&mut *self.clips, &*self.checkpoints, &*self.config, self.user_files);
            #[cfg(feature = "rewind")]
            let controls = &mut *self.timeline_controls;
            #[cfg(not(feature = "rewind"))]
            let controls = ();
            self.timeline_core.drive_advance(controls, dt, self.sim, &mut |timeline_core, controls, sim| {
                let clip = run_game_tick_parts(timeline_core, controls, sim, game, &mut host);
                #[cfg(feature = "clips")]
                if let Some(seconds) = clip
                    && !clips.in_worker
                {
                    let _ = crate::clips::save_clip_parts(clips, timeline_core, checkpoints, sim, config, user_files, make_worker(), seconds);
                }
                #[cfg(not(feature = "clips"))]
                let _ = clip;
            })
        };
        #[cfg(feature = "save")]
        if ran > 0 && self.checkpoints.is_enabled() {
            self.checkpoints.discard_from(played_before.saturating_add(1));
        }
        #[cfg(feature = "save")]
        self.drain_load_request(game);
        if was_paused || self.timeline_core.is_paused(self.timeline_controls_ref()) || self.sim.time.world_paused() {
            self.input.stop_rumble();
        }
        if !was_paused {
            self.sync_stream_stats();
            self.stats.frame_ms += ((dt * 1000.0) as f32 - self.stats.frame_ms) * 0.1;
            self.stats.frames.push((dt * 1000.0) as f32);
            if ran > 0 {
                let total = t0.elapsed().as_secs_f32() * 1000.0;
                self.stats.updates.push(total);
                self.stats.update_ms += (total / ran as f32 - self.stats.update_ms) * 0.1;
            }
        }
    }

    #[cfg(feature = "debug-overlay")]
    pub(crate) fn clear_error_panel(&mut self) {
        #[cfg(feature = "lua")]
        let scripts = self.scripts.error_sink();
        #[cfg(feature = "lua")]
        let scripts: &crate::error_sink::ErrorSink = &scripts;
        #[cfg(not(feature = "lua"))]
        let scripts = crate::error_sink::ErrorSink::none();
        let sinks = [self.assets.error_sink(), scripts, self.tuning.error_sink(), self.renderer.shader_error_sink()];
        self.error_panel.clear(sinks);
    }

    pub(crate) fn render(&mut self, game: &mut dyn GameDyn, out: &wgpu::TextureView, out_size: (u32, u32)) {
        let t0 = web_time::Instant::now();
        let alpha = self.timeline_core.render_alpha(&self.sim.time);
        self.renderer.set_time(self.sim.time.tick, alpha, self.sim.time.tick_rate as f32);
        self.renderer.set_world_tick(self.sim.time.world_ticks());
        #[cfg(feature = "sim-world")]
        self.renderer.set_tile_clock(self.sim.time.tile_clock_ms());
        let particles = self.renderer.particles.capacity();
        let show_stats = self.renderer.settings.show_stats;
        let buffer_view = self.renderer.settings.buffer_view;
        let virt = self.renderer.virtual_size();
        let gpu = &self.renderer.gpu_times;
        let (gpu_ok, gpu_total) = (gpu.supported(), gpu.total_ms());
        let mut gpu_rows = [crate::gfx::timing::PassTime::default(); crate::gfx::timing::MAX_PASSES];
        let gpu_n = gpu.passes().len();
        gpu_rows[..gpu_n].copy_from_slice(gpu.passes());
        let columns = (self.renderer.virtual_size().x as usize).saturating_sub(4) / 4;
        #[cfg(feature = "debug-overlay")]
        let stats_panels = (show_stats && !self.panel.open).then(|| {
            let mut lines = crate::debug_panels::Lines::new();
            #[cfg(feature = "lua")]
            let scripts = self.scripts.error_sink();
            #[cfg(feature = "lua")]
            let scripts: &crate::error_sink::ErrorSink = &scripts;
            #[cfg(not(feature = "lua"))]
            let scripts = crate::error_sink::ErrorSink::none();
            let sinks = [self.assets.error_sink(), scripts, self.tuning.error_sink(), self.renderer.shader_error_sink()];
            self.error_panel.gather(sinks, &mut lines);
            let series = crate::debug_panels::GraphSeries::collect(&self.stats.frames, self.renderer.gpu_times.history());
            (series, lines)
        });
        #[cfg(feature = "debug-overlay")]
        let stats_font = stats_panels.is_some().then(|| self.renderer.small_font());
        #[cfg(feature = "debug-overlay")]
        let output_rect = self.renderer.last_output_rect();
        #[cfg(feature = "debug-overlay")]
        if stats_panels.is_none() {
            self.error_panel.button = None;
        }
        #[cfg(feature = "rewind")]
        let mut status = crate::gfx::frame::StackStr::<96>::new();
        #[cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind"))]
        self.timeline_core.forget_ended_pin(self.timeline_controls, self.sim.world.epoch());
        #[cfg(feature = "rewind")]
        self.timeline_core.status_line(self.timeline_controls, &self.sim.time, &mut status, columns);
        #[cfg(feature = "clips")]
        let mut clip_line = crate::gfx::frame::StackStr::<160>::new();
        #[cfg(feature = "clips")]
        self.clip_line(&mut clip_line);
        #[cfg(feature = "clips")]
        let clip_font = (!clip_line.as_str().is_empty()).then(|| self.renderer.small_font());
        #[cfg(feature = "bugs")]
        let mut bug_line = crate::gfx::frame::StackStr::<160>::new();
        #[cfg(feature = "bugs")]
        self.bug_line(&mut bug_line);
        #[cfg(feature = "bugs")]
        let bug_font = (!bug_line.as_str().is_empty()).then(|| self.renderer.small_font());
        #[cfg(feature = "debug-overlay")]
        let panel = if self.panel.open { Some((self.renderer.small_font(), self.panel_values())) } else { None };
        #[cfg(feature = "debug-overlay")]
        let message_font = (!self.panel.open && !show_stats && !self.tuning.errors().is_empty()).then(|| self.renderer.small_font());
        #[cfg(feature = "debug-overlay")]
        let mut shader_lines = [crate::gfx::frame::StackStr::<120>::new(); 4];
        #[cfg(feature = "debug-overlay")]
        let shader_errors = {
            let errors = self.renderer.shader_errors();
            for (line, e) in shader_lines.iter_mut().zip(errors.iter().rev()) {
                for c in e.lines().next().unwrap_or("").chars() {
                    if !line.push(c) {
                        break;
                    }
                }
            }
            let n = errors.len().min(shader_lines.len());
            (n > 0 && (self.panel.open || !show_stats)).then(|| (self.renderer.small_font(), n))
        };
        self.renderer.set_window_size(out_size);
        #[cfg(feature = "sim-weather")]
        let vol = self.renderer.settings.volumetrics;
        #[cfg(feature = "sim-actors")]
        let script_materials = self.renderer.script_material_ids(&self.sim.actors.script_materials, self.sim.actors.material_slots_in_use());
        let mut frame = self.renderer.begin_frame().with_input(self.input).with_tuning(self.tuning).with_locale(self.locale);
        frame.rewinding = self.sim.time.is_rewinding();
        #[cfg(feature = "sim-weather")]
        if let Some(day) = self.sim.weather.day_look() {
            for (l, v) in [(day.sun, vol.sun_volumetric), (day.moon, vol.moon_volumetric)] {
                if l.strength > 0.0 {
                    frame.light(Light::directional(l.dir).color(l.color).intensity(l.strength).shadow(Shadow::Soft(8.0)).volumetric(v));
                }
            }
        }
        game.draw(&mut frame);
        #[cfg(feature = "sim-actors")]
        frame.draw_actors(&self.sim.actors, self.assets.sheets(), &script_materials);
        frame.draw_lights(&self.sim.lights);
        frame.draw_fx(&mut self.sim.fx, self.timeline_core.real_alpha());
        frame.reset_ui_clips();
        if show_stats {
            use std::fmt::Write;
            let mut line = crate::gfx::frame::StackStr::<64>::new();
            let fps = if self.stats.frame_ms > 0.0 { 1000.0 / self.stats.frame_ms } else { 0.0 };
            let _ = write!(line, "{:.0} FPS  UPD {:.2}  DRAW {:.2}", fps, self.stats.update_ms, self.stats.draw_ms);
            frame.ui_text(Vec2::new(2.0, 2.0), line.as_str(), crate::color::Color::WHITE);
            let mut line = crate::gfx::frame::StackStr::<64>::new();
            let (f, u, d) = (self.stats.frames.spread(), self.stats.updates.spread(), self.stats.draws.spread());
            let _ = write!(line, "P99 {:.1}  UPD {:.2}  DRAW {:.2}  MAX {:.1}", f.p99, u.p99, d.p99, f.max);
            frame.ui_text(Vec2::new(2.0, 9.0), line.as_str(), crate::color::Color::WHITE);
            let mut line = crate::gfx::frame::StackStr::<64>::new();
            let _ = write!(line, "SPR {}  LIGHTS {}  PART CAP {}", frame.sprite_count(), frame.light_count(), particles);
            if self.stats.stream_maps.1 > 0 {
                let _ = write!(line, "  MAPS {}/{}", self.stats.stream_maps.0, self.stats.stream_maps.1);
            }
            frame.ui_text(Vec2::new(2.0, 16.0), line.as_str(), crate::color::Color::WHITE);
            let mut line = crate::gfx::frame::StackStr::<128>::new();
            let mut y = 23.0;
            if gpu_ok {
                let _ = write!(line, "GPU {gpu_total:.2}");
                for p in &gpu_rows[..gpu_n] {
                    let mut item = crate::gfx::frame::StackStr::<32>::new();
                    let _ = write!(item, "  {} {:.2}", p.name, p.ms);
                    if line.as_str().len() + item.as_str().len() > columns {
                        frame.ui_text(Vec2::new(2.0, y), line.as_str(), crate::color::Color::WHITE);
                        y += 7.0;
                        line = crate::gfx::frame::StackStr::new();
                        let _ = write!(line, "{}", item.as_str().trim_start());
                    } else {
                        let _ = write!(line, "{}", item.as_str());
                    }
                }
            } else {
                let _ = write!(line, "GPU TIMING NOT SUPPORTED");
            }
            frame.ui_text(Vec2::new(2.0, y), line.as_str(), crate::color::Color::WHITE);
            #[cfg(feature = "debug-overlay")]
            if let (Some((series, lines)), Some(font)) = (&stats_panels, stats_font) {
                let (origin, size) = output_rect;
                let scale = if size.y > 0.0 && virt.y > 0.0 { size.y / virt.y } else { 1.0 };
                let gap = 2.0 * frame.debug_scale() as f32;
                let at = Vec2::new(origin.x + 2.0 * scale, origin.y + (y + 7.0) * scale + gap);
                let below = crate::debug_panels::draw_frame_graph(&mut frame, font, at, series);
                self.error_panel.draw(&mut frame, font, Vec2::new(at.x, below + gap), lines);
            }
        }
        #[cfg(feature = "rewind")]
        if !status.as_str().is_empty() {
            frame.ui_text(Vec2::new(2.0, virt.y - 14.0), status.as_str(), crate::color::Color::WHITE);
        }
        #[cfg(feature = "foresight")]
        if let Some(error) = self.foresight.error() {
            frame.ui_text(Vec2::new(2.0, 10.0), error, crate::color::Color::WHITE);
        }
        if buffer_view != crate::gfx::BufferView::Off {
            use std::fmt::Write;
            let mut label = crate::gfx::frame::StackStr::<24>::new();
            let _ = write!(label, "VIEW {}", buffer_view.name());
            let x = virt.x - 2.0 - label.as_str().len() as f32 * 4.0;
            frame.ui_text(Vec2::new(x, 2.0), label.as_str(), crate::color::Color::WHITE);
        }
        #[cfg(feature = "clips")]
        if let Some(font) = clip_font {
            let scale = frame.debug_scale() as f32;
            let y = frame.window_size().y as f32 - 12.0 * scale;
            frame.debug_text(font, Vec2::new(4.0 * scale, y), clip_line.as_str(), crate::color::Color::WHITE);
        }
        #[cfg(feature = "bugs")]
        if let Some(font) = bug_font {
            let scale = frame.debug_scale() as f32;
            #[cfg(feature = "clips")]
            let row = if clip_font.is_some() { 24.0 } else { 12.0 };
            #[cfg(not(feature = "clips"))]
            let row = 12.0;
            let y = frame.window_size().y as f32 - row * scale;
            frame.debug_text(font, Vec2::new(4.0 * scale, y), bug_line.as_str(), crate::color::Color::WHITE);
        }
        #[cfg(feature = "debug-overlay")]
        if let Some(font) = message_font {
            crate::tuning::draw_messages(&mut frame, font, self.panel.keys);
        }
        #[cfg(feature = "debug-overlay")]
        if let Some((font, n)) = shader_errors {
            crate::tuning::draw_shader_errors(&mut frame, font, &shader_lines[..n], message_font.is_some());
        }
        #[cfg(feature = "debug-overlay")]
        if let Some((font, mut values)) = panel {
            let outcome = self.panel.edit(&mut frame, font, &mut values, &self.sim.actors, &self.sim.world, self.assets);
            self.apply_panel(game, values, outcome);
        }
        self.sync_wind();
        #[cfg(feature = "foresight")]
        match self.foresight.frame(self.sim, self.tuning) {
            Some(film) => self.renderer.render_film(out, out_size, &self.sim.world, self.sim.time.bubbles(), film),
            None => self.renderer.render_with_bubbles(out, out_size, &self.sim.world, self.sim.time.bubbles()),
        }
        #[cfg(not(feature = "foresight"))]
        self.renderer.render_with_bubbles(out, out_size, &self.sim.world, self.sim.time.bubbles());
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.stats.draw_ms += (ms - self.stats.draw_ms) * 0.1;
        self.stats.draws.push(ms);
        #[cfg(feature = "save")]
        self.step_checkpoints_after_render(game);
        #[cfg(feature = "save")]
        self.drain_save_request(game);
        #[cfg(feature = "bugs")]
        self.drain_bug_request(game);
    }

    #[cfg(feature = "save")]
    fn poll_checkpoints(&mut self) {
        if let Some((token, gpu_save)) = self.renderer.poll_gpu_save() {
            if self.checkpoints.complete_pending(token, gpu_save) {
                self.prune_input_log_for_checkpoints();
            }
        } else if !self.renderer.has_pending_gpu_save() {
            self.checkpoints.on_gpu_idle();
        }
    }

    #[cfg(feature = "save")]
    fn prune_input_log_for_checkpoints(&mut self) {
        if self.timeline_core.is_paused(self.timeline_controls_ref()) {
            return;
        }
        let played = self.sim.time.played();
        if let Some(floor) = self.checkpoints.prune_floor(played) {
            self.timeline_core.prune_for_checkpoints(played, floor);
        }
    }

    #[cfg(feature = "save")]
    fn checkpoint_may_start(&self) -> bool {
        #[cfg(feature = "foresight")]
        if self.foresight.filming() {
            return false;
        }
        !self.sim.time.is_rewinding() && !self.timeline_core.is_paused(self.timeline_controls_ref())
    }

    #[cfg(feature = "save")]
    fn step_checkpoints_after_render(&mut self, game: &dyn GameDyn) {
        if !self.checkpoints.is_active() {
            return;
        }
        if self.checkpoints.needs_poll() {
            self.poll_checkpoints();
        }
        if !self.checkpoints.is_enabled() {
            return;
        }
        let played = self.sim.time.played();
        if self.checkpoint_may_start()
            && self.checkpoints.should_capture(played)
            && !self.renderer.has_pending_gpu_save()
        {
            match self.save_world_cpu(game) {
                Ok(cpu) => {
                    if let Some(token) = self.renderer.begin_gpu_save() {
                        self.checkpoints.begin_pending(token, cpu);
                    }
                }
                Err(e) => {
                    eprintln!("voidlith: rolling checkpoint CPU capture skipped: {e}");
                }
            }
        }
        self.prune_input_log_for_checkpoints();
    }

    #[cfg(feature = "save")]
    pub(crate) fn save_world_cpu(&self, game: &dyn GameDyn) -> Result<crate::save::WorldSave, String> {
        crate::save::cpu::capture_cpu(&self.as_ref(), game)
    }

    #[cfg(feature = "save")]
    pub(crate) fn save_world(&mut self, game: &dyn GameDyn) -> Result<crate::save::WorldSave, String> {
        let mut save = self.save_world_cpu(game)?;
        save.gpu = Some(self.renderer.save_gpu_state());
        Ok(save)
    }

    #[cfg(feature = "save")]
    pub(crate) fn load_world(&mut self, game: &mut dyn GameDyn, save: &crate::save::WorldSave) -> Result<(), String> {
        #[cfg(feature = "tiled")]
        let level = save
            .cpu
            .sim
            .level()
            .map(|l| {
                let resume = l.stream.as_ref().map(|s| voidlith_sim::level::Resume {
                    focus: Vec2::from(s.focus),
                    current: s.current,
                    slots: save.cpu.sim.world.tilemaps.iter().map(|t| t.index).collect(),
                });
                crate::level::plan_with(std::path::Path::new(&l.path), &l.entry, resume.as_ref(), self.sim.world.stream_margin())
            })
            .transpose()?;
        crate::save::cpu::validate_cpu(&self.as_ref(), save)?;
        if let Some(gpu) = &save.gpu {
            let expected_fluid_half = save.cpu.settings.fluid.as_ref().map(|f| f.half);
            self.renderer.validate_gpu_state(gpu, expected_fluid_half)?;
        }
        #[cfg(feature = "lua")]
        let prepared_scripts = self.scripts.prepare_load(save.cpu.scripts.as_ref(), save.cpu.sim.actors.slots.len())?;
        #[cfg(feature = "tiled")]
        let entered = level.is_some();
        #[cfg(feature = "tiled")]
        if let Some(plan) = level {
            self.level.set_pending(plan);
            if let Err(e) = self.enter_pending_level(game) {
                self.level.clear_pending();
                return Err(e);
            }
        }
        let restored = crate::save::cpu::validate_tilemaps(&self.as_ref(), save).and_then(|()| match &save.game_state {
            Some(bytes) => game.load_state(&save.game_version, bytes),
            None => Ok(()),
        });
        if let Err(e) = restored {
            #[cfg(feature = "tiled")]
            if entered {
                self.level.clear_pending();
            }
            return Err(e);
        }
        crate::save::cpu::apply_cpu(
            self,
            save,
            #[cfg(feature = "lua")]
            prepared_scripts.as_deref(),
        );
        if let Some(gpu) = &save.gpu {
            self.renderer.apply_gpu_state_validated(gpu);
        } else {
            self.renderer.clear_gpu_sim_state();
        }
        #[cfg(feature = "tiled")]
        self.level.clear_pending();
        self.checkpoints.reset_after_load(save);
        self.input.stop_rumble();
        self.audio.time_jumped(&self.sim.time);
        Ok(())
    }

    #[cfg(feature = "save")]
    pub(crate) fn save_game(&mut self, game: &dyn GameDyn, path: &std::path::Path) -> Result<(), String> {
        let path_buf = path.to_path_buf();
        let result = self.save_world(game).and_then(|save| save.write_file(&path_buf));
        *self.last_save_result = Some(match &result {
            Ok(()) => Ok(path_buf),
            Err(e) => Err(e.clone()),
        });
        result
    }

    #[cfg(feature = "save")]
    pub(crate) fn load_game(&mut self, game: &mut dyn GameDyn, path: &std::path::Path) -> Result<(), String> {
        let path_buf = path.to_path_buf();
        let result = crate::save::WorldSave::read_file(&path_buf).and_then(|save| self.load_world(game, &save));
        *self.last_save_result = Some(match &result {
            Ok(()) => Ok(path_buf),
            Err(e) => Err(e.clone()),
        });
        result
    }

    #[cfg(feature = "save")]
    fn drain_load_request(&mut self, game: &mut dyn GameDyn) {
        if matches!(self.save_request, Some(SaveRequest::Load(_)))
            && let Some(SaveRequest::Load(path)) = self.save_request.take()
            && !self.in_clip_worker()
        {
            let _ = self.load_game(game, &path);
        }
    }

    #[cfg(feature = "save")]
    fn drain_save_request(&mut self, game: &mut dyn GameDyn) {
        if let Some(req) = self.save_request.take()
            && !self.in_clip_worker()
        {
            match req {
                SaveRequest::Save(path) => {
                    let _ = self.save_game(game, &path);
                }
                SaveRequest::Load(path) => {
                    let _ = self.load_game(game, &path);
                }
            }
        }
    }

    fn finish_boot(&mut self, game: &mut dyn GameDyn, cfg: &Config) {
        #[cfg(feature = "tiled")]
        let _ = self.enter_pending_level(game);
        self.sync_wind();
        #[cfg(feature = "clips")]
        if cfg.clip_seconds > 0 {
            self.keep_clips(cfg.clip_seconds);
        }
        #[cfg(feature = "bugs")]
        if cfg.bug_seconds > 0 {
            self.keep_bugs(cfg.bug_seconds);
        }
        if let Some(log) = &cfg.replay_input {
            self.input.stop_rumble();
            self.timeline_core.play_input(log.clone());
        }
        #[cfg(feature = "bugs")]
        if let Some(report) = &cfg.bug_report
            && let Err(e) = self.load_bug_report(game, report)
        {
            self.record_bug_load_error(e);
        }
        #[cfg(not(feature = "tiled"))]
        let _ = game;
    }
}

#[cfg(feature = "tiled")]
impl TickHost<'_> {
    fn ctx<'b>(&'b mut self, sim: &'b mut SimState, clip_request: ClipRequestMut<'b>) -> Ctx<'b> {
        self.env.ctx(
            sim,
            self.input,
            self.audio,
            #[cfg(feature = "sim-actors")]
            self.scripts,
            clip_request,
        )
    }
}

/// Constructor closure that builds a `Game` once the engine and GPU are ready (`voidlith::run`,
/// `Engine::new`, `HeadlessGame::new`). Stored so clip workers can re-instantiate the game with
/// the same captured startup arguments.
pub type Init<G> = std::sync::Arc<dyn Fn(&mut Ctx) -> G + Send + Sync>;

/// Something done to an engine once it exists, before the first tick (`Engine::setup`).
pub type Setup<G> = std::sync::Arc<dyn Fn(&mut Engine<G>) + Send + Sync>;

/// The state of a running game at one moment: the engine's part of it and the game's own
/// (SPEC.md section 15.2). Made by `Engine::snapshot`, put back by `Engine::restore`.
///
/// The engine's part is the tick counter, the time scale and hit-stop, the held world and the time bubbles, the random
/// generator, the weather, the actors, the placed lights, the timed effects, the Moving Solids with a mark in the log of
/// their pixel pools, and a mark in the edit logs of the terrain and
/// the tile maps (`World::keep_edits`), with the terrain's heat, moisture and charge and
/// the pixels a blast threw that are still in the air. With Lua: every actor's `vars` and the behaviour
/// it has. Of the settings, the wind (`Settings::wind`), which moves gas, fire and thrown
/// matter. Not in it: particles, which live on the graphics card; the other settings;
/// loaded assets; input; and the rest of Lua's state, running `run` coroutines included.
#[cfg(feature = "rewind")]
pub struct Snapshot<G> {
    pub(crate) sim: SimSnapshot,
    #[cfg(feature = "sim-actors")]
    pub(crate) scripts: HostSnapshot,
    /// The game's own state at that moment.
    pub game: G,
}

#[cfg(feature = "rewind")]
impl<G: Clone> Clone for Snapshot<G> {
    fn clone(&self) -> Self {
        Snapshot {
            sim: self.sim.clone(),
            #[cfg(feature = "sim-actors")]
            scripts: self.scripts.clone(),
            game: self.game.clone(),
        }
    }

    fn clone_from(&mut self, from: &Self) {
        self.sim.clone_from(&from.sim);
        #[cfg(feature = "sim-actors")]
        self.scripts.clone_from(&from.scripts);
        self.game.clone_from(&from.game);
    }
}

#[cfg(feature = "rewind")]
impl<G> Snapshot<G> {
    /// The tick the snapshot was taken at.
    pub fn tick(&self) -> u64 {
        self.sim.tick()
    }
}

/// Reconciles `sim.wind` and `renderer.settings.wind` against the last synced wind value so
/// games that write either `ctx.gfx.settings.wind` (with weather off) or `sim.wind` keep both
/// in lockstep.
pub(crate) fn sync_wind_pair(synced: &mut Vec2, sim: &mut SimState, renderer: &mut Renderer) {
    if renderer.settings.wind != *synced {
        sim.wind = renderer.settings.wind;
        *synced = sim.wind;
    } else if sim.wind != *synced {
        renderer.settings.wind = sim.wind;
        *synced = sim.wind;
    }
}

/// Pushes a restored `sim.wind` back onto `renderer.settings.wind` and updates the sync watermark.
fn apply_restored_wind(synced: &mut Vec2, sim: &SimState, renderer: &mut Renderer) {
    renderer.settings.wind = sim.wind;
    *synced = sim.wind;
}

impl<G: Game> Engine<G> {
    pub(crate) fn host_ref(&self) -> EngineHostRef<'_> {
        EngineHostRef {
            renderer: &self.renderer,
            input: &self.input,
            sim: &self.sim,
            #[cfg(feature = "sim-actors")]
            scripts: &self.scripts,
            assets: &self.assets,
            audio: &self.audio,
            tuning: &self.tuning,
            prefs_errors: &self.prefs_errors,
            timeline_core: &self.timeline.core,
            #[cfg(feature = "rewind")]
            timeline_controls: &self.timeline.controls,
            config: &self.config,
            synced_wind: self.synced_wind,
            #[cfg(feature = "foresight")]
            foresight: &self.foresight,
        }
    }

    pub(crate) fn host_mut(&mut self) -> EngineHost<'_> {
        self.split_host().1
    }

    pub(crate) fn split_host(&mut self) -> (&mut dyn GameDyn, EngineHost<'_>) {
        let host = EngineHost {
            renderer: &mut self.renderer,
            input: &mut self.input,
            sim: &mut self.sim,
            #[cfg(feature = "sim-actors")]
            scripts: &mut self.scripts,
            assets: &mut self.assets,
            arena: &mut self.arena,
            audio: &mut self.audio,
            tuning: &mut self.tuning,
            hot_reload: &mut self.hot_reload,
            #[cfg(feature = "tiled")]
            level: &mut self.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: &mut self.edits,
            user_files: &self.user_files,
            window: &mut self.window,
            prefs: &mut self.prefs,
            prefs_errors: &mut self.prefs_errors,
            locale: &mut self.locale,
            window_defaults: self.window_defaults,
            stats: &mut self.stats,
            timeline_core: &mut self.timeline.core,
            #[cfg(feature = "rewind")]
            timeline_controls: &mut self.timeline.controls,
            #[cfg(feature = "debug-overlay")]
            panel: &mut self.panel,
            #[cfg(feature = "debug-overlay")]
            error_panel: &mut self.error_panel,
            #[cfg(feature = "clips")]
            clips: &mut self.clips,
            #[cfg(feature = "bugs")]
            bugs: &mut self.bugs,
            #[cfg(feature = "save")]
            checkpoints: &mut self.checkpoints,
            config: &mut self.config,
            #[cfg(feature = "save")]
            save_request: &mut self.save_request,
            #[cfg(feature = "bugs")]
            bug_request: &mut self.bug_request,
            #[cfg(feature = "save")]
            last_save_result: &mut self.last_save_result,
            synced_wind: &mut self.synced_wind,
            #[cfg(feature = "foresight")]
            foresight: &mut self.foresight,
        };
        (&mut self.game, host)
    }

    /// Current effective wind vector, reconciling between-tick edits to either
    /// `renderer.settings.wind` or `sim.wind` against `synced_wind` without mutating `self`.
    #[cfg(feature = "rewind")]
    pub(crate) fn effective_wind(&self) -> Vec2 {
        self.host_ref().effective_wind()
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn sync_wind(&mut self) {
        sync_wind_pair(&mut self.synced_wind, &mut self.sim, &mut self.renderer);
    }

    pub fn new(renderer: Renderer, cfg: &Config, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Engine<G> {
        Engine::with_audio(renderer, cfg, Audio::silent(), init)
    }

    /// `new` with an `Audio` made beforehand, so that it is connected while `init` runs and what
    /// `init` plays, music above all, is heard. The window loop passes one with the sound device
    /// open; a test passes one from `Audio::offline`.
    pub fn with_audio(renderer: Renderer, cfg: &Config, audio: Audio, init: impl Fn(&mut Ctx) -> G + Send + Sync + 'static) -> Engine<G> {
        Engine::with_audio_arc(renderer, cfg, audio, UserFiles::new(cfg), std::sync::Arc::new(init))
    }

    /// Registers a loaded button-icon sprite sheet with both `self.renderer` and `self.input`.
    /// See `Ctx::set_button_icons`.
    pub fn set_button_icons(&mut self, sheet: crate::assets::SheetId) -> Result<crate::input::ButtonIconSet, String> {
        self.ctx().set_button_icons(sheet)
    }

    /// Clears registered button icons from both `self.renderer` and `self.input`.
    pub fn clear_button_icons(&mut self) {
        self.renderer.clear_button_icons();
        self.input.clear_button_icons();
    }

    pub(crate) fn with_audio_arc(mut renderer: Renderer, cfg: &Config, mut audio: Audio, user_files: UserFiles, init: Init<G>) -> Engine<G> {
        let mut game_slot = None;
        let parts = EngineInitParts::build(&mut renderer, cfg, &mut audio, &user_files, &mut |ctx| {
            game_slot = Some(init(ctx));
        });
        let timeline = Timeline::from_parts(
            parts.timeline_core,
            #[cfg(feature = "rewind")]
            parts.timeline_controls,
        );
        let mut engine = Engine {
            renderer,
            game: game_slot.expect("EngineInitParts::build always calls on_init"),
            input: parts.input,
            sim: parts.sim,
            #[cfg(feature = "sim-actors")]
            scripts: parts.scripts,
            assets: parts.assets,
            arena: parts.arena,
            audio,
            tuning: parts.tuning,
            hot_reload: parts.hot_reload,
            #[cfg(feature = "tiled")]
            level: parts.level,
            #[cfg(any(feature = "tiled", feature = "aseprite"))]
            edits: parts.edits,
            user_files,
            window: parts.window,
            prefs: parts.prefs,
            prefs_errors: parts.prefs_errors,
            locale: parts.locale,
            window_defaults: parts.window_defaults,
            stats: Stats::default(),
            timeline,
            #[cfg(feature = "debug-overlay")]
            panel: Box::new(crate::tuning::Panel::new()),
            #[cfg(feature = "debug-overlay")]
            error_panel: Default::default(),
            #[cfg(feature = "clips")]
            clips: parts.clips,
            #[cfg(feature = "bugs")]
            bugs: parts.bugs,
            #[cfg(feature = "save")]
            checkpoints: Box::new(crate::save::checkpoint::CheckpointRing::new()),
            config: parts.config,
            init,
            setup: None,
            #[cfg(feature = "save")]
            save_request: parts.save_request,
            #[cfg(feature = "bugs")]
            bug_request: parts.bug_request,
            #[cfg(feature = "save")]
            last_save_result: parts.last_save_result,
            synced_wind: parts.synced_wind,
            #[cfg(feature = "foresight")]
            foresight: parts.foresight,
        };
        #[cfg(feature = "rewind")]
        {
            if cfg.time_controls_ticks > 0 {
                engine.enable_time_controls(cfg.time_controls_ticks);
            }
            if cfg.rewind_ticks > 0 {
                engine.keep_rewind(cfg.rewind_ticks);
            }
        }
        let (game, mut host) = engine.split_host();
        host.finish_boot(game, cfg);
        engine
    }

    /// Enters the level at `path` at its entry point `entry` now, as `Ctx::enter_level` does
    /// at the end of a tick, `Game::level_entered` included: for a tool or a test between
    /// ticks. Returns the reason for a level that could not be entered.
    #[cfg(feature = "tiled")]
    pub fn enter_level(&mut self, path: impl AsRef<std::path::Path>, entry: &str) -> Result<(), String> {
        self.ctx().enter_level(path, entry)?;
        let (game, mut host) = self.split_host();
        host.enter_pending_level(game)
    }

    /// Does `setup` to the engine now and keeps it: an engine made again from the boot closure
    /// to draw a clip (`keep_clips`) is set up the same way. Prefer `Config` toggles
    /// (`Config::rewind_ticks`, `Config::clips`, `Config::time_controls`, `Config::bugs`) over
    /// post-construction setup where possible.
    pub fn setup(&mut self, setup: impl Fn(&mut Engine<G>) + Send + Sync + 'static) {
        let setup: Setup<G> = std::sync::Arc::new(setup);
        setup(self);
        self.setup = Some(setup);
    }

    /// `ctx.load_tuning(path)` for a tool or test that drives the engine directly.
    pub fn load_tuning(&mut self, path: impl AsRef<std::path::Path>) {
        self.ctx().load_tuning(path);
    }

    /// The player's files (`Ctx::user_files`).
    pub fn user_files(&self) -> &UserFiles {
        &self.user_files
    }

    /// Read-only view of **Player Prefs** (`Ctx::prefs`, ADR-0015).
    pub fn prefs(&self) -> &PlayerPrefs {
        &self.prefs
    }

    /// Mutable scoped handle to **Player Prefs** (`Ctx::prefs_mut`). Mutations apply
    /// immediately to audio, window, renderer comfort overrides, active localization, and live
    /// `Input` bindings, and persist automatically to `prefs.json` when the handle drops.
    pub fn prefs_mut(&mut self) -> PrefsMut<'_> {
        PrefsMut::new(&mut self.prefs, &mut self.audio, &mut self.window, &mut self.renderer, &mut self.locale, &mut self.input, &self.user_files, &mut self.prefs_errors, self.window_defaults)
    }

    /// Rebinds `action`'s button `slot` to `button` and persists the updated binding in
    /// **Player Prefs** (`Ctx::rebind`).
    pub fn rebind(&mut self, action: &str, slot: usize, button: impl Into<crate::input::Button>) -> Result<(), crate::input::RebindConflict> {
        self.prefs_mut().rebind(action, slot, button).map(|_| ())
    }

    /// Rebinds `action`'s button `slot` to `button`, swapping on conflict and persisting every
    /// modified action in **Player Prefs** (`Ctx::swap_rebind`).
    pub fn swap_rebind(&mut self, action: &str, slot: usize, button: impl Into<crate::input::Button>) -> Option<crate::input::RebindConflict> {
        self.prefs_mut().swap_rebind(action, slot, button)
    }

    /// Overlays persisted **Player Prefs** control bindings onto registered actions (`Ctx::apply_saved_bindings`).
    pub fn apply_saved_bindings(&mut self) {
        self.input.apply_bindings(self.prefs.bindings());
    }

    /// Read-only view of the active localization tables and language selection (`Ctx::locale`).
    pub fn locale(&self) -> &Localization {
        &self.locale
    }

    /// Mutable access to loaded localization tables (`Ctx::locale_mut`).
    pub fn locale_mut(&mut self) -> &mut Localization {
        &mut self.locale
    }

    /// Loads every `<code>.json` locale table from `dir` via `voidlith_sim::files` (`Ctx::load_locales`).
    pub fn load_locales(&mut self, dir: impl AsRef<std::path::Path>) -> Result<usize, String> {
        self.locale.load_from_dir(dir)
    }

    /// Sets `default_locale` and loads every `<code>.json` locale table from `dir` (`Ctx::load_locales_with_default`).
    pub fn load_locales_with_default(&mut self, dir: impl AsRef<std::path::Path>, default_locale: impl Into<String>) -> Result<usize, String> {
        self.locale.set_default_locale(default_locale);
        self.locale.load_from_dir(dir)
    }

    /// Switches the active language live and persists it through **Player Prefs** (`Ctx::set_language`).
    pub fn set_language(&mut self, code: impl Into<String>) {
        self.prefs_mut().set_language(code);
    }

    /// Clears the active language override back to the default locale (`Ctx::clear_language`).
    pub fn clear_language(&mut self) {
        self.prefs_mut().clear_language();
    }

    /// Translates `key` with `{name}` placeholder substitution (`Ctx::tr`).
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.locale.tr(key, args)
    }

    /// Zero-allocation raw template lookup (`Ctx::tr_raw`).
    pub fn tr_raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.locale.get(key)
    }

    /// Resolves a localized control-hint template for the active input device (`Ctx::hint`).
    pub fn hint(&self, template_or_key: &str) -> String {
        self.locale.hint(&self.input, template_or_key)
    }

    /// Like `Engine::hint`, targeting a specific `InputDevice` (`Ctx::hint_on`).
    pub fn hint_on(&self, template_or_key: &str, device: crate::input::InputDevice) -> String {
        self.locale.hint_on(&self.input, template_or_key, device)
    }

    /// Like `Engine::hint`, also substituting `{name}` placeholders (`Ctx::hint_with`).
    pub fn hint_with(&self, template_or_key: &str, args: &[(&str, &str)]) -> String {
        self.locale.hint_with(&self.input, template_or_key, args)
    }

    /// Diagnostic messages recorded while loading or saving **Player Prefs** (non-destructive).
    pub fn prefs_errors(&self) -> &[String] {
        self.prefs_errors.messages()
    }

    /// Drains diagnostic messages recorded while loading or saving **Player Prefs**.
    pub fn take_prefs_errors(&mut self) -> Vec<String> {
        self.prefs_errors.take()
    }

    /// The same context `Game::update` receives, for tools and tests that drive the engine directly.
    pub fn ctx(&mut self) -> Ctx<'_> {
        self.host_mut().into_ctx()
    }

    /// Starts saving the input of every tick from now on, with room for `ticks` ticks. With
    /// clips or the time controls on, it shares their log (and keeps it whole) instead of
    /// replacing it; `stop_recording` still hands back only the ticks from now on.
    pub fn record_input(&mut self, ticks: usize) {
        self.timeline.record_input(ticks);
    }

    /// The log being recorded, if any. With clips or the time controls on, it starts before.
    pub fn input_log(&self) -> Option<&InputLog> {
        self.timeline.input_log()
    }

    /// Stops recording and hands over the log.
    pub fn stop_recording(&mut self) -> Option<InputLog> {
        self.timeline.stop_recording()
    }

    /// Plays a recorded log: every tick the log covers takes its input from it, and the
    /// keyboard and mouse are ignored for that tick. On the log's first tick the random
    /// generator is put in the state it had when the recording began. Ticks outside the
    /// log use live input, so play begins when the game reaches the log's first tick and
    /// control returns after its last. For the game to do again what it did, it must be
    /// in the state the recording started from: a fresh game for a log recorded from the
    /// start, or a restored snapshot.
    pub fn play_input(&mut self, log: InputLog) {
        self.input.stop_rumble();
        self.timeline.play_input(log);
    }

    /// Is the next tick's input going to come from a log?
    pub fn playing_input(&self) -> bool {
        self.timeline.playing_input(self.sim.time.played())
    }

    /// Stops playing and hands the log back.
    pub fn stop_playing(&mut self) -> Option<InputLog> {
        self.timeline.stop_playing()
    }

    /// Are the time controls on?
    #[cfg(feature = "rewind")]
    pub fn time_controls_on(&self) -> bool {
        self.timeline.time_controls_on()
    }

    /// The oldest and newest ticks that can be scrubbed to, in ticks played
    /// (`Time::played`), which are the world's ticks unless the game has rewound itself.
    /// `None` with the controls off or before the first tick.
    #[cfg(feature = "rewind")]
    pub fn history_range(&self) -> Option<(u64, u64)> {
        self.timeline.history_range()
    }

    /// Runs `edit`, which changes something a snapshot holds (the weather, the wind, an
    /// actor), and makes the change the present of the history: the snapshot at the present
    /// tick is taken again, the snapshots after it are dropped, and the recorded input from
    /// the present tick on is cut, since none of that future happens now. Playing a
    /// recording stops. Calling it again changes nothing more, and `resume` goes on from
    /// the edit. With the time controls off it runs `edit` and stops playing input.
    #[cfg(feature = "rewind")]
    pub fn edit_state<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> R {
        let result = edit(self);
        self.sync_wind();
        self.timeline.commit_edit(
            &self.sim,
            #[cfg(feature = "sim-actors")]
            Some(&self.scripts),
            &self.game,
        );
        #[cfg(feature = "save")]
        self.checkpoints.clear(self.sim.time.played());
        result
    }

    /// Stops the game. Nothing moves until `resume`, except by `step_tick` and scrubbing.
    #[cfg(feature = "rewind")]
    pub fn pause(&mut self) {
        self.timeline.pause();
        self.input.stop_rumble();
        self.audio.hold_songs();
    }

    /// Lets the game go on from the moment it is at, with live input. If that moment was
    /// reached by scrubbing back, what had happened after it is replaced by what happens now.
    #[cfg(feature = "rewind")]
    pub fn resume(&mut self) {
        self.timeline.resume();
    }

    /// While paused: run exactly one tick at the next frame.
    #[cfg(feature = "rewind")]
    pub fn step_tick(&mut self) {
        self.timeline.step_tick();
    }

    /// Sets the debug speed: 1 is normal, 0.5 half speed. Kept between 0.01 and 1.
    #[cfg(feature = "rewind")]
    pub fn set_debug_speed(&mut self, speed: f32) {
        self.timeline.set_debug_speed(speed);
    }

    /// Pauses and shows the game as it was at `tick`, in ticks played (`Time::played`), or
    /// at the nearest tick that is kept.
    #[cfg(feature = "rewind")]
    pub fn scrub_to(&mut self, tick: u64) -> Result<u64, String> {
        self.sync_wind();
        let res = self.timeline.scrub_to_with_scripts(
            tick,
            &mut self.sim,
            #[cfg(feature = "sim-actors")]
            Some(&mut self.scripts),
            &mut self.game,
        );
        if res.is_ok() {
            self.input.stop_rumble();
            apply_restored_wind(&mut self.synced_wind, &self.sim, &mut self.renderer);
            self.audio.time_jumped(&self.sim.time);
        }
        res
    }

    /// Scrubs by a number of ticks from the moment shown: negative is back.
    #[cfg(feature = "rewind")]
    pub fn scrub_by(&mut self, ticks: i64) -> Result<u64, String> {
        self.sync_wind();
        let res = self.timeline.scrub_by_with_scripts(
            ticks,
            &mut self.sim,
            #[cfg(feature = "sim-actors")]
            Some(&mut self.scripts),
            &mut self.game,
        );
        if res.is_ok() {
            self.input.stop_rumble();
            apply_restored_wind(&mut self.synced_wind, &self.sim, &mut self.renderer);
            self.audio.time_jumped(&self.sim.time);
        }
        res
    }

    /// Plays the recorded input again from the moment shown to the end of the recording,
    /// then pauses. Script files that changed since are loaded first.
    #[cfg(feature = "rewind")]
    pub fn replay_recorded(&mut self) -> Result<u64, String> {
        let res = self.timeline.replay_recorded_with_hot_reload(
            &mut self.sim,
            #[cfg(feature = "sim-actors")]
            Some(&mut self.scripts),
            Some(&self.hot_reload),
        );
        if res.is_ok() {
            self.input.stop_rumble();
        }
        res
    }

    /// Is recorded input being played again from a scrubbed moment?
    #[cfg(feature = "rewind")]
    pub fn replaying(&self) -> bool {
        self.timeline.replaying()
    }

    /// Is the game's rewind on (`keep_rewind`)?
    #[cfg(feature = "rewind")]
    pub fn rewind_kept(&self) -> bool {
        self.timeline.rewind_kept()
    }

    pub fn quit_requested(&self) -> bool {
        self.sim.time.quit_requested()
    }

    /// Foresight's film, read only (SPEC 6): the film's world and the future tick it has
    /// reached. `None` with no film, while a new aim rests, and once the frozen world the film
    /// looked ahead from is gone (a rewind, a restore, a load, a level entered, a terrain
    /// replaced). For tools and tests: `Ctx`, Lua and `Game` have no such view, so `update`
    /// cannot read the film.
    #[cfg(feature = "foresight")]
    pub fn foresight_film(&self) -> Option<crate::foresight::FilmView<'_>> {
        self.foresight.view(&self.sim, &self.tuning)
    }

    /// Why a tick that asked for a film got none (`Ctx::foresee` with the world not held).
    /// It stays while ticks go on asking so and for 240 ticks after the last that did, and
    /// goes at once when a tick asks in a hold. The frame shows it too.
    #[cfg(feature = "foresight")]
    pub fn foresight_error(&self) -> Option<&str> {
        self.foresight.error()
    }

    /// What Foresight's copies, actions and future ticks cost since the engine was made.
    #[cfg(feature = "foresight")]
    #[doc(hidden)]
    pub fn foresight_stats(&self) -> crate::foresight::FilmStats {
        self.foresight.stats()
    }

    /// How many pixels a frame drawn now would draw as the film's (`Renderer::film_marks`),
    /// while a film is shown. It does the frame's work of finding them, and none of the
    /// graphics card's, so a test can count that work's allocations.
    #[cfg(feature = "foresight")]
    #[doc(hidden)]
    pub fn foresight_marks(&mut self) -> Option<usize> {
        let future = self.foresight.frame(&self.sim, &self.tuning)?.future?;
        Some(self.renderer.film_marks(&self.sim.world, future))
    }

    /// Runs exactly one fixed tick, of game time and of real time, whatever the time scale is.
    /// `advance` is what respects the scale.
    pub fn tick(&mut self) {
        #[cfg(feature = "clips")]
        {
            let init = std::sync::Arc::clone(&self.init);
            let setup = self.setup.clone();
            let (game, mut host) = self.split_host();
            host.tick(game, &mut |host, secs| {
                let _ = host.save_clip_with(secs, crate::clips::worker_factory(&init, &setup));
            });
        }
        #[cfg(not(feature = "clips"))]
        {
            let (game, mut host) = self.split_host();
            host.tick(game);
        }
    }

    /// Advances by `dt` seconds of real time, running however many ticks are due.
    pub fn advance(&mut self, dt: f64) {
        #[cfg(feature = "clips")]
        {
            let init = std::sync::Arc::clone(&self.init);
            let setup = self.setup.clone();
            let init_tick = std::sync::Arc::clone(&self.init);
            let setup_tick = self.setup.clone();
            let (game, mut host) = self.split_host();
            host.advance(
                game,
                dt,
                &mut |host, secs| {
                    let _ = host.save_clip_with(secs, crate::clips::worker_factory(&init, &setup));
                },
                &mut || crate::clips::worker_factory(&init_tick, &setup_tick),
            );
        }
        #[cfg(not(feature = "clips"))]
        {
            let (game, mut host) = self.split_host();
            host.advance(game, dt);
        }
    }

    /// Hides every error the stats overlay's panel shows now, until a new one is reported. The
    /// sinks keep their messages, so `Assets::errors`, `Scripts::errors` and `take_errors` still
    /// hold them. Does nothing without `debug-overlay`.
    pub fn clear_error_panel(&mut self) {
        #[cfg(feature = "debug-overlay")]
        {
            #[cfg(feature = "lua")]
            let scripts = self.scripts.error_sink();
            #[cfg(feature = "lua")]
            let scripts: &crate::error_sink::ErrorSink = &scripts;
            #[cfg(not(feature = "lua"))]
            let scripts = crate::error_sink::ErrorSink::none();
            let sinks = [self.assets.error_sink(), scripts, self.tuning.error_sink(), self.renderer.shader_error_sink()];
            self.error_panel.clear(sinks);
        }
    }

    /// The lines the stats overlay's error panel would draw now, a last one counting the rest.
    /// Empty while `show_stats` is off, the tuning panel is open or every error is cleared. For
    /// tests and tools.
    pub fn error_panel_lines(&self) -> Vec<String> {
        #[cfg(feature = "debug-overlay")]
        if self.renderer.settings.show_stats && !self.panel.open {
            #[cfg(feature = "lua")]
            let scripts = self.scripts.error_sink();
            #[cfg(feature = "lua")]
            let scripts: &crate::error_sink::ErrorSink = &scripts;
            #[cfg(not(feature = "lua"))]
            let scripts = crate::error_sink::ErrorSink::none();
            let sinks = [self.assets.error_sink(), scripts, self.tuning.error_sink(), self.renderer.shader_error_sink()];
            let mut lines = crate::debug_panels::Lines::new();
            self.error_panel.gather(sinks, &mut lines);
            return lines.to_strings();
        }
        Vec::new()
    }

    /// Where the error panel's `clear` button was drawn in the last frame, in window pixels, or
    /// `None` when no panel was. For tests and tools that click it.
    #[cfg(feature = "debug-overlay")]
    pub fn error_panel_button(&self) -> Option<crate::tuning::WidgetRect> {
        self.error_panel.button
    }

    /// Records and renders one frame into `out`.
    pub fn render(&mut self, out: &wgpu::TextureView, out_size: (u32, u32)) {
        let (game, mut host) = self.split_host();
        host.render(game, out, out_size);
    }
}

/// Saving, restoring, debug time controls, and gameplay rewind (`Game: Clone`, so the game's
/// own state goes into every snapshot).
#[cfg(feature = "rewind")]
impl<G: Game> Engine<G> {
    /// Turns the debug time controls on, keeping the last `ticks` ticks to scrub through
    /// (600 is ten seconds).
    pub fn enable_time_controls(&mut self, ticks: usize) {
        self.timeline.enable_time_controls(ticks);
    }

    /// Lets the game rewind itself (`Time::rewind` / `Time::rewinding`), up to `ticks` ticks
    /// back (600 is ten seconds); 0 turns it off.
    pub fn keep_rewind(&mut self, ticks: usize) {
        self.config.rewind_ticks = ticks;
        self.timeline.keep_rewind(ticks, &mut self.sim);
        // Clips start from a checkpoint a ring's reach earlier (`keep_clips`).
        #[cfg(feature = "clips")]
        self.sync_clip_checkpoints();
    }

    /// A copy of the present state. It allocates; to save every tick, use `record` or `save`.
    pub fn snapshot(&self) -> Snapshot<G> {
        let mut sim = self.sim.snapshot();
        sim.set_wind(self.effective_wind());
        #[cfg(feature = "sim-actors")]
        let scripts = {
            let mut snap = HostSnapshot::default();
            self.scripts.save(&self.sim.actors, &mut snap);
            snap
        };
        Snapshot {
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game: self.game.clone(),
        }
    }

    /// Overwrites an old snapshot with the present state, reusing its memory. Apart from the
    /// game's own `clone_from`, it allocates nothing once the snapshot has held as many actors.
    pub fn save(&self, into: &mut Snapshot<G>) {
        self.sim.save(&mut into.sim);
        into.sim.set_wind(self.effective_wind());
        #[cfg(feature = "sim-actors")]
        self.scripts.save(&self.sim.actors, &mut into.scripts);
        into.game.clone_from(&self.game);
    }

    /// Puts a snapshot back: time, the random generator, actors, timed effects, the game's
    /// own state, the Moving Solids, and the terrain and tile maps as they were. On an error nothing is changed.
    ///
    /// It fails when the terrain or a tile map was edited since the snapshot by more than
    /// the edit log holds (`World::keep_edits`; it holds nothing unless asked), when a
    /// terrain or tile map was created, regenerated or reloaded since, or when a pixel-shaped
    /// Moving Solid was added or removed since and the log holds less than that. A snapshot
    /// from before a World Save was loaded cannot be restored either.
    ///
    /// Of Lua, a snapshot holds every actor's `vars` and which behaviour it has. A `run`
    /// coroutine starts again from the top after a restore, and Lua variables outside
    /// `vars` keep the values they have now.
    ///
    /// The ticks played go back too, and the ring of a game that rewinds itself
    /// (`keep_rewind`) is emptied: it held another timeline.
    pub fn restore(&mut self, from: &Snapshot<G>) -> Result<(), String> {
        self.restore_state(from)?;
        self.timeline.forget_rewind(&mut self.sim);
        Ok(())
    }

    /// `restore` without emptying the game's rewind ring.
    pub(crate) fn restore_state(&mut self, from: &Snapshot<G>) -> Result<(), String> {
        #[cfg(feature = "sim-actors")]
        let rows_before = self.sim.actors.high_water();
        self.sim.restore(&from.sim)?;
        self.input.stop_rumble();
        #[cfg(feature = "sim-actors")]
        self.scripts.restore(&self.sim.actors, &from.scripts, rows_before);
        apply_restored_wind(&mut self.synced_wind, &self.sim, &mut self.renderer);
        self.game.clone_from(&from.game);
        self.audio.time_jumped(&self.sim.time);
        Ok(())
    }

    /// Saves the present state into a rewind ring, under the current tick. Call it before
    /// each tick. During hit-stop the tick counter stands still, so each save replaces the
    /// one before and the ring keeps the last frozen moment.
    pub fn record(&self, ring: &mut Rewind<Snapshot<G>>) {
        ring.record_with(self.sim.time.tick, || self.snapshot(), |slot| self.save(slot));
    }

    /// Turns the game back to the newest snapshot in the ring taken at or before `tick`,
    /// and returns the tick it is now at. Later snapshots are dropped. On an error nothing is changed.
    pub fn rewind(&mut self, ring: &mut Rewind<Snapshot<G>>, tick: u64) -> Result<u64, String> {
        let (at, saved) = ring.get(tick).ok_or_else(|| format!("no snapshot at or before tick {tick} is kept"))?;
        self.restore(saved)?;
        ring.forget_after(at);
        Ok(at)
    }
}

impl<G: Game> Engine<G> {
    /// Captures a complete, self-contained CPU-only save of the running world.
    #[cfg(feature = "save")]
    pub fn save_world_cpu(&self) -> Result<crate::save::WorldSave, String> {
        crate::save::cpu::capture_cpu(&self.host_ref(), &self.game)
    }

    /// Captures a complete save of the running world, including deterministic CPU state,
    /// optional `Game::save_state`, and visuals-only GPU state (`Particles`, `PaintLayers`, `Fluid`).
    #[cfg(feature = "save")]
    pub fn save_world(&mut self) -> Result<crate::save::WorldSave, String> {
        let (game, mut host) = self.split_host();
        host.save_world(game)
    }

    /// Atomically restores the running world from a `WorldSave` (rule R10), with one exception:
    /// the level a save names is entered part of the way through.
    #[cfg(feature = "save")]
    pub fn load_world(&mut self, save: &crate::save::WorldSave) -> Result<(), String> {
        let (game, mut host) = self.split_host();
        host.load_world(game, save)
    }

    /// Number of completed rolling `WorldSave` checkpoints currently held (0 when clips/bugs are off).
    #[cfg(feature = "save")]
    pub fn checkpoint_count(&self) -> usize {
        self.checkpoints.completed_count()
    }

    /// Number of frames currently held in the shared recorded `InputLog` (0 when recording is off).
    pub fn input_log_len(&self) -> usize {
        self.timeline.input_log().map_or(0, InputLog::len)
    }

    /// Whether the most recently started clip accelerated from a rolling `WorldSave` checkpoint.
    #[cfg(feature = "clips")]
    pub fn last_clip_used_checkpoint(&self) -> bool {
        self.clips.last_used_checkpoint
    }

    /// The `WorldSave::played` tick of the checkpoint used by the most recently started clip, if any.
    #[cfg(feature = "clips")]
    pub fn last_clip_checkpoint_tick(&self) -> Option<u64> {
        self.clips.last_checkpoint_tick
    }

    /// The light at a world point, as `Ctx::light_at` reads it in `update`.
    pub fn light_at(&self, pos: Vec2) -> crate::color::Color {
        self.host_ref().light_at(pos)
    }

    /// One number for the engine's own state: time, the random generator, the wind, actors,
    /// placed lights, timed effects on game time, Moving Solids, terrain pixels and tile cells, the weather while it is on, and with Lua the actors' vars. Two runs that agree on it at every tick are
    /// playing out the same way. For tests and replay checks; it reads the whole terrain.
    /// The game's own state is not in it: hash that yourself and combine the two.
    pub fn state_hash(&self) -> u64 {
        self.host_ref().state_hash()
    }
}

#[cfg(feature = "save")]
impl<G: Game> Engine<G> {
    /// Captures the world via `Engine::save_world` and atomically writes it to `path` as a
    /// compressed `.vlsave` file. Records the outcome in `Engine::last_save_result`.
    pub fn save_game(&mut self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        let (game, mut host) = self.split_host();
        host.save_game(game, path.as_ref())
    }

    /// Reads a `.vlsave` file from `path` and atomically restores it via `Engine::load_world`.
    /// Records the outcome in `Engine::last_save_result`. On error the engine is as `Engine::load_world` leaves it.
    pub fn load_game(&mut self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        let (game, mut host) = self.split_host();
        host.load_game(game, path.as_ref())
    }

    /// Outcome of the most recent `save_game` or `load_game` operation (direct or deferred via `Ctx`).
    pub fn last_save_result(&self) -> Option<&Result<std::path::PathBuf, String>> {
        self.last_save_result.as_ref()
    }
}
