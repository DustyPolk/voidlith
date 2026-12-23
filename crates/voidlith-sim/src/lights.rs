//! Placed lights (SPEC 9.4, 15.4): lights that are part of the game's state, not only of
//! its looks.
//!
//! A light a game passes to `frame.light` in `draw` is a look: it is not in snapshots and
//! is made again for each frame shown. A placed light is the game's: `ctx.lights.place`
//! puts it in the world, where it stays until it is removed; it is kept in engine snapshots
//! and the state hash, so a rewind puts it back and a replay places it the same way, and
//! the engine draws it every frame, as it draws the lights actors carry. Lua has the same
//! calls on `world.lights`.

use crate::color::Color;
use crate::fx::FxPool;
#[cfg(feature = "save")]
use crate::fx::ShadowSave;
use crate::sim::StateHash;
use crate::sim_state::{ActorsSlot, WeatherSlot, WorldSlot};
#[cfg(feature = "save")]
use crate::types::Sprite;
use crate::types::{Light, LightKind, spot_cone};
#[cfg(feature = "sim-world")]
use crate::types::Shadow;
#[cfg(feature = "sim-world")]
use crate::world::glow::Glow;
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// The most placed lights at once.
pub const MAX_PLACED_LIGHTS: usize = 256;

/// A handle to a placed light. It stays safe to use after the light is removed: the calls
/// that take one then change nothing and say so.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LightId {
    index: u16,
    generation: u32,
}

impl LightId {
    /// A number that names this handle exactly; how handles pass through Lua.
    pub fn to_number(self) -> f64 {
        self.index as f64 + self.generation as f64 * 65_536.0
    }

    pub fn from_number(n: f64) -> LightId {
        let n = n.max(0.0) as u64;
        LightId { index: (n % 65_536) as u16, generation: (n / 65_536) as u32 }
    }
}

#[derive(Copy, Clone, Debug)]
struct Slot {
    light: Option<Light>,
    generation: u32,
}

/// World Save DTO for [`LightKind`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LightKindSave {
    Point,
    Spot { dir: [f32; 2], half_angle: f32, edge: f32 },
    Directional { dir: [f32; 2] },
}

/// World Save DTO for one placed [`Light`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightSave {
    pub kind: LightKindSave,
    pub pos: [f32; 2],
    pub radius: f32,
    pub color: [f32; 3],
    pub intensity: f32,
    pub height: f32,
    pub shadow: ShadowSave,
    pub volumetric: f32,
    pub cookie: Option<u16>,
    pub cookie_angle: f32,
    pub cookie_scale: f32,
    pub cookie_offset: [f32; 2],
}

/// World Save DTO for one slot in [`Lights`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightSlotSave {
    pub generation: u32,
    pub light: Option<LightSave>,
}

/// World Save DTO for [`Lights`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightsSave {
    pub slots: Vec<LightSlotSave>,
    pub free: Vec<u16>,
}

#[cfg(feature = "save")]
impl LightsSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.slots.len() * std::mem::size_of::<LightSlotSave>() + self.free.len() * std::mem::size_of::<u16>()
    }
}

/// The placed lights. Plain data in a pool of `MAX_PLACED_LIGHTS`: the slots ever used and
/// the free list, which is what a snapshot copies. `clone_from` reuses the memory it has.
#[derive(Debug, Default)]
pub struct Lights {
    slots: Vec<Slot>,
    /// Slots freed, the last freed taken first.
    free: Vec<u16>,
}

impl Clone for Lights {
    fn clone(&self) -> Self {
        let mut out = Lights::default();
        out.clone_from(self);
        out
    }

    /// Copies into the memory it has: a snapshot saved, or restored, into one that already
    /// holds as many slots allocates nothing.
    fn clone_from(&mut self, from: &Self) {
        self.slots.clone_from(&from.slots);
        self.free.clone_from(&from.free);
    }
}

impl Lights {
    /// Puts a light in the world. `None`, and nothing changes, when `MAX_PLACED_LIGHTS`
    /// are placed.
    pub fn place(&mut self, light: Light) -> Option<LightId> {
        let index = match self.free.pop() {
            Some(i) => i as usize,
            None if self.slots.len() < MAX_PLACED_LIGHTS => {
                // The whole pool at once, so that placing never allocates again; a pool put
                // back from a snapshot may hold less room, and gets it here.
                if self.slots.capacity() < MAX_PLACED_LIGHTS {
                    self.slots.reserve_exact(MAX_PLACED_LIGHTS - self.slots.len());
                    self.free.reserve_exact(MAX_PLACED_LIGHTS - self.free.len());
                }
                self.slots.push(Slot { light: None, generation: 0 });
                self.slots.len() - 1
            }
            None => return None,
        };
        let slot = &mut self.slots[index];
        slot.light = Some(light);
        Some(LightId { index: index as u16, generation: slot.generation })
    }

