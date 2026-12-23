//! Materials that move (SPEC.md section 13.3): a cellular simulation on the terrain's own
//! pixels, on the CPU, once a tick. Every terrain pixel is made of something, and what a
//! material does is a row of plain data in the terrain's material table: its phase
//! (static, powder, liquid or gas), its density, its hardness, how well it carries heat
//! and how it burns and changes with heat. Sixteen rows are built in. Rock stays where it
//! is. Sand is a powder: it falls and piles, and turns to glass in great heat. Water is a
//! liquid: it falls, spreads and finds its level, boils to steam and freezes to ice. Wood
//! and grass stay where they are and burn: a flame keeps itself hot and heats what is
//! round it, and what burns catches when its heat reaches the heat at which it catches.
//! Bedrock is rock that cannot be dug. Smoke and steam are gases. Lava glows, flows and
//! crusts to rock; metal glows with heat. Dirt soaks up water and turns to mud, a powder
//! that slumps, which dries back to dirt. A game adds rows of its
//! own with `Terrain::define_material`, and they move, burn and change by the same rules.
//! A pixel that moves takes its heat with it.
//!
//! Only the parts of the terrain where something changed are looked at: the grid is
//! divided into regions of 16 by 16 pixels, and a region is looked at in a step only if
//! a pixel in it or next to it changed in the step before, or, once the terrain has held
//! water, a pixel as far along its row as water looks. Of those, only the regions that
//! hold something that can move. A terrain with nothing moving in it costs nothing.
//!
//! The simulation is deterministic: the same terrain at the same tick always moves the
//! same way, whichever regions happen to be awake. Every move goes through the terrain's
//! edit log, so a rewind undoes it.

use super::current::{Current, CurrentSim};
use super::events::{MaterialEvent, MaterialEvents};
use super::fields::{Field, Fields, MAX_HEAT_FLOW};
use super::pixel_grid::{DirtyArea, PixelGrid};
use super::thrown::{Thrown, ThrownSim};
use crate::view::View;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "save")]
use std::sync::{Mutex, OnceLock};

/// Saved per-material [`LiquidSurface`] parameters in a **World Save**.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiquidSurfaceSave {
    pub idle_amp: f32,
    pub idle_speed: f32,
    pub wind_scale: f32,
    pub impulse_scale: f32,
    pub impulse_speed: f32,
    pub impulse_damping: f32,
    pub meniscus: f32,
    pub gloss: f32,
    pub shimmer: f32,
    pub depth_tint: f32,
    pub fizz: f32,
    pub emissive_crest: f32,
}

#[cfg(feature = "save")]
impl LiquidSurfaceSave {
    /// Validates that every saved surface parameter is finite and non-negative.
    pub fn check_save(&self) -> Result<(), String> {
        let fields = [
            ("idle_amp", self.idle_amp),
            ("idle_speed", self.idle_speed),
            ("wind_scale", self.wind_scale),
            ("impulse_scale", self.impulse_scale),
            ("impulse_speed", self.impulse_speed),
            ("impulse_damping", self.impulse_damping),
            ("meniscus", self.meniscus),
            ("gloss", self.gloss),
            ("shimmer", self.shimmer),
            ("depth_tint", self.depth_tint),
            ("fizz", self.fizz),
            ("emissive_crest", self.emissive_crest),
        ];
        for (name, val) in fields {
            if !val.is_finite() || val < 0.0 {
                return Err(format!("world save has invalid liquid_surface.{name} ({val})"));
            }
        }
        Ok(())
    }
}

/// Per-material surface motion and visual character for a **Terrain Liquid**
/// (`MaterialDef::liquid_surface`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LiquidSurface {
    /// Idle vertical swell amplitude in pixels.
    pub idle_amp: f32,
    /// Idle wave temporal speed multiplier.
    pub idle_speed: f32,
    /// Wind chop responsiveness multiplier.
    pub wind_scale: f32,
    /// Reactive **Wave Impulse** amplitude multiplier.
    pub impulse_scale: f32,
    /// Reactive **Wave Impulse** propagation speed multiplier.
    pub impulse_speed: f32,
    /// Reactive **Wave Impulse** decay multiplier (higher damps faster).
    pub impulse_damping: f32,
    /// Bright waterline meniscus glint strength (`0.0` for Lava: no white foam).
    pub meniscus: f32,
    /// G-buffer specular gloss strength in `0.0..=1.0` (`0.0` for glowing Lava).
    pub gloss: f32,
    /// Interior depth/caustic shimmer strength.
    pub shimmer: f32,
    /// Depth darkening strength.
    pub depth_tint: f32,
    /// Surface effervescence/bubble pop strength (non-zero on Acid).
    pub fizz: f32,
    /// Warm glowing crest/crust modulation strength (non-zero on Lava/BurningOil).
    pub emissive_crest: f32,
}

impl LiquidSurface {
    /// Built-in profile for [`Material::Water`]: lively `±1 px` swell, responsive wind,
    /// fast travelling impulses, cool broken meniscus glints, moderate specular gloss,
    /// and subtle interior depth darkening and caustic shimmer.
    pub const WATER: LiquidSurface = LiquidSurface {
        idle_amp: 1.0,
        idle_speed: 1.0,
        wind_scale: 1.0,
        impulse_scale: 1.0,
        impulse_speed: 1.0,
        impulse_damping: 1.0,
        meniscus: 1.0,
        gloss: 0.68,
        shimmer: 0.14,
        depth_tint: 0.20,
        fizz: 0.0,
        emissive_crest: 0.0,
    };

    /// Built-in profile for [`Material::Lava`]: slow heavy viscous heave, heavily damped
    /// slow impulses, warm glowing emissive crest/crust modulation, and zero white foam.
    pub const LAVA: LiquidSurface = LiquidSurface {
        idle_amp: 0.65,
        idle_speed: 0.35,
        wind_scale: 0.15,
        impulse_scale: 0.55,
        impulse_speed: 0.45,
        impulse_damping: 2.2,
        meniscus: 0.0,
        gloss: 0.0,
        shimmer: 0.12,
        depth_tint: 0.08,
        fizz: 0.0,
        emissive_crest: 0.38,
    };

    /// Built-in profile for [`Material::Oil`]: slow damped viscous waves and a dark slick
    /// high-gloss specular meniscus that catches dynamic lights.
    pub const OIL: LiquidSurface = LiquidSurface {
        idle_amp: 0.70,
        idle_speed: 0.50,
        wind_scale: 0.40,
        impulse_scale: 0.70,
        impulse_speed: 0.65,
        impulse_damping: 1.6,
        meniscus: 0.22,
        gloss: 0.92,
        shimmer: 0.05,
        depth_tint: 0.24,
        fizz: 0.0,
        emissive_crest: 0.0,
    };

    /// Built-in profile for [`Material::BurningOil`]: viscous oil motion with warm
    /// glowing crest modulation and no white foam.
    pub const BURNING_OIL: LiquidSurface = LiquidSurface {
        idle_amp: 0.75,
        idle_speed: 0.65,
        wind_scale: 0.50,
        impulse_scale: 0.75,
        impulse_speed: 0.70,
        impulse_damping: 1.5,
        meniscus: 0.0,
        gloss: 0.15,
        shimmer: 0.10,
        depth_tint: 0.12,
        fizz: 0.0,
        emissive_crest: 0.42,
    };

    /// Built-in profile for [`Material::Acid`]: lively ripples, bright meniscus, and
    /// animated effervescent bubble/fizz pops near the surface.
    pub const ACID: LiquidSurface = LiquidSurface {
        idle_amp: 1.0,
        idle_speed: 1.15,
        wind_scale: 0.95,
        impulse_scale: 1.0,
        impulse_speed: 1.05,
        impulse_damping: 0.95,
        meniscus: 0.85,
        gloss: 0.45,
        shimmer: 0.16,
        depth_tint: 0.16,
        fizz: 0.85,
        emissive_crest: 0.10,
    };

    /// Derives a sensible liquid surface profile automatically from viscosity (`drag`)
    /// and self-emission (`glow`): higher `drag` yields slower, heavier, more damped
    /// waves; higher `glow` suppresses white foam/gloss in favour of warm emissive crests.
    pub fn from_material(drag: f32, glow: f32) -> LiquidSurface {
        let d = if drag.is_finite() { drag.clamp(0.0, 1.0) } else { 0.12 };
        let g = if glow.is_finite() { glow.clamp(0.0, 1.0) } else { 0.0 };
        let glow_supp = (1.0 - g * 2.0).clamp(0.0, 1.0);
        LiquidSurface {
            idle_amp: (1.06 - 0.60 * d).clamp(0.35, 1.15),
            idle_speed: (1.12 - 0.95 * d).clamp(0.20, 1.20),
            wind_scale: (1.14 - 1.25 * d).clamp(0.10, 1.20),
            impulse_scale: (1.08 - 0.70 * d).clamp(0.35, 1.15),
            impulse_speed: (1.12 - 0.95 * d).clamp(0.25, 1.20),
            impulse_damping: (0.78 + 2.20 * d).clamp(0.75, 3.20),
            meniscus: (1.0 - 0.65 * d).clamp(0.20, 1.0) * glow_supp,
            gloss: (0.65 + 0.25 * d).clamp(0.0, 0.95) * glow_supp,
            shimmer: (0.14 - 0.06 * d).clamp(0.04, 0.16),
            depth_tint: (0.20 * (1.0 - 0.60 * g)).clamp(0.05, 0.25),
            fizz: 0.0,
            emissive_crest: (g * 0.45).clamp(0.0, 0.55),
        }
    }

    /// Captures this profile for a **World Save**.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> LiquidSurfaceSave {
        LiquidSurfaceSave {
            idle_amp: self.idle_amp,
            idle_speed: self.idle_speed,
            wind_scale: self.wind_scale,
            impulse_scale: self.impulse_scale,
            impulse_speed: self.impulse_speed,
            impulse_damping: self.impulse_damping,
            meniscus: self.meniscus,
            gloss: self.gloss,
            shimmer: self.shimmer,
            depth_tint: self.depth_tint,
            fizz: self.fizz,
            emissive_crest: self.emissive_crest,
        }
    }

    /// Reconstructs a profile from a **World Save**.
    #[cfg(feature = "save")]
    pub fn from_save(s: &LiquidSurfaceSave) -> LiquidSurface {
        LiquidSurface {
            idle_amp: s.idle_amp,
            idle_speed: s.idle_speed,
            wind_scale: s.wind_scale,
            impulse_scale: s.impulse_scale,
            impulse_speed: s.impulse_speed,
            impulse_damping: s.impulse_damping,
            meniscus: s.meniscus,
            gloss: s.gloss,
            shimmer: s.shimmer,
            depth_tint: s.depth_tint,
            fizz: s.fizz,
            emissive_crest: s.emissive_crest,
        }
    }

    #[inline]
    fn sanitize(v: f32) -> f32 {
        if v.is_finite() { v.max(0.0) } else { 0.0 }
    }

    fn pack_gpu(self) -> ([f32; 4], [f32; 4], [f32; 4]) {
        (
            [Self::sanitize(self.idle_amp), Self::sanitize(self.idle_speed), Self::sanitize(self.wind_scale), Self::sanitize(self.impulse_scale)],
            [Self::sanitize(self.impulse_speed), Self::sanitize(self.impulse_damping), Self::sanitize(self.meniscus), Self::sanitize(self.gloss).min(1.0)],
            [Self::sanitize(self.shimmer), Self::sanitize(self.depth_tint).min(1.0), Self::sanitize(self.fizz), Self::sanitize(self.emissive_crest)],
        )
    }
}

impl Default for LiquidSurface {
    fn default() -> Self {
        Self::WATER
    }
}

