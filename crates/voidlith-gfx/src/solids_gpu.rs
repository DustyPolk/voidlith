//! GPU copy of the Moving Solids (SPEC 15.3). The pixel pools go up only when a shape is made
//! or taken away; each frame the visible solids go up as a small instance list. Nothing is
//! made, uploaded or drawn while there are no solids in view.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-world-mirrors", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-world-mirrors")]
use super::engine_shaders::{Build, EngineShaders};
#[cfg(feature = "gfx-world-mirrors")]
use super::gpu::{Gpu, color_target};
#[cfg(feature = "sim-world")]
use voidlith_sim::solids::MovingSolids;
#[cfg(feature = "gfx-world-mirrors")]
use voidlith_sim::solids::draw::Fill;
#[cfg(feature = "gfx-world-mirrors")]
use voidlith_sim::solids::{MAX_MASK_WORDS, MAX_MOVING_SOLIDS, MAX_SOLID_PIXELS};
#[cfg(feature = "sim-world")]
use glam::Vec2;
#[cfg(feature = "gfx-world-mirrors")]
use wgpu::TextureFormat as Fmt;

#[cfg(not(feature = "gfx-world-mirrors"))]
#[derive(Default)]
pub(crate) struct SolidsAdapter;

#[cfg(not(feature = "gfx-world-mirrors"))]
const _: () = assert!(std::mem::size_of::<SolidsAdapter>() == 0);

#[cfg(not(feature = "gfx-world-mirrors"))]
impl SolidsAdapter {
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    pub(crate) fn draw<'a>(&'a self, _pass: &mut wgpu::RenderPass<'a>, _globals_bg: &'a wgpu::BindGroup) {}
}

#[cfg(not(feature = "gfx-world-mirrors"))]
impl OptionalPass for SolidsAdapter {}

#[cfg(all(not(feature = "gfx-world-mirrors"), feature = "sim-world"))]
pub(super) fn in_view(_solids: &MovingSolids, _layers: &[[f32; 4]], _origin: Vec2, _internal: (u32, u32)) -> usize {
    0
}

#[cfg(feature = "gfx-world-mirrors")]
fn build_pipe(b: &Build, solids_pl: &wgpu::PipelineLayout) -> wgpu::RenderPipeline {
    let gbuffer = [color_target(Fmt::Rgba8UnormSrgb), color_target(Fmt::Rgba8Unorm), color_target(Fmt::Rgba8Unorm)];
    let depth = wgpu::DepthStencilState {
        format: Fmt::Depth24Plus,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let module = b.module("solids", &["solids.wgsl"]);
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("solids"),
        layout: Some(solids_pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: Some(depth),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &gbuffer }),
        multiview_mask: None,
        cache: None,
    })
}

/// Lazy adapter for `SolidsGpu` mirror and pipeline (zero GPU buffers and zero pipelines until first solid).
#[cfg(feature = "gfx-world-mirrors")]
#[derive(Default)]
pub(crate) struct SolidsAdapter {
    mirror: Option<SolidsGpu>,
    /// The mirror of the Moving Solids of Foresight's film (SPEC 6): made the first time a
    /// film with solids is drawn, and kept.
    film: Option<SolidsGpu>,
    draws_film: bool,
    pipe: Option<wgpu::RenderPipeline>,
}

#[cfg(feature = "gfx-world-mirrors")]
impl SolidsAdapter {
    /// Brings up to date the mirror of the solids the frame draws: the live world's, or
    /// those of a film. The next `draw` draws them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        layout: &wgpu::BindGroupLayout,
        solids_pl: &wgpu::PipelineLayout,
        solids: &MovingSolids,
        film: Option<&MovingSolids>,
        layers: &[[f32; 4]],
        origin: Vec2,
        internal: (u32, u32),
    ) {
        let drawn = film.unwrap_or(solids);
        if !drawn.is_empty() && self.pipe.is_none() {
            self.pipe = Some(
                Build::attempt(gpu, shaders, |b| build_pipe(b, solids_pl))
                    .unwrap_or_else(|e| panic!("the solids shader does not compile: {e}")),
            );
        }
        self.draws_film = film.is_some();
        match film {
            Some(solids) => SolidsGpu::sync(&mut self.film, gpu, layout, solids, layers, origin, internal),
            None => SolidsGpu::sync(&mut self.mirror, gpu, layout, solids, layers, origin, internal),
        }
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, globals_bg: &'a wgpu::BindGroup) {
        let mirror = if self.draws_film { &self.film } else { &self.mirror };
        if let (Some(mirror), Some(pipe)) = (mirror.as_ref().filter(|m| m.count > 0), &self.pipe) {
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, globals_bg, &[]);
            pass.set_bind_group(1, mirror.bind(), &[]);
            pass.draw(0..4, 0..mirror.count);
        }
    }
}

#[cfg(feature = "gfx-world-mirrors")]
impl OptionalPass for SolidsAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.pipe.as_ref().map(|_| build_pipe(b, &layouts.solids_pl)))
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

#[cfg(feature = "gfx-world-mirrors")]
#[repr(C)]
#[derive(Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Inst {
    rect: [i32; 4],
    shape: [u32; 4],
    color: [f32; 4],
}

#[cfg(feature = "gfx-world-mirrors")]
pub(super) struct SolidsGpu {
    insts: wgpu::Buffer,
    masks: wgpu::Buffer,
    rank: wgpu::Buffer,
    texels: wgpu::Buffer,
    bind: wgpu::BindGroup,
    /// The `shape_version` the pools on the GPU are from.
    version: Option<voidlith_sim::types::Version>,
    /// Working memory of the upload, taken once.
    rank_scratch: Vec<u32>,
    texel_scratch: Vec<u32>,
    /// How many instances the frame draws.
    pub(super) count: u32,
}

