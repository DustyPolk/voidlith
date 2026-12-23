//! Whole-pixel geometry for Moving Solids: rectangles of pixels, bit masks of a bounding box
//! and the packed pool the masks and their pixels live in. Plain data and pure functions; no
//! world and no actors.

use glam::{IVec2, Vec2};

/// A rectangle of whole pixels, half-open: columns `x0..x1`, rows `y0..y1`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Default for IRect {
    fn default() -> IRect {
        IRect::NOWHERE
    }
}

impl IRect {
    /// Holds no pixel and meets nothing.
    pub const NOWHERE: IRect = IRect { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN };

    pub fn new(pos: IVec2, w: u32, h: u32) -> IRect {
        IRect { x0: pos.x, y0: pos.y, x1: pos.x + w as i32, y1: pos.y + h as i32 }
    }

    /// The pixels a world-space box covers, by the rule of `Terrain::overlaps`: `floor(min)`
    /// to `floor(max - 0.001)`. An actor's box and a Moving Solid meet by this rule, so
    /// "inside a solid" means the same to both.
    pub fn from_box(min: Vec2, max: Vec2) -> IRect {
        let far = (max - Vec2::splat(0.001)).floor();
        IRect { x0: min.x.floor() as i32, y0: min.y.floor() as i32, x1: (far.x as i32).saturating_add(1), y1: (far.y as i32).saturating_add(1) }
    }

    /// The one pixel a world position is in.
    pub fn pixel(p: Vec2) -> IRect {
        let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
        IRect { x0: x, y0: y, x1: x.saturating_add(1), y1: y.saturating_add(1) }
    }

    /// The same pixels as a world-space box.
    pub fn to_box(self) -> (Vec2, Vec2) {
        (Vec2::new(self.x0 as f32, self.y0 as f32), Vec2::new(self.x1 as f32, self.y1 as f32))
    }

    /// Saturating, as `grown` is: a box an actor or a query gives may reach to the end of
    /// the numbers, and is then cut off there.
    pub fn shifted(self, d: IVec2) -> IRect {
        IRect { x0: self.x0.saturating_add(d.x), y0: self.y0.saturating_add(d.y), x1: self.x1.saturating_add(d.x), y1: self.y1.saturating_add(d.y) }
    }

    #[cfg(feature = "sim-actors")]
    pub fn grown(self, by: i32) -> IRect {
        IRect { x0: self.x0.saturating_sub(by), y0: self.y0.saturating_sub(by), x1: self.x1.saturating_add(by), y1: self.y1.saturating_add(by) }
    }

    /// Do they share a pixel? Never, if either holds none.
    pub fn intersects(self, o: IRect) -> bool {
        self.x0.max(o.x0) < self.x1.min(o.x1) && self.y0.max(o.y0) < self.y1.min(o.y1)
    }

    /// The pixels in both; empty (`x1 <= x0` or `y1 <= y0`) when they do not meet.
    pub fn intersection(self, o: IRect) -> IRect {
        IRect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
    }

    /// The smallest rectangle that holds both.
    pub fn union(self, o: IRect) -> IRect {
        IRect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
}

/// How many words a row of `w` pixels takes.
pub(crate) fn stride(w: u32) -> usize {
    w.div_ceil(64) as usize
}

/// A borrowed bit mask of `w` by `h` pixels: `stride(w) * h` words, row by row. Bit `k` of a
/// row's word `j` is column `64 * j + k`. Bits past column `w` are never set.
#[derive(Copy, Clone)]
pub(crate) struct Mask<'a> {
    pub words: &'a [u64],
    pub w: u32,
    pub h: u32,
}

