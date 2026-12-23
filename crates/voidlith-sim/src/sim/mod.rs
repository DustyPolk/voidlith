//! The simulation kit (SPEC.md section 15): optional containers for game state that never
//! allocate once they are warm and can be saved and restored as a whole.
//!
//! - `Pool<T>`: a fixed number of slots with handles that know when their item is gone.
//! - `FrameArena`: scratch memory for one tick, emptied by the engine at the start of each.
//! - `Rewind<W>`: a ring of saved copies of a world, to go back in time.
//! - `EditLog<T>`: an undo log for an array too large to copy every tick.
//! - `FogMap`: a deterministic, fixed-capacity CPU Fog of War explored bitset (`128 × 128` cells).
//! - `Meadow`: the tufts of tall grass baked from ground pixels, with no GPU (ADR-0011).
//! - `Footsteps`: where characters trod lately, so grass springs back behind them.
//! - `PushField`: a deterministic, fixed-capacity CPU Push Field of decaying velocity impulses.
//! - `Rope`: a deterministic, fixed-capacity CPU Verlet rope rendered as line, ribbon, or chain.
//! - `WaterSurface`: a deterministic, fixed-capacity CPU 1D spring-wave water surface.
//! - `StateHash`: one number for a whole state, to tell whether two runs agree.

mod arena;
mod editlog;
mod fog;
mod footsteps;
mod meadow;
mod pool;
#[doc(hidden)]
pub mod push;
#[cfg(feature = "rewind")]
mod rewind;
mod rope;
mod water;

/// Fixed-capacity actor pool: movement, collisions, animation, sensing, and burning.
#[cfg(feature = "sim-actors")]
pub mod actors {
    pub use crate::actors::*;
}
/// Localized time bubbles that slow, speed up, or freeze regions of the world.
pub mod bubbles {
    pub use crate::bubbles::*;
}
/// 2D pixel-snapped camera with follow, bounds, and look-ahead.
pub mod camera {
    pub use crate::camera::*;
}
/// Linear and sRGB colour helpers.
pub mod color {
    pub use crate::color::*;
}
/// Pooled gameplay effects: camera shake, flashes, shockwaves, impacts, and script primitives.
pub mod fx {
    pub use crate::fx::*;
}
/// Persistent world lights and deterministic CPU light queries.
pub mod lights {
    pub use crate::lights::*;
}
/// Flat pixel-font localization tables, `{name}` interpolation, and offline validation (ADR-0016).
pub mod locale {
    pub use crate::locale::*;
}
/// Gameplay noise propagation and actor hearing.
#[cfg(feature = "sim-actors")]
pub mod noise {
    pub use crate::noise::*;
}
/// Player-owned local preferences and presentation-only comfort overrides (ADR-0015).
pub mod prefs {
    pub use crate::prefs::*;
}
/// The custom materials scripts make: WGSL slots and the uniform block each reads.
#[cfg(feature = "sim-actors")]
pub mod script_materials {
    pub use crate::script_materials::*;
}
/// Deterministic simulation clock and random number generator.
pub mod time {
    pub use crate::time::*;
}
/// Screen transitions and wipes.
pub mod transition {
    pub use crate::transition::*;
}
/// Easing curves and tween helpers.
pub mod tween {
    pub use crate::tween::*;
}
/// Deterministic weather simulation: climate, wind, rain, snow, lightning, and day cycle.
#[cfg(feature = "sim-weather")]
pub mod weather {
    pub use crate::weather::*;
}
/// How many threads the simulation may use.
pub mod workers {
    pub use crate::workers::*;
}

#[cfg(feature = "save")]
pub use crate::sim_state::SimSave;
pub use crate::view::View;
#[cfg(feature = "rewind")]
pub use crate::sim_state::SimSnapshot;
pub use crate::sim_state::{ActorsSlot, SimState, WeatherSlot, WorldSlot};
pub use crate::step_sim::{SimHost, forward_tick, step_sim, step_sim_or_held};
pub use arena::FrameArena;
pub use editlog::EditLog;
pub use fog::{FOG_MAP_SIZE, FogMap};
pub use footsteps::{Footsteps, MAX_TRACKS, STEPS_PER_TRACK};
pub use meadow::{BandView, MAX_MEADOW_ROWS, MAX_MEADOW_SPACING, MAX_TUFT_VARIANTS, Meadow, MeadowPlan, RowIndex, Tuft};
pub use pool::{Handle, Pool};
pub use push::{MAX_PUSHES, PushField, PushKind};
#[cfg(feature = "rewind")]
pub use rewind::Rewind;
pub use rope::{MAX_ROPE_NODES, Rope, RopeStyle};
pub use water::{MAX_WATER_COLS, WaterSurface};

/// Builds one 64-bit number from everything written to it (FNV-1a). Two states that hash
/// the same are, for the purposes of tests and replays, the same state.
#[derive(Copy, Clone, Debug)]
pub struct StateHash(u64);

impl Default for StateHash {
    fn default() -> Self {
        StateHash::new()
    }
}

impl StateHash {
    pub fn new() -> StateHash {
        StateHash(0xcbf2_9ce4_8422_2325)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Any plain-data value, by its bytes.
    pub fn write_pod<T: bytemuck::NoUninit>(&mut self, value: &T) {
        self.write(bytemuck::bytes_of(value));
    }

    /// Anything printable with `{:?}`, by its printed form. Two values that print the same
    /// hash the same. Slower than `write_pod`; for types that are not plain data.
    pub fn write_debug<T: std::fmt::Debug>(&mut self, value: &T) {
        use std::fmt::Write;
        let _ = write!(self, "{value:?}");
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// Text written to the hash is hashed, not stored, so formatting into it allocates nothing.
impl std::fmt::Write for StateHash {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.write(s.as_bytes());
        Ok(())
    }
}
