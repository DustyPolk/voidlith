//! Host persistence and live-application adapter for **Player Prefs** (ADR-0015).
//!
//! Connects pure-CPU [`PlayerPrefs`] (`voidlith-sim`) to `UserFiles`, `Audio`, `WindowState`,
//! `Renderer` presentation-only comfort overrides, and the engine diagnostic sink.

use crate::audio::{Audio, Bus};
use crate::error_sink::ErrorSink;
use crate::gfx::Renderer;
use crate::input::{Button, Input, RebindConflict};
use crate::user_dir::UserFiles;
use crate::window::{WindowMode, WindowState};
use voidlith_sim::locale::Localization;

pub use voidlith_sim::prefs::{
    AudioPrefs, ComfortPrefs, PREFS_BAD_FILE, PREFS_FILE, PlayerPrefs, PrefsLoadOutcome, PrefsObject, PrefsValue, WindowPrefs,
};

/// Applies `prefs` to `audio`, `window`, `renderer` presentation-only comfort hooks, and `locale`.
/// Never touches `SimState`, author `Settings`, or **World Save** (ADR-0015).
pub(crate) fn apply_prefs(prefs: &PlayerPrefs, audio: &mut Audio, window: &mut WindowState, renderer: &mut Renderer, locale: &mut Localization) {
    let a = prefs.audio();
    audio.set_master_volume(a.master);
    audio.set_bus_volume(Bus::Music, a.music);
    audio.set_bus_volume(Bus::Effects, a.effects);
    audio.set_bus_volume(Bus::Interface, a.interface);
    window.set_mode(prefs.window_mode());
    window.set_vsync(prefs.vsync());
    renderer.set_comfort(prefs.comfort());
    locale.sync_language(prefs.language());
}

fn report_prefs_error(errors: &mut ErrorSink, msg: String) {
    eprintln!("voidlith: {msg}");
    errors.push(msg);
}

/// Persists `prefs` to `PREFS_FILE` when `user_files` has backing storage.
/// Records one diagnostic message on write failure without panicking (Rule R10).
pub(crate) fn save_if_stored(prefs: &PlayerPrefs, user_files: &UserFiles, errors: &mut ErrorSink) {
    if !user_files.has_storage() {
        return;
    }
    let json = prefs.to_json_pretty();
    if let Err(why) = user_files.write(PREFS_FILE, json.as_bytes()) {
        report_prefs_error(errors, format!("failed to save {PREFS_FILE}: {why}"));
    }
}

/// Loads **Player Prefs** from `user_files` before the game's boot closure runs, applies them to audio, window,
/// and renderer comfort hooks, and handles corruption recovery (preserving unreadable bytes as
/// `prefs.json.bad`, recording one diagnostic message, and falling back to defaults).
///
/// Makes zero filesystem calls when `user_files` has no storage (`Config::user_dir == None` on
/// desktop tests, Rule R9).
pub(crate) fn load_and_apply_prefs(
    user_files: &UserFiles,
    window_defaults: WindowPrefs,
    audio: &mut Audio,
    window: &mut WindowState,
    renderer: &mut Renderer,
    locale: &mut Localization,
    errors: &mut ErrorSink,
) -> PlayerPrefs {
    if !user_files.has_storage() {
        let prefs = PlayerPrefs::with_window_defaults(window_defaults);
        renderer.set_comfort(prefs.comfort());
        locale.sync_language(prefs.language());
        return prefs;
    }

    let raw = match user_files.read(PREFS_FILE) {
        Ok(bytes) => bytes,
        Err(why) => {
            report_prefs_error(errors, format!("failed to read {PREFS_FILE} ({why}); using defaults"));
            let prefs = PlayerPrefs::with_window_defaults(window_defaults);
            renderer.set_comfort(prefs.comfort());
            locale.sync_language(prefs.language());
            return prefs;
        }
    };

    match PlayerPrefs::load_bytes(raw.as_deref(), window_defaults) {
        PrefsLoadOutcome::Default(prefs) => {
            renderer.set_comfort(prefs.comfort());
            locale.sync_language(prefs.language());
            prefs
        }
        PrefsLoadOutcome::Loaded(prefs) => {
            apply_prefs(&prefs, audio, window, renderer, locale);
            prefs
        }
        PrefsLoadOutcome::Recovered { prefs, backup_bytes, diagnostic } => {
            let msg = match user_files.write(PREFS_BAD_FILE, &backup_bytes) {
                Ok(()) => diagnostic,
                Err(backup_err) => format!("{diagnostic} (backup write also failed: {backup_err})"),
            };
            report_prefs_error(errors, msg);
            apply_prefs(&prefs, audio, window, renderer, locale);
            prefs
        }
    }
}

