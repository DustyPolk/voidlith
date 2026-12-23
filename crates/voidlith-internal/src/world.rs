//! Deterministic CPU world state (re-exported from `voidlith-sim`) together with colour
//! cycling (`cycles`) and weather presentation data (`weather_look`) from `voidlith-gfx`.

pub use voidlith_gfx::cycles;
#[cfg(feature = "sim-weather")]
pub use voidlith_gfx::weather_look;
#[cfg(feature = "sim-world")]
pub use voidlith_sim::world::*;
