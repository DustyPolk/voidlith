use crate::sim::StateHash;
use bytemuck::{Pod, Zeroable};
use glam::{IVec2, UVec2};
use std::ops::Range;

/// The most tuft sprites one meadow can choose from.
pub const MAX_TUFT_VARIANTS: usize = 8;
/// The most rows a meadow may span, so the index is at most 256 KiB.
pub const MAX_MEADOW_ROWS: u32 = 1 << 16;
/// The widest cell and the widest footing a plan may ask for, in pixels.
pub const MAX_MEADOW_SPACING: u32 = 1024;
const MAX_REACH: i64 = 1 << 23;

/// How a meadow is grown: the second half of `Meadow::bake`'s input, next to the pixels.
/// Invalid values are refused by `bake`, once, with a message.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MeadowPlan {
    map: u32,
    origin: IVec2,
    size: UVec2,
    spacing: UVec2,
    density: f32,
    variants: u8,
    green_lead: u8,
    footing: u32,
}

impl MeadowPlan {
    /// The ground's pixel (0, 0) lies at `origin` in the layer's own pixels, and the ground is
    /// `size` pixels big. `map` seeds everything the bake chooses. Spacing 5 by 4, density 0.9,
    /// 1 variant, green lead 16, footing 2.
    pub fn new(map: u32, origin: IVec2, size: UVec2) -> MeadowPlan {
        MeadowPlan { map, origin, size, spacing: UVec2::new(5, 4), density: 0.9, variants: 1, green_lead: 16, footing: 2 }
    }

    /// The ground is cut into cells this big. Each grows at most one tuft, at a pixel of its
    /// own choosing, so tufts are scattered but never clump.
    pub fn spacing(mut self, spacing: UVec2) -> Self {
        self.spacing = spacing;
        self
    }

    /// The share of cells that try to grow a tuft, 0 to 1. Raising it only adds tufts: those
    /// already there keep their place and look.
    pub fn density(mut self, density: f32) -> Self {
        self.density = density.clamp(0.0, 1.0);
        self
    }

    /// How many tuft sprites to choose from, 1 to `MAX_TUFT_VARIANTS`.
    pub fn variants(mut self, n: u8) -> Self {
        self.variants = n;
        self
    }

    /// Grass grows on an opaque pixel whose green is at least this much above its red and its
    /// blue, as sRGB bytes.
    pub fn green_lead(mut self, lead: u8) -> Self {
        self.green_lead = lead;
        self
    }

    /// How many pixels to each side of a tuft's foot must be green too. It keeps tufts off
    /// the edges of paths.
    pub fn footing(mut self, px: u32) -> Self {
        self.footing = px;
        self
    }

    pub fn map(&self) -> u32 {
        self.map
    }
}

/// One tuft, 12 bytes, uploaded as it is. Bits of `look`: 0..=2 variant, 3 mirrored, 8..=15
/// how easily it gives.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Tuft {
    base: [i32; 2],
    look: u32,
}

impl Tuft {
    /// Its middle column and its base row: the exclusive bottom edge of its sprite, in the same
    /// terms as a sprite's base row. Its lowest pixels are one row above.
    pub fn base(&self) -> IVec2 {
        IVec2::new(self.base[0], self.base[1])
    }

    pub fn variant(&self) -> u8 {
        (self.look & 7) as u8
    }

    pub fn mirrored(&self) -> bool {
        self.look & 8 != 0
    }
}

/// The grass of one map. Only `bake` makes one, so its tufts are always sorted by base row and
/// then by column. No two share a pixel, so this is one fixed order. It holds no bands.
#[derive(Clone, Debug, PartialEq)]
pub struct Meadow {
    tufts: Vec<Tuft>,
    rows: RowIndex,
    variants: u8,
}

