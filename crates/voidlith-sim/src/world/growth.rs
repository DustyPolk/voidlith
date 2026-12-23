//! Growth (SPEC.md section 13.3): grass grows on damp dirt open to the
//! air, and spreads along the surface.
//!
//! Growth is slow, and it runs in regions that are asleep too, without waking them. So
//! that it costs the same every tick however large the world, each tick looks at a fixed
//! number of regions of 16 by 16 pixels, `GROWTH_REGIONS`, taken in turn from the tick's
//! number, and the chance of growing at each visit is scaled up by how rarely a region is
//! visited. Which regions are looked at, and what grows, depend on the tick and the
//! terrain only, so growth is the same whichever regions are awake, and a rewind replays
//! it.

use super::fields::{Field, Fields};
use super::materials::{Material, MaterialTable, dice};
use super::pixel_grid::PixelGrid;
use crate::view::View;

/// How many regions of 16 by 16 pixels growth looks at each tick.
pub const GROWTH_REGIONS: usize = 4;
/// The side of a region, in pixels.
const SIDE: usize = 16;
/// How wet a pixel must be for something to grow on it: a sixteenth soaked.
const DAMP_ENOUGH: u8 = 16;
/// The chance, in a tick, that a damp pixel open to the air grows something with nothing
/// grown beside it, and with something grown beside it, out of 2^24.
const SEED: u64 = 5_000;
const SPREAD: u64 = 336_000;

/// Per-tick growth telemetry and simulation owned by `Terrain`.
#[derive(Clone, Default)]
pub(super) struct GrowthSim {
    /// How many pixels growth looked at in the last tick.
    looked: usize,
}

impl GrowthSim {
    pub(super) fn new() -> Self {
        Self { looked: 0 }
    }

    /// How many pixels growth looked at in the last tick: `GROWTH_REGIONS` regions' worth,
    /// whatever the size of the terrain, once it has held something that grows.
    pub(super) fn looked_at(&self) -> usize {
        self.looked
    }

    /// One tick of growth: `GROWTH_REGIONS` regions, taken in turn. Returns how many pixels
    /// grew.
    pub(super) fn grow(&mut self, grid: &mut PixelGrid, materials: &MaterialTable, fields: &Fields, tick: u64, view: View) -> u32 {
        let (w, h) = (grid.width() as usize, grid.height() as usize);
        let (across, down) = (w.div_ceil(SIDE), h.div_ceil(SIDE));
        let regions = across * down;
        // Each region is visited once every regions / GROWTH_REGIONS ticks, so its chance
        // at a visit is that many ticks' worth.
        let every = (regions / GROWTH_REGIONS).max(1) as u64;
        let (seed, spread) = ((SEED * every).min(1 << 24) as u32, (SPREAD * every).min(1 << 24) as u32);
        let grows = materials.grows;
        let mut grown = 0;
        self.looked = 0;
        for n in 0..GROWTH_REGIONS.min(regions) {
            let region = (tick as usize * GROWTH_REGIONS + n) % regions;
            // A region that sits this tick out, in a slow or frozen time bubble, grows nothing.
            if grid.region_idle(region) {
                continue;
            }
            let (x0, y0) = ((region % across) * SIDE, (region / across) * SIDE);
            for y in y0..(y0 + SIDE).min(h) {
                for x in x0..(x0 + SIDE).min(w) {
                    self.looked += 1;
                    let at = y * w + x;
                    let into = grows[grid.material_id(at) as usize];
                    // Something grows on it, it is there, open to the air above, and damp.
                    if into == 0 || grid.alpha(at) == 0 {
                        continue;
                    }
                    // From the side, open above; from above, there is no up, and it is open
                    // to the air on any side.
                    let open = match view {
                        View::Side => y > 0 && grid.alpha(at - w) == 0,
                        View::TopDown => {
                            (x > 0 && grid.alpha(at - 1) == 0) || (x + 1 < w && grid.alpha(at + 1) == 0) || (y > 0 && grid.alpha(at - w) == 0) || (y + 1 < h && grid.alpha(at + w) == 0)
                        }
                    };
                    if !open {
                        continue;
                    }
                    if fields.get(Field::Moisture, x as i32, y as i32) < DAMP_ENOUGH {
                        continue;
                    }
                    // Grown already beside it, or a pixel up or down to a side, along a
                    // surface that steps?
                    const SIDE_WAYS: [(isize, isize); 6] = [(-1, 0), (1, 0), (-1, -1), (1, -1), (-1, 1), (1, 1)];
                    const ALL_WAYS: [(isize, isize); 8] = [(-1, 0), (1, 0), (-1, -1), (1, -1), (-1, 1), (1, 1), (0, -1), (0, 1)];
                    let ways: &[(isize, isize)] = if view == View::TopDown { &ALL_WAYS } else { &SIDE_WAYS };
                    let beside = ways.iter().any(|&(dx, dy)| {
                        let (nx, ny) = (x as isize + dx, y as isize + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let ni = ny as usize * w + nx as usize;
                            grid.material_id(ni) == into && grid.alpha(ni) != 0
                        } else {
                            false
                        }
                    });
                    let chance = if beside { spread } else { seed };
                    if dice(x, y, tick, 60) < chance {
                        let into = Material::from_number(into);
                        let bytes = materials.looks(into);
                        grid.write_pixel_quiet(at, bytes, into, materials);
                        grown += 1;
                    }
                }
            }
        }
        grown
    }
}
