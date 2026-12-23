//! Time bubbles (SPEC 6, 15.4): places in the world where time runs at another rate.
//!
//! A bubble is a circle or a rectangle with a rate from 0 to 4. Actors in it take a step of
//! their own for each whole unit their time count gathers, particles in it scale their step
//! by the rate, the terrain's materials step, region by region, as often as the rate at the
//! region's middle says (SPEC 13.3), the fluid's cells scale their step by the rate at their
//! middle (SPEC 12), `sim::Rope` nodes scale their Verlet step by the rate, sounds with a place
//! play at their pitch times the rate (SPEC 16.3), and optional `BubbleVisual` metadata drives
//! per-region palette overrides and glowing rims in `Renderer::render_with_bubbles`.
//! The table is plain data with a fixed room, kept in `Time`, in engine snapshots and in the
//! state hash.

use crate::color::Color;
use crate::types::PaletteId;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// The most bubbles at once.
pub const MAX_BUBBLES: usize = 16;

/// The slowest and fastest rate a bubble runs at: 0 holds time still, 4 runs it four times
/// as fast, the most steps an actor takes in a tick.
pub const BUBBLE_RATE_RANGE: (f32, f32) = (0.0, 4.0);

/// Maximum per-axis speed for actors and Moving Solids, in pixels per tick.
pub const MAX_SPEED: f32 = 16.0;

/// One entity's local time-bubble step clock (used by both `Actors` and `MovingSolids`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ActorTime {
    /// How fast its time ran in this tick: the rate where its centre was. 1 by default.
    pub rate: f32,
    /// The part of a step its time has gathered towards the next: 0 to 1, and 0 outside
    /// every bubble.
    pub count: f32,
    /// How many steps it takes in this tick: 1 by default, 0 while its time has not yet
    /// gathered a whole step, up to 4 in the fastest bubble. Rust code that drives an actor
    /// itself runs its logic this many times.
    pub steps: u8,
}

impl Default for ActorTime {
    fn default() -> Self {
        ActorTime { rate: 1.0, count: 0.0, steps: 1 }
    }
}

impl ActorTime {
    /// How far between `prev` and `pos` to draw the actor at `alpha` of a tick. An actor
    /// slower than 1 is drawn a step behind, at the time it has gathered, so that it moves
    /// smoothly between its steps; any other is drawn as every actor is.
    pub fn blend(&self, alpha: f32) -> f32 {
        if self.rate < 1.0 { (self.count + alpha * self.rate).min(1.0) } else { alpha }
    }

    /// One tick of this clock in time that runs at `rate`. True when it has just come into
    /// still time.
    #[doc(hidden)]
    pub fn advance(&mut self, rate: f32) -> bool {
        let entering = rate < 1.0 && self.rate >= 1.0;
        let mut stopped = false;
        let count = if rate == 1.0 {
            0.0
        } else if entering && rate > 0.0 {
            // Coming into slow time it takes its first step at once, so that it goes on
            // from where it was drawn, and the next after a whole step of its own time.
            1.0 - rate
        } else if entering {
            stopped = true;
            0.0
        } else {
            self.count
        };
        let total = count + rate;
        let steps = total.floor().min(4.0);
        *self = ActorTime { rate, count: total - steps, steps: steps as u8 };
        stopped
    }
}

/// World Save DTO for [`ActorTime`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActorTimeSave {
    pub rate: f32,
    pub count: f32,
    pub steps: u8,
}

/// Where a bubble is, in world pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum BubbleShape {
    Circle { center: Vec2, radius: f32 },
    /// From `min` to `max`, both edges included.
    Rect { min: Vec2, max: Vec2 },
}

impl BubbleShape {
    pub fn circle(center: Vec2, radius: f32) -> BubbleShape {
        BubbleShape::Circle { center, radius: radius.max(0.0) }
    }

    /// The rectangle between two corners, in either order.
    pub fn rect(a: Vec2, b: Vec2) -> BubbleShape {
        BubbleShape::Rect { min: a.min(b), max: a.max(b) }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        match *self {
            BubbleShape::Circle { center, radius } => p.distance_squared(center) <= radius * radius,
            BubbleShape::Rect { min, max } => p.cmpge(min).all() && p.cmple(max).all(),
        }
    }
}

/// Optional visual overrides automatically applied to a time bubble when rendered
/// (`Renderer::render_with_bubbles`): a palette override inside the bubble, a 1 px rim
/// highlight around its perimeter, and an optional world-anchored Bayer feather width.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct BubbleVisual {
    /// Palette slot applied inside the bubble (`None` keeps the underlying palette).
    pub palette: Option<PaletteId>,
    /// 1 px perimeter rim highlight colour (`None` draws no rim).
    pub rim: Option<Color>,
    /// World-anchored Bayer dither feather width in pixels (`0.0` = crisp edge).
    pub feather: f32,
}

/// One bubble: the game's number for it, where it is, how fast time runs in it, and its
/// optional visual override.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Bubble {
    pub id: u32,
    pub shape: BubbleShape,
    pub rate: f32,
    pub visual: BubbleVisual,
}