/// Packed GPU uniform buffer for `@group(1) @binding(4)` in `shaders/terrain.wgsl`:
/// `see_through` (`32 * vec4f`, 512 B) plus three `64 * vec4f` arrays encoding each
/// material's [`LiquidSurface`] profile (`192 * vec4f`, 3072 B), then `light_absorb` and
/// `flame` (`64 * vec4f`, 1024 B each; 5632 B total).
#[doc(hidden)]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct TerrainMaterialsUniform {
    pub see_through: [[f32; 4]; Material::MAX / 2],
    /// `(idle_amp, idle_speed, wind_scale, impulse_scale)` per material ID `0..64`.
    pub liquid_a: [[f32; 4]; Material::MAX],
    /// `(impulse_speed, impulse_damping, meniscus, gloss)` per material ID `0..64`.
    pub liquid_b: [[f32; 4]; Material::MAX],
    /// `(shimmer, depth_tint, fizz, emissive_crest)` per material ID `0..64`.
    pub liquid_c: [[f32; 4]; Material::MAX],
    pub light_absorb: [[f32; 4]; Material::MAX],
    pub flame: [[f32; 4]; Material::MAX],
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PhaseSave {
    Static,
    Powder,
    Liquid,
    Gas,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialDefSave {
    pub name: String,
    pub phase: PhaseSave,
    pub density: u8,
    pub drag: f32,
    pub hardness: u8,
    pub opacity: f32,
    pub fade: f32,
    pub heat_flow: u8,
    pub ignite_at: u8,
    pub burns_as: u8,
    pub burn_heat: u8,
    pub burn: f32,
    pub hot_at: u8,
    pub hot_to: u8,
    pub cold_at: u8,
    pub cold_to: u8,
    pub colour: [u8; 3],
    pub heat: u8,
    pub cooling: u8,
    pub glow: f32,
    pub glow_at: u8,
    pub absorbs: u8,
    pub wet_to: u8,
    pub dry_to: u8,
    pub conducts: u8,
    pub grows: u8,
    pub doused: bool,
    pub blast: f32,
    pub stands: u8,
    /// `MaterialDef::anchor`, written only where it differs from the row's default: the
    /// built-in row's value, or false for a game's own row. `None` is that default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<bool>,
    /// `MaterialDef::liquid_surface`, written only where it differs from the row's default:
    /// the built-in row's profile, or `None` for a game's own row. `None` is that default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_surface: Option<LiquidSurfaceSave>,
    /// `MaterialDef::light_absorb`, written only where it differs from the row's default:
    /// the built-in row's value, or no absorption for a game's own row. A save made before
    /// the field existed holds none, and its rows take that default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_absorb: Option<[f32; 3]>,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReactionSave {
    pub a: u8,
    pub b: u8,
    pub chance: f32,
    pub a_becomes: Option<u8>,
    pub b_becomes: Option<u8>,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FireSave {
    pub colours: [[u8; 3]; 3],
    pub glow: f32,
    pub char: [u8; 3],
    pub sparks: f32,
    pub spark_kind: u8,
    pub spark_rise: f32,
    pub spark_life: f32,
    pub smoke: f32,
    pub smoke_colour: [u8; 3],
    pub needs_air: bool,
    pub smother: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_smoke: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_heat: Option<f32>,
}

/// What a terrain pixel is made of: a row of the terrain's material table. The twenty-two
/// built in are named below; a game makes more with `Terrain::define_material`.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Default)]
pub struct Material(u8);

#[allow(non_upper_case_globals)]
impl Material {
    /// Stays where it is. What `generate` and `paint_circle` make.
    pub const Rock: Material = Material(0);
    /// A powder: falls, and slides off slopes steeper than one in one, so it settles in
    /// piles. It sinks in water, which is lighter.
    pub const Sand: Material = Material(1);
    /// A liquid: falls, and where it cannot, goes to the nearest place along its row where
    /// it can fall further, so that it comes to rest with a level surface. Water with
    /// water standing on it is pushed sideways into any room beside it, further the deeper
    /// the water, so it runs out through a gap. It never moves up: it has no pressure, and
    /// two pools joined below their surfaces do not come to one level. It is not solid:
    /// actors move through it, and it casts no shadow.
    pub const Water: Material = Material(2);
    /// Stays where it is, like rock, and burns: it catches at a heat of 48 (about 350 °C),
    /// slowly, and burns as `Fire`.
    pub const Wood: Material = Material(3);
    /// Burning wood. It keeps itself at a heat of 100 and heats what is round it, so the
    /// wood next to it catches; it glows, and after a while is burnt away and leaves
    /// nothing. Water next to it puts it out, and leaves char, which is rock. It is solid
    /// while it burns.
    pub const Fire: Material = Material(4);
    /// Rock that cannot be dug: `carve_circle` leaves it, and `loosen_circle` does not
    /// turn it into sand. It is for the ground under materials that move, where a level's
    /// floor is made of tiles: sand and water do not see tiles. It is an anchor
    /// (`MaterialDef::anchor`): terrain that touches it never falls as a Fragment.
    pub const Bedrock: Material = Material(5);
    /// A light gas: rises, spreads under a ceiling and out of any gap, and thins away.
    /// Fire makes it when `fire.smoke` is above 0. It is not air: fire that needs air
    /// goes out in it.
    pub const Smoke: Material = Material(6);
    /// A lighter gas than smoke, white and faint. Boiling water makes it, at a heat of 18
    /// (about 100 °C); it rises, and below 18 it condenses back into water.
    pub const Steam: Material = Material(7);
    /// Stays where it is, and burns: it catches at a low heat, 33 (about 230 °C), heats
    /// through at once, and burns fast as `BurningGrass`. A flame touching a field of it
    /// races across.
    pub const Grass: Material = Material(8);
    /// Burning grass: like `Fire`, a little cooler, and burnt away in a few steps.
    pub const BurningGrass: Material = Material(9);
    /// Frozen water: stays where it is. It is made at a heat of 3 (about -16 °C), and still
    /// water at or below 4 freezes into it from its surface. It melts at 7, not just above
    /// 5 (0 °C): nothing here takes up the heat that melting takes, and the gap keeps new
    /// ice from melting again in the warmth of the water beside it.
    pub const Ice: Material = Material(10);
    /// What sand becomes above a heat of 215 (about 1,700 °C). It stays where it is.
    pub const Glass: Material = Material(11);
    /// A heavy liquid made at a heat of 150 (about 1,150 °C). It glows, flows and sinks
    /// through water. It carries heat poorly (4), so a pool cools at its edges first: below
    /// 110 a pixel of it becomes rock, and the crust keeps the middle molten for a long
    /// while. It boils water and sets light to what burns, across a gap of a pixel too.
    pub const Lava: Material = Material(12);
    /// Stays where it is. It carries heat as well as anything can (`MAX_HEAT_FLOW`) and
    /// does not burn, and from a heat of 70 (about 520 °C) it glows, the more the hotter.
    pub const Metal: Material = Material(13);
    /// Stays where it is, soft to dig. It soaks up water: water above it is drunk, and
    /// the wet spreads through dirt, down faster than sideways. More than half soaked, it
    /// turns to mud.
    pub const Dirt: Material = Material(14);
    /// Soaked dirt: a powder that slumps and piles. As it dries, below an eighth soaked,
    /// it turns back to dirt.
    pub const Mud: Material = Material(15);
    /// A liquid lighter than water, so it floats on it, that catches at a low heat (30)
    /// and burns as `BurningOil`.
    pub const Oil: Material = Material(16);
    /// Burning oil: a flame that is a liquid. It glows, burns on the surface of water,
    /// and water does not put it out: water poured on it sinks under it.
    pub const BurningOil: Material = Material(17);
    /// A liquid that eats rock, dirt, sand, mud and wood, the softer the faster, giving off
    /// fumes and being used up. It leaves glass, metal and bedrock alone.
    pub const Acid: Material = Material(18);
    /// A heavy gas that acid gives off: it sinks, pools and thins away.
    pub const Fumes: Material = Material(19);
    /// A powder that explodes when it catches: the blast throws what is round it and heats
    /// the powder beside it, which goes off in turn, so a trail of it burns as a chain of
    /// blasts.
    pub const Powder: Material = Material(20);
    /// A light powder that piles twice as steep as sand (`MaterialDef::stands` 2) and
    /// melts to water at a heat of 6 (about 8 °C): by a torch, a fire, lava, or rain
    /// that is not cold enough to fall as snow. It is made at the ambient heat. Snowfall
    /// makes it, and the wind blows it about where it lies open to the sky (SPEC 15.5).
    /// It floats on water, which is heavier, and is soft to dig.
    pub const Snow: Material = Material(21);

    /// The most materials a terrain's table can hold, the twenty-two built in included.
    pub const MAX: usize = 64;

    /// The material's row in the table, as stored in each pixel.
    pub fn id(self) -> u8 {
        self.0
    }

    /// The built-in material called `name` (`"Sand"`, `"BurningGrass"`), whatever the case of
    /// its letters; `None` for any other name, a game's own materials included.
    pub fn named(name: &str) -> Option<Material> {
        BUILT_IN.iter().position(|def| def.name.eq_ignore_ascii_case(name.trim())).map(|row| Material(row as u8))
    }
}

impl std::fmt::Debug for Material {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match BUILT_IN.get(self.0 as usize) {
            Some(def) => f.write_str(def.name),
            None => write!(f, "Material({})", self.0),
        }
    }
}

/// How a material moves.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Stays where it is, like rock.
    Static,
    /// Falls, and slides off slopes steeper than one in one, like sand. It moves into
    /// empty space and into a lighter liquid, which takes its place.
    Powder,
    /// Falls, flows and finds its level, like water. It moves into empty space and into a
    /// lighter liquid: a heavier liquid sinks through a lighter one, which then floats on
    /// it. It is drawn, but nothing collides with it and it casts no shadow.
    Liquid,
    /// Moves like a loose cloud. A gas lighter than air (`MaterialDef::AIR`) rises: up,
    /// up to a side, or along its row, and through anything heavier that is not solid,
    /// so it bubbles up through water. A heavier gas sinks the same way, and pools. It
    /// thins away with the chance `fade` each step. Like a liquid, it is drawn and
    /// nothing collides with it; it is drawn dithered, on as many pixels as its opacity.
    Gas,
}

/// One row of the material table: what a material is and how it moves.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MaterialDef {
    /// For debugging output.
    pub name: &'static str,
    pub phase: Phase,
    /// Who sinks through whom. A powder or liquid moves into a liquid whose density is
    /// lower, and the two change places. Equal densities do not mix.
    pub density: u8,
    /// For a liquid: how thick it is. An actor in it loses this share of its velocity each
    /// tick, in proportion to the share of its box the liquid fills, so a box in two liquids
    /// is slowed by each. Water is 0.12, oil 0.25, lava 0.45; `MaterialDef::new` gives a
    /// liquid 0.12. 0 for anything else, which never slows an actor. The table keeps it
    /// between 0 and 1: more than 1 would turn an actor's speed round.
    pub drag: f32,
    /// How hard it is to dig. 255 cannot be dug at all: `carve_circle` leaves it.
    pub hardness: u8,
    /// For a liquid: how much its own colour covers the back wall behind it, 0 to 1. Water
    /// is 0.65, so 35% of the wall shows through. For a gas: the share of its pixels on
    /// which its colour is drawn, in an ordered dither. Solids cover it completely
    /// whatever this says.
    pub opacity: f32,
    /// For a gas: the chance, each step, that a pixel of it vanishes. 0 for anything else.
    pub fade: f32,
    /// How well it carries heat: how many 1024ths of the difference in heat pass between a
    /// pixel of it and a neighbour each tick, the smaller of the two materials' counting.
    /// At most `MAX_HEAT_FLOW` (255), which suits a metal. Empty air is 1, rock 24, water 40.
    pub heat_flow: u8,
    /// The heat at which it catches fire, in the scale of `Field::Heat`: wood 48, grass 33.
    /// 0, the default, never catches.
    pub ignite_at: u8,
    /// What it becomes when it catches: a flame, a material whose `burn_heat` is above 0.
    /// `Fire` by default. It must be in the table by the time anything catches.
    pub burns_as: Material,
    /// Above 0, it is a flame: a burning pixel that keeps itself at this heat, heats what
    /// is round it, glows and gives off sparks and smoke as `Terrain::fire` says, goes out
    /// in water, and stays where it is whatever its phase. `Fire` is 100.
    pub burn_heat: u8,
    /// For a flame: the chance, in one step, that a pixel of it is burnt away. `Fire` is
    /// 0.02, so a pixel burns for 50 steps on average, a little under a second.
    pub burn: f32,
    /// At this heat or above it becomes `hot_to`: water boils to steam at 18, ice melts to
    /// water at 7, sand turns to glass at 215. 0, the default, never. Catching fire, when
    /// it also could, comes first.
    pub hot_at: u8,
    pub hot_to: Material,
    /// At this heat or below it becomes `cold_to`: steam condenses at 17, water freezes at
    /// 4. 0, the default, never. A liquid changes only where the pixel above it is not of
    /// the same liquid, so a pool freezes from its surface down.
    pub cold_at: u8,
    pub cold_to: Material,
    /// The colour a pixel takes when it becomes this material by a change of heat, or as
    /// what is left of water that put out a fire. A game's own terrain keeps the colours
    /// it was made with.
    pub colour: [u8; 3],
    /// The heat a pixel of it is made at by `generate_materials` and `paint_material`: ice
    /// 3, steam 24, lava 150. 0, the default, is the ambient heat.
    pub heat: u8,
    /// How many 1024ths of its difference from the ambient heat a pixel of it loses each
    /// tick by itself, besides what it passes to its neighbours: a gas everywhere, as it
    /// mixes with the air, and anything else only where it touches empty space, so ground
    /// deep down keeps its heat but for what it passes on. `MaterialDef::new` gives a gas
    /// 8, as for empty air, and anything else 2.
    pub cooling: u8,
    /// A glow of its own, 0 to 1. A liquid glows by it wherever it is (lava 0.8); a solid
    /// pixel the engine makes of it, by a change of heat, glows by it too. The pixels a
    /// game makes glow by the fourth byte it gives them, as always.
    pub glow: f32,
    /// Above 0, a solid of it glows with heat: not at all below this heat, and more the
    /// hotter, fully at 255. Metal is 70.
    pub glow_at: u8,
    /// Above 0, it soaks up water: water lying on it is drunk, a pixel of water filling it,
    /// and its wet (`Field::Moisture`) spreads to its neighbours that soak too, this many
    /// 1024ths of the difference a tick, more downward, and dries where it touches empty
    /// space, faster when hot. While wet it cannot grow hotter than boiling (18): the heat
    /// dries it first, and gives off steam. Dirt and mud 64, grass 32, wood 16.
    pub absorbs: u8,
    /// What it becomes when more than half soaked (dirt becomes mud). `Rock`, the default,
    /// with `absorbs` above 0, means it stays itself.
    pub wet_to: Material,
    /// What it becomes when it has dried to below an eighth soaked (mud becomes dirt).
    /// `Rock`, the default, means it stays itself.
    pub dry_to: Material,
    /// How well it carries current, 0 to 255: the share, in 256ths, of a discharge's
    /// strength that goes on past each pixel of it. Water and metal 255, lava 160, and 0,
    /// the default, not at all. Anything wet carries it too, by how wet it is, up to 200.
    pub conducts: u8,
    /// What grows on it: a pixel of it with empty space above and some wet in it turns
    /// into this, now and then, and sooner beside a pixel of it already grown. Dirt grows
    /// grass. `Rock`, the default, means nothing grows on it.
    pub grows: Material,
    /// For a flame: does water beside it put it out? True by default; false for burning
    /// oil, which water sinks under.
    pub doused: bool,
    /// Above 0, it explodes when it catches, instead of burning: a blast of this radius,
    /// in pixels, that throws what it carves and heats what is round it (`Terrain::explode`).
    /// Powder is 2.5. 0, the default, never.
    pub blast: f32,
    /// For a powder: how many pixels higher than the column beside it a column of it
    /// stands before its top pixel slides off: 1, the default, piles it one in one, as
    /// sand; snow is 2, and piles two in one. A top pixel open on both sides, a spike,
    /// slides as sand does whatever this says. 0 counts as 1.
    pub stands: u8,
    /// It holds the terrain that touches it: with `Terrain::set_fragments` on, a piece
    /// of terrain connected to a pixel of it never falls. False by default; true for
    /// `Bedrock`.
    pub anchor: bool,
    /// Optional per-material surface motion and shading profile for a `Phase::Liquid`.
    /// When `None`, [`MaterialDef::effective_liquid_surface`] derives defaults
    /// automatically from [`MaterialDef::drag`] and [`MaterialDef::glow`].
    pub liquid_surface: Option<LiquidSurface>,
    /// For a liquid: the share of each channel of light, red, green and blue, that a pixel
    /// of it takes away from light passing through. Light that crosses `n` pixels keeps
    /// `(1 - a)^n` of the channel. The table keeps it between 0 and 0.99, and ignores it for
    /// anything that is not a liquid.
    pub light_absorb: [f32; 3],
}

impl MaterialDef {
    /// The density of air. A gas lighter than this rises; a heavier one sinks.
    pub const AIR: u8 = 30;

    /// A material of ordinary hardness, which hides the wall behind it as water does if
    /// it is a liquid, and is drawn on half its pixels if it is a gas. Nothing fades.
    pub const fn new(name: &'static str, phase: Phase, density: u8) -> MaterialDef {
        let opacity = match phase {
            Phase::Liquid => 0.65,
            Phase::Gas => 0.5,
            _ => 1.0,
        };
        let heat_flow = match phase {
            Phase::Static => 24,
            Phase::Powder => 12,
            Phase::Liquid => 40,
            Phase::Gas => 2,
        };
        MaterialDef {
            name,
            phase,
            density,
            drag: match phase {
                Phase::Liquid => 0.12,
                _ => 0.0,
            },
            hardness: 100,
            opacity,
            fade: 0.0,
            heat_flow,
            ignite_at: 0,
            burns_as: Material::Fire,
            burn_heat: 0,
            burn: 0.0,
            hot_at: 0,
            hot_to: Material::Rock,
            cold_at: 0,
            cold_to: Material::Rock,
            colour: [128, 128, 128],
            heat: 0,
            cooling: match phase {
                Phase::Gas => 8,
                _ => 2,
            },
            glow: 0.0,
            glow_at: 0,
            absorbs: 0,
            wet_to: Material::Rock,
            dry_to: Material::Rock,
            conducts: 0,
            grows: Material::Rock,
            doused: true,
            blast: 0.0,
            stands: 1,
            anchor: false,
            liquid_surface: None,
            light_absorb: [0.0; 3],
        }
    }

    /// The built-in rows, which differ from `new` in a few numbers each.
    const fn row(name: &'static str, phase: Phase, density: u8, hardness: u8, opacity: f32, fade: f32, heat_flow: u8) -> MaterialDef {
        MaterialDef { hardness, opacity, fade, heat_flow, ..MaterialDef::new(name, phase, density) }
    }

    /// This row with its drag held to 0 to 1 (NaN becomes 0).
    fn bounded(self) -> MaterialDef {
        let tidy = |a: f32| if a.is_nan() { 0.0 } else { a.clamp(0.0, MAX_LIGHT_ABSORB) };
        MaterialDef { drag: self.drag.max(0.0).min(1.0), light_absorb: self.light_absorb.map(tidy), ..self }
    }

    const fn thick(self, drag: f32) -> MaterialDef {
        MaterialDef { drag, ..self }
    }

    const fn burns(self, ignite_at: u8, burns_as: Material) -> MaterialDef {
        MaterialDef { ignite_at, burns_as, ..self }
    }

    const fn flame(self, burn_heat: u8, burn: f32) -> MaterialDef {
        MaterialDef { burn_heat, burn, ..self }
    }

    const fn hot(self, hot_at: u8, hot_to: Material) -> MaterialDef {
        MaterialDef { hot_at, hot_to, ..self }
    }

    const fn cold(self, cold_at: u8, cold_to: Material) -> MaterialDef {
        MaterialDef { cold_at, cold_to, ..self }
    }

