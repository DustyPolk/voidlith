//! The solid pixels of a tile, for a Tiled tile that collides by its drawn shape (SPEC 8.8).

use super::tilemap::{FLIP_D, FLIP_H, FLIP_V};
use crate::types::Sprite;
use std::sync::Arc;

/// The solid pixels of one tile picture, `size` pixels, row by row from the top-left: each
/// row is `ceil(width / 64)` words, with its pixel 0 in bit 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawMask {
    pub size: (u32, u32),
    pub words: Vec<u64>,
}

impl RawMask {
    /// A mask with no pixel solid.
    pub fn empty(size: (u32, u32)) -> RawMask {
        RawMask { size, words: vec![0; Self::stride(size.0) * size.1 as usize] }
    }

    fn stride(width: u32) -> usize {
        (width as usize).div_ceil(64)
    }

    pub fn set(&mut self, x: u32, y: u32) {
        let at = y as usize * Self::stride(self.size.0) + x as usize / 64;
        self.words[at] |= 1 << (x % 64);
    }

    pub fn get(&self, x: u32, y: u32) -> bool {
        x < self.size.0 && y < self.size.1 && self.words[y as usize * Self::stride(self.size.0) + x as usize / 64] >> (x % 64) & 1 != 0
    }

    /// How many pixels are solid.
    pub fn count(&self) -> u32 {
        self.words.iter().map(|w| w.count_ones()).sum()
    }
}

/// A box of whole pixels in a cell, from its top-left, half open: `x0..x1` by `y0..y1`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

/// Every mask of one map, by sprite, each at the size of its tile's picture. Made once for a
/// map and shared, so that copying a map for a rewind copies a pointer and a copy always has
/// the masks its cells were made with.
#[derive(Clone, Debug, Default)]
pub struct TileMasks(Option<Arc<Table>>);

#[derive(Debug)]
struct Table {
    /// The map's cell, which a picture sits in the bottom-left corner of.
    cell: (u32, u32),
    /// Per sprite id, 0 for a tile that is a whole cell, or one past its place in `masks`.
    index: Vec<u32>,
    masks: Vec<Entry>,
    words: Vec<u64>,
}

#[derive(Debug)]
struct Entry {
    size: (u32, u32),
    /// How many words a row takes.
    stride: usize,
    /// Where its first row starts in `words`.
    at: usize,
}

impl TileMasks {
    /// The masks of `tiles`, as Tiled draws the tile in a cell: its picture sits in the cell's
    /// bottom-left corner, and what lies outside the cell collides with nothing. A tile whose
    /// mask covers its whole picture, when the picture covers the cell, is left out, so that
    /// it stays a whole cell. No masks make an empty set.
    pub fn build(cell: (u32, u32), tiles: impl IntoIterator<Item = (Sprite, RawMask)>) -> TileMasks {
        let (mut index, mut masks, mut words) = (Vec::new(), Vec::new(), Vec::new());
        for (sprite, raw) in tiles {
            let (w, h) = raw.size;
            if raw.count() == w * h && w >= cell.0 && h >= cell.1 {
                continue;
            }
            let id = sprite.0 as usize;
            if index.len() <= id {
                index.resize(id + 1, 0);
            }
            masks.push(Entry { size: raw.size, stride: (w as usize).div_ceil(64), at: words.len() });
            index[id] = masks.len() as u32;
            words.extend_from_slice(&raw.words);
        }
        if masks.is_empty() {
            return TileMasks(None);
        }
        TileMasks(Some(Arc::new(Table { cell, index, masks, words })))
    }

    /// Whether the tile of `sprite` has a mask: it is not a whole cell.
    #[inline]
    pub fn has(&self, sprite: u32) -> bool {
        self.0.as_ref().is_some_and(|t| t.index.get(sprite as usize).is_some_and(|&i| i != 0))
    }

