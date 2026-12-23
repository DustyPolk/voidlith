//! Lazy GPU mirror of `Terrain`: allocates textures, uniform buffers and bind group on first
//! draw (or when a different terrain is installed) and uploads only dirty rectangles thereafter.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-world-mirrors")]
use super::engine_shaders::{Build, EngineShaders};
#[cfg(feature = "gfx-world-mirrors")]
use super::gpu::{Gpu, color_target};
#[cfg(feature = "gfx-world-mirrors")]
use voidlith_sim::world::terrain::Terrain;
#[cfg(feature = "gfx-world-mirrors")]
use voidlith_sim::world::waves::{WaveField, WaveFieldUniform};
#[cfg(feature = "gfx-world-mirrors")]
use wgpu::TextureFormat as Fmt;

pub(crate) const MATERIALS_BYTES: u64 = 5632;
#[cfg(feature = "sim-world")]
const _: () = assert!(std::mem::size_of::<voidlith_sim::world::materials::TerrainMaterialsUniform>() as u64 == MATERIALS_BYTES);

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
#[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
struct TerrainUniform {
    origin: [f32; 2],
    size: [f32; 2],
    depth: f32,
    bevel: f32,
    back_dim: f32,
    paint: f32,
    liquid_waves: f32,
    wave_time: f32,
    world_tick: f32,
    light_dims: f32,
    flame_feed: [f32; 2],
    _pad: [f32; 2],
}

#[cfg_attr(not(any(feature = "gfx-world-mirrors", feature = "gfx-fluid")), allow(dead_code))]
pub(crate) const TERRAIN_BYTES: u64 = std::mem::size_of::<TerrainUniform>() as u64;

#[derive(Copy, Clone)]
#[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
pub(crate) struct MaterialBindings<'a> {
    pub serial: u64,
    pub mat: &'a wgpu::TextureView,
    pub materials: &'a wgpu::Buffer,
    pub terrain: &'a wgpu::Buffer,
    pub liquid_cells: &'a wgpu::TextureView,
    pub liquid_box: &'a wgpu::Buffer,
    pub dims_light: bool,
}

#[cfg(not(feature = "gfx-world-mirrors"))]
#[derive(Default)]
pub(crate) struct TerrainAdapter;

#[cfg(not(feature = "gfx-world-mirrors"))]
const _: () = assert!(std::mem::size_of::<TerrainAdapter>() == 0);

#[cfg(not(feature = "gfx-world-mirrors"))]
impl TerrainAdapter {
    pub(crate) fn material_bindings(&self) -> Option<MaterialBindings<'_>> {
        None
    }

    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    pub(crate) fn draw<'a>(&'a self, _pass: &mut wgpu::RenderPass<'a>, _globals_bg: &'a wgpu::BindGroup) {}
}

#[cfg(not(feature = "gfx-world-mirrors"))]
impl OptionalPass for TerrainAdapter {}

#[cfg(feature = "gfx-world-mirrors")]
fn build_pipe(b: &Build, terrain_pl: &wgpu::PipelineLayout) -> wgpu::RenderPipeline {
    let gbuffer = [color_target(Fmt::Rgba8UnormSrgb), color_target(Fmt::Rgba8Unorm), color_target(Fmt::Rgba8Unorm)];
    let depth = wgpu::DepthStencilState {
        format: Fmt::Depth24Plus,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let module = b.module("terrain", &["paint_read.wgsl", "terrain.wgsl"]);
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("terrain"),
        layout: Some(terrain_pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: Some(depth),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &gbuffer }),
        multiview_mask: None,
        cache: None,
    })
}

/// Lazy adapter for `TerrainGpu` mirror and pipeline (zero VRAM and zero pipelines until first terrain draw).
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Default)]
pub(crate) struct TerrainAdapter {
    mirror: Option<TerrainGpu>,
    /// The mirror of the terrain of Foresight's film (SPEC 6): made the first time a film is
    /// drawn, and kept. The film's terrain is a copy of the live one that is made again for
    /// each showing, so this mirror follows two terrains: `film_differs` says where.
    film: Option<TerrainGpu>,
    /// Outside this rectangle the film's mirror holds the live terrain's pixels: the bounds
    /// of what the film's terrain changed in the showing the mirror follows, and of what the
    /// live terrain changed since. A new showing uploads it, and no more.
    film_differs: Option<Rect>,
    /// The showing the film's mirror follows (`film::Future::run`).
    film_run: u64,
    draws_film: bool,
    pipe: Option<wgpu::RenderPipeline>,
}

/// x0, y0, x1, y1 in the terrain's pixels, x1 and y1 exclusive.
#[cfg(feature = "gfx-world-mirrors")]
type Rect = (u32, u32, u32, u32);

