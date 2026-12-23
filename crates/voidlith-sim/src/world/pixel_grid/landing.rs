//! A Fragment that lands (SPEC.md section 13.1): its pixels are written back into the
//! terrain, and what lies in them is moved out of the way first and not written over. That
//! is the liquid it sank through, which flowed on round it because the materials do not see
//! a Fragment in flight, and any grain of sand that fell into it on the way.
//!
//! Each such pixel goes to an empty pixel, found by looking along columns of the terrain.
//! In a column the look goes up from above the Fragment's highest pixel there, then down
//! from below its lowest, past anything loose (liquid, gas, powder) and no further than
//! the first thing firm. The pixel's own column is tried first: a pool's liquid comes out
//! on top of the pool, over the Fragment. When that column has no room, the columns
//! outward from the middle of the Fragment are tried, right before left, as far to each
//! side as the row of the Fragment's lowest pixels is not walled off. Each such pixel goes
//! one column further out than the one before, and once both sides are walled off the
//! columns that had room take one more each, nearest first, and so on: the liquid comes
//! out a row at a time over the pool beside the Fragment, not up one column.
//!
//! Every column keeps where its look has got to, so each pixel of the terrain is looked at
//! once in a landing however many pixels are moved, and the same pixels move to the same
//! places on every replay.

use super::{DirtyArea, PixelGrid};
use crate::world::materials::{LIQUID, Material, MaterialTable, POWDER};
use glam::{IVec2, UVec2};

/// One column of the terrain during a landing: the next row to look at for an empty
/// pixel, going up and going down. A row outside the terrain means that way is closed.
#[derive(Copy, Clone)]
struct Column {
    up: i32,
    down: i32,
}

impl Column {
    /// A column no pixel of the Fragment was seen in yet.
    const UNSEEN: Column = Column { up: -1, down: i32::MIN };
}

/// The working memory of a landing, kept from one landing to the next so that a landing
/// allocates nothing.
#[derive(Default)]
pub(super) struct Memory {
    /// One entry a column of the terrain.
    columns: Vec<Column>,
    /// What `Spill::beside` holds.
    beside: Vec<i32>,
}

impl Clone for Memory {
    fn clone(&self) -> Self {
        let mut copy = Memory::default();
        copy.clone_from(self);
        copy
    }

    /// Into the memory this one already has, with as much room as `from` took and not only
    /// what it holds: a copy of the world lands without allocating, as the world does, and
    /// copying again allocates nothing.
    fn clone_from(&mut self, from: &Self) {
        self.columns.clone_from(&from.columns);
        self.beside.clone_from(&from.beside);
        self.columns.reserve_exact(from.columns.capacity() - from.columns.len());
        self.beside.reserve_exact(from.beside.capacity() - from.beside.len());
    }
}

impl Memory {
    /// Takes the memory for a terrain `w` columns wide.
    pub(super) fn reserve(&mut self, w: u32) {
        self.columns.reserve_exact(w as usize);
        self.beside.reserve_exact(w as usize);
    }
}

/// What a pixel is to one that is pushed past it.
enum Way {
    Empty,
    /// Liquid, gas or powder: the pushed pixel goes on past it.
    Loose,
    /// Anything that stays where it is: nothing is pushed past it.
    Firm,
}

/// The columns beside a Fragment's own that take what its own have no room for, in the
/// order they are tried: the middle column of the Fragment, then one further out at a
/// time, right before left, a pixel to each; then round the columns that had room, in
/// the same order. A column that has no room is not come back to.
struct Spill {
    middle: i32,
    /// The Fragment's leftmost and rightmost columns and its lowest row.
    span: (i32, i32),
    lowest: i32,
    /// How many columns the look outward has reached.
    tried: u32,
    /// Whether a wall or the terrain's edge ended the look to the right and to the left.
    ended: [bool; 2],
    /// The columns that had room, in the order the look outward reached them.
    beside: Vec<i32>,
    /// Which of `beside` takes the next pixel once the look outward has ended.
    round: usize,
}

