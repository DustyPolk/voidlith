//! Paths over the walk map (SPEC.md section 15.6): a search from one point
//! to another, and flow fields that lead many chasers to one target.
//!
//! Both read only the walk map, which is a function of the world (15.6), and work in whole
//! numbers, so the same world gives the same path on every machine and in every replay. A
//! flow field is kept between readings, but only as a memo: it is used again only while its
//! target stays in the same cell and nothing in its reach was worked out again since it was
//! made, so what a reading returns never depends on what came before it.
//!
//! A step to a neighbouring cell costs 100 straight and 141 across a corner, times what the
//! cell stepped into costs the kind (1, or its liquid cost where its box holds a liquid).

use std::cell::{Cell, Ref, RefCell};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use glam::Vec2;

use super::walk::{DIRECTIONS, WalkMap};

/// The most waypoints a path holds. A longer path keeps its first ones and is not complete.
pub const MAX_WAYPOINTS: usize = 64;
/// The most cells a search looks at before it gives up and finds no path.
pub const MAX_SEARCH_CELLS: usize = 65_536;
/// How far a flow field reaches from its target, in cells each way: 64, 256 pixels.
pub const FLOW_RADIUS: i32 = 64;
/// The most flow fields kept at once.
pub const MAX_FLOWS: usize = 4;

/// A step's length, straight and across a corner, in hundredths of a cell.
const STEP: [u32; 2] = [100, 141];
/// No parent: the cell the search started from, or one not reached.
const NONE: u8 = 0xff;

/// A path: up to `MAX_WAYPOINTS` points, the first the next one to head for, in fixed storage.
#[derive(Copy, Clone)]
pub struct Path {
    points: [Vec2; MAX_WAYPOINTS],
    len: u8,
    complete: bool,
    cost: f32,
}

impl PartialEq for Path {
    fn eq(&self, other: &Path) -> bool {
        (self.points(), self.complete, self.cost) == (other.points(), other.complete, other.cost)
    }
}

impl std::fmt::Debug for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Path").field("points", &self.points()).field("complete", &self.complete).field("cost", &self.cost).finish()
    }
}

impl Path {
    /// Its waypoints in order: where an actor of the kind stands at each turn, the last the
    /// goal's cell (when complete). The start's cell is left out, unless the kind did not
    /// fit at the start and the search began in a cell beside it.
    pub fn points(&self) -> &[Vec2] {
        &self.points[..self.len as usize]
    }

    /// Whether the last waypoint is the goal. A path with more than `MAX_WAYPOINTS` turns
    /// keeps its first ones: follow it, then find the rest.
    pub fn complete(&self) -> bool {
        self.complete
    }

    /// What the whole path costs, in cells: a straight step 1, a step across a corner 1.41,
    /// each times what the cell stepped into costs the kind.
    pub fn cost(&self) -> f32 {
        self.cost
    }

    /// The velocity that takes an actor at `pos` toward waypoint `next` at `speed` pixels a
    /// tick: one that lands on the waypoint when it is less than a step away, moving `next`
    /// on past it, so the actor turns on each waypoint. `None` once it stands on the last.
    pub fn steer(&self, next: &mut usize, pos: Vec2, speed: f32) -> Option<Vec2> {
        while let Some(&p) = self.points().get(*next) {
            let d = p - pos;
            let len = d.length();
            if len > speed {
                return Some(d / len * speed);
            }
            *next += 1;
            if len > 1e-4 {
                return Some(d);
            }
        }
        None
    }
}

/// What a search works with, kept between searches so that one allocates nothing once the
/// first has sized it.
#[derive(Default)]
struct Search {
    /// Per cell: the cost to reach it, valid where `seen` is this search's mark.
    cost: Vec<u32>,
    /// Per cell: the way, in `DIRECTIONS`, from its parent to it.
    from: Vec<u8>,
    seen: Vec<u32>,
    mark: u32,
    open: BinaryHeap<Reverse<u64>>,
    cells: Vec<(i32, i32)>,
}

