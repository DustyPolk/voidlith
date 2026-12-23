//! Fragment detection for a terrain's pixel grid: which parts of it lost a solid pixel, and
//! the budgeted search that finds the pieces no anchor holds any more.
//!
//! Every removal of a solid pixel sets one bit for its cell of 16 by 16 pixels (`Marks`).
//! Once a tick, `Terrain::break_off` looks at marked cells one after another and searches
//! from the solid pixels in and around each. A search that meets an anchor, reaches more
//! pixels than `FragmentSettings::search_pixels`, or runs into an earlier search of the
//! same tick has found terrain that is held. One that runs out of pixels has found a free
//! piece. The order of the search is fixed and it uses no random numbers, so a replay
//! finds the same pieces in the same ticks.

use super::super::materials::{LIQUID, Material, MaterialTable, POWDER};
use super::super::terrain::FragmentSettings;
use super::super::thrown::MAX_SPEED;
use glam::{IVec2, UVec2, Vec2};

mod state;

#[cfg(feature = "save")]
pub use state::{BlastSave, CursorSave, FragmentsSave};
#[cfg(feature = "rewind")]
pub(crate) use state::FragmentsSnapshot;

/// A cell is 16 by 16 pixels, the size of a region of the material simulation.
const CELL_SHIFT: u32 = 4;
const CELL: u32 = 1 << CELL_SHIFT;

/// How many blasts are remembered at once. A ninth replaces the oldest.
const BLASTS_KEPT: usize = 8;
/// How many detection ticks a blast is remembered for.
const BLAST_TICKS: u8 = 60;
/// A blast pushes a piece that has a pixel within this many pixels of the hole it carved.
const BLAST_REACH: f32 = 2.0;
/// The share of the speed a blast throws a pixel with, at the edge of its hole, that a
/// piece starts with.
const BLAST_SHARE: f32 = 0.5;

/// The two bits of a pixel in `Scratch::visited`: a search of this tick reached it, and
/// that search is the one being run. A search has to tell its own pixels from those of
/// the searches before it, and both from the pixels no search has reached.
const REACHED: u64 = 1;
const RUNNING: u64 = 2;

/// Which cells lost a solid pixel since the search last began them: one bit a cell. A
/// cell is marked or it is not, so the marks can never be full.
struct Marks {
    /// Cells in a row of the terrain.
    across: u32,
    cells: u32,
    bits: Box<[u64]>,
    /// How many bits are set.
    count: u32,
}

clone_in_place!(Marks { across, cells, bits, count });

impl Marks {
    fn new(w: u32, h: u32) -> Marks {
        let across = w.div_ceil(CELL);
        let cells = across * h.div_ceil(CELL);
        Marks {
            across,
            cells,
            bits: vec![0; (cells as usize).div_ceil(64)].into_boxed_slice(),
            count: 0,
        }
    }

    #[inline]
    fn mark(&mut self, x: u32, y: u32) {
        let cell = (y >> CELL_SHIFT) * self.across + (x >> CELL_SHIFT);
        let (word, bit) = ((cell >> 6) as usize, 1u64 << (cell & 63));
        self.count += u32::from(self.bits[word] & bit == 0);
        self.bits[word] |= bit;
    }

    fn clear(&mut self, cell: u32) {
        let (word, bit) = ((cell >> 6) as usize, 1u64 << (cell & 63));
        self.count -= u32::from(self.bits[word] & bit != 0);
        self.bits[word] &= !bit;
    }

    fn clear_all(&mut self) {
        self.bits.fill(0);
        self.count = 0;
    }

    /// The first marked cell after `from`, going round the end, with `from` itself last.
    fn next_after(&self, from: u32) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        let start = (from + 1) % self.cells;
        let (first, shift) = ((start >> 6) as usize, start & 63);
        let words = self.bits.len();
        (0..=words).find_map(|turn| {
            let word = (first + turn) % words;
            // The first word is looked at twice: from `start` up, and at the end below it.
            let mask = match turn {
                0 => !0u64 << shift,
                _ if turn == words => !(!0u64 << shift),
                _ => !0,
            };
            let bits = self.bits[word] & mask;
            (bits != 0).then(|| word as u32 * 64 + bits.trailing_zeros())
        })
    }
}

/// Where the search is among the marked cells. It goes on from here in the next tick.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct Cursor {
    /// The cell being looked at, or the one last finished.
    cell: u32,
    /// The next seed of `cell` to look at, counted in row order through its window.
    seed: u16,
    /// Is `cell` begun and not finished?
    open: bool,
}

/// A blast that carved the terrain a little while ago.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct RecentBlast {
    /// In terrain pixels.
    center: Vec2,
    radius: f32,
    /// The speed it throws a pixel with at the edge of its hole, in pixels a tick.
    speed: f32,
    /// How many more detection ticks it is remembered for. 0 is an empty place.
    ticks_left: u8,
}

/// The last few blasts, in a ring. An empty place is all zero.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Blasts {
    kept: [RecentBlast; BLASTS_KEPT],
    /// The place the next blast is written to.
    next: u8,
}

impl Blasts {
    fn note(&mut self, center: Vec2, radius: f32, speed: f32) {
        self.kept[self.next as usize] = RecentBlast {
            center,
            radius,
            speed,
            ticks_left: BLAST_TICKS,
        };
        self.next = (self.next + 1) % BLASTS_KEPT as u8;
    }

    /// A detection tick has passed.
    fn age(&mut self) {
        for blast in &mut self.kept {
            match blast.ticks_left {
                0 => {}
                1 => *blast = RecentBlast::default(),
                _ => blast.ticks_left -= 1,
            }
        }
    }

    fn newest_first(&self) -> impl Iterator<Item = &RecentBlast> {
        (1..=BLASTS_KEPT)
            .map(|back| &self.kept[(self.next as usize + BLASTS_KEPT - back) % BLASTS_KEPT])
            .filter(|blast| blast.ticks_left > 0)
    }
}

/// The working memory of the search, taken once. Empty between ticks.
struct Scratch {
    /// Two bits a terrain pixel, `REACHED` and `RUNNING`. All zero between ticks.
    visited: Box<[u64]>,
    /// Every pixel a search of this tick reached. Those of the search being run are last.
    seen: Vec<u32>,
    /// The pixels the search being run has yet to look round.
    stack: Vec<u32>,
}

/// A copy keeps the room the search counts on (`fit`), which a derived clone would not.
impl Clone for Scratch {
    fn clone(&self) -> Self {
        let mut copy = Scratch { visited: self.visited.clone(), seen: Vec::new(), stack: Vec::new() };
        copy.clone_from(self);
        copy
    }

