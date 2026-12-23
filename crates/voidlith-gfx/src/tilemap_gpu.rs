//! Lazy GPU mirror for `Tilemap` (SPEC.md section 8.8): holds chunk index textures,
//! layer uniforms, animation storage buffers, and visible chunk lists owned by `Renderer`.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-world-mirrors")]
use super::atlas::{Atlas, Sprite};
#[cfg(feature = "sim-world")]
use super::custom_material::Materials;
#[cfg(feature = "gfx-world-mirrors")]
use super::engine_shaders::{Build, EngineShaders};
#[cfg(feature = "gfx-world-mirrors")]
use super::gpu::{Gpu, color_target};
#[cfg(feature = "gfx-world-mirrors")]
use voidlith_sim::world::tilemap::{CHUNK, FLIP_D, Grid, MAX_REACH};
#[cfg(feature = "sim-world")]
use voidlith_sim::world::tilemap::Tilemap;
#[cfg(feature = "gfx-world-mirrors")]
use glam::Vec2;
#[cfg(feature = "gfx-world-mirrors")]
use wgpu::TextureFormat as Fmt;

#[cfg(not(feature = "gfx-world-mirrors"))]
#[derive(Default)]
pub(crate) struct TilemapAdapter;

#[cfg(not(feature = "gfx-world-mirrors"))]
const _: () = assert!(std::mem::size_of::<TilemapAdapter>() == 0);

#[cfg(not(feature = "gfx-world-mirrors"))]
impl TilemapAdapter {
    pub(crate) fn drop_slot(&mut self, _index: usize) {}

    #[cfg(feature = "sim-world")]
    pub(crate) fn draw<'a>(
        &'a self,
        _pass: &mut wgpu::RenderPass<'a>,
        _maps: &[Tilemap],
        _materials: &'a Materials,
        _globals_bg: &'a wgpu::BindGroup,
        _internal: (u32, u32),
    ) {
    }
}

#[cfg(not(feature = "gfx-world-mirrors"))]
impl OptionalPass for TilemapAdapter {}

#[cfg(feature = "gfx-world-mirrors")]
fn build_pipe(b: &Build, tilemap_pl: &wgpu::PipelineLayout) -> wgpu::RenderPipeline {
    let gbuffer = [color_target(Fmt::Rgba8UnormSrgb), color_target(Fmt::Rgba8Unorm), color_target(Fmt::Rgba8Unorm)];
    let depth = wgpu::DepthStencilState {
        format: Fmt::Depth24Plus,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let module = b.module("tilemap", &["material.wgsl", "paint_read.wgsl", "tilemap.wgsl"]);
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tilemap"),
        layout: Some(tilemap_pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: Some(depth),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &gbuffer }),
        multiview_mask: None,
        cache: None,
    })
}

/// Lazy adapter for `TilemapGpus` mirrors and pipeline (zero GPU chunks and zero pipelines until first tilemap).
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Default)]
pub(crate) struct TilemapAdapter {
    gpus: TilemapGpus,
    /// The mirrors of the tile maps of Foresight's film (SPEC 6): made the first time a film
    /// with tile maps is drawn, and kept. The film's maps are copies of the live ones, made
    /// again for each showing; each world's cells go to its own mirrors, so that what a film
    /// changes never reaches the live maps' picture.
    film: TilemapGpus,
    /// The showing the film's mirrors follow (`film::Future::run`).
    film_run: u64,
    /// The live maps sent cells since the film's mirrors last followed a new showing.
    live_changed: bool,
    draws_film: bool,
    pipe: Option<wgpu::RenderPipeline>,
}

#[cfg(feature = "gfx-world-mirrors")]
impl TilemapAdapter {
    pub(crate) fn drop_slot(&mut self, index: usize) {
        self.gpus.drop_slot(index);
        self.film.drop_slot(index);
    }

    pub(crate) fn rebind(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, atlas: &Atlas) {
        self.gpus.rebind(gpu, layout, atlas);
        self.film.rebind(gpu, layout, atlas);
    }