clone_in_place!(Search { cost, from, seen, mark, open, cells });

impl Search {
    /// Makes room for `n` cells and a fresh mark.
    fn start(&mut self, n: usize) {
        if self.seen.len() != n {
            self.cost.clear();
            self.cost.resize(n, 0);
            self.from.clear();
            self.from.resize(n, NONE);
            self.seen.clear();
            self.seen.resize(n, 0);
            self.mark = 0;
        }
        self.mark = self.mark.wrapping_add(1);
        if self.mark == 0 {
            self.seen.fill(0);
            self.mark = 1;
        }
        self.open.clear();
    }
}

/// One flow field: for each cell within `FLOW_RADIUS` of its target, the way to the next cell
/// on a cheapest path to it.
#[derive(Default)]
struct Field {
    kind: usize,
    target: (i32, i32),
    /// The walk map's version, origin and size when it was made.
    version: u64,
    map: (Vec2, (u32, u32)),
    /// Its cells: x0, y0, x1, y1 (exclusive), within the map.
    window: (i32, i32, i32, i32),
    /// Per cell of the window: the cost to the target, `u32::MAX` where it is not reached.
    cost: Vec<u32>,
    /// Per cell of the window: the way to the next cell, `NONE` at the target and where
    /// it is not reached.
    next: Vec<u8>,
    made: bool,
}

clone_in_place!(Field { kind, target, version, map, window, cost, next, made });

impl Field {
    fn at(&self, cx: i32, cy: i32) -> Option<usize> {
        let (x0, y0, x1, y1) = self.window;
        (cx >= x0 && cy >= y0 && cx < x1 && cy < y1).then(|| ((cy - y0) * (x1 - x0) + cx - x0) as usize)
    }
}

/// The paths' memory, beside the walk map in World.
#[derive(Default)]
pub(crate) struct PathStore {
    search: RefCell<Search>,
    fields: [RefCell<Field>; MAX_FLOWS],
    /// Per field: when it was last used, to choose which to make anew.
    used: [Cell<u64>; MAX_FLOWS],
    clock: Cell<u64>,
    searches: Cell<u64>,
    refreshes: Cell<u64>,
    cells: Cell<u64>,
}

clone_in_place!(PathStore { search, fields, used, clock, searches, refreshes, cells });

/// The paths over the walk map, from `World::paths`. It holds the map up to date for as
/// long as it is kept.
pub struct Paths<'a> {
    map: Ref<'a, WalkMap>,
    store: &'a PathStore,
}

/// What a step costs a kind, in hundredths of a cell: straight and across a corner into a
/// dry cell, then the same into one where its box holds a liquid.
#[derive(Copy, Clone)]
struct Steps([u32; 4]);

impl Steps {
    fn of(m: &WalkMap, kind: usize) -> Steps {
        let wet = m.kinds().nth(kind).map_or(1.0, |k| if k.liquid_cost.is_finite() { k.liquid_cost } else { 1.0 });
        let c = |step: u32, cell: f32| (step as f32 * cell).round().clamp(1.0, 1e9) as u32;
        Steps([STEP[0], STEP[1], c(STEP[0], wet), c(STEP[1], wet)])
    }

    /// A step the way `dir` into a cell whose kind flags are `flags`.
    fn cost(&self, dir: usize, flags: u8) -> u32 {
        self.0[(dir & 1) | (flags as usize & 2)]
    }
}