impl PixelGrid {
    /// Writes the pixels of a Fragment whose box has its top-left corner at `corner`, in
    /// the grid's pixels: each with its four bytes and its material, at its place in that
    /// box, top row first. A pixel outside the grid is left out. What a written pixel
    /// held is moved to an empty pixel first; only where the columns have none is it
    /// written over. Everything goes through the edit log. Returns how many pixels of
    /// the Fragment were written.
    pub(in crate::world) fn land(&mut self, corner: IVec2, pixels: impl Iterator<Item = (UVec2, [u8; 4], Material)> + Clone, table: &MaterialTable) -> u32 {
        let (w, h) = (self.w as i32, self.h as i32);
        let placed = pixels.filter_map(move |(offset, rgba, material)| {
            let at = corner + offset.as_ivec2();
            (at.x >= 0 && at.y >= 0 && at.x < w && at.y < h).then_some((at, rgba, material))
        });
        let mut area = DirtyArea::empty();
        if placed.clone().any(|(at, ..)| self.px[self.cell(at) * 4 + 3] != 0) {
            self.make_room(placed.clone().map(|(at, ..)| at), table, &mut area);
        }
        let mut written = 0;
        for (at, rgba, material) in placed {
            self.write_in_step(self.cell(at), rgba, material, table, &mut area);
            written += 1;
        }
        if let Some((x0, y0, x1, y1)) = area.bounds() {
            self.commit_area(area);
            // What was written may burn, flow or fall again.
            self.wake(x0, y0, x1, y1);
        }
        written
    }

    fn cell(&self, at: IVec2) -> usize {
        at.y as usize * self.w as usize + at.x as usize
    }

    /// Moves what lies in `targets`, the pixels a Fragment is about to be written to, to
    /// empty pixels that are not among them.
    fn make_room(&mut self, targets: impl Iterator<Item = IVec2> + Clone, table: &MaterialTable, area: &mut DirtyArea) {
        let Memory { mut columns, mut beside } = std::mem::take(&mut self.landing);
        columns.clear();
        beside.clear();
        columns.resize(self.w as usize, Column::UNSEEN);
        let (mut left, mut right, mut lowest) = (i32::MAX, i32::MIN, 0);
        for at in targets.clone() {
            let column = &mut columns[at.x as usize];
            // The rows come top first, so the first pixel seen in a column is its highest.
            debug_assert!(column.down <= at.y, "the pixels of a landing come top row first");
            if column.down == Column::UNSEEN.down {
                column.up = at.y - 1;
            }
            column.down = at.y + 1;
            (left, right, lowest) = (left.min(at.x), right.max(at.x), lowest.max(at.y));
        }
        for column in columns.iter_mut().filter(|column| column.down == Column::UNSEEN.down) {
            *column = Column { up: lowest, down: lowest + 1 };
        }
        let mut spill = Spill { middle: (left + right) / 2, span: (left, right), lowest, tried: 0, ended: [false; 2], beside, round: 0 };
        for at in targets {
            let from = self.cell(at);
            if self.px[from * 4 + 3] == 0 {
                continue;
            }
            let room = self.room_in(&mut columns[at.x as usize], at.x, table).or_else(|| self.room_beside(&mut spill, &mut columns, table));
            if let Some(to) = room {
                self.write_in_step(to, self.rgba(from), self.material(from), table, area);
            }
        }
        self.landing = Memory { columns, beside: spill.beside };
    }

    /// The next empty pixel of column `x`, up first and then down, or `None` once both
    /// ways are closed.
    fn room_in(&self, column: &mut Column, x: i32, table: &MaterialTable) -> Option<usize> {
        while column.up >= 0 {
            let at = self.cell(IVec2::new(x, column.up));
            column.up -= 1;
            match self.way(at, table) {
                Way::Empty => return Some(at),
                Way::Loose => {}
                Way::Firm => column.up = -1,
            }
        }
        while column.down < self.h as i32 {
            let at = self.cell(IVec2::new(x, column.down));
            column.down += 1;
            match self.way(at, table) {
                Way::Empty => return Some(at),
                Way::Loose => {}
                Way::Firm => column.down = self.h as i32,
            }
        }
        None
    }

    /// The next empty pixel of the columns that take what a pixel's own column has no
    /// room for, or `None` once there is none to either side.
    fn room_beside(&self, spill: &mut Spill, columns: &mut [Column], table: &MaterialTable) -> Option<usize> {
        while spill.ended != [true; 2] {
            let (out, side) = ((spill.tried as i32 + 1) / 2, (spill.tried % 2 == 0) as usize);
            let x = if side == 0 { spill.middle + out } else { spill.middle - out };
            spill.tried += 1;
            if spill.ended[side] {
                continue;
            }
            let outside = x < spill.span.0 || x > spill.span.1;
            if x < 0 || x >= self.w as i32 || (outside && matches!(self.way(self.cell(IVec2::new(x, spill.lowest)), table), Way::Firm)) {
                spill.ended[side] = true;
            } else if let Some(at) = self.room_in(&mut columns[x as usize], x, table) {
                spill.beside.push(x);
                return Some(at);
            }
        }
        while !spill.beside.is_empty() {
            let i = spill.round % spill.beside.len();
            let x = spill.beside[i];
            if let Some(at) = self.room_in(&mut columns[x as usize], x, table) {
                spill.round = i + 1;
                return Some(at);
            }
            spill.beside.remove(i);
            spill.round = i;
        }
        None
    }

