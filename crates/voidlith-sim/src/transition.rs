//! Transitions between scenes (SPEC 9.10): a palette fade, a mosaic and wipes.
//!
//! A transition covers the picture, holds it covered, and uncovers it again. Its progress
//! is a `Tween` from 0 (clear) to 1 (covered) for the covering half; the uncovering half
//! plays the same tween backwards. Half way, when the picture is fully covered, is the
//! moment to swap rooms: `FxPool::transition_half_way` says so for one tick. Start one
//! with `ctx.fx.transition(..)`, on game time, or add `.unscaled()` for real time.
//!
//! The look is applied by the quantizer, the last world pass, so the overlay (the interface)
//! stays on top and is not covered. While no transition runs the quantizer does exactly what
//! it did before.

use crate::color::Color;
use crate::tween::{Ease, Tween, tween};
#[cfg(feature = "save")]
use crate::tween::TweenF32Save;
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// How a wipe decides which pixels it covers first, as the progress rises.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Wipe {
    /// The 4×4 Bayer matrix of the dither, screen-anchored: the picture dissolves in a
    /// pattern of 16 steps.
    Dither,
    /// A circle closing on a point in the world: the farthest pixels go first and the
    /// point last. Open again, it grows from the point.
    Circle(Vec2),
    /// The greyscale image given to `Renderer::set_transition_mask`, stretched over the
    /// view: dark pixels are covered first, light ones last.
    Mask,
}

/// A transition: what it does and how long it takes. Plain data.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Transition {
    /// The covering half, from 0 (clear) to 1 (covered); the uncovering half plays it back.
    pub progress: Tween<f32>,
    /// Ticks the picture stays fully covered between the halves.
    pub hold: u32,
    /// Darkens the picture before the quantizer, so colours step down their ramps.
    pub fade: bool,
    /// The largest mosaic block in pixels, reached when covered; 0 or 1 for none.
    pub mosaic: u8,
    pub wipe: Option<Wipe>,
    /// What a wipe covers with. Black.
    pub color: Color,
}

impl Transition {
    fn new(ticks: u32) -> Transition {
        Transition { progress: tween(0.0, 1.0, ticks.max(1)).ease(Ease::InOutQuad), hold: 0, fade: false, mosaic: 0, wipe: None, color: Color::BLACK }
    }

    /// A palette fade to black over `ticks`, and back over as many.
    pub fn fade(ticks: u32) -> Transition {
        Transition { fade: true, ..Transition::new(ticks) }
    }

    /// The picture breaks into blocks that grow to `block` pixels over `ticks`, and back.
    /// It still shows the scene at its coarsest: add `.and_fade()` to hide a room swap.
    pub fn mosaic(ticks: u32, block: u8) -> Transition {
        Transition { mosaic: block, ..Transition::new(ticks) }
    }

    /// A wipe that covers the picture in `wipe`'s order over `ticks`, and uncovers it.
    pub fn wipe(ticks: u32, wipe: Wipe) -> Transition {
        Transition { wipe: Some(wipe), ..Transition::new(ticks) }
    }

    /// Fades as well, whatever else the transition does.
    pub fn and_fade(mut self) -> Transition {
        self.fade = true;
        self
    }

    /// Stays covered this many ticks before uncovering.
    pub fn hold(mut self, ticks: u32) -> Transition {
        self.hold = ticks;
        self
    }

    /// The shape of the covering half's progress (`InOutQuad` by default).
    pub fn ease(mut self, ease: Ease) -> Transition {
        self.progress.ease = ease;
        self
    }

    /// The covering half's progress, from 0 to 1 over its ticks.
    pub fn progress(mut self, progress: Tween<f32>) -> Transition {
        self.progress = Tween { ticks: progress.ticks.max(1), ..progress };
        self
    }

    /// What a wipe covers with.
    pub fn color(mut self, color: Color) -> Transition {
        self.color = color;
        self
    }

    /// The tick, from the start, at which the picture is fully covered.
    pub fn half_way(&self) -> u32 {
        self.progress.ticks
    }

