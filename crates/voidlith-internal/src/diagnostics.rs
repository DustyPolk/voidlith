//! Unified non-destructive engine diagnostics (`DiagnosticReport`) and structured scene summary
//! (`SceneSummary`) for headless tests, tools, and game-authoring agents.

use crate::engine::{Engine, Game};
use crate::input::InputLog;
use std::fmt;

/// Non-destructive snapshot of active errors across every engine error sink (`Engine::diagnostics`).
///
/// Always includes every subsystem field regardless of Cargo feature flags so callers do not need
/// feature-gated boilerplate; disabled subsystems report empty vectors / `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "save", derive(serde::Serialize, serde::Deserialize))]
pub struct DiagnosticReport {
    /// Active errors from `Assets::errors`.
    pub asset_errors: Vec<String>,
    /// Active errors from `Scripts::errors` (empty when `lua` is disabled).
    pub script_errors: Vec<String>,
    /// Active errors from `Tuning::errors` (empty when `tuning` is disabled).
    pub tuning_errors: Vec<String>,
    /// Active errors from `Renderer::shader_errors` (empty when `gfx-custom-shaders` is disabled).
    pub shader_errors: Vec<String>,
    /// Active Foresight refusal from `Engine::foresight_error` (`None` when `foresight` is disabled).
    pub foresight_error: Option<String>,
    /// Sound settings that cannot take effect (empty when `audio` or `sim-world` is disabled).
    /// A report saved before the field existed reads with it empty.
    #[cfg_attr(feature = "save", serde(default))]
    pub audio_errors: Vec<String>,
    /// Why the input log being recorded lacks input it was given (`InputLog::error`): it is
    /// full, or its typed text is. `None` while nothing is recorded or nothing was lost.
    #[cfg_attr(feature = "save", serde(default, skip_serializing_if = "Option::is_none"))]
    pub input_error: Option<String>,
    /// Active errors from **Player Prefs** loading or saving (`Engine::prefs_errors`).
    #[cfg_attr(feature = "save", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub prefs_errors: Vec<String>,
}

impl DiagnosticReport {
    /// Whether every subsystem error sink is clean.
    pub fn is_empty(&self) -> bool {
        self.total_errors() == 0
    }

    /// Total number of active errors across all sinks.
    pub fn total_errors(&self) -> usize {
        self.asset_errors.len()
            + self.script_errors.len()
            + self.tuning_errors.len()
            + self.shader_errors.len()
            + self.audio_errors.len()
            + usize::from(self.foresight_error.is_some())
            + usize::from(self.input_error.is_some())
            + self.prefs_errors.len()
    }

    /// Flattened list of all active errors with subsystem tags (`[asset]`, `[script]`, `[tuning]`,
    /// `[shader]`, `[audio]`, `[foresight]`, `[input]`, `[prefs]`) in deterministic order.
    pub fn all_errors(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.total_errors());
        for e in &self.asset_errors {
            out.push(format!("[asset] {e}"));
        }
        for e in &self.script_errors {
            out.push(format!("[script] {e}"));
        }
        for e in &self.tuning_errors {
            out.push(format!("[tuning] {e}"));
        }
        for e in &self.shader_errors {
            out.push(format!("[shader] {e}"));
        }
        for e in &self.audio_errors {
            out.push(format!("[audio] {e}"));
        }
        if let Some(e) = &self.foresight_error {
            out.push(format!("[foresight] {e}"));
        }
        if let Some(e) = &self.input_error {
            out.push(format!("[input] {e}"));
        }
        for e in &self.prefs_errors {
            out.push(format!("[prefs] {e}"));
        }
        out
    }

    /// Serializes this report as pretty-printed JSON.
    #[cfg(feature = "save")]
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("failed to serialize DiagnosticReport: {e}"))
    }
}

impl fmt::Display for DiagnosticReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total = self.total_errors();
        if total == 0 {
            return f.write_str("Diagnostics: 0 errors");
        }
        let noun = if total == 1 { "error" } else { "errors" };
        writeln!(f, "Diagnostics: {total} {noun}")?;
        let errors = self.all_errors();
        for (i, err) in errors.iter().enumerate() {
            if i + 1 < errors.len() {
                writeln!(f, "  {err}")?;
            } else {
                write!(f, "  {err}")?;
            }
        }
        Ok(())
    }
}

/// Camera state included in `SceneSummary`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize, serde::Deserialize))]
pub struct CameraSummary {
    /// Camera centre in world pixels from the last rendered frame (`[0.0, 0.0]` before the first render).
    pub center: [f32; 2],
    /// Virtual viewport size in world pixels (`[width, height]`).
    pub viewport: [f32; 2],
    /// Output upscale factor (`output / virtual`, or `1.0` before the first render).
    pub zoom: f32,
}