    fn way(&self, at: usize, table: &MaterialTable) -> Way {
        match self.px[at * 4 + 3] {
            0 => Way::Empty,
            LIQUID => Way::Loose,
            _ if table.kind_of(Material::from_number(self.mat[at])) == POWDER => Way::Loose,
            _ => Way::Firm,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::world::materials::Material;
    use crate::world::terrain::Terrain;
    use glam::{IVec2, UVec2, Vec2};

    /// A terrain drawn as text, a row a line: `.` empty, `#` rock, `~` water, `:` sand.
    fn terrain(rows: &[&str]) -> Terrain {
        let mut t = Terrain::new(rows[0].len() as u32, rows.len() as u32, Vec2::ZERO, 3);
        t.generate_materials(|x, y| {
            let material = match rows[y as usize].as_bytes()[x as usize] {
                b'#' => Material::Rock,
                b'~' => Material::Water,
                b':' => Material::Sand,
                _ => return None,
            };
            Some(([40, 40, 40, 255], material))
        });
        t
    }

    /// The terrain as `terrain` takes it, with `W` for wood.
    fn drawn(t: &Terrain) -> Vec<String> {
        let (w, h) = t.size();
        let letter = |x, y| match t.material_at(x, y) {
            None => '.',
            Some(Material::Rock) => '#',
            Some(Material::Water) => '~',
            Some(Material::Sand) => ':',
            Some(_) => 'W',
        };
        (0..h as i32).map(|y| (0..w as i32).map(|x| letter(x, y)).collect()).collect()
    }

    /// Lands a Fragment of wood on these pixels, which are given top row first.
    fn land(t: &mut Terrain, pixels: &[(u32, u32)]) -> u32 {
        t.stamp(IVec2::ZERO, pixels.iter().map(|&(x, y)| (UVec2::new(x, y), [90, 60, 30, 255], Material::Wood)))
    }

    #[test]
    fn what_a_landing_covers_goes_up_its_column_past_liquid_and_powder_to_the_first_empty_pixels() {
        let mut t = terrain(&["...", "...", ".:.", ".~.", ".~.", ".~.", "###"]);
        assert_eq!(land(&mut t, &[(1, 4), (1, 5)]), 2);
        assert_eq!(drawn(&t), [".~.", ".~.", ".:.", ".~.", ".W.", ".W.", "###"]);
    }

    #[test]
    fn under_something_firm_it_goes_down_the_column_instead() {
        let mut t = terrain(&[".#.", ".~.", ".~.", "...", "###"]);
        land(&mut t, &[(1, 1)]);
        assert_eq!(drawn(&t), [".#.", ".W.", ".~.", ".~.", "###"]);
    }

    #[test]
    fn with_its_own_column_closed_it_goes_to_the_columns_beside_and_is_lost_only_when_they_are_full() {
        let mut t = terrain(&["#####", ".~~~.", "#####"]);
        land(&mut t, &[(1, 1), (2, 1), (3, 1)]);
        assert_eq!(drawn(&t), ["#####", "~WWW~", "#####"], "two of the three had room beside");
    }

    #[test]
    fn under_a_wall_what_it_covers_spreads_over_the_pool_beside_a_row_at_a_time_and_does_not_climb_the_wall() {
        // A wall over the left of a pool, and a Fragment landing under it.
        let mut t = terrain(&["####........", "####........", "####........", "####........", "#~~~~~~~~~~#", "#~~~~~~~~~~#", "#~~~~~~~~~~#", "############"]);
        let water = |t: &Terrain| drawn(t).concat().matches('~').count();
        let before = water(&t);
        land(&mut t, &[(1, 4), (2, 4), (3, 4), (1, 5), (2, 5), (3, 5), (1, 6), (2, 6), (3, 6)]);
        assert_eq!(water(&t), before, "no water is lost");
        // Seven columns of the pool lie beside it, so the nine pixels it covered make one
        // row over all seven and two more in the columns nearest to it.
        assert_eq!(drawn(&t), ["####........", "####........", "####~~......", "####~~~~~~~.", "#WWW~~~~~~~#", "#WWW~~~~~~~#", "#WWW~~~~~~~#", "############"]);
    }

    #[test]
    fn it_does_not_go_past_a_wall_beside_the_fragment() {
        let mut t = terrain(&["#######", ".#~~~#.", "#######"]);
        land(&mut t, &[(2, 1), (3, 1), (4, 1)]);
        assert_eq!(drawn(&t), ["#######", ".#WWW#.", "#######"]);
    }

    #[test]
    fn a_landing_on_empty_pixels_moves_nothing() {
        let mut t = terrain(&["...", ".~.", "###"]);
        land(&mut t, &[(0, 1), (2, 1)]);
        assert_eq!(drawn(&t), ["...", "W~W", "###"]);
    }
}
