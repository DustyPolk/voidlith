//! Heat, moisture and charge (SPEC.md section 13.3): three numbers for every terrain pixel,
//! kept only where they differ from rest.
//!
//! Most of a terrain is at the ambient heat, dry and without charge, almost all the time.
//! So the three numbers live in chunks of 16 by 16 pixels, one chunk for each region of
//! the material simulation that needs one, taken from a fixed pool. A region takes a chunk
//! when one of its pixels leaves rest, and gives it back as soon as a write brings the last
//! of its pixels back. A full pool refuses, counts the refusal, and allocates nothing.
//! Nothing here runs in a tick: a terrain that holds no heat costs nothing for it.
//!
//! Heat flows (`heat_step`): each tick, between neighbouring pixels, in proportion to their
//! difference and to how well the two materials carry heat, upward faster from hot air,
//! and back towards the ambient heat everywhere; and it notes the pixels that grow hot
//! enough to catch fire, for the terrain to set alight. This module keeps the numbers, moves heat, saves them in engine
//! snapshots, and puts them in the state hash.

use super::materials::{MaterialTable, dice};
use super::pixel_grid::PixelGrid;
use crate::sim::StateHash;
use crate::workers::Workers;
#[cfg(feature = "save")]
use std::collections::HashSet;

/// The side of a chunk, in pixels: the same as a region of the material simulation.
pub(super) const SIDE: usize = 16;
/// The pixels of a chunk.
pub(super) const CELLS: usize = SIDE * SIDE;
/// The bytes of a chunk: heat, then moisture, then charge, each one byte a pixel.
pub(super) const BYTES: usize = 3 * CELLS;

/// One active sparse `Fields` chunk in a World Save (`TerrainSave::field_chunks`).
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq)]
pub struct FieldChunkSave {
    pub region: u32,
    /// `3 * 16 * 16 = 768` bytes (heat, moisture, charge).
    pub bytes: Vec<u8>,
}
/// A region with no chunk.
const NONE: u16 = u16::MAX;

/// How many regions can hold a chunk at once when a terrain is made: 3 MB of chunks.
pub const DEFAULT_FIELD_REGIONS: usize = 4096;

/// The heat a terrain's pixels rest at unless the game says otherwise: about 16 °C, in the
/// scale of `Field::Heat`.
pub const DEFAULT_AMBIENT_HEAT: u8 = 7;

/// A material's `heat_flow` is in 1024ths: a pixel passes that share of its difference in
/// heat to each of its four neighbours in a tick. At most 255, so that it never gives away
/// more than it has.
pub const MAX_HEAT_FLOW: u8 = 255;
/// How well empty air carries heat: hardly at all.
pub(super) const AIR_HEAT_FLOW: u8 = 1;
/// How many 1024ths more heat pass upward from an empty pixel to the pixel above it when
/// the empty one is the hotter: hot air rises, and heats what hangs over it.
const AIR_RISE: u32 = 200;
/// The most pixels one tick of heat can change: set alight, melt, boil, freeze. More
/// wait for the tick after.
const MAX_CHANGED: usize = 4096;
/// How many chunks in use the heat step wants for each thread it uses. Fewer than twice this
/// and the step runs on the calling thread and wakes nobody. A helper asleep since the tick
/// before takes about as long to start as the caller takes over 30 chunks, so with less work
/// a second thread gains nothing in a game, though it would in a loop that never rests.
const HEAT_CHUNKS_PER_THREAD: usize = 32;
/// How many 1024ths of its difference from the ambient heat an empty pixel loses each
/// tick: air cools quickly. A material loses its row's `cooling` (2 for most, 8 for a
/// gas), so that a solid cools mostly through the air round it.
pub(super) const AIR_COOLING: u32 = 8;

/// How many 1024ths of the difference in heat pass across a gap of one empty pixel, by the
/// heat of the hotter side: the square of how far it is above the ambient heat, over 128.
/// Lava at 150 passes 159; a flame at 100, 67; at 50, 14; a little warmth, nothing.
fn radiates(hotter: u8, ambient: u8) -> u32 {
    let above = hotter.saturating_sub(ambient) as u32;
    (above * above >> 7).min(MAX_HEAT_FLOW as u32)
}

/// The fourth byte of a solid pixel that glows with heat from `from` on: 255, no glow,
/// below it; then in 15 steps to 15, nearly full, at 255.
pub(super) fn glow_alpha(heat: u8, from: u8) -> u8 {
    if heat <= from {
        return 255;
    }
    let level = (heat - from) as u32 * 15 / (255 - from as u32).max(1);
    (255 - level.min(15) * 16) as u8
}

/// The most arcs one tick gives off.
pub const MAX_ARCS: usize = 64;

/// Moisture at or above which a material with a `wet_to` turns into it, and below which
/// one with a `dry_to` turns into that: more than half soaked, and less than an eighth.
pub(super) const WET: i32 = 128;
pub(super) const DRY: i32 = 32;
/// The moisture that water beside or below keeps a pixel that soaks at, without using the
/// water up: damp, short of wet.
const DAMP: i32 = 96;
/// How many 1024ths more of the difference in moisture pass downward from a wetter pixel.
const WET_SINKS: u32 = 192;
/// How many 1024ths of its moisture a pixel that touches empty space dries by a tick.
const DRYING: u32 = 6;
/// The heat that a wet pixel cannot rise above until it is dry: boiling.
pub(super) const BOILING: u8 = 18;

/// One of the three numbers each terrain pixel has.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// Heat, in steps of 8 °C from -40 °C: 0 is -40 °C, 5 is 0 °C, 18 about 100 °C, 255
    /// about 2,000 °C. It rests at the ambient heat.
    Heat,
    /// How wet the pixel is, 0 (dry) to 255. It rests at 0.
    Moisture,
    /// Electric charge, 0 to 255. It rests at 0.
    Charge,
}

impl Field {
    fn offset(self) -> usize {
        match self {
            Field::Heat => 0,
            Field::Moisture => CELLS,
            Field::Charge => 2 * CELLS,
        }
    }
}

/// What `heat_step` works out for one chunk before it is copied back. The chunk in `active[i]`
/// writes `out[i]`, and nothing else writes it.
#[derive(Clone, Copy)]
struct ChunkOut {
    heat: [u8; CELLS],
    wet: [u8; CELLS],
    /// One bit a pixel, in the order of the pixels: set where the pixel's heat or moisture
    /// reached a point at which its material changes.
    changed: [u64; CELLS / 64],
}

/// A terrain's heat, moisture and charge: `Terrain::fields`.
pub struct Fields {
    across: usize,
    size: (usize, usize),
    /// For every region, the slot of its chunk, or `NONE`.
    slot_of: Vec<u16>,
    /// The pool: every chunk, in use or not.
    chunks: Vec<[u8; BYTES]>,
    /// For every slot, the region whose chunk it is, while it is in use.
    owner: Vec<u32>,
    /// The slots not in use.
    free: Vec<u16>,
    /// The slots in use, in no order.
    active: Vec<u16>,
    /// How many times a region needed a chunk and the pool had none.
    refused: u64,
    ambient: u8,
    /// Where `heat_step` writes, one for each chunk in use, in the order of `active`.
    out: Vec<ChunkOut>,
    /// The pixels, as indices into the terrain, whose heat in the last `heat_step` reached
    /// a heat at which their material changes (catches fire, or turns into another): for
    /// the terrain to change.
    changed: Vec<u32>,
    /// Does any pixel hold charge? Until a discharge, the heat step leaves charge alone.
    charged: bool,
    /// The live surface pixels the last heat step chose to give off arcs, as indices into
    /// the terrain: at most `MAX_ARCS`.
    arcs: Vec<u32>,
}