    fn clone_from(&mut self, from: &Self) {
        let Scratch { visited, seen, stack } = from;
        self.visited.clone_from(visited);
        for (to, from) in [(&mut self.seen, seen), (&mut self.stack, stack)] {
            if to.capacity() != from.capacity() {
                *to = Vec::with_capacity(from.capacity());
            }
            to.clear();
            to.extend_from_slice(from);
        }
    }
}

impl Scratch {
    fn new(w: u32, h: u32, search_pixels: u32) -> Scratch {
        let pixels = w as usize * h as usize;
        let mut scratch = Scratch {
            visited: vec![0; pixels.div_ceil(32)].into_boxed_slice(),
            seen: Vec::new(),
            stack: Vec::new(),
        };
        scratch.fit(search_pixels);
        scratch
    }

    /// Room for a tick's searches. A search begins only while the tick has reached fewer
    /// than `search_pixels` pixels and reaches one more than that at most, and each pixel
    /// is put on the stack once.
    fn fit(&mut self, search_pixels: u32) {
        self.seen = Vec::with_capacity(2 * search_pixels as usize + 2);
        self.stack = Vec::with_capacity(search_pixels as usize + 1);
    }

    #[inline]
    fn state(&self, at: u32) -> u64 {
        self.visited[(at >> 5) as usize] >> ((at & 31) * 2) & 3
    }

    /// The search being run reaches a pixel.
    #[inline]
    fn reach(&mut self, at: u32) {
        debug_assert!(self.seen.len() < self.seen.capacity() && self.stack.len() < self.stack.capacity(), "the search never grows its memory");
        self.visited[(at >> 5) as usize] |= (REACHED | RUNNING) << ((at & 31) * 2);
        self.seen.push(at);
        self.stack.push(at);
    }

    #[inline]
    fn clear(&mut self, at: u32, bits: u64) {
        self.visited[(at >> 5) as usize] &= !(bits << ((at & 31) * 2));
    }
}

/// The free piece found last: its pixels are `Scratch::seen[from..to]`, in row order, and
/// lie in the box from (x0, y0) to (x1, y1), the far corner included.
#[derive(Copy, Clone, Default)]
pub(super) struct Span {
    from: u32,
    to: u32,
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) x1: u32,
    pub(super) y1: u32,
    /// Its starting velocity, from the blast that cut it free, or zero.
    vel: Vec2,
}

/// What `Fragments::next_piece` says of a free piece.
#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Found {
    /// It has fewer pixels than `FragmentSettings::min_pixels`: it crumbles.
    TooSmall,
    /// It is large enough to fall as a Moving Solid.
    Free,
}

/// The pixels a search reads.
#[derive(Copy, Clone)]
pub(super) struct View<'a> {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) px: &'a [u8],
    pub(super) mat: &'a [u8],
}

impl View<'_> {
    #[inline]
    fn solid(&self, at: u32) -> bool {
        self.px[at as usize * 4 + 3] > LIQUID
    }
}

/// A free piece of terrain, offered to the `take` of `Terrain::break_off`. It lasts for
/// that call.
pub(crate) struct Piece<'a> {
    /// The world pixel of the top-left corner of its box.
    pub pos: IVec2,
    /// The size of its box, in pixels.
    pub size: UVec2,
    /// Its starting velocity in pixels a tick: away from the blast that cut it free, or zero.
    pub vel: Vec2,
    /// The terrain's layer, so that it is drawn where it was.
    pub layer: u8,
    view: View<'a>,
    pixels: &'a [u32],
    /// The terrain pixel of the top-left corner of its box.
    corner: (u32, u32),
}

impl<'a> Piece<'a> {
    /// `origin` is the world pixel of the terrain's pixel (0, 0).
    pub(super) fn new(view: View<'a>, pixels: &'a [u32], span: Span, origin: IVec2, layer: u8) -> Piece<'a> {
        Piece {
            pos: origin + IVec2::new(span.x0 as i32, span.y0 as i32),
            size: UVec2::new(span.x1 - span.x0 + 1, span.y1 - span.y0 + 1),
            vel: span.vel,
            layer,
            view,
            pixels,
            corner: (span.x0, span.y0),
        }
    }

    /// Its pixels in row order: where each is in the box, its four bytes and its material.
    pub fn pixels(&self) -> impl Iterator<Item = (UVec2, [u8; 4], Material)> + '_ {
        let View { w, px, mat, .. } = self.view;
        self.pixels.iter().map(move |&at| {
            let i = at as usize * 4;
            (
                UVec2::new(at % w - self.corner.0, at / w - self.corner.1),
                [px[i], px[i + 1], px[i + 2], px[i + 3]],
                Material::from_number(mat[at as usize]),
            )
        })
    }
}

/// A terrain's Fragment detection, while it is on (`Terrain::set_fragments`). What it keeps
/// from tick to tick is the marks, the cursor and the blasts.
pub(super) struct Fragments {
    settings: FragmentSettings,
    marks: Marks,
    cursor: Cursor,
    blasts: Blasts,
    scratch: Scratch,
    piece: Span,
    /// The work of the last detection tick: pixels its searches reached, and seeds it
    /// looked at.
    reached: u32,
    looked: u32,
}

clone_in_place!(Fragments { settings, marks, cursor, blasts, scratch, piece, reached, looked });

impl Fragments {
    /// Detection for a terrain of `w` by `h` pixels. All its memory is taken here.
    pub(super) fn new(settings: FragmentSettings, w: u32, h: u32) -> Box<Fragments> {
        Box::new(Fragments {
            settings,
            marks: Marks::new(w, h),
            cursor: Cursor::default(),
            blasts: Blasts::default(),
            scratch: Scratch::new(w, h, settings.search_pixels),
            piece: Span::default(),
            reached: 0,
            looked: 0,
        })
    }

    pub(super) fn settings(&self) -> FragmentSettings {
        self.settings
    }

    /// Changes the settings and keeps what is marked. Call it between ticks.
    pub(super) fn set_settings(&mut self, settings: FragmentSettings) {
        if settings.search_pixels != self.settings.search_pixels {
            self.scratch.fit(settings.search_pixels);
        }
        self.settings = settings;
    }

    /// The whole terrain was made anew or loaded: nothing of it is marked any more.
    pub(super) fn forget(&mut self) {
        self.marks.clear_all();
        self.cursor = Cursor::default();
        self.blasts = Blasts::default();
    }

