//! What a game's `update` and its Luau scripts share of the game's state (SPEC.md sections
//! 14 and 15).
//!
//! `WorldCtx` is the one context both sides act through. A Rust game gets one from
//! `Ctx::world_ctx`, and the engine lends one to `Scripts` while scripts run, so every Luau
//! engine function reaches the game through the same struct. The gameplay operations both
//! sides offer (`light_at`, `noise`, `impact`, `carve`, `burst`) are defined here once, so
//! Rust and Luau cannot drift apart.

use crate::assets::Assets;
use crate::audio::Audio;
use crate::color::Color;
use crate::fx::Impact;
use crate::gfx::particles::Spawn;
use crate::gfx::{Renderer, Settings};
use crate::input::Input;
use crate::lights::LightSources;
use crate::sim_state::SimState;
use crate::tuning::Tuning;
use glam::Vec2;

/// The game's state that a Rust game and its Luau scripts both act on.
///
/// Borrows `&mut SimState` as a single unit (also reachable directly via `Deref`/`DerefMut`)
/// plus an optional `&mut Renderer` for visual-only side effects (particles, fluid impulses,
/// shattered sprites, tile glow, and lightning flash). When `gfx` is `None` (pure-CPU tests
/// and tools), visual-only effects are skipped while every deterministic state change and RNG
/// draw happens identically, so a run gives the same state hash either way.
///
/// Assets are read-only here: scripts never load assets. A Rust game loads them through `Ctx`.
pub struct WorldCtx<'a> {
    pub sim: &'a mut SimState,
    /// Optional renderer for visual-only side effects (`Some` in a running game, `None` on pure CPU).
    pub gfx: Option<&'a mut Renderer>,
    pub assets: &'a Assets,
    /// Mutable so that an echo's behaviour can read its track in place of the live input.
    pub input: &'a mut Input,
    pub audio: &'a mut Audio,
    /// The game's tuned values (SPEC 18.4).
    pub tuning: &'a mut Tuning,
}

impl std::ops::Deref for WorldCtx<'_> {
    type Target = SimState;

    fn deref(&self) -> &SimState {
        self.sim
    }
}

impl std::ops::DerefMut for WorldCtx<'_> {
    fn deref_mut(&mut self) -> &mut SimState {
        self.sim
    }
}

impl WorldCtx<'_> {
    /// The light at a world point as a linear colour (SPEC 9.4); see `Ctx::light_at`. When
    /// `gfx` is `None` it is lit by the default `Settings`, untinted by the weather.
    pub fn light_at(&self, pos: Vec2) -> Color {
        match &self.gfx {
            Some(gfx) => gfx.light_at(&self.sim.world, &self.sim.lights, &self.sim.actors, &self.sim.fx, &self.sim.weather, self.sim.time.world_ticks(), pos),
            None => {
                let settings = Settings::default();
                let sources = LightSources {
                    world: &self.sim.world,
                    lights: &self.sim.lights,
                    actors: &self.sim.actors,
                    fx: &self.sim.fx,
                    weather: &self.sim.weather,
                    ambient: settings.ambient,
                    gi_strength: settings.glow_strength(),
                    emissive_scale: settings.emissive_scale,
                };
                sources.light_at(pos)
            }
        }
    }

    /// Makes a noise at a world point (SPEC 15.4); see `Ctx::noise`. False when `MAX_NOISES`
    /// are waiting.
    #[cfg(feature = "sim-actors")]
    pub fn noise(&mut self, pos: Vec2, loudness: f32) -> bool {
        self.sim.actors.noises.make(pos, loudness)
    }

    /// Plays one heavy hit: shockwave, Wave Impulse on any nearby Terrain Liquid surface,
    /// flash, camera shake, hit-stop and, if the hit carries one, a sprite shattered into
    /// pieces. The shockwave and the flash last at least one tick. Returns the number of
    /// pieces, or 0.
    pub fn impact(&mut self, hit: Impact) -> u32 {
        let ticks = hit.ticks.max(1);
        if hit.radius > 0.0 && hit.strength != 0.0 {
            self.sim.fx.shockwave(hit.pos, hit.radius, hit.strength, ticks);
            #[cfg(feature = "sim-world")]
            self.sim.world.emit_impact_wave(hit.pos, hit.radius, hit.strength.abs());
        }
        if hit.intensity > 0.0 {
            self.sim.fx.flash(hit.pos, hit.radius * 2.5, hit.color, hit.intensity, ticks);
        }
        if hit.shake > 0.0 {
            self.sim.fx.shake(hit.shake, (ticks * 3 / 4).max(1)).unscaled();
        }
        if hit.hitstop > 0 {
            self.sim.time.hitstop(hit.hitstop);
        }
        let Some(gfx) = self.gfx.as_deref_mut() else { return 0 };
        // With the fluid on, the blast pushes it outward and leaves a hot puff that rises.
        if hit.radius > 0.0 && hit.strength != 0.0 {
            gfx.fluid_burst(hit.pos, hit.strength * 0.6, hit.radius * 0.6);
            gfx.fluid_emit(hit.pos, [1.5, 1.0, 0.0, 0.0], hit.radius * 0.3);
        }
        hit.shatter.map_or(0, |what| gfx.shatter(what))
    }

    /// Digs a round hole in the destructible terrain (`Terrain::carve_circle`), emits a Wave
    /// Impulse if a Terrain Liquid surface is nearby, and returns how many pixels it removed,
    /// 0 without terrain. With a particle kind for `debris`, every removed pixel flies off as
    /// a particle of its own colour.
    #[cfg(feature = "sim-world")]
    pub fn carve(&mut self, center: Vec2, radius: f32, debris: Option<u8>) -> u32 {
        let Some(terrain) = self.sim.world.terrain.as_mut() else { return 0 };
        let rng = &mut self.sim.rng;
        let mut particles = self.gfx.as_deref_mut().map(|gfx| &mut gfx.particles);
        let mut removed = 0u32;
        terrain.carve_circle(center, radius, |px| {
            removed += 1;
            if let Some(kind) = debris {
                let out = (px.pos - center).normalize_or_zero();
                let vel = out * rng.range(0.3, 2.2) + rng.unit() * 0.4 + Vec2::new(0.0, -0.8);
                let life = rng.range(120.0, 300.0);
                if let Some(particles) = particles.as_mut() {
                    particles.spawn(Spawn { pos: px.pos, vel, rgb: px.rgb, life, kind });
                }
            }
        });
        if radius > 0.0 {
            self.sim.world.emit_carve_wave(center, radius);
        }
        removed
    }

    /// Throws `count` particles (at most 2000) of colour `rgb` and kind `kind` out from `pos`
    /// in random directions, at up to `speed` pixels a tick, each living between half of
    /// `life` and `life` ticks.
    pub fn burst(&mut self, pos: Vec2, count: u32, speed: f32, rgb: [u8; 3], kind: u8, life: f32) {
        let mut particles = self.gfx.as_deref_mut().map(|gfx| &mut gfx.particles);
        for _ in 0..count.min(2000) {
            let vel = self.sim.rng.unit() * self.sim.rng.range(0.2, 1.0) * speed;
            let life = life * self.sim.rng.range(0.5, 1.0);
            if let Some(particles) = particles.as_mut() {
                particles.spawn(Spawn { pos, vel, rgb, life, kind });
            }
        }
    }
}
