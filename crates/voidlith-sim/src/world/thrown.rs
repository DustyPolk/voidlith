//! Explosions, powder and thrown matter (SPEC.md section 13.3).
//!
//! `Terrain::explode` carves a disc, heats the ground round it, and throws what it carved:
//! sand, water and every other material that moves, and a share of the solids, become
//! flying pixels, a list of fixed size on the CPU. Each flies under gravity and wind, and
//! when it reaches a pixel that is not empty it becomes terrain again in the last empty
//! pixel on its way, so sand lands and piles and water lands and flows. One that leaves
//! the terrain by a side or the bottom is lost, and counted. The list is plain data: it is
//! in the state hash and in engine snapshots.
//!
//! A material with a `blast` explodes when it catches instead of burning. The blast heats
//! what is round it, so the powder beside it catches in the next tick: a trail of powder
//! burns as a chain of blasts.

use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

use super::events::{MaterialEvent, MaterialEvents};
use super::fields::{Field, Fields};
use super::materials::{Material, MaterialTable, ODDS, Phase, dice};
use super::pixel_grid::{DirtyArea, PixelGrid};
use super::terrain::Removed;
use crate::view::View;
use crate::sim::StateHash;

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThrownSave {
    pub gravity: f32,
    pub wind: f32,
    pub speed: f32,
    pub solids: f32,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlyingSave {
    pub pos: [f32; 2],
    pub vel: [f32; 2],
    pub material: u8,
    pub rgba: [u8; 4],
}

/// A blast the game made with `Terrain::explode` between two ticks, for a World Save.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaitingBlastSave {
    pub pos: [f32; 2],
    pub radius: f32,
}

/// How many pixels can be in the air at once.
pub const MAX_THROWN: usize = 4096;
/// How many blasts of powder can go off in one tick. Powder that catches beyond them
/// burns as fire instead.
pub const MAX_BLASTS: usize = 64;
/// The fastest a pixel flies, in pixels a tick.
pub(super) const MAX_SPEED: f32 = 12.0;
/// Seen from above, the share of its speed a thrown pixel keeps each tick as it slides.
const SLIDE_DRAG: f32 = 0.9;
/// Seen from above, a thrown pixel slower than this, in pixels a tick, lands where it is.
const REST_SPEED: f32 = 0.3;
/// The heat a blast of powder puts into what is round it.
const BLAST_HEAT: u8 = 120;
/// How far a blast heats, as a multiple of its radius.
const HEAT_REACH: f32 = 2.5;

/// The whole number at or below `v`: `f32::floor` is a call to the C library on the
/// baseline x86-64 target, and flight takes two a pixel of travel.
fn floor(v: f32) -> i32 {
    let i = v as i32;
    if (i as f32) > v { i - 1 } else { i }
}

/// One pixel in the air.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Flying {
    /// Where it is, in pixels from the terrain's top-left corner.
    pub pos: Vec2,
    /// How far it moves in a tick, in pixels.
    pub vel: Vec2,
    /// What it is made of, and so what it becomes when it lands.
    pub material: Material,
    /// Its colour and fourth byte, as it was in the terrain.
    pub rgba: [u8; 4],
}

/// A blast of powder, reported so that a game can add a shockwave, a shake or a sound.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Blast {
    /// Its centre, in world coordinates.
    pub pos: Vec2,
    pub radius: f32,
}

/// How thrown matter flies: `Terrain::thrown`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Thrown {
    /// Pixels a tick added to a flying pixel's downward speed each tick. 0.15.
    pub gravity: f32,
    /// The wind flying pixels drift toward, in pixels a tick to the right (below 0 to the
    /// left): each tick their speed along the rows moves a twentieth of the way to it. The
    /// world sets it from `Settings::wind` before each tick (`World::simulate_materials`). 0 changes nothing.
    pub wind: f32,
    /// How fast a blast throws, in pixels a tick for each pixel of its radius, at its
    /// centre; half that at its edge. 0.3.
    pub speed: f32,
    /// The share of the solid pixels a blast carves that it throws; the rest are reported
    /// to the caller as removed, as `carve_circle` does. 0.25.
    pub solids: f32,
}

impl Default for Thrown {
    fn default() -> Thrown {
        Thrown {
            gravity: 0.15,
            wind: 0.0,
            speed: 0.3,
            solids: 0.25,
        }
    }
}

