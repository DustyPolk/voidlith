//! Persistent paint layers (SPEC.md section 13.2): world-space textures that keep what is
//! stamped into them, laid over the albedo of the scene layers that receive them.
//!
//! A paint layer is made of 256x256 chunks, each one layer of a single texture array (the
//! pool), created on first write and evicted least recently used. Stamps are queued from
//! `update` and drawn once, at the next render, one render pass per chunk they touch.

use super::atlas::{Atlas, Sprite};
use super::engine_shaders::Build;
use super::gpu::Gpu;
use super::timing::GpuTimer;
use voidlith_sim::color::Color;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use std::collections::HashMap;
use wgpu::TextureFormat as Fmt;

/// Paint layers are numbered 1 to this; 0 means none.
pub const MAX_PAINT_LAYERS: u8 = 4;
/// The side of a chunk, in pixels.
pub const PAINT_CHUNK: i32 = 256;
/// Room for the pieces stamps are cut into where they cross chunk edges: this many per stamp
/// of `GfxConfig::max_paint_stamps`.
const PIECES_PER_STAMP: usize = 4;
/// The view grid's header in `i32`s: its size, padding, and where each layer's grid starts.
const HEADER: usize = 4 + 2 * MAX_PAINT_LAYERS as usize;
const FORMAT: Fmt = Fmt::Rgba8UnormSrgb;

/// How a stamp changes the paint under it. Paint is stored premultiplied: a colour and a
/// coverage, where coverage 0 shows the layer underneath unchanged.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum PaintMode {
    /// Lays the sprite over the paint ("over").
    #[default]
    Draw,
    /// Takes paint away where the sprite covers, as much as its coverage.
    Erase,
    /// Lays black over the paint at the sprite's coverage, so the layer underneath darkens.
    Darken,
    /// Recolours paint that is already there, keeping its coverage. Leaves bare ground alone.
    Tint,
}

/// One stamp: a sprite placed exactly as `frame.sprite(sprite, pos)` places it, its pivot
/// on `pos`.
#[derive(Copy, Clone, Debug)]
pub struct Paint {
    pub sprite: Sprite,
    pub pos: Vec2,
    pub mode: PaintMode,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Multiplies the sprite's colour, for `Draw` and `Tint`. White leaves it as it is.
    pub color: Color,
    /// 0 to 1, scales the sprite's coverage in every mode.
    pub strength: f32,
}

impl Paint {
    pub fn sprite(sprite: Sprite, pos: Vec2) -> Paint {
        Paint { sprite, pos, mode: PaintMode::Draw, flip_x: false, flip_y: false, color: Color::WHITE, strength: 1.0 }
    }
    pub fn mode(mut self, mode: PaintMode) -> Paint {
        self.mode = mode;
        self
    }
    pub fn flip_x(mut self, on: bool) -> Paint {
        self.flip_x = on;
        self
    }
    pub fn flip_y(mut self, on: bool) -> Paint {
        self.flip_y = on;
        self
    }
    pub fn color(mut self, color: Color) -> Paint {
        self.color = color;
        self
    }
    pub fn strength(mut self, strength: f32) -> Paint {
        self.strength = strength.clamp(0.0, 1.0);
        self
    }
}

/// What the stamp pipelines receive for each piece of a stamp.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct StampInstance {
    /// Top-left in the chunk's pixels.
    pos: [i16; 2],
    sprite: u16,
    flips: u16,
    color: [f32; 4],
}

/// Paint layer, chunk x, chunk y.
type ChunkKey = (u8, i32, i32);

#[derive(Copy, Clone, Default)]
struct Slot {
    key: Option<ChunkKey>,
    /// The last frame the chunk was stamped or visible, for eviction.
    used: u64,
    /// The last frame the chunk was stamped. Pieces already queued for it would land in the
    /// wrong chunk if it were evicted in the same frame.
    stamped: u64,
    /// Newly given to a chunk: cleared by its next pass.
    fresh: bool,
}