#[cfg(feature = "gfx-world-mirrors")]
fn bounds(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))),
        (a, b) => a.or(b),
    }
}

/// A terrain to mirror, with what its surface is drawn by: the Wave Field of its world and
/// that world's clock, in seconds and in ticks.
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Copy, Clone)]
pub(crate) struct Shown<'a> {
    terrain: Option<&'a Terrain>,
    waves: &'a WaveField,
    wave_time: f32,
    world_tick: f32,
}

#[cfg(feature = "gfx-world-mirrors")]
impl<'a> Shown<'a> {
    /// The terrain of `world` at world tick `tick`, of `tick_rate` ticks a second.
    pub(crate) fn of(world: &'a voidlith_sim::world::World, tick: u64, tick_rate: f32) -> Shown<'a> {
        Shown { terrain: world.terrain.as_ref(), waves: &world.waves, wave_time: tick as f32 / tick_rate, world_tick: voidlith_sim::wind::gust_tick(tick) }
    }
}

#[cfg(feature = "gfx-world-mirrors")]
impl TerrainAdapter {
    /// Brings the live terrain's mirror up to date, and the film's when a frame draws a film:
    /// `film` is the film's terrain and which showing of the film it is. The next `draw`
    /// draws the film's terrain if one was given.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        layout: &wgpu::BindGroupLayout,
        terrain_pl: &wgpu::PipelineLayout,
        live: Shown<'_>,
        film: Option<(Shown<'_>, u64)>,
        layers: &[[f32; 4]],
        liquid_waves: f32,
    ) {
        if live.terrain.is_some() && self.pipe.is_none() {
            self.pipe = Some(
                Build::attempt(gpu, shaders, |b| build_pipe(b, terrain_pl))
                    .unwrap_or_else(|e| panic!("the terrain shader does not compile: {e}")),
            );
        }
        let synced = TerrainGpu::sync(&mut self.mirror, gpu, layout, live, layers, liquid_waves, None);
        if synced.made || live.terrain.is_none() {
            (self.film, self.film_differs) = (None, None);
        } else if self.film.is_some() {
            self.film_differs = bounds(self.film_differs, synced.dirty);
        }
        self.draws_film = film.is_some();
        let Some((shown, run)) = film else { return };
        let again = run != self.film_run;
        let stale = if again { self.film_differs.take() } else { None };
        let synced = TerrainGpu::sync(&mut self.film, gpu, layout, shown, layers, liquid_waves, stale);
        self.film_differs = bounds(self.film_differs, synced.dirty);
        self.film_run = run;
    }

    /// How many pixels of terrain the film's mirror holds: 0 with none.
    #[cfg(feature = "gfx-foresight")]
    pub(crate) fn film_pixels(&self) -> usize {
        self.film.as_ref().map_or(0, |mirror| (mirror.w * mirror.h) as usize)
    }

