//! The way an actor faces (SPEC.md section 15.4): one of eight directions, kept by the actor
//! pool beside each actor and turned by the top-down mover.

use crate::world::walk::DIRECTIONS;
use glam::{IVec2, Vec2};
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// One of eight ways an actor faces. Numbered as `walk::DIRECTIONS`, clockwise from east,
/// with +y down the screen: south is toward the bottom of the picture.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "save", derive(Serialize, Deserialize), serde(rename_all = "snake_case"))]
pub enum Facing {
    East,
    SouthEast,
    #[default]
    South,
    SouthWest,
    West,
    NorthWest,
    North,
    NorthEast,
}

/// tan 22.5 degrees: a velocity leans to a diagonal once its smaller part is more than this
/// share of its larger part.
const DIAGONAL: f32 = 0.414_213_57;

impl Facing {
    /// All eight, in the order of their numbers.
    pub const ALL: [Facing; 8] = [Facing::East, Facing::SouthEast, Facing::South, Facing::SouthWest, Facing::West, Facing::NorthWest, Facing::North, Facing::NorthEast];

    /// The nearest of the eight to `v`, or `None` when `v` is still (neither part over
    /// 0.001, the least an actor moves) or not a number. It compares the two parts and
    /// calls nothing whose answer could differ between machines.
    pub fn of(v: Vec2) -> Option<Facing> {
        let (across, down) = (v.x.abs(), v.y.abs());
        if !v.is_finite() || (across <= 0.001 && down <= 0.001) {
            return None;
        }
        Some(if down <= across * DIAGONAL {
            if v.x > 0.0 { Facing::East } else { Facing::West }
        } else if across <= down * DIAGONAL {
            if v.y > 0.0 { Facing::South } else { Facing::North }
        } else {
            match (v.x > 0.0, v.y > 0.0) {
                (true, true) => Facing::SouthEast,
                (false, true) => Facing::SouthWest,
                (false, false) => Facing::NorthWest,
                (true, false) => Facing::NorthEast,
            }
        })
    }

    /// One pixel, or one cell of the walk map, that way: `walk::DIRECTIONS` at its number.
    pub fn step(self) -> IVec2 {
        DIRECTIONS[self as usize].into()
    }

    /// A vector of length 1 that way: a guard's `light_dir`, or a walk that is as fast on a
    /// diagonal as along an axis.
    pub fn dir(self) -> Vec2 {
        let step = self.step().as_vec2();
        if step.x != 0.0 && step.y != 0.0 { step * std::f32::consts::FRAC_1_SQRT_2 } else { step }
    }

    /// Its name as Lua reads it (`self.facing`) and as a World Save writes it: "east",
    /// "south_east" and so on.
    pub fn name(self) -> &'static str {
        ["east", "south_east", "south", "south_west", "west", "north_west", "north", "north_east"][self as usize]
    }

    /// For serde: a World Save leaves the facing out while it is the default.
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn is_default(&self) -> bool {
        *self == Facing::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_facing_is_the_nearest_to_its_own_direction_and_to_every_velocity_within_22_degrees() {
        for facing in Facing::ALL {
            assert_eq!(Facing::of(facing.dir() * 1.5), Some(facing));
            assert_eq!(Facing::of(facing.step().as_vec2()), Some(facing));
            assert_eq!(Facing::ALL[facing as usize], facing);
            assert!((facing.dir().length() - 1.0).abs() < 1e-6);
            // 20 degrees to either side is still this facing; 25 degrees is the next one round.
            let turned = |degrees: f32| Vec2::from_angle(degrees.to_radians()).rotate(facing.dir());
            assert_eq!((Facing::of(turned(20.0)), Facing::of(turned(-20.0))), (Some(facing), Some(facing)));
            assert_eq!(Facing::of(turned(25.0)), Some(Facing::ALL[(facing as usize + 1) % 8]));
        }
    }

    #[test]
    fn a_still_or_broken_velocity_faces_nowhere() {
        for v in [Vec2::ZERO, Vec2::new(0.001, -0.001), Vec2::new(f32::NAN, 1.0), Vec2::new(1.0, f32::INFINITY)] {
            assert_eq!(Facing::of(v), None, "{v}");
        }
        assert_eq!(Facing::of(Vec2::new(0.002, 0.0)), Some(Facing::East));
    }

    #[test]
    fn names_are_the_snake_case_of_the_variants() {
        let names: Vec<_> = Facing::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names, ["east", "south_east", "south", "south_west", "west", "north_west", "north", "north_east"]);
    }
}
