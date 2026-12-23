//! Deterministic zero-allocation CPU Verlet ropes.
//!
//! `Rope` is plain `Copy` data with fixed inline storage (`MAX_ROPE_NODES`), so it can be
//! snapshotted directly into `Rewind`, hashed with `Rope::hash_into`, and ticked identically
//! across replays without touching the heap or reading back from the GPU (rules R4, R7).

use crate::bubbles::Bubbles;
use crate::color::Color;
use crate::sim::{PushField, StateHash};
use crate::sim_state::WorldSlot;
use crate::types::Sprite;
use glam::Vec2;

/// Maximum number of Verlet nodes stored inline in a `Rope`.
pub const MAX_ROPE_NODES: usize = 64;

/// Cardinal and diagonal unit probe directions in deterministic tie-break order.
#[cfg(feature = "sim-world")]
const PROBE_DIRS: [(i32, i32); 8] = [
    (0, -1),  // up
    (-1, 0),  // left
    (1, 0),   // right
    (0, 1),   // down
    (-1, -1), // up-left
    (1, -1),  // up-right
    (-1, 1),  // down-left
    (1, 1),   // down-right
];

/// Maximum pixel radius probed when escaping solid terrain or tiles.
#[cfg(feature = "sim-world")]
const ESCAPE_RADIUS: i32 = 8;

/// Deterministic fixed-capacity CPU Verlet rope.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rope {
    pub pos: [Vec2; MAX_ROPE_NODES],
    pub prev: [Vec2; MAX_ROPE_NODES],
    pub pinned: [bool; MAX_ROPE_NODES],
    len: u8,
    pub seg_len: f32,
    pub gravity: Vec2,
    pub damping: f32,
    pub wind_scale: f32,
    pub iterations: u8,
    pub collide: bool,
}

/// Visual representation used by `Rope::draw`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RopeStyle {
    Line {
        width: f32,
        color: Color,
        layer: u8,
        unlit: bool,
        emissive: f32,
        casts_shadow: bool,
    },
    Ribbon {
        width: f32,
        sprite: Option<Sprite>,
        color: Color,
        layer: u8,
        unlit: bool,
        emissive: f32,
        casts_shadow: bool,
    },
    Chain {
        sprite: Sprite,
        spacing: f32,
        layer: u8,
        unlit: bool,
        emissive: f32,
        casts_shadow: bool,
    },
}

impl Rope {
    /// Creates a rope hanging straight down (`+y`) from `start`, with `count` nodes clamped to
    /// `2..=MAX_ROPE_NODES`, spaced by `seg_len`, and node `0` pinned at `start`.
    pub fn hanging(start: Vec2, count: usize, seg_len: f32) -> Rope {
        let n = count.clamp(2, MAX_ROPE_NODES);
        let seg_len = if seg_len.is_finite() { seg_len.max(0.0) } else { 0.0 };
        let mut pos = [Vec2::ZERO; MAX_ROPE_NODES];
        for (i, slot) in pos.iter_mut().take(n).enumerate() {
            *slot = start + Vec2::new(0.0, i as f32 * seg_len);
        }
        let mut pinned = [false; MAX_ROPE_NODES];
        pinned[0] = true;
        Rope {
            pos,
            prev: pos,
            pinned,
            len: n as u8,
            seg_len,
            gravity: Vec2::new(0.0, 0.25),
            damping: 0.98,
            wind_scale: 0.0,
            iterations: 6,
            collide: true,
        }
    }

    /// Creates a rope stretched evenly between `a` and `b`, with `count` nodes clamped to
    /// `2..=MAX_ROPE_NODES`, both ends (`0` and `count - 1`) pinned, and `seg_len` set to
    /// `a.distance(b) / (count - 1)`.
    pub fn between(a: Vec2, b: Vec2, count: usize) -> Rope {
        let n = count.clamp(2, MAX_ROPE_NODES);
        let denom = (n - 1) as f32;
        let mut pos = [Vec2::ZERO; MAX_ROPE_NODES];
        for (i, slot) in pos.iter_mut().take(n).enumerate() {
            *slot = a.lerp(b, i as f32 / denom);
        }
        let mut pinned = [false; MAX_ROPE_NODES];
        pinned[0] = true;
        pinned[n - 1] = true;
        let seg_len = a.distance(b) / denom;
        Rope {
            pos,
            prev: pos,
            pinned,
            len: n as u8,
            seg_len,
            gravity: Vec2::new(0.0, 0.25),
            damping: 0.98,
            wind_scale: 0.0,
            iterations: 6,
            collide: true,
        }
    }

