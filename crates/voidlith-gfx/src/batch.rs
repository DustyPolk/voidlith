//! Static batches (SPEC 8.6): sprites given to the graphics card once and drawn every frame
//! with no work on the CPU for each sprite. A batch is sorted into chunks of `BATCH_CHUNK`
//! pixels, a grid for each layer it uses, and a frame draws only the chunks that touch the
//! view.

use super::atlas::{Atlas, Sprite};
use super::custom_material::{MaterialId, MaterialMark, Materials};
use super::frame::{Frame, FxEntry, OUTLINE, SWAY, SpriteBuilder, SpriteInstance, Sway, TRANSFORM, WOBBLE};
use super::gpu::Gpu;
use glam::Vec2;

/// The side of a batch's chunks, in world pixels.
pub const BATCH_CHUNK: u32 = 256;
/// How many batches the renderer keeps at once.
pub const MAX_BATCHES: usize = 64;
/// How many effect entries one batch holds: an entry's index is 16 bits.
pub const MAX_BATCH_FX: usize = 1 << 16;
/// How many chunks one layer of a batch may span, empty ones too: 1,024 by 1,024 chunks is
/// 262,144 pixels a side.
pub const MAX_BATCH_CHUNKS: usize = 1 << 20;

/// A batch the renderer keeps (`Renderer::static_batch`), until `Renderer::remove_batch`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BatchId {
    slot: u16,
    generation: u16,
}

/// Sprites recorded for a static batch: scenery that does not move. Record them as in a
/// frame, with every setting a sprite has, then hand the list to `Renderer::static_batch`,
/// which copies it to the graphics card; the list can then be dropped or reused.
pub struct StaticBatch {
    sprites: Vec<SpriteInstance>,
    fx: Vec<FxEntry>,
    silhouettes: Vec<u32>,
    materials: Vec<MaterialMark>,
    scratch: SpriteInstance,
    dropped: u32,
}

impl Default for StaticBatch {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticBatch {
    pub fn new() -> StaticBatch {
        StaticBatch {
            sprites: Vec::new(),
            fx: vec![FxEntry::IDENTITY],
            silhouettes: Vec::new(),
            materials: Vec::new(),
            scratch: SpriteInstance { pos: [0.0; 2], sprite: 0, fx: 0, layer: 0, order: 0, flags: 0, opacity: 255 },
            dropped: 0,
        }
    }

    /// Adds a sprite at `pos` in the world, as `Frame::sprite` draws one. Every setting of
    /// the builder is kept: layer, order, flips, light, shadow, opacity, custom material and
    /// every effect. The effects that move (wobble, sway in the wind, a trail) move on the
    /// graphics card.
    pub fn sprite(&mut self, sprite: Sprite, pos: Vec2) -> SpriteBuilder<'_> {
        self.sprites.reserve(1);
        self.silhouettes.reserve(1);
        let inst = SpriteInstance { pos: pos.into(), sprite: sprite.0, fx: 0, layer: 0, order: 0, flags: 0, opacity: 255 };
        Frame::push(&mut self.sprites, &mut self.scratch, &mut self.fx, MAX_BATCH_FX, &mut self.dropped, inst, Some(&mut self.silhouettes), None, Some(&mut self.materials))
    }

    /// Adds a sprite built by hand. It takes no effect entry: its `fx` is set to 0.
    pub fn raw(&mut self, mut inst: SpriteInstance) {
        inst.fx = 0;
        self.sprites.push(inst);
    }

    pub fn len(&self) -> usize {
        self.sprites.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sprites.is_empty()
    }

    /// Effect settings that found no room: more than `MAX_BATCH_FX` sprites with effects.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Empties the list to record another batch, keeping its memory.
    pub fn clear(&mut self) {
        self.sprites.clear();
        self.fx.truncate(1);
        self.silhouettes.clear();
        self.materials.clear();
        self.dropped = 0;
    }
}

/// The chunks of one `(layer, material)` bucket of a batch. Its sprites lie in the batch's
/// buffer from chunk to chunk, row by row, so a run of chunks in a row is one draw.
struct Grid {
    layer: u8,
    material: Option<MaterialId>,
    /// The first chunk's column and row, and how many there are.
    x0: i32,
    y0: i32,
    w: u32,
    h: u32,
    /// Where each chunk's sprites start in the batch's buffer, and one past the last:
    /// `w × h + 1` entries. The same for the sprites drawn again as silhouettes.
    starts: Vec<u32>,
    silhouette_starts: Vec<u32>,
    /// How far a sprite's pixels reach from its position, at most, without sway; and the
    /// largest sway amount, which the wind of the frame turns into pixels.
    reach: Vec2,
    sway: f32,
    /// The chunks the last cull found in view: columns and rows from and to (exclusive).
    view: [u32; 4],
}