#[cfg(feature = "gfx-world-mirrors")]
fn linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Fills `list` with the solids in view, in slot order, and returns how many. Works on the
/// stack only.
#[cfg(feature = "gfx-world-mirrors")]
fn instances(solids: &MovingSolids, layers: &[[f32; 4]], origin: Vec2, internal: (u32, u32), list: &mut [Inst; MAX_MOVING_SOLIDS]) -> usize {
    let mut n = 0;
    for d in solids.draws() {
        let lay = layers[d.layer as usize];
        let shift = [(origin.x as f64 * lay[0] as f64 + 0.5).floor() as i64, (origin.y as f64 * lay[1] as f64 + 0.5).floor() as i64];
        let (x, y) = (d.pos.x as i64 - shift[0], d.pos.y as i64 - shift[1]);
        let (w, h) = (d.size.x as i64, d.size.y as i64);
        if x >= internal.0 as i64 || y >= internal.1 as i64 || x + w <= 0 || y + h <= 0 {
            continue;
        }
        let depth = 1.0 - (d.layer as f32 / 256.0) * 0.999 - 0.0005;
        let (shape, color) = match d.fill {
            Fill::Box(c) => ([0, 0, 0, 0], [linear(c[0]), linear(c[1]), linear(c[2]), depth]),
            Fill::Pixels { words, first } => ([words, d.stride() as u32, first, 1], [0.0, 0.0, 0.0, depth]),
        };
        list[n] = Inst { rect: [x as i32, y as i32, w as i32, h as i32], shape, color };
        n += 1;
    }
    n
}

/// How many Moving Solids a frame seen from `origin` draws, by the same test the upload uses.
#[cfg(feature = "gfx-world-mirrors")]
pub(super) fn in_view(solids: &MovingSolids, layers: &[[f32; 4]], origin: Vec2, internal: (u32, u32)) -> usize {
    instances(solids, layers, origin, internal, &mut [Inst::default(); MAX_MOVING_SOLIDS])
}

#[cfg(feature = "gfx-world-mirrors")]
impl SolidsGpu {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout) -> Self {
        let storage = |label, bytes| gpu.buffer(label, bytes, wgpu::BufferUsages::STORAGE);
        let insts = gpu.uniform_buffer("solid instances", (MAX_MOVING_SOLIDS * size_of::<Inst>()) as u64);
        let masks = storage("solid masks", (MAX_MASK_WORDS * 8) as u64);
        let rank = storage("solid ranks", (MAX_MASK_WORDS * 4) as u64);
        let texels = storage("solid texels", (MAX_SOLID_PIXELS * 4) as u64);
        let bind = gpu.bind(
            "solids",
            layout,
            &[insts.as_entire_binding(), masks.as_entire_binding(), rank.as_entire_binding(), texels.as_entire_binding()],
        );
        Self { insts, masks, rank, texels, bind, version: None, rank_scratch: Vec::with_capacity(MAX_MASK_WORDS), texel_scratch: Vec::with_capacity(MAX_SOLID_PIXELS), count: 0 }
    }

    pub(super) fn bind(&self) -> &wgpu::BindGroup {
        &self.bind
    }

    /// Brings the copy up to date for a frame whose internal image shows the world from
    /// `origin`, and counts the solids to draw. Positions go up as whole pixels, worked out
    /// in integers so a far place stays exact.
    pub(super) fn sync(slot: &mut Option<Self>, gpu: &Gpu, layout: &wgpu::BindGroupLayout, solids: &MovingSolids, layers: &[[f32; 4]], origin: Vec2, internal: (u32, u32)) {
        if solids.is_empty() {
            if let Some(m) = slot {
                m.count = 0;
            }
            return;
        }
        let m = slot.get_or_insert_with(|| Self::new(gpu, layout));
        if m.version != Some(solids.shape_version()) {
            m.version = Some(solids.shape_version());
            m.upload_pools(gpu, solids);
        }
        let mut list = [Inst::default(); MAX_MOVING_SOLIDS];
        let n = instances(solids, layers, origin, internal, &mut list);
        m.count = n as u32;
        if n > 0 {
            gpu.queue.write_buffer(&m.insts, 0, bytemuck::cast_slice(&list[..n]));
        }
    }

    fn upload_pools(&mut self, gpu: &Gpu, solids: &MovingSolids) {
        let (masks, texels) = solids.pools();
        self.rank_scratch.clear();
        self.rank_scratch.resize(masks.len(), 0);
        for d in solids.draws() {
            if let Fill::Pixels { words, .. } = d.fill {
                let at = words as usize;
                let mut seen = 0;
                for (r, w) in self.rank_scratch[at..at + d.stride() * d.size.y as usize].iter_mut().zip(&masks[at..]) {
                    *r = seen;
                    seen += w.count_ones();
                }
            }
        }
        self.texel_scratch.clear();
        self.texel_scratch.extend(texels.iter().map(|t| u32::from_le_bytes(t.rgba)));
        if !masks.is_empty() {
            gpu.queue.write_buffer(&self.masks, 0, bytemuck::cast_slice(masks));
            gpu.queue.write_buffer(&self.rank, 0, bytemuck::cast_slice(&self.rank_scratch));
            gpu.queue.write_buffer(&self.texels, 0, bytemuck::cast_slice(&self.texel_scratch));
        }
    }
}
