//! Deterministic zero-allocation CPU Fog of War explored bitset (ADR-0003).
//!
//! `FogMap` stores permanently explored world cells in a fixed `128 × 128` inline bitset
//! (`[u64; 256]` = 2,048 bytes). It is plain `Copy` data so it can be snapshotted directly into
//! `Rewind`, hashed bit-exactly via `FogMap::hash_into`, queried on the CPU via
//! `FogMap::is_explored` and `FogMap::explored_ratio`, updated with CPU line-of-sight raycasts
//! against `World`, and expanded into an `R8Unorm` texture buffer via `FogMap::write_r8` with zero
//! heap allocations and no GPU readback (rules R4, R7).

use crate::sim::StateHash;
#[cfg(feature = "sim-world")]
use crate::world::World;
use glam::Vec2;

/// Width and height of a `FogMap` grid in cells (`128 × 128 = 16,384` cells = 2,048 bytes).
pub const FOG_MAP_SIZE: usize = 128;

const FOG_MAP_CELLS: usize = FOG_MAP_SIZE * FOG_MAP_SIZE;
const FOG_MAP_WORDS: usize = FOG_MAP_CELLS / 64;
const DEFAULT_CELL_SIZE: f32 = 8.0;
const MIN_CELL_SIZE: f32 = 1.0;

const _: () = assert!(FOG_MAP_CELLS == FOG_MAP_WORDS * 64);
const _: () = assert!(FOG_MAP_WORDS == 256);

/// Deterministic, fixed-capacity, `Copy` CPU Fog of War explored memory (`128 × 128` cells).
///
/// Each cell `(cx, cy)` covers world coordinates `[origin.x + cx * cell_size, origin.x + (cx + 1) * cell_size)`
/// by `[origin.y + cy * cell_size, origin.y + (cy + 1) * cell_size)`.
///
/// `generation` increments only when at least one cell bit changes so GPU upload passes can skip
/// redundant uploads on static frames. `generation` is intentionally excluded from `PartialEq` and
/// `FogMap::hash_into` so identical explored states compare and hash identically regardless of
/// mutation history.
#[derive(Copy, Clone, Debug)]
pub struct FogMap {
    origin: Vec2,
    cell_size: f32,
    bits: [u64; FOG_MAP_WORDS],
    explored_count: u32,
    generation: u64,
}

const _: () = assert!(std::mem::size_of::<FogMap>() <= 2080);

impl Default for FogMap {
    fn default() -> Self {
        FogMap::new(Vec2::ZERO, DEFAULT_CELL_SIZE)
    }
}

impl PartialEq for FogMap {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin && self.cell_size == other.cell_size && self.explored_count == other.explored_count && self.bits == other.bits
    }
}

impl FogMap {
    /// Creates an empty `FogMap` anchored at world-space top-left `origin` with world pixels per
    /// cell `cell_size`.
    ///
    /// Non-finite `origin` is sanitized to `Vec2::ZERO`. Non-finite or non-positive `cell_size`
    /// defaults to `8.0`; positive values below `1.0` are clamped to `1.0`.
    pub fn new(origin: Vec2, cell_size: f32) -> FogMap {
        let origin = if origin.is_finite() {
            Vec2::new(if origin.x == 0.0 { 0.0 } else { origin.x }, if origin.y == 0.0 { 0.0 } else { origin.y })
        } else {
            Vec2::ZERO
        };
        let cell_size = if !cell_size.is_finite() || cell_size <= 0.0 {
            DEFAULT_CELL_SIZE
        } else {
            cell_size.max(MIN_CELL_SIZE)
        };
        FogMap {
            origin,
            cell_size,
            bits: [0u64; FOG_MAP_WORDS],
            explored_count: 0,
            generation: 1,
        }
    }

    /// World-space top-left origin of cell `(0, 0)`.
    #[inline]
    pub fn origin(&self) -> Vec2 {
        self.origin
    }

