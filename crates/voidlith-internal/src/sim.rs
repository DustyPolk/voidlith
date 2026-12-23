//! Deterministic simulation state, containers, and subsystems (re-exported from `voidlith-sim`),
//! plus `RopeDraw` from `voidlith-gfx` for drawing `Rope` onto `Frame`.

pub use voidlith_gfx::RopeDraw;
pub use voidlith_sim::sim::*;

#[cfg(feature = "sim-actors")]
pub use crate::behaviour::{Behaviour, Me, Value, Var};