impl<'a> Paths<'a> {
    pub(crate) fn new(map: Ref<'a, WalkMap>, store: &'a PathStore) -> Paths<'a> {
        Paths { map, store }
    }

    /// The walk map the paths are found on.
    pub fn walk_map(&self) -> &WalkMap {
        &self.map
    }

    /// How many searches `find` has made, and how many flow fields `toward` has made anew,
    /// since the walk map was turned on.
    pub fn counts(&self) -> (u64, u64) {
        (self.store.searches.get(), self.store.refreshes.get())
    }

    /// How many cells `find` has looked at and `toward` has put in new flow fields, since
    /// the walk map was turned on: the work the paths have done.
    pub fn cells(&self) -> u64 {
        self.store.cells.get()
    }

    /// The cell an actor of the kind at `pos` is in for the paths: the cell whose point is
    /// nearest, or, if the kind does not fit there, the nearest of the eight round it where
    /// it fits, the first in reading order among the nearest.
    pub fn cell_of(&self, kind: usize, pos: Vec2) -> Option<(i32, i32)> {
        let m = &*self.map;
        let (cx, cy) = m.cell_at(kind, pos);
        if m.fits(kind, cx, cy) {
            return Some((cx, cy));
        }
        let mut best: Option<((i32, i32), f32)> = None;
        for y in cy - 1..=cy + 1 {
            for x in cx - 1..=cx + 1 {
                if m.fits(kind, x, y) {
                    let d = m.point(kind, x, y).distance_squared(pos);
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some(((x, y), d));
                    }
                }
            }
        }
        best.map(|(c, _)| c)
    }

    /// A cheapest path for an actor of the kind from `from` to `to`, or `None`: the kind
    /// fits at neither, no way joins them, or the search looked at `MAX_SEARCH_CELLS` cells
    /// without reaching it. Its waypoints are where the path turns, so it runs straight or
    /// across corners between them, along the walk map's links.
    pub fn find(&self, kind: usize, from: Vec2, to: Vec2) -> Option<Path> {
        let m = &*self.map;
        let (start, goal) = (self.cell_of(kind, from)?, self.cell_of(kind, to)?);
        self.store.searches.set(self.store.searches.get() + 1);
        let (cols, rows) = m.size();
        let mut s = self.store.search.borrow_mut();
        s.start((cols * rows) as usize);
        let index = |(x, y): (i32, i32)| (y as u32 * cols + x as u32) as usize;
        let (fit, links) = m.kind_cells(kind)?;
        let steps = Steps::of(m, kind);
        // The cheapest a step costs a kind, for a guess that never overestimates.
        let (straight, diagonal) = (steps.0[0].min(steps.0[2]), steps.0[1].min(steps.0[3]));
        let guess = |(x, y): (i32, i32)| {
            let (dx, dy) = ((x - goal.0).unsigned_abs(), (y - goal.1).unsigned_abs());
            let (lo, hi) = (dx.min(dy), dx.max(dy));
            lo * diagonal + (hi - lo) * straight
        };
        let key = |f: u32, i: usize| Reverse(((f as u64) << 32) | i as u64);
        let mark = s.mark;
        let i0 = index(start);
        (s.cost[i0], s.from[i0], s.seen[i0]) = (0, NONE, mark);
        s.open.push(key(guess(start), i0));
        let mut looked = 0;
        let mut found = false;
        let offsets = DIRECTIONS.map(|(dx, dy)| dy as isize * cols as isize + dx as isize);
        while let Some(Reverse(k)) = s.open.pop() {
            let i = (k & 0xffff_ffff) as usize;
            let (x, y) = ((i as u32 % cols) as i32, (i as u32 / cols) as i32);
            let g = s.cost[i];
            if (k >> 32) as u32 != g + guess((x, y)) {
                continue;
            }
            if (x, y) == goal {
                found = true;
                break;
            }
            looked += 1;
            if looked > MAX_SEARCH_CELLS {
                break;
            }
            let mut out = links[i];
            while out != 0 {
                let d = out.trailing_zeros() as usize;
                out &= out - 1;
                let j = (i as isize + offsets[d]) as usize;
                let c = g + steps.cost(d, fit[j]);
                if s.seen[j] != mark || c < s.cost[j] {
                    (s.cost[j], s.from[j], s.seen[j]) = (c, d as u8, mark);
                    let (dx, dy) = DIRECTIONS[d];
                    s.open.push(key(c + guess((x + dx, y + dy)), j));
                }
            }
        }
        self.store.cells.set(self.store.cells.get() + looked as u64);
        if !found {
            return None;
        }
        // Back from the goal to the start, keeping the cells where the way turns.
        let mut cells = std::mem::take(&mut s.cells);
        cells.clear();
        let mut at = goal;
        let mut last = NONE;
        while at != start {
            let d = s.from[index(at)];
            if d != last {
                cells.push(at);
                last = d;
            }
            let (dx, dy) = DIRECTIONS[d as usize];
            at = (at.0 - dx, at.1 - dy);
        }
        // An actor the kind does not fit where it is goes first to the cell it was moved to;
        // so does one already in the goal's cell.
        if start != m.cell_at(kind, from) || start == goal {
            cells.push(start);
        }
        let mut path = Path { points: [Vec2::ZERO; MAX_WAYPOINTS], len: 0, complete: cells.len() <= MAX_WAYPOINTS, cost: s.cost[index(goal)] as f32 / 100.0 };
        for (n, &(x, y)) in cells.iter().rev().take(MAX_WAYPOINTS).enumerate() {
            path.points[n] = m.point(kind, x, y);
            path.len += 1;
        }
        s.cells = cells;
        Some(path)
    }

    /// A flow field toward `target` for actors of the kind, reaching `FLOW_RADIUS` cells
    /// round it: `Flow::next` then leads any number of them there. It is kept, and used
    /// again while the target stays in the same cell and nothing within its reach changed;
    /// otherwise it is made anew. `None` if the kind does not fit at the target, or if all
    /// `MAX_FLOWS` fields are held by `Flow`s still alive.
    pub fn toward(&self, kind: usize, target: Vec2) -> Option<Flow<'_>> {
        let m = &*self.map;
        let goal = self.cell_of(kind, target)?;
        let st = self.store;
        st.clock.set(st.clock.get() + 1);
        let shape = (m.origin(), m.size());
        // One already made for this target, and still true to the world.
        for (slot, cell) in st.fields.iter().enumerate() {
            let Ok(f) = cell.try_borrow() else { continue };
            if f.made && f.kind == kind && f.target == goal && f.map == shape && !m.changed_since(f.version, f.window) {
                st.used[slot].set(st.clock.get());
                return Some(Flow { map: m, field: f, kind });
            }
        }
        // Otherwise the field used longest ago that no `Flow` holds.
        let slot = (0..MAX_FLOWS).filter(|&i| st.fields[i].try_borrow_mut().is_ok()).min_by_key(|&i| st.used[i].get())?;
        {
            let mut f = st.fields[slot].borrow_mut();
            let mut s = st.search.borrow_mut();
            make_field(&mut f, &mut s.open, m, kind, goal);
            st.cells.set(st.cells.get() + f.cost.len() as u64);
        }
        st.used[slot].set(st.clock.get());
        st.refreshes.set(st.refreshes.get() + 1);
        Some(Flow { map: m, field: st.fields[slot].borrow(), kind })
    }
}