    /// How long the whole transition takes, in ticks.
    pub fn ticks(&self) -> u32 {
        2 * self.progress.ticks + self.hold
    }

    /// How covered the picture is `t` ticks from the start, 0 to 1.
    pub fn amount(&self, t: f32) -> f32 {
        let half = self.progress.ticks as f32;
        let p = if t < half {
            self.progress.at(t)
        } else if t < half + self.hold as f32 {
            self.progress.at(half)
        } else {
            self.progress.at(self.ticks() as f32 - t)
        };
        p.clamp(0.0, 1.0)
    }

    /// What the renderer shows `t` ticks from the start.
    pub fn look(&self, t: f32) -> TransitionLook {
        let p = self.amount(t);
        TransitionLook {
            fade: if self.fade { p } else { 0.0 },
            mosaic: if self.mosaic > 1 { (1.0 + p * (self.mosaic - 1) as f32).round() } else { 1.0 },
            wipe: self.wipe,
            wipe_progress: if self.wipe.is_some() { p } else { 0.0 },
            color: self.color,
        }
    }
}

/// What a transition does to one frame, for the quantizer. `Frame::transition` sets it;
/// the default does nothing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransitionLook {
    /// 0 leaves the picture as it is, 1 is black.
    pub fade: f32,
    /// The mosaic's block size in pixels; 1 is none.
    pub mosaic: f32,
    pub wipe: Option<Wipe>,
    /// How much of the picture the wipe covers, 0 to 1.
    pub wipe_progress: f32,
    pub color: Color,
}

impl TransitionLook {
    pub const NONE: TransitionLook = TransitionLook { fade: 0.0, mosaic: 1.0, wipe: None, wipe_progress: 0.0, color: Color::BLACK };

    pub fn is_none(&self) -> bool {
        self.fade <= 0.0 && self.mosaic <= 1.0 && (self.wipe.is_none() || self.wipe_progress <= 0.0)
    }
}

impl Default for TransitionLook {
    fn default() -> Self {
        TransitionLook::NONE
    }
}

/// World Save DTO for [`Wipe`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum WipeSave {
    Dither,
    Circle([f32; 2]),
    Mask,
}

/// World Save DTO for [`Transition`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionSave {
    pub progress: TweenF32Save,
    pub hold: u32,
    pub fade: bool,
    pub mosaic: u8,
    pub wipe: Option<WipeSave>,
    pub color: [f32; 3],
}

#[cfg(feature = "save")]
impl Wipe {
    /// Converts this wipe mode into its World Save representation.
    pub fn to_save(self) -> WipeSave {
        match self {
            Wipe::Dither => WipeSave::Dither,
            Wipe::Circle(p) => WipeSave::Circle(p.into()),
            Wipe::Mask => WipeSave::Mask,
        }
    }

    /// Reconstructs a [`Wipe`] from its World Save representation.
    pub fn from_save(save: &WipeSave) -> Wipe {
        match *save {
            WipeSave::Dither => Wipe::Dither,
            WipeSave::Circle(p) => Wipe::Circle(p.into()),
            WipeSave::Mask => Wipe::Mask,
        }
    }
}

#[cfg(feature = "save")]
impl Transition {
    /// Converts this transition definition into its World Save representation.
    pub fn to_save(&self) -> TransitionSave {
        TransitionSave {
            progress: self.progress.to_save(),
            hold: self.hold,
            fade: self.fade,
            mosaic: self.mosaic,
            wipe: self.wipe.map(Wipe::to_save),
            color: [self.color.r, self.color.g, self.color.b],
        }
    }

    /// Reconstructs a [`Transition`] from its World Save representation.
    pub fn from_save(save: &TransitionSave) -> Transition {
        Transition {
            progress: Tween::<f32>::from_save(&save.progress),
            hold: save.hold,
            fade: save.fade,
            mosaic: save.mosaic,
            wipe: save.wipe.as_ref().map(Wipe::from_save),
            color: Color::linear(save.color[0], save.color[1], save.color[2]),
        }
    }
}