pub(super) struct GpuBatch {
    generation: u16,
    instances: wgpu::Buffer,
    silhouettes: Option<wgpu::Buffer>,
    fx: wgpu::Buffer,
    pub(super) bind: wgpu::BindGroup,
    grids: Vec<Grid>,
}

/// Every batch the renderer keeps.
#[derive(Default)]
pub(super) struct Batches {
    slots: Vec<Option<GpuBatch>>,
    generations: Vec<u16>,
    /// Chunks that held a sprite and were drawn in the last frame, and the draw calls.
    pub(super) chunks_drawn: u32,
    pub(super) draws: u32,
}

/// How far the pixels of sprite `inst` reach from its position, at most, along each axis.
fn reach(atlas: &Atlas, inst: &SpriteInstance, fx: &FxEntry) -> Vec2 {
    let ((w, h), (px, py)) = atlas.extent(Sprite(inst.sprite)).unwrap_or(((0, 0), (0, 0)));
    // A flipped sprite's pivot is mirrored, so either side can face either way.
    let m = Vec2::new((px.abs()).max((w as i32 - px).abs()) as f32, (py.abs()).max((h as i32 - py).abs()) as f32);
    let mut grow = 0.0;
    if inst.flags & OUTLINE != 0 && fx.outline[3] > 1.5 {
        grow += 1.0;
    }
    let mut r = m;
    if inst.flags & TRANSFORM != 0 {
        let [a, b, c, d] = fx.transform;
        r = Vec2::new(a.abs() * m.x + b.abs() * m.y, c.abs() * m.x + d.abs() * m.y);
        if inst.flags & WOBBLE != 0 {
            grow += (fx.more[1].abs() * Vec2::new(a, c).length().max(Vec2::new(b, d).length())).ceil();
        }
    } else if inst.flags & WOBBLE != 0 {
        grow += fx.more[1].abs().ceil();
    }
    // One more for rounding the position to a pixel.
    r + Vec2::splat(grow + 1.0)
}

