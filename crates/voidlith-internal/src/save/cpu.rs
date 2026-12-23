//! Thin coordinator for deterministic CPU state capture, atomic pre-validation, and restore
//! in [`WorldSave`]. Simulation and world state delegates directly to [`SimState`] / [`SimSave`]
//! (`to_save_with_wind`, `check_save_core`, `check_tilemaps`, `load_save_validated`); this module
//! adds only host-only fields (`scripts`, `settings`, `input_history`), format-version checks,
//! and wind sync across the `SimState` / `Renderer` boundary (rule R10).

#[cfg(feature = "sim-actors")]
pub use crate::actors::{
    ActorSave, ActorsSave, BroadcastSave, BurnLookSave, BurnSave, ContactSave, EchoSave, HookArgSave, PutOutSave, SensedEventSave, SensedSave, SplashSave,
};
pub use crate::assets::anim::{AnimDirectionSave, AnimSave};
pub use crate::bubbles::{ActorTimeSave, BubbleSave, BubbleShapeSave, BubbleVisualSave};
pub use crate::fx::{
    BurstFxSave, BurstSave, BurstShapeSave, EffectActiveSave, EffectSave, FxSave, ImpulseSave, ScriptPrimKindSave, ScriptPrimSave, ShadowSave, ShatterSave, SpriteRefSave, TransitionRunningSave,
};
pub use crate::gfx::settings_save::{
    CycleSave, DitherAnchorSave, DitherPatternSave, FeedbackBlendSave, FeedbackSave, FluidLookSave, FluidSettingsSave, FogSettingsSave, GiSave, ScreenFiltersSave, SettingsSave,
    VolumetricSettingsSave,
};
pub use crate::input::{InputFrameSave, InputHistorySave, InputTrackSave, PadStateSave};
pub use crate::lights::{LightKindSave, LightSave, LightSlotSave, LightsSave};
#[cfg(feature = "sim-actors")]
pub use crate::noise::{MaterialNoiseSave, NoiseRulesSave, NoiseSave, NoiseStateSave};
#[cfg(feature = "lua")]
pub use crate::script::save::{ScriptActorSave, ScriptPropSave, ScriptSolidSave, ScriptVarSave, ScriptsSave};
#[cfg(not(feature = "lua"))]
pub use crate::script_save::{ScriptActorSave, ScriptPropSave, ScriptSolidSave, ScriptVarSave, ScriptsSave};
pub use crate::time::TimeSave;
pub use crate::transition::{TransitionSave, WipeSave};
pub use crate::tween::{EaseSave, TweenColorSave, TweenF32Save, TweenVec2Save};
#[cfg(feature = "sim-weather")]
pub use crate::weather::{ClimateSave, RainfallSave, ReadingsSave, StateRowSave, StrikesSave, WeatherCoreSave, WeatherSave};
#[cfg(feature = "sim-world")]
pub use crate::world::current::CurrentSave;
#[cfg(feature = "sim-world")]
pub use crate::world::fields::FieldChunkSave;
#[cfg(feature = "sim-world")]
pub use crate::world::materials::{FireSave, LiquidSurfaceSave, MaterialDefSave, PhaseSave, ReactionSave};
#[cfg(feature = "sim-world")]
pub use crate::world::terrain::{BlastSave, CursorSave, FragmentsSave, TerrainMeta, TerrainSave};
#[cfg(feature = "sim-world")]
pub use crate::world::thrown::{FlyingSave, ThrownSave, WaitingBlastSave};
#[cfg(feature = "sim-world")]
pub use crate::world::tilemap::{TileChunkSave, TileLayerSave, TilemapSave};
#[cfg(feature = "sim-world")]
pub use crate::world::waves::{WaveFieldSave, WaveImpulseSave};
pub use voidlith_sim::level::{LevelMapSave, LevelSave, StreamSave};

use crate::assets::{Assets, SheetId};
use crate::engine::{EngineHost, EngineHostRef, GameDyn};
use crate::gfx::Settings;
use crate::gfx::atlas::{Atlas, Sprite};
use crate::input::Input;
use crate::save::{OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION, WorldSave, is_readable_version};
use crate::sim::SimSave;

