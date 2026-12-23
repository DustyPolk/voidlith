//! Global illumination pass by radiance cascades (SPEC.md section 9.5).
//!
//! `GiAdapter` lazily allocates the GI render targets (`gi_scene`, `gi_sdf`, `gi`, `cascade[2]`),
//! uniform buffers, bind groups, layouts, and 4 pipelines upon the first active `Gi::RadianceCascades`
//! frame, costing zero VRAM and zero compiled pipelines while `Gi::Off`.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-gi", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-gi", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
use super::Targets;
#[cfg(feature = "gfx-gi")]
use super::engine_shaders::Jobs;
use super::engine_shaders::EngineShaders;
#[cfg(feature = "gfx-gi")]
use super::engine_shaders::Build;
use super::gpu::Gpu;
#[cfg(feature = "gfx-inspect")]
use super::gpu::Standins;
#[cfg(feature = "gfx-gi")]
use super::gpu::{Tex, bgl_sampler, bgl_tex, bgl_uniform, color_attachment, color_target, fullscreen_pass, pass_label, tex_vram_bytes};
use super::pipelines::Pipelines;
#[cfg(feature = "gfx-gi")]
use super::sdf;
use super::sdf::SdfPass;
#[cfg(feature = "gfx-gi")]
use super::temporal::TemporalState;
use super::timing::GpuTimer;
#[cfg(feature = "gfx-gi")]
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "gfx-gi")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-gi")]
use wgpu::TextureFormat as Fmt;

/// Most cascades global illumination can use. The cascade textures are sized for this many.
pub const MAX_CASCADES: u32 = 6;

/// The probe grids of cascades with a spacing up to this many pixels are fixed to the world, not the screen.
#[cfg(feature = "gfx-gi")]
const GI_ANCHOR: f32 = 8.0;

/// Global illumination (SPEC.md section 9.5).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Gi {
    Off,
    /// Radiance cascades: every glowing pixel is a light source, shadows come from the same
    /// occluders as direct light, and lit surfaces pass their colour on.
    RadianceCascades {
        /// How many cascades, 1 to `MAX_CASCADES`. Light reaches `interval * (4^cascades - 1) / 3`
        /// pixels: 341 with five cascades, 1365 with six.
        cascades: u32,
        /// Length in pixels of the lowest cascade's rays. Each cascade above is four times as long.
        interval: f32,
        /// How strongly glowing pixels light the scene.
        strength: f32,
        /// Share of the light a surface receives that it sends on, tinted by its colour. 0 to 1.
        bounce: f32,
    },
}

impl Gi {
    /// The starting configuration: five cascades, enough to cross a 320x180 view.
    pub fn radiance_cascades() -> Gi {
        Gi::RadianceCascades { cascades: 5, interval: 1.0, strength: 3.0, bounce: 0.8 }
    }
}

/// Cascade texture size for an internal image: rounded up to whole probes at `MAX_CASCADES`.
#[cfg(feature = "gfx-gi")]
pub(crate) fn cascade_size(internal: (u32, u32)) -> (u32, u32) {
    let top = 1u32 << MAX_CASCADES;
    (internal.0.div_ceil(top) * top, internal.1.div_ceil(top) * top)
}

#[cfg(not(feature = "gfx-gi"))]
pub(crate) struct GiAdapter;

#[cfg(not(feature = "gfx-gi"))]
const _: () = assert!(std::mem::size_of::<GiAdapter>() == 0);

#[cfg(not(feature = "gfx-gi"))]
impl GiAdapter {
    pub(crate) fn new(_internal: (u32, u32)) -> GiAdapter {
        GiAdapter
    }

    pub(crate) fn ran_on(&self, _frame_no: u64) -> bool {
        false
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn gi_view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.rgba16f.view
    }