    pub(crate) fn material_bindings(&self) -> Option<MaterialBindings<'_>> {
        let mirror = if self.draws_film { &self.film } else { &self.mirror };
        mirror.as_ref().map(TerrainGpu::material_bindings)
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, globals_bg: &'a wgpu::BindGroup) {
        let mirror = if self.draws_film { &self.film } else { &self.mirror };
        if let (Some(mirror), Some(pipe)) = (mirror, &self.pipe) {
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, globals_bg, &[]);
            pass.set_bind_group(1, mirror.bind(), &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(feature = "gfx-world-mirrors")]
impl OptionalPass for TerrainAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.pipe.as_ref().map(|_| build_pipe(b, &layouts.terrain_pl)))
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

/// What a sync found: whether the mirror was made anew, with every pixel uploaded, and the
/// rectangle the terrain said had changed since its last sync.
#[cfg(feature = "gfx-world-mirrors")]
struct Synced {
    made: bool,
    dirty: Option<Rect>,
}

#[cfg(feature = "gfx-world-mirrors")]
const LIQUID_CELL: u32 = 16;

#[cfg(feature = "gfx-world-mirrors")]
struct LiquidCells {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    wet_box: wgpu::Buffer,
    cols: u32,
    wet: Vec<u8>,
    in_sync: bool,
    any_wet: bool,
}

#[cfg(feature = "gfx-world-mirrors")]
impl LiquidCells {
    fn new(gpu: &Gpu, w: u32, h: u32) -> Self {
        let (cols, rows) = (w.div_ceil(LIQUID_CELL), h.div_ceil(LIQUID_CELL));
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("terrain liquid cells"),
            size: wgpu::Extent3d { width: cols, height: rows, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let wet_box = gpu.uniform_buffer("terrain liquid box", 16);
        LiquidCells { tex, view, wet_box, cols, wet: vec![0; (cols * rows) as usize], in_sync: false, any_wet: false }
    }

    fn sync(&mut self, gpu: &Gpu, terrain: &Terrain, changed: Option<Rect>, all: bool) {
        if !terrain.dims_light() {
            (self.in_sync, self.any_wet) = (false, false);
            return;
        }
        let (w, h) = terrain.size();
        let rect = if all || !self.in_sync { Some((0, 0, w, h)) } else { changed };
        self.in_sync = true;
        let Some((x0, y0, x1, y1)) = rect else { return };
        let absorb = &terrain.gpu_materials().light_absorb;
        let dims: [bool; 256] = std::array::from_fn(|m| absorb[m.min(absorb.len() - 1)][..3].iter().any(|&a| a > 0.0));
        let mat = terrain.mat_bytes();
        let (cx0, cy0, cx1, cy1) = (x0 / LIQUID_CELL, y0 / LIQUID_CELL, x1.div_ceil(LIQUID_CELL), y1.div_ceil(LIQUID_CELL));
        for cy in cy0..cy1 {
            let rows = cy * LIQUID_CELL..((cy + 1) * LIQUID_CELL).min(h);
            for cx in cx0..cx1 {
                let (left, right) = (cx * LIQUID_CELL, ((cx + 1) * LIQUID_CELL).min(w));
                let wet = rows.clone().any(|y| mat[(y * w + left) as usize..(y * w + right) as usize].iter().any(|&m| dims[m as usize]));
                self.wet[(cy * self.cols + cx) as usize] = wet as u8;
            }
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.tex, mip_level: 0, origin: wgpu::Origin3d { x: cx0, y: cy0, z: 0 }, aspect: wgpu::TextureAspect::All },
            &self.wet,
            wgpu::TexelCopyBufferLayout { offset: (cy0 * self.cols + cx0) as u64, bytes_per_row: Some(self.cols), rows_per_image: None },
            wgpu::Extent3d { width: cx1 - cx0, height: cy1 - cy0, depth_or_array_layers: 1 },
        );
        let (mut lo, mut hi) = ([u32::MAX; 2], [0u32; 2]);
        for (i, _) in self.wet.iter().enumerate().filter(|(_, wet)| **wet != 0) {
            let (x, y) = (i as u32 % self.cols, i as u32 / self.cols);
            (lo, hi) = ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x + 1), hi[1].max(y + 1)]);
        }
        let px = |c: u32| (c * LIQUID_CELL) as f32;
        self.any_wet = lo[0] <= hi[0];
        let wet_box = if self.any_wet { [px(lo[0]), px(lo[1]), px(hi[0]), px(hi[1])] } else { [0.0; 4] };
        gpu.queue.write_buffer(&self.wet_box, 0, bytemuck::cast_slice(&wet_box));
    }
}

#[cfg(feature = "gfx-world-mirrors")]
pub(super) struct TerrainGpu {
    id: u64,
    serial: u64,
    mat_view: wgpu::TextureView,
    liquid_cells: LiquidCells,
    w: u32,
    h: u32,
    back_gen: voidlith_sim::types::Version,
    see_through_gen: voidlith_sim::types::Version,
    waves_uploaded: bool,
    tex: wgpu::Texture,
    mat_tex: wgpu::Texture,
    back_tex: wgpu::Texture,
    uniform: wgpu::Buffer,
    see_through: wgpu::Buffer,
    waves: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

#[cfg(feature = "gfx-world-mirrors")]
impl TerrainGpu {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, id: u64, w: u32, h: u32) -> Self {
        let make = |label| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let (tex, back_tex) = (make("terrain"), make("terrain back wall"));
        let view = tex.create_view(&Default::default());
        let mat_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("terrain materials"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mat_view = mat_tex.create_view(&Default::default());
        let back_view = back_tex.create_view(&Default::default());
        let uniform = gpu.uniform_buffer("terrain", TERRAIN_BYTES);
        let see_through = gpu.uniform_buffer("terrain materials", MATERIALS_BYTES);
        let waves = gpu.uniform_buffer("terrain waves", std::mem::size_of::<WaveFieldUniform>() as u64);
        let bind = gpu.bind(
            "terrain",
            layout,
            &[
                uniform.as_entire_binding(),
                wgpu::BindingResource::TextureView(&view),
                wgpu::BindingResource::TextureView(&back_view),
                wgpu::BindingResource::TextureView(&mat_view),
                see_through.as_entire_binding(),
                waves.as_entire_binding(),
            ],
        );
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let liquid_cells = LiquidCells::new(gpu, w, h);
        Self { id, serial, mat_view, liquid_cells, w, h, back_gen: Default::default(), see_through_gen: Default::default(), waves_uploaded: false, tex, mat_tex, back_tex, uniform, see_through, waves, bind }
    }

