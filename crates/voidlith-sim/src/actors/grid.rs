use super::{ActorId, Actors};
use glam::Vec2;

/// Side of a cell in pixels.
const CELL: f64 = 32.0;
const MAX_SIDE_CELLS: i64 = 128;
const MAX_CELL: f64 = (1u64 << 40) as f64;
/// Actors moved after the build that the grid tests one by one before the scan answers.
const MOVED_LIMIT: usize = 256;
/// Queries on one version of the rows that the scan answers before the grid is built. A build
/// costs about as much as this many scans, so a tick with a few queries builds nothing.
const BUILD_AFTER: u32 = 4;

const NOT_IN_GRID: u32 = u32::MAX;
const DEAD: u32 = u32::MAX - 1;

/// Where the grid reads the actors' centres and learns which actors a script moved.
pub trait Rows {
    /// Changes whenever the rows are rewritten wholesale.
    fn version(&self) -> u64;
    fn center(&self, slot: usize) -> Vec2;
    fn start_listing_moves(&self);
    fn moves(&self) -> Moves;
    /// The slot of the `i`th move.
    fn moved_slot(&self, i: usize) -> usize;
}

/// The moves scripts listed since `Rows::start_listing_moves`.
pub enum Moves {
    Listed(usize),
    TooMany,
}

fn cell(v: f64) -> i64 {
    (v / CELL).floor().clamp(-MAX_CELL, MAX_CELL) as i64
}

fn densest_span(cells: &mut [i64]) -> (i64, i64) {
    cells.sort_unstable();
    let (mut most, mut start, mut end) = (0, 0, 0);
    for (i, &lo) in cells.iter().enumerate() {
        while end < cells.len() && cells[end] - lo < MAX_SIDE_CELLS {
            end += 1;
        }
        if end - i > most {
            (most, start) = (end - i, lo);
        }
    }
    (start, start + MAX_SIDE_CELLS - 1)
}

#[derive(Default)]
pub struct ActorGrid {
    off: bool,
    version: Option<u64>,
    seen: (u64, u32),
    origin: (i64, i64),
    dims: (i64, i64),
    starts: Vec<u32>,
    entries: Vec<u32>,
    border: Vec<u32>,
    centers: Vec<Vec2>,
    cell_of: Vec<u32>,
    spans: Vec<i64>,
    moved: Vec<u32>,
    is_moved: Vec<bool>,
    all_moved: bool,
    consumed: usize,
    high_water: usize,
    builds: u64,
    answers: u64,
}

impl ActorGrid {
    pub fn set_on(&mut self, on: bool) {
        self.off = !on;
    }

    pub fn builds(&self) -> u64 {
        self.builds
    }

    pub fn answers(&self) -> u64 {
        self.answers
    }

    pub fn cells(&self) -> usize {
        (self.dims.0 * self.dims.1) as usize
    }

    pub fn border_len(&self) -> usize {
        self.border.len()
    }

    /// Notes that the actor in `slot` moved or was spawned after the build of `version`.
    pub fn note_moved(&mut self, slot: usize, version: u64) {
        if self.version != Some(version) || self.all_moved || slot >= self.is_moved.len() || self.is_moved[slot] {
            return;
        }
        if self.moved.len() == MOVED_LIMIT {
            self.all_moved = true;
            return;
        }
        self.is_moved[slot] = true;
        self.moved.push(slot as u32);
    }