    /// The solid pixel at (x, y) is solid no longer.
    #[inline]
    pub(super) fn mark(&mut self, x: u32, y: u32) {
        self.marks.mark(x, y);
    }

    /// A blast carved a hole of `radius` round `center`, in terrain pixels, and throws
    /// what is at its edge at `speed` pixels a tick.
    pub(super) fn note_blast(&mut self, center: Vec2, radius: f32, speed: f32) {
        self.blasts.note(center, radius, speed);
    }

    /// Pixels the searches of the last detection tick reached, and seeds it looked at.
    pub(super) fn work(&self) -> (u32, u32) {
        (self.reached, self.looked)
    }

    /// Begins a detection tick. False when nothing is marked: there is nothing to do.
    pub(super) fn begin_tick(&mut self) -> bool {
        (self.reached, self.looked) = (0, 0);
        if self.idle() {
            self.blasts = Blasts::default();
            return false;
        }
        true
    }

    /// Ends a detection tick: the working memory is empty again, and blasts grow older.
    /// Once everything marked has been looked at, no blast can have cut anything more
    /// free, and they are all forgotten.
    pub(super) fn end_tick(&mut self) {
        for i in 0..self.scratch.seen.len() {
            self.scratch.clear(self.scratch.seen[i], REACHED | RUNNING);
        }
        self.scratch.seen.clear();
        self.piece = Span::default();
        if self.idle() {
            self.blasts = Blasts::default();
        } else {
            self.blasts.age();
        }
    }

    fn idle(&self) -> bool {
        self.marks.count == 0 && !self.cursor.open
    }

    /// The pixels of the free piece found last, in row order, and where they lie.
    pub(super) fn piece(&self) -> (&[u32], Span) {
        (&self.scratch.seen[self.piece.from as usize..self.piece.to as usize], self.piece)
    }

    /// Goes on with the tick's search and returns at the next free piece, which
    /// `Fragments::piece` then gives. `None` when everything marked has been looked at, or
    /// the tick has done its share: a new search begins only while the tick's searches have
    /// reached fewer than `search_pixels` pixels, and a tick looks at `search_pixels` seeds
    /// at most. The cursor stays where it stopped.
    ///
    /// `tile_solid` says whether a solid tile is at a world position. `None` when the world
    /// has no tile maps.
    pub(super) fn next_piece(&mut self, view: View<'_>, table: &MaterialTable, origin: Vec2, tile_solid: Option<&dyn Fn(Vec2) -> bool>) -> Option<Found> {
        let budget = self.settings.search_pixels;
        loop {
            if !self.cursor.open {
                let cell = self.marks.next_after(self.cursor.cell)?;
                // Cleared as the cell is begun, so that a removal in it from now on marks
                // it again and it is looked at once more.
                self.marks.clear(cell);
                self.cursor = Cursor { cell, seed: 0, open: true };
            }
            // The seeds of a cell are its pixels and one more on each side: what a pixel
            // removed at its edge may have held lies in the next cell.
            let (cx, cy) = (self.cursor.cell % self.marks.across * CELL, self.cursor.cell / self.marks.across * CELL);
            let (x0, y0) = (cx.saturating_sub(1), cy.saturating_sub(1));
            let (across, down) = ((cx + CELL).min(view.w - 1) - x0 + 1, (cy + CELL).min(view.h - 1) - y0 + 1);
            while (self.cursor.seed as u32) < across * down {
                if self.looked >= budget {
                    return None;
                }
                self.looked += 1;
                let seed = self.cursor.seed as u32;
                let at = (y0 + seed / across) * view.w + x0 + seed % across;
                let begins = view.solid(at) && self.scratch.state(at) == 0;
                if begins && self.reached >= budget {
                    return None;
                }
                self.cursor.seed += 1;
                let from = self.scratch.seen.len();
                if begins
                    && self.search(at, (x0, y0, x0 + across - 1, y0 + down - 1), view, table, origin, tile_solid)
                    && let Some(found) = self.found(from, view, table)
                {
                    return Some(found);
                }
            }
            self.cursor.open = false;
        }
    }