    pub(super) fn bind(&self) -> &wgpu::BindGroup {
        &self.bind
    }

    pub(super) fn material_bindings(&self) -> MaterialBindings<'_> {
        MaterialBindings { serial: self.serial, mat: &self.mat_view, materials: &self.see_through, terrain: &self.uniform, liquid_cells: &self.liquid_cells.view, liquid_box: &self.liquid_cells.wet_box, dims_light: self.liquid_cells.any_wet }
    }

    /// Synchronises the lazy GPU mirror with `&Terrain` and `&WaveField`, allocating or
    /// replacing it when the terrain changes and uploading only dirty rectangles and active
    /// Wave Impulses once warm. `stale` is a rectangle the mirror holds other pixels in than
    /// the terrain's, beside what the terrain says changed: it is uploaded too.
    fn sync(slot: &mut Option<Self>, gpu: &Gpu, layout: &wgpu::BindGroupLayout, shown: Shown<'_>, layers: &[[f32; 4]], liquid_waves: f32, stale: Option<Rect>) -> Synced {
        let Shown { terrain, waves, wave_time, world_tick } = shown;
        let Some(terrain) = terrain else {
            *slot = None;
            return Synced { made: false, dirty: None };
        };
        let (w, h) = terrain.size();
        let full = slot.as_ref().is_none_or(|g| g.id != terrain.id() || g.w != w || g.h != h);
        if full {
            *slot = Some(Self::new(gpu, layout, terrain.id(), w, h));
        }
        let mirror = slot.as_mut().unwrap();

        let dirty = terrain.take_dirty();
        let rect = if full { Some((0, 0, w, h)) } else { bounds(dirty, stale) };
        if let Some((x0, y0, x1, y1)) = rect {
            terrain.set_last_upload((x1 - x0) * (y1 - y0));
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &mirror.mat_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                terrain.mat_bytes(),
                wgpu::TexelCopyBufferLayout {
                    offset: (y0 * w + x0) as u64,
                    bytes_per_row: Some(w),
                    rows_per_image: None,
                },
                wgpu::Extent3d { width: x1 - x0, height: y1 - y0, depth_or_array_layers: 1 },
            );
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &mirror.tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                terrain.px_bytes(),
                wgpu::TexelCopyBufferLayout {
                    offset: ((y0 * w + x0) * 4) as u64,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d { width: x1 - x0, height: y1 - y0, depth_or_array_layers: 1 },
            );
        } else {
            terrain.set_last_upload(0);
        }

        let back_gen = terrain.back_gen();
        if (full || mirror.back_gen != back_gen)
            && let Some(back) = terrain.back_px()
        {
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &mirror.back_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                back,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        mirror.back_gen = back_gen;

        let see_through_gen = terrain.see_through_gen();
        let table_changed = full || mirror.see_through_gen != see_through_gen;
        if table_changed {
            gpu.queue.write_buffer(&mirror.see_through, 0, bytemuck::bytes_of(terrain.gpu_materials()));
            mirror.see_through_gen = see_through_gen;
        }
        mirror.liquid_cells.sync(gpu, terrain, rect, table_changed);

        if !waves.is_empty() {
            let packed = waves.pack_uniform();
            gpu.queue.write_buffer(&mirror.waves, 0, bytemuck::bytes_of(&packed));
            mirror.waves_uploaded = true;
        } else if mirror.waves_uploaded || full {
            gpu.queue.write_buffer(&mirror.waves, 0, bytemuck::cast_slice(&[0u32; 4]));
            mirror.waves_uploaded = false;
        }

        let depth = 1.0 - (terrain.layer as f32 / 256.0) * 0.999 - 0.0005;
        let paint = layers[terrain.layer as usize][3];
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let u = TerrainUniform {
            origin: terrain.origin.into(),
            size: [w as f32, h as f32],
            depth,
            bevel: terrain.bevel,
            back_dim: terrain.back_dim,
            paint,
            liquid_waves: finite(liquid_waves).max(0.0),
            wave_time: finite(wave_time),
            world_tick: finite(world_tick),
            light_dims: terrain.dims_light() as u8 as f32,
            flame_feed: [finite(terrain.fire.fluid_smoke).max(0.0), finite(terrain.fire.fluid_heat).max(0.0)],
            _pad: [0.0; 2],
        };
        gpu.queue.write_buffer(&mirror.uniform, 0, bytemuck::bytes_of(&u));
        Synced { made: full, dirty }
    }
}