clone_in_place!(Fields { across, size, slot_of, chunks, owner, free, active, refused, ambient, out, changed, charged, arcs });

/// A copy of a terrain's chunks in use, for engine snapshots: each with its region.
#[cfg(feature = "rewind")]
#[derive(Default)]
pub(crate) struct FieldsSnapshot {
    regions: Vec<u32>,
    chunks: Vec<[u8; BYTES]>,
    ambient: u8,
}

#[cfg(feature = "rewind")]
impl Clone for FieldsSnapshot {
    fn clone(&self) -> Self {
        FieldsSnapshot { regions: self.regions.clone(), chunks: self.chunks.clone(), ambient: self.ambient }
    }

    fn clone_from(&mut self, from: &Self) {
        self.regions.clone_from(&from.regions);
        self.chunks.clone_from(&from.chunks);
        self.ambient = from.ambient;
    }
}

impl Fields {
    pub(super) fn new(w: u32, h: u32, capacity: usize) -> Fields {
        // The threads the heat step uses start here, with the terrain's memory, not in a tick.
        crate::workers::shared();
        let (across, down) = ((w as usize).div_ceil(SIDE), (h as usize).div_ceil(SIDE));
        let capacity = capacity.min(NONE as usize);
        Fields {
            across,
            size: (w as usize, h as usize),
            slot_of: vec![NONE; across * down],
            chunks: vec![[0; BYTES]; capacity],
            owner: vec![0; capacity],
            free: (0..capacity as u16).rev().collect(),
            active: Vec::with_capacity(capacity),
            refused: 0,
            ambient: DEFAULT_AMBIENT_HEAT,
            out: vec![ChunkOut { heat: [0; CELLS], wet: [0; CELLS], changed: [0; CELLS / 64] }; capacity],
            changed: Vec::with_capacity(MAX_CHANGED),
            charged: false,
            arcs: Vec::with_capacity(MAX_ARCS),
        }
    }

    /// What a field is at rest: the ambient heat, no moisture, no charge.
    pub fn rest(&self, field: Field) -> u8 {
        match field {
            Field::Heat => self.ambient,
            Field::Moisture | Field::Charge => 0,
        }
    }

    /// The heat every pixel without a chunk has, and that heat comes back to.
    pub fn ambient_heat(&self) -> u8 {
        self.ambient
    }

    /// Sets the ambient heat. Pixels without a chunk take it at once. Pixels with a chunk
    /// keep the heat they have, so the chunk stays until they come to the new ambient
    /// heat; then, dry and without charge, it is given back. A chunk whose pixels are all
    /// at the new ambient heat already is given back now. `Terrain::set_ambient_heat`
    /// calls this after holding the heat of the pixels the change would make melt, boil
    /// or freeze; a game calls that one.
    pub fn set_ambient_heat(&mut self, heat: u8) {
        self.ambient = heat;
        self.settle();
    }

    /// One pixel's value, at terrain coordinates. Outside the terrain, or in a region
    /// without a chunk, it is the field's rest.
    #[inline]
    pub fn get(&self, field: Field, x: i32, y: i32) -> u8 {
        let Some((region, cell)) = self.locate(x, y) else { return self.rest(field) };
        match self.slot_of[region] {
            NONE => self.rest(field),
            slot => self.chunks[slot as usize][field.offset() + cell],
        }
    }

    /// Sets one pixel's value, at terrain coordinates, taking a chunk for its region if it
    /// needs one. A value set back to rest that leaves every pixel of the chunk at rest
    /// gives the chunk back at once. Returns false, and counts it in `refused`, when the
    /// pool has no chunk to give, and false outside the terrain.
    pub fn set(&mut self, field: Field, x: i32, y: i32, value: u8) -> bool {
        let Some((region, cell)) = self.locate(x, y) else { return false };
        let mut slot = self.slot_of[region];
        if slot == NONE {
            if value == self.rest(field) {
                return true;
            }
            let Some(taken) = self.free.pop() else {
                self.refused += 1;
                return false;
            };
            slot = taken;
            self.take(region, slot);
        }
        self.chunks[slot as usize][field.offset() + cell] = value;
        if value == self.rest(field) && self.at_rest(slot) {
            self.give_back(slot);
        }
        true
    }

    /// Are all the pixels of the chunk in `slot` at rest?
    fn at_rest(&self, slot: u16) -> bool {
        let chunk = &self.chunks[slot as usize];
        chunk[..CELLS].iter().all(|&h| h == self.ambient) && chunk[CELLS..].iter().all(|&v| v == 0)
    }

    /// Takes a chunk away from its region and puts it back in the pool.
    fn give_back(&mut self, slot: u16) {
        self.slot_of[self.owner[slot as usize] as usize] = NONE;
        self.free.push(slot);
        let at = self.active.iter().position(|&s| s == slot).expect("a chunk in use is listed");
        self.active.swap_remove(at);
    }

    /// How many regions hold a chunk.
    pub fn regions_in_use(&self) -> usize {
        self.active.len()
    }

    /// How many regions can hold a chunk at once.
    pub fn capacity(&self) -> usize {
        self.chunks.len()
    }

    /// How many times a region needed a chunk and the pool had none, since the terrain was made.
    pub fn refused(&self) -> u64 {
        self.refused
    }

    /// The chunk of the region holding a pixel, if it has one: its heat, moisture and
    /// charge, `CELLS` bytes each, a pixel at `(y % 16) * 16 + x % 16` in each.
    #[inline]
    pub(super) fn chunk_at(&self, x: i32, y: i32) -> Option<&[u8; BYTES]> {
        let (region, _) = self.locate(x, y)?;
        match self.slot_of[region] {
            NONE => None,
            slot => Some(&self.chunks[slot as usize]),
        }
    }