    const fn looks(self, colour: [u8; 3], heat: u8) -> MaterialDef {
        MaterialDef { colour, heat, ..self }
    }

    const fn soaks(self, absorbs: u8, wet_to: Material, dry_to: Material) -> MaterialDef {
        MaterialDef { absorbs, wet_to, dry_to, ..self }
    }

    const fn sprouts(self, grows: Material) -> MaterialDef {
        MaterialDef { grows, ..self }
    }

    const fn carries(self, conducts: u8) -> MaterialDef {
        MaterialDef { conducts, ..self }
    }

    const fn glows(self, glow: f32, glow_at: u8) -> MaterialDef {
        MaterialDef { glow, glow_at, ..self }
    }

    const fn anchors(self) -> MaterialDef {
        MaterialDef { anchor: true, ..self }
    }

    const fn dims(self, light_absorb: [f32; 3]) -> MaterialDef {
        MaterialDef { light_absorb, ..self }
    }

    /// Overrides this liquid material's surface wave and shading profile.
    pub const fn surface(self, liquid_surface: LiquidSurface) -> MaterialDef {
        MaterialDef { liquid_surface: Some(liquid_surface), ..self }
    }

    /// Returns this material's active [`LiquidSurface`] profile: the explicit
    /// [`MaterialDef::liquid_surface`] override if set, otherwise derived automatically
    /// from [`MaterialDef::drag`] and [`MaterialDef::glow`].
    pub fn effective_liquid_surface(&self) -> LiquidSurface {
        self.liquid_surface.unwrap_or_else(|| LiquidSurface::from_material(self.drag, self.glow))
    }
}

/// The rows of the built-in materials, in the order of their numbers.
const BUILT_IN: [MaterialDef; 22] = [
    MaterialDef::row("Rock", Phase::Static, 200, 100, 1.0, 0.0, 24).looks([90, 80, 70], 0),
    MaterialDef::row("Sand", Phase::Powder, 160, 20, 1.0, 0.0, 12).looks([220, 190, 110], 0).hot(215, Material::Glass),
    MaterialDef::row("Water", Phase::Liquid, 100, 0, 0.65, 0.0, 40).looks([40, 110, 220], 0).hot(18, Material::Steam).cold(4, Material::Ice).carries(255).dims([0.06, 0.03, 0.012]).surface(LiquidSurface::WATER),
    MaterialDef::row("Wood", Phase::Static, 60, 60, 1.0, 0.0, 24).looks([120, 84, 50], 0).burns(48, Material::Fire).soaks(16, Material::Rock, Material::Rock),
    MaterialDef::row("Fire", Phase::Static, 60, 60, 1.0, 0.0, 160).flame(100, 0.02),
    MaterialDef::row("Bedrock", Phase::Static, 255, 255, 1.0, 0.0, 24).looks([60, 55, 50], 0).anchors(),
    MaterialDef::row("Smoke", Phase::Gas, 20, 0, 0.5, 0.004, 2).looks([70, 66, 64], 0),
    MaterialDef::row("Steam", Phase::Gas, 10, 0, 0.35, 0.0, 2).looks([220, 225, 230], 24).cold(17, Material::Water),
    MaterialDef::row("Grass", Phase::Static, 40, 10, 1.0, 0.0, 96).looks([70, 150, 50], 0).burns(33, Material::BurningGrass).soaks(32, Material::Rock, Material::Rock),
    MaterialDef::row("BurningGrass", Phase::Static, 40, 10, 1.0, 0.0, 160).flame(90, 0.12),
    MaterialDef::row("Ice", Phase::Static, 90, 30, 1.0, 0.0, 56).looks([190, 220, 240], 3).hot(7, Material::Water),
    MaterialDef::row("Glass", Phase::Static, 180, 60, 1.0, 0.0, 24).looks([180, 220, 215], 0),
    MaterialDef::row("Lava", Phase::Liquid, 220, 50, 1.0, 0.0, 4).looks([240, 100, 30], 150).cold(110, Material::Rock).glows(0.8, 0).carries(160).thick(0.45).surface(LiquidSurface::LAVA),
    MaterialDef::row("Metal", Phase::Static, 250, 120, 1.0, 0.0, MAX_HEAT_FLOW).looks([160, 160, 170], 0).glows(0.0, 70).carries(255),
    MaterialDef::row("Dirt", Phase::Static, 150, 30, 1.0, 0.0, 16).looks([110, 80, 55], 0).soaks(64, Material::Mud, Material::Rock).sprouts(Material::Grass),
    MaterialDef::row("Mud", Phase::Powder, 170, 10, 1.0, 0.0, 24).looks([80, 58, 42], 0).soaks(64, Material::Rock, Material::Dirt),
    MaterialDef::row("Oil", Phase::Liquid, 80, 0, 0.9, 0.0, 30).looks([70, 52, 28], 0).burns(30, Material::BurningOil).thick(0.25).dims([0.08, 0.07, 0.06]).surface(LiquidSurface::OIL),
    MaterialDef { doused: false, drag: 0.25, ..MaterialDef::row("BurningOil", Phase::Liquid, 80, 0, 1.0, 0.0, 4).flame(90, 0.03).glows(0.9, 0) }.surface(LiquidSurface::BURNING_OIL),
    MaterialDef::row("Acid", Phase::Liquid, 110, 0, 0.6, 0.0, 40).looks([140, 230, 60], 0).dims([0.05, 0.012, 0.05]).surface(LiquidSurface::ACID),
    MaterialDef::row("Fumes", Phase::Gas, 40, 0, 0.45, 0.01, 2).looks([150, 190, 90], 0),
    MaterialDef { blast: 2.5, ..MaterialDef::row("Powder", Phase::Powder, 140, 20, 1.0, 0.0, 12).looks([58, 56, 62], 0).burns(30, Material::Fire) },
    MaterialDef { stands: 2, ..MaterialDef::row("Snow", Phase::Powder, 50, 5, 1.0, 0.0, 8).looks([236, 242, 250], 0).hot(6, Material::Water) },
];

/// The most of a channel of light that a pixel of liquid takes away: `light_absorb` is held
/// below 1 so that no liquid is a wall.
pub const MAX_LIGHT_ABSORB: f32 = 0.99;

/// The most reactions a terrain's table holds.
pub const MAX_REACTIONS: usize = 16;

/// A reaction: when a pixel of `a` touches a pixel of `b`, with the chance `chance` in a
/// step for each such pair, `a` becomes `a_becomes` and `b` becomes `b_becomes` (`None`
/// for empty space). It is looked for by any pixel of either that can move, so at least
/// one of the two must be a powder, a liquid or a gas; two that stay where they are never
/// react.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Reaction {
    pub a: Material,
    pub b: Material,
    pub chance: f32,
    pub a_becomes: Option<Material>,
    pub b_becomes: Option<Material>,
}

/// The built-in reactions: acid eats what is not too hard, the softer the faster, and
/// gives off fumes as it is used up.
fn acid_eats(b: Material, hardness: u8) -> Reaction {
    Reaction { a: Material::Acid, b, chance: 0.06 * (255 - hardness) as f32 / 255.0, a_becomes: Some(Material::Fumes), b_becomes: None }
}

/// How each phase is written in `MaterialTable::kinds`, for the simulation's inner loop.
pub(super) const STATIC: u8 = 0;
pub(super) const POWDER: u8 = 1;
pub(super) const FLUID: u8 = 2;
/// A gas lighter than air, which rises.
pub(super) const RISE: u8 = 3;
/// A gas heavier than air, which sinks.
const SINK: u8 = 4;
/// A flame: it burns where it is.
const FLAME: u8 = 5;

/// A terrain's materials: the built-in rows, then the game's own.
pub(crate) struct MaterialTable {
    defs: Vec<MaterialDef>,
    /// For every material number, its phase as `STATIC`, `POWDER` or `FLUID`, and its
    /// density: what the inner loop reads, laid out so that any byte is a valid index.
    kinds: [u8; 256],
    pub(super) density: [u8; 256],
    /// For every material number, its drag (`MaterialDef::drag`).
    pub(super) drag: [f32; 256],
    /// For every material number, how many pixels a column of it stands above the one
    /// beside it before it slides (`MaterialDef::stands`), at least 1.
    stands: [u8; 256],
    /// For every material number, the chance a pixel of it vanishes in a step, as a number
    /// to hold `dice` against: 0 for anything that does not fade.
    fades: [u32; 256],
    /// For every material number, how well it carries heat.
    pub(super) heat_flow: [u8; 256],
    /// For every material number, the heat at which it catches (0 for never), and the
    /// number of the flame it becomes.
    pub(super) ignite: [u8; 256],
    catches: [u8; 256],
    /// For every flame, the heat it keeps itself at, and the chance it is burnt away in a
    /// step as a number to hold `dice` against.
    pub(super) burn_heat: [u8; 256],
    burns: [u32; 256],
    /// For every material number: the lowest heat at which it changes as it warms
    /// (catching fire or `hot_at`, 0 for never), the heat at which it changes as it cools
    /// (0 for never), and whether it is a gas, which cools like air.
    pub(super) rise_at: [u8; 256],
    pub(super) fall_at: [u8; 256],
    /// For every material number: how many 1024ths of its difference from the ambient heat
    /// it loses a tick by itself, and the heat from which it glows with heat (0 for none).
    pub(super) cooling: [u8; 256],
    pub(super) glow_at: [u8; 256],
    /// For every material number, whether it is a gas, which mixes with the air and cools
    /// everywhere, not only where it touches empty space.
    pub(super) airy: [bool; 256],
    /// For every material number: how well it soaks and passes on wet (0 for not at all),
    /// and whether it turns into another when wet or when dry.
    pub(super) absorbs: [u8; 256],
    pub(super) wets: [bool; 256],
    pub(super) dries: [bool; 256],
    /// For every material number, how well it carries current.
    pub(super) conducts: [u8; 256],
    /// For every material number, what grows on it (0, rock, for nothing).
    pub(super) grows: [u8; 256],
    /// For every material number: whether water puts it out (for a flame), and whether it
    /// is stored as a liquid whatever its kind.
    pub(super) doused: [bool; 256],
    pub(super) liquid_phase: [bool; 256],
    /// For every material number, whether it is an anchor (`MaterialDef::anchor`).
    pub(super) anchors: [bool; 256],
    /// The reactions, and each one's chance as a number to hold `dice` against.
    pub(super) reactions: Vec<(Reaction, u32)>,
    /// For every material number, the heat its pixels are made at, 0 for ambient.
    made_at: [u8; 256],
    light_tau: [[f32; 3]; 256],
    light_dim_mask: u64,
    /// What the terrain shader reads: for every material number, how much of the back
    /// wall shows through it (1 minus its opacity), whether it is a liquid (1..1.49) or
    /// gas (2), and each material's packed [`LiquidSurface`] parameters.
    gpu_data: TerrainMaterialsUniform,
    /// The version of `gpu_data`, by which GPU mirrors know when to upload it.
    pub(super) see_through_gen: crate::types::Version,
}

clone_in_place!(MaterialTable { defs, kinds, density, drag, stands, fades, heat_flow, ignite, catches, burn_heat, burns, rise_at, fall_at, cooling, glow_at, airy, absorbs, wets, dries, conducts, grows, doused, liquid_phase, anchors, reactions, made_at, light_tau, light_dim_mask, gpu_data, see_through_gen });

impl MaterialTable {
    pub fn new() -> MaterialTable {
        let mut table = MaterialTable {
            defs: Vec::with_capacity(Material::MAX),
            kinds: [STATIC; 256],
            density: [0; 256],
            drag: [0.0; 256],
            stands: [1; 256],
            fades: [0; 256],
            heat_flow: [0; 256],
            ignite: [0; 256],
            catches: [0; 256],
            burn_heat: [0; 256],
            burns: [0; 256],
            rise_at: [0; 256],
            fall_at: [0; 256],
            cooling: [0; 256],
            glow_at: [0; 256],
            airy: [false; 256],
            absorbs: [0; 256],
            wets: [false; 256],
            dries: [false; 256],
            conducts: [0; 256],
            grows: [0; 256],
            doused: [false; 256],
            liquid_phase: [false; 256],
            anchors: [false; 256],
            reactions: Vec::with_capacity(MAX_REACTIONS),
            made_at: [0; 256],
            light_tau: [[0.0; 3]; 256],
            light_dim_mask: 0,
            gpu_data: TerrainMaterialsUniform::zeroed(),
            see_through_gen: Default::default(),
        };
        for def in BUILT_IN {
            table.define(def);
        }
        for (b, hardness) in [(Material::Rock, 100), (Material::Dirt, 30), (Material::Sand, 20), (Material::Mud, 10), (Material::Wood, 60)] {
            table.add_reaction(acid_eats(b, hardness));
        }
        table
    }

    pub fn define(&mut self, def: MaterialDef) -> Option<Material> {
        if self.defs.len() == Material::MAX {
            return None;
        }
        self.defs.push(def.bounded());
        self.write(self.defs.len() - 1);
        Some(Material((self.defs.len() - 1) as u8))
    }

    /// Changes the row of a material in the table. False if there is no such row.
    pub fn redefine(&mut self, material: Material, def: MaterialDef) -> bool {
        let Some(row) = self.defs.get_mut(material.0 as usize) else { return false };
        *row = def.bounded();
        self.write(material.0 as usize);
        true
    }

    /// Writes what the inner loops and the shader read for one row.
    fn write(&mut self, id: usize) {
        let def = self.defs[id];
        self.kinds[id] = match def.phase {
            _ if def.burn_heat > 0 => FLAME,
            Phase::Static => STATIC,
            Phase::Powder => POWDER,
            Phase::Liquid => FLUID,
            Phase::Gas if def.density < MaterialDef::AIR => RISE,
            Phase::Gas => SINK,
        };
        self.density[id] = def.density;
        self.drag[id] = def.drag;
        self.stands[id] = def.stands.max(1);
        self.heat_flow[id] = def.heat_flow.min(super::fields::MAX_HEAT_FLOW);
        self.ignite[id] = def.ignite_at;
        self.catches[id] = def.burns_as.0;
        self.burn_heat[id] = def.burn_heat;
        self.burns[id] = (def.burn.clamp(0.0, 1.0) * ODDS) as u32;
        let lowest = |a: u8, b: u8| if a == 0 { b } else if b == 0 { a } else { a.min(b) };
        self.rise_at[id] = lowest(def.ignite_at, def.hot_at);
        self.fall_at[id] = def.cold_at;
        // A flame keeps itself hot, and does not cool by itself.
        self.cooling[id] = if def.burn_heat > 0 { 0 } else { def.cooling };
        self.glow_at[id] = if def.phase == Phase::Static { def.glow_at } else { 0 };
        self.airy[id] = def.phase == Phase::Gas;
        self.absorbs[id] = def.absorbs;
        self.wets[id] = def.absorbs > 0 && def.wet_to != Material::Rock;
        self.dries[id] = def.absorbs > 0 && def.dry_to != Material::Rock;
        self.conducts[id] = def.conducts;
        self.grows[id] = def.grows.0;
        self.doused[id] = def.doused;
        self.liquid_phase[id] = def.phase == Phase::Liquid;
        self.anchors[id] = def.anchor;
        self.made_at[id] = def.heat;
        self.fades[id] = if def.phase == Phase::Gas { (def.fade.clamp(0.0, 1.0) * ODDS) as u32 } else { 0 };
        // A liquid's glow rides on its mark: 1 to 1.49.
        let drawn = match def.phase {
            Phase::Liquid => 1.0 + def.glow.clamp(0.0, 1.0) * 0.49,
            Phase::Gas => 2.0,
            _ => 0.0,
        };
        self.gpu_data.see_through[Material::MAX / 4 + id / 4][id % 4] = drawn;
        // Worked out in f64 so that water's 0.65 gives exactly the 0.35 the shader had.
        self.gpu_data.see_through[id / 4][id % 4] = (1.0 - def.opacity.clamp(0.0, 1.0) as f64) as f32;
        if def.phase == Phase::Liquid {
            let (a, b, c) = def.effective_liquid_surface().pack_gpu();
            self.gpu_data.liquid_a[id] = a;
            self.gpu_data.liquid_b[id] = b;
            self.gpu_data.liquid_c[id] = c;
        } else {
            self.gpu_data.liquid_a[id] = [0.0; 4];
            self.gpu_data.liquid_b[id] = [0.0; 4];
            self.gpu_data.liquid_c[id] = [0.0; 4];
        }
        let absorb = if def.phase == Phase::Liquid { def.light_absorb } else { [0.0; 3] };
        self.light_tau[id] = absorb.map(|a| -(1.0 - a).ln());
        self.light_dim_mask = self.light_tau[..self.defs.len().min(64)]
            .iter()
            .enumerate()
            .filter(|(_, t)| t.iter().any(|&c| c > 0.0))
            .fold(0, |mask, (m, _)| mask | 1 << m);
        self.gpu_data.light_absorb[id] = [absorb[0], absorb[1], absorb[2], 0.0];
        self.gpu_data.flame[id] = [(id != 0 && def.burn_heat > 0) as u8 as f32, 0.0, 0.0, 0.0];
        self.see_through_gen = crate::types::Version::next();
    }