#[cfg(feature = "save")]
impl Thrown {
    /// Captures thrown-pixel physics settings for a World Save.
    pub fn to_save(&self) -> ThrownSave {
        ThrownSave { gravity: self.gravity, wind: self.wind, speed: self.speed, solids: self.solids }
    }

    /// Reconstructs thrown-pixel physics settings from a World Save.
    pub fn from_save(save: &ThrownSave) -> Thrown {
        Thrown { gravity: save.gravity, wind: save.wind, speed: save.speed, solids: save.solids }
    }
}

/// What an engine snapshot keeps of the terrain's flying pixels.
#[cfg(feature = "rewind")]
#[derive(Default)]
pub struct ThrownSnapshot {
    flying: Vec<Flying>,
    lost: u64,
    waiting: Vec<Blast>,
}

#[cfg(feature = "rewind")]
impl Clone for ThrownSnapshot {
    fn clone(&self) -> Self {
        ThrownSnapshot { flying: self.flying.clone(), lost: self.lost, waiting: self.waiting.clone() }
    }

    fn clone_from(&mut self, from: &Self) {
        self.flying.clone_from(&from.flying);
        self.lost = from.lost;
        self.waiting.clone_from(&from.waiting);
    }
}

/// Flying pixels, blast queues, and per-tick explosion events owned by `Terrain`.
pub(super) struct ThrownSim {
    flying: Vec<Flying>,
    lost: u64,
    /// The blasts of powder the last call to `simulate` set off.
    blasts: Vec<Blast>,
    /// The blasts a game made with `explode` since the renderer last took them, for the
    /// fluid. At most `MAX_BLASTS`.
    explosions: Vec<Blast>,
    /// The blasts a game made with `explode` since `World::simulate_materials` last turned
    /// them into Wave Impulses. Separate from `explosions` so pure-CPU wave emission never
    /// interferes with GPU fluid blasts. At most `MAX_BLASTS`.
    wave_explosions: Vec<Blast>,
    /// The powder that caught in this tick's heat step and has yet to go off: the pixel,
    /// its material and the blast's radius.
    blast_queue: Vec<(u32, u8, f32)>,
}

/// A copy has the room `new` takes, whatever its lists hold, so that neither a copy nor the
/// one it was made from allocates as pixels are thrown.
impl Clone for ThrownSim {
    fn clone(&self) -> Self {
        let mut copy = ThrownSim::new();
        copy.clone_from(self);
        copy
    }

    fn clone_from(&mut self, from: &Self) {
        let ThrownSim { flying, lost, blasts, explosions, wave_explosions, blast_queue } = from;
        self.flying.clone_from(flying);
        self.lost = *lost;
        self.blasts.clone_from(blasts);
        self.explosions.clone_from(explosions);
        self.wave_explosions.clone_from(wave_explosions);
        self.blast_queue.clone_from(blast_queue);
    }
}

impl ThrownSim {
    pub(super) fn new() -> Self {
        Self {
            flying: Vec::with_capacity(MAX_THROWN),
            lost: 0,
            blasts: Vec::with_capacity(MAX_BLASTS),
            explosions: Vec::with_capacity(MAX_BLASTS),
            wave_explosions: Vec::with_capacity(MAX_BLASTS),
            blast_queue: Vec::with_capacity(MAX_BLASTS),
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.flying.is_empty()
    }

    pub(super) fn flying(&self) -> &[Flying] {
        &self.flying
    }

    pub(super) fn lost(&self) -> u64 {
        self.lost
    }

    pub(super) fn blasts(&self) -> &[Blast] {
        &self.blasts
    }

    pub(super) fn clear_blasts(&mut self) {
        self.blasts.clear();
    }

    pub(super) fn clear_explosions(&mut self) {
        self.explosions.clear();
    }

    /// The blasts of the last step, the game's and the powder's.
    pub(super) fn fluid_blasts(&self) -> impl Iterator<Item = Blast> + '_ {
        self.explosions.iter().chain(self.blasts.iter()).copied()
    }

    #[inline]
    pub(super) fn has_wave_blasts(&self) -> bool {
        !self.wave_explosions.is_empty() || !self.blasts.is_empty()
    }

    pub(super) fn drain_wave_explosions(&mut self, mut f: impl FnMut(Blast)) {
        for b in self.wave_explosions.drain(..) {
            f(b);
        }
    }