    pub(crate) fn bind_fluid(&mut self, _gpu: &Gpu, _t: &Targets, _dye: [&wgpu::TextureView; 2], _linear: &wgpu::Sampler) {}

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        _gpu: &Gpu,
        _shaders: &EngineShaders,
        _globals_layout: &wgpu::BindGroupLayout,
        _sdf_layout: &wgpu::BindGroupLayout,
        _terrain_layout: &wgpu::BindGroupLayout,
        _enc: &mut wgpu::CommandEncoder,
        _timer: &mut GpuTimer,
        _row: usize,
        _pipes: &Pipelines,
        _globals: &wgpu::BindGroup,
        _terrain: &wgpu::BindGroup,
        _liquid: bool,
        _sdf_pass: &SdfPass,
        _t: &Targets,
        _dye_views: [&wgpu::TextureView; 2],
        _linear: &wgpu::Sampler,
        _gi: Gi,
        _fluid_gi: Option<(usize, u32, super::fluid::FluidLook)>,
        _origin: Vec2,
        _frame_no: u64,
    ) -> bool {
        false
    }
}

#[cfg(not(feature = "gfx-gi"))]
impl OptionalPass for GiAdapter {}

/// Shared by `gi_scene.wgsl` and `gi_gather.wgsl`.
#[cfg(feature = "gfx-gi")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct GiParams {
    shift: [f32; 2],
    strength: f32,
    bounce: f32,
    history: f32,
    pad: f32,
    size: [f32; 2],
    anchor: [f32; 2],
    pad1: [f32; 2],
}

/// One cascade's settings, for `gi_cascade.wgsl`.
#[cfg(feature = "gfx-gi")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct GiLevel {
    side: f32,
    t0: f32,
    t1: f32,
    has_upper: f32,
    size: [f32; 2],
    anchor: [f32; 2],
}

/// Fluid emission & smoke-occlusion parameters read by `gi_scene.wgsl`.
#[cfg(feature = "gfx-gi")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FluidGiParams {
    warm: [f32; 4],
    hot: [f32; 4],
    /// x enabled, y scale, z gi_emit, w smoke_occlude.
    params: [f32; 4],
    /// x opacity, y glow.
    params2: [f32; 4],
}

#[cfg(feature = "gfx-gi")]
pub(crate) struct GiPipes {
    pub gi_scene: wgpu::RenderPipeline,
    pub gi_init: wgpu::RenderPipeline,
    pub gi_cascade: wgpu::RenderPipeline,
    pub gi_gather: wgpu::RenderPipeline,
    pub with_liquid: LiquidPipes,
}

#[cfg(feature = "gfx-gi")]
pub(crate) struct LiquidPipes {
    pub gi_scene: wgpu::RenderPipeline,
    pub gi_absorb: wgpu::RenderPipeline,
    pub gi_cascade: wgpu::RenderPipeline,
}

