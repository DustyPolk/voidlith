//! GPU particles. The CPU only writes newly spawned particles into a ring; a compute
//! pass moves and collides all of them. A sprite can be shattered into particles, one per
//! opaque texel, and assembled from them again (SPEC.md section 11.3).
//!
//! The buffer holds two rings: the main one, `max_particles` slots from the start, and
//! after it the streak slice, `max_streaks` slots, for kinds with a `streak`, which are
//! drawn a second time as lines. Each ring has its own cursor.

use super::gpu::Gpu;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use std::ops::Range;

pub use voidlith_sim::types::{
    Burst, BurstShape, Impulse, MAX_BURSTS, MAX_RAMP_STOPS, ParticleKind, ParticleRamp, ParticleRampStop, ParticleSink, Shatter, Spawn,
};

fn ramp_to_raw(ramp: ParticleRamp) -> KindRampRaw {
    let mut raw = KindRampRaw::zeroed();
    let stops = ramp.stops();
    let n = stops.len().clamp(1, MAX_RAMP_STOPS);
    for i in 0..MAX_RAMP_STOPS {
        let s = stops[i.min(n - 1)];
        raw.colors[i] = [s.color.r, s.color.g, s.color.b, s.emissive];
        raw.ts[i] = s.t;
    }
    raw
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub(crate) struct ParticleRaw {
    pos: [f32; 2],
    vel: [f32; 2],
    color: u32,
    life: f32,
    kind: u32,
    age: f32,
}

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Pod, Zeroable)]
pub(crate) struct KindRaw {
    gravity: f32,
    drag: f32,
    bounce: f32,
    friction: f32,
    emissive: f32,
    fade: f32,
    collide: f32,
    layer: f32,
    wind: f32,
    streak: f32,
    hit_life: f32,
    fluid: f32,
    flutter: f32,
    /// `1.0` to render additively in Pass 9 instead of opaque Pass 4; `0.0` for opaque.
    additive: f32,
    /// `0.0` when no Particle Ramp is set; `2.0..=4.0` for stop count in `kind_ramps`.
    ramp_count: f32,
    /// To 64 bytes, a multiple of 16, as an array in a uniform buffer must be.
    pad: f32,
}

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Pod, Zeroable)]
pub(crate) struct KindRampRaw {
    /// Each stop: `.rgb` = linear RGB, `.a` = emissive strength.
    colors: [[f32; 4]; MAX_RAMP_STOPS],
    /// Sorted normalized lifetime positions `t` in `0.0..=1.0`.
    ts: [f32; MAX_RAMP_STOPS],
}

pub(crate) const PARTICLE_BYTES: usize = std::mem::size_of::<ParticleRaw>();
const _: () = assert!(PARTICLE_BYTES == 32);
const _: () = assert!(std::mem::size_of::<KindRaw>() == 64);
const _: () = assert!(std::mem::size_of::<KindRampRaw>() == 80);

/// A living particle as read back from the graphics card (`Renderer::read_particles`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParticleState {
    pub pos: Vec2,
    pub vel: Vec2,
    /// Ticks left.
    pub life: f32,
    pub kind: u8,
    /// Its slot in the particle buffer: below `Particles::capacity()` in the main ring, at or
    /// above it in the streak slice.
    pub slot: usize,
}

/// One shatter or assemble for the spawn pass (shaders/particle_spawn.wgsl).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub(crate) struct ShatterRaw {
    top_left: [f32; 2],
    life: f32,
    ticks: f32,
    sprite: u32,
    base: u32,
    start: u32,
    count: u32,
    kind: u32,
    seed: u32,
    pattern: u32,
    flip: u32,
    a: [f32; 4],
}

/// Sprites that can be shattered or assembled in one frame.
pub const MAX_SHATTERS: usize = 16;
/// How many particle kinds there are.
pub const MAX_KINDS: usize = 64;

fn finite_or(v: f32, default: f32) -> f32 {
    if v.is_finite() { v } else { default }
}

/// One GPU Particle Burst command for `shaders/particle_spawn.wgsl` (64 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub(crate) struct BurstRaw {
    /// `xy` = world pos, `zw` = shape parameters (`radius` / `(angle, spread)` / `half`).
    pos_shape: [f32; 4],
    /// `[speed_min, speed_max, life_min, life_max]`.
    speed_life: [f32; 4],
    /// `[start, count, base, ring_offset]`.
    span: [u32; 4],
    /// `[ring_size, color, kind | (shape << 8), seed]`.
    info: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<BurstRaw>() == 64);