    #[inline]
    pub(super) fn light_tau(&self, material: Material) -> [f32; 3] {
        self.light_tau[material.0 as usize]
    }

    #[inline]
    pub(super) fn light_dim_mask(&self) -> u64 {
        self.light_dim_mask
    }

    /// The bytes of a pixel that has just become this material: its row's colour, and the
    /// solidity its phase is stored with.
    pub(super) fn looks(&self, material: Material) -> [u8; 4] {
        let def = self.get(material);
        let c = def.colour;
        let glowing = (255.0 - def.glow.clamp(0.0, 1.0) * 255.0) as u8;
        [c[0], c[1], c[2], self.solidity(material, glowing)]
    }

    /// Does this material dry into another, as mud does, and so is made soaked?
    pub(super) fn made_wet(&self, material: Material) -> bool {
        self.dries[material.0 as usize]
    }

    /// The heat a pixel of this material is made at, 0 for the ambient heat.
    pub(super) fn made_at(&self, material: Material) -> u8 {
        self.made_at[material.0 as usize]
    }

    /// The material whose row is called `name`, in any case: a built-in one, or one a game
    /// defined.
    pub fn find(&self, name: &str) -> Option<Material> {
        self.defs.iter().position(|def| def.name.eq_ignore_ascii_case(name.trim())).map(|row| Material(row as u8))
    }

    /// The row of a material. A number that names no row reads as rock.
    pub fn get(&self, material: Material) -> &MaterialDef {
        self.defs.get(material.0 as usize).unwrap_or(&self.defs[0])
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Opacity and phase-mark slice of `MaterialTable::gpu_materials`: for every material,
    /// how much of the wall shows through, then whether it is a liquid or a gas. The full
    /// uniform uploaded to `terrain.wgsl` is returned by [`MaterialTable::gpu_materials`].
    pub fn see_through(&self) -> &[[f32; 4]; Material::MAX / 2] {
        &self.gpu_data.see_through
    }

    /// Packed GPU material uniform block (`see_through` + per-material [`LiquidSurface`]).
    pub fn gpu_materials(&self) -> &TerrainMaterialsUniform {
        &self.gpu_data
    }

    #[inline]
    pub(super) fn kind_of(&self, material: Material) -> u8 {
        self.kinds[material.0 as usize]
    }

    pub fn is_gas(&self, material: Material) -> bool {
        matches!(self.kinds[material.0 as usize], RISE | SINK)
    }

    pub fn is_liquid(&self, material: Material) -> bool {
        self.kinds[material.0 as usize] == FLUID
    }

    /// The solidity byte a pixel of this material is stored with, given the one asked
    /// for: a liquid's or a gas's marks it so, a burning liquid's included, and a solid's
    /// is never mistaken for one.
    pub fn solidity(&self, material: Material, asked: u8) -> u8 {
        let id = material.0 as usize;
        if matches!(self.kinds[id], FLUID | RISE | SINK) || self.liquid_phase[id] { LIQUID } else { asked.max(LIQUID + 1) }
    }

    /// Adds a reaction. False when the table holds `MAX_REACTIONS` already.
    pub fn add_reaction(&mut self, reaction: Reaction) -> bool {
        if self.reactions.len() == MAX_REACTIONS {
            return false;
        }
        self.reactions.push((reaction, (reaction.chance.clamp(0.0, 1.0) * ODDS) as u32));
        true
    }

    #[cfg(feature = "save")]
    fn built_in_defs() -> &'static [MaterialDef] {
        &BUILT_IN
    }

    #[cfg(feature = "save")]
    fn built_in_reactions() -> Vec<Reaction> {
        [(Material::Rock, 100), (Material::Dirt, 30), (Material::Sand, 20), (Material::Mud, 10), (Material::Wood, 60)]
            .into_iter()
            .map(|(b, h)| acid_eats(b, h))
            .collect()
    }

    /// Captures custom material rows, redefined built-in rows, and custom reactions for `TerrainMeta`.
    #[cfg(feature = "save")]
    pub(super) fn to_save(&self) -> (Vec<MaterialDefSave>, Vec<(u8, MaterialDefSave)>, Option<Vec<ReactionSave>>) {
        let built_in = Self::built_in_defs();
        let mut redefined_materials = Vec::new();
        for (i, (live, def)) in self.defs.iter().zip(built_in.iter()).enumerate() {
            if live != def {
                redefined_materials.push((i as u8, material_def_to(live, def.anchor, def.liquid_surface, def.light_absorb)));
            }
        }
        let custom_materials: Vec<MaterialDefSave> = self.defs[built_in.len()..].iter().map(|d| material_def_to(d, false, None, [0.0; 3])).collect();
        let live_reactions: Vec<Reaction> = self.reactions.iter().map(|&(r, _)| r).collect();
        let default_reactions = Self::built_in_reactions();
        let reactions = (live_reactions != default_reactions).then(|| {
            live_reactions
                .into_iter()
                .map(|r| ReactionSave {
                    a: r.a.id(),
                    b: r.b.id(),
                    chance: r.chance,
                    a_becomes: r.a_becomes.map(Material::id),
                    b_becomes: r.b_becomes.map(Material::id),
                })
                .collect()
        });
        (custom_materials, redefined_materials, reactions)
    }

    /// Validates saved material definitions and reactions without mutating live state.
    #[cfg(feature = "save")]
    pub(super) fn check_save(custom: &[MaterialDefSave], redefined: &[(u8, MaterialDefSave)], reactions: Option<&[ReactionSave]>) -> Result<(), String> {
        let built_in_len = Self::built_in_defs().len();
        let total_mats = built_in_len + custom.len();
        if total_mats > Material::MAX {
            return Err(format!("world save defines {total_mats} materials (max {})", Material::MAX));
        }
        for d in custom {
            if let Some(surface) = &d.liquid_surface {
                surface.check_save()?;
            }
        }
        for (id, d) in redefined {
            if *id as usize >= total_mats {
                return Err(format!("world save redefines out-of-range material id {id} (total {total_mats})"));
            }
            if let Some(surface) = &d.liquid_surface {
                surface.check_save()?;
            }
        }
        if let Some(rx) = reactions
            && rx.len() > MAX_REACTIONS
        {
            return Err(format!("world save has {} material reactions (max {})", rx.len(), MAX_REACTIONS));
        }
        Ok(())
    }

    /// Applies validated custom/redefined materials and reactions onto a freshly constructed table.
    #[cfg(feature = "save")]
    pub(super) fn load_save(&mut self, custom: &[MaterialDefSave], redefined: &[(u8, MaterialDefSave)], reactions: Option<&[ReactionSave]>) {
        let built_in = Self::built_in_defs();
        for d in custom {
            let _ = self.define(material_def_from(d, false, None, [0.0; 3]));
        }
        for (id, d) in redefined {
            let built = built_in.get(*id as usize);
            let default_anchor = built.is_some_and(|row| row.anchor);
            let default_surface = built.and_then(|row| row.liquid_surface);
            let default_absorb = built.map_or([0.0; 3], |row| row.light_absorb);
            let _ = self.redefine(Material::from_number(*id), material_def_from(d, default_anchor, default_surface, default_absorb));
        }
        if let Some(rx) = reactions {
            self.reactions.clear();
            for r in rx {
                let _ = self.add_reaction(Reaction {
                    a: Material::from_number(r.a),
                    b: Material::from_number(r.b),
                    chance: r.chance,
                    a_becomes: r.a_becomes.map(Material::from_number),
                    b_becomes: r.b_becomes.map(Material::from_number),
                });
            }
        }
    }
}

/// `default_anchor`, `default_surface` and `default_absorb` are what `MaterialDef::anchor`,
/// `MaterialDef::liquid_surface` and `MaterialDef::light_absorb` are for this row when
/// nothing changed them.
#[cfg(feature = "save")]
fn material_def_to(d: &MaterialDef, default_anchor: bool, default_surface: Option<LiquidSurface>, default_absorb: [f32; 3]) -> MaterialDefSave {
    let liquid_surface = if d.liquid_surface != default_surface {
        Some(d.effective_liquid_surface().to_save())
    } else {
        None
    };
    MaterialDefSave {
        name: d.name.to_string(),
        phase: match d.phase {
            Phase::Static => PhaseSave::Static,
            Phase::Powder => PhaseSave::Powder,
            Phase::Liquid => PhaseSave::Liquid,
            Phase::Gas => PhaseSave::Gas,
        },
        density: d.density,
        drag: d.drag,
        hardness: d.hardness,
        opacity: d.opacity,
        fade: d.fade,
        heat_flow: d.heat_flow,
        ignite_at: d.ignite_at,
        burns_as: d.burns_as.id(),
        burn_heat: d.burn_heat,
        burn: d.burn,
        hot_at: d.hot_at,
        hot_to: d.hot_to.id(),
        cold_at: d.cold_at,
        cold_to: d.cold_to.id(),
        colour: d.colour,
        heat: d.heat,
        cooling: d.cooling,
        glow: d.glow,
        glow_at: d.glow_at,
        absorbs: d.absorbs,
        wet_to: d.wet_to.id(),
        dry_to: d.dry_to.id(),
        conducts: d.conducts,
        grows: d.grows.id(),
        doused: d.doused,
        blast: d.blast,
        stands: d.stands,
        anchor: (d.anchor != default_anchor).then_some(d.anchor),
        liquid_surface,
        light_absorb: (d.light_absorb != default_absorb).then_some(d.light_absorb),
    }
}

/// Resolves a saved material name to a `&'static str`, reusing built-in names or a bounded
/// static interner so repeated loads never leak unbounded memory.
#[cfg(feature = "save")]
fn intern_material_name(name: &str) -> &'static str {
    for def in MaterialTable::built_in_defs() {
        if def.name == name {
            return def.name;
        }
    }
    static INTERNED: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();
    let table = INTERNED.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = table.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&s) = guard.iter().find(|&&s| s == name) {
        return s;
    }
    if guard.len() >= 256 {
        return "Custom";
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    guard.push(leaked);
    leaked
}

/// `default_anchor`, `default_surface` and `default_absorb` as for `material_def_to`: what a
/// row saved without those optional fields gets.
#[cfg(feature = "save")]
fn material_def_from(d: &MaterialDefSave, default_anchor: bool, default_surface: Option<LiquidSurface>, default_absorb: [f32; 3]) -> MaterialDef {
    MaterialDef {
        name: intern_material_name(&d.name),
        phase: match d.phase {
            PhaseSave::Static => Phase::Static,
            PhaseSave::Powder => Phase::Powder,
            PhaseSave::Liquid => Phase::Liquid,
            PhaseSave::Gas => Phase::Gas,
        },
        density: d.density,
        drag: d.drag,
        hardness: d.hardness,
        opacity: d.opacity,
        fade: d.fade,
        heat_flow: d.heat_flow,
        ignite_at: d.ignite_at,
        burns_as: Material::from_number(d.burns_as),
        burn_heat: d.burn_heat,
        burn: d.burn,
        hot_at: d.hot_at,
        hot_to: Material::from_number(d.hot_to),
        cold_at: d.cold_at,
        cold_to: Material::from_number(d.cold_to),
        colour: d.colour,
        heat: d.heat,
        cooling: d.cooling,
        glow: d.glow,
        glow_at: d.glow_at,
        absorbs: d.absorbs,
        wet_to: Material::from_number(d.wet_to),
        dry_to: Material::from_number(d.dry_to),
        conducts: d.conducts,
        grows: Material::from_number(d.grows),
        doused: d.doused,
        blast: d.blast,
        stands: d.stands,
        anchor: d.anchor.unwrap_or(default_anchor),
        liquid_surface: d.liquid_surface.as_ref().map(LiquidSurface::from_save).or(default_surface),
        light_absorb: d.light_absorb.unwrap_or(default_absorb),
    }
}

/// How every flame looks, and what it gives off: `Terrain::fire`. How hot a flame is and
/// how long it burns are in its row of the material table (`MaterialDef::burn_heat` and
/// `burn`), and what catches, and when, in the rows of what burns (`ignite_at`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Fire {
    /// The colours a pixel is given when it catches fire: one of them, by where it is.
    pub colours: [[u8; 3]; 3],
    /// How strongly a burning pixel glows, 0 to 1. With global illumination on it lights
    /// what is around it.
    pub glow: f32,
    /// The colour of what is left when water puts a burning pixel out.
    pub char: [u8; 3],
    /// The chance, in one step, that a burning pixel with nothing above it gives off a
    /// spark. 0, the default, gives none. The sparks of a step are in `Terrain::sparks`,
    /// and the engine makes a particle of each.
    pub sparks: f32,
    /// The kind of particle a spark is made into: one the game has set up with
    /// `particles.set_kind`.
    pub spark_kind: u8,
    /// How fast a spark sets off upwards, in pixels a tick.
    pub spark_rise: f32,
    /// How long a spark lasts, in ticks.
    pub spark_life: f32,
    /// The chance, in one step, that a burning pixel with an empty pixel above it fills
    /// that pixel with smoke (`Material::Smoke`). 0, the default, makes none.
    pub smoke: f32,
    /// The colour of the smoke fire makes.
    pub smoke_colour: [u8; 3],
    /// Fire needs air: a burning pixel with no empty pixel next to it, corners included,
    /// neither spreads nor burns away. It smoulders, and goes out with the chance
    /// `smother` each step, to rock, charred to the colour `char`, which cannot catch
    /// again. So fire runs along surfaces open to the air, and since smoke is not air, a
    /// fire in a sealed room fills it with smoke and dies. Off by default.
    pub needs_air: bool,
    /// The chance, in one step, that a burning pixel with no air next to it goes out.
    pub smother: f32,
    /// The density of smoke that a burning pixel with air above it adds to the fluid each
    /// tick, in the dye of the cell above it, while `Settings::fluid` is on (SPEC 12). It
    /// costs the terrain's step nothing: the fluid reads the flames on the graphics card.
    /// 0 adds none. 0.08.
    pub fluid_smoke: f32,
    /// The temperature it adds with the smoke, which makes the smoke rise and, under a look
    /// that glows, flame where it is hottest. 0.06.
    pub fluid_heat: f32,
}

impl Default for Fire {
    fn default() -> Self {
        Fire {
            colours: [[255, 196, 64], [255, 128, 32], [226, 72, 24]],
            glow: 0.75,
            char: [38, 32, 30],
            sparks: 0.0,
            spark_kind: 0,
            spark_rise: 0.6,
            spark_life: 40.0,
            smoke: 0.0,
            smoke_colour: [70, 66, 64],
            needs_air: false,
            smother: 0.005,
            fluid_smoke: 0.08,
            fluid_heat: 0.06,
        }
    }
}

