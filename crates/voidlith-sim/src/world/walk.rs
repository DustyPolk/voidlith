//! The walk map (SPEC.md section 15.6): a coarse grid over the terrain
//! and the solid tiles of every loaded map that says, for up to four kinds of actor, where
//! one fits and to which of its eight neighbours it can move. It serves actors that move
//! freely, with no gravity: every actor of a world seen from above, and fliers in a side
//! view. Paths over it are in `paths`.
//!
//! A cell is `WALK_CELL` pixels square. It is blocked if any pixel in it is solid terrain
//! (but for lying snow in a world seen from above, which a walker crosses) or lies where a tile, a layer drawn with an offset or a tile object can collide (an
//! animated tile with a solid frame blocks whatever frame it shows, so the map does not
//! change with the clock); it is wet if any pixel in it is a liquid. Gases are open.
//!
//! The map is worked out from the world, so it is not in snapshots. Terrain and tile maps
//! note what changes in them (`PixelGrid::mark`, `Tilemap::write_cell`), by blocks of
//! `WALK_REGION` pixels; a reading works out again the regions under those changes, and the
//! fits and links near them, and nothing else. A restore undoes edits through the same
//! calls, so after a rewind the map is rebuilt where the world went back. A terrain made
//! anew, a map loaded, unloaded or moved, or a layer moved, makes it whole again.
//!
//! Each region keeps the version of the map in which its cells last came out different, so
//! that what is made from the map (the flow fields of `paths`) knows whether the world under
//! it changed.

use glam::Vec2;

use super::Ground;
use super::terrain::Terrain;
use super::tilemap::{MapChange, Tilemap};
use crate::view::View;

/// The side of a cell, in pixels.
pub const WALK_CELL: u32 = 4;
/// The side of a region, the part of the map worked out again at once, in pixels.
pub const WALK_REGION: u32 = 32;
/// The side of a region, in cells.
const REGION_CELLS: u32 = WALK_REGION / WALK_CELL;
/// The most kinds of actor a walk map serves.
pub const MAX_WALK_KINDS: usize = 4;
/// The widest and tallest a kind can be, in cells: 32 pixels. A bigger box is taken as this.
pub const MAX_KIND_CELLS: u32 = 8;
/// The most cells a walk map holds. A world bigger than that is cut off at the bottom: the
/// cells past it are blocked.
pub const MAX_WALK_CELLS: usize = 1 << 22;
/// The eight ways out of a cell, in the order of the bits of `WalkMap::links`: right, down
/// and right, down, down and left, left, up and left, up, up and right. Rows grow down.
pub const DIRECTIONS: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

/// A cell's own flags.
const BLOCKED: u8 = 1;
const WET: u8 = 2;
/// A kind's flags at a cell: it fits with its feet there, and its box holds a liquid.
const FITS: u8 = 1;

/// A kind of actor the walk map serves: the size of its box and what a liquid costs it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WalkKind {
    /// The width of its box, in pixels: `2 * Actor::half_width`.
    pub width: f32,
    /// The height of its box, in pixels: `Actor::height`.
    pub height: f32,
    /// What moving with its box in a liquid costs, against 1 on dry ground. Not finite
    /// (`f32::INFINITY`) keeps it out of liquids: a cell where its box would hold a liquid
    /// is one where it does not fit. 2 by default.
    pub liquid_cost: f32,
}

impl WalkKind {
    /// A kind with a box `width` by `height` pixels, to whom a liquid costs 2.
    pub fn new(width: f32, height: f32) -> WalkKind {
        WalkKind { width, height, liquid_cost: 2.0 }
    }

    /// The kind of an actor, from its box.
    #[cfg(feature = "sim-actors")]
    pub fn of(actor: &crate::actors::Actor) -> WalkKind {
        WalkKind::new(actor.half_width * 2.0, actor.height)
    }

    /// How many cells its box takes, across and down: at least one, at most
    /// `MAX_KIND_CELLS`.
    pub fn cells(&self) -> (u32, u32) {
        let n = |px: f32| ((px / WALK_CELL as f32).ceil() as u32).clamp(1, MAX_KIND_CELLS);
        (n(self.width), n(self.height))
    }

    fn enters_liquid(&self) -> bool {
        self.liquid_cost.is_finite()
    }
}