/// Makes a flow field toward the cell `goal` from the walk map: a search outward from the
/// goal over the kind's links, within `FLOW_RADIUS`.
fn make_field(f: &mut Field, open: &mut BinaryHeap<Reverse<u64>>, m: &WalkMap, kind: usize, goal: (i32, i32)) {
    let (cols, rows) = m.size();
    let window = ((goal.0 - FLOW_RADIUS).max(0), (goal.1 - FLOW_RADIUS).max(0), (goal.0 + FLOW_RADIUS + 1).min(cols as i32), (goal.1 + FLOW_RADIUS + 1).min(rows as i32));
    (f.kind, f.target, f.version, f.map, f.window, f.made) = (kind, goal, m.version(), (m.origin(), m.size()), window, true);
    let n = ((window.2 - window.0) * (window.3 - window.1)) as usize;
    f.cost.clear();
    f.cost.resize(n, u32::MAX);
    f.next.clear();
    f.next.resize(n, NONE);
    let w = window.2 - window.0;
    let Some((fit, links)) = m.kind_cells(kind) else { return };
    let steps = Steps::of(m, kind);
    open.clear();
    let g = f.at(goal.0, goal.1).unwrap();
    f.cost[g] = 0;
    open.push(Reverse(g as u64));
    while let Some(Reverse(k)) = open.pop() {
        let i = (k & 0xffff_ffff) as usize;
        let c = (k >> 32) as u32;
        if c != f.cost[i] {
            continue;
        }
        let (x, y) = (window.0 + i as i32 % w, window.1 + i as i32 / w);
        // A neighbour comes here by the way back from it; links go both ways, and the step
        // costs what this cell costs to step into.
        let cell = (y as u32 * cols + x as u32) as usize;
        let mut out = links[cell];
        while out != 0 {
            let d = out.trailing_zeros() as usize;
            out &= out - 1;
            let (dx, dy) = DIRECTIONS[d];
            let Some(j) = f.at(x + dx, y + dy) else { continue };
            let nc = c + steps.cost(d, fit[cell]);
            if nc < f.cost[j] {
                f.cost[j] = nc;
                f.next[j] = ((d + 4) % 8) as u8;
                open.push(Reverse(((nc as u64) << 32) | j as u64));
            }
        }
    }
}