    /// World-space side length of one cell in pixels (always finite and `>= 1.0`).
    #[inline]
    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    /// Monotonic mutation counter for dirty-tracking GPU uploads. Increments only when cell bits
    /// actually change; excluded from `PartialEq` and `FogMap::hash_into`.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of explored cells (`0..=16_384`).
    #[inline]
    pub fn explored_count(&self) -> u32 {
        self.explored_count
    }

    /// Fraction of the `128 × 128` grid that has been explored (`0.0..=1.0`).
    #[inline]
    pub fn explored_ratio(&self) -> f32 {
        self.explored_count as f32 / FOG_MAP_CELLS as f32
    }

    /// Clears all explored bits back to unexplored. Increments `generation` only if at least one
    /// cell was previously explored.
    pub fn clear(&mut self) {
        if self.explored_count > 0 {
            self.bits.fill(0);
            self.explored_count = 0;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Marks every cell in the `128 × 128` grid as explored. Increments `generation` only if the
    /// map was not already completely explored.
    pub fn reveal_all(&mut self) {
        if (self.explored_count as usize) < FOG_MAP_CELLS {
            self.bits.fill(u64::MAX);
            self.explored_count = FOG_MAP_CELLS as u32;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Returns whether the cell containing `world_pos` is marked explored. Returns `false` for
    /// non-finite or out-of-bounds positions.
    #[inline]
    pub fn is_explored(&self, world_pos: Vec2) -> bool {
        let Some((cx, cy)) = self.world_to_cell(world_pos) else {
            return false;
        };
        self.is_cell_explored(cx, cy)
    }

    /// Marks every in-bounds cell whose center lies within `radius` of `center` as explored.
    /// Non-finite inputs or `radius <= 0.0` are ignored.
    pub fn reveal_circle(&mut self, center: Vec2, radius: f32) {
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return;
        }
        let Some((x0, x1, y0, y1)) = self.cell_bounds(center, radius) else {
            return;
        };
        let r2 = radius * radius;
        let mut changed = false;
        for cy in y0..=y1 {
            let cell_y = self.origin.y + (cy as f32 + 0.5) * self.cell_size;
            let dy = cell_y - center.y;
            let dy2 = dy * dy;
            if dy2 > r2 {
                continue;
            }
            for cx in x0..=x1 {
                let cell_x = self.origin.x + (cx as f32 + 0.5) * self.cell_size;
                let dx = cell_x - center.x;
                if dx * dx + dy2 <= r2 {
                    changed |= self.mark_cell(cx, cy);
                }
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Marks every in-bounds cell whose center lies within `radius` of `origin` and is visible from
    /// `origin` through `world`.
    ///
    /// Open cells require an unobstructed line of sight (`World::clear_between`). Solid wall cells
    /// are also marked explored when at least one face oriented toward `origin` has clear line of
    /// sight, so walls framing an explored room remain visible in explored memory while cells behind
    /// the wall stay unexplored. Non-finite inputs or `radius <= 0.0` are ignored.
    #[cfg(feature = "sim-world")]
    pub fn reveal_los(&mut self, world: &World, origin: Vec2, radius: f32) {
        if !origin.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return;
        }
        let Some((x0, x1, y0, y1)) = self.cell_bounds(origin, radius) else {
            return;
        };
        let r2 = radius * radius;
        let mut changed = false;
        for cy in y0..=y1 {
            let cell_y = self.origin.y + (cy as f32 + 0.5) * self.cell_size;
            let dy = cell_y - origin.y;
            let dy2 = dy * dy;
            if dy2 > r2 {
                continue;
            }
            for cx in x0..=x1 {
                if self.is_cell_explored(cx, cy) {
                    continue;
                }
                let cell_x = self.origin.x + (cx as f32 + 0.5) * self.cell_size;
                let dx = cell_x - origin.x;
                if dx * dx + dy2 > r2 {
                    continue;
                }
                if self.cell_visible(world, origin, cx, cy, Vec2::new(cell_x, cell_y)) {
                    changed |= self.mark_cell(cx, cy);
                }
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Like `FogMap::reveal_los`, restricted to cells whose center lies within `half_angle` radians
    /// of `dir`.
    ///
    /// If `half_angle >= std::f32::consts::PI`, delegates to `FogMap::reveal_los`. Non-finite
    /// inputs, `radius <= 0.0`, `half_angle <= 0.0`, or a zero-length `dir` are ignored.
    #[cfg(feature = "sim-world")]
    pub fn reveal_cone_los(&mut self, world: &World, origin: Vec2, radius: f32, dir: Vec2, half_angle: f32) {
        if !origin.is_finite() || !radius.is_finite() || !dir.is_finite() || !half_angle.is_finite() || radius <= 0.0 || half_angle <= 0.0 {
            return;
        }
        if half_angle >= std::f32::consts::PI {
            self.reveal_los(world, origin, radius);
            return;
        }
        let Some(dir_norm) = dir.try_normalize() else {
            return;
        };
        let Some((x0, x1, y0, y1)) = self.cell_bounds(origin, radius) else {
            return;
        };
        let r2 = radius * radius;
        let cos_half = half_angle.cos();
        let mut changed = false;
        for cy in y0..=y1 {
            let cell_y = self.origin.y + (cy as f32 + 0.5) * self.cell_size;
            let dy = cell_y - origin.y;
            let dy2 = dy * dy;
            if dy2 > r2 {
                continue;
            }
            for cx in x0..=x1 {
                if self.is_cell_explored(cx, cy) {
                    continue;
                }
                let cell_x = self.origin.x + (cx as f32 + 0.5) * self.cell_size;
                let dx = cell_x - origin.x;
                let d2 = dx * dx + dy2;
                if d2 > r2 {
                    continue;
                }
                let delta = Vec2::new(dx, dy);
                if delta.dot(dir_norm) < d2.sqrt() * cos_half {
                    continue;
                }
                if self.cell_visible(world, origin, cx, cy, Vec2::new(cell_x, cell_y)) {
                    changed |= self.mark_cell(cx, cy);
                }
            }
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Writes the deterministic explored state (`origin`, `cell_size`, `explored_count`, and all
    /// 256 bitset words) into `h` with zero heap allocations. Omits `generation`.
    pub fn hash_into(&self, h: &mut StateHash) {
        h.write_pod(&[self.origin.x.to_bits(), self.origin.y.to_bits(), self.cell_size.to_bits(), self.explored_count]);
        h.write(bytemuck::cast_slice(&self.bits));
    }

    /// Expands the `128 × 128` explored bitset row-major (`y * FOG_MAP_SIZE + x`) into `0`
    /// (unexplored) or `255` (explored) bytes in `dst`, suitable for `R8Unorm` GPU texture upload.
    /// Writes `dst.len().min(FOG_MAP_SIZE * FOG_MAP_SIZE)` bytes with zero heap allocations.
    #[doc(hidden)]
    pub fn write_r8(&self, dst: &mut [u8]) {
        let total = dst.len().min(FOG_MAP_CELLS);
        let full_words = total >> 6;
        for (word_idx, &word) in self.bits[..full_words].iter().enumerate() {
            let base = word_idx << 6;
            if word == 0 {
                dst[base..base + 64].fill(0);
            } else if word == u64::MAX {
                dst[base..base + 64].fill(255);
            } else {
                let chunk = &mut dst[base..base + 64];
                for (bit, out) in chunk.iter_mut().enumerate() {
                    *out = if (word & (1u64 << bit)) != 0 { 255 } else { 0 };
                }
            }
        }
        let rem_start = full_words << 6;
        if rem_start < total {
            let word = self.bits[full_words];
            for (bit, out) in dst[rem_start..total].iter_mut().enumerate() {
                *out = if (word & (1u64 << bit)) != 0 { 255 } else { 0 };
            }
        }
    }

    #[inline]
    fn world_to_cell(&self, pos: Vec2) -> Option<(usize, usize)> {
        if !pos.is_finite() {
            return None;
        }
        let rel = (pos - self.origin) / self.cell_size;
        if !rel.is_finite() {
            return None;
        }
        let gx = rel.x.floor();
        let gy = rel.y.floor();
        if gx < 0.0 || gy < 0.0 || gx >= FOG_MAP_SIZE as f32 || gy >= FOG_MAP_SIZE as f32 {
            return None;
        }
        Some((gx as usize, gy as usize))
    }

    #[inline]
    fn is_cell_explored(&self, cx: usize, cy: usize) -> bool {
        let idx = cy * FOG_MAP_SIZE + cx;
        (self.bits[idx >> 6] & (1u64 << (idx & 63))) != 0
    }

    #[inline]
    fn mark_cell(&mut self, cx: usize, cy: usize) -> bool {
        let idx = cy * FOG_MAP_SIZE + cx;
        let word = idx >> 6;
        let mask = 1u64 << (idx & 63);
        if (self.bits[word] & mask) == 0 {
            self.bits[word] |= mask;
            self.explored_count += 1;
            true
        } else {
            false
        }
    }

    fn cell_bounds(&self, center: Vec2, radius: f32) -> Option<(usize, usize, usize, usize)> {
        let inv = 1.0 / self.cell_size;
        let min_fx = ((center.x - radius - self.origin.x) * inv).floor();
        let max_fx = ((center.x + radius - self.origin.x) * inv).floor();
        let min_fy = ((center.y - radius - self.origin.y) * inv).floor();
        let max_fy = ((center.y + radius - self.origin.y) * inv).floor();
        let limit = (FOG_MAP_SIZE - 1) as f32;
        if max_fx < 0.0 || max_fy < 0.0 || min_fx > limit || min_fy > limit {
            return None;
        }
        Some((
            min_fx.clamp(0.0, limit) as usize,
            max_fx.clamp(0.0, limit) as usize,
            min_fy.clamp(0.0, limit) as usize,
            max_fy.clamp(0.0, limit) as usize,
        ))
    }

    #[cfg(feature = "sim-world")]
    fn cell_visible(&self, world: &World, origin: Vec2, cx: usize, cy: usize, center: Vec2) -> bool {
        if world.clear_between(origin, center) {
            return true;
        }
        if !world.solid_point(center) {
            return false;
        }
        // `center` is solid: reveal this boundary wall cell when at least one face oriented
        // toward `origin` has an unobstructed line of sight from `origin` (every sample of
        // `World::clear_between` lies strictly before its endpoint, outside this cell).
        let min_x = self.origin.x + cx as f32 * self.cell_size;
        let max_x = min_x + self.cell_size;
        let min_y = self.origin.y + cy as f32 * self.cell_size;
        let max_y = min_y + self.cell_size;

        if origin.x < min_x && world.clear_between(origin, Vec2::new(min_x, center.y)) {
            return true;
        }
        if origin.x > max_x && world.clear_between(origin, Vec2::new(max_x, center.y)) {
            return true;
        }
        if origin.y < min_y && world.clear_between(origin, Vec2::new(center.x, min_y)) {
            return true;
        }
        if origin.y > max_y && world.clear_between(origin, Vec2::new(center.x, max_y)) {
            return true;
        }
        origin.x >= min_x && origin.x <= max_x && origin.y >= min_y && origin.y <= max_y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "sim-world")]
    use crate::world::materials::Material;
    #[cfg(feature = "sim-world")]
    use crate::test_alloc::alloc_count;

    #[test]
    fn write_r8_expands_row_major_and_handles_slice_lengths() {
        let mut fog = FogMap::new(Vec2::ZERO, 8.0);
        // Mark cell (0, 0), cell (63, 0), cell (64, 0), cell (5, 3), and cell (127, 127).
        fog.reveal_circle(Vec2::new(4.0, 4.0), 1.0);
        fog.reveal_circle(Vec2::new(63.0 * 8.0 + 4.0, 4.0), 1.0);
        fog.reveal_circle(Vec2::new(64.0 * 8.0 + 4.0, 4.0), 1.0);
        fog.reveal_circle(Vec2::new(5.0 * 8.0 + 4.0, 3.0 * 8.0 + 4.0), 1.0);
        fog.reveal_circle(Vec2::new(127.0 * 8.0 + 4.0, 127.0 * 8.0 + 4.0), 1.0);

        let mut buf = [99u8; FOG_MAP_CELLS + 16];
        fog.write_r8(&mut buf);

        assert_eq!(buf[0], 255);
        assert_eq!(buf[1], 0);
        assert_eq!(buf[63], 255);
        assert_eq!(buf[64], 255);
        assert_eq!(buf[65], 0);
        assert_eq!(buf[3 * FOG_MAP_SIZE + 5], 255);
        assert_eq!(buf[FOG_MAP_CELLS - 1], 255);
        // Bytes past FOG_MAP_CELLS stay untouched.
        assert!(buf[FOG_MAP_CELLS..].iter().all(|&b| b == 99));
        let set_count = buf[..FOG_MAP_CELLS].iter().filter(|&&b| b == 255).count();
        assert_eq!(set_count as u32, fog.explored_count());

        // Partial slice shorter than 64 cells and spanning a word boundary (70 bytes).
        let mut partial = [123u8; 70];
        fog.write_r8(&mut partial);
        assert_eq!(partial[0], 255);
        assert_eq!(partial[63], 255);
        assert_eq!(partial[64], 255);
        assert_eq!(partial[65], 0);
        assert_eq!(partial[69], 0);

        // Full map writes all 255s.
        fog.reveal_all();
        fog.write_r8(&mut buf[..FOG_MAP_CELLS]);
        assert!(buf[..FOG_MAP_CELLS].iter().all(|&b| b == 255));
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn fog_map_operations_allocate_nothing() {
        let mut world = World::new();
        world.create_terrain(128, 128, Vec2::ZERO, 10).generate_materials(|x, _| match x {
            48..56 => Some(([90, 80, 70, 255], Material::Rock)),
            _ => None,
        });

        let mut fog = FogMap::new(Vec2::ZERO, 8.0);
        let mut r8 = [0u8; FOG_MAP_CELLS];

        // Warm-up.
        fog.reveal_circle(Vec2::new(20.0, 20.0), 16.0);
        fog.reveal_los(&world, Vec2::new(28.0, 44.0), 48.0);
        fog.reveal_cone_los(&world, Vec2::new(28.0, 44.0), 48.0, Vec2::X, 0.7);
        fog.write_r8(&mut r8);
        let mut h = StateHash::new();
        fog.hash_into(&mut h);
        let _ = h.finish();
        fog.clear();

        let before = alloc_count();
        for i in 0..8 {
            let offset = i as f32 * 4.0;
            fog.reveal_circle(Vec2::new(16.0 + offset, 16.0), 12.0);
            fog.reveal_los(&world, Vec2::new(28.0, 44.0 + offset), 40.0);
            fog.reveal_cone_los(&world, Vec2::new(28.0, 44.0 + offset), 48.0, Vec2::new(1.0, 0.25), 0.8);
            let _ = fog.is_explored(Vec2::new(36.0, 44.0));
            let _ = fog.explored_count();
            let _ = fog.explored_ratio();
            let snapshot: FogMap = fog;
            let mut hash = StateHash::new();
            snapshot.hash_into(&mut hash);
            assert_ne!(hash.finish(), 0);
            snapshot.write_r8(&mut r8);
            fog.reveal_all();
            fog.clear();
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "FogMap operations allocated {} times", after - before);
    }
}