/// All deterministic CPU engine state captured by `Engine::save_world_cpu`.
///
/// Composes the pure-CPU [`SimSave`] (dereferenced via `Deref`/`DerefMut`, matching `Engine` →
/// `SimState`) alongside host-only state (`scripts`, `settings`, `input_history`).
///
/// Structured metadata fields implement `Serialize`/`Deserialize` so on-disk containers can
/// encode `META` as JSON alongside raw binary bulk sections (`TERR`, `TBAK`, `TMAT`, `TFLD`,
/// `TTHR`, `TILE`) without base64 bloat.
#[derive(Clone, Debug, PartialEq)]
pub struct CpuSave {
    /// Complete pure-CPU simulation and world save (`SimState::to_save`).
    pub sim: SimSave,
    pub scripts: Option<ScriptsSave>,
    pub settings: SettingsSave,
    pub input_history: Option<InputHistorySave>,
}

impl std::ops::Deref for CpuSave {
    type Target = SimSave;
    fn deref(&self) -> &SimSave {
        &self.sim
    }
}

impl std::ops::DerefMut for CpuSave {
    fn deref_mut(&mut self) -> &mut SimSave {
        &mut self.sim
    }
}

impl CpuSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        (std::mem::size_of::<CpuSave>() - std::mem::size_of::<SimSave>())
            + self.sim.approx_bytes()
            + self.scripts.as_ref().map_or(0, ScriptsSave::approx_bytes)
            + self.input_history.as_ref().map_or(0, InputHistorySave::approx_bytes)
    }
}

// ================================================================================================
// Capture CPU WorldSave
// ================================================================================================

pub(crate) fn capture_cpu(host: &EngineHostRef<'_>, game: &dyn GameDyn) -> Result<WorldSave, String> {
    let game_state = game.save_state()?;
    let wind = host.effective_wind();
    let sim = host.sim.to_save_with_wind(wind, |sid| host.assets.name_of(sid), |sprite| sheet_frame(host.assets, sprite))?;
    #[cfg(feature = "lua")]
    let scripts = host.scripts.to_save(&host.sim.actors, &host.sim.world.solids)?;
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    let scripts = {
        let mut saved = None;
        host.scripts.to_save(&host.sim.actors, &mut saved, None);
        saved
    };
    #[cfg(not(feature = "sim-actors"))]
    let scripts = None;
    let mut settings = host.renderer.settings.to_save();
    settings.wind = sim.wind;
    let input_history = host.input.to_save_history();

    Ok(WorldSave {
        format_version: SAVE_FORMAT_VERSION,
        game_version: host.config.save_version.clone(),
        cpu: CpuSave {
            sim,
            scripts,
            settings,
            input_history,
        },
        gpu: None,
        game_state,
    })
}

fn sheet_frame(assets: &Assets, sprite: Sprite) -> Option<(&str, u16)> {
    assets.sheets().iter().enumerate().find_map(|(slot, sheet)| {
        let frame = sheet.frames.iter().position(|f| *f == sprite)?;
        Some((assets.name_of(SheetId(slot as u16))?, frame as u16))
    })
}

fn find_sprite(assets: &Assets, atlas: &Atlas, sprite: &SpriteRefSave) -> Option<Sprite> {
    match sprite {
        SpriteRefSave::Sheet { sheet, frame } => assets.find(sheet).and_then(|id| assets.sheet(id).frames.get(*frame as usize).copied()),
        SpriteRefSave::Id(id) => atlas.extent(Sprite(*id)).map(|_| Sprite(*id)),
    }
}

// ================================================================================================
// Atomic Pre-Validation (Rule R10 — ZERO live state mutation!)
// ================================================================================================

const LEVELS_AND_SOLIDS_SINCE: u32 = 6;

