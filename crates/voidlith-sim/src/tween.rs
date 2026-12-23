//! Tweens: a value that moves from one setting to another over a number of ticks
//! (SPEC.md section 10.1). Plain data: a tween holds no clock, you ask it for its value at a tick.

use crate::color::Color;
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// A type a tween can move between two values of.
pub trait Lerp: Copy {
    /// The value `t` of the way from `self` to `to`. `t` may leave 0..1 for curves that overshoot.
    fn lerp(self, to: Self, t: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(self, to: f32, t: f32) -> f32 {
        self + (to - self) * t
    }
}

impl Lerp for Vec2 {
    fn lerp(self, to: Vec2, t: f32) -> Vec2 {
        self + (to - self) * t
    }
}

impl Lerp for Color {
    fn lerp(self, to: Color, t: f32) -> Color {
        Color::lerp(self, to, t)
    }
}

/// The shape of the movement: how far along a tween is after a given share of its time.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub enum Ease {
    /// The same speed all the way.
    #[default]
    Linear,
    /// Starts slowly.
    InQuad,
    /// Ends slowly.
    OutQuad,
    /// Starts and ends slowly.
    InOutQuad,
    /// Like `InQuad`, more so.
    InCubic,
    /// Like `OutQuad`, more so.
    OutCubic,
    /// Like `InOutQuad`, more so.
    InOutCubic,
    /// Goes a little past the end and comes back.
    OutBack,
    /// Jumps in this many equal steps instead of moving smoothly.
    Steps(u8),
}

impl Ease {
    /// The first index of `Steps(n)`: `STEPS_BASE + n`. The eight smooth curves take 0 to 7.
    pub const STEPS_BASE: u32 = 100;

    /// The number scripts name this curve by: 0 to 7 for the smooth curves in the order of
    /// the enum, and `STEPS_BASE + n` for `Steps(n)`.
    pub fn index(self) -> u32 {
        match self {
            Ease::Linear => 0,
            Ease::InQuad => 1,
            Ease::OutQuad => 2,
            Ease::InOutQuad => 3,
            Ease::InCubic => 4,
            Ease::OutCubic => 5,
            Ease::InOutCubic => 6,
            Ease::OutBack => 7,
            Ease::Steps(n) => Ease::STEPS_BASE + n as u32,
        }
    }

    /// The curve `index` names, or `None` for a number `index` never returns.
    pub fn from_index(index: u32) -> Option<Ease> {
        Some(match index {
            0 => Ease::Linear,
            1 => Ease::InQuad,
            2 => Ease::OutQuad,
            3 => Ease::InOutQuad,
            4 => Ease::InCubic,
            5 => Ease::OutCubic,
            6 => Ease::InOutCubic,
            7 => Ease::OutBack,
            n if (Ease::STEPS_BASE..=Ease::STEPS_BASE + u8::MAX as u32).contains(&n) => Ease::Steps((n - Ease::STEPS_BASE) as u8),
            _ => return None,
        })
    }

    /// Maps a share of the time, 0..1, to a share of the way.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let u = 1.0 - t;
        match self {
            Ease::Linear => t,
            Ease::InQuad => t * t,
            Ease::OutQuad => 1.0 - u * u,
            Ease::InOutQuad => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - 2.0 * u * u
                }
            }
            Ease::InCubic => t * t * t,
            Ease::OutCubic => 1.0 - u * u * u,
            Ease::InOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - 4.0 * u * u * u
                }
            }
            Ease::OutBack => {
                const BACK: f32 = 1.70158;
                1.0 - (BACK + 1.0) * u * u * u + BACK * u * u
            }
            Ease::Steps(n) => {
                let n = n.max(1) as f32;
                (t * n).floor() / n
            }
        }
    }
}

/// A value that goes from `from` to `to` over `ticks` ticks, along an easing curve.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Tween<T> {
    pub from: T,
    pub to: T,
    pub ticks: u32,
    pub ease: Ease,
}

/// A tween from `from` to `to` over `ticks` ticks, at an even speed. Add `.ease(..)` for a curve.
pub fn tween<T: Lerp>(from: T, to: T, ticks: u32) -> Tween<T> {
    Tween { from, to, ticks, ease: Ease::Linear }
}