/// World Save DTO for one time [`Bubble`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BubbleSave {
    pub id: u32,
    pub shape: BubbleShapeSave,
    pub rate: f32,
    pub visual: BubbleVisualSave,
}

/// World Save DTO for [`BubbleShape`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BubbleShapeSave {
    Circle { center: [f32; 2], radius: f32 },
    Rect { min: [f32; 2], max: [f32; 2] },
}

/// World Save DTO for [`BubbleVisual`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BubbleVisualSave {
    pub palette: Option<u8>,
    pub rim: Option<[f32; 3]>,
    pub feather: f32,
}

/// What the particle simulation reads of a bubble (shaders/particle_sim.wgsl): the shape in
/// `a` (a circle's centre and radius, or a rectangle's corners) and, in `b`, 0 for a circle
/// or 1 for a rectangle, then the rate.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
#[doc(hidden)]
pub struct BubbleRaw {
    a: [f32; 4],
    b: [f32; 4],
}

/// The bubbles in the world, in the order they were first set.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Bubbles {
    items: [Bubble; MAX_BUBBLES],
    len: u8,
}

impl Default for Bubbles {
    fn default() -> Self {
        Bubbles::EMPTY
    }
}

impl Bubbles {
    /// An empty bubble table (rate 1 everywhere). Useful for passing `&Bubbles::EMPTY` with
    /// zero stack copy when no time bubbles are active.
    pub const EMPTY: Bubbles = Bubbles {
        items: [Bubble {
            id: 0,
            shape: BubbleShape::Circle { center: Vec2::ZERO, radius: 0.0 },
            rate: 1.0,
            visual: BubbleVisual { palette: None, rim: None, feather: 0.0 },
        }; MAX_BUBBLES],
        len: 0,
    };

    /// Sets bubble `id`, or moves it and changes its rate if it exists (preserving its `visual`).
    /// The rate is clamped to `BUBBLE_RATE_RANGE`. False, and nothing changes, when the rate is
    /// not a number or when `MAX_BUBBLES` other bubbles exist.
    pub fn set(&mut self, id: u32, shape: BubbleShape, rate: f32) -> bool {
        if rate.is_nan() {
            return false;
        }
        let rate = rate.clamp(BUBBLE_RATE_RANGE.0, BUBBLE_RATE_RANGE.1);
        if let Some(b) = self.items[..self.len as usize].iter_mut().find(|b| b.id == id) {
            b.shape = shape;
            b.rate = rate;
            return true;
        }
        if self.len as usize == MAX_BUBBLES {
            return false;
        }
        self.items[self.len as usize] = Bubble { id, shape, rate, visual: BubbleVisual::default() };
        self.len += 1;
        true
    }

    /// Sets the visual override (palette, rim, feather) on an existing bubble `id`.
    /// Returns `false` if no bubble with `id` exists.
    pub fn set_visual(&mut self, id: u32, visual: BubbleVisual) -> bool {
        if let Some(b) = self.items[..self.len as usize].iter_mut().find(|b| b.id == id) {
            b.visual = BubbleVisual {
                feather: if visual.feather.is_finite() { visual.feather.max(0.0) } else { 0.0 },
                ..visual
            };
            return true;
        }
        false
    }

    /// Removes bubble `id`. False if there is none.
    pub fn pop(&mut self, id: u32) -> bool {
        let n = self.len as usize;
        let Some(i) = self.items[..n].iter().position(|b| b.id == id) else { return false };
        self.items.copy_within(i + 1..n, i);
        self.len -= 1;
        true
    }