    /// Number of active nodes in this rope (`2..=MAX_ROPE_NODES`).
    #[inline]
    pub fn len(&self) -> usize {
        (self.len as usize).min(MAX_ROPE_NODES)
    }

    /// Always `false` for ropes constructed via `Rope::hanging` or `Rope::between`.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Active node positions.
    #[inline]
    pub fn nodes(&self) -> &[Vec2] {
        &self.pos[..self.len()]
    }

    /// Pins node `i` at `pos`, updating both `pos[i]` and `prev[i]`. Ignores out-of-bounds indices.
    pub fn pin(&mut self, i: usize, pos: Vec2) {
        if i < self.len() {
            self.pos[i] = pos;
            self.prev[i] = pos;
            self.pinned[i] = true;
        }
    }

    /// Releases node `i` so Verlet integration and constraints move it. Ignores out-of-bounds indices.
    pub fn unpin(&mut self, i: usize) {
        if i < self.len() {
            self.pinned[i] = false;
        }
    }

    /// Teleports node `i` to `pos` (setting both `pos[i]` and `prev[i]` with zero velocity) without
    /// changing its pinned state. Ignores out-of-bounds indices.
    pub fn set_pos(&mut self, i: usize, pos: Vec2) {
        if i < self.len() {
            self.pos[i] = pos;
            self.prev[i] = pos;
        }
    }

    /// Adds velocity `vel` (in pixels per tick) to unpinned node `i` by shifting `prev[i]`.
    /// Ignores pinned or out-of-bounds nodes.
    pub fn apply_impulse(&mut self, i: usize, vel: Vec2) {
        if i < self.len() && !self.pinned[i] {
            self.prev[i] -= vel;
        }
    }

