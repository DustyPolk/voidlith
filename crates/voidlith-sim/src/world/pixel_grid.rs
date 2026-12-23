//! Internal pixel and material grid owned by `Terrain`.
//!
//! Encapsulates raw RGBA pixels (`px`), material IDs (`mat`), the undo `EditLog`, dirty/sky/
//! glow/walk invalidation trackers, and 16×16 active-region wakeups behind one narrow
//! interface so that every pixel write upholds the five-way invariant (`px`/`mat`, `EditLog`,
//! material region notes, region wakeups, and invalidation marking). The `EditLog` sits in a
//! `Journal`, which also tells Fragment detection (`fragments`) of each solid pixel that went.

mod fragments;
mod landing;

#[cfg(feature = "save")]
pub use fragments::{BlastSave, CursorSave, FragmentsSave};
#[cfg(feature = "rewind")]
pub(crate) use fragments::FragmentsSnapshot;
pub(crate) use fragments::Piece;

use super::glow::TerrainGlow;
use super::materials::{FLUID, LIQUID, Material, MaterialTable, REACH, REGION, RISE, STATIC};
use super::terrain::FragmentSettings;
use super::walk::StaleBlocks;
use crate::bubbles::Bubbles;
use crate::sim::{EditLog, StateHash};
use fragments::{Found, Fragments, View};
use glam::{IVec2, Vec2};
use std::cell::{Cell, RefCell};

/// Deferred dirty bounding box accumulated across inline step primitives and committed once
/// via [`PixelGrid::commit_area`].
#[derive(Copy, Clone, Debug)]
pub(super) struct DirtyArea {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    /// For the sky line, the pixels that turned solid or stopped being solid: their
    /// columns, x0 and x1 inclusive, and their highest row. Liquid and gas that only move
    /// leave it empty.
    solid: (usize, usize, usize),
}

impl DirtyArea {
    #[inline]
    pub(super) fn empty() -> Self {
        Self { x0: usize::MAX, y0: usize::MAX, x1: 0, y1: 0, solid: (usize::MAX, 0, usize::MAX) }
    }

    #[inline]
    fn include_solid(&mut self, x: usize, y: usize) {
        self.solid = (self.solid.0.min(x), self.solid.1.max(x), self.solid.2.min(y));
    }

    #[inline]
    pub(super) fn include(&mut self, x: usize, y: usize) {
        self.x0 = self.x0.min(x);
        self.y0 = self.y0.min(y);
        self.x1 = self.x1.max(x);
        self.y1 = self.y1.max(y);
    }

    #[inline]
    pub(super) fn include_pair(&mut self, ax: usize, ay: usize, bx: usize, by: usize) {
        self.x0 = self.x0.min(ax).min(bx);
        self.y0 = self.y0.min(ay).min(by);
        self.x1 = self.x1.max(ax).max(bx);
        self.y1 = self.y1.max(ay).max(by);
    }

    #[inline]
    pub(super) fn bounds(&self) -> Option<(u32, u32, u32, u32)> {
        (self.x0 <= self.x1 && self.y0 <= self.y1)
            .then_some((self.x0 as u32, self.y0 as u32, self.x1 as u32 + 1, self.y1 as u32 + 1))
    }
}

/// Which parts of a terrain are to be looked at.
struct Regions {
    across: usize,
    down: usize,
    /// The size of the terrain in pixels.
    size: (usize, usize),
    /// The regions to look at in the step being done.
    awake: Vec<u8>,
    /// The regions to look at in the step after it.
    next: Vec<u8>,
    /// How many regions `next` names.
    waiting: usize,
    /// Has the terrain held anything but rock? Until it has, nothing is ever looked at.
    in_use: bool,
    /// How far to either side of a change regions are woken: one pixel, or as far as
    /// water looks once the terrain has held water.
    reach: usize,
    /// Has the terrain held a gas that rises? Until it has, no step looks for one.
    rising_gas: bool,
    /// Has the terrain held a material that soaks up water? Until it has, water does not
    /// look for one, and the heat step leaves moisture alone.
    soaking: bool,
    /// Has the terrain held a material something grows on? Until it has, nothing grows.
    growing: bool,
    /// One bit for each material the terrain has held: a reaction is looked for only once
    /// both of its materials have been there.
    seen: u64,
    /// The regions the last call to `wake_from` woke, and whether for the step being done
    /// too. Pixels that move come one after another in the same few regions, and waking
    /// those again changes nothing.
    last: Option<(usize, usize, usize, usize, bool)>,
    /// For each region, whether it may hold anything that moves. A region that holds
    /// nothing is not looked at even when it is awake: water wakes regions far along its
    /// row, and most of those are empty or rock.
    holds: Vec<u8>,
    /// While a row of regions is looked at: for each of its regions, how many pixels that
    /// can move were seen in it or came into it.
    found: Vec<u32>,
    /// Are time bubbles in the world this tick? Until then `steps` and `runs` are not read,
    /// and every region takes one turn in each pass.
    timed: bool,
    /// For each region, while `timed`: how many whole steps of its own it takes in this
    /// tick, 0 to 4, from the rate of the time bubbles at its middle (`clock`).
    steps: Vec<u8>,
    /// For each region, while `timed`: whether it takes part in the pass being done.
    runs: Vec<u8>,
}