/// One kind's part of the map.
struct KindMap {
    kind: WalkKind,
    /// Its box in cells: across and down.
    w: i32,
    h: i32,
    /// Per cell: `FITS` and `WET`.
    fit: Vec<u8>,
    /// Per cell: one bit for each way out it can take, in the order of `DIRECTIONS`.
    links: Vec<u8>,
}

clone_in_place!(KindMap { kind, w, h, fit, links });

impl KindMap {
    /// The anchors whose box holds a cell of the rectangle of cells x0, y0, x1, y1
    /// (exclusive). A box with its feet at (ax, ay) covers the columns `ax - (w - 1) / 2` to
    /// `ax + w / 2` and the rows `ay - h + 1` to `ay`.
    fn reach(&self, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
        (x0 - self.w / 2, y0, x1 + (self.w - 1) / 2, y1 + self.h - 1)
    }
}

/// What the map was made from: the world's box in whole pixels (left, top, right, bottom),
/// the maps by their serials and places, and the terrain.
#[derive(Copy, Clone, Debug, PartialEq)]
struct WorldKey {
    bounds: (i32, i32, i32, i32),
    maps: u64,
    terrain: u64,
}

impl WorldKey {
    fn of(terrain: Option<&Terrain>, maps: &[Tilemap]) -> WorldKey {
        let mut b: Option<(i32, i32, i32, i32)> = None;
        let mut grow = |min: Vec2, max: Vec2| {
            let (x0, y0, x1, y1) = (min.x.floor() as i32, min.y.floor() as i32, max.x.ceil() as i32, max.y.ceil() as i32);
            b = Some(b.map_or((x0, y0, x1, y1), |(a, c, d, e)| (a.min(x0), c.min(y0), d.max(x1), e.max(y1))));
        };
        if let Some(t) = terrain {
            let (w, h) = t.size();
            grow(t.origin, t.origin + Vec2::new(w as f32, h as f32));
        }
        let mut key = 0u64;
        for m in maps.iter().filter(|m| m.is_loaded()) {
            grow(m.origin, m.origin + Vec2::new((m.size.0 * m.tile.0) as f32, (m.size.1 * m.tile.1) as f32));
            if let Some((lo, hi)) = m.solid_extent() {
                grow(lo, hi);
            }
            key = key.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(m.serial).rotate_left(17) ^ m.walk_key();
        }
        WorldKey { bounds: b.unwrap_or((0, 0, 0, 0)), maps: key, terrain: terrain.map_or(0, |t| t.id()) }
    }
}

/// Which blocks of a terrain's pixels changed since the walk map last looked: one bit for
/// each block of `WALK_REGION` pixels, in the terrain's own pixels. Empty, and free, until a
/// walk map starts it.
#[derive(Debug, Default)]
pub(crate) struct StaleBlocks {
    across: u32,
    down: u32,
    bits: Vec<u64>,
    any: bool,
}

clone_in_place!(StaleBlocks { across, down, bits, any });

impl StaleBlocks {
    /// Starts keeping changes of a terrain `w` by `h` pixels, with none noted.
    pub(super) fn start(&mut self, w: u32, h: u32) {
        (self.across, self.down) = (w.div_ceil(WALK_REGION), h.div_ceil(WALK_REGION));
        let words = ((self.across * self.down) as usize).div_ceil(64);
        self.bits.clear();
        self.bits.resize(words, 0);
        self.any = false;
    }

    /// Notes that the pixels x0, y0, x1, y1 (exclusive) changed. Free until started.
    pub fn note(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        if self.bits.is_empty() || x1 <= x0 || y1 <= y0 {
            return;
        }
        let (bx1, by1) = (((x1 - 1) / WALK_REGION).min(self.across - 1), ((y1 - 1) / WALK_REGION).min(self.down - 1));
        for by in (y0 / WALK_REGION).min(by1)..=by1 {
            for bx in (x0 / WALK_REGION).min(bx1)..=bx1 {
                let i = (by * self.across + bx) as usize;
                self.bits[i / 64] |= 1 << (i % 64);
            }
        }
        self.any = true;
    }

    /// Calls `f` with every block noted, across and down, and forgets them.
    pub(super) fn take(&mut self, mut f: impl FnMut(u32, u32)) {
        if !self.any {
            return;
        }
        self.any = false;
        for (w, word) in self.bits.iter_mut().enumerate() {
            while *word != 0 {
                let i = w as u32 * 64 + word.trailing_zeros();
                *word &= *word - 1;
                f(i % self.across, i / self.across);
            }
        }
    }
}