    #[inline]
    pub(super) fn queue_blast(&mut self, at: u32, made_of: u8, radius: f32) -> bool {
        if self.blast_queue.len() < MAX_BLASTS {
            self.blast_queue.push((at, made_of, radius));
            true
        } else {
            false
        }
    }

    #[inline]
    pub(super) fn has_queued_blasts(&self) -> bool {
        !self.blast_queue.is_empty()
    }

    /// Forgets everything in the air and any pending blasts, for a terrain generated anew.
    pub(super) fn clear(&mut self) {
        self.flying.clear();
        self.lost = 0;
        self.blasts.clear();
        self.explosions.clear();
        self.blast_queue.clear();
        self.wave_explosions.clear();
    }

    /// Adds what is in the air, and the blasts waiting for the next tick, to a state hash;
    /// nothing while there are none.
    pub(super) fn hash_into(&self, hash: &mut StateHash) {
        if !self.flying.is_empty() {
            hash.write(&self.lost.to_le_bytes());
            for p in &self.flying {
                for v in [p.pos.x, p.pos.y, p.vel.x, p.vel.y] {
                    hash.write(&v.to_bits().to_le_bytes());
                }
                hash.write(&[p.material.id(), p.rgba[0], p.rgba[1], p.rgba[2], p.rgba[3]]);
            }
        }
        for b in &self.wave_explosions {
            for v in [b.pos.x, b.pos.y, b.radius] {
                hash.write(&v.to_bits().to_le_bytes());
            }
        }
    }

    /// Puts back the blasts the game made with `explode` since the last tick, which wait for
    /// the next to push the waves and the fluid, and clears per-tick powder queues. Between ticks
    /// both queues hold just these: every tick `step_world` drains one and clears the other.
    #[cfg(any(feature = "rewind", feature = "save"))]
    fn put_back_waiting(&mut self, waiting: impl IntoIterator<Item = Blast>) {
        self.blasts.clear();
        self.blast_queue.clear();
        self.wave_explosions.clear();
        self.explosions.clear();
        for blast in waiting.into_iter().take(MAX_BLASTS) {
            self.wave_explosions.push(blast);
            self.explosions.push(blast);
        }
    }

    /// Copies what is in the air and the blasts waiting for the next tick for an engine
    /// snapshot, into room it already has once warm.
    #[cfg(feature = "rewind")]
    pub(super) fn save(&self, into: &mut ThrownSnapshot) {
        into.flying.clear();
        into.flying.extend_from_slice(&self.flying);
        into.lost = self.lost;
        into.waiting.clear();
        into.waiting.extend_from_slice(&self.wave_explosions);
    }

    /// Puts back what was in the air and the blasts waiting for the next tick from an engine
    /// snapshot, clearing per-tick powder queues left over from later ticks.
    #[cfg(feature = "rewind")]
    pub(super) fn restore(&mut self, from: &ThrownSnapshot) {
        self.flying.clear();
        self.flying.extend_from_slice(&from.flying[..from.flying.len().min(MAX_THROWN)]);
        self.lost = from.lost;
        self.put_back_waiting(from.waiting.iter().copied());
    }

    /// Captures flying pixels, the lost counter and the blasts waiting for the next tick for
    /// a World Save.
    #[cfg(feature = "save")]
    pub(super) fn to_save(&self) -> (Vec<FlyingSave>, u64, Vec<WaitingBlastSave>) {
        let flying = self
            .flying
            .iter()
            .map(|f| FlyingSave { pos: f.pos.into(), vel: f.vel.into(), material: f.material.id(), rgba: f.rgba })
            .collect();
        let waiting = self.wave_explosions.iter().map(|b| WaitingBlastSave { pos: b.pos.into(), radius: b.radius }).collect();
        (flying, self.lost, waiting)
    }

    /// Validates saved flying pixels and waiting blasts without mutating live state.
    #[cfg(feature = "save")]
    pub(super) fn check_save(flying: &[FlyingSave], waiting: &[WaitingBlastSave]) -> Result<(), String> {
        if flying.len() > MAX_THROWN {
            return Err(format!("world save has {} flying terrain pixels (max {})", flying.len(), MAX_THROWN));
        }
        for (idx, f) in flying.iter().enumerate() {
            if !f.pos[0].is_finite() || !f.pos[1].is_finite() || !f.vel[0].is_finite() || !f.vel[1].is_finite() {
                return Err(format!("world save flying terrain pixel {idx} has non-finite position or velocity"));
            }
        }
        if waiting.len() > MAX_BLASTS {
            return Err(format!("world save has {} blasts waiting for the next tick (max {})", waiting.len(), MAX_BLASTS));
        }
        for (idx, b) in waiting.iter().enumerate() {
            if !b.pos[0].is_finite() || !b.pos[1].is_finite() || !b.radius.is_finite() {
                return Err(format!("world save blast {idx} waiting for the next tick has a non-finite position or radius"));
            }
        }
        Ok(())
    }