/// Summary of one live actor included in `SceneSummary`.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize, serde::Deserialize))]
pub struct ActorSummary {
    /// Actor handle id (`index + generation * 1_048_576`, matching `ActorId::to_number` as `u64`).
    pub id: u64,
    /// World-space feet position (`[x, y]`).
    pub pos: [f32; 2],
    /// Velocity in pixels per tick (`[vx, vy]`).
    pub vel: [f32; 2],
    /// Active animation **Tag** name on the actor's sprite sheet, if playing a named tag.
    pub active_tag: Option<String>,
    /// Gameplay tag names set on `Actor::tags` (registered via `Actors::tag`).
    pub tags: Vec<String>,
}

/// Summary of one live **Moving Solid** included in `SceneSummary`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize, serde::Deserialize))]
pub struct SolidSummary {
    /// Moving Solid handle id (`index + generation * 65_536`, matching `SolidId::to_number` as `u64`).
    pub id: u64,
    /// Top-left pixel of the bounding box in world coordinates (`[x, y]`).
    pub pos: [i32; 2],
    /// Bounding box size in pixels (`[width, height]`).
    pub size: [u32; 2],
    /// Velocity in pixels per tick (`[vx, vy]`).
    pub vel: [f32; 2],
    /// Whether this Moving Solid is a falling terrain **Fragment**.
    pub fragment: bool,
}

/// Structured, non-destructive summary of the running engine state (`Engine::scene_summary`).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize, serde::Deserialize))]
pub struct SceneSummary {
    /// Current simulation tick (`Time::tick`).
    pub tick: u64,
    /// Total ticks played across rewinds (`Time::played`).
    pub played_ticks: u64,
    /// Active **Level** path/name if a Level is currently entered (`None` otherwise or when `tiled` is disabled).
    pub level: Option<String>,
    /// Camera centre, virtual viewport size, and output upscale factor.
    pub camera: CameraSummary,
    /// Live actors in slot order (empty when `sim-actors` is disabled).
    pub actors: Vec<ActorSummary>,
    /// Live **Moving Solid**s in slot order (empty when `sim-world` is disabled).
    pub solids: Vec<SolidSummary>,
    /// Active light count (last rendered frame's lights, or simulation placed/carried lights before the first render).
    pub light_count: usize,
    /// Total active diagnostic errors across all engine error sinks (`DiagnosticReport::total_errors`).
    pub error_count: usize,
    /// Deterministic engine state hash (`Engine::state_hash`).
    pub state_hash: u64,
}

impl SceneSummary {
    /// Serializes this scene summary as pretty-printed JSON.
    #[cfg(feature = "save")]
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("failed to serialize SceneSummary: {e}"))
    }
}

impl fmt::Display for SceneSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "SceneSummary (tick {}, played {}, hash 0x{:016x})", self.tick, self.played_ticks, self.state_hash)?;
        writeln!(f, "  level: {}", self.level.as_deref().unwrap_or("none"))?;
        writeln!(
            f,
            "  camera: center=({:.1}, {:.1}) viewport={}x{} zoom={:.2}",
            self.camera.center[0],
            self.camera.center[1],
            self.camera.viewport[0] as u32,
            self.camera.viewport[1] as u32,
            self.camera.zoom,
        )?;
        write!(f, "  lights: {}  errors: {}", self.light_count, self.error_count)?;
        if !self.actors.is_empty() {
            write!(f, "\n  actors ({}):", self.actors.len())?;
            for a in &self.actors {
                write!(f, "\n    #{} pos=({:.1}, {:.1}) vel=({:.2}, {:.2})", a.id, a.pos[0], a.pos[1], a.vel[0], a.vel[1])?;
                if let Some(tag) = &a.active_tag {
                    write!(f, " tag={tag}")?;
                }
                if !a.tags.is_empty() {
                    write!(f, " tags=[{}]", a.tags.join(", "))?;
                }
            }
        }
        if !self.solids.is_empty() {
            write!(f, "\n  solids ({}):", self.solids.len())?;
            for s in &self.solids {
                write!(f, "\n    #{} pos=({}, {}) size={}x{} vel=({:.2}, {:.2})", s.id, s.pos[0], s.pos[1], s.size[0], s.size[1], s.vel[0], s.vel[1])?;
                if s.fragment {
                    write!(f, " [fragment]")?;
                }
            }
        }
        Ok(())
    }
}