    /// Writes the rope's full simulation state into `hash` without heap allocation.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let n = self.len();
        hash.write_pod(&self.len);
        for i in 0..n {
            hash.write_pod(&[self.pos[i].x.to_bits(), self.pos[i].y.to_bits(), self.prev[i].x.to_bits(), self.prev[i].y.to_bits()]);
            hash.write_pod(&(self.pinned[i] as u8));
        }
        hash.write_pod(&[
            self.seg_len.to_bits(),
            self.gravity.x.to_bits(),
            self.gravity.y.to_bits(),
            self.damping.to_bits(),
            self.wind_scale.to_bits(),
        ]);
        hash.write_pod(&[self.iterations, self.collide as u8]);
    }

    /// Advances the rope by one deterministic fixed tick under gravity, gusting wind (`wind_at`),
    /// per-node Time Bubbles (`Bubbles::rate_at`), Gauss-Seidel distance constraints, and optional
    /// CPU solidity collision (`World::solid_point`).
    #[allow(clippy::too_many_arguments)]
    pub fn tick(&mut self, world: Option<&WorldSlot>, bubbles: &Bubbles, wind: Vec2, gust: f32, gust_len: f32, gust_speed: f32, tick: u64) {
        self.tick_with_pushes(world, bubbles, wind, gust, gust_len, gust_speed, tick, &PushField::new());
    }

    /// Advances the rope by one deterministic fixed tick under gravity, gusting wind (`wind_at`),
    /// localized CPU Push Field impulses (`PushField::sample`), per-node Time Bubbles
    /// (`Bubbles::rate_at`), Gauss-Seidel distance constraints, and optional CPU solidity collision
    /// (`World::solid_point`).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_pushes(&mut self, world: Option<&WorldSlot>, bubbles: &Bubbles, wind: Vec2, gust: f32, gust_len: f32, gust_speed: f32, tick: u64, pushes: &PushField) {
        let n = self.len();
        if n < 2 {
            return;
        }

        let mut rates = [1.0f32; MAX_ROPE_NODES];
        let mut max_rate = 0.0f32;
        for (i, rate) in rates.iter_mut().take(n).enumerate() {
            let r = bubbles.rate_at(self.pos[i]);
            *rate = r;
            if r > max_rate {
                max_rate = r;
            }
        }

        let gtick = crate::wind::gust_tick(tick);
        let use_wind = self.wind_scale != 0.0 && wind != Vec2::ZERO;
        let use_pushes = !pushes.is_empty();
        #[cfg(feature = "sim-world")]
        let active_world = if self.collide { world } else { None };
        #[cfg(not(feature = "sim-world"))]
        let _ = world;
        // Sub-step fast Time Bubbles (`rate > 1`) in slices of at most 1.0 tick so faster nodes
        // preserve the exact equilibrium sag and stability of normal time (`rate == 1.0`).
        let steps = if max_rate > 1.0 { max_rate.ceil().min(4.0) as u32 } else { 1 };
        let mut remaining = rates;

        for step in 0..steps {
            // 1. Per-node Verlet integration (zero allocation).
            for (i, rem) in remaining.iter_mut().enumerate().take(n) {
                if self.pinned[i] || rates[i] <= 0.0 {
                    if step == 0 {
                        // Keep prev == pos so pinned and frozen nodes have zero sub-tick interpolation drift.
                        self.prev[i] = self.pos[i];
                    }
                    continue;
                }
                let sub = rem.min(1.0);
                *rem -= sub;
                if sub <= 0.0 {
                    continue;
                }
                let pos = self.pos[i];
                let vel = (pos - self.prev[i]) * self.damping;
                let w = if use_wind {
                    crate::wind::wind_at(pos.x, gtick, wind, gust, gust_len, gust_speed)
                } else {
                    Vec2::ZERO
                };
                let acc = if use_pushes {
                    (self.gravity + w * self.wind_scale + pushes.sample(pos)) * (sub * sub)
                } else {
                    (self.gravity + w * self.wind_scale) * (sub * sub)
                };
                self.prev[i] = pos;
                self.pos[i] = pos + vel * sub + acc;
            }

            // 2. Anti-tunneling sweep after integration so fast nodes cannot jump across thin solid walls/floors.
            #[cfg(feature = "sim-world")]
            if let Some(w) = active_world {
                for (i, &rate) in rates.iter().enumerate().take(n) {
                    if self.pinned[i] || rate <= 0.0 {
                        continue;
                    }
                    self.pos[i] = sweep_solid(w, self.prev[i], self.pos[i]);
                }
            }

            // 3. Gauss-Seidel distance constraints with per-iteration collision resolution.
            for _ in 0..self.iterations {
                for i in 0..(n - 1) {
                    let a_fixed = self.pinned[i] || rates[i] <= 0.0;
                    let b_fixed = self.pinned[i + 1] || rates[i + 1] <= 0.0;
                    if a_fixed && b_fixed {
                        continue;
                    }
                    let delta = self.pos[i + 1] - self.pos[i];
                    let dist = delta.length();
                    if dist <= 1e-6 {
                        continue;
                    }
                    let diff = (dist - self.seg_len) / dist;
                    let corr = delta * diff;
                    if a_fixed {
                        self.pos[i + 1] -= corr;
                    } else if b_fixed {
                        self.pos[i] += corr;
                    } else {
                        let half = corr * 0.5;
                        self.pos[i] += half;
                        self.pos[i + 1] -= half;
                    }
                }
                #[cfg(feature = "sim-world")]
                if let Some(w) = active_world {
                    self.resolve_solid_collisions(w, &rates[..n]);
                }
            }

            // Ensure collision still resolves even when `iterations == 0`.
            #[cfg(feature = "sim-world")]
            if self.iterations == 0
                && let Some(w) = active_world
            {
                self.resolve_solid_collisions(w, &rates[..n]);
            }
        }
    }

    #[cfg(feature = "sim-world")]
    fn resolve_solid_collisions(&mut self, world: &crate::world::World, rates: &[f32]) {
        for (i, &rate) in rates.iter().enumerate() {
            if self.pinned[i] || rate <= 0.0 {
                continue;
            }
            if world.solid_point(self.pos[i]) {
                self.pos[i] = escape_solid(world, self.pos[i], self.prev[i]);
            }
        }
    }

}

/// Checks if the straight segment `from -> to` enters any solid pixel, returning the last free
/// point before the first solid hit (refined via bisection), or `None` if the segment is clear.
#[cfg(feature = "sim-world")]
fn segment_hit(world: &crate::world::World, from: Vec2, to: Vec2) -> Option<Vec2> {
    let delta = to - from;
    let dist = delta.length();
    if dist <= 1e-5 {
        return None;
    }
    let steps = dist.ceil().max(1.0) as u32;
    let mut prev_free = from;
    for s in 1..=steps {
        let t = s as f32 / steps as f32;
        let p = from + delta * t;
        if world.solid_point(p) {
            return Some(bisect_surface(world, p, prev_free, 4));
        }
        prev_free = p;
    }
    None
}