    /// Brings the live maps' mirrors up to date, and the film's when a frame draws a film:
    /// `film` is the film's maps and which showing of the film it is. The next `draw` draws
    /// the film's maps if they were given, and is handed the same maps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        layout: &wgpu::BindGroupLayout,
        tilemap_pl: &wgpu::PipelineLayout,
        atlas: &Atlas,
        layers: &[[f32; 4]],
        origin: Vec2,
        internal: (u32, u32),
        maps: &[Tilemap],
        film: Option<(&[Tilemap], u64)>,
    ) {
        if maps.iter().any(|m| !m.layers.is_empty()) && self.pipe.is_none() {
            self.pipe = Some(
                Build::attempt(gpu, shaders, |b| build_pipe(b, tilemap_pl))
                    .unwrap_or_else(|e| panic!("the tilemap shader does not compile: {e}")),
            );
        }
        self.live_changed |= self.gpus.sync(gpu, layout, atlas, layers, origin, internal, maps, Follows::Map);
        self.draws_film = film.is_some();
        let Some((maps, run)) = film else { return };
        let follows = if run == self.film_run {
            Follows::Copy { again: None }
        } else {
            Follows::Copy { again: Some(std::mem::take(&mut self.live_changed)) }
        };
        self.film.sync(gpu, layout, atlas, layers, origin, internal, maps, follows);
        self.film_run = run;
    }

    pub(crate) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        maps: &[Tilemap],
        materials: &'a Materials,
        globals_bg: &'a wgpu::BindGroup,
        internal: (u32, u32),
    ) {
        let Some(pipe) = &self.pipe else { return };
        let gpus = if self.draws_film { &self.film } else { &self.gpus };
        gpus.draw(pass, maps, pipe, materials, globals_bg, internal);
    }
}

#[cfg(feature = "gfx-world-mirrors")]
impl OptionalPass for TilemapAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.pipe.as_ref().map(|_| build_pipe(b, &layouts.tilemap_pl)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipe: Option<wgpu::RenderPipeline> = unstage(staged);
        if let Some(p) = pipe {
            self.pipe = Some(p);
        }
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.pipe.is_some())
    }
}

/// What the graphics card holds of one chunk of a layer: its cells as an `r32uint` texture
/// (with the cells round it whose pictures reach into it, as `upload` says), where the chunk
/// lies, and the bind group that draws it.
#[cfg(feature = "gfx-world-mirrors")]
struct ChunkGpu {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    /// The chunk's first cell and its size, in cells, and the layer's reach, for the shader.
    ubuf: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

/// x0, y0, x1, y1 in a chunk's index texture, x1 and y1 exclusive.
#[cfg(feature = "gfx-world-mirrors")]
type Rect = (u32, u32, u32, u32);

/// What a set of mirrors follows.
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Copy, Clone)]
enum Follows {
    /// Maps that say themselves which cells changed.
    Map,
    /// Maps that are made again and again as copies of others (Foresight's film, SPEC 6):
    /// a new copy holds the others' cells where the mirror still holds the last copy's.
    /// `again` is set in the sync that first sees a new copy, to whether the maps copied
    /// have sent cells since the copy before.
    Copy { again: Option<bool> },
}

#[cfg(feature = "gfx-world-mirrors")]
struct TileLayerGpu {
    /// Per chunk, what the graphics card has of it: made the first time the chunk holds
    /// tiles and comes into view while the layer is visible, and kept from then on.
    chunks: Vec<Option<ChunkGpu>>,
    /// Per chunk of a layer that follows a copy (`Follows::Copy`): the rectangle its copy
    /// changed, which the next copy has to be sent again.
    changed: Vec<Option<Rect>>,
    /// The reach the chunks' textures were made for (`TileLayer::reach`).
    reach: (u32, u32),
    /// Count of `Some` entries in `chunks`, mirrored back to `TileLayer::chunks_uploaded`.
    uploaded: usize,
    /// The layer's uniform, which every chunk of it shares.
    ubuf: wgpu::Buffer,
    /// Each write to a wgpu buffer makes a staging buffer.
    uniform: Option<[f32; 16]>,
    /// The chunks the next draw shows, each with the rectangle of the internal image it
    /// covers: x0, y0, x1, y1 (exclusive). Found by `sync`.
    in_view: Vec<(u32, [u32; 4])>,
}

