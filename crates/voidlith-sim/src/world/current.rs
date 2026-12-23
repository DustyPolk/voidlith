//! Electricity (SPEC.md section 13.3): a discharge walks through what
//! conducts, charges it and heats it, charge fades in a few ticks, and live surfaces give
//! off arcs.
//!
//! The walk is breadth first from the pixel struck, in a fixed order, so it comes out the
//! same every time. Strength is kept in 256ths of a charge unit as it goes, so that water,
//! which passes on 255/256 of it at each pixel, carries a discharge hundreds of pixels.
//! Charge lives in the third byte of the terrain's chunks (`Field::Charge`), which the heat
//! step makes fade and moves with matter like heat and moisture.

use super::contact::ContactSim;
use super::fields::{Field, Fields, MAX_ARCS};
use super::materials::{MaterialTable, Spark};
use super::pixel_grid::PixelGrid;
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurrentSave {
    pub arcs: f32,
    pub arc_kind: u8,
    pub arc_colour: [u8; 3],
    pub arc_life: f32,
    pub arc_speed: f32,
}

/// The most pixels one discharge walks through. A walk that would go further stops, and is
/// counted in `Terrain::cut_discharges`.
pub const MAX_DISCHARGE: usize = 65_536;

/// How much a pixel the current passes through is heated, at full strength, where it does
/// not conduct at all; less the better it conducts, and not at all where it conducts fully.
/// Water and metal do not warm; soaked wood, which carries 200, warms by about 110.
const CURRENT_HEAT: u32 = 512;

/// How electricity looks: `Terrain::current`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Current {
    /// The chance, in a tick, that a live pixel with empty space above it gives off an arc,
    /// at full charge (less, the weaker the charge). 0, the default, gives none: an arc is
    /// a particle of a kind the game sets up, as for sparks.
    pub arcs: f32,
    /// The kind of particle an arc is made into, set up with `particles.set_kind`.
    pub arc_kind: u8,
    /// The colour of an arc.
    pub arc_colour: [u8; 3],
    /// How long an arc lasts, in ticks.
    pub arc_life: f32,
    /// How fast an arc flies off, in pixels a tick.
    pub arc_speed: f32,
}

impl Default for Current {
    fn default() -> Self {
        Current { arcs: 0.0, arc_kind: 0, arc_colour: [180, 220, 255], arc_life: 6.0, arc_speed: 0.8 }
    }
}

#[cfg(feature = "save")]
impl Current {
    /// Captures electricity appearance settings for a World Save.
    pub fn to_save(&self) -> CurrentSave {
        CurrentSave {
            arcs: self.arcs,
            arc_kind: self.arc_kind,
            arc_colour: self.arc_colour,
            arc_life: self.arc_life,
            arc_speed: self.arc_speed,
        }
    }

    /// Reconstructs electricity appearance settings from a World Save.
    pub fn from_save(save: &CurrentSave) -> Current {
        Current {
            arcs: save.arcs,
            arc_kind: save.arc_kind,
            arc_colour: save.arc_colour,
            arc_life: save.arc_life,
            arc_speed: save.arc_speed,
        }
    }
}

/// Electrical discharge scratch buffers and per-tick arc events owned by `Terrain`.
pub(super) struct CurrentSim {
    /// The arcs the last call to `simulate` gave off.
    arcs: Vec<Spark>,
    /// The queue of a discharge's walk: each pixel, and the strength that reached it.
    walk: Vec<(u32, u32)>,
    /// How many discharges were cut short at `MAX_DISCHARGE` pixels.
    cut_discharges: u64,
    /// One bit a pixel: which a discharge's walk has queued.
    walk_seen: Vec<u64>,
}

clone_in_place!(CurrentSim { arcs, walk, cut_discharges, walk_seen });

