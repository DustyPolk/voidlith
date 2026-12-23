//! The sky line (SPEC.md section 13.4): for every column of world pixels,
//! the height where the sky ends, from the terrain's pixels and the solid tiles of every
//! loaded map. A point above it is exposed to the sky: rain reaches it. Liquids and gases
//! do not count as solid, so rain falls into water and through smoke. An animated tile with
//! a solid frame counts whatever frame it shows: the line does not follow the clock, so it is
//! the same whenever a column was scanned.
//!
//! Until a game turns it on with `World::enable_sky_line`, a query scans its column
//! there and then, and nothing is kept. Turned on, the line is kept, one `i16` a column
//! over the width of the world, and only columns under a change that reaches the line or
//! above it are scanned again, by `World::update_sky_line`: no edits, no work. The engine
//! calls it at the start of every tick and `simulate_materials` after the terrain moves; a
//! restore of a snapshot calls it after undoing the edits, and a World Save's load makes the
//! line whole. So a rewound or loaded session reads the same line as the original did.

use glam::Vec2;

use super::materials::LIQUID;
use super::terrain::Terrain;
use super::tilemap::Tilemap;

/// The most columns the sky line keeps. A world wider than this is open sky past them.
pub const MAX_SKY_COLUMNS: usize = 16_384;
/// The most eaves `World::eaves` reports at once.
pub const MAX_EAVES: usize = 64;
/// How far, in pixels, a column's sky line must stand above its neighbour's for its edge
/// to be an eave.
pub const EAVE_DROP: i32 = 6;
/// Stored for a column with nothing solid in it, all the way down.
const OPEN: i16 = i16::MAX;

/// A roof edge or a ledge with air beside it, where run-off falls.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Eave {
    /// The world position of the roof's corner: the outer edge of the column, at the
    /// height of its sky line.
    pub pos: Vec2,
    /// Which side the air is on: -1 to the left, 1 to the right.
    pub side: i8,
}

/// The kept sky line.
pub(crate) struct SkyLine {
    /// The world's box, as it was when the line was last made whole: left, top, right,
    /// bottom, in whole pixels, how many maps there were, and which terrain (0 for none).
    bounds: (i32, i32, i32, i32, u64, u64),
    /// The world y of the first solid pixel of each column, from `bounds.0`, or `OPEN`.
    heights: Vec<i16>,
    /// How many columns the last update scanned.
    scanned: usize,
    eaves: Vec<Eave>,
}

clone_in_place!(SkyLine { bounds, heights, scanned, eaves });

impl SkyLine {
    pub(crate) fn new() -> SkyLine {
        SkyLine { bounds: (0, 0, 0, 0, u64::MAX, 0), heights: Vec::with_capacity(MAX_SKY_COLUMNS), scanned: 0, eaves: Vec::with_capacity(MAX_EAVES) }
    }

    /// The world's box in whole pixels: left, top, right, bottom, which maps (by their
    /// serials, so a map unloaded or added in a free place counts), and which terrain.
    pub(crate) fn world_bounds(terrain: Option<&Terrain>, tilemaps: &[Tilemap]) -> (i32, i32, i32, i32, u64, u64) {
        let mut b: Option<(i32, i32, i32, i32)> = None;
        let mut grow = |min: Vec2, max: Vec2| {
            let (x0, y0, x1, y1) = (min.x.floor() as i32, min.y.floor() as i32, max.x.ceil() as i32, max.y.ceil() as i32);
            b = Some(b.map_or((x0, y0, x1, y1), |(a, c, d, e)| (a.min(x0), c.min(y0), d.max(x1), e.max(y1))));
        };
        if let Some(t) = terrain {
            let (w, h) = t.size();
            grow(t.origin, t.origin + Vec2::new(w as f32, h as f32));
        }
        for m in tilemaps.iter().filter(|m| m.is_loaded()) {
            grow(m.origin, m.origin + Vec2::new((m.size.0 * m.tile.0) as f32, (m.size.1 * m.tile.1) as f32));
        }
        let (x0, y0, x1, y1) = b.unwrap_or((0, 0, 0, 0));
        (
            x0,
            y0,
            x1.min(x0 + MAX_SKY_COLUMNS as i32),
            y1,
            tilemaps.iter().fold(0, |k: u64, m| k.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(m.serial)),
            terrain.map_or(0, |t| t.id()),
        )
    }

    /// Is the pixel at this world pixel solid terrain (not a liquid or a gas)?
    fn terrain_solid(terrain: Option<&Terrain>, x: i32, y: i32) -> bool {
        terrain.is_some_and(|t| {
            let (lx, ly) = (x - t.origin.x.floor() as i32, y - t.origin.y.floor() as i32);
            t.pixel(lx, ly).is_some_and(|p| p[3] > LIQUID)
        })
    }

    /// The world y of the first solid pixel of a column, scanning from `top` to `bottom`.
    /// The terrain first, then each map that can be solid in this column, over its own rows
    /// above what was found so far: a map that cannot collide, or lies elsewhere, costs
    /// nothing here (it once cost every pixel of every column scanned, SPEC 19.5).
    pub(crate) fn scan_column(terrain: Option<&Terrain>, tilemaps: &[Tilemap], x: i32, top: i32, bottom: i32) -> i16 {
        let mut first = (top..bottom).find(|&y| Self::terrain_solid(terrain, x, y)).unwrap_or(bottom);
        super::probed((first - top).max(0) as u32);
        let cx = x as f32 + 0.5;
        for m in tilemaps {
            let Some((min, max)) = m.solid_extent() else { continue };
            if cx < min.x || cx >= max.x {
                continue;
            }
            let rows = top.max(min.y.floor() as i32)..first.min(max.y.ceil() as i32);
            if let Some(y) = m.first_can_be_solid(cx, rows) {
                first = y;
            }
        }
        if first >= bottom { OPEN } else { first.clamp(i16::MIN as i32, i16::MAX as i32 - 1) as i16 }
    }

