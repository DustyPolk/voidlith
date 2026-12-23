//! What the renderer reads of the Moving Solids: where each one is drawn, in what, and the
//! pools its pixel shapes live in. Read-only; the GPU copy lives in `gfx::solids_gpu`.

use super::{MovingSolids, Shape, SolidPixel, shape};
use glam::{IVec2, UVec2};

/// How one solid fills its bounding box.
#[derive(Copy, Clone, Debug)]
#[doc(hidden)]
pub enum Fill {
    /// Every pixel, in one colour.
    Box([u8; 3]),
    /// The pixels its mask sets: the mask is `stride * h` words from `words`, and the
    /// pixels are `first..` of the texel pool.
    Pixels { words: u32, first: u32 },
}

#[derive(Copy, Clone, Debug)]
#[doc(hidden)]
pub struct SolidDraw {
    pub pos: IVec2,
    pub size: UVec2,
    pub layer: u8,
    pub fill: Fill,
}

impl SolidDraw {
    /// Mask words in a row of the shape.
    pub fn stride(&self) -> usize {
        shape::stride(self.size.x)
    }
}

impl MovingSolids {
    /// Changes whenever a shape is made or taken away, and so whenever the pools change.
    #[doc(hidden)]
    pub fn shape_version(&self) -> crate::types::Version {
        self.shape_version
    }

    /// Every solid in slot order.
    #[doc(hidden)]
    pub fn draws(&self) -> impl Iterator<Item = SolidDraw> + '_ {
        self.slots.iter().filter_map(|s| s.solid.as_ref()).map(|s| SolidDraw {
            pos: s.pos,
            size: s.size,
            layer: s.layer,
            fill: match s.shape {
                Shape::Box => Fill::Box(s.color),
                Shape::Pixels { words, first, .. } => Fill::Pixels { words, first },
            },
        })
    }

    /// The used part of the mask pool and of the pixel pool.
    #[doc(hidden)]
    pub fn pools(&self) -> (&[u64], &[SolidPixel]) {
        (self.masks.span(0, self.masks.len()), self.texels.span(0, self.texels.len()))
    }
}