impl<T: Lerp> Tween<T> {
    /// A value that does not change but still lasts `ticks` ticks, to keep an effect alive that long.
    pub fn hold(value: T, ticks: u32) -> Tween<T> {
        Tween { from: value, to: value, ticks, ease: Ease::Linear }
    }

    pub fn ease(mut self, ease: Ease) -> Tween<T> {
        self.ease = ease;
        self
    }

    /// The value `tick` ticks after the start. `tick` may be fractional, for drawing between
    /// two ticks. Before the start it is `from`; from `ticks` on it is `to`, up to the f32
    /// rounding of `from + (to - from) * 1`.
    pub fn at(&self, tick: f32) -> T {
        if self.ticks == 0 {
            return self.to;
        }
        self.from.lerp(self.to, self.ease.apply(tick / self.ticks as f32))
    }

    /// Has the tween reached its end `tick` ticks after the start?
    pub fn done(&self, tick: u32) -> bool {
        tick >= self.ticks
    }
}

/// A plain value is a tween that stays there and takes no time.
impl<T: Lerp> From<T> for Tween<T> {
    fn from(value: T) -> Tween<T> {
        Tween { from: value, to: value, ticks: 0, ease: Ease::Linear }
    }
}

/// World Save DTO for [`Ease`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EaseSave {
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    OutBack,
    Steps(u8),
}

/// World Save DTO for [`Tween<f32>`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TweenF32Save {
    pub from: f32,
    pub to: f32,
    pub ticks: u32,
    pub ease: EaseSave,
}

/// World Save DTO for [`Tween<Vec2>`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TweenVec2Save {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub ticks: u32,
    pub ease: EaseSave,
}

/// World Save DTO for [`Tween<Color>`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TweenColorSave {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub ticks: u32,
    pub ease: EaseSave,
}

#[cfg(feature = "save")]
impl Ease {
    /// Converts this easing curve into its World Save representation.
    pub fn to_save(self) -> EaseSave {
        match self {
            Ease::Linear => EaseSave::Linear,
            Ease::InQuad => EaseSave::InQuad,
            Ease::OutQuad => EaseSave::OutQuad,
            Ease::InOutQuad => EaseSave::InOutQuad,
            Ease::InCubic => EaseSave::InCubic,
            Ease::OutCubic => EaseSave::OutCubic,
            Ease::InOutCubic => EaseSave::InOutCubic,
            Ease::OutBack => EaseSave::OutBack,
            Ease::Steps(n) => EaseSave::Steps(n),
        }
    }

    /// Reconstructs an [`Ease`] from its World Save representation.
    pub fn from_save(save: &EaseSave) -> Ease {
        match *save {
            EaseSave::Linear => Ease::Linear,
            EaseSave::InQuad => Ease::InQuad,
            EaseSave::OutQuad => Ease::OutQuad,
            EaseSave::InOutQuad => Ease::InOutQuad,
            EaseSave::InCubic => Ease::InCubic,
            EaseSave::OutCubic => Ease::OutCubic,
            EaseSave::InOutCubic => Ease::InOutCubic,
            EaseSave::OutBack => Ease::OutBack,
            EaseSave::Steps(n) => Ease::Steps(n),
        }
    }
}

#[cfg(feature = "save")]
impl Tween<f32> {
    /// Converts this scalar tween into its World Save representation.
    pub fn to_save(&self) -> TweenF32Save {
        TweenF32Save { from: self.from, to: self.to, ticks: self.ticks, ease: self.ease.to_save() }
    }

    /// Reconstructs a [`Tween<f32>`] from its World Save representation.
    pub fn from_save(save: &TweenF32Save) -> Tween<f32> {
        Tween { from: save.from, to: save.to, ticks: save.ticks, ease: Ease::from_save(&save.ease) }
    }
}

#[cfg(feature = "save")]
impl Tween<Vec2> {
    /// Converts this 2D vector tween into its World Save representation.
    pub fn to_save(&self) -> TweenVec2Save {
        TweenVec2Save { from: self.from.into(), to: self.to.into(), ticks: self.ticks, ease: self.ease.to_save() }
    }

    /// Reconstructs a [`Tween<Vec2>`] from its World Save representation.
    pub fn from_save(save: &TweenVec2Save) -> Tween<Vec2> {
        Tween { from: save.from.into(), to: save.to.into(), ticks: save.ticks, ease: Ease::from_save(&save.ease) }
    }
}