impl Batches {
    /// Sorts `batch` into chunks and gives it to the graphics card.
    pub(super) fn add(&mut self, gpu: &Gpu, atlas: &Atlas, batch: &StaticBatch, bind: impl Fn(&wgpu::Buffer) -> wgpu::BindGroup) -> Result<BatchId, String> {
        let slot = match self.slots.iter().position(Option::is_none) {
            Some(i) => i,
            None if self.slots.len() < MAX_BATCHES => {
                self.slots.push(None);
                self.generations.push(0);
                self.slots.len() - 1
            }
            None => return Err(format!("static batch: all {MAX_BATCHES} batches are in use; remove one first")),
        };
        let chunk = BATCH_CHUNK as f32;
        let cell = |i: &SpriteInstance| ((i.pos[0] / chunk).floor() as i64, (i.pos[1] / chunk).floor() as i64);
        if let Some(i) = batch.sprites.iter().find(|i| !i.pos[0].is_finite() || !i.pos[1].is_finite()) {
            return Err(format!("static batch: a sprite's position is not a number: {:?}", i.pos));
        }
        let mat_of = (!batch.materials.is_empty()).then(|| {
            let mut v = vec![None::<MaterialId>; batch.sprites.len()];
            for m in &batch.materials {
                if let Some(slot) = v.get_mut(m.index as usize) {
                    *slot = Some(m.material);
                }
            }
            v
        });
        let material_of = |i: u32| mat_of.as_ref().and_then(|v| v[i as usize]);
        let mut order: Vec<u32> = (0..batch.sprites.len() as u32).collect();
        order.sort_by_key(|&i| {
            let s = &batch.sprites[i as usize];
            let (x, y) = cell(s);
            (material_of(i).map(|m| m.0), s.layer, y, x)
        });
        let mut silhouette = vec![false; batch.sprites.len()];
        for &i in &batch.silhouettes {
            silhouette[i as usize] = true;
        }

        let mut grids = Vec::new();
        let mut sorted = Vec::with_capacity(batch.sprites.len());
        let mut shadows = Vec::new();
        let mut run = 0;
        while run < order.len() {
            let layer = batch.sprites[order[run] as usize].layer;
            let material = material_of(order[run]);
            let end = run + order[run..].iter().position(|&i| batch.sprites[i as usize].layer != layer || material_of(i) != material).unwrap_or(order.len() - run);
            let members = &order[run..end];
            let (mut lo, mut hi) = ((i64::MAX, i64::MAX), (i64::MIN, i64::MIN));
            let (mut r, mut sway) = (Vec2::ZERO, 0.0f32);
            for &i in members {
                let s = &batch.sprites[i as usize];
                let (x, y) = cell(s);
                (lo, hi) = ((lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y)));
                let fx = &batch.fx[s.fx as usize];
                r = r.max(reach(atlas, s, fx));
                if s.flags & SWAY != 0 && s.flags & TRANSFORM == 0 {
                    sway = sway.max(Sway::reach(fx));
                }
            }
            let (w, h) = ((hi.0 - lo.0 + 1) as u64, (hi.1 - lo.1 + 1) as u64);
            if w * h > MAX_BATCH_CHUNKS as u64 || lo.0 < i32::MIN as i64 || hi.0 > i32::MAX as i64 || lo.1 < i32::MIN as i64 || hi.1 > i32::MAX as i64 {
                return Err(format!("static batch: layer {layer} spans {w} by {h} chunks of {BATCH_CHUNK} pixels, more than {MAX_BATCH_CHUNKS}; split it into batches"));
            }
            let (w, h) = (w as u32, h as u32);
            let mut starts = vec![0u32; (w * h + 1) as usize];
            let mut silhouette_starts = vec![0u32; (w * h + 1) as usize];
            let mut k = 0usize;
            for &i in members {
                let s = &batch.sprites[i as usize];
                let (x, y) = cell(s);
                let c = ((y - lo.1) as u32 * w + (x - lo.0) as u32) as usize;
                // Members come chunk by chunk, so every chunk up to this one starts here.
                while k <= c {
                    starts[k] = sorted.len() as u32;
                    silhouette_starts[k] = shadows.len() as u32;
                    k += 1;
                }
                sorted.push(*s);
                if silhouette[i as usize] {
                    shadows.push(*s);
                }
            }
            for c in k..starts.len() {
                starts[c] = sorted.len() as u32;
                silhouette_starts[c] = shadows.len() as u32;
            }
            grids.push(Grid { layer, material, x0: lo.0 as i32, y0: lo.1 as i32, w, h, starts, silhouette_starts, reach: r, sway, view: [0; 4] });
            run = end;
        }

