//! The view (SPEC.md section 7): whether a world is looked at from the side or from above.

#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// How the world is looked at. Chosen once, at start-up (`Config::view` in the engine crate,
/// `World::in_view` for a bare world), and never changed: a world keeps the view it was made in.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize), serde(rename_all = "snake_case"))]
pub enum View {
    /// From the side: +y is down, and things fall that way.
    #[default]
    Side,
    /// From above, in a three-quarter view: the floor is under everything, +y is south.
    TopDown,
}

impl View {
    /// Is there a "down" in the picture? Then actors fall, ride Moving Solids and climb
    /// ledges. Seen from above the floor is under everything, so none of the three happens.
    pub fn falls(self) -> bool {
        self == View::Side
    }

    /// For serde: a World Save names the view only when it is not the side view, so a
    /// side-view save is the bytes it was before there was a view.
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn is_side(&self) -> bool {
        *self == View::Side
    }
}
