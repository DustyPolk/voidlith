//! The glow of terrain and tiles in the light the game reads (SPEC 9.4).
//!
//! On the graphics card a glowing pixel lights the scene through global illumination
//! (SPEC 9.5): every pixel takes the light arriving from all directions, averaged, and a
//! ray stops at the first glowing pixel it meets. Seen from a point at distance `d`, a
//! patch that glows with radiance `L` and is `w` pixels across, as seen from there, fills
//! `w / d` radians of the circle, so it gives about `L × w / (2π d)`, and at most half of
//! `L`: a surface fills half the circle of a point that touches it.
//!
//! `light_at` reads that from a coarse summary of what glows, never from the pixels: cells
//! of 8 by 8 pixels, summed again into blocks of 32. A terrain keeps a dense grid of them,
//! made on the first reading and refreshed, on a reading, only where pixels changed since
//! the last (`PixelGrid::mark`). A tile map keeps the glowing tiles of its layers by block,
//! made again on a reading after its cells, layers or tile pictures changed. A glowing
//! pixel sends `linear colour × glow`, as the graphics card's pass for global illumination
//! does; the reading multiplies by `emissive_scale` and the strength of global
//! illumination.

use super::materials::{MaterialTable, Phase};
use glam::{Vec2, Vec2Swizzles};
use std::f32::consts::TAU;

/// The side of a cell, in pixels.
pub const GLOW_CELL: u32 = 8;
/// The side of a block of 4 by 4 cells, in pixels.
pub const GLOW_BLOCK: u32 = 32;
/// How far from a point `light_at` looks for glow, in pixels. Over the last quarter of it
/// what a glow gives fades to nothing, so that a glow coming into reach does not jump in.
pub const GLOW_REACH: f32 = 256.0;
/// A block at least this far from a point, from the edge of its box, is read as one glow;
/// a nearer one cell by cell.
const FAR: f32 = 48.0;

/// What glows in a cell, a block or a tile: what its glowing pixels send out, summed, how
/// many there are, their box and their middle. In world pixels once placed.
#[derive(Copy, Clone, Debug, Default)]
#[doc(hidden)]
pub struct Glow {
    /// The sum over the glowing pixels of linear colour times glow.
    sum: [f32; 3],
    n: u32,
    /// The box round the glowing pixels: its least corner and its greatest, the far edges
    /// of the pixels.
    lo: Vec2,
    hi: Vec2,
    /// The sum of the pixels' centres.
    centres: Vec2,
    /// How many of the pixels' sides face open space, by the way they face: up, down,
    /// left, right. Seen from a direction, the sides turned toward it are how wide it looks.
    faces: [f32; 4],
}

impl Glow {
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Adds the pixel whose top-left corner is (x, y), sending `rgb`, with the sides that
    /// face open space: up, down, left, right.
    pub fn pixel(&mut self, x: f32, y: f32, rgb: [f32; 3], open: [bool; 4]) {
        for (f, o) in self.faces.iter_mut().zip(open) {
            *f += o as u8 as f32;
        }
        let (lo, hi) = (Vec2::new(x, y), Vec2::new(x + 1.0, y + 1.0));
        (self.lo, self.hi) = if self.n == 0 { (lo, hi) } else { (self.lo.min(lo), self.hi.max(hi)) };
        self.sum = [self.sum[0] + rgb[0], self.sum[1] + rgb[1], self.sum[2] + rgb[2]];
        self.centres += lo + 0.5;
        self.n += 1;
    }

    pub fn merge(&mut self, o: &Glow) {
        if o.n == 0 {
            return;
        }
        (self.lo, self.hi) = if self.n == 0 { (o.lo, o.hi) } else { (self.lo.min(o.lo), self.hi.max(o.hi)) };
        self.sum = [self.sum[0] + o.sum[0], self.sum[1] + o.sum[1], self.sum[2] + o.sum[2]];
        self.centres += o.centres;
        self.n += o.n;
        for (f, o) in self.faces.iter_mut().zip(o.faces) {
            *f += o;
        }
    }

    /// The same glow moved by `by`.
    pub fn moved(self, by: Vec2) -> Glow {
        Glow { lo: self.lo + by, hi: self.hi + by, centres: self.centres + by * self.n as f32, ..self }
    }