#[derive(Copy, Clone)]
struct Piece {
    slot: u16,
    seq: u32,
    mode: PaintMode,
    inst: StampInstance,
}

/// The memory that exists only once something has been painted (rule R9).
struct Pool {
    #[cfg_attr(not(feature = "save"), allow(dead_code))]
    tex: wgpu::Texture,
    slot_views: Vec<wgpu::TextureView>,
    instances: wgpu::Buffer,
}

pub(crate) struct PaintLayers {
    /// Group 2 of the sprite, tile map and terrain pipelines, which also holds the colour
    /// cycles' table (`cycles`).
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) bind: wgpu::BindGroup,
    grid_buf: wgpu::Buffer,
    /// The colour cycles' table (SPEC 9.15), and the bytes last written to it.
    pub(crate) cycles_buf: wgpu::Buffer,
    pub(crate) cycles: Vec<u8>,
    grid: Vec<i32>,
    grid_size: (i32, i32),
    stamp_bg: wgpu::BindGroup,
    pool: Option<Pool>,
    stamps: Vec<(u8, Paint)>,
    pieces: Vec<Piece>,
    instances: Vec<StampInstance>,
    slots: Vec<Slot>,
    index: HashMap<ChunkKey, u16>,
    /// Dropped since the last render, and at the last render.
    dropping: u32,
    dropped: u32,
}

/// The stamps' pipelines, in the order of `PaintMode`, built with the renderer's others.
pub(crate) fn stamp_pipes(b: &Build, globals: &wgpu::BindGroupLayout, stamp_layout: &wgpu::BindGroupLayout) -> [wgpu::RenderPipeline; 4] {
    let gpu = b.gpu;
    let module = b.module("paint", &["paint.wgsl"]);
    let pl = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("paint stamps"),
        bind_group_layouts: &[Some(globals), Some(stamp_layout)],
        immediate_size: 0,
    });
    use wgpu::BlendFactor::{DstAlpha, One, OneMinusSrcAlpha, Zero};
    let part = |src_factor, dst_factor| wgpu::BlendComponent { src_factor, dst_factor, operation: wgpu::BlendOperation::Add };
    let pipe = |label: &str, color: wgpu::BlendComponent, alpha: wgpu::BlendComponent| {
        gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<StampInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Sint16x2, 1 => Uint16x2, 2 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: Some(wgpu::BlendState { color, alpha }), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    // In the order of `PaintMode`. The stamp's colour arrives premultiplied by its coverage `a`.
    [
        // Over.
        pipe("paint draw", part(One, OneMinusSrcAlpha), part(One, OneMinusSrcAlpha)),
        // Everything times 1 - a.
        pipe("paint erase", part(Zero, OneMinusSrcAlpha), part(Zero, OneMinusSrcAlpha)),
        // Over, with black for the colour.
        pipe("paint darken", part(Zero, OneMinusSrcAlpha), part(One, OneMinusSrcAlpha)),
        // Colour: the stamp's where there is paint, times its coverage; coverage unchanged.
        pipe("paint tint", part(DstAlpha, OneMinusSrcAlpha), part(Zero, One)),
    ]
}

