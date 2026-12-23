//! What Fragment detection keeps from tick to tick, in the three forms the engine needs it:
//! an engine snapshot (`FragmentsSnapshot`), the state hash and a World Save. The marks,
//! the cursor and the blasts are state. The settings are hashed and saved but not
//! snapshotted, and the working memory and the work counters are not state at all: they
//! are empty or reset between ticks.

use super::Fragments;
#[cfg(any(feature = "save", feature = "rewind"))]
use super::{Blasts, Cursor};
#[cfg(feature = "save")]
use super::Marks;
#[cfg(feature = "save")]
use super::{BLAST_TICKS, BLASTS_KEPT, CELL, RecentBlast};
use crate::sim::StateHash;
use crate::world::terrain::FragmentSettings;
#[cfg(any(feature = "save", all(test, feature = "rewind")))]
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// What the detection of one terrain keeps from tick to tick: its settings, the cells that
/// lost a solid pixel and are waiting to be looked at, where the search stopped, and the
/// blasts it remembers. The Fragments in flight are Moving Solids and are saved with them.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FragmentsSave {
    pub search_pixels: u32,
    pub min_pixels: u32,
    pub gravity: f32,
    /// The marked cells of 16 by 16 pixels, as their number counted row by row.
    pub marked: Vec<u32>,
    pub cursor: CursorSave,
    /// The ring of remembered blasts, all eight places; an empty place is all zero.
    pub blasts: [BlastSave; 8],
    /// The place the next blast is written to, below 8.
    pub next: u8,
}

#[cfg(feature = "save")]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CursorSave {
    /// The cell being looked at, or the one last finished.
    pub cell: u32,
    /// The next seed of that cell to look at, at most 324.
    pub seed: u16,
    /// Is the cell begun and not finished?
    pub open: bool,
}

#[cfg(feature = "save")]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlastSave {
    /// In terrain pixels.
    pub center: [f32; 2],
    pub radius: f32,
    pub speed: f32,
    /// Detection ticks it is remembered for. 0 is an empty place.
    pub ticks_left: u8,
}

/// The seeds of one cell: its 16 by 16 pixels and one more on each side.
#[cfg(feature = "save")]
const MAX_SEED: u16 = (CELL as u16 + 2) * (CELL as u16 + 2);

#[cfg(feature = "save")]
const _: () = assert!(BLASTS_KEPT == 8, "FragmentsSave holds the eight places of the ring");

/// A copy of the detector's state at one moment. It keeps its memory between uses, so that
/// taking one every tick allocates nothing once it is warm.
#[cfg(feature = "rewind")]
#[derive(Default)]
pub(crate) struct FragmentsSnapshot {
    /// Was detection on? A snapshot of a terrain without it clears one that has it.
    on: bool,
    /// The marks, or empty while none is set.
    bits: Vec<u64>,
    count: u32,
    cursor: Cursor,
    blasts: Blasts,
}

#[cfg(feature = "rewind")]
impl Clone for FragmentsSnapshot {
    fn clone(&self) -> Self {
        FragmentsSnapshot { on: self.on, bits: self.bits.clone(), count: self.count, cursor: self.cursor, blasts: self.blasts }
    }

    fn clone_from(&mut self, from: &Self) {
        self.on = from.on;
        self.bits.clone_from(&from.bits);
        self.count = from.count;
        self.cursor = from.cursor;
        self.blasts = from.blasts;
    }
}

#[cfg(feature = "rewind")]
impl FragmentsSnapshot {
    /// Detection was off. Keeps its memory.
    pub(crate) fn clear(&mut self) {
        self.on = false;
        self.bits.clear();
        self.count = 0;
        self.cursor = Cursor::default();
        self.blasts = Blasts::default();
    }
}

#[cfg(feature = "save")]
impl Marks {
    fn is_set(&self, cell: u32) -> bool {
        self.bits[(cell >> 6) as usize] & (1u64 << (cell & 63)) != 0
    }

    fn set(&mut self, cell: u32) {
        self.count += u32::from(!self.is_set(cell));
        self.bits[(cell >> 6) as usize] |= 1u64 << (cell & 63);
    }

    /// The marked cells, lowest first.
    fn marked(&self) -> impl Iterator<Item = u32> + '_ {
        self.bits.iter().enumerate().flat_map(|(word, &bits)| (0..64).filter(move |bit| bits >> bit & 1 != 0).map(move |bit| word as u32 * 64 + bit))
    }
}

impl Fragments {
    /// Copies the state into `into`, into the room it already has.
    #[cfg(feature = "rewind")]
    pub(in super::super) fn save(&self, into: &mut FragmentsSnapshot) {
        into.on = true;
        into.count = self.marks.count;
        into.cursor = self.cursor;
        into.blasts = self.blasts;
        into.bits.clear();
        if self.marks.count > 0 {
            into.bits.extend_from_slice(&self.marks.bits);
        }
    }

    /// Puts the state back. A snapshot taken with detection off, or one that does not fit
    /// this terrain, leaves nothing marked.
    #[cfg(feature = "rewind")]
    pub(in super::super) fn restore(&mut self, from: &FragmentsSnapshot) {
        let fits = from.on && (from.bits.is_empty() || from.bits.len() == self.marks.bits.len()) && from.cursor.cell < self.marks.cells;
        if !fits {
            self.forget();
            return;
        }
        if from.bits.is_empty() {
            self.marks.clear_all();
        } else {
            self.marks.bits.copy_from_slice(&from.bits);
            self.marks.count = from.count;
        }
        self.cursor = from.cursor;
        self.blasts = from.blasts;
    }