        let limit = gpu.device.limits().max_buffer_size;
        let bytes = (sorted.len().max(1) * 16) as u64;
        if bytes > limit {
            return Err(format!("static batch: {} sprites need {bytes} bytes, more than the graphics card's {limit}", sorted.len()));
        }
        let instances = gpu.buffer("static batch", bytes, wgpu::BufferUsages::VERTEX);
        gpu.queue.write_buffer(&instances, 0, bytemuck::cast_slice(&sorted));
        let fx = gpu.buffer("static batch fx", (batch.fx.len() * super::frame::FX_ENTRY_BYTES) as u64, wgpu::BufferUsages::STORAGE);
        gpu.queue.write_buffer(&fx, 0, bytemuck::cast_slice(&batch.fx));
        let silhouettes = (!shadows.is_empty()).then(|| {
            let b = gpu.buffer("static batch silhouettes", (shadows.len() * 16) as u64, wgpu::BufferUsages::VERTEX);
            gpu.queue.write_buffer(&b, 0, bytemuck::cast_slice(&shadows));
            b
        });
        let generation = self.generations[slot].wrapping_add(1);
        self.generations[slot] = generation;
        self.slots[slot] = Some(GpuBatch { generation, bind: bind(&fx), instances, silhouettes, fx, grids });
        Ok(BatchId { slot: slot as u16, generation })
    }

    /// Frees a batch. False if it was already removed.
    pub(super) fn remove(&mut self, id: BatchId) -> bool {
        match self.slots.get_mut(id.slot as usize) {
            Some(s) if s.as_ref().is_some_and(|b| b.generation == id.generation) => {
                *s = None;
                true
            }
            _ => false,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    pub(super) fn has_silhouettes(&self) -> bool {
        self.slots.iter().flatten().any(|b| b.silhouettes.is_some())
    }

    /// Makes every batch's bind group again, when the atlas's textures change.
    pub(super) fn rebind(&mut self, bind: impl Fn(&wgpu::Buffer) -> wgpu::BindGroup) {
        for b in self.slots.iter_mut().flatten() {
            b.bind = bind(&b.fx);
        }
    }

    /// Finds the chunks in view. `origin` is the world position of the internal image's
    /// top-left, `internal` its size, `zoom` the camera zoom factor, `layers` the layer table
    /// (its parallax first) and `wind` the most the wind can push a row of a swaying sprite
    /// for each unit of sway.
    pub(super) fn cull(&mut self, origin: Vec2, internal: Vec2, zoom: f32, layers: &[[f32; 4]], wind: f32) {
        let chunk = BATCH_CHUNK as f32;
        let world_internal = internal / zoom.max(1e-3);
        let (mut chunks, mut draws) = (0, 0);
        for g in self.slots.iter_mut().flatten().flat_map(|b| b.grids.iter_mut()) {
            let l = layers[g.layer as usize];
            // The world position at the internal image's top-left on this layer, expanded by 1 px
            // so both pixel-snapped and continuous sub-pixel modes never cull a boundary chunk.
            let at = origin * Vec2::new(l[0], l[1]);
            let reach = g.reach + Vec2::new((g.sway * wind).ceil() + 1.0, 1.0);
            let (lo, hi) = (at - reach, at + world_internal + reach);
            let span = |a: f32, b: f32, first: i32, n: u32| {
                let from = ((a / chunk).floor() as i64 - first as i64).clamp(0, n as i64) as u32;
                let to = ((b / chunk).floor() as i64 + 1 - first as i64).clamp(0, n as i64) as u32;
                (from, to.max(from))
            };
            let (x0, x1) = span(lo.x, hi.x, g.x0, g.w);
            let (y0, y1) = span(lo.y, hi.y, g.y0, g.h);
            g.view = [x0, y0, x1, y1];
            for y in y0..y1 {
                let row = (y * g.w) as usize;
                let (a, b) = (row + x0 as usize, row + x1 as usize);
                if g.starts[a] < g.starts[b] {
                    draws += 1;
                }
                chunks += (a..b).filter(|&c| g.starts[c] < g.starts[c + 1]).count() as u32;
            }
        }
        (self.chunks_drawn, self.draws) = (chunks, draws);
    }

    /// Draws the chunks the last cull found, with `default_pipe` (or the silhouette pipeline
    /// when `silhouettes` is true) already set. Grids with a custom material bind the live
    /// pipeline and `@group(3)` Material Uniform from `materials`; plain grids do no extra
    /// pipeline switches. With `silhouettes`, draws the silhouette copies without changing the
    /// active silhouette pipeline.
    pub(super) fn draw<'p>(&'p self, pass: &mut wgpu::RenderPass<'p>, silhouettes: bool, materials: &'p Materials, default_pipe: &'p wgpu::RenderPipeline) {
        let mut active_material: Option<MaterialId> = None;
        for b in self.slots.iter().flatten() {
            let buf = if silhouettes {
                match &b.silhouettes {
                    Some(s) => s,
                    None => continue,
                }
            } else {
                &b.instances
            };
            pass.set_bind_group(1, &b.bind, &[]);
            pass.set_vertex_buffer(0, buf.slice(..));
            for g in &b.grids {
                let starts = if silhouettes { &g.silhouette_starts } else { &g.starts };
                let [x0, y0, x1, y1] = g.view;
                let mut pipe_set = false;
                for y in y0..y1 {
                    let row = (y * g.w) as usize;
                    let (from, to) = (starts[row + x0 as usize], starts[row + x1 as usize]);
                    if from < to {
                        if !silhouettes && !pipe_set {
                            let target = g.material.filter(|&id| materials.sprite_pipe_and_bg(id).is_some());
                            if target != active_material {
                                if let Some((pipe, bg)) = target.and_then(|id| materials.sprite_pipe_and_bg(id)) {
                                    pass.set_pipeline(pipe);
                                    pass.set_bind_group(3, bg, &[]);
                                } else {
                                    pass.set_pipeline(default_pipe);
                                }
                                active_material = target;
                            }
                            pipe_set = true;
                        }
                        pass.draw(0..4, from..to);
                    }
                }
            }
        }
    }
}