    /// The same glow in a picture `size` pixels across turned as a tile is turned: first
    /// across its diagonal, then mirrored left to right, then top to bottom (Tiled's
    /// order). `size` is the picture's before it is turned.
    pub fn turned(self, size: Vec2, diagonal: bool, h: bool, v: bool) -> Glow {
        let mut g = self;
        let mut size = size;
        let [up, down, left, right] = g.faces;
        if diagonal {
            (g.lo, g.hi, g.centres, size) = (g.lo.yx(), g.hi.yx(), g.centres.yx(), size.yx());
            g.faces = [left, right, up, down];
        }
        let n = g.n as f32;
        if h {
            (g.lo.x, g.hi.x, g.centres.x) = (size.x - g.hi.x, size.x - g.lo.x, size.x * n - g.centres.x);
            g.faces.swap(2, 3);
        }
        if v {
            (g.lo.y, g.hi.y, g.centres.y) = (size.y - g.hi.y, size.y - g.lo.y, size.y * n - g.centres.y);
            g.faces.swap(0, 1);
        }
        g
    }

    /// Hides the sides marked: up, down, left, right.
    pub fn hide(&mut self, sides: [bool; 4]) {
        for (f, hidden) in self.faces.iter_mut().zip(sides) {
            if hidden {
                *f = 0.0;
            }
        }
    }

    fn middle(&self) -> Vec2 {
        self.centres / self.n as f32
    }

    /// The distance from `at` to the box, 0 inside it.
    fn distance_to_box(&self, at: Vec2) -> f32 {
        (self.lo - at).max(at - self.hi).max(Vec2::ZERO).length()
    }

    fn seen(&self, at: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3]) -> [f32; 3] {
        let to = self.middle() - at;
        let (d, short) = (to.length(), (self.hi - self.lo).length() * 0.5 + 1.0);
        if d <= short { [1.0; 3] } else { transmittance(at, at + to * ((d - short) / d)) }
    }

    /// What it gives the point `at` with nothing in the way, before `emissive_scale` and
    /// the strength: its pixels' mean times the share of the circle round the point that
    /// its box fills, times how much of the box's width across the line of sight glows,
    /// which is the width of the sides turned toward the point.
    /// At most half its mean: a surface fills half the circle of a point that touches it.
    fn unshaded(&self, at: Vec2) -> [f32; 3] {
        let to = self.middle() - at;
        let d = to.length();
        if d >= GLOW_REACH || d == 0.0 {
            return [0.0; 3];
        }
        let size = self.hi - self.lo;
        let share = if self.distance_to_box(at) == 0.0 {
            0.5
        } else {
            // The angle between the box's outermost corners, measured from the middle.
            let m = to / d;
            let (mut least, mut most) = (f32::MAX, f32::MIN);
            for c in [self.lo, Vec2::new(self.hi.x, self.lo.y), Vec2::new(self.lo.x, self.hi.y), self.hi] {
                let v = c - at;
                let a = m.perp_dot(v).atan2(m.dot(v));
                (least, most) = (least.min(a), most.max(a));
            }
            // Seen from the point, the sides turned toward it glow: the top of what lies
            // below it, the left of what lies to its right.
            let [up, down, left, right] = self.faces;
            let seen = if m.y > 0.0 { up } else { down } * m.y.abs() + if m.x > 0.0 { left } else { right } * m.x.abs();
            let across = size.x * m.y.abs() + size.y * m.x.abs();
            let filled = (seen / across.max(1.0)).min(1.0);
            ((most - least) / TAU * filled).min(0.5)
        };
        let fade = ((GLOW_REACH - d) / (GLOW_REACH * 0.25)).min(1.0);
        let k = share * fade / self.n as f32;
        self.sum.map(|c| c * k)
    }
}

/// A block of 4 by 4 cells: what glows in it, summed, and in each cell.
#[derive(Copy, Clone, Debug, Default)]
#[doc(hidden)]
pub struct GlowBlock {
    total: Glow,
    cells: [Glow; 16],
}