    /// Is the solid pixel `seed` part of a free piece? Reaches the solid pixels connected
    /// to it by their sides, depth first, until it meets an anchor, a pixel an earlier
    /// search of this tick reached, or more pixels than `search_pixels`: then the piece
    /// is held. An anchor is the terrain's edge, a material that is one, or a solid tile
    /// at the pixel or beside it. The pixels reached are added to `Scratch::seen`.
    ///
    /// It first reaches what is connected to the seed inside `window`, the seeds of the
    /// cell being looked at (x0, y0, x1, y1, the far corner included). A search that gives
    /// up far away has then reached the seeds beside its own, and they begin no search
    /// of their own: without that, each seed of a cell in a mass too large to search costs
    /// a tick's whole share, and a cell is over 300 seeds.
    fn search(&mut self, seed: u32, window: (u32, u32, u32, u32), view: View<'_>, table: &MaterialTable, origin: Vec2, tile_solid: Option<&dyn Fn(Vec2) -> bool>) -> bool {
        let (w, h) = (view.w, view.h);
        let from = self.scratch.seen.len();
        let most = self.settings.search_pixels as usize;
        self.scratch.reach(seed);
        let mut free = true;
        let mut next = from;
        'window: while free && next < self.scratch.seen.len() {
            let (x, y) = (self.scratch.seen[next] % w, self.scratch.seen[next] / w);
            next += 1;
            for (nx, ny) in [(x, y.wrapping_sub(1)), (x.wrapping_sub(1), y), (x + 1, y), (x, y + 1)] {
                if nx < window.0 || nx > window.2 || ny < window.1 || ny > window.3 || !view.solid(ny * w + nx) {
                    continue;
                }
                match self.scratch.state(ny * w + nx) {
                    0 => {
                        self.scratch.reach(ny * w + nx);
                        if self.scratch.seen.len() - from > most {
                            free = false;
                            break 'window;
                        }
                    }
                    REACHED => {
                        free = false;
                        break 'window;
                    }
                    _ => {}
                }
            }
        }
        'search: while free
            && let Some(at) = self.scratch.stack.pop()
        {
            let (x, y) = (at % w, at / w);
            if x == 0 || y == 0 || x == w - 1 || y == h - 1 || table.anchors[view.mat[at as usize] as usize] {
                free = false;
                break;
            }
            // Not at an edge, so all four are in the terrain. The one below is last, so it
            // is looked round first: the ground below is the anchor most often met.
            let around = [(at - w, Vec2::NEG_Y), (at - 1, Vec2::NEG_X), (at + 1, Vec2::X), (at + w, Vec2::Y)];
            if let Some(tile_solid) = tile_solid {
                let centre = origin + Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                if tile_solid(centre) || around.iter().any(|&(next, step)| !view.solid(next) && tile_solid(centre + step)) {
                    free = false;
                    break;
                }
            }
            for (next, _) in around {
                if !view.solid(next) {
                    continue;
                }
                match self.scratch.state(next) {
                    0 => {
                        self.scratch.reach(next);
                        if self.scratch.seen.len() - from > most {
                            free = false;
                            break 'search;
                        }
                    }
                    // An earlier search ended at something that holds it, or found a whole
                    // piece, which nothing else touches: so what reaches it is held.
                    REACHED => {
                        free = false;
                        break 'search;
                    }
                    _ => {}
                }
            }
        }
        self.scratch.stack.clear();
        for i in from..self.scratch.seen.len() {
            self.scratch.clear(self.scratch.seen[i], RUNNING);
        }
        self.reached += (self.scratch.seen.len() - from) as u32;
        free
    }

    /// Puts the pixels of the search that just found a free piece, `Scratch::seen[from..]`,
    /// in row order, and notes where they lie and how the piece starts to move. `None` for
    /// a piece that is all powder: it falls by itself, and is left to the material
    /// simulation.
    fn found(&mut self, from: usize, view: View<'_>, table: &MaterialTable) -> Option<Found> {
        let w = view.w;
        let pixels = &mut self.scratch.seen[from..];
        if pixels.iter().all(|&at| table.kind_of(Material::from_number(view.mat[at as usize])) == POWDER) {
            return None;
        }
        pixels.sort_unstable();
        let (y0, y1) = (pixels[0] / w, pixels[pixels.len() - 1] / w);
        let (x0, x1) = pixels.iter().fold((u32::MAX, 0), |(x0, x1), &at| (x0.min(at % w), x1.max(at % w)));
        let large = pixels.len() as u32 >= self.settings.min_pixels;
        let vel = if large {
            self.blast_velocity(&self.scratch.seen[from..], w, (x0, y0, x1, y1))
        } else {
            Vec2::ZERO
        };
        self.piece = Span {
            from: from as u32,
            to: self.scratch.seen.len() as u32,
            x0,
            y0,
            x1,
            y1,
            vel,
        };
        Some(if large { Found::Free } else { Found::TooSmall })
    }

    /// How a free piece starts to move: away from the newest blast that carved next to it,
    /// at a share of the speed that blast throws pixels with, and never faster than a
    /// thrown pixel flies. At rest if no blast did. Unlike a thrown pixel it gets no kick
    /// upward: a boulder is pushed away from a blast.
    fn blast_velocity(&self, pixels: &[u32], w: u32, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> Vec2 {
        let (min, max) = (Vec2::new(x0 as f32, y0 as f32), Vec2::new(x1 as f32 + 1.0, y1 as f32 + 1.0));
        for blast in self.blasts.newest_first() {
            let reach = (blast.radius + BLAST_REACH).powi(2);
            let near = |p: Vec2| p.distance_squared(blast.center) <= reach;
            if near(blast.center.clamp(min, max)) && pixels.iter().any(|&at| near(Vec2::new((at % w) as f32 + 0.5, (at / w) as f32 + 0.5))) {
                let away = (min + max) * 0.5 - blast.center;
                let dir = if away.length() > 0.01 { away.normalize() } else { Vec2::NEG_Y };
                return (dir * blast.speed * BLAST_SHARE).clamp_length_max(MAX_SPEED);
            }
        }
        Vec2::ZERO
    }

    #[cfg(test)]
    pub(super) fn at_rest(&self) -> bool {
        self.scratch.visited.iter().all(|&word| word == 0) && self.scratch.seen.is_empty() && self.scratch.stack.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use crate::world::materials::{Material, MaterialDef, Phase};
    use crate::world::terrain::{FragmentSettings, Piece, Terrain};
    use glam::{IVec2, UVec2, Vec2};

    /// The slab of the tests: 24 by 10 pixels, from (20, 20) to (44, 30).
    const SLAB: (u32, u32, u32, u32) = (20, 20, 44, 30);
    /// The column of the stem the slab hangs by, from the top edge of the terrain.
    const STEM: u32 = 31;
    /// A carve of radius 2 here takes rows 8 to 11 out of the stem.
    const CUT: Vec2 = Vec2::new(31.5, 10.0);

    fn in_slab(x: u32, y: u32) -> bool {
        (SLAB.0..SLAB.2).contains(&x) && (SLAB.1..SLAB.3).contains(&y)
    }

    fn hangs(x: u32, y: u32) -> bool {
        in_slab(x, y) || (x == STEM && y < SLAB.1)
    }

    /// Every pixel has a colour of its own, so a pixel moved or recoloured shows.
    fn colour(x: u32, y: u32) -> [u8; 4] {
        [(x * 3) as u8, (y * 3) as u8, 90, 255]
    }

    fn terrain(w: u32, h: u32, scene: impl Fn(u32, u32) -> Option<Material>) -> Terrain {
        let mut t = Terrain::new(w, h, Vec2::ZERO, 3);
        t.generate_materials(|x, y| scene(x, y).map(|material| (colour(x, y), material)));
        t.set_fragments(Some(FragmentSettings::default()));
        t
    }

    /// The slab hanging by its stem, all rock but for what `other` says.
    fn hanging(other: impl Fn(u32, u32) -> Option<Material>) -> Terrain {
        terrain(64, 64, |x, y| other(x, y).or(hangs(x, y).then_some(Material::Rock)))
    }

    /// What `take` was offered.
    struct Taken {
        pos: IVec2,
        size: UVec2,
        vel: Vec2,
        layer: u8,
        pixels: Vec<(UVec2, [u8; 4], Material)>,
    }

    impl Taken {
        /// Every pixel of the slab is in it. The terrains of these tests are at the origin.
        fn holds_the_slab(&self) -> bool {
            let of_slab = |&&(offset, ..): &&(UVec2, [u8; 4], Material)| in_slab(self.pos.x as u32 + offset.x, self.pos.y as u32 + offset.y);
            self.pixels.iter().filter(of_slab).count() as u32 == (SLAB.2 - SLAB.0) * (SLAB.3 - SLAB.1)
        }
    }

    /// One tick of detection. `take` answers `accept`, and what it was offered is returned.
    fn detect(t: &mut Terrain, tile_solid: Option<&dyn Fn(Vec2) -> bool>, accept: bool) -> Vec<Taken> {
        let mut offered = Vec::new();
        t.break_off(tile_solid, |piece: &Piece<'_>| {
            offered.push(Taken {
                pos: piece.pos,
                size: piece.size,
                vel: piece.vel,
                layer: piece.layer,
                pixels: piece.pixels().collect(),
            });
            accept
        });
        assert!(t.fragments_at_rest_for_test(), "the search leaves its working memory empty");
        offered
    }

    /// Runs the materials and detection until a piece is offered, and 30 ticks more.
    /// Returns everything offered.
    fn offered_within(t: &mut Terrain, limit: u64) -> Vec<Taken> {
        let mut offered = Vec::new();
        let mut last = limit;
        let mut tick = 0;
        while tick < last {
            t.simulate(tick);
            offered.extend(detect(t, None, true));
            if !offered.is_empty() && last == limit {
                last = tick + 30;
            }
            tick += 1;
        }
        assert!(!offered.is_empty(), "nothing was offered in {limit} ticks");
        offered
    }

    /// Every pixel of the terrain: its four bytes and its material.
    fn picture(t: &Terrain) -> Vec<(Option<[u8; 4]>, Option<Material>)> {
        let (w, h) = t.size();
        (0..h as i32)
            .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
            .map(|(x, y)| (t.pixel(x, y), t.material_at(x, y)))
            .collect()
    }

    fn the_slab_alone_was_offered(offered: &[Taken]) {
        assert_eq!(offered.len(), 1, "one piece is offered, once");
        assert!(offered[0].holds_the_slab(), "the piece is the slab: at {} of {}", offered[0].pos, offered[0].size);
    }

    #[test]
    fn carving_the_stem_frees_the_slab_at_rest() {
        let mut t = hanging(|_, _| None);
        assert!(detect(&mut t, None, true).is_empty(), "nothing was removed yet");
        t.carve_circle(CUT, 2.0, |_| {});
        let offered = offered_within(&mut t, 1);
        the_slab_alone_was_offered(&offered);
        let piece = &offered[0];
        // The slab and the eight pixels of stem left under the cut.
        assert_eq!((piece.pos, piece.size, piece.pixels.len(), piece.layer), (IVec2::new(20, 12), UVec2::new(24, 18), 248, 3));
        assert_eq!(piece.vel, Vec2::ZERO, "a carve pushes nothing");
    }

    #[test]
    fn a_blast_through_the_stem_frees_the_slab_and_pushes_it_away() {
        let mut t = hanging(|_, _| None);
        let (center, radius) = (Vec2::new(31.5, 10.0), 3.0);
        t.explode(center, radius, 0, |_| {});
        let offered = offered_within(&mut t, 1);
        the_slab_alone_was_offered(&offered);
        let piece = &offered[0];
        // Half of what the blast gives a pixel at the edge of its hole (`Thrown::speed` times
        // the radius), straight away from its centre, with no kick upward.
        let away = piece.pos.as_vec2() + piece.size.as_vec2() * 0.5 - center;
        let wanted = away.normalize() * t.thrown.speed * radius * 0.5;
        assert!((piece.vel - wanted).length() < 1e-5, "it starts at {}, not {wanted}", piece.vel);
        assert!(piece.vel.y > 0.0 && piece.vel.length() > 0.4, "away from a blast above it is down: {}", piece.vel);
    }

    #[test]
    fn a_blast_that_cut_nothing_free_is_forgotten_once_its_hole_was_looked_at() {
        let mut t = hanging(|_, _| None);
        // It bites the side of the slab, which still hangs.
        t.explode(Vec2::new(46.0, 25.0), 3.0, 0, |_| {});
        assert!(t.pixel(43, 25) == Some([0; 4]) && detect(&mut t, None, true).is_empty());
        t.carve_circle(CUT, 2.0, |_| {});
        let offered = detect(&mut t, None, true);
        assert!(offered.len() == 1 && offered[0].pixels.len() > 200, "what is left of the slab is offered");
        assert_eq!(offered[0].vel, Vec2::ZERO, "the carve freed it, not the blast before");
    }

    #[test]
    fn a_wooden_peg_burning_away_frees_the_slab() {
        let mut t = hanging(|x, y| (x == STEM && (9..11).contains(&y)).then_some(Material::Wood));
        assert_eq!(t.ignite_circle(CUT, 1.5), 2, "the peg is alight");
        assert!(detect(&mut t, None, true).is_empty(), "a flame still holds");
        the_slab_alone_was_offered(&offered_within(&mut t, 2000));
    }

    #[test]
    fn a_peg_of_ice_melting_frees_the_slab() {
        let mut t = hanging(|x, y| (x == STEM && (9..11).contains(&y)).then_some(Material::Ice));
        t.heat_circle(CUT, 1.5, 60);
        the_slab_alone_was_offered(&offered_within(&mut t, 300));
        assert!(t.material_at(STEM as i32, 9) != Some(Material::Ice) || t.material_at(STEM as i32, 10) != Some(Material::Ice));
    }

    #[test]
    fn acid_eating_through_the_stem_frees_the_slab() {
        // A slab of glass with a rim, which acid leaves alone, holds a pool of acid round
        // its stem of rock.
        let rim = |x: u32, y: u32| (x == SLAB.0 || x == SLAB.2 - 1) && (16..20).contains(&y);
        let pool = |x: u32, y: u32| (SLAB.0 + 1..SLAB.2 - 1).contains(&x) && x != STEM && (17..20).contains(&y);
        let mut t = hanging(|x, y| match (x, y) {
            _ if in_slab(x, y) || rim(x, y) => Some(Material::Glass),
            _ if pool(x, y) => Some(Material::Acid),
            _ => None,
        });
        the_slab_alone_was_offered(&offered_within(&mut t, 2000));
    }

    #[test]
    fn sand_draining_from_under_a_slab_frees_it() {
        // A tube of rock down to the bottom edge, with a floor at row 40 that has a hole in
        // it. Sand fills the tube above the floor, and a slab of rock rests on the sand,
        // touching nothing else.
        let slab = |x: u32, y: u32| (29..35).contains(&x) && (10..20).contains(&y);
        let mut t = terrain(64, 64, |x, y| match (x, y) {
            (27 | 36, 5..) => Some(Material::Rock),
            (28..36, 40) if !(31..33).contains(&x) => Some(Material::Rock),
            (28..36, 20..40) => Some(Material::Sand),
            _ if slab(x, y) => Some(Material::Rock),
            _ => None,
        });
        let offered = offered_within(&mut t, 600);
        assert_eq!(offered.len(), 1, "one piece is offered, once");
        assert_eq!(
            (offered[0].pos, offered[0].size, offered[0].pixels.len()),
            (IVec2::new(29, 10), UVec2::new(6, 10), 60),
            "the slab, and none of the sand"
        );
    }

    /// Cuts the stem and runs detection for a few ticks. Returns how many pieces were offered.
    fn offered_after_the_cut(t: &mut Terrain, tile_solid: Option<&dyn Fn(Vec2) -> bool>) -> usize {
        t.carve_circle(CUT, 2.0, |_| {});
        let mut offered = detect(t, tile_solid, true).len();
        assert!(t.fragment_pixels_searched() > 0, "the cut was looked into");
        for tick in 0..5 {
            t.simulate(tick);
            offered += detect(t, tile_solid, true).len();
        }
        offered
    }

    #[test]
    fn a_slab_that_still_touches_an_anchor_is_never_offered() {
        // Rock from the slab to each edge of the terrain in turn.
        let arms: [(&str, fn(u32, u32) -> bool); 4] = [
            ("left", |x, y| y == 25 && x < SLAB.0),
            ("right", |x, y| y == 25 && x >= SLAB.2),
            ("top", |x, y| x == 40 && y < SLAB.1),
            ("bottom", |x, y| x == 40 && y >= SLAB.3),
        ];
        for (edge, arm) in arms {
            let mut t = hanging(|x, y| arm(x, y).then_some(Material::Rock));
            assert_eq!(offered_after_the_cut(&mut t, None), 0, "held by the {edge} edge");
        }

        let mut t = hanging(|x, y| ((x, y) == (30, 25)).then_some(Material::Bedrock));
        assert_eq!(offered_after_the_cut(&mut t, None), 0, "held by one pixel of bedrock");

        let mut t = Terrain::new(64, 64, Vec2::ZERO, 3);
        let girder = t
            .define_material(MaterialDef {
                anchor: true,
                ..MaterialDef::new("girder", Phase::Static, 220)
            })
            .unwrap();
        t.generate_materials(|x, y| hangs(x, y).then(|| (colour(x, y), if (x, y) == (30, 25) { girder } else { Material::Rock })));
        t.set_fragments(Some(FragmentSettings::default()));
        assert_eq!(offered_after_the_cut(&mut t, None), 0, "held by a material a game made an anchor");

        let beside = |p: Vec2| (44.0..48.0).contains(&p.x) && (22.0..26.0).contains(&p.y);
        assert_eq!(offered_after_the_cut(&mut hanging(|_, _| None), Some(&beside)), 0, "held by a solid tile beside it");
        let under = |p: Vec2| (30.0..31.0).contains(&p.x) && (24.0..25.0).contains(&p.y);
        assert_eq!(offered_after_the_cut(&mut hanging(|_, _| None), Some(&under)), 0, "held by a solid tile it lies on");
        let apart = |p: Vec2| (46.0..50.0).contains(&p.x) && (22.0..26.0).contains(&p.y);
        assert_eq!(offered_after_the_cut(&mut hanging(|_, _| None), Some(&apart)), 1, "a tile two pixels off holds nothing");

        assert_eq!(offered_after_the_cut(&mut hanging(|_, _| None), None), 1, "and with no anchor it is offered");
    }

    #[test]
    fn a_search_that_runs_into_an_earlier_one_of_the_tick_finds_the_piece_held() {
        // The slab stands on a column down to the bottom edge. The stem is cut just above
        // the slab, so the cell that is looked at holds many pixels of the slab. The first
        // search runs down the column to the edge and leaves most of the slab unreached;
        // the searches after it begin in that rest, which has no anchor of its own.
        let mut t = hanging(|x, y| (x == 40 && y >= SLAB.3).then_some(Material::Rock));
        t.carve_circle(Vec2::new(31.5, 17.0), 1.5, |_| {});
        let cut = picture(&t);
        assert!(detect(&mut t, None, true).is_empty(), "held by the column, whichever pixel a search begins at");
        let (reached, _) = t.fragment_work_for_test();
        assert!(reached < 240, "and the later searches stopped at the first one's pixels: {reached} reached");
        assert!(picture(&t) == cut);
    }

    #[test]
    fn a_piece_larger_than_the_search_budget_stays() {
        let mut t = hanging(|_, _| None);
        t.set_fragments(Some(FragmentSettings {
            search_pixels: 100,
            ..FragmentSettings::default()
        }));
        t.carve_circle(CUT, 2.0, |_| {});
        let cut = picture(&t);
        let mut most = 0;
        for tick in 0..10 {
            t.simulate(tick);
            assert!(detect(&mut t, None, true).is_empty(), "248 pixels are more than a search of 100 reaches");
            let (reached, looked) = t.fragment_work_for_test();
            assert!(reached <= 2 * 100 && looked <= 100, "a tick's work is bounded: {reached} reached, {looked} looked at");
            most = most.max(reached);
        }
        assert!(most > 100, "a search reached the slab, and gave up at 101 pixels: {most}");
        assert!(picture(&t) == cut, "no pixel of it changed");
        assert_eq!(t.fragment_pixels_searched(), 0, "and once it was looked at, nothing more is");
    }

    /// The solid pixels below the cut, which were rock, are all sand of the same colour, and
    /// nothing else changed.
    fn crumbled_in_place(before: &[(Option<[u8; 4]>, Option<Material>)], t: &Terrain, pixels: usize) {
        let after = picture(t);
        let mut crumbled = 0;
        for (i, (was, is)) in before.iter().zip(&after).enumerate() {
            if i / 64 >= 12 && was.1.is_some() {
                assert_eq!((was.1, *is), (Some(Material::Rock), (was.0, Some(Material::Sand))), "pixel {i} is sand of the colour it had");
                crumbled += 1;
            } else {
                assert_eq!(was, is, "pixel {i} is as it was");
            }
        }
        assert_eq!(crumbled, pixels);
    }

    #[test]
    fn a_piece_under_the_least_size_becomes_sand_where_it_is_without_asking() {
        // A chip of six pixels on the end of the stem.
        let mut t = terrain(64, 64, |x, y| ((x == STEM && y < 12) || ((30..33).contains(&x) && (12..14).contains(&y))).then_some(Material::Rock));
        t.carve_circle(CUT, 2.0, |_| {});
        let cut = picture(&t);
        assert!(detect(&mut t, None, true).is_empty(), "six pixels are fewer than eight");
        crumbled_in_place(&cut, &t, 6);
        // And as sand it falls.
        for tick in 0..80 {
            t.simulate(tick);
            assert!(detect(&mut t, None, true).is_empty());
        }
        let on_the_bottom = (60..64)
            .flat_map(|y| (0..64).map(move |x| (x, y)))
            .filter(|&(x, y)| t.material_at(x, y) == Some(Material::Sand))
            .count();
        assert_eq!(on_the_bottom, 6, "the six grains lie at the bottom of the terrain");
    }

    #[test]
    fn a_piece_that_is_refused_becomes_sand_where_it_is() {
        let mut t = hanging(|_, _| None);
        t.carve_circle(CUT, 2.0, |_| {});
        let cut = picture(&t);
        let offered = detect(&mut t, None, false);
        the_slab_alone_was_offered(&offered);
        crumbled_in_place(&cut, &t, 248);
        for tick in 0..30 {
            t.simulate(tick);
            assert!(detect(&mut t, None, false).is_empty(), "sand is not offered again");
        }
    }

    /// The slab hanging in a terrain whose origin is not at a whole pixel, cut and lifted.
    /// Returns the terrain as it was before the lift, and the piece.
    fn lifted() -> (Terrain, Vec<(Option<[u8; 4]>, Option<Material>)>, Taken) {
        let mut t = hanging(|_, _| None);
        t.origin = Vec2::new(100.5, -20.25);
        t.carve_circle(t.origin + CUT, 2.0, |_| {});
        let cut = picture(&t);
        let piece = detect(&mut t, None, true).pop().expect("the slab is offered");
        (t, cut, piece)
    }

    #[test]
    fn a_lift_empties_the_piece_and_a_stamp_puts_the_same_bytes_back() {
        let (mut t, cut, piece) = lifted();
        // The pixel-centre rule: floor(origin + (x0, y0) + 0.5).
        assert_eq!((piece.pos, piece.size), (IVec2::new(101 + 20, -20 + 12), UVec2::new(24, 18)));
        let corner = piece.pos - IVec2::new(20, 12);
        let index = |offset: UVec2| ((piece.pos.y - corner.y) as usize + offset.y as usize) * 64 + (piece.pos.x - corner.x) as usize + offset.x as usize;
        let empty = picture(&t);
        for (i, &(offset, rgba, material)) in piece.pixels.iter().enumerate() {
            assert_eq!(cut[index(offset)], (Some(rgba), Some(material)), "the piece carries the pixel at {offset}");
            assert_eq!(empty[index(offset)], (Some([0; 4]), None), "and the terrain no longer has it");
            assert!(i == 0 || (piece.pixels[i - 1].0.y, piece.pixels[i - 1].0.x) < (offset.y, offset.x), "in row order");
        }
        assert_eq!(cut.iter().zip(&empty).filter(|(was, is)| was != is).count(), piece.pixels.len(), "nothing else changed");

        assert_eq!(t.stamp(piece.pos, piece.pixels.iter().copied()), 248);
        assert!(picture(&t) == cut, "stamped where it was, the terrain is as before the lift");

        // Five rows lower, in a terrain it was lifted from the same way.
        let (mut t, _, piece) = lifted();
        let mut wanted = picture(&t);
        for &(offset, rgba, material) in &piece.pixels {
            wanted[index(offset) + 5 * 64] = (Some(rgba), Some(material));
        }
        assert_eq!(t.stamp(piece.pos + IVec2::new(0, 5), piece.pixels.iter().copied()), 248);
        assert!(picture(&t) == wanted, "stamped five rows down, every pixel is five rows lower");
        assert!(detect(&mut t, None, true).is_empty(), "a stamp is an addition: it frees nothing");
    }

    #[test]
    fn a_stamp_leaves_out_what_falls_outside_the_terrain() {
        let (mut t, _, piece) = lifted();
        // The box is 18 rows high and its top was at row 12: 40 rows down, row 52, leaves 12
        // rows of the terrain's 64.
        let inside = piece.pixels.iter().filter(|(offset, ..)| offset.y < 12).count() as u32;
        assert_eq!(t.stamp(piece.pos + IVec2::new(0, 40), piece.pixels.iter().copied()), inside);
        assert!(inside > 0 && inside < 248);
    }

    #[test]
    fn a_lift_is_one_removal_in_the_edit_log_and_undoes() {
        let mut t = hanging(|_, _| None);
        t.keep_edits(4096);
        let (whole, start) = (picture(&t), t.edit_mark());
        t.carve_circle(CUT, 2.0, |_| {});
        let cut = t.edit_mark();
        let offered = detect(&mut t, None, true);
        the_slab_alone_was_offered(&offered);
        assert_eq!(t.edit_mark() - cut, offered[0].pixels.len() as u64, "one entry for each pixel of the piece");
        assert!(t.undo_edits(start));
        assert!(picture(&t) == whole, "undone to before the cut, the slab hangs again");
        // And forward again, to the terrain without it.
        assert!(t.undo_edits(cut + 248) && t.pixel(30, 25) == Some([0; 4]));
    }

    #[test]
    fn sand_pouring_through_the_air_stays_sand() {
        let mut t = terrain(64, 128, |x, y| ((20..44).contains(&x) && (4..14).contains(&y)).then_some(Material::Sand));
        let mut searched = 0;
        for tick in 0..60 {
            assert!(t.simulate(tick) > 0, "the sand is falling");
            t.break_off(None, |_| panic!("sand in the air is no Fragment"));
            assert!(t.fragments_at_rest_for_test());
            let (reached, looked) = t.fragment_work_for_test();
            assert_eq!(t.fragment_pixels_searched(), reached + looked);
            searched += reached;
        }
        assert!(searched > 0, "the falling sand was searched and found to be all powder");
        assert_eq!(
            (0..128)
                .flat_map(|y| (0..64).map(move |x| (x, y)))
                .filter(|&(x, y)| t.material_at(x, y) == Some(Material::Sand))
                .count(),
            240
        );
    }

    #[test]
    fn a_plate_held_only_through_a_heap_of_sand_falls_when_the_heap_loses_its_hold() {
        // A plate of rock carries a heap of sand whose tip touches a pin that is an anchor.
        // The pin is all that holds them, and nothing but sand is near it.
        let mut t = Terrain::new(96, 96, Vec2::ZERO, 0);
        let pin = t.define_material(MaterialDef { anchor: true, ..MaterialDef::new("pin", Phase::Static, 200) }).unwrap();
        let heap = |x: u32, y: u32| (21..=50).contains(&y) && x.abs_diff(48) <= y - 21;
        t.generate_materials(|x, y| match (x, y) {
            (48, 20) => Some((colour(x, y), pin)),
            (10..86, 51..55) => Some((colour(x, y), Material::Rock)),
            _ => heap(x, y).then_some((colour(x, y), Material::Sand)),
        });
        t.set_fragments(Some(FragmentSettings::default()));
        for tick in 0..30 {
            assert_eq!(t.simulate(tick), 0, "the heap rests");
            assert!(detect(&mut t, None, true).is_empty(), "the pin holds it");
        }
        t.carve_circle(Vec2::new(48.5, 20.5), 0.5, |_| {});
        assert_eq!(t.material_at(48, 20), None, "the pin is gone");
        let offered = detect(&mut t, None, true);
        assert_eq!(offered.len(), 1, "the plate and its heap are one free piece");
        let plate = offered[0].pixels.iter().filter(|(_, _, material)| *material == Material::Rock).count();
        let sand = offered[0].pixels.iter().filter(|(_, _, material)| *material == Material::Sand).count();
        assert_eq!((plate, sand), (76 * 4, 30 * 30), "all of the plate, and the sand that rests on it");
    }

    #[test]
    fn a_free_piece_is_found_while_a_large_held_mass_is_cut_every_tick() {
        // A bar of 320 pixels floats in the first row of cells: more than a search of 64
        // reaches, so it counts as held, and each look at it uses up a tick's searching.
        // A small slab hangs lower down by a stem, in cells that come after the bar's.
        let bar = |x: u32, y: u32| (20..180).contains(&x) && (8..10).contains(&y);
        let slab = |x: u32, y: u32| (x == 200 && y < 40) || ((197..203).contains(&x) && (40..46).contains(&y));
        let mut t = terrain(256, 64, |x, y| (bar(x, y) || slab(x, y)).then_some(Material::Rock));
        t.set_fragments(Some(FragmentSettings {
            search_pixels: 64,
            ..FragmentSettings::default()
        }));
        t.carve_circle(Vec2::new(200.5, 30.5), 1.5, |_| {});
        let mut found = None;
        for tick in 0..40u32 {
            // One pixel off the end of the bar, which marks its cell again.
            t.carve_circle(Vec2::new(20.5 + (tick / 2) as f32, 8.5 + (tick % 2) as f32), 0.6, |_| {});
            let offered = detect(&mut t, None, true);
            let (reached, looked) = t.fragment_work_for_test();
            assert!(reached <= 2 * 64 && looked <= 64, "tick {tick} kept to its share: {reached} reached, {looked} looked at");
            if let Some(piece) = offered.first() {
                assert_eq!((offered.len(), piece.pos, piece.size, piece.pixels.len()), (1, IVec2::new(197, 32), UVec2::new(6, 14), 44));
                found = Some(tick);
                break;
            }
        }
        // A cell is 324 looks at most, six ticks at 64 a tick, and two cells are looked at:
        // the bar's, then the stem's, though the bar's is marked again behind the cursor.
        assert!(found.is_some_and(|tick| tick < 12), "the slab was offered at tick {found:?}");
    }

    #[test]
    fn with_detection_off_nothing_is_looked_at_and_the_slab_hangs() {
        let mut t = hanging(|_, _| None);
        // On, then off again: nothing is left of it.
        t.set_fragments(None);
        assert_eq!(t.fragments(), None);
        t.carve_circle(CUT, 2.0, |_| {});
        t.explode(Vec2::new(46.0, 25.0), 3.0, 0, |_| {});
        let cut = picture(&t);
        t.break_off(None, |_| panic!("nothing is offered while detection is off"));
        assert_eq!(t.fragment_pixels_searched(), 0);
        assert!(picture(&t) == cut, "the slab hangs in the air");

        // Turned on afterwards, it starts from nothing: only a removal from now on is looked into.
        t.set_fragments(Some(FragmentSettings::default()));
        assert!(detect(&mut t, None, true).is_empty() && t.fragment_pixels_searched() == 0);
    }

    #[test]
    fn settings_are_held_to_their_ranges() {
        let mut t = hanging(|_, _| None);
        assert_eq!(
            t.fragments(),
            Some(FragmentSettings {
                search_pixels: 16_000,
                min_pixels: 8,
                gravity: 0.15
            })
        );
        t.set_fragments(Some(FragmentSettings {
            search_pixels: 1,
            min_pixels: 0,
            gravity: f32::NAN,
        }));
        assert_eq!(
            t.fragments(),
            Some(FragmentSettings {
                search_pixels: 64,
                min_pixels: 1,
                gravity: 0.15
            })
        );
        t.set_fragments(Some(FragmentSettings {
            search_pixels: u32::MAX,
            min_pixels: u32::MAX,
            gravity: 99.0,
        }));
        assert_eq!(
            t.fragments(),
            Some(FragmentSettings {
                search_pixels: 65_536,
                min_pixels: 65_536,
                gravity: 16.0
            })
        );
        t.set_fragments(Some(FragmentSettings {
            gravity: -1.0,
            ..FragmentSettings::default()
        }));
        assert_eq!(t.fragments().map(|s| s.gravity), Some(0.0));
    }

    #[test]
    fn changing_the_settings_keeps_what_is_marked_and_a_new_terrain_forgets_it() {
        let mut t = hanging(|_, _| None);
        t.carve_circle(CUT, 2.0, |_| {});
        t.set_fragments(Some(FragmentSettings {
            min_pixels: 4,
            ..FragmentSettings::default()
        }));
        the_slab_alone_was_offered(&detect(&mut t, None, true));

        let mut t = hanging(|_, _| None);
        t.carve_circle(CUT, 2.0, |_| {});
        // The same terrain made anew, with the cut in it: nothing was removed from this one.
        let cut = picture(&t);
        t.generate_materials(|x, y| cut[(y * 64 + x) as usize].1.map(|material| (colour(x, y), material)));
        assert!(detect(&mut t, None, true).is_empty() && t.fragment_pixels_searched() == 0);
    }

    #[test]
    fn snow_blown_from_under_a_slab_frees_it() {
        // The slab rests on one pixel of snow on a post of rock, and touches nothing else.
        // The wind moves lying snow with `move_pixel`.
        let mut t = terrain(64, 64, |x, y| match (x, y) {
            _ if in_slab(x, y) => Some(Material::Rock),
            (STEM, 30) => Some(Material::Snow),
            (STEM, 31..) => Some(Material::Rock),
            _ => None,
        });
        assert!(detect(&mut t, None, true).is_empty(), "nothing was removed yet");
        assert!(t.move_pixel((STEM as i32, 30), (50, 30)));
        the_slab_alone_was_offered(&detect(&mut t, None, true));
    }
}
