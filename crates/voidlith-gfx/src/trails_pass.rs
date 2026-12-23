//! Motion trails pass (SPEC.md section 9.8).
//!
//! `TrailsAdapter` lazily allocates `pre_trails`, `history[2]`, `history_depth[2]`, bind groups,
//! parameter uniform, layout, and pipeline on the first frame with `Settings::trail_ticks > 0.0`,
//! costing zero VRAM and zero compiled pipelines while trails are unused.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-trails", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-trails", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-trails")]
use super::Targets;
#[cfg(feature = "gfx-trails")]
use super::engine_shaders::Build;
#[cfg(feature = "gfx-trails")]
use super::engine_shaders::EngineShaders;
#[cfg(feature = "gfx-inspect")]
use super::gpu::Standins;
#[cfg(feature = "gfx-trails")]
use super::gpu::{Gpu, Tex, bgl_tex, bgl_uniform, color_attachment, color_target, tex_vram_bytes};
#[cfg(feature = "gfx-trails")]
use super::temporal::TemporalState;
#[cfg(feature = "gfx-trails")]
use super::timing::GpuTimer;
#[cfg(feature = "gfx-trails")]
use glam::Vec2;
#[cfg(feature = "gfx-trails")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-trails")]
use wgpu::TextureFormat as Fmt;

#[cfg(not(feature = "gfx-trails"))]
pub(crate) struct TrailsAdapter;

#[cfg(not(feature = "gfx-trails"))]
const _: () = assert!(std::mem::size_of::<TrailsAdapter>() == 0);

#[cfg(not(feature = "gfx-trails"))]
impl TrailsAdapter {
    pub(crate) fn new(_internal: (u32, u32)) -> TrailsAdapter {
        TrailsAdapter
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn history_slot_on(&self, _frame_no: u64) -> u32 {
        0
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn history_views<'a>(&'a self, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        [&standins.rgba16f.view, &standins.rgba16f.view]
    }
}

#[cfg(not(feature = "gfx-trails"))]
impl OptionalPass for TrailsAdapter {}

#[cfg(feature = "gfx-trails")]
fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    let depth_tex = wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: Stage::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    };
    gpu.layout(
        "trails",
        &[
            bgl_uniform(0, Stage::FRAGMENT),
            bgl_tex(1, Stage::FRAGMENT, false),
            bgl_tex(2, Stage::FRAGMENT, false),
            bgl_tex(3, Stage::FRAGMENT, false),
            depth_tex,
            bgl_tex(5, Stage::FRAGMENT, false),
            bgl_tex(6, Stage::FRAGMENT, false),
        ],
    )
}

#[cfg(feature = "gfx-trails")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, trails_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    b.fullscreen_file(
        "trails",
        "trails.wgsl",
        "fs",
        &[globals, trails_layout],
        &[color_target(Fmt::Rgba16Float), color_target(Fmt::Rgba16Float), color_target(Fmt::R16Float)],
    )
}

#[cfg(feature = "gfx-trails")]
struct TrailsTargets {
    pre_trails: Tex,
    history: [Tex; 2],
    history_depth: [Tex; 2],
}

#[cfg(feature = "gfx-trails")]
impl TrailsTargets {
    fn new(gpu: &Gpu, internal: (u32, u32)) -> TrailsTargets {
        let (iw, ih) = internal;
        TrailsTargets {
            pre_trails: gpu.tex("pre trails", iw, ih, Fmt::Rgba16Float),
            history: [gpu.tex("history a", iw, ih, Fmt::Rgba16Float), gpu.tex("history b", iw, ih, Fmt::Rgba16Float)],
            history_depth: [gpu.tex("history depth a", iw, ih, Fmt::R16Float), gpu.tex("history depth b", iw, ih, Fmt::R16Float)],
        }
    }

    fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.pre_trails.tex)
            + tex_vram_bytes(&self.history[0].tex)
            + tex_vram_bytes(&self.history[1].tex)
            + tex_vram_bytes(&self.history_depth[0].tex)
            + tex_vram_bytes(&self.history_depth[1].tex)
    }
}

#[cfg(feature = "gfx-trails")]
struct TrailsState {
    targets: TrailsTargets,
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: TrailsPass,
}

/// Lazy adapter for camera-shifted motion trails (zero VRAM and zero pipelines until first use).
#[cfg(feature = "gfx-trails")]
pub(crate) struct TrailsAdapter {
    internal: (u32, u32),
    state: Option<TrailsState>,
}

#[cfg(feature = "gfx-trails")]
impl TrailsAdapter {
    pub(crate) fn new(internal: (u32, u32)) -> TrailsAdapter {
        TrailsAdapter { internal, state: None }
    }