/// Adds what a block gives the point `at`, cell by cell: with one line looked along to
/// the whole block when it is far, and one to each cell when it is near.
fn read_block(total: &Glow, cells: &[Glow], at: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3], sum: &mut [f32; 3]) {
    if total.is_empty() {
        return;
    }
    let far = total.distance_to_box(at) >= FAR;
    let whole = if far {
        if total.distance_to_box(at) >= GLOW_REACH {
            return;
        }
        let t = total.seen(at, transmittance);
        if t == [0.0; 3] {
            return;
        }
        Some(t)
    } else {
        None
    };
    for c in cells.iter().filter(|c| !c.is_empty()) {
        let t = whole.unwrap_or_else(|| c.seen(at, transmittance));
        if t == [0.0; 3] {
            continue;
        }
        let [r, g, b] = c.unshaded(at);
        *sum = [sum[0] + r * t[0], sum[1] + g * t[1], sum[2] + b * t[2]];
    }
}

/// sRGB bytes to linear, as the scene buffers' sRGB textures read them.
fn linear_table() -> &'static [f32; 256] {
    static TABLE: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| crate::color::Color::rgb8(i as u8, 0, 0).r))
}

/// What a sprite's pixels send out, from its colour and its lighting data (`b` = glow), in
/// the sprite's own pixels; `None` if nothing of it glows. A pixel counts where the sprite
/// is drawn, at an alpha of at least a half.
#[doc(hidden)]
pub fn sprite_glow(w: u32, rgba: &[u8], aux: &[u8]) -> Option<Glow> {
    let lin = linear_table();
    let mut g = Glow::default();
    let h = (rgba.len() / 4) as u32 / w.max(1);
    // A side faces open space where the picture ends or is not drawn.
    let open = |x: i64, y: i64| x < 0 || y < 0 || x >= w as i64 || y >= h as i64 || rgba[((y as u32 * w + x as u32) * 4 + 3) as usize] < 128;
    for (i, (px, a)) in rgba.as_chunks::<4>().0.iter().zip(aux.as_chunks::<4>().0).enumerate() {
        let (x, y) = ((i as u32 % w) as i64, (i as u32 / w) as i64);
        let sides = [open(x, y - 1), open(x, y + 1), open(x - 1, y), open(x + 1, y)];
        if px[3] >= 128 && a[2] > 0 && sides.contains(&true) {
            let k = a[2] as f32 / 255.0;
            g.pixel(x as f32, y as f32, [lin[px[0] as usize] * k, lin[px[1] as usize] * k, lin[px[2] as usize] * k], sides);
        }
    }
    (!g.is_empty()).then_some(g)
}

/// A terrain's glow, by block, in the terrain's own pixels. Made on the first reading.
#[derive(Debug, Default)]
#[doc(hidden)]
pub struct TerrainGlow {
    /// Blocks across and down; none until the first reading.
    cols: u32,
    rows: u32,
    blocks: Vec<GlowBlock>,
    /// The pixels changed since the last refresh: x0, y0, x1, y1 (exclusive).
    stale: Option<(u32, u32, u32, u32)>,
    /// How many cells the refreshes have worked out, for tests and the cost.
    pub cells_refreshed: u64,
    /// How many blocks have something that glows: a reading with none looks at none.
    glowing_blocks: u32,
}

clone_in_place!(TerrainGlow { cols, rows, blocks, stale, cells_refreshed, glowing_blocks });

impl TerrainGlow {
    /// Notes pixels that changed. Free until the first reading.
    pub fn stale(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        if self.blocks.is_empty() {
            return;
        }
        self.stale = Some(self.stale.map_or((x0, y0, x1, y1), |(a, b, c, d)| (a.min(x0), b.min(y0), c.max(x1), d.max(y1))));
    }