#[cfg(feature = "gfx-gi")]
impl GiPipes {
    pub(crate) fn build(
        b: &Build,
        globals: &wgpu::BindGroupLayout,
        sdf: &wgpu::BindGroupLayout,
        terrain: &wgpu::BindGroupLayout,
        scene_layout: &wgpu::BindGroupLayout,
        absorb_layout: &wgpu::BindGroupLayout,
        level_layout: &wgpu::BindGroupLayout,
        gather_layout: &wgpu::BindGroupLayout,
    ) -> GiPipes {
        let rgba16 = [color_target(Fmt::Rgba16Float)];
        let plus = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let mut jobs = Jobs::default();
        let scene_and_absorb = [color_target(Fmt::Rgba16Float), color_target(Fmt::Rgba16Float)];
        let gi_scene = jobs.add(|| b.fullscreen_file("gi scene", "gi_scene.wgsl", "fs", &[globals, scene_layout, terrain], &rgba16));
        let scene_with_liquid = jobs.add(|| b.fullscreen_file("gi scene with liquid", "gi_scene.wgsl", "fs_with_liquid", &[globals, scene_layout, terrain], &scene_and_absorb));
        let gi_absorb = jobs.add(|| b.fullscreen_file("gi absorb", "gi_cascade.wgsl", "fs_absorb", &[globals, absorb_layout], &rgba16));
        let cascade_with_liquid = jobs.add(|| b.fullscreen_file("gi cascade with liquid", "gi_cascade.wgsl", "fs_with_liquid", &[globals, level_layout, terrain], &rgba16));
        let gi_init = jobs.add(|| b.fullscreen_file("gi sdf init", "sdf.wgsl", "fs_init_alpha", &[globals, sdf], &rgba16));
        let gi_cascade = jobs.add(|| b.fullscreen_file("gi cascade", "gi_cascade.wgsl", "fs", &[globals, level_layout, terrain], &rgba16));
        let gi_gather = jobs.add(|| {
            b.fullscreen_file(
                "gi gather",
                "gi_gather.wgsl",
                "fs",
                &[globals, gather_layout],
                &[
                    color_target(Fmt::Rgba16Float),
                    Some(wgpu::ColorTargetState { format: Fmt::Rgba16Float, blend: Some(wgpu::BlendState { color: plus, alpha: keep }), write_mask: wgpu::ColorWrites::ALL }),
                ],
            )
        });
        b.run(jobs);
        GiPipes {
            gi_scene: gi_scene.take(),
            gi_init: gi_init.take(),
            gi_cascade: gi_cascade.take(),
            gi_gather: gi_gather.take(),
            with_liquid: LiquidPipes { gi_scene: scene_with_liquid.take(), gi_absorb: gi_absorb.take(), gi_cascade: cascade_with_liquid.take() },
        }
    }
}

#[cfg(feature = "gfx-gi")]
struct AbsorbMips {
    tex: wgpu::Texture,
    whole: wgpu::TextureView,
    each: Vec<wgpu::TextureView>,
}

#[cfg(feature = "gfx-gi")]
impl AbsorbMips {
    const BINDING: u32 = 4;
    const COARSEST_TEXEL_LOG2: u32 = 6;

    fn new(gpu: &Gpu, (w, h): (u32, u32)) -> AbsorbMips {
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gi absorb"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: (w.max(h).ilog2() + 1).min(Self::COARSEST_TEXEL_LOG2 + 1),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Fmt::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let each = (0..tex.mip_level_count())
            .map(|mip| tex.create_view(&wgpu::TextureViewDescriptor { base_mip_level: mip, mip_level_count: Some(1), ..Default::default() }))
            .collect();
        AbsorbMips { whole: tex.create_view(&wgpu::TextureViewDescriptor::default()), each, tex }
    }

    fn vram_bytes(&self) -> u64 {
        let texels = |mip: u32| (self.tex.width() >> mip).max(1) as u64 * (self.tex.height() >> mip).max(1) as u64;
        (0..self.tex.mip_level_count()).map(texels).sum::<u64>() * 8
    }
}

#[cfg(feature = "gfx-gi")]
struct GiTargets {
    gi_scene: Tex,
    gi_absorb: AbsorbMips,
    gi_sdf: Tex,
    gi: Tex,
    cascade: [Tex; 2],
}

#[cfg(feature = "gfx-gi")]
impl GiTargets {
    fn new(gpu: &Gpu, internal: (u32, u32)) -> GiTargets {
        let (iw, ih) = internal;
        let (cw, ch) = cascade_size(internal);
        GiTargets {
            gi_scene: gpu.tex("gi scene", iw, ih, Fmt::Rgba16Float),
            gi_absorb: AbsorbMips::new(gpu, internal),
            gi_sdf: gpu.tex("gi sdf", iw, ih, Fmt::R16Float),
            gi: gpu.tex("gi", iw, ih, Fmt::Rgba16Float),
            cascade: [gpu.tex("cascade a", cw, ch, Fmt::Rgba16Float), gpu.tex("cascade b", cw, ch, Fmt::Rgba16Float)],
        }
    }

    fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.gi_scene.tex)
            + self.gi_absorb.vram_bytes()
            + tex_vram_bytes(&self.gi_sdf.tex)
            + tex_vram_bytes(&self.gi.tex)
            + tex_vram_bytes(&self.cascade[0].tex)
            + tex_vram_bytes(&self.cascade[1].tex)
    }
}