    /// Lazily allocates trail targets, bind groups, and pipeline on first active frame, returning
    /// `(&pre_trails.view, freshly_created)` so Pass 7 `composite` draws into `pre_trails`.
    pub(crate) fn ensure_pre_trails<'a>(
        &'a mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        t: &Targets,
    ) -> (&'a wgpu::TextureView, bool) {
        let mut created = false;
        if self.state.is_none() {
            let targets = TrailsTargets::new(gpu, self.internal);
            let trails_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &trails_layout))
                .unwrap_or_else(|e| panic!("the trails shader does not compile: {e}"));
            let pass = TrailsPass::new(gpu, &trails_layout, t, &targets, self.internal);
            self.state = Some(TrailsState { targets, layout: trails_layout, pipe, pass });
            created = true;
        }
        (&self.state.as_ref().unwrap().targets.pre_trails.view, created)
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn history_slot_on(&self, frame_no: u64) -> u32 {
        self.state.as_ref().map_or(0, |s| s.pass.history_slot_on(frame_no))
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn history_views<'a>(&'a self, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        match &self.state {
            Some(s) => [&s.targets.history[0].view, &s.targets.history[1].view],
            None => [&standins.rgba16f.view, &standins.rgba16f.view],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        globals: &wgpu::BindGroup,
        t: &Targets,
        origin: Vec2,
        ticks: u32,
        trail_ticks: f32,
        frame_no: u64,
    ) {
        let Some(s) = &mut self.state else { return };
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, &s.targets, origin, ticks, trail_ticks, frame_no);
    }
}

#[cfg(feature = "gfx-trails")]
impl OptionalPass for TrailsAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.state.as_ref().map(|s| build_pipe(b, &layouts.globals, &s.layout)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipe: Option<wgpu::RenderPipeline> = unstage(staged);
        if let (Some(s), Some(p)) = (&mut self.state, pipe) {
            s.pipe = p;
        }
    }

    fn vram_bytes(&self) -> u64 {
        self.state.as_ref().map_or(0, |s| s.targets.vram_bytes())
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.state.is_some())
    }
}

/// Carries sprite trails across frames, shifted with the camera and faded by elapsed ticks.
#[cfg(feature = "gfx-trails")]
struct TrailsPass {
    /// `bgs[i]` reads history `i` and is used on frames that write the other slot.
    bgs: [wgpu::BindGroup; 2],
    params_buf: wgpu::Buffer,
    internal: (u32, u32),
    temporal: TemporalState,
}

#[cfg(feature = "gfx-trails")]
impl TrailsPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, tt: &TrailsTargets, internal: (u32, u32)) -> TrailsPass {
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }
        let params_buf = gpu.uniform_buffer("trails", 16);
        let bgs = [0, 1].map(|i| {
            gpu.bind(
                "trails",
                layout,
                &[
                    params_buf.as_entire_binding(),
                    view(&tt.pre_trails),
                    view(&t.albedo),
                    view(&t.material),
                    view(&t.depth),
                    view(&tt.history[i]),
                    view(&tt.history_depth[i]),
                ],
            )
        });
        TrailsPass { bgs, params_buf, internal, temporal: TemporalState::new() }
    }

    /// Which history texture the buffer inspector should show for `frame_no`: 1 or 2, or 0 if
    /// the trails pass did not run on that frame.
    #[cfg(feature = "gfx-inspect")]
    fn history_slot_on(&self, frame_no: u64) -> u32 {
        if self.temporal.ran_on(frame_no) { self.temporal.current_slot() as u32 + 1 } else { 0 }
    }

    /// Encodes the trails pass, writing the composited lit image into `t.lit[0]` and the new
    /// trail history into the ping-pong target slot.
    #[allow(clippy::too_many_arguments)]
    fn encode(
        &mut self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipe: &wgpu::RenderPipeline,
        globals: &wgpu::BindGroup,
        t: &Targets,
        tt: &TrailsTargets,
        origin: Vec2,
        ticks: u32,
        trail_ticks: f32,
        frame_no: u64,
    ) {
        let step = self.temporal.step(frame_no, origin, self.internal);
        let u = [step.shift.x, step.shift.y, ticks as f32 / trail_ticks, if step.carried { 1.0 } else { 0.0 }];
        gpu.queue.write_buffer(&self.params_buf, 0, bytemuck::cast_slice(&u));
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("trails"),
            color_attachments: &[
                color_attachment(&t.lit[0].view, Some(wgpu::Color::BLACK)),
                color_attachment(&tt.history[step.write].view, Some(wgpu::Color::TRANSPARENT)),
                color_attachment(&tt.history_depth[step.write].view, Some(wgpu::Color::WHITE)),
            ],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.bgs[step.read], &[]);
        pass.draw(0..3, 0..1);
    }
}