    fn locate(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        if x < 0 || y < 0 || x as usize >= self.size.0 || y as usize >= self.size.1 {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        Some(((y / SIDE) * self.across + x / SIDE, (y % SIDE) * SIDE + x % SIDE))
    }

    /// Gives a region the chunk in `slot`, every pixel of it at rest.
    fn take(&mut self, region: usize, slot: u16) {
        let chunk = &mut self.chunks[slot as usize];
        chunk[..CELLS].fill(self.ambient);
        chunk[CELLS..].fill(0);
        self.slot_of[region] = slot;
        self.owner[slot as usize] = region as u32;
        self.active.push(slot);
    }

    /// Gives back every chunk whose pixels are all at rest: after the ambient heat changes,
    /// and after heat has moved.
    fn settle(&mut self) {
        let mut i = 0;
        while i < self.active.len() {
            let slot = self.active[i];
            if self.at_rest(slot) {
                self.slot_of[self.owner[slot as usize] as usize] = NONE;
                self.free.push(slot);
                self.active.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Brings a pixel's heat `k` 1024ths of the way up to `target`, rounded by `r` (0 to
    /// 1023), never past it; a pixel already as hot is left alone. For a flame, which keeps
    /// itself hot and heats what is round it.
    #[inline]
    pub(super) fn warm(&mut self, x: usize, y: usize, target: u8, k: u32, r: u32) {
        let heat = self.get(Field::Heat, x as i32, y as i32);
        if heat < target {
            let rise = ((target - heat) as u32 * k + r) >> 10;
            self.set(Field::Heat, x as i32, y as i32, (heat as u32 + rise).min(target as u32) as u8);
        }
    }

    /// Swaps the heat, moisture and charge of two pixels inside the terrain: a pixel of
    /// matter moved and takes them with it. Nothing happens when neither region has a
    /// chunk. A chunk taken for it is given back by the next heat step if it is at rest.
    #[inline]
    pub(super) fn swap(&mut self, a: (usize, usize), b: (usize, usize)) {
        let (ra, rb) = ((a.1 / SIDE) * self.across + a.0 / SIDE, (b.1 / SIDE) * self.across + b.0 / SIDE);
        if self.slot_of[ra] == NONE && self.slot_of[rb] == NONE {
            return;
        }
        for region in [ra, rb] {
            if self.slot_of[region] == NONE {
                let Some(taken) = self.free.pop() else {
                    self.refused += 1;
                    return;
                };
                self.take(region, taken);
            }
        }
        let (sa, sb) = (self.slot_of[ra] as usize, self.slot_of[rb] as usize);
        let (ca, cb) = ((a.1 % SIDE) * SIDE + a.0 % SIDE, (b.1 % SIDE) * SIDE + b.0 % SIDE);
        for field in [0, CELLS, 2 * CELLS] {
            let held = self.chunks[sa][field + ca];
            self.chunks[sa][field + ca] = self.chunks[sb][field + cb];
            self.chunks[sb][field + cb] = held;
        }
    }

    /// Raises a pixel's charge to `charge` if it has less, taking a chunk if it needs one.
    /// False when it had as much already, or the pool had no chunk to give.
    #[inline]
    pub(super) fn raise_charge(&mut self, x: usize, y: usize, charge: u8) -> bool {
        let region = (y / SIDE) * self.across + x / SIDE;
        let mut slot = self.slot_of[region];
        if slot == NONE {
            let Some(taken) = self.free.pop() else {
                self.refused += 1;
                return false;
            };
            self.take(region, taken);
            slot = taken;
        }
        let cell = &mut self.chunks[slot as usize][2 * CELLS + (y % SIDE) * SIDE + x % SIDE];
        if *cell >= charge {
            return false;
        }
        *cell = charge;
        self.charged = true;
        true
    }

    /// Gives the region of a pixel a chunk at the ambient heat, if it has none, so that it
    /// keeps the heat it has when the ambient heat then changes.
    pub(super) fn hold(&mut self, x: usize, y: usize) {
        let region = (y / SIDE) * self.across + x / SIDE;
        if self.slot_of[region] == NONE {
            match self.free.pop() {
                Some(taken) => self.take(region, taken),
                None => self.refused += 1,
            }
        }
    }

    /// Moves heat on by one tick. `grid` supplies the terrain's pixels, materials, soaking
    /// flag, and active time-bubble pass mask, and `table` says how well each material carries
    /// heat, how fast it cools by itself, at what heats it changes, which glow with heat, and
    /// which are flames. `air_cooling` is how many 1024ths of its difference from the ambient
    /// heat an empty pixel loses a tick. Across a gap of one empty pixel heat passes too, by
    /// the heat of the hotter side (`radiates`). The pixels that reach a heat at which their
    /// material changes, or whose glow should change, are left in `changed`, in the order of
    /// the chunks.
    ///
    /// Each pixel's next heat is worked out from the heat of the tick before, so the order
    /// in which chunks are taken does not matter, and with `HEAT_CHUNKS_PER_THREAD` chunks or
    /// more for each of two threads they are worked out on several of `workers` at once: the
    /// world comes out the same on any number of threads. Across each edge between two pixels the
    /// heat that passes is the difference times the smaller of their flows, over 1024,
    /// rounded by a throw of `dice` that both sides of the edge make alike: so what one
    /// loses the other gains, exactly, and small differences still even out. A chunk is
    /// taken next to any edge of a chunk that is not at the ambient heat, so that heat can
    /// spread into it, and every chunk back at rest is given back.
    ///
    /// When time bubbles are in the world, `grid.active_runs()` says for each region whether
    /// it takes part: one that does not keeps its heat and moisture as they are, and no heat
    /// passes across an edge or a gap to or from it, so heat is still neither made nor lost.
    #[inline(never)]
    pub(super) fn heat_step(&mut self, workers: &Workers, grid: &PixelGrid, table: &MaterialTable, turn: u64, air_cooling: u32, arcs: u32, view: crate::view::View) {
        self.changed.clear();
        self.arcs.clear();
        if self.active.is_empty() {
            return;
        }
        self.make_room();
        let above = view == crate::view::View::TopDown;
        let view = HeatView {
            above,
            px: grid.px(),
            mat: grid.mat(),
            runs: grid.active_runs(),
            soaking: grid.is_soaking(),
            flow: &table.heat_flow,
            burn_heat: &table.burn_heat,
            cooling: &table.cooling,
            glow_at: &table.glow_at,
            airy: &table.airy,
            rise_at: &table.rise_at,
            fall_at: &table.fall_at,
            absorbs: &table.absorbs,
            wets: &table.wets,
            dries: &table.dries,
            slot_of: &self.slot_of,
            chunks: &self.chunks,
            owner: &self.owner,
            size: self.size,
            across: self.across,
            ambient: self.ambient,
            turn,
            air_cooling,
        };
        let active = &self.active;
        workers.each_mut(&mut self.out[..active.len()], HEAT_CHUNKS_PER_THREAD, |i, out| view.chunk(active[i] as usize, out));
        self.take_in(grid.is_soaking());
        if self.charged {
            self.charge_step(grid, turn, arcs, above);
        }
        self.settle();
    }

    /// Room for heat to spread: a chunk beside every edge of a chunk in use that is warm or
    /// wet there. In the order of the chunks, which decides who is refused when the pool runs
    /// out.
    fn make_room(&mut self) {
        let across = self.across;
        let down = self.slot_of.len() / across;
        let ambient = self.ambient;
        let mut i = 0;
        while i < self.active.len() {
            let slot = self.active[i] as usize;
            let region = self.owner[slot] as usize;
            let (rx, ry) = (region % across, region / across);
            let (heat, wet) = (&self.chunks[slot][..CELLS], &self.chunks[slot][CELLS..2 * CELLS]);
            // Warm, or wet, along an edge.
            let off = |cell: usize| heat[cell] != ambient || wet[cell] != 0;
            let warm = [
                rx > 0 && (0..SIDE).any(|y| off(y * SIDE)),
                rx + 1 < across && (0..SIDE).any(|y| off(y * SIDE + SIDE - 1)),
                ry > 0 && (0..SIDE).any(off),
                ry + 1 < down && (CELLS - SIDE..CELLS).any(off),
            ];
            let beside = [region.wrapping_sub(1), region + 1, region.wrapping_sub(across), region + across];
            for (side, &next_to) in beside.iter().enumerate() {
                if warm[side] && self.slot_of[next_to] == NONE {
                    match self.free.pop() {
                        Some(taken) => self.take(next_to, taken),
                        None => self.refused += 1,
                    }
                }
            }
            i += 1;
        }
    }

    /// Copies what `heat_step` worked out back into the chunks, and gathers the pixels it
    /// noted into `changed`: in the order of the chunks and, in a chunk, of its pixels, until
    /// the list holds `MAX_CHANGED`.
    fn take_in(&mut self, soaking: bool) {
        let (w, across) = (self.size.0, self.across);
        for (&slot, out) in self.active.iter().zip(&self.out) {
            let slot = slot as usize;
            self.chunks[slot][..CELLS].copy_from_slice(&out.heat);
            if soaking {
                self.chunks[slot][CELLS..2 * CELLS].copy_from_slice(&out.wet);
            }
            let region = self.owner[slot] as usize;
            let (x0, y0) = ((region % across) * SIDE, (region / across) * SIDE);
            for (word, &bits) in out.changed.iter().enumerate() {
                let mut bits = bits;
                while bits != 0 && self.changed.len() < MAX_CHANGED {
                    let cell = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    self.changed.push(((y0 + cell / SIDE) * w + x0 + cell % SIDE) as u32);
                }
            }
        }
    }

    /// Charge fades, by a quarter of itself, rounded up, each tick, so a pool hit at full
    /// strength is dead some 17 ticks later. A live pixel with empty space above it gives
    /// off an arc with the chance `arcs` (out of 2^24) times its charge over 255, at most
    /// `MAX_ARCS` a tick, chosen by the same dice whichever chunk comes first.
    fn charge_step(&mut self, grid: &PixelGrid, turn: u64, arcs: u32, above: bool) {
        let (px, runs) = (grid.px(), grid.active_runs());
        let (w, across) = (self.size.0, self.across);
        let h = self.size.1;
        // Open to the air: from the side, above it; from above, on any side.
        let open = |x: usize, y: usize| {
            let empty = |i: usize| px[i * 4 + 3] == 0;
            if above {
                (x > 0 && empty(y * w + x - 1)) || (x + 1 < w && empty(y * w + x + 1)) || (y > 0 && empty((y - 1) * w + x)) || (y + 1 < h && empty((y + 1) * w + x))
            } else {
                y > 0 && empty((y - 1) * w + x)
            }
        };
        let mut live = false;
        for &slot in &self.active {
            let slot = slot as usize;
            let region = self.owner[slot] as usize;
            // A region that sits this pass out keeps its charge, and gives off no arcs.
            if runs.is_some_and(|runs| runs[region] == 0) {
                live |= self.chunks[slot][2 * CELLS..].iter().any(|&c| c > 0);
                continue;
            }
            let (x0, y0) = ((region % across) * SIDE, (region / across) * SIDE);
            for cell in 0..CELLS {
                let charge = &mut self.chunks[slot][2 * CELLS + cell];
                if *charge == 0 {
                    continue;
                }
                let (x, y) = (x0 + cell % SIDE, y0 + cell / SIDE);
                if arcs > 0 && self.arcs.len() < MAX_ARCS && open(x, y) && dice(x, y, turn, 51) < (arcs as u64 * *charge as u64 / 255) as u32 {
                    self.arcs.push((y * w + x) as u32);
                }
                *charge -= charge.div_ceil(4);
                live |= *charge > 0;
            }
        }
        self.charged = live;
    }

    /// Number of pixels whose fields crossed a material change threshold in the last `heat_step`.
    #[inline]
    pub(super) fn changed_len(&self) -> usize {
        self.changed.len()
    }

    /// Terrain index of the `i`-th pixel noted by the last `heat_step`.
    #[inline]
    pub(super) fn changed_at(&self, i: usize) -> u32 {
        self.changed[i]
    }

    /// Terrain indices of live surface pixels chosen to emit arcs in the last `heat_step`.
    #[inline]
    pub(super) fn arcs(&self) -> &[u32] {
        &self.arcs
    }

    /// Gives back every chunk: the terrain was made anew.
    pub(super) fn clear(&mut self) {
        for slot in self.active.drain(..) {
            self.slot_of[self.owner[slot as usize] as usize] = NONE;
            self.free.push(slot);
        }
    }

    /// Copies the chunks in use into `into`, reusing its memory.
    #[cfg(feature = "rewind")]
    pub(crate) fn save(&self, into: &mut FieldsSnapshot) {
        into.regions.clear();
        into.chunks.clear();
        for &slot in &self.active {
            into.regions.push(self.owner[slot as usize]);
            into.chunks.push(self.chunks[slot as usize]);
        }
        into.ambient = self.ambient;
    }

    /// Puts saved chunks back, and gives back every chunk that was not saved. It cannot
    /// fail: a snapshot never holds more chunks than the pool, whose size is fixed.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore(&mut self, from: &FieldsSnapshot) {
        self.clear();
        self.ambient = from.ambient;
        for (&region, chunk) in from.regions.iter().zip(&from.chunks) {
            let slot = self.free.pop().expect("a snapshot holds no more chunks than the pool");
            self.take(region as usize, slot);
            self.chunks[slot as usize] = *chunk;
        }
        // Charge may have come back with them; the next heat step finds out.
        self.charged = !self.active.is_empty();
    }

    /// Captures all active sparse field chunks in `active` iteration order for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> Vec<FieldChunkSave> {
        self.active
            .iter()
            .map(|&slot| FieldChunkSave { region: self.owner[slot as usize], bytes: self.chunks[slot as usize].to_vec() })
            .collect()
    }

    /// Validates saved sparse field chunks against terrain dimensions `w`×`h` and pool capacity
    /// without mutating live state.
    #[cfg(feature = "save")]
    pub fn check_save(chunks: &[FieldChunkSave], w: u32, h: u32, field_capacity: u32) -> Result<(), String> {
        let total_regions = (w as usize).div_ceil(SIDE) * (h as usize).div_ceil(SIDE);
        let max_chunks = (field_capacity as usize).max(DEFAULT_FIELD_REGIONS).min(u16::MAX as usize);
        if chunks.len() > max_chunks {
            return Err(format!("world save has {} terrain field chunks (max {})", chunks.len(), max_chunks));
        }
        let mut seen_regions = HashSet::with_capacity(chunks.len());
        for chunk in chunks {
            if chunk.region as usize >= total_regions {
                return Err(format!("world save terrain field chunk region {} is out of range (total {})", chunk.region, total_regions));
            }
            if !seen_regions.insert(chunk.region) {
                return Err(format!("world save terrain field chunks contain duplicate region {}", chunk.region));
            }
            if chunk.bytes.len() != BYTES {
                return Err(format!("world save terrain field chunk {} has {} bytes (expected {})", chunk.region, chunk.bytes.len(), BYTES));
            }
        }
        Ok(())
    }

    /// Restores validated sparse field chunks, ambient heat, and pool capacity.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, w: u32, h: u32, ambient: u8, field_capacity: u32, chunks: &[FieldChunkSave]) {
        let target_cap = (field_capacity as usize).max(chunks.len()).max(DEFAULT_FIELD_REGIONS);
        if self.size != (w as usize, h as usize) || target_cap != self.capacity() {
            *self = Fields::new(w, h, target_cap);
        } else {
            self.clear();
        }
        self.ambient = ambient;
        for chunk in chunks {
            let slot = self.free.pop().expect("validated chunk count fits field pool");
            self.take(chunk.region as usize, slot);
            self.chunks[slot as usize].copy_from_slice(&chunk.bytes);
        }
        self.charged = !self.active.is_empty();
    }

    /// Adds the chunks in use to a state hash, region by region in the order the heat step
    /// goes through them, which decides what changes first when more changes than a tick
    /// allows; which slot holds which chunk does not matter. With none in use it adds nothing.
    pub(super) fn hash_into(&self, hash: &mut StateHash) {
        if self.active.is_empty() {
            return;
        }
        hash.write_pod(&self.ambient);
        for &slot in &self.active {
            hash.write_pod(&self.owner[slot as usize]);
            hash.write(&self.chunks[slot as usize]);
        }
    }
}

/// All that the heat step reads while the chunks are worked out: the terrain's pixels, the
/// material table's columns, and the fields as the tick before left them. Nothing in it can
/// be written, so two chunks worked out at once cannot see each other's work. Keep it so:
/// no cell, lock or atomic belongs here.
struct HeatView<'a> {
    /// Seen from above: no up and no down, so hot air does not rise and wet does not sink.
    above: bool,
    px: &'a [u8],
    mat: &'a [u8],
    runs: Option<&'a [u8]>,
    soaking: bool,
    flow: &'a [u8; 256],
    burn_heat: &'a [u8; 256],
    cooling: &'a [u8; 256],
    glow_at: &'a [u8; 256],
    airy: &'a [bool; 256],
    rise_at: &'a [u8; 256],
    fall_at: &'a [u8; 256],
    absorbs: &'a [u8; 256],
    wets: &'a [bool; 256],
    dries: &'a [bool; 256],
    slot_of: &'a [u16],
    chunks: &'a [[u8; BYTES]],
    owner: &'a [u32],
    size: (usize, usize),
    across: usize,
    ambient: u8,
    turn: u64,
    air_cooling: u32,
}