impl Meadow {
    /// Grows the grass of a map. `ground` gives the sRGB colour and alpha of the ground's
    /// pixel (x, y), counted from the ground's own top-left, and must always give the same
    /// answer. The result then depends on the pixels and the plan alone.
    ///
    /// Cells are counted from the layer's pixel (0, 0), not from `origin`, and each draws all
    /// its numbers from a hash of (map, cell x, cell y). It reads only its own pixels and their
    /// footing. Cells may therefore be visited in any order, changing the ground in one place
    /// changes only the grass there, and the same ground baked from a cropped or moved window
    /// grows the same tufts wherever both cover the footing.
    ///
    /// An error, with no partial meadow, for an empty ground, a spacing of 0, a spacing or
    /// footing above `MAX_MEADOW_SPACING`, a density that is not a number, a variant count outside 1 to `MAX_TUFT_VARIANTS`, more than
    /// `MAX_MEADOW_ROWS` rows, or a ground that reaches 2^23 pixels from the layer's origin.
    pub fn bake(plan: &MeadowPlan, ground: impl Fn(u32, u32) -> [u8; 4]) -> Result<Meadow, String> {
        if plan.size.x == 0 || plan.size.y == 0 {
            return Err("the meadow's ground is empty".into());
        }
        if plan.spacing.x == 0 || plan.spacing.y == 0 {
            return Err("the meadow's spacing must be at least 1 pixel each way".into());
        }
        if plan.spacing.max_element().max(plan.footing) > MAX_MEADOW_SPACING {
            return Err(format!("the meadow's spacing and footing may be at most {MAX_MEADOW_SPACING} pixels"));
        }
        if plan.density.is_nan() {
            return Err("the meadow's density is not a number".into());
        }
        if plan.variants == 0 || plan.variants as usize > MAX_TUFT_VARIANTS {
            return Err(format!("a meadow needs 1 to {MAX_TUFT_VARIANTS} tuft variants, not {}", plan.variants));
        }
        let reach = [plan.origin.x as i64, plan.origin.y as i64, plan.origin.x as i64 + plan.size.x as i64, plan.origin.y as i64 + plan.size.y as i64];
        if reach.iter().any(|v| v.abs() >= MAX_REACH) {
            return Err("the meadow's ground reaches past 2^23 pixels from the layer's origin".into());
        }

        let threshold = (plan.density * 65536.0) as u32;
        let (sx, sy) = (plan.spacing.x as i32, plan.spacing.y as i32);
        let (x0, y0) = (plan.origin.x, plan.origin.y);
        let (x1, y1) = (x0 + plan.size.x as i32 - 1, y0 + plan.size.y as i32 - 1);
        let green = |x: i32, y: i32| -> bool {
            let (gx, gy) = (x - x0, y - y0);
            if gx < 0 || gy < 0 || gx > x1 - x0 || gy > y1 - y0 {
                return false;
            }
            let [r, g, b, a] = ground(gx as u32, gy as u32);
            a >= 128 && g as u16 >= r as u16 + plan.green_lead as u16 && g as u16 >= b as u16 + plan.green_lead as u16
        };

        let mut tufts = Vec::new();
        for cy in y0.div_euclid(sy)..=y1.div_euclid(sy) {
            for cx in x0.div_euclid(sx)..=x1.div_euclid(sx) {
                let h = cell_hash(plan.map, cx, cy, 0);
                if (h & 0xffff) as u32 >= threshold {
                    continue;
                }
                let x = cx * sx + ((h >> 16) & 0xffff) as i32 % sx;
                let y = cy * sy + ((h >> 32) & 0xffff) as i32 % sy;
                let footing = plan.footing as i32;
                if (x - footing..=x + footing).any(|fx| !green(fx, y)) {
                    continue;
                }
                let h = cell_hash(plan.map, cx, cy, 1);
                let variant = (h & 0xffff) as u32 % plan.variants as u32;
                let mirrored = ((h >> 16) & 1) as u32;
                let give = ((h >> 24) & 0xff) as u32;
                tufts.push(Tuft { base: [x, y + 1], look: variant | mirrored << 3 | give << 8 });
            }
        }
        tufts.sort_unstable_by_key(|t| (t.base[1], t.base[0]));
        let rows = RowIndex::new(&tufts)?;
        Ok(Meadow { tufts, rows, variants: plan.variants })
    }