/// Sweeps a moving node from `prev` to `pos`, stopping before thin solid obstacles while allowing
/// axis-aligned tangential sliding along floors and walls.
#[cfg(feature = "sim-world")]
fn sweep_solid(world: &crate::world::World, prev: Vec2, pos: Vec2) -> Vec2 {
    let delta = pos - prev;
    if delta.length_squared() <= 1.0 || world.solid_point(prev) {
        return pos;
    }
    let Some(direct_stop) = segment_hit(world, prev, pos) else {
        return pos;
    };
    // Try sliding horizontally first (e.g. resting on a floor under gravity + wind).
    let horiz = Vec2::new(pos.x, prev.y);
    if !world.solid_point(horiz) && segment_hit(world, prev, horiz).is_none() {
        return segment_hit(world, horiz, pos).unwrap_or(pos);
    }
    // Try sliding vertically (e.g. hanging against a vertical wall).
    let vert = Vec2::new(prev.x, pos.y);
    if !world.solid_point(vert) && segment_hit(world, prev, vert).is_none() {
        return segment_hit(world, vert, pos).unwrap_or(pos);
    }
    direct_stop
}

/// Deterministically pushes `pos` out of solid terrain/tiles by probing cardinal and diagonal
/// offsets `1..=ESCAPE_RADIUS` px for the minimum Euclidean distance escape vector, then refining
/// onto the surface. Falls back toward `prev` when buried deeper than `ESCAPE_RADIUS` px.
#[cfg(feature = "sim-world")]
fn escape_solid(world: &crate::world::World, pos: Vec2, prev: Vec2) -> Vec2 {
    let mut best: Option<(i32, Vec2)> = None;
    for r in 1..=ESCAPE_RADIUS {
        if best.is_some_and(|(bd2, _)| bd2 <= r * r) {
            break;
        }
        for &(dx, dy) in &PROBE_DIRS {
            let sx = dx * r;
            let sy = dy * r;
            let d2 = sx * sx + sy * sy;
            if best.is_some_and(|(bd2, _)| d2 >= bd2) {
                continue;
            }
            let cand = pos + Vec2::new(sx as f32, sy as f32);
            if !world.solid_point(cand) {
                best = Some((d2, cand));
            }
        }
    }
    if let Some((_, free)) = best {
        return bisect_surface(world, pos, free, 4);
    }
    if !world.solid_point(prev) {
        return bisect_surface(world, pos, prev, 6);
    }
    prev
}

/// Refines a point pair `(solid, free)` toward the surface while preserving `!world.solid_point(free)`.
#[cfg(feature = "sim-world")]
fn bisect_surface(world: &crate::world::World, mut solid: Vec2, mut free: Vec2, steps: u8) -> Vec2 {
    for _ in 0..steps {
        let mid = (solid + free) * 0.5;
        if world.solid_point(mid) {
            solid = mid;
        } else {
            free = mid;
        }
    }
    free
}

#[cfg(all(test, feature = "sim-world"))]
mod tests {
    use super::*;
    use crate::bubbles::BubbleShape;
    use crate::world::World;
    use crate::world::materials::Material;
    use crate::test_alloc::alloc_count;

    #[test]
    fn rope_tick_and_hash_allocate_nothing() {
        let mut world = World::new();
        let terrain = world.create_terrain(128, 96, Vec2::ZERO, 10);
        terrain.generate_materials(|_, y| (y >= 64).then_some(([120, 100, 80, 255], Material::Rock)));

        let mut bubbles = Bubbles::default();
        bubbles.set(1, BubbleShape::circle(Vec2::new(64.0, 50.0), 16.0), 0.25);

        let mut rope = Rope::hanging(Vec2::new(64.0, 12.0), 16, 4.0);
        rope.wind_scale = 0.2;

        // Warm-up ticks.
        for t in 0..10 {
            rope.tick(Some(&world), &bubbles, Vec2::new(1.5, 0.0), 0.4, 64.0, 0.05, t);
        }
        let mut h = StateHash::new();
        rope.hash_into(&mut h);
        let _ = h.finish();

        let before = alloc_count();
        for t in 10..110 {
            rope.tick(Some(&world), &bubbles, Vec2::new(1.5, 0.0), 0.4, 64.0, 0.05, t);
            let mut hash = StateHash::new();
            rope.hash_into(&mut hash);
            assert_ne!(hash.finish(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "Rope::tick / hash_into allocated {} times", after - before);
    }
}