#[cfg(feature = "save")]
impl Tween<Color> {
    /// Converts this colour tween into its World Save representation.
    pub fn to_save(&self) -> TweenColorSave {
        TweenColorSave { from: [self.from.r, self.from.g, self.from.b], to: [self.to.r, self.to.g, self.to.b], ticks: self.ticks, ease: self.ease.to_save() }
    }

    /// Reconstructs a [`Tween<Color>`] from its World Save representation.
    pub fn from_save(save: &TweenColorSave) -> Tween<Color> {
        Tween {
            from: Color::linear(save.from[0], save.from[1], save.from[2]),
            to: Color::linear(save.to[0], save.to[1], save.to[2]),
            ticks: save.ticks,
            ease: Ease::from_save(&save.ease),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tween_starts_at_from_ends_at_to_and_stays_there() {
        let t = tween(2.0, 10.0, 8);
        assert_eq!(t.at(0.0), 2.0);
        assert_eq!(t.at(4.0), 6.0);
        assert_eq!(t.at(8.0), 10.0);
        assert_eq!(t.at(100.0), 10.0);
        assert_eq!(t.at(-3.0), 2.0);
        assert!(!t.done(7) && t.done(8));
        // Between two ticks, for drawing.
        assert_eq!(t.at(0.5), 2.5);
    }

    #[test]
    fn every_curve_starts_at_zero_and_ends_at_one() {
        let curves = [Ease::Linear, Ease::InQuad, Ease::OutQuad, Ease::InOutQuad, Ease::InCubic, Ease::OutCubic, Ease::InOutCubic, Ease::OutBack, Ease::Steps(4)];
        for ease in curves {
            assert!(ease.apply(0.0).abs() < 1e-6, "{ease:?} at 0");
            assert!((ease.apply(1.0) - 1.0).abs() < 1e-6, "{ease:?} at 1");
        }
        // The shapes are what their names say.
        assert!(Ease::InQuad.apply(0.5) < 0.5 && Ease::OutQuad.apply(0.5) > 0.5);
        assert!(Ease::InCubic.apply(0.5) < Ease::InQuad.apply(0.5));
        assert!((Ease::InOutQuad.apply(0.5) - 0.5).abs() < 1e-6 && (Ease::InOutCubic.apply(0.5) - 0.5).abs() < 1e-6);
        assert!((0..=100).any(|i| Ease::OutBack.apply(i as f32 / 100.0) > 1.0), "OutBack overshoots");
        assert_eq!([0.1, 0.3, 0.6, 0.8].map(|t| Ease::Steps(4).apply(t)), [0.0, 0.25, 0.5, 0.75]);
    }

    #[test]
    fn ease_index_round_trips() {
        let curves = [Ease::Linear, Ease::InQuad, Ease::OutQuad, Ease::InOutQuad, Ease::InCubic, Ease::OutCubic, Ease::InOutCubic, Ease::OutBack, Ease::Steps(0), Ease::Steps(4), Ease::Steps(255)];
        for ease in curves {
            assert_eq!(Ease::from_index(ease.index()), Some(ease), "{ease:?}");
        }
        assert_eq!([Ease::Linear.index(), Ease::OutBack.index(), Ease::Steps(4).index()], [0, 7, 104]);
        for gap in [8, 99, 356, u32::MAX] {
            assert_eq!(Ease::from_index(gap), None, "{gap}");
        }
    }

    #[test]
    fn plain_values_colours_and_points_are_tweens_too() {
        let still: Tween<f32> = 3.0.into();
        assert_eq!((still.at(0.0), still.at(50.0), still.ticks), (3.0, 3.0, 0));
        let held = Tween::hold(3.0, 12);
        assert_eq!((held.at(6.0), held.ticks), (3.0, 12));
        let path = tween(Vec2::ZERO, Vec2::new(10.0, -20.0), 10).ease(Ease::OutQuad);
        assert_eq!(path.at(10.0), Vec2::new(10.0, -20.0));
        assert!(path.at(5.0).x > 5.0);
        let fade = tween(Color { r: 1.0, g: 0.0, b: 0.0 }, Color { r: 0.0, g: 0.0, b: 1.0 }, 4);
        let mid = fade.at(2.0);
        assert_eq!((mid.r, mid.g, mid.b), (0.5, 0.0, 0.5));
    }
}