    pub fn tufts(&self) -> &[Tuft] {
        &self.tufts
    }

    /// A number for the whole layout, for checking that two bakes agree.
    pub fn fingerprint(&self) -> u64 {
        let mut h = StateHash::new();
        h.write_pod(&self.variants);
        h.write(bytemuck::cast_slice(&self.tufts));
        h.finish()
    }

    #[doc(hidden)]
    pub fn rows(&self) -> &RowIndex {
        &self.rows
    }

    #[doc(hidden)]
    pub fn variants(&self) -> u8 {
        self.variants
    }
}

fn cell_hash(map: u32, x: i32, y: i32, salt: u32) -> u64 {
    fn mix(mut z: u64) -> u64 {
        z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    mix(mix(mix(map as u64 | (salt as u64) << 32) ^ x as u32 as u64) ^ y as u32 as u64)
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct RowIndex {
    first: i32,
    starts: Vec<u32>,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BandView {
    pub bands: Range<u32>,
    pub tufts: Range<u32>,
}

impl RowIndex {
    fn new(sorted: &[Tuft]) -> Result<RowIndex, String> {
        let (Some(a), Some(b)) = (sorted.first(), sorted.last()) else {
            return Ok(RowIndex { first: 0, starts: Vec::new() });
        };
        let rows = (b.base[1] as i64 - a.base[1] as i64 + 1) as u64;
        if rows > MAX_MEADOW_ROWS as u64 {
            return Err(format!("the meadow spans {rows} rows; the most is {MAX_MEADOW_ROWS}"));
        }
        let mut starts = vec![0u32; rows as usize + 1];
        for t in sorted {
            starts[(t.base[1] - a.base[1]) as usize + 1] += 1;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        Ok(RowIndex { first: a.base[1], starts })
    }

    pub fn rows(&self) -> u32 {
        self.starts.len().saturating_sub(1) as u32
    }

    pub fn first(&self) -> i32 {
        self.first
    }

    pub fn band_count(&self, bands: u32) -> u32 {
        match self.rows() {
            0 => 0,
            rows => bands.clamp(1, rows),
        }
    }

    fn band_start(&self, bands: u32, band: u32) -> u32 {
        (band as u64 * self.rows() as u64 / bands as u64) as u32
    }

    pub fn band_rows(&self, bands: u32, band: u32) -> Range<i32> {
        self.first + self.band_start(bands, band) as i32..self.first + self.band_start(bands, band + 1) as i32
    }

    fn band_of(&self, bands: u32, offset: u32) -> u32 {
        (((offset as u64 + 1) * bands as u64).div_ceil(self.rows() as u64) - 1) as u32
    }

    pub fn view(&self, bands: u32, bases: Range<i32>) -> BandView {
        let none = BandView { bands: 0..0, tufts: 0..0 };
        let bands = self.band_count(bands);
        if bands == 0 {
            return none;
        }
        let lo = (bases.start as i64 - self.first as i64).max(0);
        let hi = (bases.end as i64 - self.first as i64).min(self.rows() as i64);
        if lo >= hi {
            return none;
        }
        let first = self.band_of(bands, lo as u32);
        let end = self.band_of(bands, hi as u32 - 1) + 1;
        let tufts = self.starts[self.band_start(bands, first) as usize]..self.starts[self.band_start(bands, end) as usize];
        BandView { bands: first..end, tufts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAWN: [u8; 4] = [40, 150, 50, 255];
    const DIRT: [u8; 4] = [140, 100, 60, 255];

    fn lawn(size: u32) -> impl Fn(u32, u32) -> [u8; 4] {
        move |x, y| if x < size && y < size { LAWN } else { DIRT }
    }

    fn plan(map: u32) -> MeadowPlan {
        MeadowPlan::new(map, IVec2::ZERO, UVec2::new(120, 80)).variants(4)
    }

    #[test]
    fn the_same_input_grows_the_same_meadow_and_another_map_another() {
        let a = Meadow::bake(&plan(7), lawn(1000)).unwrap();
        let b = Meadow::bake(&plan(7), lawn(1000)).unwrap();
        let c = Meadow::bake(&plan(8), lawn(1000)).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_ne!(a.fingerprint(), c.fingerprint());
        assert!(a.tufts().len() > 300, "a lawn of 9,600 px at 90% of 20 px cells: {}", a.tufts().len());
    }

    #[test]
    fn tufts_are_sorted_distinct_and_stand_on_green_with_footing() {
        let ground = |x: u32, y: u32| if (30..90).contains(&x) && y < 70 { LAWN } else { DIRT };
        let m = Meadow::bake(&plan(3).footing(3), ground).unwrap();
        assert!(!m.tufts().is_empty());
        for pair in m.tufts().windows(2) {
            assert!((pair[0].base().y, pair[0].base().x) < (pair[1].base().y, pair[1].base().x));
        }
        for t in m.tufts() {
            let (x, y) = (t.base().x, t.base().y - 1);
            assert!((33..87).contains(&x) && (0..70).contains(&y), "{x},{y} stands too near the dirt");
            assert!(t.variant() < 4);
        }
    }

    #[test]
    fn a_cells_tuft_is_the_same_when_the_ground_elsewhere_changes() {
        let a = Meadow::bake(&plan(5), lawn(1000)).unwrap();
        let patched = |x: u32, _y: u32| if x < 60 { DIRT } else { LAWN };
        let b = Meadow::bake(&plan(5), patched).unwrap();
        assert!(b.tufts().len() < a.tufts().len());
        for t in b.tufts() {
            assert!(a.tufts().contains(t), "{t:?} moved when the ground at the left changed");
        }
        let right: Vec<_> = a.tufts().iter().filter(|t| t.base().x >= 66).collect();
        let right_b: Vec<_> = b.tufts().iter().filter(|t| t.base().x >= 66).collect();
        assert_eq!(right, right_b);
    }

    #[test]
    fn a_moved_or_cropped_window_over_the_same_ground_grows_the_same_tufts() {
        let world = |x: i32, y: i32| if (x + y).rem_euclid(97) < 3 { DIRT } else { LAWN };
        let big = MeadowPlan::new(11, IVec2::new(-40, -30), UVec2::new(100, 80)).variants(3);
        let small = MeadowPlan::new(11, IVec2::new(-20, -10), UVec2::new(40, 40)).variants(3);
        let a = Meadow::bake(&big, |x, y| world(x as i32 - 40, y as i32 - 30)).unwrap();
        let b = Meadow::bake(&small, |x, y| world(x as i32 - 20, y as i32 - 10)).unwrap();
        assert!(!b.tufts().is_empty());
        let inside = |t: &&Tuft| (-18..=-2).contains(&t.base().x) && (-10..30).contains(&(t.base().y - 1));
        let want: Vec<_> = a.tufts().iter().filter(inside).collect();
        let got: Vec<_> = b.tufts().iter().filter(inside).collect();
        assert_eq!(want, got);
    }

    #[test]
    fn a_higher_density_keeps_every_earlier_tuft() {
        let few = Meadow::bake(&plan(9).density(0.3), lawn(1000)).unwrap();
        let more = Meadow::bake(&plan(9).density(0.8), lawn(1000)).unwrap();
        assert!(more.tufts().len() > few.tufts().len());
        assert!(few.tufts().iter().all(|t| more.tufts().contains(t)));
        assert!(Meadow::bake(&plan(9).density(0.0), lawn(1000)).unwrap().tufts().is_empty());
    }

    #[test]
    fn a_small_meadow_is_pinned_tuft_by_tuft() {
        let m = Meadow::bake(&MeadowPlan::new(1, IVec2::ZERO, UVec2::new(24, 12)).variants(2).footing(1), lawn(1000)).unwrap();
        let got: Vec<_> = m.tufts().iter().map(|t| (t.base().x, t.base().y, t.variant(), t.mirrored())).collect();
        assert_eq!(got, PINNED, "the layouts are a promise to games; {} fingerprint {:#x}", got.len(), m.fingerprint());
    }

    const PINNED: [(i32, i32, u8, bool); 11] = [(14, 1, 1, false), (5, 3, 0, false), (19, 4, 1, true), (4, 6, 1, false), (18, 7, 0, false), (6, 8, 1, true), (14, 8, 1, true), (2, 10, 1, true), (17, 11, 1, false), (7, 12, 1, false), (13, 12, 1, false)];

    #[test]
    fn each_plan_error_is_refused_with_no_partial_meadow() {
        let ok = plan(1);
        assert!(Meadow::bake(&MeadowPlan::new(1, IVec2::ZERO, UVec2::new(0, 5)), lawn(9)).is_err());
        assert!(Meadow::bake(&ok.spacing(UVec2::new(0, 4)), lawn(9)).is_err());
        assert!(Meadow::bake(&ok.spacing(UVec2::new(4, 0)), lawn(9)).is_err());
        assert!(Meadow::bake(&ok.spacing(UVec2::new(u32::MAX, 4)), lawn(9)).is_err());
        assert!(Meadow::bake(&ok.footing(u32::MAX), lawn(9)).is_err());
        let mut nan = ok;
        nan.density = f32::NAN;
        assert!(Meadow::bake(&nan, lawn(9)).is_err());
        assert!(Meadow::bake(&ok.variants(0), lawn(9)).is_err());
        assert!(Meadow::bake(&ok.variants(MAX_TUFT_VARIANTS as u8 + 1), lawn(9)).is_err());
        let tall = MeadowPlan::new(1, IVec2::ZERO, UVec2::new(8, MAX_MEADOW_ROWS + 100)).spacing(UVec2::new(1, 1)).density(1.0);
        assert!(Meadow::bake(&tall, |_, _| LAWN).unwrap_err().contains("rows"));
        let far = MeadowPlan::new(1, IVec2::new(1 << 23, 0), UVec2::new(8, 8));
        assert!(Meadow::bake(&far, |_, _| LAWN).is_err());
    }

    #[test]
    fn the_view_equals_a_filter_over_every_tuft() {
        let m = Meadow::bake(&MeadowPlan::new(2, IVec2::new(3, -50), UVec2::new(200, 150)).variants(4), lawn(1000)).unwrap();
        let rows = m.rows();
        assert!(rows.rows() > 100);
        let mut seed = 12345u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..400 {
            let bands = [1, 2, 7, 200, 100_000][next(5) as usize];
            let lo = next(260) as i32 - 80;
            let hi = lo + next(120) as i32;
            let n = rows.band_count(bands);
            let view = rows.view(bands, lo..hi);
            let band_of_row = |row: i32| (0..n).find(|&b| rows.band_rows(n, b).contains(&row));
            let wanted: Vec<u32> = (0..n).filter(|&b| rows.band_rows(n, b).any(|r| (lo..hi).contains(&r))).collect();
            if wanted.is_empty() {
                assert_eq!(view, BandView { bands: 0..0, tufts: 0..0 });
            } else {
                assert_eq!(view.bands, wanted[0]..wanted[wanted.len() - 1] + 1, "bands {bands} rows {lo}..{hi}");
            }
            let in_view: Vec<usize> = (0..m.tufts().len()).filter(|&i| band_of_row(m.tufts()[i].base().y).is_some_and(|b| view.bands.contains(&b))).collect();
            let got: Vec<usize> = (view.tufts.start as usize..view.tufts.end as usize).collect();
            assert_eq!(in_view, got, "bands {bands} rows {lo}..{hi}");
        }
        let empty = Meadow::bake(&plan(1).density(0.0), lawn(1000)).unwrap();
        assert_eq!(empty.rows().band_count(200), 0);
        assert_eq!(empty.rows().view(200, -10..10), BandView { bands: 0..0, tufts: 0..0 });
    }
}