impl HeatView<'_> {
    /// The next heat and moisture of the chunk in `slot`, and which of its pixels reach a
    /// point at which their material changes. The moisture is left as it was when nothing in
    /// the terrain soaks. Never inlined, so that every thread runs the same code.
    #[inline(never)]
    fn chunk(&self, slot: usize, out: &mut ChunkOut) {
        let HeatView { above, px, mat, runs, soaking, flow, burn_heat, cooling, glow_at, airy, rise_at, fall_at, absorbs, wets, dries, slot_of, chunks, owner, size: (w, h), across, ambient, turn, air_cooling } = *self;
        let flow_at = |i: usize| if px[i * 4 + 3] == 0 { AIR_HEAT_FLOW } else { flow[mat[i] as usize] };
        // Does the pixel at (x, y) sit this pass out?
        let idle = |x: usize, y: usize| runs.is_some_and(|runs| runs[(y / SIDE) * across + x / SIDE] == 0);
        // What passes across one edge into the pixel at `c` from the one at `n`, `vertical`
        // when `n` is above or below. The edge is named by its upper or left pixel.
        let passes = |c: usize, n: usize, hc: i32, hn: i32, vertical: bool, edge: (usize, usize)| -> i32 {
            if hn == hc {
                return 0;
            }
            let mut k = flow_at(c).min(flow_at(n)) as u32;
            // Hot air rises: more passes up from an empty pixel that is hotter than the
            // pixel above it, whatever that is.
            if vertical && !above {
                let (upper, lower, under) = if n < c { (hn, hc, c) } else { (hc, hn, n) };
                if lower > upper && px[under * 4 + 3] == 0 {
                    k += AIR_RISE;
                }
            }
            let d = hn - hc;
            let r = dice(edge.0, edge.1, turn, 40 + vertical as u64) & 1023;
            d.signum() * ((d.unsigned_abs() * k + r) >> 10) as i32
        };
        let water = super::materials::Material::Water.id();
        // A neighbour's moisture, as for its heat.
        let wet_of = |x: usize, y: usize| match slot_of[(y / SIDE) * across + x / SIDE] {
            NONE => 0,
            slot => chunks[slot as usize][CELLS + (y % SIDE) * SIDE + x % SIDE],
        };
        let heat_of = |x: usize, y: usize| match slot_of[(y / SIDE) * across + x / SIDE] {
            NONE => ambient,
            slot => chunks[slot as usize][(y % SIDE) * SIDE + x % SIDE],
        };
        // The heat of a pixel two away, only if its region has a chunk, so that it works
        // out its side of the exchange too.
        let heat_far = |x: usize, y: usize| match slot_of[(y / SIDE) * across + x / SIDE] {
            NONE => None,
            slot => Some(chunks[slot as usize][(y % SIDE) * SIDE + x % SIDE]),
        };
        // The chunk's heat with a rim of its neighbours' edges; the four corners are never read.
        const HALO: usize = SIDE + 2;
        let mut halo = [0u8; HALO * HALO];
        let region = owner[slot] as usize;
        let (x0, y0) = ((region % across) * SIDE, (region / across) * SIDE);
        let here = &chunks[slot];
        out.changed = [0; CELLS / 64];
        if runs.is_some_and(|runs| runs[region] == 0) {
            out.heat.copy_from_slice(&here[..CELLS]);
            out.wet.copy_from_slice(&here[CELLS..2 * CELLS]);
            return;
        }
        // Only a region beside one that sits out has edges to leave alone.
        let border = runs.is_some_and(|runs| {
            let (rx, ry) = (region % across, region / across);
            (rx > 0 && runs[region - 1] == 0) || (rx + 1 < across && runs[region + 1] == 0) || (ry > 0 && runs[region - across] == 0) || (region + across < runs.len() && runs[region + across] == 0)
        });
        let ChunkOut { heat: heat_ahead, wet: wet_ahead, changed } = out;
        for i in 0..SIDE {
            halo[(i + 1) * HALO + 1..][..SIDE].copy_from_slice(&here[i * SIDE..][..SIDE]);
            halo[(i + 1) * HALO] = if x0 > 0 { heat_of(x0 - 1, y0 + i) } else { ambient };
            halo[(i + 1) * HALO + SIDE + 1] = if x0 + SIDE < w { heat_of(x0 + SIDE, y0 + i) } else { ambient };
            halo[i + 1] = if y0 > 0 { heat_of(x0 + i, y0 - 1) } else { ambient };
            halo[(SIDE + 1) * HALO + i + 1] = if y0 + SIDE < h { heat_of(x0 + i, y0 + SIDE) } else { ambient };
        }
        for cy in 0..SIDE {
            for cx in 0..SIDE {
                let (x, y) = (x0 + cx, y0 + cy);
                let cell = cy * SIDE + cx;
                if x >= w || y >= h {
                    heat_ahead[cell] = ambient;
                    wet_ahead[cell] = 0;
                    continue;
                }
                let c = y * w + x;
                let hc = here[cell] as i32;
                let at = (cy + 1) * HALO + cx + 1;
                let (left, right, up, down) = (halo[at - 1], halo[at + 1], halo[at - HALO], halo[at + HALO]);
                // Empty space at the ambient heat among neighbours at it, most of a
                // chunk: no heat passes, it neither cools nor soaks, and it never changes.
                if hc == ambient as i32 && [left, right, up, down] == [ambient; 4] && px[c * 4 + 3] == 0 {
                    heat_ahead[cell] = ambient;
                    wet_ahead[cell] = 0;
                    continue;
                }
                let mut next = hc;
                if x > 0 && !(border && cx == 0 && idle(x - 1, y)) {
                    next += passes(c, c - 1, hc, left as i32, false, (x - 1, y));
                }
                if x + 1 < w && !(border && cx + 1 == SIDE && idle(x + 1, y)) {
                    next += passes(c, c + 1, hc, right as i32, false, (x, y));
                }
                if y > 0 && !(border && cy == 0 && idle(x, y - 1)) {
                    next += passes(c, c - w, hc, up as i32, true, (x, y - 1));
                }
                if y + 1 < h && !(border && cy + 1 == SIDE && idle(x, y + 1)) {
                    next += passes(c, c + w, hc, down as i32, true, (x, y));
                }
                // Across a gap of one empty pixel, to the pixel beyond it: heat that
                // shines, which matters only when one of the two is hot. Both pixels
                // find each other the same way, and throw the same dice.
                // Which neighbours are empty, looked at once for this and for cooling.
                // A flame needs neither: it keeps itself hot, and heats across gaps in
                // the material step; what is across a gap from it still takes its heat.
                // Empty space needs neither: it cools anyway, and takes no heat across a gap.
                let flame = burn_heat[mat[c] as usize] > 0;
                let open = |at: usize| px[at * 4 + 3] == 0;
                let here_open = open(c);
                let opens = if flame || here_open { [false; 4] } else { [x > 0 && open(c - 1), x + 1 < w && open(c + 1), y > 0 && open(c - w), y + 1 < h && open(c + w)] };
                let exposed = opens != [false; 4];
                if !here_open && exposed {
                    for (way, (dx, dy)) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)].into_iter().enumerate() {
                        if !opens[way] {
                            continue;
                        }
                        let (fx, fy) = (x as isize + 2 * dx, y as isize + 2 * dy);
                        if fx < 0 || fy < 0 || fx as usize >= w || fy as usize >= h {
                            continue;
                        }
                        let far = fy as usize * w + fx as usize;
                        if open(far) {
                            continue;
                        }
                        if border && idle(fx as usize, fy as usize) {
                            continue;
                        }
                        let Some(hf) = heat_far(fx as usize, fy as usize) else { continue };
                        let d = hf as i32 - hc;
                        if d == 0 {
                            continue;
                        }
                        let k = radiates(hc.max(hf as i32) as u8, ambient);
                        let pair = (x.min(fx as usize), y.min(fy as usize));
                        let r = dice(pair.0, pair.1, turn, 45 + (way as u64 >> 1)) & 1023;
                        next += d.signum() * ((d.unsigned_abs() * k + r) >> 10) as i32;
                    }
                }
                // Back towards the ambient heat, by what the material loses by itself.
                // Air and gases do so everywhere; a solid or a liquid only where it
                // touches empty space, so ground deep down keeps its heat but for what
                // it passes on. A flame keeps itself hot and, smouldering, cools
                // through what is round it.
                let d = ambient as i32 - hc;
                if d != 0 && !flame && (here_open || exposed || airy[mat[c] as usize]) {
                    let k = if here_open { air_cooling } else { cooling[mat[c] as usize] as u32 };
                    let r = dice(x, y, turn, 42) & 1023;
                    next += d.signum() * ((d.unsigned_abs() * k + r) >> 10) as i32;
                }
                // Moisture, in what soaks: it passes between neighbours that soak, faster
                // downward; dries where the pixel touches empty space; and, while there
                // is any, holds the heat at boiling, the heat above that going into
                // drying. Beside or below water, the pixel is kept at least damp.
                let made_of = mat[c] as usize;
                let soaks = if soaking { absorbs[made_of] as u32 } else { 0 };
                let (mut wet, mut boiled, mut drinks, mut under_water, mut damp) = (0, false, false, false, false);
                if soaks > 0 && !here_open {
                    let wc = here[CELLS + cell] as i32;
                    wet = wc;
                    let sides = [(x > 0, c.wrapping_sub(1), 0usize), (x + 1 < w, c + 1, 1), (y > 0, c.wrapping_sub(w), 2), (y + 1 < h, c + w, 3)];
                    for (inside, n, way) in sides {
                        if !inside || open(n) {
                            continue;
                        }
                        let (nx, ny) = (n % w, n / w);
                        if border && idle(nx, ny) {
                            continue;
                        }
                        let theirs = absorbs[mat[n] as usize] as u32;
                        if theirs == 0 {
                            // Water beside or below keeps it damp; water above it drinks.
                            // Seen from above, water on any side lies on it, and it drinks.
                            if mat[n] == water && px[n * 4 + 3] == super::materials::LIQUID {
                                if way == 2 || above {
                                    drinks = wc < WET && (dice(x, y, turn, 49) & 1023) < soaks * 4;
                                    under_water = true;
                                } else {
                                    damp = true;
                                }
                            }
                            continue;
                        }
                        let wn = if (nx / SIDE, ny / SIDE) == (x / SIDE, y / SIDE) { here[CELLS + (ny % SIDE) * SIDE + nx % SIDE] } else { wet_of(nx, ny) } as i32;
                        let d = wn - wc;
                        if d == 0 {
                            continue;
                        }
                        let mut k = soaks.min(theirs);
                        // Wet sinks: more passes down from a wetter pixel above.
                        if !above && ((way == 2 && d > 0) || (way == 3 && d < 0)) {
                            k += WET_SINKS;
                        }
                        let vertical = way >= 2;
                        let edge = if way == 0 || way == 2 { (nx, ny) } else { (x, y) };
                        let r = dice(edge.0, edge.1, turn, 47 + vertical as u64) & 1023;
                        // What the wetter side holds is split into four shares, one for each
                        // of its edges, the odd units going to edges its own dice pick, and
                        // the room the drier side has below 255 likewise; no edge passes
                        // more than either share. So a pixel never gives more than it holds
                        // or takes more than it has room for, where the clamp below would
                        // make or lose moisture, and a little wet still moves.
                        let (giver, taker) = if d > 0 { ((nx, ny), (x, y)) } else { ((x, y), (nx, ny)) };
                        let (from_giver, from_taker) = if d > 0 { (way ^ 1, way) } else { (way, way ^ 1) };
                        let share = |total: u32, side: usize, at: (usize, usize), what: u64| total / 4 + u32::from((side as u32 + 4 - (dice(at.0, at.1, turn, what) & 3)) % 4 < total % 4);
                        let most = share(wc.max(wn) as u32, from_giver, giver, 52).min(share(255 - wc.min(wn) as u32, from_taker, taker, 53));
                        wet += d.signum() * (((d.unsigned_abs() * k + r) >> 10).min(most)) as i32;
                    }
                    if exposed && wc > 0 {
                        let r = dice(x, y, turn, 48) & 1023;
                        wet -= ((wc as u32 * DRYING + r) >> 10) as i32;
                    }
                    // Heat beyond what drying takes is kept: a pixel heated far past
                    // boiling dries at once and stays hot.
                    if wet > 0 && next > BOILING as i32 {
                        let (spare, drying) = (next - BOILING as i32, wet);
                        if spare <= drying {
                            wet -= spare;
                            next = BOILING as i32;
                        } else {
                            wet = 0;
                            next = BOILING as i32 + spare - drying;
                        }
                        boiled = true;
                    }
                    // Water beside or below keeps it damp; water on it keeps its mark.
                    if damp {
                        wet = wet.max(DAMP);
                    }
                    if under_water {
                        wet = wet.max(1);
                    }
                    wet = wet.clamp(0, 255);
                }
                if soaking {
                    wet_ahead[cell] = wet as u8;
                }
                let next = next.clamp(0, 255) as u8;
                heat_ahead[cell] = next;
                // Hot enough, or cold enough, to change? An empty pixel never does,
                // whatever its material byte says. Or, glowing with heat, to glow
                // more or less? Or wet or dry enough to change, drinking the water on
                // it, or giving off steam as it dries?
                if here_open {
                    continue;
                }
                let (rise, fall, glow) = (rise_at[made_of], fall_at[made_of], glow_at[made_of]);
                let alters = (rise > 0 && next >= rise) || (fall > 0 && next <= fall) || (glow > 0 && px[c * 4 + 3] != glow_alpha(next, glow));
                let soaked = soaking && (drinks || (wets[made_of] && wet >= WET) || (dries[made_of] && wet < DRY) || (boiled && (dice(x, y, turn, 50) & 7) == 0));
                if alters || soaked {
                    changed[cell / 64] |= 1 << (cell % 64);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bubbles::{BubbleShape, Bubbles};
    use crate::world::materials::{Material, MaterialDef};
    use crate::world::terrain::Terrain;
    use glam::Vec2;

    /// The heat of every pixel of `terrain`, added up through its public field accessor.
    fn total_heat(terrain: &Terrain) -> u64 {
        let (w, h) = terrain.size();
        (0..h as i32)
            .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
            .map(|(x, y)| terrain.fields.get(Field::Heat, x, y) as u64)
            .sum()
    }

    #[test]
    fn heat_is_neither_made_nor_lost_by_flowing() {
        // A real CPU terrain of rock and air whose size is not a whole number of chunks,
        // with heat dotted about, some of it against the terrain's edges, and a stretch
        // of rock and air in turn, where heat passes across gaps of one pixel.
        let (w, h) = (70u32, 45u32);
        let mut t = Terrain::new(w, h, Vec2::ZERO, 0);
        t.set_field_capacity(64);
        // Rock that does not cool by itself, so only flow and gaps move heat.
        assert_eq!(t.material_def(Material::Rock).heat_flow, 24);
        let rock = MaterialDef { cooling: 0, ..*t.material_def(Material::Rock) };
        assert!(t.redefine_material(Material::Rock, rock));
        t.generate(|x, y| {
            (y > 20 || x % 9 == 0 || ((10..30).contains(&x) && x % 2 == 0))
                .then_some([90, 80, 70, 255])
        });
        for (n, (x, y)) in [(0, 0), (69, 44), (35, 22), (16, 16), (15, 15), (50, 3), (20, 8)].into_iter().enumerate() {
            assert!(t.fields.set(Field::Heat, x, y, 60 + 30 * n as u8));
        }
        let before = total_heat(&t);
        for turn in 0..400 {
            t.step_heat_on(crate::workers::shared(), turn, 0, 0);
            assert_eq!(total_heat(&t), before, "after step {turn}");
        }
        // It spread out over many chunks on the way.
        assert!(t.fields.regions_in_use() > 6, "{} chunks", t.fields.regions_in_use());

        // With frozen time bubbles holding some regions still: they keep their heat
        // exactly, and still none is made or lost at their edges, across gaps included.
        let mut bubbles = Bubbles::default();
        assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(16.0, 0.0), Vec2::new(32.0, 45.0)), 0.0));
        assert!(bubbles.set(2, BubbleShape::rect(Vec2::new(48.0, 16.0), Vec2::new(70.0, 32.0)), 0.0));
        t.clock_regions_for_test(400, &bubbles);
        let idle: Vec<(i32, i32, u8)> = (0..h as usize)
            .flat_map(|y| (0..w as usize).map(move |x| (x, y)))
            .filter(|&(x, y)| t.pixel_region_idle_for_test(x, y))
            .map(|(x, y)| (x as i32, y as i32, t.fields.get(Field::Heat, x as i32, y as i32)))
            .collect();
        assert!(idle.iter().any(|&(_, _, heat)| heat != t.fields.ambient_heat()), "some idle region is warm");
        for turn in 400..600 {
            t.clock_regions_for_test(turn, &bubbles);
            t.step_heat_on(crate::workers::shared(), turn, 0, 0);
            assert_eq!(total_heat(&t), before, "after step {turn}");
        }
        assert!(idle.iter().all(|&(x, y, heat)| t.fields.get(Field::Heat, x, y) == heat), "the idle regions kept their heat");
    }

    /// A terrain, its size not a whole number of chunks, that puts every part of the heat step
    /// to work: rock and air in stripes, where heat shines across gaps; dirt with water on it
    /// and beside it, which soaks; a block of wood of more pixels than one tick can change;
    /// lava; and a metal bar to carry charge.
    fn busy_terrain() -> Terrain {
        let mut t = Terrain::new(410, 203, Vec2::ZERO, 0);
        t.generate_materials(|x, y| match (x, y) {
            (_, 180..) => Some(([60, 55, 50, 255], Material::Bedrock)),
            (10..90, 100..180) => (x % 2 == 0).then_some(([90, 80, 70, 255], Material::Rock)),
            (96..100, 140..180) | (110..170, 130..140) => Some(([40, 110, 220, 255], Material::Water)),
            (100..180, 140..180) => Some(([110, 80, 55, 255], Material::Dirt)),
            (200..290, 100..160) => Some(([120, 84, 50, 255], Material::Wood)),
            (300..400, 150..180) => Some(([240, 100, 30, 255], Material::Lava)),
            (300..360, 60..64) => Some(([160, 160, 170, 255], Material::Metal)),
            _ => None,
        });
        t
    }

    /// What happens to `busy_terrain` before the heat step of `turn`: heat against all four
    /// edges of the terrain and in each of its materials, the block of wood heated all at once
    /// and cooled again, discharges into the metal, and from turn 150 time bubbles, one that
    /// holds some regions still and one that slows others.
    fn stir(t: &mut Terrain, bubbles: &mut Bubbles, turn: u64) {
        if turn % 20 == 0 {
            let spots = [(0, 0), (409, 0), (0, 202), (409, 202), (200, 0), (0, 100), (409, 100), (200, 202), (16, 110), (48, 144), (79, 175), (120, 150), (150, 170), (104, 160), (330, 62), (250, 40), (380, 20), (101, 150), (130, 140)];
            for (n, (x, y)) in spots.into_iter().enumerate() {
                assert!(t.fields.set(Field::Heat, x, y, 90 + 9 * n as u8));
            }
            for x in (300..400).step_by(3) {
                assert!(t.fields.set(Field::Heat, x, 150 + (x % 30), 150));
            }
        }
        if turn == 60 || turn == 120 {
            let heat = if turn == 60 { 220 } else { t.fields.ambient_heat() };
            for (x, y) in (100..160).flat_map(|y| (200..290).map(move |x| (x, y))) {
                assert!(t.fields.set(Field::Heat, x, y, heat));
            }
        }
        if turn % 50 == 30 {
            assert!(t.discharge(Vec2::new(330.5, 62.5), 255) > 0);
        }
        if turn == 150 {
            assert!(bubbles.set(1, BubbleShape::rect(Vec2::new(32.0, 96.0), Vec2::new(64.0, 203.0)), 0.0));
            assert!(bubbles.set(2, BubbleShape::rect(Vec2::new(224.0, 80.0), Vec2::new(410.0, 128.0)), 0.25));
        }
        if turn >= 150 {
            t.clock_regions_for_test(turn, bubbles);
        }
    }

    /// The heat step's whole answer after a turn, added to `hash`: the pixels it noted, in
    /// their order, the arcs, and the chunks in use.
    fn note_heat(fields: &Fields, hash: &mut StateHash) {
        hash.write_pod(&(fields.changed.len() as u32));
        hash.write(bytemuck::cast_slice(&fields.changed));
        hash.write(bytemuck::cast_slice(&fields.arcs));
        hash.write_pod(&fields.refused);
        fields.hash_into(hash);
    }

    /// The heat step, pinned: 300 turns of `busy_terrain`, with what every turn noted and
    /// left. The number was taken before the step ran on more than one thread. A change that
    /// means to alter how heat or moisture moves alters it too: then run the test, read the
    /// number it prints, and write it here in the same change, saying why in its message.
    #[test]
    fn the_heat_step_gives_what_it_gave() {
        let (mut t, mut bubbles, mut hash) = (busy_terrain(), Bubbles::default(), StateHash::new());
        let (mut full, mut some, mut most, mut arcs) = (0, 0, 0, 0);
        for turn in 0..300 {
            stir(&mut t, &mut bubbles, turn);
            t.step_heat_on(crate::workers::shared(), turn, AIR_COOLING, 1 << 22);
            note_heat(&t.fields, &mut hash);
            full += usize::from(t.fields.changed.len() == MAX_CHANGED);
            some += usize::from((1..MAX_CHANGED).contains(&t.fields.changed.len()));
            most = most.max(t.fields.regions_in_use());
            arcs += t.fields.arcs.len();
        }
        // The scene did what it is here for: turns with more changes than a tick allows and
        // turns with fewer, moisture, arcs, and chunks enough for several threads.
        assert!(full > 20 && some > 100, "{full} turns filled the list, {some} did not");
        assert!(most >= 128 && arcs > 0, "{most} chunks in use at most, {arcs} arcs");
        let (w, h) = t.size();
        assert!((0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).any(|(x, y)| t.fields.get(Field::Moisture, x, y) >= DAMP as u8));
        assert_eq!(hash.finish(), 0x67be_549b_e84b_885c, "the heat step's pin is now {:#018x}", hash.finish());
    }

    /// The heat step on any number of threads gives the heat of one: `busy_terrain` five
    /// times over, each stepped on workers of its own, is alike after every turn.
    #[test]
    fn heat_on_several_threads_is_the_heat_of_one() {
        let pools = [0, 1, 2, 7, 19].map(Workers::new);
        let mut terrains: Vec<(Terrain, Bubbles)> = pools.iter().map(|_| (busy_terrain(), Bubbles::default())).collect();
        let mut most = 0;
        for turn in 0..300 {
            for ((t, bubbles), workers) in terrains.iter_mut().zip(&pools) {
                stir(t, bubbles, turn);
                t.step_heat_on(workers, turn, AIR_COOLING, 1 << 22);
            }
            let one = &terrains[0].0.fields;
            for (n, (t, _)) in terrains.iter().enumerate().skip(1) {
                let f = &t.fields;
                let lists = (&f.active, &f.free, &f.changed, &f.arcs, f.refused, f.charged) == (&one.active, &one.free, &one.changed, &one.arcs, one.refused, one.charged);
                let chunks = one.active.iter().all(|&slot| f.owner[slot as usize] == one.owner[slot as usize] && f.chunks[slot as usize] == one.chunks[slot as usize]);
                assert!(lists && chunks, "turn {turn}: the terrain of pool {n} differs (lists alike: {lists}, chunks alike: {chunks})");
            }
            most = most.max(one.regions_in_use());
        }
        // It did not pass by doing every chunk on the calling thread.
        assert!(most >= 4 * HEAT_CHUNKS_PER_THREAD, "{most} chunks in use at most");
        assert_eq!(pools[0].helper_items(), 0);
        assert!(pools[1..].iter().all(|workers| workers.helper_items() > 0), "helpers took {:?} chunks", pools.each_ref().map(Workers::helper_items));
    }

    /// R9: a terrain with a little heat pays nothing for the threads. Below
    /// `2 * HEAT_CHUNKS_PER_THREAD` chunks in use no helper is given a chunk.
    #[test]
    fn a_little_heat_wakes_no_thread() {
        let workers = Workers::new(3);
        let mut t = Terrain::new(256, 128, Vec2::ZERO, 0);
        t.generate(|_, y| (y > 64).then_some([90, 80, 70, 255]));
        let mut most = 0;
        for turn in 0..300 {
            assert!(t.fields.set(Field::Heat, 128, 64, 250));
            t.step_heat_on(&workers, turn, AIR_COOLING, 0);
            most = most.max(t.fields.regions_in_use());
        }
        assert!((3..2 * HEAT_CHUNKS_PER_THREAD).contains(&most), "{most} chunks in use at most");
        assert_eq!(workers.helper_items(), 0);
    }

    #[test]
    fn terrain_fields_flow_soak_and_fade_in_process_without_gpu() {
        let mut t = Terrain::new(48, 32, Vec2::ZERO, 0);
        t.generate_materials(|x, y| match (x, y) {
            (_, 26..) => Some(([60, 55, 50, 255], Material::Bedrock)),
            // Metal bar on the left for heat conduction and electric discharge.
            (4..=14, 22..=25) => Some(([160, 160, 170, 255], Material::Metal)),
            // Dirt bed on the right with water sitting directly on top.
            (24..=36, 20..=25) => Some(([110, 80, 55, 255], Material::Dirt)),
            (26..=34, 16..=19) => Some(([40, 110, 220, 255], Material::Water)),
            _ => None,
        });

        // Heat one end of the metal bar and send an electric discharge into it.
        t.heat_circle(Vec2::new(5.5, 23.5), 1.5, 180);
        let reached = t.discharge(Vec2::new(5.5, 23.5), 200);
        assert!(reached > 10, "metal bar conducts discharge, reached {reached}");
        assert!(t.charge_at(12, 23) > 0, "charge reached far end of metal bar");

        for tick in 0..40 {
            t.simulate(tick);
        }

        // Heat conducted along the metal bar; charge faded out; dirt soaked up water.
        assert!(t.fields.get(Field::Heat, 10, 23) > t.fields.ambient_heat(), "heat conducted along metal");
        assert_eq!(t.charge_at(12, 23), 0, "charge faded after 40 ticks");
        let soaked = (24..=36)
            .flat_map(|x| (20..=25).map(move |y| (x, y)))
            .any(|(x, y)| t.fields.get(Field::Moisture, x, y) > 0 || t.material_at(x, y) == Some(Material::Mud));
        assert!(soaked, "dirt absorbed water through real Terrain simulation");
    }
}