    pub(crate) fn update(&mut self, mut terrain: Option<&mut Terrain>, tilemaps: &mut [Tilemap]) {
        let bounds = Self::world_bounds(terrain.as_deref(), tilemaps);
        let (x0, top, x1, bottom, ..) = bounds;
        // Which columns changed, in world pixels, and the highest world row that did. Past the
        // eighth, a change joins the last, which then covers both.
        let mut changes: [(i32, i32, i32); 8] = [(0, 0, 0); 8];
        let mut n = 0;
        let mut note = |(x0, x1, y0): (i32, i32, i32)| {
            if n < changes.len() {
                changes[n] = (x0, x1, y0);
                n += 1;
            } else {
                let last = &mut changes[n - 1];
                *last = (last.0.min(x0), last.1.max(x1), last.2.min(y0));
            }
        };
        if let Some(t) = terrain.as_deref_mut()
            && let Some((cx0, cx1, cy0)) = t.take_sky_dirty()
        {
            let (ox, oy) = (t.origin.x.floor() as i32, t.origin.y.floor() as i32);
            note((ox + cx0 as i32, ox + cx1 as i32, oy + cy0 as i32));
        }
        for m in tilemaps.iter_mut() {
            if let Some((tx0, tx1, ty0)) = m.sky_dirty.take() {
                let (ox, oy, tw, th) = (m.origin.x.floor() as i32, m.origin.y.floor() as i32, m.tile.0 as i32, m.tile.1 as i32);
                note((ox + tx0 as i32 * tw, ox + tx1 as i32 * tw, oy + ty0 as i32 * th));
            }
        }
        let terrain_ref = terrain.as_deref();
        self.scanned = 0;
        if bounds != self.bounds {
            // A new world: scan every column.
            self.bounds = bounds;
            self.heights.clear();
            for x in x0..x1 {
                self.heights.push(Self::scan_column(terrain_ref, tilemaps, x, top, bottom));
            }
            self.scanned = (x1 - x0).max(0) as usize;
        } else {
            for &(cx0, cx1, cy0) in &changes[..n] {
                for x in cx0.max(x0)..cx1.min(x1) {
                    let i = (x - x0) as usize;
                    // A change wholly below the line cannot move it. Above the change
                    // nothing changed, and nothing there was solid: the scan starts at it.
                    if cy0 <= self.heights[i] as i32 {
                        self.heights[i] = Self::scan_column(terrain_ref, tilemaps, x, cy0.max(top), bottom);
                        self.scanned += 1;
                    }
                }
            }
        }
    }

    pub(crate) fn scanned(&self) -> usize {
        self.scanned
    }

    pub(crate) fn height_at(&self, x: i32) -> i16 {
        let (x0, _, x1, ..) = self.bounds;
        if x < x0 || x >= x1 { OPEN } else { self.heights[(x - x0) as usize] }
    }

    pub(crate) fn sky_y(sky: Option<&SkyLine>, terrain: Option<&Terrain>, tilemaps: &[Tilemap], x: f32) -> f32 {
        let x = super::floor(x);
        let height = match sky {
            Some(sky) => sky.height_at(x),
            None => {
                let (x0, top, x1, bottom, ..) = Self::world_bounds(terrain, tilemaps);
                if x < x0 || x >= x1 { OPEN } else { Self::scan_column(terrain, tilemaps, x, top, bottom) }
            }
        };
        if height == OPEN { f32::INFINITY } else { height as f32 }
    }

    pub(crate) fn min_between(&self, x0: i32, x1: i32) -> f32 {
        let (left, _, right, ..) = self.bounds;
        let (a, b) = (x0.max(left), x1.min(right));
        if a >= b {
            return f32::INFINITY;
        }
        let least = self.heights[(a - left) as usize..(b - left) as usize].iter().copied().min().unwrap_or(OPEN);
        if least == OPEN { f32::INFINITY } else { least as f32 }
    }

    pub(crate) fn eaves(&mut self, from: f32, to: f32) -> &[Eave] {
        self.eaves.clear();
        let (x0, _, x1, ..) = self.bounds;
        let height = |x: i32| if x < x0 || x >= x1 { i32::MAX } else { self.heights[(x - x0) as usize] as i32 };
        for x in (from.floor() as i32).max(x0)..(to.ceil() as i32).min(x1) {
            let h = height(x);
            if h == OPEN as i32 {
                continue;
            }
            for side in [-1i32, 1] {
                // A column at the edge of the world has no neighbour there, and no eave.
                let beside = height(x + side);
                if beside != i32::MAX && beside >= h + EAVE_DROP && self.eaves.len() < MAX_EAVES {
                    let edge = if side < 0 { x as f32 } else { x as f32 + 1.0 };
                    self.eaves.push(Eave { pos: Vec2::new(edge, h as f32), side: side as i8 });
                }
            }
        }
        &self.eaves
    }
}
