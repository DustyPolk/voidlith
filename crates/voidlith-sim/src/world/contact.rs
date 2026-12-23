//! What a box of the world touches in the terrain (SPEC.md section 13.3):
//! the share of it in a liquid and which liquid, whether anything in it burns, the highest
//! heat and charge in it, whether a discharge reached it since the terrain last moved on,
//! and the gas it is in. Actors that sense the elements take one each tick; a game can ask
//! for any box.

use glam::Vec2;

use super::fields::{CELLS, Fields, SIDE};
use super::materials::{LIQUID, Material, MaterialTable};
use super::pixel_grid::PixelGrid;

/// What a box touches in the terrain. All zero, or none, outside it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Contact {
    /// The share of the box's pixels that are a liquid, 0 to 1.
    pub liquid: f32,
    /// The liquid most of those pixels are, if any.
    pub liquid_material: Option<Material>,
    /// That liquid's density, from the material table: water 100, oil 80. 0 for none.
    pub liquid_density: u8,
    /// The density of every liquid pixel in the box added up, over all the box's pixels: what
    /// the box displaces, and what pushes an actor up. For a box in one liquid it is `liquid`
    /// times `liquid_density`; across two liquids it counts both, where `liquid_material`
    /// names only the majority one.
    pub displaced_density: f32,
    /// The drag (`MaterialDef::drag`) of every liquid pixel in the box added up, over all the
    /// box's pixels: the share of its speed an actor in the box loses each tick. For a box
    /// wholly in water it is 0.12.
    pub liquid_drag: f32,
    /// How far the liquid reaches above the actor's feet: the liquid pixels counted upward
    /// along the box's centre column from its bottom row to the first pixel that is not a
    /// liquid. It goes on above the top of the box, so a head under water reads more than
    /// the box's height, and stops at `Contact::MAX_DEPTH`. Any liquid counts and a change
    /// from one liquid to another does not end it. 0 when the bottom-centre pixel is not a
    /// liquid.
    pub depth: u8,
    /// Whether any pixel in the box, or touching it (one pixel round it), is a flame: an
    /// actor stands on burning ground and against a burning wall without being in them.
    pub burning: bool,
    /// The highest heat of any pixel in the box (`Field::Heat`), or the ambient heat.
    pub heat: u8,
    /// The highest charge of any pixel in the box (`Field::Charge`).
    pub charge: u8,
    /// The highest charge a discharge gave a pixel in the box since the terrain last
    /// moved on (`Terrain::simulate`); 0 if none reached it.
    pub struck: u8,
    /// The gas most of the box's gas pixels are, if any.
    pub gas: Option<Material>,
}

impl Contact {
    /// The most `depth` reports, so a deep sea costs no more to look at than a pool. Well
    /// above the height of any actor a game is likely to float.
    pub const MAX_DEPTH: u8 = 64;
}

/// Per-tick strike tracking and box-contact queries owned by `Terrain`.
pub(super) struct ContactSim {
    /// One bit a pixel: which a discharge reached since the last `simulate`, for
    /// `Contact::struck`.
    struck: Vec<u64>,
    /// Bounding box around marked pixels in `struck`, for fast clearing.
    struck_box: Option<(u32, u32, u32, u32)>,
}

clone_in_place!(ContactSim { struck, struck_box });