#[cfg(feature = "gfx-gi")]
struct GiLayouts {
    scene: wgpu::BindGroupLayout,
    absorb: wgpu::BindGroupLayout,
    level: wgpu::BindGroupLayout,
    gather: wgpu::BindGroupLayout,
}

#[cfg(feature = "gfx-gi")]
impl GiLayouts {
    fn new(gpu: &Gpu) -> GiLayouts {
        let textures = |label: &str, count: u32| {
            let mut entries = vec![bgl_uniform(0, Stage::FRAGMENT)];
            entries.extend((1..=count).map(|b| bgl_tex(b, Stage::FRAGMENT, false)));
            gpu.layout(label, &entries)
        };
        let scene = gpu.layout(
            "gi scene",
            &[
                bgl_uniform(0, Stage::FRAGMENT),
                bgl_tex(1, Stage::FRAGMENT, false),
                bgl_tex(2, Stage::FRAGMENT, false),
                bgl_tex(3, Stage::FRAGMENT, false),
                bgl_tex(4, Stage::FRAGMENT, false),
                bgl_uniform(5, Stage::FRAGMENT),
                bgl_tex(6, Stage::FRAGMENT, true),
                bgl_sampler(7, Stage::FRAGMENT),
            ],
        );
        let absorb = gpu.layout("gi absorb", &[bgl_tex(AbsorbMips::BINDING, Stage::FRAGMENT, false)]);
        GiLayouts { scene, absorb, level: textures("gi cascade", 4), gather: textures("gi gather", 6) }
    }
}

#[cfg(feature = "gfx-gi")]
struct GiState {
    targets: GiTargets,
    layouts: GiLayouts,
    pipes: GiPipes,
    pass: GiPass,
}

/// Lazy adapter for radiance-cascade global illumination (zero VRAM and zero pipelines until first use).
#[cfg(feature = "gfx-gi")]
pub(crate) struct GiAdapter {
    internal: (u32, u32),
    state: Option<GiState>,
}

#[cfg(feature = "gfx-gi")]
impl GiAdapter {
    pub(crate) fn new(internal: (u32, u32)) -> GiAdapter {
        GiAdapter { internal, state: None }
    }

    pub(crate) fn ran_on(&self, frame_no: u64) -> bool {
        self.state.as_ref().is_some_and(|s| s.pass.ran_on(frame_no))
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn gi_view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        self.state.as_ref().map_or(&standins.rgba16f.view, |s| &s.targets.gi.view)
    }

    pub(crate) fn bind_fluid(&mut self, gpu: &Gpu, t: &Targets, dye: [&wgpu::TextureView; 2], linear: &wgpu::Sampler) {
        if let Some(s) = &mut self.state {
            s.pass.bind_fluid(gpu, &s.layouts.scene, t, &s.targets, dye, linear);
        }
    }

    /// Encodes GI when `gi` is `Gi::RadianceCascades`, lazily allocating targets, buffers, and
    /// pipelines on first active use. Returns `true` if GI targets were freshly allocated.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        sdf_layout: &wgpu::BindGroupLayout,
        terrain_layout: &wgpu::BindGroupLayout,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipes: &Pipelines,
        globals: &wgpu::BindGroup,
        terrain: &wgpu::BindGroup,
        liquid: bool,
        sdf_pass: &SdfPass,
        t: &Targets,
        dye_views: [&wgpu::TextureView; 2],
        linear: &wgpu::Sampler,
        gi: Gi,
        fluid_gi: Option<(usize, u32, super::fluid::FluidLook)>,
        origin: Vec2,
        frame_no: u64,
    ) -> bool {
        if !matches!(gi, Gi::RadianceCascades { .. }) {
            return false;
        }
        let mut created = false;
        if self.state.is_none() {
            let targets = GiTargets::new(gpu, self.internal);
            let layouts = GiLayouts::new(gpu);
            let gi_pipes = Build::attempt(gpu, shaders, |b| GiPipes::build(b, globals_layout, sdf_layout, terrain_layout, &layouts.scene, &layouts.absorb, &layouts.level, &layouts.gather))
                .unwrap_or_else(|e| panic!("the GI shaders do not compile: {e}"));
            let seeds_final = sdf_pass.seeds_final(t);
            let pass = GiPass::new(gpu, &layouts, sdf_layout, t, &targets, seeds_final, dye_views, linear, self.internal);
            self.state = Some(GiState { targets, layouts, pipes: gi_pipes, pass });
            created = true;
        }
        let s = self.state.as_mut().unwrap();
        s.pass.encode(gpu, enc, timer, row, pipes, &s.pipes, globals, terrain, liquid, sdf_pass, t, &s.targets, gi, fluid_gi, origin, frame_no);
        created
    }
}