    pub fn get(&self, id: u32) -> Option<&Bubble> {
        self.iter().find(|b| b.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Bubble> {
        self.items[..self.len as usize].iter()
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Captures active time bubbles for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> Vec<BubbleSave> {
        self.iter()
            .map(|b| BubbleSave {
                id: b.id,
                shape: match b.shape {
                    BubbleShape::Circle { center, radius } => BubbleShapeSave::Circle { center: center.into(), radius },
                    BubbleShape::Rect { min, max } => BubbleShapeSave::Rect { min: min.into(), max: max.into() },
                },
                rate: b.rate,
                visual: BubbleVisualSave {
                    palette: b.visual.palette.map(|p| p.0),
                    rim: b.visual.rim.map(|c| [c.r, c.g, c.b]),
                    feather: b.visual.feather,
                },
            })
            .collect()
    }

    /// Validates saved time bubbles without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &[BubbleSave]) -> Result<(), String> {
        if save.len() > MAX_BUBBLES {
            return Err(format!("world save has {} time bubbles (max {})", save.len(), MAX_BUBBLES));
        }
        Ok(())
    }

    /// Reconstructs a [`Bubbles`] table from validated saved bubbles.
    #[cfg(feature = "save")]
    pub fn from_save(save: &[BubbleSave]) -> Bubbles {
        let mut out = Bubbles::EMPTY;
        let n = save.len().min(MAX_BUBBLES);
        for (dst, b) in out.items[..n].iter_mut().zip(&save[..n]) {
            *dst = Bubble {
                id: b.id,
                shape: match b.shape {
                    BubbleShapeSave::Circle { center, radius } => BubbleShape::Circle { center: center.into(), radius },
                    BubbleShapeSave::Rect { min, max } => BubbleShape::Rect { min: min.into(), max: max.into() },
                },
                rate: b.rate,
                visual: BubbleVisual {
                    palette: b.visual.palette.map(PaletteId),
                    rim: b.visual.rim.map(|[r, g, b]| Color::linear(r, g, b)),
                    feather: b.visual.feather,
                },
            };
        }
        out.len = n as u8;
        out
    }

    /// Replaces the bubble table with validated saved bubbles.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &[BubbleSave]) {
        *self = Bubbles::from_save(save);
    }

    /// How fast time runs at a point: 1 outside every bubble, and where bubbles overlap the
    /// product of their rates, held to `BUBBLE_RATE_RANGE`.
    pub fn rate_at(&self, p: Vec2) -> f32 {
        let rate = self.iter().filter(|b| b.shape.contains(p)).fold(1.0, |r, b| r * b.rate);
        rate.min(BUBBLE_RATE_RANGE.1)
    }

    /// The slowest rate anywhere, at most 1: a particle's life runs down at least this fast.
    #[doc(hidden)]
    pub fn slowest(&self) -> f32 {
        // Overlapping slow bubbles multiply, so the product of every rate below 1 bounds it.
        self.iter().filter(|b| b.rate < 1.0).fold(1.0, |r, b| r * b.rate)
    }

    #[doc(hidden)]
    pub fn raw(&self) -> [BubbleRaw; MAX_BUBBLES] {
        let mut out = [BubbleRaw::zeroed(); MAX_BUBBLES];
        for (o, b) in out.iter_mut().zip(self.iter()) {
            *o = match b.shape {
                BubbleShape::Circle { center, radius } => BubbleRaw { a: [center.x, center.y, radius, 0.0], b: [0.0, b.rate, 0.0, 0.0] },
                BubbleShape::Rect { min, max } => BubbleRaw { a: [min.x, min.y, max.x, max.y], b: [1.0, b.rate, 0.0, 0.0] },
            };
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_multiply_where_bubbles_overlap() {
        let mut b = Bubbles::default();
        assert_eq!(b.rate_at(Vec2::ZERO), 1.0);
        assert!(b.set(1, BubbleShape::circle(Vec2::ZERO, 10.0), 0.5));
        assert!(b.set(2, BubbleShape::rect(Vec2::new(5.0, -5.0), Vec2::new(-5.0, 5.0)), 4.0));
        assert_eq!(b.rate_at(Vec2::new(8.0, 0.0)), 0.5);
        assert_eq!(b.rate_at(Vec2::ZERO), 2.0);
        assert_eq!(b.rate_at(Vec2::new(20.0, 0.0)), 1.0);
        assert_eq!(b.slowest(), 0.5);
        assert!(b.set(1, BubbleShape::circle(Vec2::ZERO, 10.0), 9.0), "an existing bubble changes");
        assert_eq!(b.get(1).unwrap().rate, 4.0, "clamped");
        assert_eq!(b.rate_at(Vec2::ZERO), 4.0, "held to the fastest rate");
        assert!(!b.set(3, BubbleShape::circle(Vec2::ZERO, 1.0), f32::NAN));
        assert!(b.pop(1) && !b.pop(1));
        assert_eq!(b.iter().map(|b| b.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn the_table_holds_sixteen() {
        let mut b = Bubbles::default();
        for id in 0..MAX_BUBBLES as u32 {
            assert!(b.set(id, BubbleShape::circle(Vec2::ZERO, 1.0), 0.0));
        }
        assert!(!b.set(99, BubbleShape::circle(Vec2::ZERO, 1.0), 0.0));
        assert!(b.set(3, BubbleShape::circle(Vec2::ZERO, 2.0), 1.0), "one that exists can still change");
        assert_eq!(b.slowest(), 0.0);
    }

    #[test]
    fn updating_an_existing_bubble_preserves_its_visual() {
        let mut b = Bubbles::default();
        assert!(!b.set_visual(1, BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::WHITE), feather: 4.0 }));
        assert!(b.set(1, BubbleShape::circle(Vec2::ZERO, 10.0), 0.5));
        assert_eq!(b.get(1).unwrap().visual, BubbleVisual::default());
        let vis = BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::hex(0x00ffff)), feather: 3.0 };
        assert!(b.set_visual(1, vis));
        assert_eq!(b.get(1).unwrap().visual, vis);
        // Moving or changing rate preserves visual.
        assert!(b.set(1, BubbleShape::circle(Vec2::new(5.0, 6.0), 12.0), 0.25));
        assert_eq!(b.get(1).unwrap().visual, vis);
        // Negative / NaN feather clamps to 0.
        assert!(b.set_visual(1, BubbleVisual { palette: None, rim: None, feather: f32::NAN }));
        assert_eq!(b.get(1).unwrap().visual.feather, 0.0);
        assert!(b.set_visual(1, BubbleVisual { palette: None, rim: None, feather: -2.0 }));
        assert_eq!(b.get(1).unwrap().visual.feather, 0.0);
    }
}
