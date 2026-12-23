//! Keyboard, mouse, and gamepad input state (re-exported from `voidlith-sim`) plus
//! `gilrs` gamepad polling (`gamepad`, behind the `gamepad` feature).

/// Gamepad polling via `gilrs` (feature `gamepad`).
#[cfg(feature = "gamepad")]
pub mod gamepad {
    pub use crate::gamepad::*;
}

pub use voidlith_sim::input::*;