clone_in_place!(Regions { across, down, size, awake, next, waiting, in_use, reach, rising_gas, soaking, growing, seen, last, holds, found, timed, steps, runs });

impl Regions {
    fn new(w: u32, h: u32) -> Regions {
        let (across, down) = ((w as usize).div_ceil(REGION), (h as usize).div_ceil(REGION));
        Regions {
            across,
            down,
            size: (w as usize, h as usize),
            awake: vec![0; across * down],
            next: vec![0; across * down],
            waiting: 0,
            in_use: false,
            reach: 1,
            rising_gas: false,
            soaking: false,
            growing: false,
            seen: 0,
            last: None,
            holds: vec![0; across * down],
            found: vec![0; across],
            timed: false,
            steps: vec![1; across * down],
            runs: vec![1; across * down],
        }
    }

    fn in_use(&self) -> bool {
        self.in_use
    }

    /// Before the whole terrain is made anew: it holds nothing that moves.
    fn clear(&mut self) {
        (self.in_use, self.reach, self.rising_gas, self.soaking, self.growing, self.seen) = (false, 1, false, false, false, 0);
    }

    /// After the whole terrain was made anew: every region is looked at once, if anything
    /// in it can move, and none if not.
    fn reset(&mut self) {
        self.next.fill(self.in_use as u8);
        self.waiting = if self.in_use { self.next.len() } else { 0 };
        self.holds.fill(self.in_use as u8);
        self.last = None;
    }

    /// The terrain is given a pixel of this material, by the game or by the simulation:
    /// from now on it may hold something that moves. Once it holds a liquid, a change wakes
    /// regions as far along its row as a liquid looks; once it holds a gas that rises, each
    /// step looks for gas to move up; and the reactions, soaking and growth the material
    /// takes part in are looked for. Every pixel made goes through here.
    #[inline]
    fn note(&mut self, material: Material, table: &MaterialTable) {
        let (id, kind) = (material.id() as usize, table.kind_of(material));
        self.in_use |= material != Material::Rock;
        self.seen |= 1u64.checked_shl(material.id() as u32).unwrap_or(0);
        if kind == FLUID {
            self.reach = REACH + 1;
        }
        self.rising_gas |= kind == RISE;
        self.soaking |= table.absorbs[id] > 0;
        self.growing |= table.grows[id] != 0;
    }

    /// Has the regions that hold these pixels, and the pixels around them, looked at in
    /// the next step. The far corner is not included.
    fn wake(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        self.wake_from(x0, y0, x1, y1, false);
        if !self.in_use || x1 <= x0 || y1 <= y0 {
            return;
        }
        // Called for what was changed from outside the simulation, which may have put
        // something that moves there.
        let (right, bottom) = ((x1 as usize - 1).min(self.size.0 - 1) / REGION, (y1 as usize - 1).min(self.size.1 - 1) / REGION);
        for row in y0 as usize / REGION..=bottom {
            self.holds[row * self.across + x0 as usize / REGION..=row * self.across + right].fill(1);
        }
    }

    /// `wake`, and if `now`, in the step being done as well. A pixel that moves wakes its
    /// neighbours at once: the ones the step has yet to come to move in this step, as
    /// they would if every region were awake. That is what makes the outcome the same
    /// whichever regions happen to be awake.
    #[inline]
    fn wake_from(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, now: bool) {
        if !self.in_use || x1 <= x0 || y1 <= y0 {
            return;
        }
        let (left, top) = ((x0 as usize).saturating_sub(self.reach) / REGION, (y0 as usize).saturating_sub(1) / REGION);
        let (right, bottom) = ((x1 as usize + self.reach - 1).min(self.size.0 - 1) / REGION, (y1 as usize).min(self.size.1 - 1) / REGION);
        if self.last.is_some_and(|(l, t, r, b, was_now)| (l, t, r, b) == (left, top, right, bottom) && (was_now || !now)) {
            return;
        }
        self.last = Some((left, top, right, bottom, now));
        for row in top..=bottom {
            for region in row * self.across + left..=row * self.across + right {
                self.waiting += usize::from(self.next[region] == 0);
                self.next[region] = 1;
                if now {
                    self.awake[region] = 1;
                }
            }
        }
    }

    /// The step begins: what was to be looked at next is looked at now. A region that sits
    /// this pass out stays awake for the next one, so it is looked at when its time comes.
    fn begin(&mut self) {
        std::mem::swap(&mut self.awake, &mut self.next);
        self.next.fill(0);
        self.waiting = 0;
        self.last = None;
        if self.timed {
            for (region, &awake) in self.awake.iter().enumerate() {
                if awake == 1 && self.runs[region] == 0 {
                    self.next[region] = 1;
                    self.waiting += 1;
                }
            }
        }
    }

    /// Does this region sit the pass being done out?
    #[inline]
    fn idle(&self, region: usize) -> bool {
        self.timed && self.runs[region] == 0
    }