    /// The nearest actor carrying any of `tags` within `radius` of `from`, as `Actors::nearest`
    /// finds it among the actors as `rows` has them. `None` when the scan has to answer.
    pub fn nearest(&mut self, actors: &Actors, rows: &impl Rows, from: Vec2, tags: u32, radius: f32, exclude: Option<ActorId>) -> Option<Option<ActorId>> {
        if self.off || !from.is_finite() || !radius.is_finite() || radius < 0.0 {
            return None;
        }
        let version = rows.version();
        if self.version == Some(version) {
            self.absorb(rows);
        } else {
            if self.seen.0 != version {
                self.seen = (version, 0);
            }
            if self.seen.1 < BUILD_AFTER {
                self.seen.1 += 1;
                return None;
            }
            self.build(actors, rows, version);
        }
        if self.all_moved {
            return None;
        }

        let mut best: Option<(f32, usize)> = None;
        let mut consider = |slot: usize, center: Vec2| {
            let Some(slot_ref) = actors.slots.get(slot) else { return };
            let Some(actor) = slot_ref.actor.as_ref() else { return };
            let id = ActorId { index: slot as u32, generation: slot_ref.generation };
            if actor.tags & tags == 0 || Some(id) == exclude {
                return;
            }
            let d = center.distance(from);
            if d <= radius && best.is_none_or(|(b, s)| d < b || (d == b && slot < s)) {
                best = Some((d, slot));
            }
        };

        let reach = radius as f64 * (1.0 + 1e-6) + 1e-3;
        let (cx0, cx1) = self.cell_range(from.x as f64, reach, self.origin.0, self.dims.0);
        let (cy0, cy1) = self.cell_range(from.y as f64, reach, self.origin.1, self.dims.1);
        for cy in cy0..=cy1 {
            for cx in cx0..=cx1 {
                let cell = (cy * self.dims.0 + cx) as usize;
                for &slot in &self.entries[self.starts[cell] as usize..self.starts[cell + 1] as usize] {
                    if !self.is_moved[slot as usize] {
                        consider(slot as usize, self.centers[slot as usize]);
                    }
                }
            }
        }
        for &slot in &self.border {
            if !self.is_moved[slot as usize] {
                consider(slot as usize, self.centers[slot as usize]);
            }
        }
        for &slot in &self.moved {
            consider(slot as usize, rows.center(slot as usize));
        }
        for slot in self.high_water..actors.high_water {
            consider(slot, rows.center(slot));
        }
        self.answers += 1;
        Some(best.map(|(_, slot)| ActorId { index: slot as u32, generation: actors.slots[slot].generation }))
    }

    /// The cells along one axis a circle of `reach` round `at` can touch, as an inclusive
    /// range that is empty (`1..=0`) when it misses the box.
    fn cell_range(&self, at: f64, reach: f64, origin: i64, dims: i64) -> (i64, i64) {
        let lo = (cell(at - reach) - origin).max(0);
        let hi = (cell(at + reach) - origin).min(dims - 1);
        if lo > hi { (1, 0) } else { (lo, hi) }
    }

    fn absorb(&mut self, rows: &impl Rows) {
        match rows.moves() {
            Moves::TooMany => self.all_moved = true,
            Moves::Listed(n) => {
                for i in self.consumed..n {
                    self.note_moved(rows.moved_slot(i), self.version.unwrap_or(0));
                }
                self.consumed = self.consumed.max(n);
            }
        }
    }

    fn cell_xy(&self, slot: usize) -> Option<(i64, i64)> {
        let c = self.centers[slot];
        (self.cell_of[slot] != DEAD && c.is_finite()).then(|| (cell(c.x as f64), cell(c.y as f64)))
    }