    /// Restores validated flying pixels, the lost counter and the blasts waiting for the
    /// next tick, clearing the queues a tick fills and empties.
    #[cfg(feature = "save")]
    pub(super) fn load_save(&mut self, flying: &[FlyingSave], lost: u64, waiting: &[WaitingBlastSave]) {
        self.flying.clear();
        self.flying.extend(
            flying
                .iter()
                .take(MAX_THROWN)
                .map(|f| Flying { pos: f.pos.into(), vel: f.vel.into(), material: Material::from_number(f.material), rgba: f.rgba }),
        );
        self.lost = lost;
        self.put_back_waiting(waiting.iter().map(|b| Blast { pos: b.pos.into(), radius: b.radius }));
    }

    /// Carves a disc, heats around it, records a fluid blast and Wave Impulse blast, and throws pixels into the air.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn explode(
        &mut self,
        config: Thrown,
        view: View,
        origin: Vec2,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        center: Vec2,
        radius: f32,
        heat: u8,
        removed: &mut dyn FnMut(Removed),
    ) -> u32 {
        let c = center - origin;
        if self.explosions.len() < MAX_BLASTS {
            self.explosions.push(Blast { pos: center, radius });
        }
        if self.wave_explosions.len() < MAX_BLASTS {
            self.wave_explosions.push(Blast { pos: center, radius });
        }
        blow_into(&mut self.flying, config, view, origin, grid, materials, fields, c, radius, heat, None, removed)
    }

    /// Brings what explodes in a disc a little over the heat at which it catches, for
    /// `ignite_circle`. Returns how many pixels.
    pub(super) fn prime_circle(
        origin: Vec2,
        grid: &PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        center: Vec2,
        radius: f32,
    ) -> u32 {
        let c = center - origin;
        let (w, h) = (grid.width() as i32, grid.height() as i32);
        let (x0, y0) = (((c.x - radius).floor() as i32).max(0), ((c.y - radius).floor() as i32).max(0));
        let (x1, y1) = (((c.x + radius).ceil() as i32).min(w - 1), ((c.y + radius).ceil() as i32).min(h - 1));
        let mut primed = 0;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let at = (y * w + x) as usize;
                let def = materials.get(grid.material(at));
                let (blast, ignite_at) = (def.blast, def.ignite_at);
                if grid.alpha(at) == 0 || blast <= 0.0 || ignite_at == 0 || (Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - c).length() > radius {
                    continue;
                }
                // A little over, so that what it passes to its neighbours in the heat step
                // does not take it back under.
                let primed_heat = ignite_at.saturating_add(16);
                if fields.get(Field::Heat, x, y) < primed_heat {
                    fields.set(Field::Heat, x, y, primed_heat);
                }
                primed += 1;
            }
        }
        primed
    }

    /// The blasts of powder that caught in this tick's heat step, in order: each carves,
    /// throws and heats as `explode` does. One whose pixel an earlier blast took away does
    /// not go off. Returns how many pixels changed.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn go_off(
        &mut self,
        config: Thrown,
        view: View,
        origin: Vec2,
        grid: &mut PixelGrid,
        materials: &MaterialTable,
        fields: &mut Fields,
        events: &mut MaterialEvents,
    ) -> u32 {
        let w = grid.width() as usize;
        let mut changed = 0;
        let ThrownSim { flying, blasts, blast_queue, .. } = self;
        for &(at, made_of, radius) in blast_queue.iter() {
            let at = at as usize;
            if grid.material_id(at) != made_of || grid.alpha(at) == 0 {
                continue;
            }
            let c = Vec2::new((at % w) as f32 + 0.5, (at / w) as f32 + 0.5);
            changed += 1 + blow_into(flying, config, view, origin, grid, materials, fields, c, radius, BLAST_HEAT, Some(at), &mut |_| {});
            events.note(MaterialEvent::Blast, at % w, at / w, Material::from_number(made_of));
            if blasts.len() < MAX_BLASTS {
                blasts.push(Blast { pos: origin + c, radius });
            }
        }
        blast_queue.clear();
        changed
    }

    /// One tick of flight for everything in the air. Returns how many landed or were lost.
    /// Seen from above there is no gravity: what is thrown slides along the floor, slows by
    /// `SLIDE_DRAG` a tick, and lands where it comes to rest or in the last empty pixel
    /// before what it hits.
    pub(super) fn fly(&mut self, config: Thrown, view: View, grid: &mut PixelGrid, materials: &MaterialTable, fields: &mut Fields) -> u32 {
        let (w, h) = (grid.width() as i32, grid.height() as i32);
        let (gravity, wind) = (config.gravity, config.wind);
        let before = self.flying.len();
        let mut lost = 0;
        let above = view == View::TopDown;
        self.flying.retain_mut(|p| {
            if above {
                p.vel *= SLIDE_DRAG;
                if p.vel.length_squared() < REST_SPEED * REST_SPEED {
                    match nearest_empty(grid, floor(p.pos.x), floor(p.pos.y)) {
                        Some((x, y)) => land(grid, materials, fields, x, y, p.material, p.rgba),
                        None => lost += 1,
                    }
                    return false;
                }
            } else {
                p.vel.y += gravity;
            }
            if wind != 0.0 {
                p.vel.x += (wind - p.vel.x) * 0.05;
            }
            p.vel = p.vel.clamp_length_max(MAX_SPEED);
            let n = p.vel.x.abs().max(p.vel.y.abs()).ceil().max(1.0);
            let step = p.vel / n;
            let mut last = p.pos;
            for _ in 0..n as u32 {
                let next = last + step;
                let (cx, cy) = (floor(next.x), floor(next.y));
                if cx < 0 || cx >= w || cy >= h || (above && cy < 0) {
                    lost += 1;
                    return false;
                }
                if above && grid.alpha((cy * w + cx) as usize) != 0 {
                    // Seen from above it lands in the last empty pixel before what it hit.
                    match nearest_empty(grid, floor(last.x), floor(last.y)) {
                        Some((x, y)) => land(grid, materials, fields, x, y, p.material, p.rgba),
                        None => lost += 1,
                    }
                    return false;
                }
                if cy >= 0 && grid.alpha((cy * w + cx) as usize) != 0 {
                    // It hit something: it lands in the last empty pixel on its way. If
                    // matter that moves has filled that since, it lands on top of it, but
                    // never on the far side of anything static.
                    let (lx, ly) = (floor(last.x), floor(last.y));
                    let empty = |y: i32| grid.alpha((y * w + lx) as usize) == 0;
                    let moves = |y: i32| materials.get(grid.material((y * w + lx) as usize)).phase != Phase::Static;
                    let spot = (0..=ly).rev().take_while(|&y| empty(y) || moves(y)).find(|&y| empty(y)).map(|y| (lx, y));
                    match spot {
                        Some((x, y)) => land(grid, materials, fields, x as u32, y as u32, p.material, p.rgba),
                        None => lost += 1,
                    }
                    return false;
                }
                last = next;
            }
            p.pos = last;
            true
        });
        let done = (before - self.flying.len()) as u32;
        self.lost += lost;
        done
    }
}