    /// Whether any pixel of `rect`, in the cell as it is drawn with `flips` (`FLIP_H`,
    /// `FLIP_V`, `FLIP_D`), is solid in the tile of `sprite`. A tile with no mask is a whole
    /// cell, solid everywhere. The picture is placed as the tile shader places it: on its
    /// side when `FLIP_D`, in the cell's bottom-left corner, then mirrored by `FLIP_H` and
    /// `FLIP_V` and turned back to its own pixels.
    #[inline]
    pub fn hit(&self, sprite: u32, flips: u32, rect: PxRect) -> bool {
        let Some(t) = &self.0 else { return true };
        let Some(&entry) = t.index.get(sprite as usize) else { return true };
        if entry == 0 {
            return true;
        }
        let &Entry { size: (pw, ph), stride, at } = &t.masks[entry as usize - 1];
        let (sw, sh) = if flips & FLIP_D != 0 { (ph as i32, pw as i32) } else { (pw as i32, ph as i32) };
        let lift = sh - t.cell.1 as i32;
        let (mut x0, mut x1) = (rect.x0 as i32, (rect.x1 as i32).min(sw));
        let (mut y0, mut y1) = ((rect.y0 as i32 + lift).max(0), (rect.y1 as i32 + lift).min(sh));
        if x0 >= x1 || y0 >= y1 {
            return false;
        }
        if flips & FLIP_H != 0 {
            (x0, x1) = (sw - x1, sw - x0);
        }
        if flips & FLIP_V != 0 {
            (y0, y1) = (sh - y1, sh - y0);
        }
        if flips & FLIP_D != 0 {
            (x0, y0, x1, y1) = (y0, x0, y1, x1);
        }
        let (x0, x1) = (x0 as usize, x1 as usize);
        let rows = |y0: i32, y1: i32| at + y0 as usize * stride..at + y1 as usize * stride;
        if stride == 1 {
            let width = x1 - x0;
            let bits = if width == 64 { u64::MAX } else { ((1u64 << width) - 1) << x0 };
            return t.words[rows(y0, y1)].iter().any(|row| row & bits != 0);
        }
        let (first, last) = (x0 / 64, (x1 - 1) / 64);
        t.words[rows(y0, y1)].chunks_exact(stride).any(|row| {
            (first..=last).any(|k| {
                let lo = (k * 64).max(x0) - k * 64;
                let hi = ((k + 1) * 64).min(x1) - k * 64;
                let bits = if hi - lo == 64 { u64::MAX } else { ((1u64 << (hi - lo)) - 1) << lo };
                row[k] & bits != 0
            })
        })
    }