/// Slots in a chunk. Each ring is cut into chunks from its start, its last one perhaps shorter,
/// and the simulation and the draws skip a chunk once every particle written into it is dead.
/// The simulation gives a chunk four workgroups of 256 (shaders/particle_sim.wgsl).
const CHUNK: usize = 1024;
/// Live chunks from which the points are splatted instead of drawn as a point each. The two
/// leave the same picture. The splat costs more to start and less for each particle; as measured,
/// 32 keeps small loads on the cheaper point draw.
const SPLAT_CHUNKS: usize = 32;

/// Simulation steps until a particle with this much life is dead: each step takes one tick
/// off. From 2^24 up, taking one off no longer changes an f32, so it never dies; nor does NaN.
fn steps_to_die(life: f32) -> f64 {
    if life < 16_777_216.0 { life.ceil().max(0.0) as f64 } else { f64::INFINITY }
}

/// The moment on the clock of `Particles::clock` after which a particle written now, living
/// `steps` more, is surely dead, with one step to spare.
fn dead_after(now: f64, steps: f64) -> f64 {
    now + steps + 1.0
}

/// The most steps a piece of a shattered sprite of `size` waits before it leaves, during which
/// its life does not run down: an upper bound of the delays in shaders/particle_spawn.wgsl.
fn most_delay(impulse: Impulse, size: (u32, u32)) -> f64 {
    let (w, h) = (size.0 as f64, size.1 as f64);
    let most = match impulse {
        Impulse::Explode { .. } | Impulse::Slice { .. } => 0.0,
        Impulse::Crumble { row_delay } => h * row_delay.max(0.0) as f64 + 3.0,
        Impulse::BlowAway { wind } => (w + h) * 2.0 / wind.length().max(0.25) as f64 + 4.0,
    };
    most.ceil()
}

/// One ring of slots in the particle buffer, from slot `offset` on, with its cursor and queue.
struct Ring {
    offset: usize,
    size: usize,
    cursor: usize,
    pending: Vec<ParticleRaw>,
    /// For each chunk, the moment on `Particles::clock` after which every particle written
    /// into it is dead.
    dead_after: Vec<f64>,
}

impl Ring {
    fn new(offset: usize, size: usize) -> Ring {
        Ring { offset, size, cursor: 0, pending: Vec::with_capacity(size.min(65_536)), dead_after: vec![0.0; size.div_ceil(CHUNK)] }
    }

    /// Hands out the next `n` slots, overwriting the oldest, and returns the first. `until(range)`
    /// is the step after which the particles in `range` of the `n` are dead.
    fn take(&mut self, n: usize, until: impl Fn(Range<usize>) -> f64) -> usize {
        let first = self.cursor;
        if n == 0 {
            return first;
        }
        let mut i = 0;
        while i < n {
            let slot = (first + i) % self.size;
            let len = (CHUNK - slot % CHUNK).min(self.size - slot).min(n - i);
            // Older particles in the chunk may outlive the new ones.
            let chunk = &mut self.dead_after[slot / CHUNK];
            *chunk = chunk.max(until(i..i + len));
            i += len;
        }
        self.cursor = (first + n) % self.size;
        first
    }

    /// Writes the queued particles into the ring. Returns how many.
    fn flush(&mut self, gpu: &Gpu, buf: &wgpu::Buffer, now: f64) -> usize {
        let pending = std::mem::take(&mut self.pending);
        let n = pending.len().min(self.size);
        let first = self.take(n, |r| pending[r].iter().map(|p| dead_after(now, steps_to_die(p.life))).fold(0.0, f64::max));
        let wrap = n.min(self.size - first);
        if n > 0 {
            gpu.queue.write_buffer(buf, ((self.offset + first) * 32) as u64, bytemuck::cast_slice(&pending[..wrap]));
        }
        if wrap < n {
            gpu.queue.write_buffer(buf, (self.offset * 32) as u64, bytemuck::cast_slice(&pending[wrap..n]));
        }
        self.pending = pending;
        self.pending.clear();
        n
    }
}