#[allow(clippy::too_many_arguments)]
fn blow_into(
    flying: &mut Vec<Flying>,
    config: Thrown,
    view: View,
    origin: Vec2,
    grid: &mut PixelGrid,
    materials: &MaterialTable,
    fields: &mut Fields,
    c: Vec2,
    radius: f32,
    heat: u8,
    consumed: Option<usize>,
    removed: &mut dyn FnMut(Removed),
) -> u32 {
    let (w, h) = (grid.width() as i32, grid.height() as i32);
    let reach = radius * HEAT_REACH;
    let (x0, y0) = (((c.x - reach).floor() as i32).max(0), ((c.y - reach).floor() as i32).max(0));
    let (x1, y1) = (((c.x + reach).ceil() as i32).min(w - 1), ((c.y + reach).ceil() as i32).min(h - 1));
    if x0 > x1 || y0 > y1 || radius <= 0.0 {
        return 0;
    }
    // The blast's own dice, from where it is and how large.
    let seed = ((c.x.to_bits() as u64) << 32 | c.y.to_bits() as u64) ^ (radius.to_bits() as u64).rotate_left(17);
    let speed = config.speed * radius;
    grid.note_blast(c, radius, speed);
    let mut thrown = 0;
    let mut area = DirtyArea::empty();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let d = (p - c).length();
            let at = (y * w + x) as usize;
            if d > reach || grid.alpha(at) == 0 {
                continue;
            }
            let made_of = grid.material(at);
            let def = *materials.get(made_of);
            if d > radius {
                // Round the hole: heated, the less the further out.
                let want = (heat as f32 * (1.0 - (d - radius) / (reach - radius))) as u8;
                if want > fields.get(Field::Heat, x, y) {
                    fields.set(Field::Heat, x, y, want);
                }
                continue;
            }
            // The pixel that detonated is consumed by its own blast, not thrown into the air.
            if Some(at) == consumed {
                grid.clear_in_step(at, &mut area);
                continue;
            }
            if def.hardness == 255 {
                continue;
            }
            let (ux, uy) = (x as usize, y as usize);
            let bytes = grid.rgba(at);
            let flame = def.burn_heat > 0;
            let throws = !flame
                && match def.phase {
                    Phase::Gas => false,
                    Phase::Static => (dice(ux, uy, seed, 80) as f32) < config.solids * ODDS,
                    _ => true,
                };
            if throws && flying.len() < MAX_THROWN {
                let dir = if d > 0.01 { (p - c) / d } else { Vec2::NEG_Y };
                let (j1, j2) = (dice(ux, uy, seed, 81) as f32 / ODDS, dice(ux, uy, seed, 82) as f32 / ODDS);
                let fast = speed * (1.0 - 0.5 * d / radius) * (0.7 + 0.6 * j1);
                // From the side it is kicked upward as well; from above it flies straight
                // out, spread a little to either side of its way.
                let kick = match view {
                    View::Side => Vec2::new((j2 - 0.5) * 0.5 * speed, -0.8 * speed),
                    View::TopDown => dir.perp() * (j2 - 0.5) * 0.5 * speed,
                };
                let vel = (dir * fast + kick).clamp_length_max(MAX_SPEED);
                flying.push(Flying {
                    pos: p,
                    vel,
                    material: made_of,
                    rgba: bytes,
                });
                thrown += 1;
            } else if throws && def.phase != Phase::Static {
                // No room in the air: it stays.
                continue;
            } else if def.phase != Phase::Gas {
                removed(Removed {
                    pos: origin + p,
                    rgb: [bytes[0], bytes[1], bytes[2]],
                    glow: bytes[3] != 255,
                });
            }
            grid.clear_in_step(at, &mut area);
        }
    }
    let (x0, y0, x1, y1) = (x0 as u32, y0 as u32, x1 as u32 + 1, y1 as u32 + 1);
    grid.commit_area(area);
    grid.wake(x0, y0, x1, y1);
    thrown
}