#[cfg(feature = "gfx-gi")]
impl OptionalPass for GiAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.state.as_ref().map(|s| GiPipes::build(b, &layouts.globals, &layouts.sdf, &layouts.light_terrain, &s.layouts.scene, &s.layouts.absorb, &s.layouts.level, &s.layouts.gather)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipes: Option<GiPipes> = unstage(staged);
        if let (Some(s), Some(p)) = (&mut self.state, pipes) {
            s.pipes = p;
        }
    }

    fn vram_bytes(&self) -> u64 {
        self.state.as_ref().map_or(0, |s| s.targets.vram_bytes())
    }

    fn pipeline_count(&self) -> usize {
        if self.state.is_some() { 7 } else { 0 }
    }
}

#[cfg(feature = "gfx-gi")]
fn pass_over_terrain(
    enc: &mut wgpu::CommandEncoder,
    label: &str,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
    targets: &[Option<wgpu::RenderPassColorAttachment>],
    pipe: &wgpu::RenderPipeline,
    groups: [&wgpu::BindGroup; 3],
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: pass_label(label), color_attachments: targets, timestamp_writes, ..Default::default() });
    pass.set_pipeline(pipe);
    for (i, group) in groups.into_iter().enumerate() {
        pass.set_bind_group(i as u32, group, &[]);
    }
    pass.draw(0..3, 0..1);
}

/// Radiance-cascade global illumination pass.
#[cfg(feature = "gfx-gi")]
struct GiPass {
    scene_bgs: [wgpu::BindGroup; 2],
    absorb_from_mip: Vec<wgpu::BindGroup>,
    fluid_buf: wgpu::Buffer,
    init_bg: wgpu::BindGroup,
    level_bgs: Vec<wgpu::BindGroup>,
    level_bufs: Vec<wgpu::Buffer>,
    gather_bg: wgpu::BindGroup,
    params_buf: wgpu::Buffer,
    cascade_size: (u32, u32),
    internal: (u32, u32),
    temporal: TemporalState,
}