    fn bounds(&self, high_water: usize, within: ((i64, i64), (i64, i64))) -> Option<((i64, i64), (i64, i64))> {
        let ((x0, y0), (x1, y1)) = within;
        let (mut lo, mut hi) = ((i64::MAX, i64::MAX), (i64::MIN, i64::MIN));
        for (x, y) in (0..high_water).filter_map(|slot| self.cell_xy(slot)) {
            if (x0..=x1).contains(&x) && (y0..=y1).contains(&y) {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
        }
        (lo.0 <= hi.0).then_some((lo, hi))
    }

    fn densest(&mut self, high_water: usize, axis: fn((i64, i64)) -> i64) -> (i64, i64) {
        self.spans.clear();
        for slot in 0..high_water {
            if let Some(at) = self.cell_xy(slot) {
                self.spans.push(axis(at));
            }
        }
        densest_span(&mut self.spans)
    }

    fn place_box(&mut self, high_water: usize) {
        let everywhere = ((i64::MIN, i64::MIN), (i64::MAX, i64::MAX));
        let mut found = self.bounds(high_water, everywhere);
        if let Some((mut lo, mut hi)) = found {
            let (wide_x, wide_y) = (hi.0 - lo.0 >= MAX_SIDE_CELLS, hi.1 - lo.1 >= MAX_SIDE_CELLS);
            if wide_x {
                (lo.0, hi.0) = self.densest(high_water, |(x, _)| x);
            }
            if wide_y {
                (lo.1, hi.1) = self.densest(high_water, |(_, y)| y);
            }
            if wide_x || wide_y {
                found = self.bounds(high_water, (lo, hi));
            }
        }
        (self.origin, self.dims) = match found {
            Some((lo, hi)) => (lo, (hi.0 - lo.0 + 1, hi.1 - lo.1 + 1)),
            None => ((0, 0), (0, 0)),
        };
    }

    /// A counting sort of the living actors' centres into cells. Every vector only grows, so a
    /// steady game allocates nothing here.
    fn build(&mut self, actors: &Actors, rows: &impl Rows, version: u64) {
        let capacity = actors.slots.len();
        if self.centers.len() < capacity {
            self.centers.resize(capacity, Vec2::ZERO);
            self.cell_of.resize(capacity, DEAD);
            self.is_moved.resize(capacity, false);
            self.spans.reserve(capacity);
        }
        if self.all_moved {
            self.is_moved.fill(false);
        } else {
            for &slot in &self.moved {
                self.is_moved[slot as usize] = false;
            }
        }
        self.moved.clear();
        self.all_moved = false;
        self.builds += 1;
        self.version = Some(version);
        rows.start_listing_moves();
        self.consumed = 0;
        let high_water = actors.high_water;
        self.high_water = high_water;

        for slot in 0..high_water {
            if actors.slots[slot].actor.is_none() {
                self.cell_of[slot] = DEAD;
                continue;
            }
            self.centers[slot] = rows.center(slot);
            self.cell_of[slot] = NOT_IN_GRID;
        }
        self.place_box(high_water);

        let cells = self.cells();
        self.starts.clear();
        self.starts.resize(cells + 1, 0);
        self.border.clear();
        let mut placed = 0usize;
        for slot in 0..high_water {
            if self.cell_of[slot] == DEAD {
                continue;
            }
            let center = self.centers[slot];
            let cell = if center.is_finite() {
                let cx = cell(center.x as f64) - self.origin.0;
                let cy = cell(center.y as f64) - self.origin.1;
                (cx >= 0 && cx < self.dims.0 && cy >= 0 && cy < self.dims.1).then(|| (cy * self.dims.0 + cx) as usize)
            } else {
                None
            };
            match cell {
                Some(cell) => {
                    self.cell_of[slot] = cell as u32;
                    self.starts[cell + 1] += 1;
                    placed += 1;
                }
                None => self.border.push(slot as u32),
            }
        }
        for cell in 0..cells {
            self.starts[cell + 1] += self.starts[cell];
        }
        self.entries.clear();
        self.entries.resize(placed, 0);
        for slot in 0..high_water {
            let cell = self.cell_of[slot];
            if cell < DEAD {
                let at = &mut self.starts[cell as usize];
                self.entries[*at as usize] = slot as u32;
                *at += 1;
            }
        }
        for cell in (1..=cells).rev() {
            self.starts[cell] = self.starts[cell - 1];
        }
        if cells > 0 {
            self.starts[0] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::Actor;
    use std::cell::RefCell;

    struct Fixed {
        centers: RefCell<Vec<Vec2>>,
        moves: RefCell<Vec<usize>>,
    }

    impl Rows for Fixed {
        fn version(&self) -> u64 {
            1
        }
        fn center(&self, slot: usize) -> Vec2 {
            self.centers.borrow()[slot]
        }
        fn start_listing_moves(&self) {
            self.moves.borrow_mut().clear();
        }
        fn moves(&self) -> Moves {
            Moves::Listed(self.moves.borrow().len())
        }
        fn moved_slot(&self, i: usize) -> usize {
            self.moves.borrow()[i]
        }
    }

    fn world(points: &[(f32, f32)]) -> (Actors, Fixed) {
        let mut actors = Actors::new(points.len().max(1));
        let tag = actors.tag("t");
        for &(x, y) in points {
            actors.spawn(Actor { tags: tag, height: 0.0, ..Actor::at(Vec2::new(x, y)) }).unwrap();
        }
        let centers = points.iter().map(|&(x, y)| Vec2::new(x, y)).collect();
        (actors, Fixed { centers: RefCell::new(centers), moves: RefCell::new(Vec::new()) })
    }

    fn scan(actors: &Actors, rows: &Fixed, from: Vec2, radius: f32) -> Option<ActorId> {
        let mut best: Option<(ActorId, f32)> = None;
        for (id, _) in actors.iter() {
            let d = rows.center(id.index()).distance(from);
            if d <= radius && best.is_none_or(|(_, b)| d < b) {
                best = Some((id, d));
            }
        }
        best.map(|(id, _)| id)
    }

    fn ask(grid: &mut ActorGrid, actors: &Actors, rows: &Fixed, from: Vec2, radius: f32) -> Option<ActorId> {
        for _ in 0..=BUILD_AFTER {
            let answer = grid.nearest(actors, rows, from, 1, radius, None);
            if let Some(answer) = answer {
                return answer;
            }
        }
        panic!("the grid never answered");
    }

    #[test]
    fn the_counting_sort_puts_each_actor_in_the_cell_of_its_centre() {
        let (actors, rows) = world(&[(5.0, 5.0), (40.0, 5.0), (6.0, 6.0), (-33.0, 70.0)]);
        let mut grid = ActorGrid::default();
        grid.build(&actors, &rows, 1);
        assert_eq!(grid.origin, (-2, 0));
        assert_eq!(grid.dims, (4, 3));
        let cell = |x: i64, y: i64| (y * grid.dims.0 + x - grid.origin.0) as usize;
        let members = |c: usize| grid.entries[grid.starts[c] as usize..grid.starts[c + 1] as usize].to_vec();
        assert_eq!(members(cell(0, 0)), vec![0, 2]);
        assert_eq!(members(cell(1, 0)), vec![1]);
        assert_eq!(members(cell(-2, 2)), vec![3]);
        assert_eq!(grid.entries.len(), 4);
        assert!(grid.border.is_empty());
    }

    #[test]
    fn a_query_reaches_the_cells_its_circle_touches_and_no_others() {
        let (actors, rows) = world(&[(100.0, 100.0), (131.0, 100.0), (400.0, 400.0)]);
        let mut grid = ActorGrid::default();
        grid.build(&actors, &rows, 1);
        let (x0, x1) = grid.cell_range(100.0, 31.0, grid.origin.0, grid.dims.0);
        assert_eq!((x0, x1), (0, 1), "the circle spans x 69 to 131, cells 2 to 4, and the box starts at cell 3");
        assert_eq!(grid.cell_range(-1000.0, 5.0, grid.origin.0, grid.dims.0), (1, 0), "a circle off the box touches no cell");
        let (_, far) = grid.cell_range(1e9, 1e9, grid.origin.0, grid.dims.0);
        assert_eq!(far, grid.dims.0 - 1, "a huge circle is clamped to the box");
    }

    #[test]
    fn a_far_actor_goes_to_the_border_and_the_box_keeps_its_size() {
        let mut points: Vec<(f32, f32)> = (0..50).map(|i| (i as f32 * 3.0, i as f32)).collect();
        points.push((100_000.0, -100_000.0));
        let (actors, rows) = world(&points);
        let mut grid = ActorGrid::default();
        grid.build(&actors, &rows, 1);
        assert_eq!(grid.border, vec![50]);
        assert!(grid.cells() <= 128 * 128, "{} cells", grid.cells());
        let far = Vec2::new(100_000.0, -100_000.0);
        assert_eq!(ask(&mut grid, &actors, &rows, far, 5.0).map(|id| id.index()), Some(50));
    }

    #[test]
    fn an_actor_at_any_finite_place_is_found_as_the_scan_finds_it() {
        for far in [1e21, -1e21, 1e30, f32::MAX, -f32::MAX] {
            let (actors, rows) = world(&[(5.0, 5.0), (far, 1.0), (40.0, 5.0), (far, far), (-far, far)]);
            let mut grid = ActorGrid::default();
            for (from, radius) in [((5.0, 5.0), 100.0), ((far, 1.0), 10.0), ((far, far), 1.0), ((0.0, 0.0), f32::MAX)] {
                let from = Vec2::new(from.0, from.1);
                assert_eq!(ask(&mut grid, &actors, &rows, from, radius), scan(&actors, &rows, from, radius), "far {far}, from {from}, radius {radius}");
            }
        }
    }

    #[test]
    fn far_actors_leave_the_box_where_the_crowd_is() {
        let crowd: Vec<(f32, f32)> = (0..300).map(|i| ((i % 30) as f32 * 9.0, (i / 30) as f32 * 7.0)).collect();
        let (actors, rows) = world(&crowd);
        let mut alone = ActorGrid::default();
        alone.build(&actors, &rows, 1);
        let one: &[(f32, f32)] = &[(100_000.0, -100_000.0)];
        let five: &[(f32, f32)] = &[(1e21, 0.0), (-5e4, 3e5), (f32::MAX, -f32::MAX), (100.0, 1e6), (-1e30, 1e30)];
        for far in [one, five] {
            let mut points = crowd.clone();
            points.extend_from_slice(far);
            let (actors, rows) = world(&points);
            let mut grid = ActorGrid::default();
            grid.build(&actors, &rows, 1);
            assert_eq!((grid.origin, grid.dims), (alone.origin, alone.dims), "{} far actors moved or widened the box", far.len());
            assert_eq!(grid.border.len(), far.len());
        }
    }

    #[test]
    fn answers_equal_the_scan_and_ties_go_to_the_lowest_slot() {
        let points: Vec<(f32, f32)> = (0..300).map(|i| (((i * 7919) % 500) as f32, ((i * 104729) % 300) as f32)).collect();
        let (actors, rows) = world(&points);
        let mut grid = ActorGrid::default();
        for i in 0..400 {
            let from = Vec2::new(((i * 31) % 520) as f32 - 10.0, ((i * 17) % 320) as f32 - 10.0);
            let radius = [0.0, 3.0, 40.0, 1e7][i % 4];
            assert_eq!(ask(&mut grid, &actors, &rows, from, radius), scan(&actors, &rows, from, radius), "query {i}");
        }
        let (actors, rows) = world(&[(10.0, 10.0), (30.0, 10.0), (10.0, 10.0)]);
        let mut grid = ActorGrid::default();
        assert_eq!(ask(&mut grid, &actors, &rows, Vec2::new(20.0, 10.0), 50.0).map(|id| id.index()), Some(0));
    }

    #[test]
    fn a_moved_actor_is_tested_where_it_is_now() {
        let (actors, rows) = world(&[(10.0, 10.0), (900.0, 900.0)]);
        let mut grid = ActorGrid::default();
        assert_eq!(ask(&mut grid, &actors, &rows, Vec2::new(10.0, 10.0), 20.0).map(|id| id.index()), Some(0));
        rows.centers.borrow_mut()[1] = Vec2::new(12.0, 10.0);
        rows.centers.borrow_mut()[0] = Vec2::new(-500.0, 10.0);
        rows.moves.borrow_mut().extend([1, 0]);
        assert_eq!(ask(&mut grid, &actors, &rows, Vec2::new(10.0, 10.0), 20.0).map(|id| id.index()), Some(1));
        assert_eq!(grid.builds(), 1);
    }
}