impl CurrentSim {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self {
            arcs: Vec::with_capacity(MAX_ARCS),
            walk: Vec::with_capacity(MAX_DISCHARGE + 1),
            cut_discharges: 0,
            walk_seen: vec![0; ((w * h) as usize).div_ceil(64)],
        }
    }

    pub(super) fn clear_arcs(&mut self) {
        self.arcs.clear();
    }

    pub(super) fn arcs(&self) -> &[Spark] {
        &self.arcs
    }

    pub(super) fn cut_discharges(&self) -> u64 {
        self.cut_discharges
    }

    /// Turns the arcs the heat step chose into sparks to make particles of.
    pub(super) fn gather_arcs(&mut self, origin: Vec2, w: usize, arc_colour: [u8; 3], field_arcs: &[u32]) {
        self.arcs.clear();
        for (n, &at) in field_arcs.iter().enumerate().take(MAX_ARCS) {
            let (x, y) = ((at as usize % w) as f32, (at as usize / w) as f32);
            // A lean that differs from arc to arc, from the pixel itself.
            let lean = ((at as usize * 2_654_435_761 + n) % 2001) as f32 / 1000.0 - 1.0;
            self.arcs.push(Spark { pos: origin + Vec2::new(x + 0.5, y - 0.5), rgb: arc_colour, lean });
        }
    }

    /// Breadth-first electrical discharge through conductive terrain pixels.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn discharge(
        &mut self,
        origin: Vec2,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        contact: &mut ContactSim,
        pos: Vec2,
        strength: u8,
    ) -> usize {
        let (w, h) = (grid.width() as usize, grid.height() as usize);
        let p = pos - origin;
        let (x, y) = (p.x.floor(), p.y.floor());
        if strength == 0 || x < 0.0 || y < 0.0 || x as usize >= w || y as usize >= h {
            return 0;
        }
        let start = y as usize * w + x as usize;
        if grid.alpha(start) == 0 {
            return 0;
        }
        // How well a pixel carries current: its material's share, or, if it soaks, its wet.
        let conducts = |grid: &PixelGrid, fields: &Fields, at: usize| -> u32 {
            let made_of = grid.material_id(at) as usize;
            let own = materials.conducts[made_of] as u32;
            if own >= 200 || materials.absorbs[made_of] == 0 {
                return own;
            }
            let wet = fields.get(Field::Moisture, (at % w) as i32, (at / w) as i32) as u32;
            own.max(wet * 200 / 255)
        };
        let heat = |fields: &mut Fields, at: usize, by: u32| {
            if by > 0 {
                let (cx, cy) = ((at % w) as i32, (at / w) as i32);
                let now = fields.get(Field::Heat, cx, cy) as u32;
                fields.set(Field::Heat, cx, cy, (now + by).min(255) as u8);
            }
        };
        if conducts(grid, fields, start) == 0 {
            // The strike's own heat, and nothing more.
            heat(fields, start, strength as u32);
            return 0;
        }
        // Which pixels the walk has put in its queue, a bit each.
        let CurrentSim { walk, walk_seen: seen, cut_discharges, .. } = self;
        seen.fill(0);
        walk.clear();
        walk.push((start as u32, strength as u32 * 256));
        seen[start / 64] |= 1 << (start % 64);
        let (mut next, mut reached) = (0, 0);
        while next < walk.len() {
            if next == MAX_DISCHARGE {
                *cut_discharges += 1;
                break;
            }
            let (at, power) = walk[next];
            next += 1;
            let at = at as usize;
            let (cx, cy) = (at % w, at / w);
            if !fields.raise_charge(cx, cy, (power >> 8) as u8) {
                continue;
            }
            reached += 1;
            contact.strike(w as u32, cx as u32, cy as u32);
            let carries = conducts(grid, fields, at);
            heat(fields, at, (power >> 8) * (255 - carries.min(255)) * CURRENT_HEAT / (255 * 256));
            // On to the neighbours that conduct, in a fixed order, each queued once: the
            // first to reach it, by the shortest way, is the strongest.
            let sides = [(cx > 0, at.wrapping_sub(1)), (cx + 1 < w, at + 1), (cy > 0, at.wrapping_sub(w)), (cy + 1 < h, at + w)];
            for (inside, n) in sides {
                if !inside || seen[n / 64] & (1 << (n % 64)) != 0 || grid.alpha(n) == 0 || walk.len() > MAX_DISCHARGE {
                    continue;
                }
                let on = power * conducts(grid, fields, n) / 256;
                if on >= 256 {
                    seen[n / 64] |= 1 << (n % 64);
                    walk.push((n as u32, on));
                }
            }
        }
        // Wake the terrain where it was struck, so the heat it put there is acted on.
        let (x, y) = (x as u32, y as u32);
        grid.wake(x.saturating_sub(1), y.saturating_sub(1), x + 2, y + 2);
        reached
    }
}