/// A flying pixel becomes terrain again, at the heat its row is made at if it has one,
/// so thrown lava lands molten.
/// Seen from above, where a thrown pixel that comes down at (x, y) lands: there if it is
/// empty, else the nearest empty pixel within `LAND_REACH`, looked for ring by ring in a
/// fixed order, so that what lands on what landed before lies beside it.
fn nearest_empty(grid: &PixelGrid, x: i32, y: i32) -> Option<(u32, u32)> {
    const LAND_REACH: i32 = 4;
    let (w, h) = (grid.width() as i32, grid.height() as i32);
    let empty = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && grid.alpha((y * w + x) as usize) == 0;
    (0..=LAND_REACH)
        .flat_map(|r| (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (dx, dy))).filter(move |&(dx, dy): &(i32, i32)| dx.abs().max(dy.abs()) == r))
        .map(|(dx, dy)| (x + dx, y + dy))
        .find(|&(x, y)| empty(x, y))
        .map(|(x, y)| (x as u32, y as u32))
}

fn land(grid: &mut PixelGrid, materials: &MaterialTable, fields: &mut Fields, x: u32, y: u32, material: Material, rgba: [u8; 4]) {
    let at = (y * grid.width() + x) as usize;
    let bytes = [rgba[0], rgba[1], rgba[2], materials.solidity(material, rgba[3])];
    grid.write_pixel(at, bytes, material, materials);
    let heat = materials.made_at(material);
    if heat != 0 {
        fields.set(Field::Heat, x as i32, y as i32, heat);
    }
}