    /// The light, while it is placed.
    pub fn get(&self, id: LightId) -> Option<&Light> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation == id.generation { slot.light.as_ref() } else { None }
    }

    pub fn get_mut(&mut self, id: LightId) -> Option<&mut Light> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation == id.generation { slot.light.as_mut() } else { None }
    }

    /// Replaces the light. False, and nothing changes, if it was removed.
    pub fn set(&mut self, id: LightId, light: Light) -> bool {
        self.get_mut(id).map(|l| *l = light).is_some()
    }

    /// Moves the light. False, and nothing changes, if it was removed.
    pub fn move_to(&mut self, id: LightId, pos: Vec2) -> bool {
        self.get_mut(id).map(|l| l.pos = pos).is_some()
    }

    /// Takes the light out of the world. False if it was removed already.
    pub fn remove(&mut self, id: LightId) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        let slot = &mut self.slots[id.index as usize];
        slot.light = None;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index);
        true
    }

    /// Every placed light, in the order of its slot.
    pub fn iter(&self) -> impl Iterator<Item = (LightId, &Light)> {
        self.slots.iter().enumerate().filter_map(|(i, s)| Some((LightId { index: i as u16, generation: s.generation }, s.light.as_ref()?)))
    }

    /// How many are placed.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Removes every light. Handles to them go stale.
    pub fn clear(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.light.take().is_some() {
                slot.generation = slot.generation.wrapping_add(1);
                self.free.push(i as u16);
            }
        }
    }

    /// Captures all placed light slots and the free list for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> LightsSave {
        LightsSave {
            slots: self
                .slots
                .iter()
                .map(|s| LightSlotSave {
                    generation: s.generation,
                    light: s.light.map(|l| LightSave {
                        kind: match l.kind {
                            LightKind::Point => LightKindSave::Point,
                            LightKind::Spot { dir, half_angle, edge } => LightKindSave::Spot { dir: dir.into(), half_angle, edge },
                            LightKind::Directional { dir } => LightKindSave::Directional { dir: dir.into() },
                        },
                        pos: l.pos.into(),
                        radius: l.radius,
                        color: [l.color.r, l.color.g, l.color.b],
                        intensity: l.intensity,
                        height: l.height,
                        shadow: ShadowSave::from_shadow(l.shadow),
                        volumetric: l.volumetric,
                        cookie: l.cookie.map(|s| s.0),
                        cookie_angle: l.cookie_angle,
                        cookie_scale: l.cookie_scale,
                        cookie_offset: l.cookie_offset.into(),
                    }),
                })
                .collect(),
            free: self.free.clone(),
        }
    }

    /// Validates a [`LightsSave`] without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &LightsSave) -> Result<(), String> {
        if save.slots.len() > MAX_PLACED_LIGHTS {
            return Err(format!("world save has {} placed light slots (max {})", save.slots.len(), MAX_PLACED_LIGHTS));
        }
        let mut light_seen = vec![false; save.slots.len()];
        for &idx in &save.free {
            let i = idx as usize;
            if i >= save.slots.len() {
                return Err(format!("world save light free list index {idx} is out of range"));
            }
            if light_seen[i] {
                return Err(format!("world save light free list contains duplicate index {idx}"));
            }
            if save.slots[i].light.is_some() {
                return Err(format!("world save light free list references occupied slot {idx}"));
            }
            light_seen[i] = true;
        }
        for (i, (slot, &is_free)) in save.slots.iter().zip(&light_seen).enumerate() {
            if slot.light.is_none() && !is_free {
                return Err(format!("world save empty light slot {i} is missing from free list"));
            }
        }
        Ok(())
    }

    /// Atomically restores a validated [`LightsSave`].
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &LightsSave) {
        self.slots.clear();
        self.slots.extend(save.slots.iter().map(|s| Slot {
            generation: s.generation,
            light: s.light.as_ref().map(|l| Light {
                kind: match l.kind {
                    LightKindSave::Point => LightKind::Point,
                    LightKindSave::Spot { dir, half_angle, edge } => LightKind::Spot { dir: dir.into(), half_angle, edge },
                    LightKindSave::Directional { dir } => LightKind::Directional { dir: dir.into() },
                },
                pos: l.pos.into(),
                radius: l.radius,
                color: Color::linear(l.color[0], l.color[1], l.color[2]),
                intensity: l.intensity,
                height: l.height,
                shadow: l.shadow.to_shadow(),
                volumetric: l.volumetric,
                cookie: l.cookie.map(Sprite),
                cookie_angle: l.cookie_angle,
                cookie_scale: l.cookie_scale,
                cookie_offset: l.cookie_offset.into(),
            }),
        }));
        self.free.clear();
        self.free.extend_from_slice(&save.free);
    }

    /// Nothing while no light was ever placed, so hashes from before placed lights are
    /// unchanged.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut StateHash) {
        if self.slots.is_empty() {
            return;
        }
        hash.write_pod(&[4u32, self.slots.len() as u32]);
        for slot in &self.slots {
            hash.write_pod(&slot.generation);
            if let Some(light) = &slot.light {
                hash.write_debug(light);
            }
        }
        hash.write(bytemuck::cast_slice(&self.free));
    }
}