/// The walk map. A game turns it on with `World::enable_walk_map` and reads it with
/// `World::walk_map`, which brings it up to date first.
pub struct WalkMap {
    /// The world pixel of the top-left corner of cell (0, 0).
    origin: (i32, i32),
    cols: i32,
    rows: i32,
    /// Per cell: `BLOCKED` and `WET`.
    flags: Vec<u8>,
    kinds: Vec<KindMap>,
    /// What the map was made from; `None` until it is first made.
    key: Option<WorldKey>,
    /// Regions across and down, and one byte each: noted as changed in this reading.
    region_cols: i32,
    region_rows: i32,
    noted: Vec<u8>,
    /// The regions noted in this reading, by index.
    list: Vec<u32>,
    /// For each map, the box in which it can be solid, found once a reading.
    extents: Vec<Option<(Vec2, Vec2)>>,
    regions_rebuilt: u64,
    /// Goes up by one at each reading in which a region's cells came out different.
    version: u64,
    /// Per region: the version in which its cells last came out different.
    stamps: Vec<u64>,
}

clone_in_place!(WalkMap { origin, cols, rows, flags, kinds, key, region_cols, region_rows, noted, list, extents, regions_rebuilt, version, stamps });

impl WalkMap {
    pub(crate) fn new(kinds: &[WalkKind]) -> WalkMap {
        let kinds = kinds
            .iter()
            .take(MAX_WALK_KINDS)
            .map(|&kind| {
                let (w, h) = kind.cells();
                KindMap { kind, w: w as i32, h: h as i32, fit: Vec::new(), links: Vec::new() }
            })
            .collect();
        WalkMap { origin: (0, 0), cols: 0, rows: 0, flags: Vec::new(), kinds, key: None, region_cols: 0, region_rows: 0, noted: Vec::new(), list: Vec::new(), extents: Vec::new(), regions_rebuilt: 0, version: 0, stamps: Vec::new() }
    }

    /// The world position of the top-left corner of cell (0, 0).
    pub fn origin(&self) -> Vec2 {
        Vec2::new(self.origin.0 as f32, self.origin.1 as f32)
    }

    /// How many cells across and down.
    pub fn size(&self) -> (u32, u32) {
        (self.cols as u32, self.rows as u32)
    }