pub struct Particles {
    pub(crate) buf: wgpu::Buffer,
    pub(crate) kinds_buf: wgpu::Buffer,
    pub(crate) ramps_buf: wgpu::Buffer,
    pub(crate) shatter_buf: wgpu::Buffer,
    pub(crate) burst_buf: wgpu::Buffer,
    /// The first slot of each chunk in `live`, for the simulation.
    pub(crate) live_buf: wgpu::Buffer,
    shatters: Vec<ShatterRaw>,
    /// For each of `shatters`, the most steps one of its pieces lives.
    shatter_steps: Vec<f64>,
    /// Texels the spawn pass has to look at this frame; zero when nothing was shattered.
    pub(crate) shatter_texels: u32,
    bursts: Vec<BurstRaw>,
    /// For each of `bursts`, the most steps one of its particles lives.
    burst_steps: Vec<f64>,
    /// Total particles the burst pass expands this frame; zero when no bursts were queued.
    burst_count: u32,
    /// The main ring, from slot 0, and the streak slice after it.
    main: Ring,
    streak: Ring,
    kinds: [KindRaw; MAX_KINDS],
    ramps: [KindRampRaw; MAX_KINDS],
    /// One bit for each kind with a streak above 0.
    streak_kinds: u64,
    /// One bit for each kind rendered additively in Pass 9.
    additive_kinds: u64,
    kinds_dirty: bool,
    /// Simulation steps dispatched so far, each counted at the slowest rate of the time
    /// bubbles in its frame: 1 a step without bubbles. A particle's life runs down at least
    /// this fast, so it is the clock a chunk dies by.
    clock: f64,
    /// The slowest rate of this frame's time bubbles, at most 1 (`Bubbles::slowest`).
    pub(crate) slowest: f32,
    /// The first slot of every chunk that may still hold a living particle, in slot order.
    live: Vec<u32>,
    /// Whether the last frame drew the streaks' lines.
    pub(crate) streaks_drawn: bool,
    /// Whether the last frame splatted the points.
    pub(crate) splatted: bool,
    /// Whether the last frame ran the additive particle draw in Pass 9.
    pub(crate) additive_drawn: bool,
    /// Whether any particle data has been written to `buf` since creation or the last `clear_all`.
    dirty: bool,
}