impl Fire {
    /// Captures fire appearance and rules for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> FireSave {
        let default = Fire::default();
        FireSave {
            colours: self.colours,
            glow: self.glow,
            char: self.char,
            sparks: self.sparks,
            spark_kind: self.spark_kind,
            spark_rise: self.spark_rise,
            spark_life: self.spark_life,
            smoke: self.smoke,
            smoke_colour: self.smoke_colour,
            needs_air: self.needs_air,
            smother: self.smother,
            fluid_smoke: (self.fluid_smoke != default.fluid_smoke).then_some(self.fluid_smoke),
            fluid_heat: (self.fluid_heat != default.fluid_heat).then_some(self.fluid_heat),
        }
    }

    /// Reconstructs fire appearance and rules from a World Save.
    #[cfg(feature = "save")]
    pub fn from_save(save: &FireSave) -> Fire {
        let default = Fire::default();
        Fire {
            colours: save.colours,
            glow: save.glow,
            char: save.char,
            sparks: save.sparks,
            spark_kind: save.spark_kind,
            spark_rise: save.spark_rise,
            spark_life: save.spark_life,
            smoke: save.smoke,
            smoke_colour: save.smoke_colour,
            needs_air: save.needs_air,
            smother: save.smother,
            fluid_smoke: save.fluid_smoke.unwrap_or(default.fluid_smoke),
            fluid_heat: save.fluid_heat.unwrap_or(default.fluid_heat),
        }
    }

    /// The bytes of a pixel that has just caught fire.
    fn burning(&self, x: usize, y: usize) -> [u8; 4] {
        let colour = self.colours[(dice(x, y, 0, 12) % 3) as usize];
        let solidity = (255.0 - self.glow.clamp(0.0, 1.0) * 255.0) as u8;
        [colour[0], colour[1], colour[2], solidity.clamp(LIQUID + 1, 254)]
    }
}

/// Where fire gave off a spark, and the colour of the pixel that did.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Spark {
    /// The middle of the empty pixel above the burning one, in the world.
    pub pos: Vec2,
    pub rgb: [u8; 3],
    /// A number from -1 to 1 that differs from spark to spark, to send them different ways.
    pub lean: f32,
}

/// How many sparks one call to `simulate` keeps at most.
pub(super) const MAX_SPARKS: usize = 256;

/// The solidity byte of a liquid pixel: it is drawn, and nothing collides with it.
pub(super) const LIQUID: u8 = 1;

impl Material {
    pub(crate) fn from_number(number: u8) -> Material {
        Material(number)
    }
}

/// How far along its row a pixel of water looks for a place to fall, and for the water
/// that pushes it. A surface comes level to within a pixel over this distance.
pub(super) const REACH: usize = 512;
/// How many pixels water moves sideways in a step, with no water standing on it.
const FLOW: usize = 4;
/// How deep the water standing on a pixel is counted, to push it further: each pixel of
/// depth is a pixel more in a step.
const HEAD: usize = 28;

/// The side of a region, in pixels.
pub(super) const REGION: usize = 16;
/// How a flame heats what is round it: each way, how far it reaches, and how many times
/// the flow of what it reaches passes. To the sides it reaches two pixels and passes
/// three times the flow; up, where flames lick, three pixels and eight times; down, one
/// pixel and once.
const RADIANT: [(isize, isize, isize, u32); 4] = [(0, -1, 3, 8), (-1, 0, 2, 3), (1, 0, 2, 3), (0, 1, 1, 1)];
/// `RADIANT` seen from above: no way is up, so a flame heats the four ways alike, about as
/// much in all as from the side (SPEC 13.3).
/// Seen from above, how many steps into a pool a drink is taken from (`heat_tick`).
const DRINK_WALK: usize = 24;
const RADIANT_ABOVE: [(isize, isize, isize, u32); 4] = [(0, -1, 2, 4), (-1, 0, 2, 4), (1, 0, 2, 4), (0, 1, 2, 4)];
/// How far along its row a gas that sinks and cannot go down looks for a place to drop.
const GAS_LOOK: usize = 8;

/// Does a solid pixel of this material lie on the floor of a world seen from above, for a
/// walker to cross? Asked for the movers (`Terrain::blocks_from_above`) and for the walk
/// map (`Terrain::walk_box_flags`). Snow, and nothing else yet.
pub(super) fn lies(material: u8) -> bool {
    material == Material::Snow.0
}