impl ContactSim {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self {
            struck: vec![0; ((w * h) as usize).div_ceil(64)],
            struck_box: None,
        }
    }

    /// Marks a pixel as reached by a discharge, for `Contact::struck`.
    #[inline]
    pub(super) fn strike(&mut self, w: u32, x: u32, y: u32) {
        let at = (y * w + x) as usize;
        self.struck[at / 64] |= 1 << (at % 64);
        self.struck_box = Some(self.struck_box.map_or((x, y, x + 1, y + 1), |(a, b, c, d)| (a.min(x), b.min(y), c.max(x + 1), d.max(y + 1))));
    }

    /// Forgets which pixels discharges reached: the terrain moves on.
    pub(super) fn clear(&mut self, w: u32) {
        let Some((x0, y0, x1, y1)) = self.struck_box.take() else { return };
        let w = w as usize;
        for y in y0 as usize..y1 as usize {
            let (from, to) = ((y * w + x0 as usize) / 64, (y * w + x1 as usize - 1) / 64);
            self.struck[from..=to].fill(0);
        }
    }

    /// What the box from `min` to `max` (world coordinates) touches: every pixel whose
    /// centre is inside it is looked at, so a box of 16 by 24 pixels looks at 384.
    pub(super) fn contact(&self, origin: Vec2, grid: &PixelGrid, materials: &MaterialTable, fields: &Fields, min: Vec2, max: Vec2) -> Contact {
        let (w, h) = (grid.width() as i32, grid.height() as i32);
        let (a, b) = (min - origin, max - origin);
        let (x0, y0) = ((a.x - 0.5).ceil() as i32, (a.y - 0.5).ceil() as i32);
        let (x1, y1) = ((b.x - 0.5).ceil() as i32, (b.y - 0.5).ceil() as i32);
        let total = ((x1 - x0).max(0) * (y1 - y0).max(0)) as f32;
        let (cx0, cy0, cx1, cy1) = (x0.max(0), y0.max(0), x1.min(w), y1.min(h));
        let ambient = fields.ambient_heat();
        let mut c = Contact { heat: ambient, ..Contact::default() };
        let (airy, burn_heat) = (&materials.airy, &materials.burn_heat);
        // Flames in the ring of pixels round the box.
        let flame = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && {
            let at = (y * w + x) as usize;
            grid.alpha(at) != 0 && burn_heat[grid.material_id(at) as usize] > 0
        };
        if x0 < x1 && y0 < y1 {
            c.burning = (x0 - 1..=x1).any(|x| flame(x, y0 - 1) || flame(x, y1)) || (y0..y1).any(|y| flame(x0 - 1, y) || flame(x1, y));
        }
        if cx0 >= cx1 || cy0 >= cy1 {
            return c;
        }
        // How many pixels of each material that is a liquid or a gas.
        let mut counts = [0u32; Material::MAX];
        let mut liquid = 0u32;
        for y in cy0..cy1 {
            let row = (y * w) as usize;
            for x in cx0..cx1 {
                let at = row + x as usize;
                let alpha = grid.alpha(at);
                if alpha == 0 {
                    continue;
                }
                let m = grid.material_id(at) as usize;
                c.burning |= burn_heat[m] > 0;
                if alpha == LIQUID {
                    if let Some(n) = counts.get_mut(m) {
                        *n += 1;
                    }
                    liquid += !airy[m] as u32;
                }
            }
        }
        // Heat and charge only where some region holds them, a chunk looked up once for
        // each run of a row inside one region.
        if fields.regions_in_use() > 0 {
            for y in cy0..cy1 {
                let mut x = cx0;
                while x < cx1 {
                    let side = SIDE as i32;
                    let end = ((x / side + 1) * side).min(cx1);
                    if let Some(chunk) = fields.chunk_at(x, y) {
                        let row = (y as usize % SIDE) * SIDE;
                        for x in x..end {
                            let cell = row + x as usize % SIDE;
                            let (heat, charge) = (chunk[cell], chunk[2 * CELLS + cell]);
                            c.heat = c.heat.max(heat);
                            c.charge = c.charge.max(charge);
                            if charge > c.struck && self.struck_box.is_some() {
                                let at = (y * w + x) as usize;
                                if self.struck[at / 64] & (1 << (at % 64)) != 0 {
                                    c.struck = charge;
                                }
                            }
                        }
                    }
                    x = end;
                }
            }
        }
        let most = |gas: bool| (0..counts.len()).filter(|&m| counts[m] > 0 && airy[m] == gas).max_by_key(|&m| (counts[m], std::cmp::Reverse(m))).map(|m| Material::from_number(m as u8));
        c.liquid = liquid as f32 / total;
        c.liquid_material = most(false);
        c.liquid_density = c.liquid_material.map_or(0, |m| materials.get(m).density);
        let (mut displaced, mut drag) = (0.0f32, 0.0f32);
        for (m, &n) in counts.iter().enumerate() {
            if n > 0 && !airy[m] {
                displaced += n as f32 * materials.density[m] as f32;
                drag += n as f32 * materials.drag[m];
            }
        }
        c.displaced_density = displaced / total;
        c.liquid_drag = drag / total;
        c.gas = most(true);
        // The column of liquid up from the feet, which may go on above the box.
        let column = (x0 + x1) / 2;
        if y1 <= h && (0..w).contains(&column) {
            let mut y = y1 - 1;
            while y >= 0 && c.depth < Contact::MAX_DEPTH {
                let at = (y * w + column) as usize;
                if grid.alpha(at) != LIQUID || airy[grid.material_id(at) as usize] {
                    break;
                }
                c.depth += 1;
                y -= 1;
            }
        }
        c
    }
}
