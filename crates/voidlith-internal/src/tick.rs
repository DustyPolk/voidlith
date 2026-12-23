//! Unified host tick adapter (`HostTick`) driving `voidlith_sim::step_sim` for both
//! live `Engine` and pure-CPU `HeadlessSim`.

use crate::assets::Assets;
#[cfg(feature = "sim-actors")]
use crate::assets::SpriteSheet;
use crate::audio::Audio;
#[cfg(feature = "sim-actors")]
use crate::behaviour::ScriptHost;
use crate::gfx::Renderer;
use crate::input::Input;
use crate::sim_state::SimState;
use crate::tuning::Tuning;
#[cfg(feature = "sim-actors")]
use crate::world_ctx::WorldCtx;
use glam::Vec2;
use voidlith_sim::step_sim::SimHost;
#[cfg(feature = "sim-actors")]
use voidlith_sim::types::ParticleSink;

/// Optional renderer + wind-sync handle passed into [`HostTick`] for live `Engine` ticks
/// (`None` for pure-CPU `HeadlessSim` ticks).
pub(crate) struct LiveGfx<'a> {
    pub renderer: &'a mut Renderer,
    pub synced_wind: &'a mut Vec2,
}

/// Disjointly borrowed host state handed to the per-tick `update` callback inside [`HostTick`].
pub(crate) struct UpdateParts<'a> {
    pub sim: &'a mut SimState,
    pub gfx: Option<LiveGfx<'a>>,
    pub assets: &'a mut Assets,
    pub input: &'a mut Input,
    pub audio: &'a mut Audio,
    pub tuning: &'a mut Tuning,
    #[cfg(feature = "sim-actors")]
    pub scripts: &'a mut ScriptHost,
}

/// Single shared [`SimHost`] implementation used by both live `Engine` and pure-CPU `HeadlessSim`.
pub(crate) struct HostTick<'a, U> {
    pub assets: &'a mut Assets,
    pub input: &'a mut Input,
    pub audio: &'a mut Audio,
    pub tuning: &'a mut Tuning,
    #[cfg(feature = "sim-actors")]
    pub scripts: &'a mut ScriptHost,
    pub gfx: Option<LiveGfx<'a>>,
    pub on_update: Option<U>,
}

impl<U: FnOnce(&mut UpdateParts<'_>)> SimHost for HostTick<'_, U> {
    #[cfg(feature = "sim-weather")]
    fn on_weather_wind(&mut self, wind: Vec2, gust: f32) {
        if let Some(gfx) = &mut self.gfx {
            (gfx.renderer.settings.wind, gfx.renderer.settings.gust) = (wind, gust);
            *gfx.synced_wind = wind;
        }
    }

    fn update(&mut self, sim: &mut SimState) {
        if let Some(on_update) = self.on_update.take() {
            let mut parts = UpdateParts {
                sim,
                gfx: self.gfx.as_mut().map(|g| LiveGfx {
                    renderer: &mut *g.renderer,
                    synced_wind: &mut *g.synced_wind,
                }),
                assets: &mut *self.assets,
                input: &mut *self.input,
                audio: &mut *self.audio,
                tuning: &mut *self.tuning,
                #[cfg(feature = "sim-actors")]
                scripts: &mut *self.scripts,
            };
            on_update(&mut parts);
        }
        if let Some(gfx) = &mut self.gfx {
            crate::engine::sync_wind_pair(gfx.synced_wind, sim, gfx.renderer);
        }
    }

    fn tick_scripts(&mut self, sim: &mut SimState) -> bool {
        #[cfg(feature = "sim-actors")]
        self.scripts.tick_actors(&mut WorldCtx {
            sim,
            gfx: self.gfx.as_mut().map(|g| &mut *g.renderer),
            assets: self.assets,
            input: self.input,
            audio: self.audio,
            tuning: self.tuning,
        });
        #[cfg(not(feature = "sim-actors"))]
        let _ = sim;
        cfg!(feature = "lua")
    }

    #[cfg(feature = "sim-actors")]
    fn particle_sink(&mut self) -> Option<&mut dyn ParticleSink> {
        self.gfx.as_mut().map(|g| &mut g.renderer.particles as &mut dyn ParticleSink)
    }

    #[cfg(feature = "sim-world")]
    fn after_materials(&mut self, sim: &mut SimState) {
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.show_material_effects(&sim.world);
        }
    }

    #[cfg(feature = "sim-actors")]
    fn sheets(&self) -> &[SpriteSheet] {
        self.assets.sheets()
    }

    #[cfg(feature = "sim-weather")]
    fn storm_fx(&self) -> voidlith_sim::weather::StormFx {
        self.gfx.as_ref().map_or_else(voidlith_sim::weather::StormFx::default, |g| g.renderer.storm_fx())
    }

    fn after_solids(&mut self, sim: &mut SimState) {
        self.audio.step_world(sim);
        #[cfg(feature = "sim-weather")]
        if let Some(gfx) = &mut self.gfx {
            gfx.renderer.present_weather_visuals(&mut sim.world, &sim.weather, sim.time.world_ticks());
        }
    }
}