impl crate::engine::EngineHostRef<'_> {
    pub(crate) fn diagnostics(&self) -> DiagnosticReport {
        #[cfg(feature = "lua")]
        let script_errors = self.scripts.errors();
        #[cfg(all(not(feature = "lua"), feature = "sim-actors"))]
        let script_errors = self.scripts.errors().to_vec();
        #[cfg(all(not(feature = "lua"), not(feature = "sim-actors")))]
        let script_errors = Vec::new();

        #[cfg(feature = "foresight")]
        let foresight_error = self.foresight.error().map(str::to_owned);
        #[cfg(not(feature = "foresight"))]
        let foresight_error = None;

        #[cfg(feature = "sim-world")]
        let audio_errors = match (self.audio.hearing.around, self.sim.world.walk_map()) {
            (Some(kind), None) => vec![format!("hearing.around names walk kind {kind}, but the walk map is off; sound goes through walls only")],
            (Some(kind), Some(map)) if kind >= map.kinds().count() => vec![format!("hearing.around names walk kind {kind}, but the walk map has {} kinds; sound goes through walls only", map.kinds().count())],
            _ => Vec::new(),
        };
        #[cfg(not(feature = "sim-world"))]
        let audio_errors = Vec::new();

        DiagnosticReport {
            audio_errors,
            asset_errors: self.assets.errors().to_vec(),
            script_errors,
            tuning_errors: self.tuning.errors().to_vec(),
            shader_errors: self.renderer.shader_errors().to_vec(),
            foresight_error,
            input_error: self.timeline_core.input_log().and_then(InputLog::error),
            prefs_errors: self.prefs_errors.messages().to_vec(),
        }
    }

    pub(crate) fn scene_summary(&self) -> SceneSummary {
        #[cfg(feature = "tiled")]
        let level = self.sim.world.level().map(|l| l.path.display().to_string());
        #[cfg(not(feature = "tiled"))]
        let level = None;

        let cam_center = self.renderer.last_camera();
        let viewport = self.renderer.virtual_size();
        let camera = CameraSummary {
            center: [cam_center.x, cam_center.y],
            viewport: [viewport.x, viewport.y],
            zoom: self.renderer.last_scale(),
        };

        #[cfg_attr(not(feature = "sim-actors"), allow(unused_mut))]
        let mut carried_lights = 0usize;
        #[cfg(feature = "sim-actors")]
        let actors: Vec<ActorSummary> = {
            let sheets = self.assets.sheets();
            self.sim
                .actors
                .iter()
                .map(|(id, actor)| {
                    if actor.light_radius > 0.0 {
                        carried_lights += 1;
                    }
                    let active_tag = actor.sheet.and_then(|sheet_id| {
                        if actor.anim.tag == crate::assets::NO_TAG {
                            return None;
                        }
                        sheets.get(sheet_id.0 as usize)?.tags.get(actor.anim.tag as usize).map(|t| t.name.clone())
                    });
                    let mut tags = Vec::new();
                    let mut mask = actor.tags;
                    while mask != 0 {
                        let bit = mask.trailing_zeros();
                        if let Some(name) = self.sim.actors.tag_name(bit) {
                            tags.push(name.to_string());
                        }
                        mask &= mask - 1;
                    }
                    ActorSummary {
                        id: id.index() as u64 + (id.generation() as u64) * 1_048_576,
                        pos: [actor.pos.x, actor.pos.y],
                        vel: [actor.vel.x, actor.vel.y],
                        active_tag,
                        tags,
                    }
                })
                .collect()
        };
        #[cfg(not(feature = "sim-actors"))]
        let actors = Vec::new();

        #[cfg(feature = "sim-world")]
        let solids: Vec<SolidSummary> = self
            .sim
            .world
            .solids
            .iter()
            .map(|(id, solid)| SolidSummary {
                id: id.index() as u64 + (id.generation() as u64) * 65_536,
                pos: [solid.pos.x, solid.pos.y],
                size: [solid.size.x, solid.size.y],
                vel: [solid.vel.x, solid.vel.y],
                fragment: solid.fragment,
            })
            .collect();
        #[cfg(not(feature = "sim-world"))]
        let solids = Vec::new();

        let sim_lights = self.sim.lights.len() + carried_lights;
        let light_count = self.renderer.last_light_count().max(sim_lights);
        let error_count = self.diagnostics().total_errors();

        SceneSummary {
            tick: self.sim.time.tick,
            played_ticks: self.sim.time.played(),
            level,
            camera,
            actors,
            solids,
            light_count,
            error_count,
            state_hash: self.state_hash(),
        }
    }
}

impl<G: Game> Engine<G> {
    /// Non-destructively collects active errors across assets, scripts, tuning, shaders, and
    /// Foresight without draining any subsystem's `errors()` / `take_errors()` queue.
    pub fn diagnostics(&self) -> DiagnosticReport {
        self.host_ref().diagnostics()
    }

    /// Flattened list of all active errors across every subsystem without draining any error sink.
    pub fn all_errors(&self) -> Vec<String> {
        self.diagnostics().all_errors()
    }

    /// Returns `Ok(())` when every subsystem error sink is clean, or `Err` formatted with every
    /// active error when any subsystem reports one. Non-destructive.
    pub fn assert_no_errors(&self) -> Result<(), String> {
        let report = self.diagnostics();
        if report.is_empty() { Ok(()) } else { Err(report.to_string()) }
    }

    /// Non-destructively summarizes the current engine state: ticks, active **Level**, camera,
    /// live actors, live **Moving Solid**s, active light count, diagnostic error count, and
    /// deterministic `state_hash`.
    pub fn scene_summary(&self) -> SceneSummary {
        self.host_ref().scene_summary()
    }
}