    /// Adds the settings and the state to a state hash, after the tag 7.
    pub(in super::super) fn hash_into(&self, hash: &mut StateHash) {
        let FragmentSettings { search_pixels, min_pixels, gravity } = self.settings;
        hash.write_pod(&[7u32, search_pixels, min_pixels, gravity.to_bits(), self.marks.count, self.cursor.cell, self.cursor.seed as u32, self.cursor.open as u32]);
        hash.write(bytemuck::cast_slice(&*self.marks.bits));
        for blast in &self.blasts.kept {
            hash.write_pod(&[blast.center.x.to_bits(), blast.center.y.to_bits(), blast.radius.to_bits(), blast.speed.to_bits(), blast.ticks_left as u32]);
        }
        hash.write_pod(&(self.blasts.next as u32));
    }

    #[cfg(feature = "save")]
    pub(in super::super) fn to_save(&self) -> FragmentsSave {
        let FragmentSettings { search_pixels, min_pixels, gravity } = self.settings;
        FragmentsSave {
            search_pixels,
            min_pixels,
            gravity,
            marked: self.marks.marked().collect(),
            cursor: CursorSave { cell: self.cursor.cell, seed: self.cursor.seed, open: self.cursor.open },
            blasts: self.blasts.kept.map(|b| BlastSave { center: b.center.into(), radius: b.radius, speed: b.speed, ticks_left: b.ticks_left }),
            next: self.blasts.next,
        }
    }

    /// Refuses a save that does not fit a terrain of `w` by `h` pixels: a setting out of
    /// the range `Terrain::set_fragments` holds it to, a cell that does not exist or is
    /// listed twice, a cursor off the terrain, or a blast that is not a number. Pure.
    #[cfg(feature = "save")]
    pub(in super::super) fn check_save(save: &FragmentsSave, w: u32, h: u32) -> Result<(), String> {
        let settings = FragmentSettings { search_pixels: save.search_pixels, min_pixels: save.min_pixels, gravity: save.gravity };
        if settings.bounded() != settings {
            return Err(format!("world save Fragment settings {settings:?} are outside the ranges they are held to"));
        }
        let mut marks = Marks::new(w, h);
        for &cell in &save.marked {
            if cell >= marks.cells {
                return Err(format!("world save marks cell {cell} for Fragment detection, but the terrain has {} cells", marks.cells));
            }
            if marks.is_set(cell) {
                return Err(format!("world save marks cell {cell} for Fragment detection twice"));
            }
            marks.set(cell);
        }
        if save.cursor.cell >= marks.cells {
            return Err(format!("world save Fragment search is at cell {}, but the terrain has {} cells", save.cursor.cell, marks.cells));
        }
        if save.cursor.seed > MAX_SEED {
            return Err(format!("world save Fragment search is at seed {}, past the {MAX_SEED} of a cell", save.cursor.seed));
        }
        if usize::from(save.next) >= BLASTS_KEPT {
            return Err(format!("world save Fragment blast ring is at place {}, past its {BLASTS_KEPT}", save.next));
        }
        for (i, blast) in save.blasts.iter().enumerate() {
            if !blast.center.iter().chain([&blast.radius, &blast.speed]).all(|v| v.is_finite()) {
                return Err(format!("world save Fragment blast {i} has a number that is not finite"));
            }
            if blast.ticks_left > BLAST_TICKS {
                return Err(format!("world save Fragment blast {i} is remembered for {} ticks (max {BLAST_TICKS})", blast.ticks_left));
            }
        }
        Ok(())
    }

    /// Puts a checked save back. Changes nothing outside the state. Cannot fail.
    #[cfg(feature = "save")]
    pub(in super::super) fn load_save(&mut self, save: &FragmentsSave) {
        self.forget();
        for &cell in &save.marked {
            self.marks.set(cell);
        }
        self.cursor = Cursor { cell: save.cursor.cell, seed: save.cursor.seed, open: save.cursor.open };
        self.blasts = Blasts {
            kept: save.blasts.map(|b| RecentBlast { center: Vec2::from(b.center), radius: b.radius, speed: b.speed, ticks_left: b.ticks_left }),
            next: save.next,
        };
    }
}

#[cfg(all(test, feature = "rewind"))]
mod tests {
    use super::*;

    fn detection(w: u32, h: u32) -> Box<Fragments> {
        Fragments::new(FragmentSettings::default(), w, h)
    }

    #[test]
    fn a_snapshot_that_does_not_fit_the_terrain_leaves_nothing_marked_and_panics_nowhere() {
        let mut big = detection(512, 512);
        big.mark(500, 500);
        big.cursor = Cursor { cell: 1000, seed: 3, open: true };
        big.blasts.note(Vec2::new(5.0, 5.0), 3.0, 1.0);
        let mut snapshot = FragmentsSnapshot::default();
        big.save(&mut snapshot);

        let mut small = detection(64, 64);
        small.mark(3, 3);
        small.restore(&snapshot);
        assert!(small.marks.count == 0 && small.marks.bits.iter().all(|&w| w == 0));
        assert_eq!((small.cursor, small.blasts), (Cursor::default(), Blasts::default()));
        assert!(!small.begin_tick(), "it is idle and can run");
    }

    #[test]
    fn a_snapshot_with_no_mark_holds_no_bitmap_and_one_taken_with_detection_off_clears_a_detector() {
        let mut d = detection(64, 64);
        let mut snapshot = FragmentsSnapshot::default();
        d.save(&mut snapshot);
        assert!(snapshot.on && snapshot.bits.is_empty());
        d.mark(20, 20);
        d.save(&mut snapshot);
        assert_eq!((snapshot.bits.len(), snapshot.count), (d.marks.bits.len(), 1));
        d.restore(&FragmentsSnapshot::default());
        assert!(d.marks.count == 0 && d.marks.bits.iter().all(|&w| w == 0), "an off snapshot clears the marks");
    }
}