    /// The solid pixels of the sprite's mask as the cell shows them, as a mask of the cell,
    /// or `None` for a whole cell. For tests and tools.
    pub fn pixels(&self, sprite: u32, flips: u32) -> Option<RawMask> {
        let t = self.0.as_ref()?;
        if t.index.get(sprite as usize).is_none_or(|&i| i == 0) {
            return None;
        }
        let mut out = RawMask::empty(t.cell);
        for y in 0..t.cell.1 {
            for x in 0..t.cell.0 {
                if self.hit(sprite, flips, PxRect { x0: x, y0: y, x1: x + 1, y1: y + 1 }) {
                    out.set(x, y);
                }
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16 by 8 tile, solid below its main diagonal, and a lone pixel in its top-right corner
    /// so that no flip leaves it unchanged.
    fn ramp() -> RawMask {
        let mut m = RawMask::empty((16, 8));
        for y in 0..8 {
            for x in 0..16 {
                if x <= y * 2 {
                    m.set(x, y);
                }
            }
        }
        m
    }

    fn masks(raw: RawMask) -> TileMasks {
        TileMasks::build(raw.size, [(Sprite(3), raw)])
    }

    #[test]
    fn a_mask_answers_by_pixel() {
        let m = masks(ramp());
        let one = |x, y| PxRect { x0: x, y0: y, x1: x + 1, y1: y + 1 };
        assert!(m.hit(3, 0, one(0, 7)) && m.hit(3, 0, one(14, 7)));
        assert!(!m.hit(3, 0, one(15, 0)));
        assert!(m.hit(3, 0, PxRect { x0: 10, y0: 0, x1: 16, y1: 8 }), "a box over a solid pixel");
        assert!(!m.hit(3, 0, PxRect { x0: 8, y0: 0, x1: 16, y1: 3 }), "a box over clear pixels only");
    }

    #[test]
    fn a_tile_that_fills_its_cell_stores_no_mask() {
        let mut full = RawMask::empty((4, 4));
        (0..4).for_each(|y| (0..4).for_each(|x| full.set(x, y)));
        let m = TileMasks::build((4, 4), [(Sprite(1), full)]);
        assert!(!m.has(1));
        assert!(m.hit(1, 0, PxRect { x0: 0, y0: 0, x1: 1, y1: 1 }), "no mask is a whole cell");
    }

    #[test]
    fn a_flip_looks_the_mask_up_as_it_is_drawn() {
        let raw = ramp();
        let m = masks(raw.clone());
        let at = |flips, x, y| m.hit(3, flips, PxRect { x0: x, y0: y, x1: x + 1, y1: y + 1 });
        for y in 0..8 {
            for x in 0..16 {
                assert_eq!(at(FLIP_H, x, y), raw.get(15 - x, y), "h {x},{y}");
                assert_eq!(at(FLIP_V, x, y), raw.get(x, 7 - y), "v {x},{y}");
                assert_eq!(at(FLIP_H | FLIP_V, x, y), raw.get(15 - x, 7 - y), "hv {x},{y}");
            }
        }
    }

    #[test]
    fn a_diagonal_flip_of_a_square_tile_swaps_its_axes_before_the_mirrors() {
        let mut raw = RawMask::empty((8, 8));
        (0..8).for_each(|x| raw.set(x, 0));
        raw.set(0, 5);
        let m = masks(raw.clone());
        let pic = |flips: u32| m.pixels(3, flips).unwrap();
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(pic(FLIP_D).get(x, y), raw.get(y, x), "d {x},{y}");
                assert_eq!(pic(FLIP_D | FLIP_H).get(x, y), raw.get(y, 7 - x), "dh {x},{y}");
                assert_eq!(pic(FLIP_D | FLIP_V).get(x, y), raw.get(7 - y, x), "dv {x},{y}");
                assert_eq!(pic(FLIP_D | FLIP_H | FLIP_V).get(x, y), raw.get(7 - y, 7 - x), "dhv {x},{y}");
            }
        }
    }

    #[test]
    fn a_tall_picture_flipped_shows_the_part_the_shader_shows() {
        let mut tall = RawMask::empty((4, 8));
        (0..4).for_each(|x| tall.set(x, 0));
        let m = TileMasks::build((4, 4), [(Sprite(0), tall)]);
        let all = PxRect { x0: 0, y0: 0, x1: 4, y1: 4 };
        assert!(!m.hit(0, 0, all), "the top rows of the picture reach over the cell above");
        assert!(m.hit(0, FLIP_V, PxRect { x0: 0, y0: 3, x1: 4, y1: 4 }), "turned over, they are the cell's bottom row");
        assert!(!m.hit(0, FLIP_V, PxRect { x0: 0, y0: 0, x1: 4, y1: 3 }));
    }

    #[test]
    fn a_diagonal_flip_of_a_picture_that_is_not_square_turns_its_size() {
        let mut raw = RawMask::empty((2, 4));
        raw.set(1, 0);
        let m = TileMasks::build((4, 4), [(Sprite(0), raw)]);
        let pic = m.pixels(0, FLIP_D).unwrap();
        assert_eq!((0..16).filter(|i| pic.get(i % 4, i / 4)).collect::<Vec<_>>(), vec![4 * 3 + 0 + 0], "one pixel, in the bottom-left of a picture 4 wide and 2 tall");
    }

    #[test]
    fn a_tall_picture_collides_inside_its_cell_only() {
        let mut tall = RawMask::empty((4, 8));
        (0..8).for_each(|y| tall.set(1, y));
        let m = TileMasks::build((4, 4), [(Sprite(0), tall)]);
        assert!(m.hit(0, 0, PxRect { x0: 1, y0: 0, x1: 2, y1: 4 }));
        assert!(!m.hit(0, 0, PxRect { x0: 0, y0: 0, x1: 1, y1: 4 }));
    }

    #[test]
    fn a_short_picture_sits_at_the_cells_bottom() {
        let mut short = RawMask::empty((4, 2));
        (0..4).for_each(|x| (0..2).for_each(|y| short.set(x, y)));
        let m = TileMasks::build((4, 4), [(Sprite(0), short)]);
        assert!(!m.hit(0, 0, PxRect { x0: 0, y0: 0, x1: 4, y1: 2 }));
        assert!(m.hit(0, 0, PxRect { x0: 0, y0: 2, x1: 4, y1: 4 }));
    }

    #[test]
    fn a_cell_wider_than_a_word_is_tested_across_its_words() {
        let mut wide = RawMask::empty((100, 2));
        wide.set(70, 1);
        let m = masks(wide);
        assert!(m.hit(3, 0, PxRect { x0: 60, y0: 1, x1: 80, y1: 2 }));
        assert!(!m.hit(3, 0, PxRect { x0: 60, y0: 1, x1: 70, y1: 2 }));
        assert!(!m.hit(3, 0, PxRect { x0: 71, y0: 1, x1: 100, y1: 2 }));
        assert!(m.hit(3, 0, PxRect { x0: 0, y0: 0, x1: 100, y1: 2 }));
    }
}