#[cfg(feature = "gfx-gi")]
impl GiPass {
    #[allow(clippy::too_many_arguments)]
    fn new(gpu: &Gpu, layouts: &GiLayouts, sdf_layout: &wgpu::BindGroupLayout, t: &Targets, gt: &GiTargets, seeds_final: &Tex, dye: [&wgpu::TextureView; 2], linear: &wgpu::Sampler, internal: (u32, u32)) -> GiPass {
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }
        let cascade_size = cascade_size(internal);
        let params_buf = gpu.uniform_buffer("gi", std::mem::size_of::<GiParams>() as u64);
        let fluid_buf = gpu.uniform_buffer("gi fluid", std::mem::size_of::<FluidGiParams>() as u64);
        let scene_bgs = Self::make_scene_bgs(gpu, &layouts.scene, &params_buf, &fluid_buf, t, gt, dye, linear);
        let absorb_from_mip = gt.gi_absorb.each[..gt.gi_absorb.each.len() - 1]
            .iter()
            .map(|finer| {
                let entries = [wgpu::BindGroupEntry { binding: AbsorbMips::BINDING, resource: wgpu::BindingResource::TextureView(finer) }];
                gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("gi absorb"), layout: &layouts.absorb, entries: &entries })
            })
            .collect();
        let init_bg = gpu.bind("gi sdf init", sdf_layout, &[view(&gt.gi_scene), sdf::jump_buf(gpu, 0.0).as_entire_binding()]);
        let level_bufs: Vec<wgpu::Buffer> = (0..MAX_CASCADES).map(|_| gpu.uniform_buffer("gi cascade", std::mem::size_of::<GiLevel>() as u64)).collect();
        // Level i writes cascade[i % 2] and reads the level above from the other one.
        let level_bgs: Vec<wgpu::BindGroup> = level_bufs
            .iter()
            .enumerate()
            .map(|(i, buf)| gpu.bind("gi cascade", &layouts.level, &[buf.as_entire_binding(), view(&gt.gi_scene), view(&gt.gi_sdf), view(&gt.cascade[(i + 1) % 2]), wgpu::BindingResource::TextureView(&gt.gi_absorb.whole)]))
            .collect();
        let gather_bg = gpu.bind(
            "gi gather",
            &layouts.gather,
            &[params_buf.as_entire_binding(), view(&gt.cascade[0]), view(&gt.gi_scene), view(&gt.gi_sdf), view(seeds_final), view(&t.normal), view(&t.material)],
        );

        GiPass {
            scene_bgs,
            absorb_from_mip,
            fluid_buf,
            init_bg,
            level_bgs,
            level_bufs,
            gather_bg,
            params_buf,
            cascade_size,
            internal,
            temporal: TemporalState::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_scene_bgs(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        params_buf: &wgpu::Buffer,
        fluid_buf: &wgpu::Buffer,
        t: &Targets,
        gt: &GiTargets,
        dye: [&wgpu::TextureView; 2],
        linear: &wgpu::Sampler,
    ) -> [wgpu::BindGroup; 2] {
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }
        let make = |d: &wgpu::TextureView| {
            gpu.bind(
                "gi scene",
                layout,
                &[
                    params_buf.as_entire_binding(),
                    view(&t.albedo),
                    view(&t.material),
                    view(&t.light),
                    view(&gt.gi),
                    fluid_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(d),
                    wgpu::BindingResource::Sampler(linear),
                ],
            )
        };
        [make(dye[0]), make(dye[1])]
    }

    /// Rebinds `gi_scene` against the active fluid dye ping-pong views (or the 1x1 stand-in when
    /// fluid is off). Called only when the fluid is created, resized, or toggled off.
    fn bind_fluid(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, gt: &GiTargets, dye: [&wgpu::TextureView; 2], linear: &wgpu::Sampler) {
        self.scene_bgs = Self::make_scene_bgs(gpu, layout, &self.params_buf, &self.fluid_buf, t, gt, dye, linear);
    }

    /// Whether global illumination ran on `frame_no`.
    fn ran_on(&self, frame_no: u64) -> bool {
        self.temporal.ran_on(frame_no)
    }

    /// Encodes global illumination when `gi` is `Gi::RadianceCascades`, adding bounced light into
    /// `t.light` and storing the bounce-only output in `gt.gi`.
    #[allow(clippy::too_many_arguments)]
    fn encode(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipes: &Pipelines,
        gi_pipes: &GiPipes,
        globals: &wgpu::BindGroup,
        terrain: &wgpu::BindGroup,
        liquid: bool,
        sdf_pass: &SdfPass,
        t: &Targets,
        gt: &GiTargets,
        gi: Gi,
        fluid_gi: Option<(usize, u32, super::fluid::FluidLook)>,
        origin: Vec2,
        frame_no: u64,
    ) {
        let Gi::RadianceCascades { cascades, interval, strength, bounce } = gi else { return };

        let levels = cascades.clamp(1, MAX_CASCADES) as usize;
        let size = [self.cascade_size.0 as f32, self.cascade_size.1 as f32];
        // Slides the probe grid so that the probes of the three lowest cascades sit on fixed world pixels.
        let anchor = [origin.x.rem_euclid(GI_ANCHOR), origin.y.rem_euclid(GI_ANCHOR)];
        let step = self.temporal.step(frame_no, origin, self.internal);
        let params = GiParams {
            shift: step.shift.into(),
            strength: strength.max(0.0),
            bounce: bounce.clamp(0.0, 1.0),
            history: if step.carried { 1.0 } else { 0.0 },
            pad: 0.0,
            size,
            anchor,
            pad1: [0.0; 2],
        };
        gpu.queue.write_buffer(&self.params_buf, 0, bytemuck::bytes_of(&params));
        let (scene_slot, fgi) = match fluid_gi {
            Some((slot, scale, look)) if look.gi_emit > 0.0 || look.smoke_occlude > 0.0 => (
                slot,
                FluidGiParams {
                    warm: [look.warm.r, look.warm.g, look.warm.b, 1.0],
                    hot: [look.hot.r, look.hot.g, look.hot.b, 1.0],
                    params: [1.0, scale as f32, look.gi_emit.max(0.0), look.smoke_occlude.max(0.0)],
                    params2: [look.opacity, look.glow, 0.0, 0.0],
                },
            ),
            _ => (0, FluidGiParams::zeroed()),
        };
        gpu.queue.write_buffer(&self.fluid_buf, 0, bytemuck::bytes_of(&fgi));
        let reach = |level: usize| interval.max(0.1) * ((1u32 << (2 * level)) - 1) as f32 / 3.0;
        for (i, buf) in self.level_bufs.iter().enumerate().take(levels) {
            let level = GiLevel {
                side: (2u32 << i) as f32,
                t0: reach(i),
                t1: reach(i + 1),
                has_upper: if i + 1 < levels { 1.0 } else { 0.0 },
                size,
                anchor,
            };
            gpu.queue.write_buffer(buf, 0, bytemuck::bytes_of(&level));
        }

        // What every pixel sends out, then the distance to the nearest pixel where a ray stops.
        // The jump-flood textures are free again: the light pass was their last reader.
        let black = Some(wgpu::Color::BLACK);
        let scene_and_absorb = [color_attachment(&gt.gi_scene.view, black), color_attachment(&gt.gi_absorb.each[0], black)];
        let (scene_pipe, scene_targets, cascade_pipe) = if liquid {
            (&gi_pipes.with_liquid.gi_scene, &scene_and_absorb[..], &gi_pipes.with_liquid.gi_cascade)
        } else {
            (&gi_pipes.gi_scene, &scene_and_absorb[..1], &gi_pipes.gi_cascade)
        };
        pass_over_terrain(enc, "gi scene", timer.pass(row), scene_targets, scene_pipe, [globals, &self.scene_bgs[scene_slot], terrain]);
        if liquid {
            for (finer, coarser) in self.absorb_from_mip.iter().zip(&gt.gi_absorb.each[1..]) {
                fullscreen_pass(enc, "gi absorb", timer.pass(row), coarser, &gi_pipes.with_liquid.gi_absorb, globals, finer);
            }
        }
        sdf_pass.encode_jfa(
            enc,
            timer,
            row,
            pipes,
            globals,
            &gi_pipes.gi_init,
            &self.init_bg,
            &gt.gi_sdf.view,
            t,
            ("gi sdf init", "gi sdf step", "gi sdf resolve"),
        );

        // Cascades from the top down; each one takes over where its rays end from the one above.
        for i in (0..levels).rev() {
            pass_over_terrain(enc, "gi cascade", timer.pass(row), &[color_attachment(&gt.cascade[i % 2].view, black)], cascade_pipe, [globals, &self.level_bgs[i], terrain]);
        }

        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("gi gather"),
            color_attachments: &[color_attachment(&gt.gi.view, Some(wgpu::Color::BLACK)), color_attachment(&t.light.view, None)],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(&gi_pipes.gi_gather);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.gather_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}