/// GPU mirror of one `Tilemap`, keyed by `Tilemap::id`.
#[cfg(feature = "gfx-world-mirrors")]
pub(crate) struct TilemapGpu {
    id: u64,
    anim_version: voidlith_sim::types::Version,
    anim_index_buf: wgpu::Buffer,
    anim_words_buf: wgpu::Buffer,
    layers: Vec<TileLayerGpu>,
}

/// Collection of lazy `TilemapGpu` mirrors owned by `Renderer`, indexed in parallel with
/// `World::tilemaps`, plus a shared reusable scratch buffer for apron uploads.
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Default)]
pub(crate) struct TilemapGpus {
    slots: Vec<Option<TilemapGpu>>,
    /// The cells `upload` sends for a layer with a reach, kept so that it allocates once.
    upload_scratch: Vec<u32>,
}

#[cfg(feature = "gfx-world-mirrors")]
fn upload_anim_buf(gpu: &Gpu, label: &str, data: &[u32]) -> wgpu::Buffer {
    let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
    let buf = gpu.buffer(label, (data.len().max(1) * 4) as u64, storage);
    if !data.is_empty() {
        gpu.queue.write_buffer(&buf, 0, bytemuck::cast_slice(data));
    }
    buf
}

#[cfg(feature = "gfx-world-mirrors")]
#[allow(clippy::too_many_arguments)]
fn bind_chunk(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    atlas: &Atlas,
    layer: &wgpu::Buffer,
    chunk: &wgpu::Buffer,
    view: &wgpu::TextureView,
    index: &wgpu::Buffer,
    words: &wgpu::Buffer,
) -> wgpu::BindGroup {
    gpu.bind(
        "tilemap",
        layout,
        &[
            layer.as_entire_binding(),
            wgpu::BindingResource::TextureView(view),
            atlas.table.as_entire_binding(),
            wgpu::BindingResource::TextureView(&atlas.view),
            wgpu::BindingResource::TextureView(&atlas.aux_view),
            index.as_entire_binding(),
            words.as_entire_binding(),
            chunk.as_entire_binding(),
        ],
    )
}

/// Sends the rectangle `r` of chunk `c`'s index texture (x1 and y1 exclusive) to the
/// graphics card. The texture holds the chunk's cells, after `reach.0` columns of the cells
/// left of it and above `reach.1` rows of those below it (`TileLayer::reach`). Returns how
/// many cells went. `scratch` holds the cells of a layer with a reach on their way.
#[cfg(feature = "gfx-world-mirrors")]
fn upload(gpu: &Gpu, g: &ChunkGpu, cells: &Grid<u32>, c: usize, r: (u32, u32, u32, u32), reach: (u32, u32), scratch: &mut Vec<u32>) -> u32 {
    let (cx0, cy0, w, _) = cells.rect(c);
    let (x0, y0, x1, y1) = r;
    let at = wgpu::TexelCopyTextureInfo { texture: &g.tex, mip_level: 0, origin: wgpu::Origin3d { x: x0, y: y0, z: 0 }, aspect: wgpu::TextureAspect::All };
    let size = wgpu::Extent3d { width: x1 - x0, height: y1 - y0, depth_or_array_layers: 1 };
    if reach == (0, 0) {
        // The texture is the chunk's cells alone: sent straight from where they are kept.
        let Some(k) = cells.chunk(c) else { return 0 };
        gpu.queue.write_texture(at, bytemuck::cast_slice(k), wgpu::TexelCopyBufferLayout { offset: ((y0 * w + x0) * 4) as u64, bytes_per_row: Some(w * 4), rows_per_image: None }, size);
    } else {
        // Texture column tx shows the map's column cx0 + tx - reach.0, which is never right of
        // the chunk; the columns left of the map and the rows below it are empty.
        scratch.clear();
        let grid_h = cells.size().1;
        for y in cy0 + y0..cy0 + y1 {
            let (left, right) = (cx0 + x0, cx0 + x1);
            if y >= grid_h {
                scratch.resize(scratch.len() + (right - left) as usize, 0);
                continue;
            }
            let empty = reach.0.saturating_sub(left).min(right - left);
            scratch.resize(scratch.len() + empty as usize, 0);
            cells.extend_row(scratch, y, left + empty - reach.0, right - reach.0);
        }
        gpu.queue.write_texture(at, bytemuck::cast_slice(scratch), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((x1 - x0) * 4), rows_per_image: None }, size);
    }
    (x1 - x0) * (y1 - y0)
}