/// Everything but the tile maps, which a save with a level checks after the level is entered
/// (`validate_tilemaps`): they are the level's, and not loaded before.
pub(crate) fn validate_cpu(host: &EngineHostRef<'_>, save: &WorldSave) -> Result<(), String> {
    if !is_readable_version(save.format_version) {
        return Err(format!(
            "unsupported world save format version {} (expected {} to {})",
            save.format_version, OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION
        ));
    }
    let cpu = &save.cpu;
    if cpu.sim.level().is_some() && save.format_version < LEVELS_AND_SOLIDS_SINCE {
        return Err(format!("world save of format version {} names a level, which only version {LEVELS_AND_SOLIDS_SINCE} can", save.format_version));
    }
    #[cfg(feature = "sim-world")]
    if cpu.sim.world.solids.is_some() && save.format_version < LEVELS_AND_SOLIDS_SINCE {
        return Err(format!("world save of format version {} holds Moving Solids, which only version {LEVELS_AND_SOLIDS_SINCE} can", save.format_version));
    }

    host.sim.check_save_core_with_sprites(&cpu.sim, |name| host.assets.find(name), |sprite| find_sprite(host.assets, &host.renderer.atlas, sprite))?;

    #[cfg(feature = "lua")]
    host.scripts.check_save(cpu.scripts.as_ref(), host.sim.actors.capacity())?;
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    if let Some(s) = &cpu.scripts {
        let (lua, mine) = host.scripts.split_save(s);
        host.scripts.check_save(&mine, host.sim.actors.capacity())?;
        if !lua.actors.is_empty() {
            return Err("world save contains Lua scripted actors, but this build was compiled without the 'lua' feature".into());
        }
    }
    #[cfg(not(feature = "sim-actors"))]
    if cpu.scripts.as_ref().is_some_and(|s| !s.actors.is_empty()) {
        return Err("world save contains scripted actors, but this build was compiled without the 'sim-actors' feature".into());
    }
    Settings::check_save(&cpu.settings)?;
    if let Some(h) = &cpu.input_history {
        Input::check_save_history(h)?;
    }
    Ok(())
}

/// The save's tile maps against the loaded ones, at the same indices. Run once the engine is
/// in the save's level, or at once for a save of a game that never entered one.
pub(crate) fn validate_tilemaps(host: &EngineHostRef<'_>, save: &WorldSave) -> Result<(), String> {
    host.sim.check_tilemaps(&save.cpu.sim)
}

// ================================================================================================
// Apply CPU State (called ONLY after `validate_cpu`, `validate_tilemaps`, and `game.load_state` succeed)
// ================================================================================================

pub(crate) fn apply_cpu(
    host: &mut EngineHost<'_>,
    save: &WorldSave,
    #[cfg(feature = "lua")] prepared_scripts: Option<&[u8]>,
) {
    let cpu = &save.cpu;

    #[cfg(feature = "lua")]
    let rows_before = host.sim.actors.high_water();
    host.sim.load_save_validated_with_sprites(&cpu.sim, |name| host.assets.find(name), |sprite| find_sprite(host.assets, &host.renderer.atlas, sprite));
    #[cfg(feature = "lua")]
    {
        host.scripts.commit_load_with(&host.sim.actors, prepared_scripts, rows_before, cpu.scripts.as_ref());
        host.scripts.restore_solids(cpu.scripts.as_ref().map_or(&[], |s| s.solids.as_slice()));
    }
    #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
    host.scripts.load_scripts_save(&host.sim.actors, cpu.scripts.as_ref(), true);

    host.renderer.settings.apply_save(&cpu.settings);
    host.apply_restored_wind();
    host.input.load_save_history(cpu.input_history.as_ref());
    #[cfg(feature = "rewind")]
    host.timeline_core.clear_history(&mut *host.timeline_controls, host.sim);
    #[cfg(not(feature = "rewind"))]
    host.timeline_core.clear_history((), host.sim);
}

#[cfg(test)]
pub(crate) fn dummy_world_save(played: u64) -> WorldSave {
    let mut sim_state = crate::sim::SimState::new(60, 1, 0);
    sim_state.rng = crate::time::Rng::from_state(played + 1);
    let mut sim = sim_state.to_save(|_| None).unwrap();
    sim.time.tick = played;
    sim.time.played = played;
    sim.time.world = played;
    WorldSave {
        format_version: SAVE_FORMAT_VERSION,
        game_version: String::new(),
        cpu: CpuSave {
            sim,
            scripts: None,
            settings: Settings::default().to_save(),
            input_history: None,
        },
        gpu: None,
        game_state: None,
    }
}