/// A flow field toward one target, from `Paths::toward`.
pub struct Flow<'a> {
    map: &'a WalkMap,
    field: Ref<'a, Field>,
    kind: usize,
}

impl Flow<'_> {
    /// The cell of the target.
    pub fn target(&self) -> (i32, i32) {
        self.field.target
    }

    /// The cell the field leads an actor at `pos` from: the nearest cell to it that the field
    /// reaches, among its own and the eight round it, the cheapest of those.
    fn start_cell(&self, pos: Vec2) -> Option<usize> {
        let f = &*self.field;
        let (cx, cy) = self.map.cell_at(self.kind, pos);
        if let Some(i) = f.at(cx, cy).filter(|&i| f.cost[i] != u32::MAX) {
            return Some(i);
        }
        let mut best: Option<(usize, u32)> = None;
        for (dx, dy) in DIRECTIONS {
            if let Some(i) = f.at(cx + dx, cy + dy)
                && f.cost[i] != u32::MAX
                && best.is_none_or(|(_, c)| f.cost[i] < c)
            {
                best = Some((i, f.cost[i]));
            }
        }
        best.map(|(i, _)| i)
    }

    fn cell(&self, i: usize) -> (i32, i32) {
        let (x0, y0, x1, _) = self.field.window;
        (x0 + i as i32 % (x1 - x0), y0 + i as i32 / (x1 - x0))
    }

    /// Where an actor of the kind at `pos` heads next: the point of the next cell on a
    /// cheapest way to the target, or the target's when it is there. `None` when the
    /// field does not reach it.
    pub fn next(&self, pos: Vec2) -> Option<Vec2> {
        let i = self.start_cell(pos)?;
        let (mut x, mut y) = self.cell(i);
        let d = self.field.next[i];
        if d != NONE {
            let (dx, dy) = DIRECTIONS[d as usize];
            (x, y) = (x + dx, y + dy);
        }
        Some(self.map.point(self.kind, x, y))
    }

    /// The velocity that takes an actor at `pos` toward the target at `speed` pixels a
    /// tick, landing on the next cell's point when it is less than a step away. Zero when
    /// the field does not reach it or it stands on the target.
    pub fn steer(&self, pos: Vec2, speed: f32) -> Vec2 {
        let Some(p) = self.next(pos) else { return Vec2::ZERO };
        let d = p - pos;
        if d.length() <= speed { d } else { d / d.length() * speed }
    }

    /// What the way from `pos` to the target costs, in cells, as `Path::cost`; `None` when
    /// the field does not reach it.
    pub fn cost(&self, pos: Vec2) -> Option<f32> {
        self.start_cell(pos).map(|i| self.field.cost[i] as f32 / 100.0)
    }
}