#[cfg(feature = "gfx-world-mirrors")]
impl TilemapGpu {
    fn new(gpu: &Gpu, map: &Tilemap) -> Self {
        let layers = map
            .layers
            .iter()
            .map(|l| TileLayerGpu {
                chunks: (0..l.cells().chunk_count()).map(|_| None).collect(),
                changed: vec![None; l.cells().chunk_count()],
                reach: l.reach(),
                uploaded: 0,
                ubuf: gpu.uniform_buffer("tilemap", 64),
                uniform: None,
                in_view: Vec::new(),
            })
            .collect();
        TilemapGpu {
            id: map.id(),
            anim_version: map.anim_version(),
            anim_index_buf: upload_anim_buf(gpu, "tile animation index", map.anim_index()),
            anim_words_buf: upload_anim_buf(gpu, "tile animation frames", map.anim_words()),
            layers,
        }
    }

    fn rebind(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, atlas: &Atlas) {
        for lg in &mut self.layers {
            for g in lg.chunks.iter_mut().flatten() {
                g.bind = bind_chunk(gpu, layout, atlas, &lg.ubuf, &g.ubuf, &g.view, &self.anim_index_buf, &self.anim_words_buf);
            }
        }
    }
}

#[cfg(feature = "gfx-world-mirrors")]
impl TilemapGpus {
    /// Drops the GPU mirror for slot `index` immediately (called on `unload_tilemap`).
    pub(crate) fn drop_slot(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            *slot = None;
        }
    }

    /// Rebuilds the bind group of every uploaded chunk across all mirrors. Needed when the
    /// atlas grows or the aux atlas comes into being after a map was built.
    pub(crate) fn rebind(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, atlas: &Atlas) {
        for mirror in self.slots.iter_mut().flatten() {
            mirror.rebind(gpu, layout, atlas);
        }
    }

    /// Synchronizes lazy GPU mirrors with CPU `maps` before rendering: rebuilds mirrors for
    /// new or replaced maps, uploads changed animation tables, measures fresh tiles for reach,
    /// uploads dirty rectangles of uploaded chunks, finds visible chunks and lazily uploads
    /// chunks entering view, and mirrors upload/draw counters back to CPU telemetry. Returns
    /// whether any cell was sent.
    #[allow(clippy::too_many_arguments)]
    fn sync(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, atlas: &Atlas, layers: &[[f32; 4]], origin: Vec2, internal: (u32, u32), maps: &[Tilemap], follows: Follows) -> bool {
        let mut sent = false;
        if self.slots.len() > maps.len() {
            self.slots.truncate(maps.len());
        } else if self.slots.len() < maps.len() {
            self.slots.resize_with(maps.len(), || None);
        }
        let screen = Vec2::new(internal.0 as f32, internal.1 as f32);
        for (slot, map) in self.slots.iter_mut().zip(maps.iter()) {
            if map.layers.is_empty() {
                *slot = None;
                map.set_last_upload(0);
                continue;
            }
            let matches = slot.as_ref().is_some_and(|g| g.id == map.id() && g.layers.len() == map.layers.len());
            if !matches {
                *slot = Some(TilemapGpu::new(gpu, map));
            }
            let mirror = slot.as_mut().unwrap();
            if mirror.anim_version != map.anim_version() {
                mirror.anim_index_buf = upload_anim_buf(gpu, "tile animation index", map.anim_index());
                mirror.anim_words_buf = upload_anim_buf(gpu, "tile animation frames", map.anim_words());
                mirror.anim_version = map.anim_version();
                mirror.rebind(gpu, layout, atlas);
            }

            let (w, h) = map.size;
            let tile = Vec2::new(map.tile.0 as f32, map.tile.1 as f32);
            let span = tile * CHUNK as f32;
            let mut last_upload = 0u32;
            let (anim_index, anim_words) = (map.anim_index(), map.anim_words());

            for (lg, l) in mirror.layers.iter_mut().zip(map.layers.iter()) {
                // Measure the tiles the layer holds that have not been measured: how far each
                // picture, and each frame of its animation, reaches past its cell. A larger
                // reach makes every chunk's index texture again, larger.
                let mut reach = l.reach();
                let had_fresh = l.drain_fresh(|v| {
                    let id = (v & 0xffff) - 1;
                    let at = anim_index.get(id as usize).copied().unwrap_or(0) as usize;
                    let frames = if at == 0 { &[][..] } else { &anim_words[at + 1..at + 1 + 2 * anim_words[at] as usize] };
                    for s in std::iter::once(id).chain(frames.iter().step_by(2).map(|f| f & 0xffff)) {
                        let (tw, th) = atlas.extent(Sprite(s as u16)).map_or((0, 0), |e| e.0);
                        let (tw, th) = if v & FLIP_D != 0 { (th, tw) } else { (tw, th) };
                        reach.0 = reach.0.max(tw.div_ceil(map.tile.0).saturating_sub(1).min(MAX_REACH));
                        reach.1 = reach.1.max(th.div_ceil(map.tile.1).saturating_sub(1).min(MAX_REACH));
                    }
                });
                if had_fresh && reach != l.reach() {
                    l.set_reach(reach);
                }
                // Also when a copy came back to a smaller reach than its last copy grew to.
                if lg.reach != l.reach() {
                    lg.reach = l.reach();
                    lg.chunks.iter_mut().for_each(|g| *g = None);
                    lg.changed.iter_mut().for_each(|r| *r = None);
                    lg.uploaded = 0;
                    l.clear_dirty();
                }

                let depth = 1.0 - (l.layer as f32 / 256.0) * 0.999 - 0.0005;
                let paint = layers[l.layer as usize][3];
                let at = map.origin + l.offset;
                let u = [at.x, at.y, w as f32, h as f32, tile.x, tile.y, depth, paint, l.parallax.x, l.parallax.y, l.opacity, if l.collides() { 1.0 } else { 0.0 }, l.tint[0], l.tint[1], l.tint[2], l.tint[3]];
                if lg.uniform != Some(u) {
                    gpu.queue.write_buffer(&lg.ubuf, 0, bytemuck::cast_slice(&u));
                    lg.uniform = Some(u);
                }

                let reach = l.reach();
                if let Follows::Copy { again: Some(source_changed) } = follows {
                    for (c, (g, changed)) in lg.chunks.iter().zip(&mut lg.changed).enumerate() {
                        let Some(g) = g else { continue };
                        let (_, _, cw, ch) = l.cells().rect(c);
                        let stale = if source_changed { Some((0, 0, cw + reach.0, ch + reach.1)) } else { *changed };
                        if let Some(r) = stale {
                            last_upload += upload(gpu, g, l.cells(), c, r, reach, &mut self.upload_scratch);
                        }
                    }
                    lg.changed.iter_mut().for_each(|r| *r = None);
                }
                while let Some((c, r)) = l.pop_dirty() {
                    if let Follows::Copy { .. } = follows {
                        let changed = &mut lg.changed[c as usize];
                        *changed = Some(changed.map_or(r, |a| (a.0.min(r.0), a.1.min(r.1), a.2.max(r.2), a.3.max(r.3))));
                    }
                    if let Some(g) = &lg.chunks[c as usize] {
                        last_upload += upload(gpu, g, l.cells(), c as usize, r, reach, &mut self.upload_scratch);
                    }
                }

                lg.in_view.clear();
                if l.visible && l.cells().chunk_count() > 0 {
                    // The layer's own pixels the internal image shows, found as the shader
                    // finds them: a screen pixel x shows the layer's pixel
                    // floor(x + 0.5 + scroll - at).
                    let scroll = (origin * l.parallax + 0.5).floor();
                    let (lo, hi) = (scroll - at, scroll - at + screen);
                    let cols = l.cells().cols();
                    let rows = (l.cells().chunk_count() as u32) / cols;
                    // The chunks those pixels touch, with a pixel to spare on each side.
                    let range = |lo: f32, hi: f32, span: f32, n: u32| {
                        ((lo - 1.0) / span).floor().clamp(0.0, n as f32) as u32..(((hi + 1.0) / span).floor() + 1.0).clamp(0.0, n as f32) as u32
                    };
                    for cy in range(lo.y, hi.y, span.y, rows) {
                        for cx in range(lo.x, hi.x, span.x, cols) {
                            let c = (cy * cols + cx) as usize;
                            if !l.has_pictures(c) {
                                continue;
                            }
                            // The chunk's rectangle on the internal image, a pixel wider on
                            // each side: the shader draws only the chunk's own cells, so the
                            // margin overlaps nothing, and a rounding here cannot open a seam.
                            let (x0, y0, cw, ch) = l.cells().rect(c);
                            let a = Vec2::new(x0 as f32, y0 as f32) * tile - 0.5 - scroll + at;
                            let b = Vec2::new((x0 + cw) as f32, (y0 + ch) as f32) * tile - 0.5 - scroll + at;
                            let px = |v: f32, n: f32| v.clamp(0.0, n) as u32;
                            let r = [px(a.x.ceil() - 1.0, screen.x), px(a.y.ceil() - 1.0, screen.y), px(b.x.ceil() + 1.0, screen.x), px(b.y.ceil() + 1.0, screen.y)];
                            if r[2] <= r[0] || r[3] <= r[1] {
                                continue;
                            }
                            if lg.chunks[c].is_none() {
                                let (rx, ry) = reach;
                                let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                                    label: Some("tile chunk"),
                                    size: wgpu::Extent3d { width: cw + rx, height: ch + ry, depth_or_array_layers: 1 },
                                    mip_level_count: 1,
                                    sample_count: 1,
                                    dimension: wgpu::TextureDimension::D2,
                                    format: wgpu::TextureFormat::R32Uint,
                                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                                    view_formats: &[],
                                });
                                let view = tex.create_view(&Default::default());
                                let ubuf = gpu.uniform_buffer("tile chunk", 32);
                                gpu.queue.write_buffer(&ubuf, 0, bytemuck::cast_slice(&[x0, y0, cw, ch, rx, ry, 0, 0]));
                                let bind = bind_chunk(gpu, layout, atlas, &lg.ubuf, &ubuf, &view, &mirror.anim_index_buf, &mirror.anim_words_buf);
                                let g = ChunkGpu { tex, view, ubuf, bind };
                                last_upload += upload(gpu, &g, l.cells(), c, (0, 0, cw + rx, ch + ry), reach, &mut self.upload_scratch);
                                lg.chunks[c] = Some(g);
                                lg.uploaded += 1;
                            }
                            lg.in_view.push((c as u32, r));
                        }
                    }
                }
                l.set_gpu_stats(lg.uploaded, lg.in_view.len());
            }
            map.set_last_upload(last_upload);
            sent |= last_upload > 0;
        }
        sent
    }

    /// Draws every visible tile layer's chunks in view in the opaque pass.
    pub(crate) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        maps: &[Tilemap],
        default_pipe: &'a wgpu::RenderPipeline,
        materials: &'a Materials,
        globals_bg: &'a wgpu::BindGroup,
        internal: (u32, u32),
    ) {
        let mut scissored = false;
        for (slot, map) in self.slots.iter().zip(maps.iter()) {
            let Some(mirror) = slot else { continue };
            for (lg, layer) in mirror.layers.iter().zip(map.layers.iter()) {
                if !layer.visible || lg.in_view.is_empty() {
                    continue;
                }
                // A layer that names a material is drawn by it (SPEC 10.3).
                if let Some((pipe, bg)) = layer.material.and_then(|m| materials.tile_pipe_and_bg(m)) {
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(3, bg, &[]);
                } else {
                    pass.set_pipeline(default_pipe);
                }
                pass.set_bind_group(0, globals_bg, &[]);
                for &(c, r) in &lg.in_view {
                    let Some(g) = &lg.chunks[c as usize] else { continue };
                    pass.set_scissor_rect(r[0], r[1], r[2] - r[0], r[3] - r[1]);
                    pass.set_bind_group(1, &g.bind, &[]);
                    pass.draw(0..3, 0..1);
                    scissored = true;
                }
            }
        }
        if scissored {
            pass.set_scissor_rect(0, 0, internal.0, internal.1);
        }
    }
}