    /// Works out again the cells the changed pixels are in, or every cell on the first
    /// call. `px` holds four bytes a pixel and `mat` one, `w` by `h`.
    pub(super) fn refresh(&mut self, w: u32, h: u32, px: &[u8], mat: &[u8], table: &MaterialTable) {
        if self.blocks.is_empty() {
            (self.cols, self.rows) = (w.div_ceil(GLOW_BLOCK), h.div_ceil(GLOW_BLOCK));
            self.blocks = vec![GlowBlock::default(); (self.cols * self.rows) as usize];
            self.stale = Some((0, 0, w, h));
        }
        let Some((x0, y0, x1, y1)) = self.stale.take() else { return };
        if x0 >= x1.min(w) || y0 >= y1.min(h) {
            return;
        }
        let lin = linear_table();
        // A liquid glows by its material's glow wherever it is; a gas never does.
        let liquid_glow: [f32; 256] = std::array::from_fn(|m| {
            let def = table.get(super::materials::Material::from_number(m as u8));
            if def.phase == Phase::Liquid { def.glow.clamp(0.0, 1.0) } else { 0.0 }
        });
        // As the terrain shader reads a pixel: 0 is empty, 1 a liquid or a gas, above that
        // solid, glowing by 1 - alpha. Outside the terrain is open.
        let glow_of = |i: usize| match px[i * 4 + 3] {
            0 => 0.0,
            1 => liquid_glow[mat[i] as usize],
            a => 1.0 - a as f32 / 255.0,
        };
        let open = |x: i64, y: i64| {
            if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
                return true;
            }
            let i = (y as u32 * w + x as u32) as usize;
            px[i * 4 + 3] == 0 || (px[i * 4 + 3] == 1 && glow_of(i) == 0.0)
        };
        // Whether a pixel glows depends on its neighbours too, so the cells next to a change
        // are worked out again.
        let (x0, y0, x1, y1) = (x0.saturating_sub(1), y0.saturating_sub(1), (x1 + 1).min(w), (y1 + 1).min(h));
        let (cx0, cy0, cx1, cy1) = (x0 / GLOW_CELL, y0 / GLOW_CELL, x1.div_ceil(GLOW_CELL), y1.div_ceil(GLOW_CELL));
        for cy in cy0..cy1 {
            for cx in cx0..cx1 {
                let mut g = Glow::default();
                for y in cy * GLOW_CELL..((cy + 1) * GLOW_CELL).min(h) {
                    for x in cx * GLOW_CELL..((cx + 1) * GLOW_CELL).min(w) {
                        let i = (y * w + x) as usize;
                        let glow = glow_of(i);
                        // On the graphics card a ray stops at the first glowing pixel or solid
                        // one it meets, so only a glowing pixel beside open space is seen.
                        let (x, y) = (x as i64, y as i64);
                        if glow <= 0.0 {
                            continue;
                        }
                        let sides = [open(x, y - 1), open(x, y + 1), open(x - 1, y), open(x + 1, y)];
                        if sides.contains(&true) {
                            let p = &px[i * 4..i * 4 + 3];
                            g.pixel(x as f32, y as f32, [lin[p[0] as usize] * glow, lin[p[1] as usize] * glow, lin[p[2] as usize] * glow], sides);
                        }
                    }
                }
                let block = &mut self.blocks[((cy / 4) * self.cols + cx / 4) as usize];
                block.cells[((cy % 4) * 4 + cx % 4) as usize] = g;
                self.cells_refreshed += 1;
            }
        }
        for by in cy0 / 4..cy1.div_ceil(4) {
            for bx in cx0 / 4..cx1.div_ceil(4) {
                let block = &mut self.blocks[(by * self.cols + bx) as usize];
                self.glowing_blocks -= !block.total.is_empty() as u32;
                block.total = Glow::default();
                for c in block.cells {
                    block.total.merge(&c);
                }
                self.glowing_blocks += !block.total.is_empty() as u32;
            }
        }
    }

    /// Adds what glows within `GLOW_REACH` of `at` (in the terrain's own pixels) to `sum`.
    pub fn read(&self, at: Vec2, origin: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3], sum: &mut [f32; 3]) {
        if self.glowing_blocks == 0 {
            return;
        }
        let local = at - origin;
        let b = GLOW_BLOCK as f32;
        let lo = ((local - GLOW_REACH) / b).floor().max(Vec2::ZERO);
        let hi = ((local + GLOW_REACH) / b).floor().min(Vec2::new(self.cols as f32 - 1.0, self.rows as f32 - 1.0));
        if hi.x < lo.x || hi.y < lo.y {
            return;
        }
        // In the terrain's own pixels: the line looked along is put back in the world's.
        let transmittance = |a: Vec2, z: Vec2| transmittance(a + origin, z + origin);
        for by in lo.y as u32..=hi.y as u32 {
            for bx in lo.x as u32..=hi.x as u32 {
                let block = &self.blocks[(by * self.cols + bx) as usize];
                read_block(&block.total, &block.cells, local, &transmittance, sum);
            }
        }
    }
}