impl Particles {
    pub(crate) fn new(gpu: &Gpu, capacity: usize, streaks: usize) -> Particles {
        let capacity = capacity.max(1);
        let buf = gpu.buffer("particles", ((capacity + streaks) * 32) as u64, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let kinds_buf = gpu.uniform_buffer("particle kinds", (MAX_KINDS * std::mem::size_of::<KindRaw>()) as u64);
        let ramps_buf = gpu.uniform_buffer("particle ramps", (MAX_KINDS * std::mem::size_of::<KindRampRaw>()) as u64);
        let shatter_buf = gpu.uniform_buffer("shatters", (16 + MAX_SHATTERS * std::mem::size_of::<ShatterRaw>()) as u64);
        let burst_buf = gpu.uniform_buffer("particle bursts", (16 + MAX_BURSTS * std::mem::size_of::<BurstRaw>()) as u64);
        let (main, streak) = (Ring::new(0, capacity), Ring::new(capacity, streaks));
        let chunks = main.dead_after.len() + streak.dead_after.len();
        let live_buf = gpu.buffer("live particle chunks", (chunks * 4) as u64, wgpu::BufferUsages::STORAGE);
        let mut p = Particles {
            buf,
            kinds_buf,
            ramps_buf,
            shatter_buf,
            burst_buf,
            live_buf,
            shatters: Vec::with_capacity(MAX_SHATTERS),
            shatter_steps: Vec::with_capacity(MAX_SHATTERS),
            shatter_texels: 0,
            bursts: Vec::with_capacity(MAX_BURSTS),
            burst_steps: Vec::with_capacity(MAX_BURSTS),
            burst_count: 0,
            main,
            streak,
            kinds: [KindRaw::zeroed(); MAX_KINDS],
            ramps: [KindRampRaw::zeroed(); MAX_KINDS],
            streak_kinds: 0,
            additive_kinds: 0,
            kinds_dirty: true,
            clock: 0.0,
            slowest: 1.0,
            live: Vec::with_capacity(chunks),
            streaks_drawn: false,
            splatted: false,
            additive_drawn: false,
            dirty: false,
        };
        for i in 0..MAX_KINDS as u8 {
            p.set_kind(i, ParticleKind::default());
        }
        p
    }

    /// Slots in the main ring.
    pub fn capacity(&self) -> usize {
        self.main.size
    }

    /// Slots in the streak slice, after the main ring (`GfxConfig::max_streaks`).
    pub fn streak_capacity(&self) -> usize {
        self.streak.size
    }

    /// Whether some kind has a streak, so that the line draw runs.
    pub fn any_streaks(&self) -> bool {
        self.streak_kinds != 0
    }

    /// Whether some non-additive kind has a streak, so that the opaque Pass 4 line draw runs.
    pub(crate) fn has_opaque_streaks(&self) -> bool {
        (self.streak_kinds & !self.additive_kinds) != 0
    }

    /// Whether some kind is additive and at least one particle chunk may still hold a living particle.
    pub(crate) fn has_additive_live(&self) -> bool {
        self.additive_kinds != 0 && self.any_live()
    }

    /// Whether some kind is both additive and a streak, and at least one chunk may hold a living particle.
    pub(crate) fn has_additive_streaks_live(&self) -> bool {
        (self.additive_kinds & self.streak_kinds) != 0 && self.any_live()
    }

    /// Whether the last frame drew additive particles in Pass 9 (`translucent`).
    pub fn additive_drawn(&self) -> bool {
        self.additive_drawn
    }

    /// Whether the last frame drew streaks as lines: false while no kind has a streak or no
    /// particle in the streak slice can still be alive.
    ///
    /// The simulation and the draws cover only the chunks of 1024 slots that may still hold a
    /// living particle, so a game that has few alive pays for few.
    pub fn streaks_drawn(&self) -> bool {
        self.streaks_drawn
    }

    /// Whether the last frame splatted the points: each particle wrote itself into its pixel
    /// and one triangle drew the pixels, in place of a point for each particle. The picture is
    /// the same either way; this is the cheaper way from 32 live chunks up.
    pub fn splatted(&self) -> bool {
        self.splatted
    }

    /// Every living particle as it is on the graphics card, with its slot. Slow; for tests.
    pub(crate) fn read_back(&self, gpu: &Gpu) -> Vec<ParticleState> {
        let bytes = gpu.read_buffer(&self.buf, ((self.main.size + self.streak.size) * 32) as u64);
        bytemuck::cast_slice::<u8, ParticleRaw>(&bytes)
            .iter()
            .enumerate()
            .filter(|(_, p)| p.life > 0.0)
            .map(|(slot, p)| ParticleState { pos: p.pos.into(), vel: p.vel.into(), life: p.life, kind: (p.kind & 63) as u8, slot })
            .collect()
    }

    /// Sets what a kind (0 to 63; higher numbers wrap) does. A kind's `streak` decides where
    /// its particles are spawned from then on; those already alive stay where they are.
    pub fn set_kind(&mut self, id: u8, k: ParticleKind) {
        let id = (id as usize) % MAX_KINDS;
        if k.streak > 0.0 {
            self.streak_kinds |= 1 << id;
        } else {
            self.streak_kinds &= !(1 << id);
        }
        if k.additive {
            self.additive_kinds |= 1 << id;
        } else {
            self.additive_kinds &= !(1 << id);
        }
        let ramp_count = k.ramp.map_or(0.0, |r| r.len() as f32);
        let ramp_raw = k.ramp.map_or_else(KindRampRaw::zeroed, ramp_to_raw);
        let raw = KindRaw {
            gravity: k.gravity,
            drag: k.drag,
            bounce: k.bounce,
            friction: k.friction,
            emissive: k.emissive,
            fade: k.fade_ticks,
            collide: if k.collide { 1.0 } else { 0.0 },
            layer: k.layer as f32,
            wind: k.wind.clamp(0.0, 1.0),
            streak: k.streak.max(0.0),
            hit_life: k.hit_life.max(0.0),
            fluid: k.fluid.clamp(0.0, 1.0),
            flutter: k.flutter.max(0.0),
            additive: if k.additive { 1.0 } else { 0.0 },
            ramp_count,
            pad: 0.0,
        };
        // Uploaded again only when it changed.
        if self.kinds[id] != raw || self.ramps[id] != ramp_raw {
            self.kinds[id] = raw;
            self.ramps[id] = ramp_raw;
            self.kinds_dirty = true;
        }
    }

    /// Queues a particle: into the streak slice if its kind has a streak and there is a
    /// slice, else into the main ring. If more are queued in one frame than the queue holds,
    /// the extras are dropped.
    pub fn spawn(&mut self, s: Spawn) {
        let kind = s.kind as u32 % MAX_KINDS as u32;
        let queue = if self.streak.size > 0 && self.streak_kinds & (1 << kind) != 0 { &mut self.streak.pending } else { &mut self.main.pending };
        if queue.len() < queue.capacity() {
            queue.push(ParticleRaw {
                pos: s.pos.into(),
                vel: s.vel.into(),
                color: u32::from_le_bytes([s.rgb[0], s.rgb[1], s.rgb[2], 255]),
                life: s.life,
                kind,
                age: 0.0,
            });
        }
    }

    /// Queues a sprite for the spawn pass. `top_left` is where its first texel was drawn,
    /// `size` its width and height, `opaque` how many of its texels are opaque; `ticks` is
    /// zero to shatter and the time until whole to assemble. Returns the number of particles,
    /// or zero if this frame's list is full or the sprite has more texels than there are particles.
    pub(crate) fn queue_shatter(&mut self, s: &Shatter, top_left: Vec2, size: (u32, u32), opaque: u32, ticks: u32) -> u32 {
        let count = size.0 * size.1;
        if self.shatters.len() >= MAX_SHATTERS || count as usize > self.main.size {
            return 0;
        }
        let (pattern, a) = match s.impulse {
            Impulse::Explode { origin, speed } => (0, [origin.x, origin.y, speed, 0.0]),
            Impulse::Slice { dir, speed } => {
                let dir = dir.try_normalize().unwrap_or(Vec2::X);
                (1, [dir.x, dir.y, speed, 0.0])
            }
            Impulse::Crumble { row_delay } => (2, [row_delay.max(0.0), 0.0, 0.0, 0.0]),
            Impulse::BlowAway { wind } => (3, [wind.x, wind.y, 0.0, 0.0]),
        };
        let life = s.life.max(1.0);
        // Assembling pieces live `ticks + 1` and run down from the start.
        let steps = if ticks == 0 { steps_to_die(life) + most_delay(s.impulse, size) } else { ticks as f64 + 1.0 };
        self.shatter_steps.push(steps);
        self.shatters.push(ShatterRaw {
            top_left: top_left.into(),
            life,
            ticks: ticks as f32,
            sprite: s.sprite.0 as u32,
            base: 0,  // set when the ring slots are handed out, in `flush`
            start: 0, // likewise
            count,
            kind: s.kind as u32 % MAX_KINDS as u32,
            seed: s.seed,
            pattern,
            flip: s.flip_x as u32 | (s.flip_y as u32) << 1,
            a,
        });
        opaque
    }

    /// Total particles expanded by the GPU Particle Burst pass in the last flushed frame.
    pub fn burst_count(&self) -> u32 {
        self.burst_count
    }

    /// Queues a GPU Particle Burst for the next `flush`. Returns `false` if this frame's
    /// `MAX_BURSTS` staging list is full. A burst with `count == 0` is a no-op returning `true`.
    pub(crate) fn queue_burst(&mut self, b: &Burst) -> bool {
        if b.count == 0 {
            return true;
        }
        if self.bursts.len() >= MAX_BURSTS {
            return false;
        }
        let pos = b.sanitized_pos();
        let (shape_id, shape_a) = match b.shape {
            BurstShape::Point => (0u32, [0.0, 0.0]),
            BurstShape::Circle { radius } => (1u32, [finite_or(radius, 0.0).max(0.0), 0.0]),
            BurstShape::Ring { radius } => (2u32, [finite_or(radius, 0.0).max(0.0), 0.0]),
            BurstShape::Cone { angle, spread } => (3u32, [finite_or(angle, 0.0), finite_or(spread, 0.0).max(0.0)]),
            BurstShape::Box { half } => (4u32, [finite_or(half.x, 0.0).abs(), finite_or(half.y, 0.0).abs()]),
        };
        let s0 = finite_or(b.speed.0, 0.0).max(0.0);
        let s1 = finite_or(b.speed.1, s0).max(0.0);
        let (speed_min, speed_max) = if s0 <= s1 { (s0, s1) } else { (s1, s0) };
        let l0 = finite_or(b.life.0, 0.0).max(0.0);
        let l1 = finite_or(b.life.1, l0).max(0.0);
        let (life_min, life_max) = if l0 <= l1 { (l0, l1) } else { (l1, l0) };
        let kind = b.kind as u32 % MAX_KINDS as u32;
        let color = u32::from_le_bytes([b.rgb[0], b.rgb[1], b.rgb[2], 255]);
        self.burst_steps.push(steps_to_die(life_max));
        self.bursts.push(BurstRaw {
            pos_shape: [pos.x, pos.y, shape_a[0], shape_a[1]],
            speed_life: [speed_min, speed_max, life_min, life_max],
            span: [0, b.count, 0, 0], // start, base, ring_offset filled in `flush`
            info: [0, color, kind | (shape_id << 8), b.seed],
        });
        true
    }

    /// Writes queued particles into the ring, overwriting the oldest slots, hands the slots
    /// after them to the sprites that were shattered and the Particle Bursts, and uploads the
    /// chunks that may hold a living particle for this frame's simulation.
    pub(crate) fn flush(&mut self, gpu: &Gpu) {
        if self.kinds_dirty {
            gpu.queue.write_buffer(&self.kinds_buf, 0, bytemuck::cast_slice(&self.kinds));
            gpu.queue.write_buffer(&self.ramps_buf, 0, bytemuck::cast_slice(&self.ramps));
            self.kinds_dirty = false;
        }
        let main_written = self.main.flush(gpu, &self.buf, self.clock);
        let streak_written = self.streak.flush(gpu, &self.buf, self.clock);
        if main_written > 0 || streak_written > 0 {
            self.dirty = true;
        }
        // A shattered sprite takes one slot per texel, opaque or not. The spawn pass fills the
        // opaque ones and leaves the others as they are.
        self.shatter_texels = 0;
        if !self.shatters.is_empty() {
            self.dirty = true;
            for (s, &steps) in self.shatters.iter_mut().zip(&self.shatter_steps) {
                let until = dead_after(self.clock, steps);
                s.base = self.main.take(s.count as usize, |_| until) as u32;
                s.start = self.shatter_texels;
                self.shatter_texels += s.count;
            }
            // The pieces go in the main ring, which wraps at its own end, before the slice.
            gpu.queue.write_buffer(&self.shatter_buf, 0, bytemuck::cast_slice(&[self.shatters.len() as u32, self.main.size as u32, 0, 0]));
            gpu.queue.write_buffer(&self.shatter_buf, 16, bytemuck::cast_slice(&self.shatters));
            self.shatters.clear();
            self.shatter_steps.clear();
        }
        // Particle Bursts route streak kinds into the streak slice and others into the main ring.
        self.burst_count = 0;
        if !self.bursts.is_empty() {
            self.dirty = true;
            let streak_kinds = self.streak_kinds;
            for (b, &steps) in self.bursts.iter_mut().zip(&self.burst_steps) {
                let kind = b.info[2] & 63;
                let ring = if self.streak.size > 0 && streak_kinds & (1u64 << kind) != 0 { &mut self.streak } else { &mut self.main };
                let count = (b.span[1] as usize).min(ring.size);
                let until = dead_after(self.clock, steps);
                b.span[0] = self.burst_count;
                b.span[1] = count as u32;
                b.span[2] = ring.take(count, |_| until) as u32;
                b.span[3] = ring.offset as u32;
                b.info[0] = ring.size as u32;
                self.burst_count += count as u32;
            }
            gpu.queue.write_buffer(&self.burst_buf, 0, bytemuck::cast_slice(&[self.bursts.len() as u32, 0, 0, 0]));
            gpu.queue.write_buffer(&self.burst_buf, 16, bytemuck::cast_slice(&self.bursts));
            self.bursts.clear();
            self.burst_steps.clear();
        }
        self.find_live();
        if !self.live.is_empty() {
            gpu.queue.write_buffer(&self.live_buf, 0, bytemuck::cast_slice(&self.live));
        }
    }

    fn find_live(&mut self) {
        self.live.clear();
        for ring in [&self.main, &self.streak] {
            let live = ring.dead_after.iter().enumerate().filter(|&(_, &d)| d > self.clock);
            self.live.extend(live.map(|(c, _)| (ring.offset + c * CHUNK) as u32));
        }
    }

    /// Whether any chunk may still hold a living particle.
    pub(crate) fn any_live(&self) -> bool {
        !self.live.is_empty()
    }

    /// Whether to splat this frame's points. A key holds a slot plus one in 24 bits, so
    /// larger buffers keep the point draw.
    pub(crate) fn splats(&self) -> bool {
        self.live.len() >= SPLAT_CHUNKS && self.main.size + self.streak.size < 1 << 24
    }

    /// Workgroups for one simulation step over the chunks uploaded by `flush`.
    pub(crate) fn sim_groups(&self) -> u32 {
        (self.live.len() * (CHUNK / 256)) as u32
    }

    /// Counts `steps` simulation steps as dispatched, and drops the chunks they killed.
    pub(crate) fn stepped(&mut self, steps: u32) {
        self.clock += steps as f64 * self.slowest.clamp(0.0, 1.0) as f64;
        self.find_live();
    }

    /// The slots to draw, at or after slot `from`, as runs of chunks that may hold a living particle.
    pub(crate) fn live_runs(&self, from: u32) -> impl Iterator<Item = Range<u32>> + '_ {
        let capacity = self.main.size as u32;
        let end = move |first: u32| (first + CHUNK as u32).min(if first < capacity { capacity } else { capacity + self.streak.size as u32 });
        let mut chunks = self.live.iter().filter(move |&&first| first >= from).map(move |&first| first..end(first)).peekable();
        std::iter::from_fn(move || {
            let mut run = chunks.next()?;
            while let Some(next) = chunks.next_if(|c| c.start == run.end) {
                run.end = next.end;
            }
            Some(run)
        })
    }