impl<'a> Mask<'a> {
    fn row(&self, y: u32) -> &'a [u64] {
        let n = stride(self.w);
        &self.words[y as usize * n..(y as usize + 1) * n]
    }

    /// Is any pixel set inside `local`, a rectangle in the mask's own coordinates?
    pub fn any_in(&self, local: IRect) -> bool {
        let r = local.intersection(IRect { x0: 0, y0: 0, x1: self.w as i32, y1: self.h as i32 });
        if r.x1 <= r.x0 || r.y1 <= r.y0 {
            return false;
        }
        let (first, last) = (r.x0 as usize / 64, (r.x1 as usize - 1) / 64);
        let head = u64::MAX << (r.x0 as u32 % 64);
        let tail = u64::MAX >> (63 - (r.x1 as u32 - 1) % 64);
        (r.y0 as u32..r.y1 as u32).any(|y| {
            let row = self.row(y);
            (first..=last).any(|j| {
                let mut keep = u64::MAX;
                if j == first {
                    keep &= head;
                }
                if j == last {
                    keep &= tail;
                }
                row[j] & keep != 0
            })
        })
    }

    /// Calls `hit` with each pixel the mask would newly cover by moving one pixel along `d`
    /// (a unit step on one axis), in the mask's coordinates before the move, so one of them
    /// may lie a pixel outside it. True as soon as one call is.
    ///
    /// Those are the set pixels whose neighbour along `d` is not set, moved by `d`: a few
    /// word operations a row find them, and only they are handed out.
    pub fn entering(&self, d: IVec2, mut hit: impl FnMut(i32, i32) -> bool) -> bool {
        let n = stride(self.w);
        for y in 0..self.h {
            let row = self.row(y);
            let beyond = y as i32 + d.y;
            let other = (d.y != 0 && beyond >= 0 && beyond < self.h as i32).then(|| self.row(beyond as u32));
            for j in 0..n {
                let neighbour = match (d.x, d.y) {
                    (1, _) => (row[j] >> 1) | row.get(j + 1).map_or(0, |next| next << 63),
                    (-1, _) => (row[j] << 1) | if j > 0 { row[j - 1] >> 63 } else { 0 },
                    _ => other.map_or(0, |o| o[j]),
                };
                let mut edge = row[j] & !neighbour;
                while edge != 0 {
                    let x = (j * 64) as i32 + edge.trailing_zeros() as i32;
                    if hit(x + d.x, y as i32 + d.y) {
                        return true;
                    }
                    edge &= edge - 1;
                }
            }
        }
        false
    }

    /// Every set pixel, row by row and left to right: the order its pixels are kept in.
    pub fn cells(&self) -> Cells<'a> {
        Cells { words: self.words, stride: stride(self.w), at: 0, bits: self.words.first().copied().unwrap_or(0) }
    }
}

/// The set pixels of a mask, in row order (`Mask::cells`).
#[derive(Clone)]
pub(crate) struct Cells<'a> {
    words: &'a [u64],
    stride: usize,
    /// The word `bits` came from.
    at: usize,
    /// What is left of that word.
    bits: u64,
}

impl Iterator for Cells<'_> {
    type Item = (u32, u32);

    fn next(&mut self) -> Option<(u32, u32)> {
        while self.bits == 0 {
            self.at += 1;
            self.bits = *self.words.get(self.at)?;
        }
        let x = (self.at % self.stride) as u32 * 64 + self.bits.trailing_zeros();
        self.bits &= self.bits - 1;
        Some((x, (self.at / self.stride) as u32))
    }
}

/// Sets pixel (x, y) in the zeroed words of a mask `w` pixels wide.
pub(crate) fn set(words: &mut [u64], w: u32, x: u32, y: u32) {
    words[y as usize * stride(w) + x as usize / 64] |= 1 << (x % 64);
}

/// A packed pool: spans handed out end to end, with no gaps. Giving one back closes the gap,
/// so there is no free list, what is in use is always the first `len()` items and the layout
/// is the same on every replay. The price is one `copy_within` when a span is given back.
/// A span can be put back where it was (`open`), which is how a rewind undoes a removal.
#[derive(Debug, Default)]
pub(crate) struct Bank<T> {
    items: Vec<T>,
}

impl<T: Clone> Clone for Bank<T> {
    fn clone(&self) -> Self {
        Bank { items: self.items.clone() }
    }

    fn clone_from(&mut self, from: &Self) {
        self.items.clone_from(&from.items);
    }
}

impl<T: Copy + Default> Bank<T> {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Takes room for `limit` items at once, so that nothing taken later allocates.
    pub fn reserve(&mut self, limit: usize) {
        if self.items.capacity() < limit {
            self.items.reserve_exact(limit - self.items.len());
        }
    }

    /// Takes `n` items at the end, all default; `None`, and nothing changes, if that would
    /// pass `limit`.
    pub fn take(&mut self, n: usize, limit: usize) -> Option<u32> {
        let at = self.items.len();
        if at + n > limit {
            return None;
        }
        self.items.resize(at + n, T::default());
        Some(at as u32)
    }

    /// Drops everything from `len` on: what a refused shape had taken.
    pub fn truncate(&mut self, len: usize) {
        self.items.truncate(len);
    }

    /// Gives back the span `at..at + n`. Every span that began after it now begins `n`
    /// earlier: the caller lowers those offsets.
    pub fn give_back(&mut self, at: u32, n: usize) {
        let at = at as usize;
        self.items.copy_within(at + n.., at);
        self.items.truncate(self.items.len() - n);
    }

    /// Opens a gap of `n` default items at `at`: every span that began at or after it now
    /// begins `n` later. The inverse of `give_back`.
    pub fn open(&mut self, at: u32, n: usize) -> &mut [T] {
        let (at, len) = (at as usize, self.items.len());
        self.items.resize(len + n, T::default());
        self.items.copy_within(at..len, at + n);
        self.items[at..at + n].fill(T::default());
        &mut self.items[at..at + n]
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Everything in use.
    pub fn all(&self) -> &[T] {
        &self.items
    }

    pub fn span(&self, at: u32, n: usize) -> &[T] {
        &self.items[at as usize..at as usize + n]
    }

    pub fn span_mut(&mut self, at: u32, n: usize) -> &mut [T] {
        &mut self.items[at as usize..at as usize + n]
    }
}