/// A number that depends on the pixel and the step and on nothing else, to choose a side
/// with. The simulation takes no random numbers, so it does not disturb the game's own.
fn coin(x: usize, y: usize, turn: u64) -> bool {
    let mixed = (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ turn.wrapping_mul(0x1656_67b1_9e37_79f9);
    (mixed ^ (mixed >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> 63 == 1
}

/// A number from 0 to `ODDS - 1` that depends on the pixel, the step and what it is asked
/// for, and on nothing else: fire's dice.
pub(super) fn dice(x: usize, y: usize, turn: u64, what: u64) -> u32 {
    let mixed = (x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ turn.wrapping_mul(0x1656_67b1_9e37_79f9) ^ what.wrapping_mul(0x94d0_49bb_1331_11eb);
    let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    ((mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb) >> 40) as u32
}

/// What `dice` counts up to.
pub(super) const ODDS: f32 = 16_777_216.0;

/// Per-tick material step state and cellular simulation owned by `Terrain`.
pub(super) struct MaterialsSim {
    /// The sparks the last call to `simulate` gave off.
    sparks: Vec<Spark>,
    /// Seen from above, the pixels a step has moved something into, a bit each, so that
    /// nothing moves twice in a step (`flow_above`). Scratch: empty from the side.
    moved_above: Vec<u64>,
}

clone_in_place!(MaterialsSim { sparks, moved_above });

impl MaterialsSim {
    pub(super) fn new() -> Self {
        Self { sparks: Vec::with_capacity(MAX_SPARKS), moved_above: Vec::new() }
    }

    pub(super) fn clear_sparks(&mut self) {
        self.sparks.clear();
    }

    pub(super) fn sparks(&self) -> &[Spark] {
        &self.sparks
    }

    /// Adds a material in a disc, filling empty pixels only. The fourth byte of `rgba` is
    /// solidity, as for `paint_circle`. A material whose row has a `heat` is made at that
    /// heat.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_material(
        origin: Vec2,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        center: Vec2,
        radius: f32,
        rgba: [u8; 4],
        material: Material,
    ) {
        let solidity = materials.solidity(material, rgba[3]);
        let heat = materials.made_at(material);
        grid.edit_circle(origin, center, radius, materials, |p, made_of, x, y, _| {
            if p[3] == 0 {
                p.copy_from_slice(&[rgba[0], rgba[1], rgba[2], solidity]);
                *made_of = material.0;
                // A material made hotter or colder than the ambient heat, such as ice or steam.
                if heat != 0 {
                    fields.set(Field::Heat, x, y, heat);
                }
            }
        });
    }

    /// Moves the pixel at `from` into the empty pixel at `to`, with its heat, moisture and
    /// charge, as the simulation moves one; both are logged, so a rewind puts it back.
    /// What rested on it, and what it now rests on, is looked at in the next step. False,
    /// and nothing done, if either is outside the terrain or `to` is not empty.
    pub(super) fn move_pixel(grid: &mut PixelGrid, fields: &mut Fields, from: (i32, i32), to: (i32, i32)) -> bool {
        let (Some(_), Some(b)) = (grid.index(from.0, from.1), grid.index(to.0, to.1)) else { return false };
        if grid.alpha(b) != 0 {
            return false;
        }
        grid.swap_pixels((from.0 as u32, from.1 as u32), (to.0 as u32, to.1 as u32));
        if fields.regions_in_use() > 0 {
            fields.swap((from.0 as usize, from.1 as usize), (to.0 as usize, to.1 as usize));
        }
        true
    }

    /// Turns the rock in a disc into sand, which keeps its colour and falls if there is
    /// room below it. Returns how many pixels were loosened.
    pub(super) fn loosen_circle(origin: Vec2, grid: &mut PixelGrid, materials: &MaterialTable, center: Vec2, radius: f32) -> u32 {
        let mut loosened = 0;
        grid.edit_circle(origin, center, radius, materials, |p, made_of, _, _, _| {
            if p[3] > LIQUID && *made_of == Material::Rock.0 {
                *made_of = Material::Sand.0;
                loosened += 1;
            }
        });
        loosened
    }

    /// Sets light to everything in a disc that burns (whose `ignite_at` is above 0): each
    /// pixel becomes the flame its row names. What explodes when it catches (a `blast`
    /// above 0, such as powder) is brought a little over the heat at which it catches
    /// instead, and goes off in the next tick. Returns how many pixels caught fire.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ignite_circle(
        origin: Vec2,
        fire: Fire,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        center: Vec2,
        radius: f32,
    ) -> u32 {
        let mut lit = ThrownSim::prime_circle(origin, grid, materials, fields, center, radius);
        let (ignite, catches, count, liquid) = (materials.ignite, materials.catches, materials.len(), materials.liquid_phase);
        let blasts: [bool; Material::MAX] = std::array::from_fn(|i| (i < count) && materials.get(Material(i as u8)).blast > 0.0);
        grid.edit_circle(origin, center, radius, materials, |p, made_of, x, y, _| {
            let flame = catches[*made_of as usize];
            if p[3] != 0 && ignite[*made_of as usize] > 0 && (flame as usize) < count && !blasts.get(*made_of as usize).copied().unwrap_or(false) {
                let mut bytes = fire.burning(x as usize, y as usize);
                if liquid[flame as usize] {
                    bytes[3] = LIQUID;
                }
                p.copy_from_slice(&bytes);
                *made_of = flame;
                lit += 1;
            }
        });
        lit
    }

    /// Where a drink is taken from, seen from above: a walk of up to `DRINK_WALK` steps
    /// through water only, from the water `from` beside the pixel `drinker` that drinks,
    /// straight on away from it where the next pixel is water, and to a side its dice pick
    /// where not. The pixel it ends on, which is water.
    fn drawn_from(grid: &PixelGrid, drinker: usize, from: usize, (w, h): (usize, usize), tick: u64) -> usize {
        let water_at = |n: isize| n >= 0 && (n as usize) < w * h && grid.material_id(n as usize) == Material::Water.0 && grid.alpha(n as usize) == LIQUID;
        let ahead = from as isize - drinker as isize;
        let sides = [-1, 1, -(w as isize), w as isize];
        let mut at = from as isize;
        for step in 0..DRINK_WALK {
            let (x, y) = (at as usize % w, at as usize / w);
            // A step across the left or right edge would wrap onto the next row.
            let stays = |d: isize| d.abs() != 1 || (d == -1 && x > 0) || (d == 1 && x + 1 < w);
            let first = dice(x, y, tick, 60 + step as u64) as usize;
            let next = std::iter::once(ahead).chain((0..4).map(|k| sides[(first + k) % 4])).find(|&d| d != -ahead && stays(d) && water_at(at + d));
            match next {
                Some(d) => at += d,
                None => break,
            }
        }
        at as usize
    }

    /// One tick of heat flowing, and then the changes it brought: what reached the heat at
    /// which it catches is set alight, and what grew hot or cold enough turns into another
    /// material. Returns how many pixels changed. Kept apart from the materials' steps, so
    /// that a terrain with no heat in it compiles to the same loop as before heat.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn heat_tick(
        origin: Vec2,
        fire: Fire,
        current: Current,
        thrown: Thrown,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        current_sim: &mut CurrentSim,
        thrown_sim: &mut ThrownSim,
        events: &mut MaterialEvents,
        tick: u64,
        view: View,
    ) -> u32 {
        let above = view == View::TopDown;
        let arcs = (current.arcs.clamp(0.0, 1.0) * ODDS) as u32;
        fields.heat_step(crate::workers::shared(), grid, materials, tick, super::fields::AIR_COOLING, arcs, view);
        let (w, h) = (grid.width() as usize, grid.height() as usize);
        current_sim.gather_arcs(origin, w, current.arc_colour, fields.arcs());
        let mut changes = 0;
        for i in 0..fields.changed_len() {
            let at = fields.changed_at(i) as usize;
            let (x, y) = (at % w, at / w);
            let made_of = grid.material(at);
            let def = *materials.get(made_of);
            let heat = fields.get(Field::Heat, x as i32, y as i32);
            let wet = fields.get(Field::Moisture, x as i32, y as i32) as i32;
            // It drinks the water lying on it, and is soaked: from the side, the water above
            // it; from above, the first water beside it.
            let water_at = |n: usize| grid.material_id(n) == Material::Water.0 && grid.alpha(n) == LIQUID;
            let lying = if above {
                [(x > 0, at.wrapping_sub(1)), (x + 1 < w, at + 1), (y > 0, at.wrapping_sub(w)), (y + 1 < h, at + w)]
                    .into_iter()
                    .find(|&(inside, n)| inside && water_at(n))
                    .map(|(_, n)| n)
            } else {
                (y > 0 && water_at(at - w)).then(|| at - w)
            };
            if def.absorbs > 0 && wet < super::fields::WET && let Some(lies) = lying {
                // Seen from above, water does not run in to fill what is drunk, so the drink
                // is taken from a little way into the pool, not from its edge, which would
                // leave a gap of air between it and what soaks. The pool thins near the bank.
                let n = if above { Self::drawn_from(grid, at, lies, (w, h), tick) } else { lies };
                grid.clear_pixel(n);
                fields.set(Field::Moisture, x as i32, y as i32, 255);
                let (nx, ny) = ((n % w) as u32, (n / w) as u32);
                grid.wake((x as u32).min(nx), (y as u32).min(ny), (x as u32).max(nx) + 1, (y as u32).max(ny) + 1);
                changes += 1;
                continue;
            }
            // Drying in heat, it gives off a puff of steam into empty space above or beside.
            let turns_wet = def.wet_to != Material::Rock && wet >= super::fields::WET;
            let turns_dry = def.dry_to != Material::Rock && wet < super::fields::DRY;
            if def.absorbs > 0 && wet > 0 && heat >= super::fields::BOILING && !turns_wet && !turns_dry {
                let ways: &[(isize, isize)] = if above { &[(0, -1), (-1, 0), (1, 0), (0, 1)] } else { &[(0, -1), (-1, 0), (1, 0)] };
                let beside = ways
                    .iter()
                    .map(|&(dx, dy)| (dx, dy))
                    .map(|(dx, dy)| (x as isize + dx, y as isize + dy))
                    .find(|&(sx, sy)| sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h && grid.alpha(sy as usize * w + sx as usize) == 0);
                if let Some((sx, sy)) = beside {
                    let (sx, sy) = (sx as usize, sy as usize);
                    grid.write_pixel(sy * w + sx, materials.looks(Material::Steam), Material::Steam, materials);
                    let hot = fields.get(Field::Heat, sx as i32, sy as i32).max(materials.made_at(Material::Steam));
                    fields.set(Field::Heat, sx as i32, sy as i32, hot);
                    events.note(MaterialEvent::Boiled, sx, sy, Material::Water);
                    changes += 1;
                }
                continue;
            }
            let known = |m: Material| (m.0 as usize) < materials.len();
            // It explodes, if there is room in this tick's queue of blasts; else it burns.
            if def.blast > 0.0 && def.ignite_at > 0 && heat >= def.ignite_at && thrown_sim.queue_blast(at as u32, made_of.0, def.blast) {
                continue;
            }
            let gas = |m: Material| matches!(materials.kinds[m.0 as usize], RISE | SINK);
            let (into, bytes, event) = if def.ignite_at > 0 && heat >= def.ignite_at && known(def.burns_as) {
                let mut bytes = fire.burning(x, y);
                if materials.liquid_phase[def.burns_as.0 as usize] {
                    bytes[3] = LIQUID;
                }
                (def.burns_as, bytes, Some(MaterialEvent::CaughtFire))
            } else if def.hot_at > 0 && heat >= def.hot_at && known(def.hot_to) {
                (def.hot_to, materials.looks(def.hot_to), gas(def.hot_to).then_some(MaterialEvent::Boiled))
            } else if def.cold_at > 0 && heat <= def.cold_at && known(def.cold_to) {
                // A liquid changes only at its surface: where the pixel above is not of it.
                // Seen from above all of it is surface.
                if !above && def.phase == Phase::Liquid && y > 0 && grid.material_id(at - w) == made_of.0 && grid.alpha(at - w) != 0 {
                    continue;
                }
                let froze = def.phase == Phase::Liquid && !gas(def.cold_to) && materials.kinds[def.cold_to.0 as usize] != FLUID;
                (def.cold_to, materials.looks(def.cold_to), froze.then_some(MaterialEvent::Froze))
            } else if def.absorbs > 0 && turns_wet && known(def.wet_to) {
                (def.wet_to, materials.looks(def.wet_to), None)
            } else if def.absorbs > 0 && turns_dry && known(def.dry_to) {
                (def.dry_to, materials.looks(def.dry_to), None)
            } else if def.glow_at > 0 && def.phase == Phase::Static {
                // It glows more or less with its heat: the same pixel, a new fourth byte.
                let alpha = super::fields::glow_alpha(heat, def.glow_at);
                if grid.alpha(at) == alpha {
                    continue;
                }
                let rgb = grid.rgb(at);
                (made_of, [rgb[0], rgb[1], rgb[2], alpha], None)
            } else {
                continue;
            };
            if let Some(event) = event {
                events.note(event, x, y, made_of);
            }
            grid.write_pixel(at, bytes, into, materials);
            changes += 1;
        }
        if thrown_sim.has_queued_blasts() {
            changes += thrown_sim.go_off(thrown, view, origin, grid, materials, fields, events);
        }
        changes
    }

    /// Sets the ambient heat that every pixel drifts towards and that pixels without heat
    /// of their own have.
    pub(super) fn set_ambient_heat(grid: &PixelGrid, materials: &MaterialTable, fields: &mut Fields, heat: u8) {
        let (w, h) = (grid.width() as usize, grid.height() as usize);
        let (rise_at, fall_at) = (materials.rise_at, materials.fall_at);
        let changes = |m: u8| (rise_at[m as usize] > 0 && heat >= rise_at[m as usize]) || (fall_at[m as usize] > 0 && heat <= fall_at[m as usize]);
        for y in 0..h {
            for x in 0..w {
                let at = y * w + x;
                if grid.alpha(at) != 0 && changes(grid.material_id(at)) {
                    fields.hold(x, y);
                }
            }
        }
        fields.set_ambient_heat(heat);
    }

    /// One step: every pixel that can move does so once. Rows are taken from the bottom
    /// up, so that a pixel moves into a row that is done with and cannot move twice, and
    /// a whole column falls together. The direction along a row alternates from step to
    /// step, so that piles come out even on both sides. What happens is counted in the
    /// terrain's events as it happens; flames are counted as burning only if
    /// `count_burning`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step(
        &mut self,
        origin: Vec2,
        fire: Fire,
        wind: f32,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        events: &mut MaterialEvents,
        turn: u64,
        count_burning: bool,
        view: View,
    ) -> u32 {
        let above = view == View::TopDown;
        enum StepMove {
            To(usize),
            Wait,
            Stay,
        }

        let (w, h) = (grid.width() as usize, grid.height() as usize);
        let MaterialsSim { sparks, moved_above } = self;
        // The wind: how often a gas pixel is blown a pixel downwind, which way, and how a
        // flame's heat to the sides leans with it (more downwind and further, less upwind).
        let wind_dir: isize = if wind > 0.0 { 1 } else if wind < 0.0 { -1 } else { 0 };
        let wind_odds = ((wind.abs().min(1.0) * 0.6) * ODDS) as u32;
        let mut radiant = if above { RADIANT_ABOVE } else { RADIANT };
        if wind != 0.0 {
            let strength = wind.abs().min(2.0);
            // The second and third entries are the two sides.
            for (dx, _, reach, times) in &mut radiant[1..3] {
                if *dx == wind_dir {
                    *times = (*times as f32 * (1.0 + 2.0 * strength)).round() as u32;
                    *reach += strength.round() as isize;
                } else {
                    *times = (*times as f32 * (1.0 - 0.4 * strength).max(0.0)).round() as u32;
                }
            }
        }
        // Copied for the step, so that the inner loop knows no pixel write can change them.
        let (kinds, density, fades, stands) = (materials.kinds, materials.density, materials.fades, materials.stands);
        let (heat_flow, burn_heat, burns) = (&materials.heat_flow, &materials.burn_heat, &materials.burns);
        let (steam, steam_heat) = (materials.looks(Material::Steam), materials.made_at(Material::Steam));
        let absorbs = materials.absorbs;
        let (doused, reactions, liquid_phase) = (&materials.doused, &materials.reactions, &materials.liquid_phase);
        // The materials in a reaction whose two materials have both been in the terrain.
        let seen = grid.seen_mask();
        let mut reactive = [false; 256];
        for (r, _) in reactions {
            let both = (1u64 << r.a.0) | (1u64 << r.b.0);
            if seen & both == both {
                (reactive[r.a.0 as usize], reactive[r.b.0 as usize]) = (true, true);
            }
        }
        grid.begin_step();
        events.begin_step();
        let (across, down) = grid.region_dims();
        // Fire's chances, as numbers to hold its dice against.
        let odds = |chance: f32| (chance.clamp(0.0, 1.0) * ODDS) as u32;
        let sparkles = odds(fire.sparks);
        let (smokes, smothers) = (odds(fire.smoke), odds(fire.smother));
        let leftward = turn & 1 == 1;
        let mut moved = 0;
        let mut area = DirtyArea::empty();
        const WATER: u8 = Material::Water.0;
        // Towards the pixels of a row that this step has already been to.
        let back: isize = if leftward { 1 } else { -1 };
        for region_row in (0..down).rev() {
            if !grid.row_has_awake(region_row) {
                continue;
            }
            // A region that is awake as this row of regions begins is looked at whole,
            // so if nothing that moves is seen in it, it holds nothing. One woken later
            // is not: it is counted as holding something.
            grid.init_row_found(region_row);
            for y in (region_row * REGION..((region_row + 1) * REGION).min(h)).rev() {
                // The pixels of this row that moved one after another, up to the last
                // one looked at: where the last of them was, and how many they are.
                let (mut streak_end, mut streak) = (usize::MAX, 0);
                // A pixel blown downwind into the part of the row still to be looked at:
                // it has had its move in this step.
                let mut moved_ahead = usize::MAX;
                for n in 0..across {
                    let region = if leftward { across - 1 - n } else { n };
                    if !grid.region_active(region_row, region) {
                        continue;
                    }
                    let (left, right) = (region * REGION, ((region + 1) * REGION).min(w));
                    for m in 0..right - left {
                        let x = if leftward { right - 1 - m } else { left + m };
                        let from = y * w + x;
                        if from == moved_ahead {
                            continue;
                        }
                        let made_of = grid.material_id(from);
                        let kind = kinds[made_of as usize];
                        if kind == FLAME {
                            grid.note_region_found(region);
                            if count_burning {
                                events.note(MaterialEvent::Burning, x, y, Material::from_number(made_of));
                            }
                            let (left, right, top, bottom) = (x.saturating_sub(1), (x + 1).min(w - 1), y.saturating_sub(1), (y + 1).min(h - 1));
                            // Water beside it, over it or under it.
                            let wet = grid.material_id(top * w + x) == WATER
                                || grid.material_id(bottom * w + x) == WATER
                                || grid.mat_row_contains(y, left, right, WATER);
                            // Water puts it out. What is left is char: rock, which does
                            // not burn again.
                            if wet && doused[made_of as usize] {
                                grid.write_in_step(from, [fire.char[0], fire.char[1], fire.char[2], 255], Material::Rock, materials, &mut area);
                                // The water that put it out boils away: the first of above,
                                // below, left and right that is water becomes steam, hot.
                                let water = [top * w + x, bottom * w + x, y * w + left, y * w + right]
                                    .into_iter()
                                    .find(|&at| at != from && grid.material_id(at) == WATER)
                                    .expect("water is next to it");
                                grid.write_in_step(water, steam, Material::Steam, materials, &mut area);
                                let (sx, sy) = (water % w, water / w);
                                events.note(MaterialEvent::Boiled, sx, sy, Material::Water);
                                let hot = fields.get(Field::Heat, sx as i32, sy as i32).max(steam_heat);
                                fields.set(Field::Heat, sx as i32, sy as i32, hot);
                                grid.wake_in_step(x.min(sx) as u32, y.min(sy) as u32, x.max(sx) as u32 + 1, y.max(sy) as u32 + 1, true);
                                moved += 2;
                                continue;
                            }
                            // If fire needs air, a burning pixel with no empty pixel next to
                            // it neither spreads nor burns away: it smoulders, and by its
                            // own throw goes out, to charred rock. Smoke is not air.
                            if fire.needs_air {
                                let has_air = (left..=right).any(|nx| grid.alpha(top * w + nx) == 0)
                                    || (left..=right).any(|nx| grid.alpha(y * w + nx) == 0)
                                    || (left..=right).any(|nx| grid.alpha(bottom * w + nx) == 0);
                                if !has_air {
                                    if dice(x, y, turn, 31) < smothers {
                                        grid.write_in_step(from, [fire.char[0], fire.char[1], fire.char[2], 255], Material::Rock, materials, &mut area);
                                        grid.wake_in_step(x as u32, y as u32, x as u32 + 1, y as u32 + 1, true);
                                        moved += 1;
                                    } else {
                                        grid.wake_pixel_next(x, y);
                                    }
                                    continue;
                                }
                            }
                            // It keeps itself hot, and heats what is round it: the first
                            // pixel that is not empty or a gas each way, up to two pixels
                            // off, as if it touched it, and more upward, where flames lick.
                            // So it lights what burns across a gap of a pixel, and climbs.
                            fields.warm(x, y, burn_heat[made_of as usize], 1024, 0);
                            // Inside a fire every neighbour is a flame, and there is nothing to heat.
                            let inside = x > 0
                                && y > 0
                                && x + 1 < w
                                && y + 1 < h
                                && kinds[grid.material_id(from - 1) as usize] == FLAME
                                && kinds[grid.material_id(from + 1) as usize] == FLAME
                                && kinds[grid.material_id(from - w) as usize] == FLAME
                                && kinds[grid.material_id(from + w) as usize] == FLAME;
                            // A burning liquid floats on what is under it and heats up and to the
                            // sides only: oil burning on water does not boil it away.
                            let floating = liquid_phase[made_of as usize];
                            for (way, &(dx, dy, reach, times)) in radiant.iter().enumerate().filter(|&(way, _)| !inside && !(floating && way == 3 && !above)) {
                                for d in 1..=reach {
                                    let (tx, ty) = (x as isize + dx * d, y as isize + dy * d);
                                    if tx < 0 || ty < 0 || tx as usize >= w || ty as usize >= h {
                                        break;
                                    }
                                    let (tx, ty) = (tx as usize, ty as usize);
                                    let at = ty * w + tx;
                                    let kind = kinds[grid.material_id(at) as usize];
                                    if grid.alpha(at) == 0 || kind == RISE || kind == SINK {
                                        continue;
                                    }
                                    // Another flame is as hot as it keeps itself, and what
                                    // sits this pass out takes no heat.
                                    if kind == FLAME || grid.pixel_region_idle(tx, ty) {
                                        break;
                                    }
                                    let k = heat_flow[grid.material_id(at) as usize] as u32 * times;
                                    fields.warm(tx, ty, burn_heat[made_of as usize], k, dice(tx, ty, turn, 50 + way as u64) & 1023);
                                    break;
                                }
                            }
                            if sparkles > 0 && (above || (y > 0 && grid.alpha(from - w) == 0)) && sparks.len() < MAX_SPARKS && dice(x, y, turn, 9) < sparkles {
                                let lean = dice(x, y, turn, 10) as f32 / ODDS * 2.0 - 1.0;
                                sparks.push(Spark { pos: origin + Vec2::new(x as f32 + 0.5, y as f32 - 0.5), rgb: grid.rgb(from), lean });
                            }
                            // Smoke, by its own throw, into an empty pixel beside it: above
                            // if it can, else to a side, else below. Fire uses up the air
                            // around it so.
                            if smokes > 0 && dice(x, y, turn, 30) < smokes {
                                let side = if coin(x, y, turn ^ 0x2545_f491) { 1isize } else { -1 };
                                let mut sides = [(0isize, -1isize), (side, 0), (-side, 0), (0, 1)];
                                // Seen from above no way is up: the first way tried is a throw.
                                if above {
                                    sides = [(0, -1), (1, 0), (0, 1), (-1, 0)];
                                    sides.rotate_left((dice(x, y, turn, 35) & 3) as usize);
                                }
                                let into = sides.iter().map(|&(dx, dy)| (x as isize + dx, y as isize + dy)).find(|&(sx, sy)| {
                                    sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h && grid.alpha(sy as usize * w + sx as usize) == 0
                                });
                                if let Some((sx, sy)) = into {
                                    let (sx, sy) = (sx as usize, sy as usize);
                                    let c = fire.smoke_colour;
                                    grid.write_in_step(sy * w + sx, [c[0], c[1], c[2], LIQUID], Material::Smoke, materials, &mut area);
                                    grid.wake_in_step(sx as u32, sy as u32, sx as u32 + 1, sy as u32 + 1, true);
                                    moved += 1;
                                }
                            }
                            // It burns away, or burns on and is looked at again. Fire that
                            // needs air turns what it burns into smoke, not into air.
                            if dice(x, y, turn, 11) < burns[made_of as usize] {
                                if fire.needs_air {
                                    let c = fire.smoke_colour;
                                    grid.write_in_step(from, [c[0], c[1], c[2], LIQUID], Material::Smoke, materials, &mut area);
                                } else {
                                    grid.clear_in_step(from, &mut area);
                                }
                                grid.wake_in_step(x as u32, y as u32, x as u32 + 1, y as u32 + 1, true);
                                moved += 1;
                            } else {
                                grid.wake_pixel_next(x, y);
                            }
                            continue;
                        }
                        // A gas that rises is moved by the pass after this one, from the
                        // top down, so that it cannot rise twice in a step.
                        if kind == RISE {
                            grid.note_region_found(region);
                            continue;
                        }
                        // A gas that sinks thins away, each pixel by its own throw, and
                        // keeps its region awake while it may.
                        if kind == SINK && fades[made_of as usize] > 0 {
                            grid.note_region_found(region);
                            if dice(x, y, turn, 32) < fades[made_of as usize] {
                                grid.clear_in_step(from, &mut area);
                                grid.wake_in_step(x as u32, y as u32, x as u32 + 1, y as u32 + 1, true);
                                moved += 1;
                                continue;
                            }
                            grid.wake_pixel_next(x, y);
                        }
                        // A reaction with a neighbour, looked for from either side by a pixel
                        // that can move. While one is possible its region stays awake, so it
                        // happens alike whichever regions are awake.
                        if kind != STATIC && reactive[made_of as usize] {
                            let sides = [(x > 0, from.wrapping_sub(1)), (x + 1 < w, from + 1), (y > 0, from.wrapping_sub(w)), (y + 1 < h, from + w)];
                            let (mut possible, mut reacted) = (false, false);
                            'sides: for (way, &(inside, n)) in sides.iter().enumerate() {
                                if !inside || grid.alpha(n) == 0 {
                                    continue;
                                }
                                let n_mat = grid.material_id(n);
                                for (i, (r, odds)) in reactions.iter().enumerate() {
                                    let mine = if r.a.0 == made_of && r.b.0 == n_mat {
                                        (r.a_becomes, r.b_becomes)
                                    } else if r.b.0 == made_of && r.a.0 == n_mat {
                                        (r.b_becomes, r.a_becomes)
                                    } else {
                                        continue;
                                    };
                                    possible = true;
                                    if dice(x, y, turn, 70 + (i * 4 + way) as u64) >= *odds {
                                        continue;
                                    }
                                    let acidic = r.a == Material::Acid || r.b == Material::Acid;
                                    for (at, into) in [(from, mine.0), (n, mine.1)] {
                                        if acidic && into.is_none() && grid.material_id(at) != Material::Acid.0 {
                                            events.note(MaterialEvent::Dissolved, at % w, at / w, grid.material(at));
                                        }
                                        match into {
                                            Some(m) => grid.write_in_step(at, materials.looks(m), m, materials, &mut area),
                                            None => grid.clear_in_step(at, &mut area),
                                        }
                                    }
                                    let (nx, ny) = (n % w, n / w);
                                    grid.wake_in_step(x.min(nx) as u32, y.min(ny) as u32, x.max(nx) as u32 + 1, y.max(ny) as u32 + 1, true);
                                    moved += 2;
                                    reacted = true;
                                    break 'sides;
                                }
                            }
                            if reacted {
                                grid.note_region_found(region);
                                continue;
                            }
                            if possible {
                                grid.wake_pixel_next(x, y);
                            }
                        }
                        if kind == STATIC {
                            continue;
                        }
                        grid.note_region_found(region);
                        // What a pixel can move into: empty space, and a lighter liquid,
                        // which it changes places with. So sand sinks in water, and water
                        // moves into empty space only. Under the last row of the terrain is
                        // its floor, which nothing moves into; along that row, things move.
                        let heavy = density[made_of as usize];
                        let below = from + w;
                        // Water touching something that soaks, below or beside, marks it with
                        // a little wet if it has none, so that it has a chunk and the heat step
                        // looks at it: there it drinks the water lying on it, and is kept damp
                        // by water beside it. The heat step keeps the mark while the water is
                        // there, so this happens alike whichever regions are awake.
                        if made_of == WATER && grid.is_soaking() {
                            let up = if above && y > 0 { from - w } else { below };
                            for n in [below, from.wrapping_sub(1), from + 1, up] {
                                if (n == below || n == up || n / w == y) && n < w * h && absorbs[grid.material_id(n) as usize] > 0 && grid.alpha(n) > LIQUID {
                                    let (nx, ny) = ((n % w) as i32, (n / w) as i32);
                                    if fields.get(Field::Moisture, nx, ny) == 0 {
                                        fields.set(Field::Moisture, nx, ny, 1);
                                    }
                                }
                            }
                        }
                        // Seen from above, powder stays where it lies, and liquids and gases
                                // move in a pass of their own, after this one (`flow_above`).
                        if above {
                            continue;
                        }
                        let decision = {
                            let open = |pixel: usize| {
                                if pixel >= w * h {
                                    return false;
                                }
                                let solidity = grid.alpha(pixel);
                                solidity == 0 || (solidity == LIQUID && density[grid.material_id(pixel) as usize] < heavy)
                            };
                            let liquid = |pixel: usize| kinds[grid.material_id(pixel) as usize] == FLUID;
                            let down = open(below);
                            // A powder that piles steeper than sand (snow) slides only where
                            // the drop beside it is deeper than a pixel, unless it stands
                            // alone, open on both sides, as a spike does.
                            let steep = if kind == POWDER { stands[made_of as usize] as usize } else { 1 };
                            let lone = steep > 1 && x > 0 && x + 1 < w && open(from - 1) && open(from + 1);
                            let deep = |side: usize| lone || (1..steep).all(|k| open(side + k * w));
                            let to_left = !down && x > 0 && open(from - 1) && open(below - 1) && deep(below - 1);
                            let to_right = !down && x + 1 < w && open(from + 1) && open(below + 1) && deep(below + 1);
                            if down {
                                StepMove::To(below)
                            } else if to_left || to_right {
                                StepMove::To(if to_left && (!to_right || coin(x, y, turn)) { below - 1 } else { below + 1 })
                            } else if kind == FLUID {
                                // Water that cannot fall goes sideways, for one of two reasons.
                                // In this step it only goes the way the step has come from, so
                                // that no pixel is moved twice; the next step goes the other
                                // way along the rows. Water that would go the other way keeps
                                // its region awake and waits.
                                let beside = |side: isize| {
                                    let at = x as isize + side;
                                    at >= 0 && (at as usize) < w && open(y * w + at as usize)
                                };
                                // First, weight. If there is room beside it, and water stands
                                // on it or on the water behind it in its row, it is pushed into
                                // the room: this is how water runs out through a gap. The
                                // deeper the water standing there, the further it is pushed.
                                // This gives how far, or nothing if it is not pushed.
                                let pushed_from = |side: isize| {
                                    let above = |at: isize, up: usize| liquid((y - up) * w + at as usize);
                                    (0..=REACH as isize)
                                        .map(|far| x as isize + side * far)
                                        .take_while(|&at| at >= 0 && (at as usize) < w && liquid(y * w + at as usize))
                                        .find(|&at| y > 0 && above(at, 1))
                                        .map(|at| FLOW + (1..=HEAD.min(y)).take_while(|&up| above(at, up)).count())
                                };
                                // Is what is under this pixel of the row something to go
                                // over: solid, or water that is not itself falling?
                                let firm = |at: usize| {
                                    let under = (y + 1) * w + at;
                                    under >= w * h || grid.alpha(under) > LIQUID || (liquid(under) && (y + 2 >= h || !open(under + w)))
                                };
                                // Second, a place to fall. It looks along its row for one:
                                // empty all the way there, over firm ground, and empty
                                // below. It goes to the nearer one, which is what levels a
                                // surface.
                                let fall = |side: isize| {
                                    (1..=REACH as isize)
                                        .map(|far| x as isize + side * far)
                                        .take_while(|&at| at >= 0 && (at as usize) < w && open(y * w + at as usize))
                                        .map(|at| at as usize)
                                        .enumerate()
                                        .take_while(|&(_, at)| open((y + 1) * w + at) || firm(at))
                                        .find(|&(_, at)| open((y + 1) * w + at))
                                        .map(|(near, _)| near)
                                };
                                // How far it may go: over empty pixels only, and not far past
                                // the last of them that is over firm ground. Water falls a
                                // pixel in a step, so what is pushed over an edge is to come
                                // down by the edge and not shoot out level.
                                let run = |side: isize, most: usize| {
                                    let mut in_air = 0;
                                    (1..=most as isize)
                                        .take_while(|&far| {
                                            if !beside(side * far) {
                                                return false;
                                            }
                                            in_air = if firm((x as isize + side * far) as usize) { 0 } else { in_air + 1 };
                                            in_air <= FLOW
                                        })
                                        .count()
                                };
                                let (room_back, room_front) = (beside(back), beside(-back));
                                if !room_back && !room_front {
                                    StepMove::Stay
                                } else if let Some(far) = pushed_from(-back).filter(|_| room_back) {
                                    // The pixels of a row follow one another only as far
                                    // as they are pushed: the row gives way at its end, and
                                    // what stands on it comes down into the room they leave.
                                    if streak >= far && streak_end as isize == x as isize + back {
                                        StepMove::Wait
                                    } else {
                                        StepMove::To((from as isize + back * run(back, far) as isize) as usize)
                                    }
                                } else if room_front && pushed_from(back).is_some() {
                                    StepMove::Wait
                                } else {
                                    match (fall(back), fall(-back)) {
                                        (Some(near), other) if other.is_none_or(|far| near <= far) => StepMove::To((below as isize + back * (near + 1) as isize) as usize),
                                        (_, Some(_)) => StepMove::Wait,
                                        _ => StepMove::Stay,
                                    }
                                }
                            } else if kind == SINK {
                                // A gas that sinks and cannot go down flows along its row,
                                // towards the pixels the step has been to. If within a few
                                // pixels that way there is a place to drop, over open pixels,
                                // it heads for it: so it runs down a slope and a pile of it
                                // spreads into a pool. Otherwise it drifts half the time.
                                // In wind it is blown downwind, as often as the wind says.
                                let blown = wind_odds > 0 && dice(x, y, turn, 34) < wind_odds;
                                let at = x as isize + if blown { wind_dir } else { back };
                                if at < 0 || at as usize >= w || !open(y * w + at as usize) {
                                    StepMove::Stay
                                } else {
                                    let drop = blown
                                        || (1..=GAS_LOOK as isize)
                                            .map(|far| x as isize + back * far)
                                            .take_while(|&ax| ax >= 0 && (ax as usize) < w && open(y * w + ax as usize))
                                            .any(|ax| open((y + 1) * w + ax as usize));
                                    if !drop && !coin(x, y, turn ^ 0x5bd1_e995) {
                                        StepMove::Wait
                                    } else {
                                        StepMove::To(at as usize + y * w)
                                    }
                                }
                            } else {
                                StepMove::Stay
                            }
                        };
                        let to = match decision {
                            StepMove::To(to) => to,
                            StepMove::Wait => {
                                grid.wake_pixel_next(x, y);
                                continue;
                            }
                            StepMove::Stay => continue,
                        };
                        let (to_x, to_y) = grid.swap_in_step(from, to, &mut area);
                        // Its heat, moisture and charge go with it.
                        if fields.regions_in_use() > 0 {
                            fields.swap((x, y), (to_x, to_y));
                        }
                        if to_y / REGION == region_row {
                            grid.note_region_found(to_x / REGION);
                        }
                        moved += 1;
                        if kind == FLUID {
                            events.flowed((x, y), (to_x, to_y), Material::from_number(made_of));
                        } else if kind == POWDER {
                            // It has landed if it fell straight down and what is under it
                            // now holds it, and is not powder still falling: rows are taken
                            // from the bottom up, so what is under it has had its move.
                            if to == below {
                                let under = to + w;
                                let holds = under >= w * h || {
                                    let solidity = grid.alpha(under);
                                    let under_mat = grid.material_id(under) as usize;
                                    let firm = solidity > LIQUID || (solidity == LIQUID && density[under_mat] >= heavy);
                                    firm && !(kinds[under_mat] == POWDER && events.powder_moved_into(to_x, to_y + 1))
                                };
                                if holds {
                                    events.note(MaterialEvent::Landed, to_x, to_y, Material::from_number(made_of));
                                }
                            }
                            events.powder_moved(to_x, to_y);
                        }
                        streak = if streak_end as isize == x as isize + back { streak + 1 } else { 1 };
                        streak_end = x;
                        if to as isize == from as isize - back {
                            moved_ahead = to;
                        }
                    }
                }
            }
            grid.finish_row_found(region_row);
        }
        // Gases that rise, in a second pass from the top down, so that none rises twice in
        // a step. It runs only once the terrain has held such a gas.
        if above {
            moved += flow_above(moved_above, grid, materials, fields, wind_dir, wind_odds, turn, &mut area);
        } else if grid.has_rising_gas() {
            for region_row in 0..down {
                if !grid.row_has_awake(region_row) {
                    continue;
                }
                for y in region_row * REGION..((region_row + 1) * REGION).min(h) {
                    let mut moved_ahead = usize::MAX;
                    for n in 0..across {
                        let region = if leftward { across - 1 - n } else { n };
                        if !grid.region_active(region_row, region) {
                            continue;
                        }
                        let (left, right) = (region * REGION, ((region + 1) * REGION).min(w));
                        for m in 0..right - left {
                            let x = if leftward { right - 1 - m } else { left + m };
                            let from = y * w + x;
                            let made_of = grid.material_id(from) as usize;
                            if kinds[made_of] != RISE || from == moved_ahead {
                                continue;
                            }
                            // It thins away, by its own throw, and keeps its region awake
                            // while it may.
                            if fades[made_of] > 0 {
                                if dice(x, y, turn, 33) < fades[made_of] {
                                    grid.clear_in_step(from, &mut area);
                                    grid.wake_in_step(x as u32, y as u32, x as u32 + 1, y as u32 + 1, true);
                                    moved += 1;
                                    continue;
                                }
                                grid.wake_pixel_next(x, y);
                            }
                            // What it can rise into: empty space, and anything heavier that
                            // is not solid, which takes its place: so it bubbles up
                            // through water and a lighter gas rises through a heavier one.
                            let light = density[made_of];
                            let decision = {
                                let open = |pixel: usize| {
                                    let solidity = grid.alpha(pixel);
                                    solidity == 0 || (solidity == LIQUID && density[grid.material_id(pixel) as usize] > light)
                                };
                                // In wind it is blown a pixel downwind as it rises, as often as
                                // the wind says: up and along if it can, else along.
                                let side = x as isize + wind_dir;
                                let blown = if wind_odds > 0 && side >= 0 && (side as usize) < w && dice(x, y, turn, 34) < wind_odds {
                                    let along = (y * w) as isize + side;
                                    if open(along as usize) && y > 0 && open((along - w as isize) as usize) {
                                        Some((along - w as isize) as usize)
                                    } else if open(along as usize) {
                                        Some(along as usize)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                let up = y > 0 && open(from - w);
                                let to_left = !up && y > 0 && x > 0 && open(from - 1) && open(from - w - 1);
                                let to_right = !up && y > 0 && x + 1 < w && open(from + 1) && open(from - w + 1);
                                if let Some(to) = blown {
                                    StepMove::To(to)
                                } else if up {
                                    StepMove::To(from - w)
                                } else if to_left || to_right {
                                    StepMove::To(if to_left && (!to_right || coin(x, y, turn)) { from - w - 1 } else { from - w + 1 })
                                } else {
                                    // Under a ceiling it drifts along its row, towards the pixels
                                    // this pass has been to, half the time: so it spreads out
                                    // under a roof and, sooner or later, finds a gap.
                                    let at = x as isize + back;
                                    if at < 0 || at as usize >= w || !open(y * w + at as usize) {
                                        StepMove::Stay
                                    } else if !coin(x, y, turn ^ 0x5bd1_e995) {
                                        StepMove::Wait
                                    } else {
                                        StepMove::To(at as usize + y * w)
                                    }
                                }
                            };
                            let to = match decision {
                                StepMove::To(to) => to,
                                StepMove::Wait => {
                                    grid.wake_pixel_next(x, y);
                                    continue;
                                }
                                StepMove::Stay => continue,
                            };
                            let (to_x, to_y) = grid.swap_in_step(from, to, &mut area);
                            if fields.regions_in_use() > 0 {
                                fields.swap((x, y), (to_x, to_y));
                            }
                            moved += 1;
                            if to as isize == from as isize - back {
                                moved_ahead = to;
                            }
                        }
                    }
                }
            }
        }
        grid.commit_area(area);
        moved
    }
}

/// How liquids and gases move in a world seen from above (SPEC 13.3), a pass after the
/// rest of the step. There is no down: nothing falls or rises.
///
/// - A **gas** steps to an empty pixel beside it, a way chosen by its dice or, as often as
///   the wind says, downwind; so it spreads in every direction and drifts. A gas that
///   rises thins away here as it would rising.
/// - A **liquid** stays where it lies. With no depth to a pixel there is nothing to run
///   downhill; it spreads as it is poured instead (`Terrain::pour`), to the empty pixels
///   nearest the pour, held by walls.
///
/// Rows go from the top down, each the way the step goes; a pixel moved into is marked so
/// that nothing moves twice in a step.
#[allow(clippy::too_many_arguments)]
fn flow_above(
    moved_above: &mut Vec<u64>,
    grid: &mut PixelGrid,
    materials: &MaterialTable,
    fields: &mut Fields,
    wind_dir: isize,
    wind_odds: u32,
    turn: u64,
    area: &mut DirtyArea,
) -> u32 {
    let (w, h) = (grid.width() as usize, grid.height() as usize);
    let (kinds, fades) = (&materials.kinds, &materials.fades);
    let words = (w * h).div_ceil(64);
    moved_above.clear();
    moved_above.resize(words, 0);
    let marked = |bits: &[u64], i: usize| bits[i / 64] & (1 << (i % 64)) != 0;
    let mark = |bits: &mut [u64], i: usize| bits[i / 64] |= 1 << (i % 64);
    let (across, down) = grid.region_dims();
    let leftward = turn & 1 == 1;
    let mut moved = 0;
    const WAYS: [(isize, isize); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
    let at = |x: usize, y: usize, (dx, dy): (isize, isize)| {
        let (nx, ny) = (x as isize + dx, y as isize + dy);
        (nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h).then(|| ny as usize * w + nx as usize)
    };
    for region_row in 0..down {
        if !grid.row_has_awake(region_row) {
            continue;
        }
        for y in region_row * REGION..((region_row + 1) * REGION).min(h) {
            for n in 0..across {
                let region = if leftward { across - 1 - n } else { n };
                if !grid.region_active(region_row, region) {
                    continue;
                }
                let (left, right) = (region * REGION, ((region + 1) * REGION).min(w));
                for m in 0..right - left {
                    let x = if leftward { right - 1 - m } else { left + m };
                    let from = y * w + x;
                    if marked(moved_above, from) || grid.alpha(from) == 0 {
                        continue;
                    }
                    let made_of = grid.material_id(from) as usize;
                    let kind = kinds[made_of];
                    let to = match kind {
                        RISE | SINK => {
                            // A gas that sinks has thinned in the step before this pass.
                            if kind == RISE && fades[made_of] > 0 {
                                if dice(x, y, turn, 33) < fades[made_of] {
                                    grid.clear_in_step(from, area);
                                    grid.wake_in_step(x as u32, y as u32, x as u32 + 1, y as u32 + 1, true);
                                    moved += 1;
                                    continue;
                                }
                                grid.wake_pixel_next(x, y);
                            }
                            let way = if wind_odds > 0 && dice(x, y, turn, 34) < wind_odds { (wind_dir, 0) } else { WAYS[(dice(x, y, turn, 36) & 3) as usize] };
                            match at(x, y, way).filter(|&t| grid.alpha(t) == 0) {
                                Some(t) => t,
                                None => {
                                    // Hemmed in this way: it tries again next step while any
                                    // way is open.
                                    if WAYS.iter().any(|&way| at(x, y, way).is_some_and(|t| grid.alpha(t) == 0)) {
                                        grid.wake_pixel_next(x, y);
                                    }
                                    continue;
                                }
                            }
                        }
                        _ => continue,
                    };
                    let (to_x, to_y) = grid.swap_in_step(from, to, area);
                    if fields.regions_in_use() > 0 {
                        fields.swap((x, y), (to_x, to_y));
                    }
                    mark(moved_above, to);
                    mark(moved_above, from);
                    moved += 1;
                }
            }
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "save")]
    #[test]
    fn a_material_row_saves_its_anchor_flag_only_where_it_differs_from_the_rows_default() {
        let bedrock = MaterialTable::built_in_defs()[Material::Bedrock.id() as usize];
        let girder = MaterialDef { anchor: true, ..MaterialDef::new("girder", Phase::Static, 220) };
        assert!(bedrock.anchor && !MaterialDef::new("plain", Phase::Static, 200).anchor);
        // (the row, its default, what is written)
        for (row, default, written) in [
            (bedrock, true, None),
            (MaterialDef { anchor: false, ..bedrock }, true, Some(false)),
            (girder, false, Some(true)),
            (MaterialDef { anchor: false, ..girder }, false, None),
        ] {
            let save = material_def_to(&row, default, None, [0.0; 3]);
            assert_eq!(save.anchor, written, "{} with a default of {default}", row.name);
            let json = serde_json::to_string(&save).unwrap();
            assert_eq!(json.contains("anchor"), written.is_some(), "{json}");
            let loaded: MaterialDefSave = serde_json::from_str(&json).unwrap();
            assert_eq!(material_def_from(&loaded, default, None, [0.0; 3]).anchor, row.anchor);
        }
    }

    #[test]
    fn built_in_liquids_have_distinct_liquid_surface_profiles() {
        let table = MaterialTable::new();
        let water = table.get(Material::Water).effective_liquid_surface();
        let lava = table.get(Material::Lava).effective_liquid_surface();
        let oil = table.get(Material::Oil).effective_liquid_surface();
        let burning_oil = table.get(Material::BurningOil).effective_liquid_surface();
        let acid = table.get(Material::Acid).effective_liquid_surface();

        // Water: lively ±1 px swell, fast impulses, bright meniscus, moderate gloss, no fizz/emissive crest.
        assert!(water.idle_amp >= 0.9 && water.idle_speed >= 0.9 && water.wind_scale >= 0.9);
        assert!(water.impulse_scale >= 0.9 && water.impulse_speed >= 0.9 && water.impulse_damping <= 1.1);
        assert!(water.meniscus > 0.5 && water.gloss > 0.4 && water.shimmer > 0.05 && water.depth_tint > 0.1);
        assert_eq!(water.fizz, 0.0);
        assert_eq!(water.emissive_crest, 0.0);

        // Lava: slow heavy viscous heave, heavily damped slow impulses, zero white foam/gloss, glowing crests.
        assert!(lava.idle_amp < water.idle_amp && lava.idle_speed < water.idle_speed * 0.5);
        assert!(lava.wind_scale < water.wind_scale * 0.3);
        assert!(lava.impulse_speed < water.impulse_speed * 0.6 && lava.impulse_damping > water.impulse_damping * 1.8);
        assert_eq!(lava.meniscus, 0.0, "Lava must have zero white foam meniscus");
        assert_eq!(lava.gloss, 0.0, "Lava must have zero specular gloss");
        assert!(lava.emissive_crest > 0.2, "Lava must have glowing crest modulation");
        assert_eq!(lava.fizz, 0.0);

        // Oil: slow damped viscous waves, high slick specular gloss catching lights, subdued meniscus.
        assert!(oil.idle_amp < water.idle_amp && oil.idle_speed < water.idle_speed * 0.7);
        assert!(oil.impulse_speed < water.impulse_speed && oil.impulse_damping > water.impulse_damping * 1.3);
        assert!(oil.gloss > water.gloss && oil.gloss >= 0.85, "Oil must be glossier than Water");
        assert!(oil.meniscus > 0.0 && oil.meniscus < water.meniscus);
        assert_eq!(oil.fizz, 0.0);
        assert_eq!(oil.emissive_crest, 0.0);

        // BurningOil: viscous oil motion with glowing crest modulation and no white foam.
        assert_eq!(burning_oil.meniscus, 0.0);
        assert!(burning_oil.emissive_crest > 0.2);

        // Acid: lively ripples plus surface effervescence/fizz pops.
        assert!(acid.idle_speed > water.idle_speed && acid.impulse_speed >= water.impulse_speed);
        assert!(acid.fizz > 0.5, "Acid must have effervescent surface fizz");
        assert!(acid.meniscus > 0.5);
    }

    #[test]
    fn custom_liquid_derives_surface_from_drag_and_glow_and_supports_builder_override() {
        let thin = MaterialDef { drag: 0.12, glow: 0.0, ..MaterialDef::new("Thin", Phase::Liquid, 100) };
        let thick = MaterialDef { drag: 0.60, glow: 0.0, ..MaterialDef::new("Thick", Phase::Liquid, 140) };
        let magma = MaterialDef { drag: 0.50, glow: 0.85, ..MaterialDef::new("Magma", Phase::Liquid, 210) };

        assert_eq!(thin.liquid_surface, None, "MaterialDef::new leaves liquid_surface as None for auto-derivation");
        let s_thin = thin.effective_liquid_surface();
        let s_thick = thick.effective_liquid_surface();
        let s_magma = magma.effective_liquid_surface();

        // Higher drag -> slower, smaller, more damped waves.
        assert!(s_thick.idle_amp < s_thin.idle_amp);
        assert!(s_thick.idle_speed < s_thin.idle_speed);
        assert!(s_thick.wind_scale < s_thin.wind_scale);
        assert!(s_thick.impulse_scale < s_thin.impulse_scale);
        assert!(s_thick.impulse_speed < s_thin.impulse_speed);
        assert!(s_thick.impulse_damping > s_thin.impulse_damping);
        assert_eq!(s_thin.emissive_crest, 0.0);
        assert_eq!(s_thick.emissive_crest, 0.0);

        // Higher glow -> glowing crest modulation and zero white meniscus / gloss.
        assert!(s_magma.emissive_crest > 0.25);
        assert_eq!(s_magma.meniscus, 0.0);
        assert_eq!(s_magma.gloss, 0.0);

        // Fluent `.surface(...)` override takes precedence over auto-derivation.
        let custom = LiquidSurface { fizz: 0.9, gloss: 0.95, idle_speed: 1.5, ..LiquidSurface::WATER };
        let potion = MaterialDef::new("Potion", Phase::Liquid, 105).surface(custom);
        assert_eq!(potion.liquid_surface, Some(custom));
        assert_eq!(potion.effective_liquid_surface(), custom);
    }

    #[test]
    fn liquid_surface_packs_into_gpu_materials_uniform_and_bumps_generation() {
        let mut table = MaterialTable::new();
        let gen0 = table.see_through_gen;
        let packed = table.gpu_materials();

        // Verify built-in Water, Lava, Oil, Acid rows are packed into liquid_a/b/c.
        let check_row = |m: Material, expected: LiquidSurface| {
            let id = m.id() as usize;
            assert_eq!(packed.liquid_a[id], [expected.idle_amp, expected.idle_speed, expected.wind_scale, expected.impulse_scale]);
            assert_eq!(packed.liquid_b[id], [expected.impulse_speed, expected.impulse_damping, expected.meniscus, expected.gloss]);
            assert_eq!(packed.liquid_c[id], [expected.shimmer, expected.depth_tint, expected.fizz, expected.emissive_crest]);
        };
        check_row(Material::Water, LiquidSurface::WATER);
        check_row(Material::Lava, LiquidSurface::LAVA);
        check_row(Material::Oil, LiquidSurface::OIL);
        check_row(Material::Acid, LiquidSurface::ACID);

        // Redefining a material with a custom surface updates the packed uniform and its version.
        let custom = LiquidSurface { idle_amp: 0.4, fizz: 0.7, ..LiquidSurface::WATER };
        let custom_mat = table.define(MaterialDef::new("Fizz", Phase::Liquid, 100).surface(custom)).unwrap();
        assert_ne!(table.see_through_gen, gen0);
        let id = custom_mat.id() as usize;
        assert_eq!(table.gpu_materials().liquid_a[id][0], 0.4);
        assert_eq!(table.gpu_materials().liquid_c[id][2], 0.7);
    }

    #[cfg(feature = "save")]
    #[test]
    fn liquid_surface_save_omits_defaults_round_trips_overrides_and_rejects_invalid() {
        let water_def = MaterialTable::built_in_defs()[Material::Water.id() as usize];
        let custom_auto = MaterialDef { drag: 0.4, ..MaterialDef::new("Honey", Phase::Liquid, 130) };
        let override_surf = LiquidSurface { idle_amp: 0.3, fizz: 0.6, ..LiquidSurface::OIL };
        let custom_explicit = MaterialDef::new("Soda", Phase::Liquid, 100).surface(override_surf);

        // Built-in row with unchanged surface omits `liquid_surface` in JSON.
        let water_save = material_def_to(&water_def, water_def.anchor, water_def.liquid_surface, water_def.light_absorb);
        assert!(water_save.liquid_surface.is_none());
        let water_json = serde_json::to_string(&water_save).unwrap();
        assert!(!water_json.contains("liquid_surface"), "{water_json}");
        let loaded_water: MaterialDefSave = serde_json::from_str(&water_json).unwrap();
        assert_eq!(material_def_from(&loaded_water, water_def.anchor, water_def.liquid_surface, water_def.light_absorb).liquid_surface, water_def.liquid_surface);

        // Custom auto-derived row omits `liquid_surface` in JSON and restores as `None`.
        let auto_save = material_def_to(&custom_auto, false, None, [0.0; 3]);
        assert!(auto_save.liquid_surface.is_none());
        let auto_json = serde_json::to_string(&auto_save).unwrap();
        assert!(!auto_json.contains("liquid_surface"), "{auto_json}");
        let loaded_auto: MaterialDefSave = serde_json::from_str(&auto_json).unwrap();
        assert_eq!(material_def_from(&loaded_auto, false, None, [0.0; 3]).liquid_surface, None);

        // Custom explicit override serializes and round-trips cleanly.
        let mut table = MaterialTable::new();
        let soda = table.define(custom_explicit).unwrap();
        let honey = table.define(custom_auto).unwrap();
        let water_override = LiquidSurface { idle_speed: 2.0, ..LiquidSurface::WATER };
        table.redefine(Material::Water, water_def.surface(water_override));

        let (custom_saves, redef_saves, rx_saves) = table.to_save();
        MaterialTable::check_save(&custom_saves, &redef_saves, rx_saves.as_deref()).unwrap();

        let mut restored = MaterialTable::new();
        restored.load_save(&custom_saves, &redef_saves, rx_saves.as_deref());
        assert_eq!(restored.get(soda).liquid_surface, Some(override_surf));
        assert_eq!(restored.get(honey).liquid_surface, None);
        assert_eq!(restored.get(Material::Water).liquid_surface, Some(water_override));

        // Invalid (NaN, Inf, negative) liquid_surface values are rejected by check_save.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1] {
            let mut bad_custom = custom_saves.clone();
            bad_custom[0].liquid_surface.as_mut().unwrap().idle_amp = bad;
            assert!(MaterialTable::check_save(&bad_custom, &redef_saves, rx_saves.as_deref()).is_err(), "bad idle_amp={bad}");

            let mut bad_redef = redef_saves.clone();
            bad_redef[0].1.liquid_surface.as_mut().unwrap().impulse_damping = bad;
            assert!(MaterialTable::check_save(&custom_saves, &bad_redef, rx_saves.as_deref()).is_err(), "bad impulse_damping={bad}");
        }
    }

    #[test]
    fn the_flame_row_marks_the_materials_that_burn() {
        let mut table = MaterialTable::new();
        let flame = |table: &MaterialTable, m: Material| table.gpu_materials().flame[m.id() as usize];
        for m in [Material::Fire, Material::BurningGrass] {
            assert_eq!(flame(&table, m), [1.0, 0.0, 0.0, 0.0], "{m:?}");
        }
        for m in [Material::Rock, Material::Wood, Material::Water, Material::Smoke] {
            assert_eq!(flame(&table, m), [0.0; 4], "{m:?}");
        }
        let ember = table.define(MaterialDef { burn_heat: 60, burn: 0.01, ..MaterialDef::new("ember", Phase::Static, 200) }).unwrap();
        assert_eq!(flame(&table, ember), [1.0, 0.0, 0.0, 0.0]);
        table.redefine(Material::Fire, MaterialDef { burn_heat: 0, ..*table.get(Material::Fire) });
        assert_eq!(flame(&table, Material::Fire), [0.0; 4], "a row that no longer burns");
        table.redefine(Material::Rock, MaterialDef { burn_heat: 60, burn: 0.01, ..*table.get(Material::Rock) });
        assert_eq!(flame(&table, Material::Rock), [0.0; 4], "an empty pixel reads as material 0, so it is never a flame");
    }

    #[cfg(feature = "save")]
    #[test]
    fn a_fire_saves_what_it_feeds_the_fluid_only_where_it_differs_from_the_default() {
        let json = serde_json::to_string(&Fire::default().to_save()).unwrap();
        assert!(!json.contains("fluid"), "{json}");
        assert_eq!(Fire::from_save(&serde_json::from_str(&json).unwrap()), Fire::default(), "a save from before the fields existed");

        let dry = Fire { fluid_smoke: 0.0, fluid_heat: 0.5, ..Fire::default() };
        let json = serde_json::to_string(&dry.to_save()).unwrap();
        assert!(json.contains("fluid_smoke") && json.contains("fluid_heat"), "{json}");
        assert_eq!(Fire::from_save(&serde_json::from_str(&json).unwrap()), dry);
    }
}
