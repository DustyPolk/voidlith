//! Persistent World Save data types, JSON helpers, and CPU state capture/restore
//! (SPEC.md section 15.2, ADR-0004).
//!
//! A [`WorldSave`] captures all deterministic CPU simulation state, gameplay/visual
//! renderer settings, destructible terrain, tilemap cells, optional game state produced by
//! `Game::save_state`, and (when GPU capture is enabled) visuals-only GPU state in [`GpuSave`].
//! Unlike transient in-session `Snapshot`s backed by edit-log marks, a `WorldSave` is
//! self-contained and restores a freshly initialized engine atomically (rule R10).

pub mod checkpoint;
pub mod cpu;
/// Visuals-only GPU World Save DTOs and readback helpers, owned by `voidlith-gfx`.
pub mod gpu {
    pub use voidlith_gfx::gpu_save::*;
}
/// Moving Solids World Save DTOs, owned by `voidlith-sim::solids::save`.
#[cfg(feature = "sim-world")]
pub mod solids {
    pub use voidlith_sim::solids::save::*;
}

#[cfg(feature = "sim-actors")]
pub use cpu::{
    ActorSave, ActorsSave, BroadcastSave, BurnLookSave, BurnSave, ContactSave, EchoSave, HookArgSave, MaterialNoiseSave, NoiseRulesSave, NoiseSave, NoiseStateSave, PutOutSave, SensedEventSave,
    SensedSave, SplashSave,
};
#[cfg(feature = "sim-weather")]
pub use cpu::{ClimateSave, RainfallSave, ReadingsSave, StateRowSave, StrikesSave, WeatherCoreSave, WeatherSave};
#[cfg(feature = "sim-world")]
pub use cpu::{
    BlastSave, CurrentSave, CursorSave, FieldChunkSave, FireSave, FlyingSave, FragmentsSave, LiquidSurfaceSave, MaterialDefSave, PhaseSave, ReactionSave, TerrainMeta, TerrainSave, ThrownSave,
    TileChunkSave, TileLayerSave, TilemapSave, WaitingBlastSave, WaveFieldSave, WaveImpulseSave,
};
pub use cpu::{
    ActorTimeSave, AnimDirectionSave, AnimSave, BubbleSave, BubbleShapeSave, BubbleVisualSave, BurstFxSave, BurstSave, BurstShapeSave, CpuSave, CycleSave, DitherAnchorSave, DitherPatternSave,
    EaseSave, EffectActiveSave, EffectSave, FeedbackBlendSave, FeedbackSave, FluidLookSave, FluidSettingsSave, FogSettingsSave, FxSave, GiSave, InputFrameSave, InputHistorySave, InputTrackSave,
    ImpulseSave, LevelSave, LightKindSave, LightSave, LightSlotSave, LightsSave, PadStateSave, ScreenFiltersSave, ScriptActorSave, ScriptPrimKindSave, ScriptPrimSave, ScriptPropSave, ScriptSolidSave, ScriptVarSave,
    ScriptsSave, SettingsSave, ShadowSave, ShatterSave, SpriteRefSave, TimeSave, TransitionRunningSave, TransitionSave, TweenColorSave, TweenF32Save, TweenVec2Save, VolumetricSettingsSave, WipeSave,
};
pub use gpu::{FluidSave, GpuSave, PaintChunkSave, PaintSave, ParticlesSave};
#[cfg(feature = "sim-world")]
pub use solids::{BlockerSave, CrushSave, PathModeSave, PathSave, SolidSave, SolidShapeSave, SolidSlotSave, SolidsSave};

pub use voidlith_sim::save_container::{OLDEST_SAVE_FORMAT_VERSION, SAVE_FORMAT_VERSION, is_readable_version};

/// Serializes any `serde::Serialize` game state DTO to compact JSON bytes for `Game::save_state`.
pub fn to_json<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|e| format!("failed to serialize save state to JSON: {e}"))
}

/// Deserializes a `serde::Deserialize` game state DTO from JSON bytes in `Game::load_state`.
pub fn from_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("failed to deserialize save state from JSON: {e}"))
}

/// Complete, self-contained snapshot of CPU engine state, optional visuals-only GPU state,
/// and optional serialized game state (`Engine::save_world` / `Engine::load_world`).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSave {
    /// Engine save format version (`SAVE_FORMAT_VERSION`).
    pub format_version: u32,
    /// Game-defined save version string copied from `Config::save_version`.
    pub game_version: String,
    /// Deterministic CPU simulation state, gameplay/visual settings, terrain, and tilemaps.
    pub cpu: CpuSave,
    /// Optional visuals-only GPU state (particles, paint chunks, fluid textures).
    pub gpu: Option<GpuSave>,
    /// Optional opaque game state bytes returned by `Game::save_state`.
    pub game_state: Option<Vec<u8>>,
}

impl WorldSave {
    /// The game tick (`Time::tick`) at the moment this save was captured.
    pub fn tick(&self) -> u64 {
        self.cpu.time.tick
    }

    /// The ticks played (`Time::played`) at the moment this save was captured.
    pub fn played(&self) -> u64 {
        self.cpu.time.played
    }

    /// The game save version string (`Config::save_version`) recorded when saved.
    pub fn game_version(&self) -> &str {
        &self.game_version
    }

    /// Whether visuals-only GPU state (`Particles`, `PaintLayers`, `Fluid`) is attached.
    pub fn has_gpu(&self) -> bool {
        self.gpu.is_some()
    }

    /// Approximate in-memory footprint in bytes, including CPU bulk buffers, GPU blobs, and game state.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<WorldSave>()
            + self.game_version.len()
            + self.game_state.as_ref().map_or(0, Vec::len)
            + self.cpu.approx_bytes()
            + self.gpu.as_ref().map_or(0, GpuSave::approx_bytes)
    }
}

pub mod io;
pub use io::{SaveHeader, SaveKind, peek_header};
pub use voidlith_sim::save_container::{InputLogSummary, MetaSummary, SaveInspection, SectionSummary, inspect_save_bytes, inspect_save_file};