impl PaintLayers {
    /// `layout` is the paint layers' group in the passes that draw scene layers, and
    /// `stamp_layout` the stamps' (`pipelines::Layouts`).
    pub(crate) fn new(gpu: &Gpu, chunks: usize, stamps: usize, internal: (u32, u32), atlas: &Atlas, layout: &wgpu::BindGroupLayout, stamp_layout: &wgpu::BindGroupLayout) -> PaintLayers {
        let chunks = chunks.clamp(1, gpu.device.limits().max_texture_array_layers as usize).min(u16::MAX as usize);
        let layout = layout.clone();
        // The view grid covers every chunk the internal image can overlap, wherever it is.
        let grid_size = ((internal.0 as i32 + PAINT_CHUNK - 1) / PAINT_CHUNK + 1, (internal.1 as i32 + PAINT_CHUNK - 1) / PAINT_CHUNK + 1);
        let grid = vec![-1; HEADER + MAX_PAINT_LAYERS as usize * (grid_size.0 * grid_size.1) as usize];
        // Left zero until the pool exists: a grid of size 0 has no chunks to look up.
        let grid_buf = gpu.buffer("paint grid", (grid.len() * 4) as u64, wgpu::BufferUsages::STORAGE);
        let (_, unused) = array_texture(gpu, "paint chunks (unused)", 1, 1, wgpu::TextureUsages::TEXTURE_BINDING);
        let cycles_buf = gpu.uniform_buffer("colour cycles", crate::cycles::TABLE_SIZE as u64);
        let bind = gpu.bind("paint", &layout, &[grid_buf.as_entire_binding(), wgpu::BindingResource::TextureView(&unused), cycles_buf.as_entire_binding()]);

        let stamp_bg = Self::stamp_bind(gpu, stamp_layout, atlas);

        PaintLayers {
            layout,
            bind,
            grid_buf,
            cycles_buf,
            cycles: vec![0; crate::cycles::TABLE_SIZE],
            grid,
            grid_size,
            stamp_bg,
            pool: None,
            stamps: Vec::with_capacity(stamps),
            pieces: Vec::new(),
            instances: Vec::new(),
            slots: vec![Slot::default(); chunks],
            // Twice the slots, so that evicting and adding never makes the map grow.
            index: HashMap::with_capacity(chunks * 2),
            dropping: 0,
            dropped: 0,
        }
    }

    fn stamp_bind(gpu: &Gpu, stamp_layout: &wgpu::BindGroupLayout, atlas: &Atlas) -> wgpu::BindGroup {
        gpu.bind("paint stamps", stamp_layout, &[atlas.table.as_entire_binding(), wgpu::BindingResource::TextureView(&atlas.view)])
    }

    /// Points the stamps at the atlas again after it grew.
    pub(crate) fn rebind_stamps(&mut self, gpu: &Gpu, stamp_layout: &wgpu::BindGroupLayout, atlas: &Atlas) {
        self.stamp_bg = Self::stamp_bind(gpu, stamp_layout, atlas);
    }

    pub(crate) fn queue(&mut self, layer: u8, stamp: Paint) {
        if layer == 0 || layer > MAX_PAINT_LAYERS {
            return;
        }
        if self.stamps.len() == self.stamps.capacity() {
            self.dropping += 1;
            return;
        }
        self.stamps.push((layer, stamp));
    }

    pub(crate) fn clear(&mut self, layer: u8) {
        self.stamps.retain(|s| s.0 != layer);
        for slot in &mut self.slots {
            if let Some(key) = slot.key.filter(|k| k.0 == layer) {
                self.index.remove(&key);
                slot.key = None;
            }
        }
    }

    /// Stamps and pieces of stamps dropped at the last render because a capacity was full.
    pub(crate) fn dropped(&self) -> u32 {
        self.dropped
    }

    /// The slot holding a chunk, given to it now if it has none: a free slot, or else the
    /// least recently used one not stamped this frame.
    fn slot_for(&mut self, key: ChunkKey, frame: u64) -> Option<u16> {
        if let Some(&s) = self.index.get(&key) {
            let slot = &mut self.slots[s as usize];
            slot.used = frame;
            slot.stamped = frame;
            return Some(s);
        }
        let (s, _) = self.slots.iter().enumerate().filter(|(_, s)| s.stamped != frame).min_by_key(|(_, s)| (s.key.is_some(), s.used))?;
        if let Some(old) = self.slots[s].key {
            self.index.remove(&old);
        }
        self.slots[s] = Slot { key: Some(key), used: frame, stamped: frame, fresh: true };
        self.index.insert(key, s as u16);
        Some(s as u16)
    }