/// A tile map's glowing tiles, by the block of the world their middle is in, with the
/// total of each block.
#[derive(Clone, Debug, Default)]
#[doc(hidden)]
pub struct TileGlow {
    /// What the tiles were placed from: the map's place, its layers' places and whether
    /// each shows, and the atlas's glow; made again when it differs.
    pub key: u64,
    blocks: std::collections::BTreeMap<(i32, i32), (Glow, Vec<Glow>)>,
}

impl TileGlow {
    pub fn new(key: u64, tiles: impl IntoIterator<Item = Glow>) -> TileGlow {
        let mut blocks: std::collections::BTreeMap<(i32, i32), (Glow, Vec<Glow>)> = Default::default();
        for g in tiles {
            let m = (g.middle() / GLOW_BLOCK as f32).floor();
            let b = blocks.entry((m.x as i32, m.y as i32)).or_default();
            b.0.merge(&g);
            b.1.push(g);
        }
        TileGlow { key, blocks }
    }

    /// Adds what glows within `GLOW_REACH` of `at` to `sum`.
    pub fn read(&self, at: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3], sum: &mut [f32; 3]) {
        if self.blocks.is_empty() {
            return;
        }
        let b = GLOW_BLOCK as f32;
        // A tile's box can reach a block past the one its middle is in.
        let (lo, hi) = (((at - GLOW_REACH) / b).floor() - 1.0, ((at + GLOW_REACH) / b).floor() + 1.0);
        if ((hi.x - lo.x + 1.0) * (hi.y - lo.y + 1.0)) as usize > self.blocks.len() {
            for (total, tiles) in self.blocks.values() {
                read_block(total, tiles, at, transmittance, sum);
            }
            return;
        }
        for by in lo.y as i32..=hi.y as i32 {
            for bx in lo.x as i32..=hi.x as i32 {
                if let Some((total, tiles)) = self.blocks.get(&(bx, by)) {
                    read_block(total, tiles, at, transmittance, sum);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture 3 wide and 5 high with an uneven shape, every drawn pixel glowing.
    fn picture() -> (u32, u32, Vec<u8>) {
        let rows = ["##.", "#..", "###", ".#.", ".##"];
        let rgba = rows.iter().flat_map(|r| r.chars()).flat_map(|c| if c == '#' { [200, 120, 40, 255] } else { [0; 4] }).collect();
        (3, 5, rgba)
    }

    #[test]
    fn a_turned_tile_glows_where_the_shader_shows_its_pixels() {
        let (w, h, rgba) = picture();
        let aux = [128u8, 128, 255, 0].repeat((w * h) as usize);
        let glow = sprite_glow(w, &rgba, &aux).unwrap();
        for bits in 0..8 {
            let (d, fh, fv) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
            // The picture as `tilemap.wgsl` shows it: a shown pixel mirrors, then swaps.
            let (sw, sh) = if d { (h, w) } else { (w, h) };
            let mut shown = vec![0u8; rgba.len()];
            for y in 0..sh {
                for x in 0..sw {
                    let (mut lx, mut ly) = (x, y);
                    if fh {
                        lx = sw - 1 - lx;
                    }
                    if fv {
                        ly = sh - 1 - ly;
                    }
                    if d {
                        (lx, ly) = (ly, lx);
                    }
                    let (from, to) = (((ly * w + lx) * 4) as usize, ((y * sw + x) * 4) as usize);
                    shown[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
                }
            }
            let want = sprite_glow(sw, &shown, &aux).unwrap();
            let got = glow.turned(Vec2::new(w as f32, h as f32), d, fh, fv);
            assert_eq!((got.lo, got.hi, got.centres, got.faces), (want.lo, want.hi, want.centres, want.faces), "diagonal {d}, h {fh}, v {fv}");
        }
    }

    #[test]
    fn a_wide_strip_seen_from_above_fills_more_than_seen_from_the_side() {
        let mut g = Glow::default();
        for x in 0..8 {
            g.pixel(x as f32, 0.0, [1.0; 3], [true, false, x == 0, x == 7]);
        }
        let above = g.unshaded(Vec2::new(4.0, -20.0))[0];
        let side = g.unshaded(Vec2::new(-20.0, 0.5))[0];
        assert!(above > 3.0 * side, "{above} against {side}");
        // Touching it, at most half its light.
        assert!(g.unshaded(Vec2::new(4.0, 0.5))[0] <= 0.5 + 1e-6);
    }
}