    /// Whether any CPU-queued spawns, shatters, or bursts have not yet been flushed to the GPU.
    #[cfg(feature = "save")]
    pub(crate) fn has_pending(&self) -> bool {
        !self.main.pending.is_empty() || !self.streak.pending.is_empty() || !self.shatters.is_empty() || !self.bursts.is_empty()
    }

    /// Whether any pending sprite shatters are queued (which need the atlas flushed first).
    #[cfg(feature = "save")]
    pub(crate) fn has_pending_shatters(&self) -> bool {
        !self.shatters.is_empty()
    }

    /// Total GPU particle buffer size in bytes (main ring + streak slice).
    #[cfg(feature = "save")]
    pub(crate) fn buffer_bytes(&self) -> u64 {
        ((self.main.size + self.streak.size) * PARTICLE_BYTES) as u64
    }

    /// Current write cursors of the main ring and the streak slice.
    #[cfg(feature = "save")]
    pub(crate) fn cursors(&self) -> (u32, u32) {
        (self.main.cursor as u32, self.streak.cursor as u32)
    }

    /// First slot of every chunk that may still hold a living particle.
    #[cfg(feature = "save")]
    pub(crate) fn live_chunks(&self) -> &[u32] {
        &self.live
    }

    /// Clears all live particles, cursors, chunk liveness timers, and pending queues.
    /// Zeroes the GPU particle buffer only if particles have been written since creation or the last clear.
    pub(crate) fn clear_all(&mut self, gpu: &Gpu) {
        self.main.pending.clear();
        self.streak.pending.clear();
        self.shatters.clear();
        self.shatter_steps.clear();
        self.shatter_texels = 0;
        self.bursts.clear();
        self.burst_steps.clear();
        self.burst_count = 0;
        self.main.cursor = 0;
        self.streak.cursor = 0;
        self.clock = 0.0;
        self.main.dead_after.fill(0.0);
        self.streak.dead_after.fill(0.0);
        self.live.clear();
        self.streaks_drawn = false;
        self.splatted = false;
        self.additive_drawn = false;
        if self.dirty {
            let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("clear particles") });
            enc.clear_buffer(&self.buf, 0, None);
            gpu.queue.submit([enc.finish()]);
            self.dirty = false;
        }
    }

    /// Validates a `ParticlesSave` against this renderer's particle capacities before mutating state (rule R10).
    #[cfg(feature = "save")]
    pub(crate) fn validate_save(&self, ps: &crate::gpu_save::ParticlesSave) -> Result<(), String> {
        let cap = ps.capacity as usize;
        let streaks = ps.max_streaks as usize;
        if cap != self.main.size || streaks != self.streak.size {
            return Err(format!(
                "particle save capacity ({cap} main, {streaks} streaks) does not match renderer ({} main, {} streaks)",
                self.main.size, self.streak.size
            ));
        }
        let expected_bytes = cap
            .checked_add(streaks)
            .and_then(|n| n.checked_mul(PARTICLE_BYTES))
            .ok_or_else(|| "particle save size overflow".to_string())?;
        if ps.raw_bytes.len() != expected_bytes {
            return Err(format!("particle save byte length {} does not match expected {expected_bytes}", ps.raw_bytes.len()));
        }
        if ps.cursor >= ps.capacity {
            return Err(format!("particle save cursor {} out of range for capacity {}", ps.cursor, ps.capacity));
        }
        if (ps.max_streaks > 0 && ps.streak_cursor >= ps.max_streaks) || (ps.max_streaks == 0 && ps.streak_cursor != 0) {
            return Err(format!("particle save streak_cursor {} out of range for max_streaks {}", ps.streak_cursor, ps.max_streaks));
        }
        let total = ps.capacity + ps.max_streaks;
        for &first in &ps.live_chunks {
            let valid = if first < ps.capacity {
                (first as usize).is_multiple_of(CHUNK)
            } else {
                first < total && ((first - ps.capacity) as usize).is_multiple_of(CHUNK)
            };
            if !valid {
                return Err(format!("particle save live chunk offset {first} is out of range or misaligned"));
            }
        }
        Ok(())
    }

    /// Uploads a pre-validated `ParticlesSave` into the GPU buffer and restores cursors and chunk liveness.
    #[cfg(feature = "save")]
    pub(crate) fn restore_from_save(&mut self, gpu: &Gpu, ps: &crate::gpu_save::ParticlesSave) {
        self.main.pending.clear();
        self.streak.pending.clear();
        self.shatters.clear();
        self.shatter_steps.clear();
        self.shatter_texels = 0;
        self.bursts.clear();
        self.burst_steps.clear();
        self.burst_count = 0;

        gpu.queue.write_buffer(&self.buf, 0, &ps.raw_bytes);
        self.main.cursor = ps.cursor as usize;
        self.streak.cursor = ps.streak_cursor as usize;
        self.clock = 0.0;
        self.main.dead_after.fill(0.0);
        self.streak.dead_after.fill(0.0);

        for slot in 0..self.main.size {
            let p: ParticleRaw = bytemuck::pod_read_unaligned(&ps.raw_bytes[slot * PARTICLE_BYTES..(slot + 1) * PARTICLE_BYTES]);
            if p.life > 0.0 {
                let delay = if p.age < 0.0 { (-p.age as f64).ceil() } else { 0.0 };
                let until = dead_after(0.0, steps_to_die(p.life) + delay);
                let c = slot / CHUNK;
                self.main.dead_after[c] = self.main.dead_after[c].max(until);
            }
        }
        let main_slots = self.main.size;
        for slot in 0..self.streak.size {
            let abs = main_slots + slot;
            let p: ParticleRaw = bytemuck::pod_read_unaligned(&ps.raw_bytes[abs * PARTICLE_BYTES..(abs + 1) * PARTICLE_BYTES]);
            if p.life > 0.0 {
                let delay = if p.age < 0.0 { (-p.age as f64).ceil() } else { 0.0 };
                let until = dead_after(0.0, steps_to_die(p.life) + delay);
                let c = slot / CHUNK;
                self.streak.dead_after[c] = self.streak.dead_after[c].max(until);
            }
        }
        for &first in &ps.live_chunks {
            let first = first as usize;
            if first < self.main.size {
                let c = first / CHUNK;
                self.main.dead_after[c] = self.main.dead_after[c].max(1.0);
            } else {
                let c = (first - self.main.size) / CHUNK;
                self.streak.dead_after[c] = self.streak.dead_after[c].max(1.0);
            }
        }
        self.find_live();
        if !self.live.is_empty() {
            gpu.queue.write_buffer(&self.live_buf, 0, bytemuck::cast_slice(&self.live));
        }
        self.dirty = true;
        self.streaks_drawn = false;
        self.splatted = false;
        self.additive_drawn = false;
    }
}

impl ParticleSink for Particles {
    fn set_kind(&mut self, id: u8, kind: ParticleKind) {
        Particles::set_kind(self, id, kind);
    }
    fn spawn(&mut self, s: Spawn) {
        Particles::spawn(self, s);
    }
}