    /// Works out how many steps each region takes in this tick from the time bubbles at its
    /// middle, and returns the most any takes: 1 with no bubbles. At a rate `r`, tick `t`
    /// is worth `floor((t + 1) r) - floor(t r)` steps, which over any run of ticks comes to
    /// `r` a tick to within one step. It depends on the tick and the rate only, so it needs
    /// nothing kept, and a rewind or a replay takes the same steps.
    fn clock(&mut self, tick: u64, bubbles: &Bubbles, origin: Vec2) -> u8 {
        self.timed = !bubbles.is_empty();
        if !self.timed {
            return 1;
        }
        let (t, mut most) = (tick as f64, 0);
        for (region, steps) in self.steps.iter_mut().enumerate() {
            let (x0, y0) = ((region % self.across) * REGION, (region / self.across) * REGION);
            let middle = Vec2::new((x0 + (x0 + REGION).min(self.size.0)) as f32, (y0 + (y0 + REGION).min(self.size.1)) as f32) * 0.5;
            let rate = bubbles.rate_at(origin + middle) as f64;
            *steps = if rate == 1.0 { 1 } else { ((t + 1.0) * rate).floor() as i64 - (t * rate).floor() as i64 } as u8;
            most = most.max(*steps);
        }
        most
    }

    /// Before pass `pass` of a tick (0 first): the regions that take part are those with
    /// more steps in the tick than that.
    fn pass(&mut self, pass: u8) {
        if self.timed {
            for (runs, &steps) in self.runs.iter_mut().zip(&self.steps) {
                *runs = u8::from(steps > pass);
            }
        }
    }
}

/// Every logged change of a terrain pixel. Its one `push` is given a pixel's old and new
/// solidity, so a writer cannot log a change without the Fragment search hearing of a
/// solid pixel that went.
#[derive(Clone)]
struct Journal {
    entries: EditLog<[u8; 5]>,
    /// Fragment detection, while it is on. Off holds no memory.
    fragments: Option<Box<Fragments>>,
}

impl Journal {
    /// Notes that the pixel `at`, which is at (x, y), held `old` before it was changed,
    /// and that its solidity is `now`.
    #[inline]
    fn push(&mut self, at: usize, x: u32, y: u32, old: [u8; 5], now: u8) {
        self.entries.push(at as u32, old);
        if old[3] > LIQUID
            && now <= LIQUID
            && let Some(fragments) = &mut self.fragments
        {
            fragments.mark(x, y);
        }
    }

    /// The whole grid was written anew: nothing from before can be undone to, and nothing
    /// of it is marked for the Fragment search.
    fn forget(&mut self) {
        self.entries.forget();
        if let Some(fragments) = &mut self.fragments {
            fragments.forget();
        }
    }
}

/// Encapsulated pixel grid for `Terrain`.
#[derive(Clone)]
pub(super) struct PixelGrid {
    w: u32,
    h: u32,
    px: Vec<u8>,
    mat: Vec<u8>,
    regions: Regions,
    glow: RefCell<TerrainGlow>,
    walk_stale: RefCell<StaleBlocks>,
    dirty: Cell<Option<(u32, u32, u32, u32)>>,
    sky_dirty: Option<(u32, u32, u32)>,
    log: Journal,
    /// Working memory of a Fragment's landing (`land`). Empty until
    /// Fragment detection is turned on or a landing first moves something.
    landing: landing::Memory,
}