    /// The kinds of actor it serves, in the order given; a kind is named by its place here.
    pub fn kinds(&self) -> impl Iterator<Item = WalkKind> + '_ {
        self.kinds.iter().map(|k| k.kind)
    }

    pub(crate) fn invalidate(&mut self) {
        self.key = None;
    }

    /// How many regions of `WALK_REGION` pixels have been worked out since the map was
    /// turned on: every region when it is made whole, then those under changes.
    pub fn regions_rebuilt(&self) -> u64 {
        self.regions_rebuilt
    }

    /// The version of the map: it goes up by one at each reading in which a region's cells
    /// came out different.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Whether any cell came out different, since `version`, that could change the fits or
    /// links of the cells x0, y0, x1, y1 (exclusive): a region within one region of them.
    pub(crate) fn changed_since(&self, version: u64, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> bool {
        let n = REGION_CELLS as i32;
        let (rx0, ry0) = ((x0.div_euclid(n) - 1).max(0), (y0.div_euclid(n) - 1).max(0));
        let (rx1, ry1) = (((x1 - 1).div_euclid(n) + 1).min(self.region_cols - 1), ((y1 - 1).div_euclid(n) + 1).min(self.region_rows - 1));
        (ry0..=ry1).any(|ry| (rx0..=rx1).any(|rx| self.stamps[(ry * self.region_cols + rx) as usize] > version))
    }

    fn index(&self, cx: i32, cy: i32) -> Option<usize> {
        (cx >= 0 && cy >= 0 && cx < self.cols && cy < self.rows).then(|| (cy * self.cols + cx) as usize)
    }

    /// Whether a cell holds something solid. Outside the map, every cell is.
    pub fn blocked(&self, cx: i32, cy: i32) -> bool {
        self.index(cx, cy).is_none_or(|i| self.flags[i] & BLOCKED != 0)
    }

    /// Whether a cell holds a liquid.
    pub fn liquid(&self, cx: i32, cy: i32) -> bool {
        self.index(cx, cy).is_some_and(|i| self.flags[i] & WET != 0)
    }

    /// Whether an actor of the kind fits with its feet in the cell: no cell of its box is
    /// blocked or outside the map, and, for a kind kept out of liquids, none is wet.
    pub fn fits(&self, kind: usize, cx: i32, cy: i32) -> bool {
        self.kind_at(kind, cx, cy).is_some_and(|(k, i)| k.fit[i] & FITS != 0)
    }

    /// The ways out of the cell an actor of the kind can take, one bit each in the order of
    /// `DIRECTIONS`: to a neighbour where it fits, and across a corner only if it fits in
    /// both cells beside the corner too. 0 where it does not fit.
    pub fn links(&self, kind: usize, cx: i32, cy: i32) -> u8 {
        self.kind_at(kind, cx, cy).map_or(0, |(k, i)| k.links[i])
    }

    /// What it costs an actor of the kind to be in the cell: 1, or its `liquid_cost` if its
    /// box holds a liquid there; `None` where it does not fit.
    pub fn cost(&self, kind: usize, cx: i32, cy: i32) -> Option<f32> {
        let (k, i) = self.kind_at(kind, cx, cy)?;
        let f = k.fit[i];
        (f & FITS != 0).then_some(if f & WET != 0 { k.kind.liquid_cost } else { 1.0 })
    }

    /// Where an actor of the kind stands with its feet in the cell: the middle of the bottom
    /// edge of its box of cells, as `Actor::pos` is.
    pub fn point(&self, kind: usize, cx: i32, cy: i32) -> Vec2 {
        let (w, _) = self.kinds.get(kind).map_or((1, 1), |k| (k.w, k.h));
        let c = WALK_CELL as f32;
        Vec2::new(self.origin.0 as f32 + (cx - (w - 1) / 2) as f32 * c + w as f32 * c * 0.5, self.origin.1 as f32 + (cy + 1) as f32 * c)
    }

    /// The cell whose `point` for the kind is nearest to a world position.
    pub fn cell_at(&self, kind: usize, pos: Vec2) -> (i32, i32) {
        let (w, _) = self.kinds.get(kind).map_or((1, 1), |k| (k.w, k.h));
        let c = WALK_CELL as f32;
        let x = ((pos.x - self.origin.0 as f32 - w as f32 * c * 0.5) / c).round() as i32 + (w - 1) / 2;
        let y = ((pos.y - self.origin.1 as f32) / c).round() as i32 - 1;
        (x, y)
    }

    /// A kind's cells, for the paths' inner loops: per cell its flags (`FITS` in bit 0, a
    /// liquid in its box in bit 1) and its links.
    pub(crate) fn kind_cells(&self, kind: usize) -> Option<(&[u8], &[u8])> {
        self.kinds.get(kind).map(|k| (&k.fit[..], &k.links[..]))
    }

    fn kind_at(&self, kind: usize, cx: i32, cy: i32) -> Option<(&KindMap, usize)> {
        Some((self.kinds.get(kind)?, self.index(cx, cy)?))
    }

    /// Brings the map up to date with the world.
    pub(crate) fn refresh(&mut self, ground: &Ground<'_>) {
        let (terrain, maps) = (ground.terrain, ground.tilemaps);
        let key = WorldKey::of(terrain, maps);
        if self.key != Some(key) {
            self.make_whole(key, ground);
            return;
        }
        self.list.clear();
        if let Some(t) = terrain {
            let o = t.origin;
            t.take_walk_stale(|bx, by| {
                let min = o + Vec2::new((bx * WALK_REGION) as f32, (by * WALK_REGION) as f32);
                self.note(min, min + Vec2::splat(WALK_REGION as f32));
            });
        }
        for m in maps.iter().filter(|m| m.is_loaded()) {
            let tile = Vec2::new(m.tile.0 as f32, m.tile.1 as f32);
            // A layer drawn with an offset collides on its own grid: a cell changed there
            // may be anywhere within its offset.
            let (lo, hi) = m.layers.iter().filter(|l| l.parallax == Vec2::ONE).fold((Vec2::ZERO, Vec2::ZERO), |(lo, hi), l| (lo.min(l.offset), hi.max(l.offset)));
            match m.walk_stale.take() {
                MapChange::None => {}
                MapChange::Cells(x0, y0, x1, y1) => self.note(m.origin + Vec2::new(x0 as f32, y0 as f32) * tile + lo, m.origin + Vec2::new(x1 as f32, y1 as f32) * tile + hi),
                MapChange::All => {
                    self.note(m.origin + lo, m.origin + Vec2::new(m.size.0 as f32, m.size.1 as f32) * tile + hi);
                    for &(a, b) in m.object_solids() {
                        self.note(a, b);
                    }
                }
            }
        }
        if self.list.is_empty() {
            return;
        }
        self.find_extents(maps);
        self.regions_rebuilt += self.list.len() as u64;
        let mut changed = 0;
        for n in 0..self.list.len() {
            let region = self.list[n];
            self.noted[region as usize] = 0;
            if self.read_cells(self.region_cells(region), ground) {
                self.list[changed] = region;
                changed += 1;
            }
        }
        self.list.truncate(changed);
        if changed == 0 {
            return;
        }
        self.version += 1;
        for &r in &self.list {
            self.stamps[r as usize] = self.version;
        }
        for k in 0..self.kinds.len() {
            for n in 0..self.list.len() {
                let r = self.kinds[k].reach(self.region_cells(self.list[n]));
                self.fit(k, r);
            }
            for n in 0..self.list.len() {
                let (x0, y0, x1, y1) = self.kinds[k].reach(self.region_cells(self.list[n]));
                self.link(k, (x0 - 1, y0 - 1, x1 + 1, y1 + 1));
            }
        }
    }

    /// Makes the whole map again from the world.
    fn make_whole(&mut self, key: WorldKey, ground: &Ground<'_>) {
        let (terrain, maps) = (ground.terrain, ground.tilemaps);
        let (x0, y0, x1, y1) = key.bounds;
        self.origin = (x0, y0);
        self.cols = (((x1 - x0).max(0) as u32).div_ceil(WALK_CELL) as i32).min(MAX_WALK_CELLS as i32);
        self.rows = (((y1 - y0).max(0) as u32).div_ceil(WALK_CELL) as i32).min((MAX_WALK_CELLS / self.cols.max(1) as usize) as i32);
        let n = (self.cols * self.rows) as usize;
        self.flags.clear();
        self.flags.resize(n, 0);
        for k in &mut self.kinds {
            k.fit.clear();
            k.fit.resize(n, 0);
            k.links.clear();
            k.links.resize(n, 0);
        }
        (self.region_cols, self.region_rows) = ((self.cols as u32).div_ceil(REGION_CELLS) as i32, (self.rows as u32).div_ceil(REGION_CELLS) as i32);
        let regions = (self.region_cols * self.region_rows) as usize;
        self.noted.clear();
        self.noted.resize(regions, 0);
        self.list.clear();
        self.list.reserve(regions);
        // From now on the terrain and the maps note what changes; what they noted before is
        // in what is made now.
        if let Some(t) = terrain {
            t.start_walk_stale();
        }
        for m in maps {
            m.walk_stale.set(MapChange::None);
        }
        self.find_extents(maps);
        let all = (0, 0, self.cols, self.rows);
        self.read_cells(all, ground);
        for k in 0..self.kinds.len() {
            self.fit(k, all);
            self.link(k, all);
        }
        self.regions_rebuilt += regions as u64;
        self.version += 1;
        self.stamps.clear();
        self.stamps.resize(regions, self.version);
        self.key = Some(key);
    }

    /// Notes that the world box `min` to `max` changed: the regions it touches are worked
    /// out again in this reading.
    fn note(&mut self, min: Vec2, max: Vec2) {
        let c = (WALK_CELL * REGION_CELLS) as f32;
        let o = self.origin();
        let (lo, hi) = (((min - o) / c).floor(), ((max - o - Vec2::splat(0.001)) / c).floor());
        let (rx0, ry0) = ((lo.x as i32).max(0), (lo.y as i32).max(0));
        let (rx1, ry1) = ((hi.x as i32).min(self.region_cols - 1), (hi.y as i32).min(self.region_rows - 1));
        for ry in ry0..=ry1 {
            for rx in rx0..=rx1 {
                let i = (ry * self.region_cols + rx) as usize;
                if self.noted[i] == 0 {
                    self.noted[i] = 1;
                    self.list.push(i as u32);
                }
            }
        }
    }

    /// The cells of a region: x0, y0, x1, y1 (exclusive).
    fn region_cells(&self, region: u32) -> (i32, i32, i32, i32) {
        let n = REGION_CELLS as i32;
        let (rx, ry) = (region as i32 % self.region_cols, region as i32 / self.region_cols);
        (rx * n, ry * n, ((rx + 1) * n).min(self.cols), ((ry + 1) * n).min(self.rows))
    }

    fn find_extents(&mut self, maps: &[Tilemap]) {
        self.extents.clear();
        self.extents.extend(maps.iter().map(|m| m.is_loaded().then(|| m.solid_extent()).flatten()));
    }

    /// Works out the flags of the cells x0, y0, x1, y1 (exclusive) from the world, and says
    /// whether any came out different.
    fn read_cells(&mut self, (x0, y0, x1, y1): (i32, i32, i32, i32), ground: &Ground<'_>) -> bool {
        let (terrain, maps) = (ground.terrain, ground.tilemaps);
        let c = WALK_CELL as f32;
        let mut changed = false;
        for cy in y0..y1 {
            for cx in x0..x1 {
                let min = Vec2::new((self.origin.0 + cx * WALK_CELL as i32) as f32, (self.origin.1 + cy * WALK_CELL as i32) as f32);
                let max = min + Vec2::splat(c);
                let mut f = terrain.map_or(0, |t| terrain_flags(t, min, max, ground.view));
                if f & BLOCKED == 0
                    && maps.iter().zip(&self.extents).any(|(m, e)| e.is_some_and(|(lo, hi)| min.x < hi.x && max.x > lo.x && min.y < hi.y && max.y > lo.y) && m.blocks_walk(min, max))
                {
                    f |= BLOCKED;
                }
                let old = std::mem::replace(&mut self.flags[(cy * self.cols + cx) as usize], f);
                changed |= old != f;
            }
        }
        changed
    }

    /// Works out whether kind `k` fits at the anchors x0, y0, x1, y1 (exclusive), clipped
    /// to the map.
    fn fit(&mut self, k: usize, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        let (cols, rows) = (self.cols, self.rows);
        let km = &mut self.kinds[k];
        let (w, h, dry) = (km.w, km.h, !km.kind.enters_liquid());
        for ay in y0.max(0)..y1.min(rows) {
            for ax in x0.max(0)..x1.min(cols) {
                let (left, top) = (ax - (w - 1) / 2, ay - h + 1);
                let mut v = 0;
                if left >= 0 && top >= 0 && left + w <= cols {
                    v = FITS;
                    'cells: for y in top..=ay {
                        for &f in &self.flags[(y * cols + left) as usize..(y * cols + left + w) as usize] {
                            if f & BLOCKED != 0 || (dry && f & WET != 0) {
                                v = 0;
                                break 'cells;
                            }
                            v |= f & WET;
                        }
                    }
                }
                km.fit[(ay * cols + ax) as usize] = v;
            }
        }
    }

    /// Works out the links of kind `k` at the cells x0, y0, x1, y1 (exclusive), clipped to
    /// the map, from its fits.
    fn link(&mut self, k: usize, (x0, y0, x1, y1): (i32, i32, i32, i32)) {
        let (cols, rows) = (self.cols, self.rows);
        let km = &mut self.kinds[k];
        let fits = |x: i32, y: i32| x >= 0 && y >= 0 && x < cols && y < rows && km.fit[(y * cols + x) as usize] & FITS != 0;
        for y in y0.max(0)..y1.min(rows) {
            for x in x0.max(0)..x1.min(cols) {
                let mut links = 0u8;
                if fits(x, y) {
                    for (bit, &(dx, dy)) in DIRECTIONS.iter().enumerate() {
                        let open = fits(x + dx, y + dy) && (dx == 0 || dy == 0 || (fits(x + dx, y) && fits(x, y + dy)));
                        links |= (open as u8) << bit;
                    }
                }
                km.links[(y * cols + x) as usize] = links;
            }
        }
    }
}

/// The flags of the world box `min` to `max` from a terrain's pixels: blocked if any is
/// solid, wet if any is a liquid. Seen from above, what lies on the floor does not block
/// (`materials::lies`, the test the movers make through `Terrain::blocks_from_above`).
fn terrain_flags(t: &Terrain, min: Vec2, max: Vec2, view: View) -> u8 {
    let (blocked, wet) = t.walk_box_flags(min, max, view);
    if blocked { BLOCKED } else if wet { WET } else { 0 }
}