/// Scoped mutable handle to **Player Prefs** (`Ctx::prefs_mut`, `Engine::prefs_mut`).
///
/// Any mutation made through this handle is applied immediately to audio, window, renderer
/// presentation-only comfort hooks, active localization, and live `Input` action bindings, and
/// automatically saved to `prefs.json` (when the game has a player folder) once the handle drops. Call
/// [`PrefsMut::save`] explicitly if you want the write `Result`.
pub struct PrefsMut<'a> {
    prefs: &'a mut PlayerPrefs,
    audio: &'a mut Audio,
    window: &'a mut WindowState,
    renderer: &'a mut Renderer,
    locale: &'a mut Localization,
    input: &'a mut Input,
    user_files: &'a UserFiles,
    errors: &'a mut ErrorSink,
    window_defaults: WindowPrefs,
    dirty: bool,
}

impl<'a> PrefsMut<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        prefs: &'a mut PlayerPrefs,
        audio: &'a mut Audio,
        window: &'a mut WindowState,
        renderer: &'a mut Renderer,
        locale: &'a mut Localization,
        input: &'a mut Input,
        user_files: &'a UserFiles,
        errors: &'a mut ErrorSink,
        window_defaults: WindowPrefs,
    ) -> Self {
        Self { prefs, audio, window, renderer, locale, input, user_files, errors, window_defaults, dirty: false }
    }

    pub fn set_master_volume(&mut self, volume: f32) -> &mut Self {
        self.prefs.set_master_volume(volume);
        self.audio.set_master_volume(self.prefs.audio().master);
        self.dirty = true;
        self
    }

    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) -> &mut Self {
        match bus {
            Bus::Music => self.prefs.set_music_volume(volume),
            Bus::Effects => self.prefs.set_effects_volume(volume),
            Bus::Interface => self.prefs.set_interface_volume(volume),
        }
        let applied = match bus {
            Bus::Music => self.prefs.audio().music,
            Bus::Effects => self.prefs.audio().effects,
            Bus::Interface => self.prefs.audio().interface,
        };
        self.audio.set_bus_volume(bus, applied);
        self.dirty = true;
        self
    }

    pub fn set_window_mode(&mut self, mode: WindowMode) -> &mut Self {
        self.prefs.set_window_mode(mode);
        self.window.set_mode(mode);
        self.dirty = true;
        self
    }

    pub fn set_vsync(&mut self, vsync: bool) -> &mut Self {
        self.prefs.set_vsync(vsync);
        self.window.set_vsync(vsync);
        self.dirty = true;
        self
    }

    pub fn set_language(&mut self, code: impl Into<String>) -> &mut Self {
        self.prefs.set_language(code);
        self.locale.sync_language(self.prefs.language());
        self.dirty = true;
        self
    }

    pub fn clear_language(&mut self) -> &mut Self {
        self.prefs.clear_language();
        self.locale.sync_language(self.prefs.language());
        self.dirty = true;
        self
    }

    pub fn set_reduce_flashes(&mut self, on: bool) -> &mut Self {
        self.prefs.set_reduce_flashes(on);
        self.renderer.set_comfort(self.prefs.comfort());
        self.dirty = true;
        self
    }

    pub fn set_shake_scale(&mut self, scale: f32) -> &mut Self {
        self.prefs.set_shake_scale(scale);
        self.renderer.set_comfort(self.prefs.comfort());
        self.dirty = true;
        self
    }

    pub fn set_binding(&mut self, action: impl Into<String>, buttons: Vec<Button>) -> &mut Self {
        let action = action.into();
        self.input.apply_action_binding(&action, &buttons);
        self.prefs.set_binding(action, buttons);
        self.dirty = true;
        self
    }

    /// Rebinds `action`'s button `slot` to `button` on live `Input` and persists the updated
    /// action bindings in **Player Prefs**. Returns `Err(RebindConflict)` without mutating
    /// live bindings or marking prefs dirty when another action or slot already holds `button`.
    pub fn rebind(&mut self, action: &str, slot: usize, button: impl Into<Button>) -> Result<&mut Self, RebindConflict> {
        self.input.rebind(action, slot, button)?;
        self.prefs.set_binding(action, self.input.bindings(action));
        self.dirty = true;
        Ok(self)
    }

    /// Rebinds `action`'s button `slot` to `button` on live `Input`, cleanly swapping slots if
    /// another action or slot already holds `button`, and persists every modified action in
    /// **Player Prefs**. Returns `Some(conflict)` when a swap occurred.
    pub fn swap_rebind(&mut self, action: &str, slot: usize, button: impl Into<Button>) -> Option<RebindConflict> {
        let swapped = self.input.swap_rebind(action, slot, button);
        self.prefs.set_binding(action, self.input.bindings(action));
        if let Some(ref conflict) = swapped {
            self.prefs.set_binding(conflict.action.clone(), self.input.bindings(&conflict.action));
        }
        self.dirty = true;
        swapped
    }

    pub fn clear_binding(&mut self, action: &str) -> &mut Self {
        self.input.reset_binding(action);
        if self.prefs.clear_binding(action).is_some() {
            self.dirty = true;
        }
        self
    }

    pub fn clear_all_bindings(&mut self) -> &mut Self {
        self.input.reset_bindings();
        if !self.prefs.bindings().is_empty() {
            self.prefs.clear_all_bindings();
            self.dirty = true;
        }
        self
    }

    pub fn set_game(&mut self, key: impl Into<String>, value: impl Into<PrefsValue>) -> &mut Self {
        self.prefs.set_game(key, value);
        self.dirty = true;
        self
    }

    pub fn remove_game(&mut self, key: &str) -> Option<PrefsValue> {
        let removed = self.prefs.remove_game(key);
        if removed.is_some() {
            self.dirty = true;
        }
        removed
    }

    /// Mutable access to the game-owned JSON extension object; marks **Player Prefs** dirty so
    /// changes save when this handle drops.
    pub fn game_mut(&mut self) -> &mut PrefsObject {
        self.dirty = true;
        self.prefs.game_mut()
    }

    /// Resets engine-owned and game-extension preferences back to defaults while preserving
    /// unknown top-level JSON keys, applying them immediately.
    pub fn reset_defaults(&mut self) -> &mut Self {
        self.prefs.reset_defaults(self.window_defaults);
        self.input.reset_bindings();
        apply_prefs(self.prefs, self.audio, self.window, self.renderer, self.locale);
        self.dirty = true;
        self
    }

    /// Explicitly persists **Player Prefs** to `prefs.json` and returns the write result.
    pub fn save(&mut self) -> Result<(), String> {
        let json = self.prefs.to_json_pretty();
        self.user_files.write(PREFS_FILE, json.as_bytes())?;
        self.dirty = false;
        Ok(())
    }
}

impl std::ops::Deref for PrefsMut<'_> {
    type Target = PlayerPrefs;

    fn deref(&self) -> &PlayerPrefs {
        self.prefs
    }
}

impl Drop for PrefsMut<'_> {
    fn drop(&mut self) {
        if self.dirty {
            save_if_stored(self.prefs, self.user_files, self.errors);
        }
    }
}