impl PixelGrid {
    pub(super) fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h * 4) as usize],
            mat: vec![0; (w * h) as usize],
            regions: Regions::new(w, h),
            glow: Default::default(),
            walk_stale: Default::default(),
            dirty: Cell::new(Some((0, 0, w, h))),
            sky_dirty: Some((0, w, 0)),
            log: Journal { entries: EditLog::new(0), fragments: None },
            landing: landing::Memory::default(),
        }
    }

    /// `World::copy_from` for the grid: everything but the logged edits.
    #[cfg(feature = "foresight")]
    pub(super) fn copy_from(&mut self, from: &PixelGrid) {
        let PixelGrid { w, h, px, mat, regions, glow, walk_stale, dirty, sky_dirty, log: Journal { entries: _, fragments }, landing } = from;
        (self.w, self.h) = (*w, *h);
        self.px.clone_from(px);
        self.mat.clone_from(mat);
        self.regions.clone_from(regions);
        self.glow.clone_from(glow);
        self.walk_stale.clone_from(walk_stale);
        self.dirty.set(dirty.get());
        self.sky_dirty = *sky_dirty;
        self.log.fragments.clone_from(fragments);
        self.landing.clone_from(landing);
    }

    #[inline]
    pub(super) fn width(&self) -> u32 {
        self.w
    }

    #[inline]
    pub(super) fn height(&self) -> u32 {
        self.h
    }

    #[inline]
    pub(super) fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// Pixel index `y * w + x`, or `None` outside the grid.
    #[inline]
    pub(super) fn index(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h)
            .then(|| (y as u32 * self.w + x as u32) as usize)
    }

    #[inline]
    pub(super) fn px(&self) -> &[u8] {
        &self.px
    }

    #[inline]
    pub(super) fn mat(&self) -> &[u8] {
        &self.mat
    }

    #[inline]
    pub(super) fn alpha(&self, at: usize) -> u8 {
        self.px[at * 4 + 3]
    }

    #[inline]
    pub(super) fn rgb(&self, at: usize) -> [u8; 3] {
        [self.px[at * 4], self.px[at * 4 + 1], self.px[at * 4 + 2]]
    }

    #[inline]
    pub(super) fn rgba(&self, at: usize) -> [u8; 4] {
        [self.px[at * 4], self.px[at * 4 + 1], self.px[at * 4 + 2], self.px[at * 4 + 3]]
    }

    #[inline]
    pub(super) fn material_id(&self, at: usize) -> u8 {
        self.mat[at]
    }

    #[inline]
    pub(super) fn material(&self, at: usize) -> Material {
        Material::from_number(self.mat[at])
    }

    #[inline]
    pub(super) fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        self.index(x, y).map(|i| self.rgba(i))
    }

    #[inline]
    pub(super) fn material_at(&self, x: i32, y: i32) -> Option<Material> {
        self.index(x, y).filter(|&i| self.px[i * 4 + 3] != 0).map(|i| Material::from_number(self.mat[i]))
    }

    #[inline]
    pub(super) fn is_solid_at(&self, x: i32, y: i32) -> bool {
        self.index(x, y).is_some_and(|i| self.px[i * 4 + 3] > LIQUID)
    }

    #[inline]
    pub(super) fn mat_row_contains(&self, y: usize, x0: usize, x1_inclusive: usize, mat_id: u8) -> bool {
        let row = y * self.w as usize;
        self.mat[row + x0..=row + x1_inclusive].contains(&mat_id)
    }

    pub(super) fn hash_into(&self, hash: &mut StateHash) {
        hash.write(&self.px);
        if self.regions.in_use() {
            hash.write(&self.mat);
        }
    }

    // --- Edit log & undo ---

    pub(super) fn keep_edits(&mut self, pixels: usize) {
        self.log.entries.resize(pixels);
    }

    pub(super) fn edit_mark(&self) -> u64 {
        self.log.entries.mark()
    }

    pub(super) fn can_undo_edits(&self, mark: u64) -> bool {
        self.log.entries.can_undo_to(mark)
    }

    /// Marks nothing for the Fragment search: what is marked belongs to the moment the
    /// terrain is taken back to, and an engine snapshot puts it back.
    pub(super) fn undo_edits(&mut self, mark: u64) -> bool {
        let (w, px, mat) = (self.w, &mut self.px, &mut self.mat);
        let mut area = DirtyArea::empty();
        let done = self.log.entries.undo_to(mark, |pixel, value| {
            let at = &mut px[pixel as usize * 4..][..4];
            let was = [at[0], at[1], at[2], at[3], mat[pixel as usize]];
            at.copy_from_slice(&value[..4]);
            mat[pixel as usize] = value[4];
            area.include((pixel % w) as usize, (pixel / w) as usize);
            was
        });
        if let Some((x0, y0, x1, y1)) = area.bounds() {
            self.mark(x0, y0, x1, y1);
            // What was put back may be in the air: it is looked at again.
            self.regions.wake(x0, y0, x1, y1);
        }
        done
    }

    // --- Trackers (dirty, sky_dirty, glow, walk_stale) ---

    fn mark(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        self.mark_changed(x0, y0, x1, y1);
        self.mark_sky(x0, x1, y0);
    }

    /// `mark` without the sky line.
    fn mark_changed(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        self.glow.get_mut().stale(x0, y0, x1, y1);
        self.walk_stale.get_mut().note(x0, y0, x1, y1);
        let dirty = self.dirty.get_mut();
        *dirty = Some(match *dirty {
            None => (x0, y0, x1, y1),
            Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
        });
    }

    /// For the sky line: which columns changed, x0 to x1 exclusive, and the highest row that did.
    fn mark_sky(&mut self, x0: u32, x1: u32, y0: u32) {
        self.sky_dirty = Some(match self.sky_dirty {
            None => (x0, x1, y0),
            Some((a, c, b)) => (a.min(x0), c.max(x1), b.min(y0)),
        });
    }

    pub(super) fn take_dirty(&self) -> Option<(u32, u32, u32, u32)> {
        self.dirty.take()
    }

    pub(super) fn take_sky_dirty(&mut self) -> Option<(u32, u32, u32)> {
        self.sky_dirty.take()
    }

    pub(super) fn read_glow(&self, origin: Vec2, table: &MaterialTable, at: Vec2, transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3], sum: &mut [f32; 3]) {
        self.glow.borrow_mut().refresh(self.w, self.h, &self.px, &self.mat, table);
        self.glow.borrow().read(at, origin, transmittance, sum);
    }

    pub(super) fn glow_cells_refreshed(&self) -> u64 {
        self.glow.borrow().cells_refreshed
    }

    pub(super) fn take_walk_stale(&self, f: impl FnMut(u32, u32)) {
        self.walk_stale.borrow_mut().take(f);
    }

    pub(super) fn start_walk_stale(&self) {
        self.walk_stale.borrow_mut().start(self.w, self.h);
    }

    pub(super) fn clear_walk_stale(&mut self) {
        *self.walk_stale.get_mut() = StaleBlocks::default();
    }

    // --- Region queries & control ---

    #[inline]
    pub(super) fn waiting_regions(&self) -> usize {
        self.regions.waiting
    }

    #[inline]
    pub(super) fn is_soaking(&self) -> bool {
        self.regions.soaking
    }

    #[inline]
    pub(super) fn is_growing(&self) -> bool {
        self.regions.growing
    }

    #[inline]
    pub(super) fn has_rising_gas(&self) -> bool {
        self.regions.rising_gas
    }

    #[inline]
    pub(super) fn seen_mask(&self) -> u64 {
        self.regions.seen
    }

    #[inline]
    pub(super) fn has_seen(&self, material: Material) -> bool {
        self.regions.seen & (1u64 << material.id()) != 0
    }

    #[inline]
    pub(super) fn mark_soaking(&mut self) {
        self.regions.soaking = true;
    }

    #[inline]
    pub(super) fn wake(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        self.regions.wake(x0, y0, x1, y1);
    }

    #[inline]
    pub(super) fn wake_all(&mut self) {
        self.regions.wake(0, 0, self.w, self.h);
    }

    #[inline]
    pub(super) fn clock_regions(&mut self, tick: u64, bubbles: &Bubbles, origin: Vec2) -> u8 {
        self.regions.clock(tick, bubbles, origin)
    }

    #[inline]
    pub(super) fn set_pass(&mut self, pass: u8) {
        self.regions.pass(pass);
    }

    #[inline]
    pub(super) fn active_runs(&self) -> Option<&[u8]> {
        self.regions.timed.then_some(&self.regions.runs[..])
    }

    #[inline]
    pub(super) fn region_idle(&self, region: usize) -> bool {
        self.regions.idle(region)
    }

    #[inline]
    pub(super) fn pixel_region_idle(&self, x: usize, y: usize) -> bool {
        self.regions.idle(y / REGION * self.regions.across + x / REGION)
    }

    #[inline]
    pub(super) fn begin_step(&mut self) {
        self.regions.begin();
    }

    #[inline]
    pub(super) fn region_dims(&self) -> (usize, usize) {
        (self.regions.across, self.regions.down)
    }

    #[inline]
    pub(super) fn row_has_awake(&self, region_row: usize) -> bool {
        let first = region_row * self.regions.across;
        self.regions.awake[first..first + self.regions.across].contains(&1)
    }

    #[inline]
    pub(super) fn init_row_found(&mut self, region_row: usize) {
        let first = region_row * self.regions.across;
        for region in 0..self.regions.across {
            self.regions.found[region] = u32::from(self.regions.awake[first + region] == 0 || self.regions.idle(first + region));
        }
    }

    #[inline]
    pub(super) fn region_active(&self, region_row: usize, region: usize) -> bool {
        let idx = region_row * self.regions.across + region;
        self.regions.awake[idx] != 0 && self.regions.holds[idx] != 0 && !self.regions.idle(idx)
    }

    #[inline]
    pub(super) fn note_region_found(&mut self, region: usize) {
        self.regions.found[region] += 1;
    }

    #[inline]
    pub(super) fn finish_row_found(&mut self, region_row: usize) {
        let first = region_row * self.regions.across;
        for region in 0..self.regions.across {
            if self.regions.found[region] == 0 {
                self.regions.holds[first + region] = 0;
            }
        }
    }

    #[inline]
    pub(super) fn wake_in_step(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, now: bool) {
        self.regions.wake_from(x0, y0, x1, y1, now);
    }

    #[inline]
    pub(super) fn wake_pixel_next(&mut self, x: usize, y: usize) {
        self.regions.wake_from(x as u32, y as u32, x as u32 + 1, y as u32 + 1, false);
    }

    // --- Pixel mutations (enforcing the 5-way invariant) ---

    /// Overwrites every pixel in the grid, resetting region tracking, invalidating all
    /// trackers, and clearing the edit log and what is marked for the Fragment search.
    pub(super) fn reset_with(&mut self, table: &MaterialTable, mut f: impl FnMut(u32, u32) -> ([u8; 4], Material)) {
        self.regions.clear();
        for y in 0..self.h {
            for x in 0..self.w {
                let i = (y * self.w + x) as usize;
                let (v, material) = f(x, y);
                self.px[i * 4..i * 4 + 4].copy_from_slice(&v);
                self.mat[i] = material.id();
                self.regions.note(material, table);
            }
        }
        self.mark(0, 0, self.w, self.h);
        // Not logged pixel by pixel: nothing from before can be undone to.
        self.log.forget();
        self.regions.reset();
    }

    #[cfg(feature = "save")]
    pub(super) fn edit_log_capacity(&self) -> usize {
        self.log.entries.capacity()
    }

    #[cfg(feature = "save")]
    pub(super) fn export_region_flags(&self) -> (bool, usize, bool, bool, bool, u64) {
        (self.regions.in_use, self.regions.reach, self.regions.rising_gas, self.regions.soaking, self.regions.growing, self.regions.seen)
    }

    /// Bulk-restores raw RGBA pixel and material byte arrays from a `WorldSave`, rebuilding
    /// region flags, invalidating all dirty/sky/glow/walk trackers, and resetting the edit log
    /// and what is marked for the Fragment search.
    #[cfg(feature = "save")]
    pub(super) fn restore_raw(
        &mut self,
        px: &[u8],
        mat: &[u8],
        table: &MaterialTable,
        flags: (bool, usize, bool, bool, bool, u64),
    ) {
        self.px.copy_from_slice(px);
        self.mat.copy_from_slice(mat);
        self.regions.clear();
        for (i, &m) in self.mat.iter().enumerate() {
            if self.px[i * 4 + 3] != 0 || m != 0 {
                self.regions.note(Material::from_number(m), table);
            }
        }
        let (in_use, reach, rising_gas, soaking, growing, seen) = flags;
        self.regions.in_use |= in_use;
        self.regions.reach = self.regions.reach.max(reach.max(1));
        self.regions.rising_gas |= rising_gas;
        self.regions.soaking |= soaking;
        self.regions.growing |= growing;
        self.regions.seen |= seen;
        self.mark(0, 0, self.w, self.h);
        self.log.forget();
        self.regions.reset();
    }

    /// Visits every pixel in a disc with its four bytes, material byte, local coordinates,
    /// and distance from `center`. Logs every modified pixel, notes newly introduced
    /// materials, marks the bounding box, and wakes touched regions.
    pub(super) fn edit_circle(
        &mut self,
        origin: Vec2,
        center: Vec2,
        radius: f32,
        table: &MaterialTable,
        mut f: impl FnMut(&mut [u8], &mut u8, i32, i32, f32),
    ) {
        let c = center - origin;
        let (x0, y0) = ((c.x - radius).floor() as i32, (c.y - radius).floor() as i32);
        let (x1, y1) = ((c.x + radius).ceil() as i32, (c.y + radius).ceil() as i32);
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(self.w as i32 - 1), y1.min(self.h as i32 - 1));
        if x0 > x1 || y0 > y1 {
            return;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = (Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - c).length();
                if d <= radius {
                    let at = (y as u32 * self.w + x as u32) as usize;
                    let i = at * 4;
                    let old = [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3], self.mat[at]];
                    f(&mut self.px[i..i + 4], &mut self.mat[at], x, y, d);
                    if self.px[i..i + 4] != old[..4] || self.mat[at] != old[4] {
                        self.log.push(at, x as u32, y as u32, old, self.px[i + 3]);
                        if self.px[i + 3] != 0 && (self.mat[at] != old[4] || old[3] == 0) {
                            self.regions.note(Material::from_number(self.mat[at]), table);
                        }
                    }
                }
            }
        }
        self.mark(x0 as u32, y0 as u32, x1 as u32 + 1, y1 as u32 + 1);
        // Whatever rested on what was changed may now fall.
        self.regions.wake(x0 as u32, y0 as u32, x1 as u32 + 1, y1 as u32 + 1);
    }

    /// Writes the pixel `at`, which is at (x, y), through the edit log.
    #[inline]
    fn put_logged(&mut self, at: usize, (x, y): (usize, usize), rgba: [u8; 4], material_id: u8) {
        self.log.push(at, x as u32, y as u32, [self.px[at * 4], self.px[at * 4 + 1], self.px[at * 4 + 2], self.px[at * 4 + 3], self.mat[at]], rgba[3]);
        self.px[at * 4..at * 4 + 4].copy_from_slice(&rgba);
        self.mat[at] = material_id;
    }

    /// Writes one pixel immediately through the edit log, notes its material, marks it
    /// dirty, and wakes its region.
    #[inline]
    pub(super) fn write_pixel(&mut self, at: usize, rgba: [u8; 4], material: Material, table: &MaterialTable) {
        let w = self.w as usize;
        let (x, y) = (at % w, at / w);
        self.put_logged(at, (x, y), rgba, material.id());
        self.regions.note(material, table);
        let (x, y) = (x as u32, y as u32);
        self.mark(x, y, x + 1, y + 1);
        self.regions.wake(x, y, x + 1, y + 1);
    }

    /// Writes one pixel through the edit log, notes its material, and marks it dirty
    /// without waking asleep regions (used by growth).
    #[inline]
    pub(super) fn write_pixel_quiet(&mut self, at: usize, rgba: [u8; 4], material: Material, table: &MaterialTable) {
        let w = self.w as usize;
        let (x, y) = (at % w, at / w);
        self.put_logged(at, (x, y), rgba, material.id());
        self.regions.note(material, table);
        let (x, y) = (x as u32, y as u32);
        self.mark(x, y, x + 1, y + 1);
    }

    /// Clears one pixel to empty space through the edit log, marks it dirty, and wakes
    /// its region.
    #[inline]
    pub(super) fn clear_pixel(&mut self, at: usize) {
        let w = self.w as usize;
        let (x, y) = (at % w, at / w);
        self.put_logged(at, (x, y), [0; 4], 0);
        let (x, y) = (x as u32, y as u32);
        self.mark(x, y, x + 1, y + 1);
        self.regions.wake(x, y, x + 1, y + 1);
    }

    /// Swaps two in-bounds pixels through the edit log, marking and waking their bounding box.
    #[inline]
    pub(super) fn swap_pixels(&mut self, a: (u32, u32), b: (u32, u32)) {
        let w = self.w as usize;
        let (ia, ib) = (a.1 as usize * w + a.0 as usize, b.1 as usize * w + b.0 as usize);
        // Each takes the other's solidity.
        for (at, (x, y), other) in [(ia, a, ib), (ib, b, ia)] {
            self.log.push(at, x, y, [self.px[at * 4], self.px[at * 4 + 1], self.px[at * 4 + 2], self.px[at * 4 + 3], self.mat[at]], self.px[other * 4 + 3]);
        }
        for byte in 0..4 {
            self.px.swap(ia * 4 + byte, ib * 4 + byte);
        }
        self.mat.swap(ia, ib);
        let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
        let (x1, y1) = (a.0.max(b.0) + 1, a.1.max(b.1) + 1);
        self.mark(x0, y0, x1, y1);
        self.regions.wake(x0, y0, x1, y1);
    }

    /// Inline inner-loop write: logs the previous pixel, writes `rgba`/`material`, notes
    /// the material and active hold flag, and expands `area` for a single deferred
    /// [`commit_area`](Self::commit_area) at step end.
    #[inline]
    pub(super) fn write_in_step(&mut self, at: usize, rgba: [u8; 4], material: Material, table: &MaterialTable, area: &mut DirtyArea) {
        let w = self.w as usize;
        let (x, y) = (at % w, at / w);
        if (self.px[at * 4 + 3] > LIQUID) != (rgba[3] > LIQUID) {
            area.include_solid(x, y);
        }
        self.put_logged(at, (x, y), rgba, material.id());
        self.regions.note(material, table);
        if material != Material::Rock {
            self.regions.holds[y / REGION * self.regions.across + x / REGION] = 1;
        }
        area.include(x, y);
    }

    /// Inline inner-loop clear: logs the previous pixel, clears to empty space, and expands
    /// `area` for a single deferred [`commit_area`](Self::commit_area).
    #[inline]
    pub(super) fn clear_in_step(&mut self, at: usize, area: &mut DirtyArea) {
        let w = self.w as usize;
        let (x, y) = (at % w, at / w);
        if self.px[at * 4 + 3] > LIQUID {
            area.include_solid(x, y);
        }
        self.put_logged(at, (x, y), [0; 4], 0);
        area.include(x, y);
    }

    /// Inline inner-loop swap: logs both pixels, swaps `px` and `mat`, marks destination
    /// holds, wakes the swapped bounding box for the current step, expands `area`, and
    /// returns destination `(to_x, to_y)`.
    #[inline]
    pub(super) fn swap_in_step(&mut self, from: usize, to: usize, area: &mut DirtyArea) -> (usize, usize) {
        let w = self.w as usize;
        let (fx, fy) = (from % w, from / w);
        let (tx, ty) = (to % w, to / w);
        if (self.px[from * 4 + 3] > LIQUID) != (self.px[to * 4 + 3] > LIQUID) {
            area.include_solid(fx, fy);
            area.include_solid(tx, ty);
        }
        // Each takes the other's solidity.
        self.log.push(from, fx as u32, fy as u32, [self.px[from * 4], self.px[from * 4 + 1], self.px[from * 4 + 2], self.px[from * 4 + 3], self.mat[from]], self.px[to * 4 + 3]);
        self.log.push(to, tx as u32, ty as u32, [self.px[to * 4], self.px[to * 4 + 1], self.px[to * 4 + 2], self.px[to * 4 + 3], self.mat[to]], self.px[from * 4 + 3]);
        for byte in 0..4 {
            self.px.swap(from * 4 + byte, to * 4 + byte);
        }
        self.mat.swap(from, to);
        self.regions.holds[ty / REGION * self.regions.across + tx / REGION] = 1;
        self.regions.wake_from(fx.min(tx) as u32, fy.min(ty) as u32, fx.max(tx) as u32 + 1, fy.max(ty) as u32 + 1, true);
        area.include_pair(fx, fy, tx, ty);
        (tx, ty)
    }

    /// Commits a deferred step bounding box to all invalidation trackers once.
    #[inline]
    pub(super) fn commit_area(&mut self, area: DirtyArea) {
        if let Some((x0, y0, x1, y1)) = area.bounds() {
            self.mark_changed(x0, y0, x1, y1);
        }
        let (x0, x1, y0) = area.solid;
        if x0 <= x1 {
            self.mark_sky(x0 as u32, x1 as u32 + 1, y0 as u32);
        }
    }

    // --- Fragments ---

    /// Turns Fragment detection on with these settings, which takes its memory now, or
    /// off, which frees it. Changing the settings of a detection that is on keeps what
    /// is marked.
    pub(super) fn set_fragments(&mut self, settings: Option<FragmentSettings>) {
        match (settings, &mut self.log.fragments) {
            (Some(settings), Some(fragments)) => fragments.set_settings(settings),
            (Some(settings), off) => {
                *off = Some(Fragments::new(settings, self.w, self.h));
                self.landing.reserve(self.w);
            }
            (None, on) => {
                *on = None;
                self.landing = landing::Memory::default();
            }
        }
    }

    #[cfg(feature = "rewind")]
    pub(super) fn save_fragments(&self, into: &mut FragmentsSnapshot) {
        match &self.log.fragments {
            Some(fragments) => fragments.save(into),
            None => into.clear(),
        }
    }

    /// Detection that is off has nothing to put back.
    #[cfg(feature = "rewind")]
    pub(super) fn restore_fragments(&mut self, from: &FragmentsSnapshot) {
        if let Some(fragments) = &mut self.log.fragments {
            fragments.restore(from);
        }
    }

    pub(super) fn hash_fragments(&self, hash: &mut StateHash) {
        if let Some(fragments) = &self.log.fragments {
            fragments.hash_into(hash);
        }
    }

    #[cfg(feature = "save")]
    pub(super) fn fragments_save(&self) -> Option<FragmentsSave> {
        self.log.fragments.as_ref().map(|fragments| fragments.to_save())
    }

    #[cfg(feature = "save")]
    pub(super) fn check_fragments_save(save: &FragmentsSave, w: u32, h: u32) -> Result<(), String> {
        Fragments::check_save(save, w, h)
    }

    /// Puts a checked save back, after `set_fragments` turned detection on.
    #[cfg(feature = "save")]
    pub(super) fn load_fragments(&mut self, save: &FragmentsSave) {
        if let Some(fragments) = &mut self.log.fragments {
            fragments.load_save(save);
        }
    }

    pub(super) fn fragments(&self) -> Option<FragmentSettings> {
        self.log.fragments.as_ref().map(|fragments| fragments.settings())
    }

    /// Pixels the Fragment searches of the last detection tick reached, and seeds it
    /// looked at. Nothing while detection is off.
    pub(super) fn fragment_work(&self) -> (u32, u32) {
        self.log.fragments.as_ref().map_or((0, 0), |fragments| fragments.work())
    }

    /// A blast carved a hole of `radius` round `center`, in terrain pixels, and throws what
    /// is at its edge at `speed` pixels a tick: a piece it cuts free starts away from it.
    #[inline]
    pub(super) fn note_blast(&mut self, center: Vec2, radius: f32, speed: f32) {
        if let Some(fragments) = &mut self.log.fragments {
            fragments.note_blast(center, radius, speed);
        }
    }

    /// One tick of Fragment detection (`Terrain::break_off`): `origin` is the world position
    /// of the grid's top-left corner, and `whole_origin` the world pixel a piece at its
    /// pixel (0, 0) is said to be at.
    pub(super) fn break_off(
        &mut self,
        table: &MaterialTable,
        origin: Vec2,
        whole_origin: IVec2,
        layer: u8,
        tile_solid: Option<&dyn Fn(Vec2) -> bool>,
        mut take: impl FnMut(&Piece<'_>) -> bool,
    ) {
        if !self.log.fragments.as_mut().is_some_and(|fragments| fragments.begin_tick()) {
            return;
        }
        while let Some(found) = self.next_piece(table, origin, tile_solid) {
            if found == Found::Free && self.piece(whole_origin, layer).is_some_and(|piece| take(&piece)) {
                self.lift_piece();
            } else {
                self.crumble_piece(table);
            }
        }
        if let Some(fragments) = &mut self.log.fragments {
            fragments.end_tick();
        }
    }

    fn next_piece(&mut self, table: &MaterialTable, origin: Vec2, tile_solid: Option<&dyn Fn(Vec2) -> bool>) -> Option<Found> {
        let PixelGrid { w, h, px, mat, log, .. } = self;
        log.fragments.as_mut()?.next_piece(View { w: *w, h: *h, px, mat }, table, origin, tile_solid)
    }

    /// The free piece `next_piece` found last.
    fn piece(&self, whole_origin: IVec2, layer: u8) -> Option<Piece<'_>> {
        let (pixels, span) = self.log.fragments.as_ref()?.piece();
        Some(Piece::new(View { w: self.w, h: self.h, px: &self.px, mat: &self.mat }, pixels, span, whole_origin, layer))
    }

    /// Clears the free piece found last through the edit log, as one removal, marks its
    /// box dirty and wakes it. It marks nothing for the Fragment search: a free piece is
    /// all of what is connected, so taking it out frees nothing else.
    fn lift_piece(&mut self) {
        let PixelGrid { px, mat, log: Journal { entries, fragments }, .. } = self;
        let Some((pixels, span)) = fragments.as_ref().map(|fragments| fragments.piece()) else { return };
        for &at in pixels {
            let at = at as usize;
            entries.push(at as u32, [px[at * 4], px[at * 4 + 1], px[at * 4 + 2], px[at * 4 + 3], mat[at]]);
            px[at * 4..at * 4 + 4].fill(0);
            mat[at] = 0;
        }
        self.mark(span.x0, span.y0, span.x1 + 1, span.y1 + 1);
        self.regions.wake(span.x0, span.y0, span.x1 + 1, span.y1 + 1);
    }

    /// Crumbles the free piece found last: each pixel of it that stays where it is becomes
    /// sand, which keeps its colour and falls in the next step. A powder or a flame in it
    /// is left as it is. Nothing is marked for the Fragment search: every pixel stays solid.
    fn crumble_piece(&mut self, table: &MaterialTable) {
        let PixelGrid { px, mat, log: Journal { entries, fragments }, .. } = self;
        let Some((pixels, span)) = fragments.as_ref().map(|fragments| fragments.piece()) else { return };
        let mut crumbled = false;
        for &at in pixels {
            let at = at as usize;
            if table.kind_of(Material::from_number(mat[at])) == STATIC {
                entries.push(at as u32, [px[at * 4], px[at * 4 + 1], px[at * 4 + 2], px[at * 4 + 3], mat[at]]);
                mat[at] = Material::Sand.id();
                crumbled = true;
            }
        }
        if !crumbled {
            return;
        }
        self.regions.note(Material::Sand, table);
        self.mark(span.x0, span.y0, span.x1 + 1, span.y1 + 1);
        self.regions.wake(span.x0, span.y0, span.x1 + 1, span.y1 + 1);
    }

    #[cfg(test)]
    pub(super) fn fragments_at_rest(&self) -> bool {
        self.log.fragments.as_ref().is_none_or(|fragments| fragments.at_rest())
    }
}