    fn create_pool(&mut self, gpu: &Gpu) {
        let chunks = self.slots.len() as u32;
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let (tex, view) = array_texture(gpu, "paint chunks", PAINT_CHUNK as u32, chunks, usage);
        let slot_views = (0..chunks)
            .map(|i| {
                tex.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: i,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let pieces = self.stamps.capacity() * PIECES_PER_STAMP;
        let instances = gpu.buffer("paint stamps", (pieces.max(1) * std::mem::size_of::<StampInstance>()) as u64, wgpu::BufferUsages::VERTEX);
        self.pieces = Vec::with_capacity(pieces);
        self.instances = Vec::with_capacity(pieces);
        self.bind = gpu.bind("paint", &self.layout, &[self.grid_buf.as_entire_binding(), wgpu::BindingResource::TextureView(&view), self.cycles_buf.as_entire_binding()]);
        self.pool = Some(Pool { tex, slot_views, instances });
    }

    /// Draws the queued stamps into their chunks and uploads the view grid for the frame whose
    /// internal image starts at world pixel `origin`. Does nothing until the first stamp.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn flush(
        &mut self,
        gpu: &Gpu,
        pipes: Option<&[wgpu::RenderPipeline; 4]>,
        atlas: &Atlas,
        layers: &[[f32; 4]],
        globals: &wgpu::BindGroup,
        origin: Vec2,
        frame: u64,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        timer_row: usize,
    ) {
        if self.pool.is_none() {
            if self.stamps.is_empty() {
                return;
            }
            self.create_pool(gpu);
        }
        let (gw, gh) = self.grid_size;

        // Each paint layer's grid starts at the chunk under the view's top-left, in the
        // coordinates of the lowest scene layer that receives it.
        let mut starts = [None; MAX_PAINT_LAYERS as usize];
        for l in layers {
            let k = l[3] as usize;
            if k > 0 && starts[k - 1].is_none() {
                let scroll = (origin * Vec2::new(l[0], l[1]) + 0.5).floor();
                starts[k - 1] = Some(((scroll.x as i32).div_euclid(PAINT_CHUNK), (scroll.y as i32).div_euclid(PAINT_CHUNK)));
            }
        }
        // Chunks in view count as used, so a stamp elsewhere evicts them last.
        for (k, start) in starts.iter().enumerate() {
            let Some((sx, sy)) = *start else { continue };
            for (cx, cy) in (0..gh).flat_map(|y| (0..gw).map(move |x| (sx + x, sy + y))) {
                if let Some(&s) = self.index.get(&(k as u8 + 1, cx, cy)) {
                    self.slots[s as usize].used = frame;
                }
            }
        }

        // Cut every stamp into one piece per chunk it touches.
        self.pieces.clear();
        let stamps = std::mem::take(&mut self.stamps);
        for (seq, &(layer, p)) in stamps.iter().enumerate() {
            let (w, h) = atlas.size(p.sprite);
            let (mut px, mut py) = atlas.pivot(p.sprite);
            if p.flip_x {
                px = w as i32 - px;
            }
            if p.flip_y {
                py = h as i32 - py;
            }
            let at = (p.pos + 0.5).floor();
            let (x0, y0) = (at.x as i32 - px, at.y as i32 - py);
            let (x1, y1) = (x0 + w as i32 - 1, y0 + h as i32 - 1);
            let flips = p.flip_x as u16 | (p.flip_y as u16) << 1;
            let color = [p.color.r, p.color.g, p.color.b, p.strength];
            for cy in y0.div_euclid(PAINT_CHUNK)..=y1.div_euclid(PAINT_CHUNK) {
                for cx in x0.div_euclid(PAINT_CHUNK)..=x1.div_euclid(PAINT_CHUNK) {
                    let slot = if self.pieces.len() < self.pieces.capacity() { self.slot_for((layer, cx, cy), frame) } else { None };
                    let Some(slot) = slot else {
                        self.dropping += 1;
                        continue;
                    };
                    let pos = [(x0 - cx * PAINT_CHUNK) as i16, (y0 - cy * PAINT_CHUNK) as i16];
                    let inst = StampInstance { pos, sprite: p.sprite.0, flips, color };
                    self.pieces.push(Piece { slot, seq: seq as u32, mode: p.mode, inst });
                }
            }
        }
        self.stamps = stamps;
        self.stamps.clear();
        self.dropped = std::mem::take(&mut self.dropping);

        // One pass per chunk, its pieces in the order they were stamped.
        self.pieces.sort_unstable_by_key(|p| (p.slot, p.seq));
        self.instances.clear();
        self.instances.extend(self.pieces.iter().map(|p| p.inst));
        let pool = self.pool.as_ref().unwrap();
        if !self.instances.is_empty() {
            let pipes = pipes.expect("paint pipelines ensured before drawing stamps");
            gpu.queue.write_buffer(&pool.instances, 0, bytemuck::cast_slice(&self.instances));
            // One timing row for all of them: the first pass writes the start, the last the end.
            let writes = timer.pass(timer_row);
            let mut start = 0;
            while start < self.pieces.len() {
                let slot = self.pieces[start].slot as usize;
                let end = start + self.pieces[start..].iter().take_while(|p| p.slot as usize == slot).count();
                let fresh = std::mem::take(&mut self.slots[slot].fresh);
                let first = start == 0;
                let last = end == self.pieces.len();
                let timestamp_writes = writes.as_ref().filter(|_| first || last).map(|w| wgpu::RenderPassTimestampWrites {
                    query_set: w.query_set,
                    beginning_of_pass_write_index: w.beginning_of_pass_write_index.filter(|_| first),
                    end_of_pass_write_index: w.end_of_pass_write_index.filter(|_| last),
                });
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: crate::gpu::pass_label("paint"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &pool.slot_views[slot],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if fresh { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    timestamp_writes,
                    ..Default::default()
                });
                pass.set_bind_group(0, globals, &[]);
                pass.set_bind_group(1, &self.stamp_bg, &[]);
                pass.set_vertex_buffer(0, pool.instances.slice(..));
                let mut a = start;
                while a < end {
                    let mode = self.pieces[a].mode;
                    let b = a + self.pieces[a..end].iter().take_while(|p| p.mode == mode).count();
                    pass.set_pipeline(&pipes[mode as usize]);
                    pass.draw(0..4, a as u32..b as u32);
                    a = b;
                }
                start = end;
            }
        }

        // The view grid: which slot holds each chunk round the view, per paint layer.
        self.grid[0] = gw;
        self.grid[1] = gh;
        for (k, start) in starts.iter().enumerate() {
            let (sx, sy) = start.unwrap_or((0, 0));
            self.grid[4 + 2 * k] = sx;
            self.grid[5 + 2 * k] = sy;
            let cells = &mut self.grid[HEADER + k * (gw * gh) as usize..][..(gw * gh) as usize];
            for (i, cell) in cells.iter_mut().enumerate() {
                let key = (k as u8 + 1, sx + i as i32 % gw, sy + i as i32 / gw);
                *cell = start.and_then(|_| self.index.get(&key)).map_or(-1, |&s| s as i32);
            }
        }
        gpu.queue.write_buffer(&self.grid_buf, 0, bytemuck::cast_slice(&self.grid));
    }

    /// Whether stamps have been queued since the last flush.
    pub(crate) fn has_pending_stamps(&self) -> bool {
        !self.stamps.is_empty()
    }

    /// The pool texture array if the paint pool has been allocated.
    #[cfg(feature = "save")]
    pub(crate) fn pool_texture(&self) -> Option<&wgpu::Texture> {
        self.pool.as_ref().map(|p| &p.tex)
    }

    /// Active, rendered paint chunks in slot order: `(slot, layer, cx, cy, used)`.
    #[cfg(feature = "save")]
    pub(crate) fn active_chunks(&self) -> Vec<(u16, u8, i32, i32, u64)> {
        if self.pool.is_none() || self.index.is_empty() {
            return Vec::new();
        }
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let (layer, cx, cy) = s.key?;
                (!s.fresh).then_some((i as u16, layer, cx, cy, s.used))
            })
            .collect()
    }

    /// Clears all paint layers, pending stamps, and chunk mappings without allocating a pool.
    pub(crate) fn clear_all(&mut self, gpu: &Gpu) {
        self.stamps.clear();
        self.pieces.clear();
        self.instances.clear();
        self.dropping = 0;
        self.dropped = 0;
        self.index.clear();
        for slot in &mut self.slots {
            *slot = Slot::default();
        }
        if self.pool.is_some() {
            self.grid.fill(-1);
            self.grid[0] = 0;
            self.grid[1] = 0;
            gpu.queue.write_buffer(&self.grid_buf, 0, bytemuck::cast_slice(&self.grid));
        }
    }

    /// Validates a `PaintSave` against this renderer's chunk pool limits before mutating state (rule R10).
    #[cfg(feature = "save")]
    pub(crate) fn validate_save(&self, save: &crate::gpu_save::PaintSave) -> Result<(), String> {
        if save.chunks.len() > self.slots.len() {
            return Err(format!("paint save has {} chunks, exceeding max_paint_chunks {}", save.chunks.len(), self.slots.len()));
        }
        let expected_bytes = (PAINT_CHUNK as usize) * (PAINT_CHUNK as usize) * 4;
        let mut seen = std::collections::HashSet::with_capacity(save.chunks.len());
        for (i, c) in save.chunks.iter().enumerate() {
            if c.layer == 0 || c.layer > MAX_PAINT_LAYERS {
                return Err(format!("paint save chunk {i} has invalid layer {} (expected 1..={MAX_PAINT_LAYERS})", c.layer));
            }
            if c.rgba.len() != expected_bytes {
                return Err(format!("paint save chunk {i} byte length {} does not match expected {expected_bytes}", c.rgba.len()));
            }
            if !seen.insert((c.layer, c.cx, c.cy)) {
                return Err(format!("paint save has duplicate chunk key ({}, {}, {})", c.layer, c.cx, c.cy));
            }
        }
        Ok(())
    }

    /// Restores a pre-validated `PaintSave` into the GPU chunk pool, returning the highest `used` stamp.
    #[cfg(feature = "save")]
    pub(crate) fn restore_from_save(&mut self, gpu: &Gpu, save: &crate::gpu_save::PaintSave) -> u64 {
        self.clear_all(gpu);
        if save.chunks.is_empty() {
            return 0;
        }
        if self.pool.is_none() {
            self.create_pool(gpu);
        }
        let pool = self.pool.as_ref().unwrap();
        let mut max_used = 0u64;
        for (slot_idx, c) in save.chunks.iter().enumerate() {
            let key = (c.layer, c.cx, c.cy);
            self.slots[slot_idx] = Slot { key: Some(key), used: c.used, stamped: 0, fresh: false };
            self.index.insert(key, slot_idx as u16);
            max_used = max_used.max(c.used);
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &pool.tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: slot_idx as u32 },
                    aspect: wgpu::TextureAspect::All,
                },
                &c.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(PAINT_CHUNK as u32 * 4),
                    rows_per_image: Some(PAINT_CHUNK as u32),
                },
                wgpu::Extent3d { width: PAINT_CHUNK as u32, height: PAINT_CHUNK as u32, depth_or_array_layers: 1 },
            );
        }
        max_used
    }
}

fn array_texture(gpu: &Gpu, label: &str, size: u32, layers: u32, usage: wgpu::TextureUsages) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    (tex, view)
}