/// How far toward the sun or the moon, or any directional light, `light_at` looks for
/// ground that shades a point, in pixels. The light pass looks as far as the edge of the
/// view; a reading has no view, so it looks this far.
pub const SKY_SHADOW_REACH: f32 = 512.0;

/// What the light the game reads is made of: every part of the game's state that gives light
/// (SPEC 9.4). Pure CPU: operates against `&World` with no `Renderer` dependency.
/// `Ctx::light_at`, `Engine::light_at` and Lua's `world.light_at` build one via `Renderer::light_at`.
pub struct LightSources<'a> {
    pub world: &'a WorldSlot,
    pub lights: &'a Lights,
    pub actors: &'a ActorsSlot,
    pub fx: &'a FxPool,
    pub weather: &'a WeatherSlot,
    /// Ambient light at the point, already tinted by weather, day cycle, and lightning flash
    /// (for example `effective_sky(...)[0]`).
    pub ambient: Color,
    /// Global illumination strength applied to terrain and tile glow.
    pub gi_strength: f32,
    /// Emissive scale applied to terrain and tile glow (`Settings::emissive_scale`).
    pub emissive_scale: f32,
}

impl LightSources<'_> {
    /// The light at a world point as a linear colour, worked out on the CPU from state only,
    /// never from the lights `draw` passes to `frame.light`: `self.ambient`, the sun and the
    /// moon, placed lights, the lights actors carry and their fires, flashes, and the `light`
    /// objects of the maps. Each light reaches the point with the falloff and spot cone the
    /// light pass uses, facing ignored, and only if the straight line from the point to it
    /// crosses no solid terrain or tile (`World::clear_between`): a shadow is all or nothing.
    /// A light with `Shadow::None` is never shaded. Then the glow of terrain within
    /// `GLOW_REACH`, scaled by `gi_strength` and `emissive_scale`; bounced light
    /// is left out.
    pub fn light_at(&self, at: Vec2) -> Color {
        #[cfg(feature = "sim-world")]
        {
            self.light_at_with_tile_glow(at, 0, |_| None)
        }
        #[cfg(not(feature = "sim-world"))]
        {
            self.light_at_core(at)
        }
    }

    #[cfg(not(feature = "sim-world"))]
    fn light_at_core(&self, at: Vec2) -> Color {
        let mut sum = self.ambient;
        let mut add = |light: Light| {
            let c = self.reach(&light, at);
            (sum.r, sum.g, sum.b) = (sum.r + c.r, sum.g + c.g, sum.b + c.b);
        };
        #[cfg(feature = "sim-weather")]
        if let Some(day) = self.weather.day_look() {
            for l in [day.sun, day.moon].into_iter().filter(|l| l.strength > 0.0) {
                add(Light::directional(l.dir).color(l.color).intensity(l.strength).shadow(crate::types::Shadow::Soft(8.0)));
            }
        }
        for (_, light) in self.lights.iter() {
            add(*light);
        }
        self.fx.each_light(&mut add);
        sum
    }

    /// As `light_at`, also including glowing tilemap sprites looked up via `tile_glow` and
    /// keyed by `glow_generation` (for `Renderer` / `Atlas` callers).
    #[cfg(feature = "sim-world")]
    #[doc(hidden)]
    pub fn light_at_with_tile_glow(
        &self,
        at: Vec2,
        glow_generation: u64,
        tile_glow: impl Fn(u32) -> Option<(Glow, Vec2)>,
    ) -> Color {
        let mut sum = self.ambient;
        let mut add = |light: Light| {
            let c = self.reach(&light, at);
            (sum.r, sum.g, sum.b) = (sum.r + c.r, sum.g + c.g, sum.b + c.b);
        };
        #[cfg(feature = "sim-weather")]
        if let Some(day) = self.weather.day_look() {
            for l in [day.sun, day.moon].into_iter().filter(|l| l.strength > 0.0) {
                add(Light::directional(l.dir).color(l.color).intensity(l.strength).shadow(Shadow::Soft(8.0)));
            }
        }
        for (_, light) in self.lights.iter() {
            add(*light);
        }
        #[cfg(feature = "sim-actors")]
        self.actors.each_light(&mut add);
        self.fx.each_light(&mut add);
        self.world.each_map_light(&mut add);
        let glow = self.world.glow_at_with(at, self.gi_strength, self.emissive_scale, glow_generation, tile_glow);
        (sum.r, sum.g, sum.b) = (sum.r + glow.r, sum.g + glow.g, sum.b + glow.b);
        sum
    }

    /// What one light gives the point `at`.
    #[inline]
    fn reach(&self, light: &Light, at: Vec2) -> Color {
        #[cfg(feature = "sim-world")]
        let seen = |to: Vec2| if light.shadow == Shadow::None { [1.0; 3] } else { self.world.transmittance_between(at, to) };
        #[cfg(not(feature = "sim-world"))]
        let seen = |_to: Vec2| [1.0; 3];
        let mut tint = [1.0f32; 3];
        let k = match light.kind {
            LightKind::Directional { dir } => {
                #[cfg(feature = "sim-world")]
                {
                    let toward = -dir.normalize_or(Vec2::Y);
                    if light.shadow != Shadow::None {
                        tint = self.world.transmittance_ahead(at, toward, SKY_SHADOW_REACH);
                        if tint == [0.0; 3] {
                            return Color::BLACK;
                        }
                    }
                }
                #[cfg(not(feature = "sim-world"))]
                let _ = dir;
                1.0
            }
            LightKind::Point | LightKind::Spot { .. } => {
                let to = light.pos - at;
                let d = to.length();
                if d >= light.radius {
                    return Color::BLACK;
                }
                let q = d / light.radius;
                let mut att = (1.0 - q * q) * (1.0 - q * q);
                if let LightKind::Spot { dir, half_angle, edge } = light.kind {
                    let [outer, inner] = spot_cone(half_angle, edge);
                    let along = (-to / d.max(0.001)).dot(dir.normalize_or_zero());
                    att *= if inner > outer { smoothstep(outer, inner, along) } else { (along >= outer) as u8 as f32 };
                }
                if att <= 0.0 {
                    return Color::BLACK;
                }
                tint = seen(light.pos);
                if tint == [0.0; 3] {
                    return Color::BLACK;
                }
                att
            }
        };
        let c = light.color.scale(light.intensity * k);
        if tint == [1.0; 3] { c } else { Color::linear(c.r * tint[0], c.g * tint[1], c.b * tint[2]) }
    }
}

/// As WGSL's `smoothstep`.
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_handle_changes_nothing() {
        let mut lights = Lights::default();
        let a = lights.place(Light::point(Vec2::ZERO, 10.0)).unwrap();
        assert!(lights.remove(a));
        let b = lights.place(Light::point(Vec2::ONE, 20.0)).unwrap();
        assert_ne!(a, b, "the slot is reused under a new generation");
        assert!(!lights.move_to(a, Vec2::splat(5.0)) && !lights.set(a, Light::point(Vec2::ZERO, 1.0)) && !lights.remove(a));
        assert_eq!(lights.get(b).unwrap().pos, Vec2::ONE);
        assert_eq!(LightId::from_number(b.to_number()), b);
    }

    #[test]
    fn the_pool_holds_256() {
        let mut lights = Lights::default();
        for _ in 0..MAX_PLACED_LIGHTS {
            assert!(lights.place(Light::point(Vec2::ZERO, 1.0)).is_some());
        }
        assert!(lights.place(Light::point(Vec2::ZERO, 1.0)).is_none());
        assert_eq!(lights.len(), MAX_PLACED_LIGHTS);
        lights.clear();
        assert!(lights.is_empty() && lights.place(Light::point(Vec2::ZERO, 1.0)).is_some());
    }
}
