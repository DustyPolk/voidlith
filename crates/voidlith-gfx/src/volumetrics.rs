//! Volumetric SDF god rays (SPEC.md section 9.4).
//!
//! Optional full-screen low-resolution pass marching opt-in lights (`Light::volumetric`)
//! through the Jump-Flood `sdf` texture with world-anchored Bayer jitter and wind-drifted
//! dust noise, writing isolated shafts to its lazy scatter texture and blending additively
//! onto `Targets::lit` in one MRT pass. Skipped completely when off or when zero lights
//! opt in (rule R9), with zero VRAM and zero compiled pipelines until first active use.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-volumetrics", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-volumetrics", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
use super::Targets;
use super::atlas::Atlas;
#[cfg(feature = "gfx-volumetrics")]
use super::engine_shaders::Build;
use super::engine_shaders::EngineShaders;
#[cfg(feature = "gfx-volumetrics")]
use super::frame::MAX_VOLUMETRIC_LIGHTS;
use super::frame::VolLightRaw;
use super::gpu::Gpu;
#[cfg(feature = "gfx-inspect")]
use super::gpu::Standins;
#[cfg(feature = "gfx-volumetrics")]
use super::gpu::{Tex, bgl_sampler, bgl_storage, bgl_tex, bgl_tex_dim, bgl_uniform, color_attachment, color_target, tex_vram_bytes};
use super::timing::GpuTimer;
#[cfg(feature = "gfx-volumetrics")]
use bytemuck::{Pod, Zeroable};
#[cfg(feature = "gfx-volumetrics")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-volumetrics")]
use wgpu::TextureFormat as Fmt;

/// Global settings for volumetric SDF god rays (`Settings::volumetrics`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VolumetricSettings {
    /// Master switch. Even while true, the pass skips with zero cost when zero lights have
    /// `.volumetric(strength)` above zero.
    pub enabled: bool,
    /// Raymarch steps per volumetric light (`8..=48`, default `24`).
    pub steps: u32,
    /// Global scatter multiplier (`0.0..=4.0`, default `1.0`).
    pub density: f32,
    /// Scrolling 2D dust/mist modulation strength (`0.0..=1.0`, default `0.35`).
    pub dust_strength: f32,
    /// Dust noise wavelength in world pixels (`4.0..=256.0`, default `32.0`).
    pub dust_scale: f32,
    /// Dust drift speed multiplier (`0.0..=8.0`, default `1.0`).
    pub dust_speed: f32,
    /// Optional brightness banding steps before the palette pass (`0` = smooth).
    pub bands: u32,
    /// Volumetric scatter strength applied to the day clock's sun directional light (`0` = off).
    pub sun_volumetric: f32,
    /// Volumetric scatter strength applied to the day clock's moon directional light (`0` = off).
    pub moon_volumetric: f32,
}

impl Default for VolumetricSettings {
    fn default() -> Self {
        VolumetricSettings {
            enabled: true,
            steps: 24,
            density: 1.0,
            dust_strength: 0.35,
            dust_scale: 32.0,
            dust_speed: 1.0,
            bands: 0,
            sun_volumetric: 0.0,
            moon_volumetric: 0.0,
        }
    }
}

#[cfg(not(feature = "gfx-volumetrics"))]
pub(crate) struct VolumetricsAdapter;

#[cfg(not(feature = "gfx-volumetrics"))]
const _: () = assert!(std::mem::size_of::<VolumetricsAdapter>() == 0);

#[cfg(not(feature = "gfx-volumetrics"))]
impl VolumetricsAdapter {
    pub(crate) fn new(_internal: (u32, u32)) -> VolumetricsAdapter {
        VolumetricsAdapter
    }

    pub(crate) fn rebind_atlas(&mut self, _gpu: &Gpu, _t: &Targets, _linear: &wgpu::Sampler, _atlas: &Atlas) {}

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn ran_on(&self, _frame_no: u64) -> bool {
        false
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.rgba16f.view
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        _gpu: &Gpu,
        _shaders: &EngineShaders,
        _globals_layout: &wgpu::BindGroupLayout,
        _enc: &mut wgpu::CommandEncoder,
        _timer: &mut GpuTimer,
        _row: usize,
        _globals: &wgpu::BindGroup,
        _t: &Targets,
        _linear: &wgpu::Sampler,
        _atlas: &Atlas,
        _settings: VolumetricSettings,
        _lights: &[VolLightRaw],
        _frame_no: u64,
    ) -> bool {
        false
    }
}

#[cfg(not(feature = "gfx-volumetrics"))]
impl OptionalPass for VolumetricsAdapter {}

#[cfg(feature = "gfx-volumetrics")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct VolParams {
    /// x light count, y steps, z bands, w pad.
    counts: [u32; 4],
    /// x density, y dust_strength, z dust_scale, w dust_speed.
    params: [f32; 4],
}

#[cfg(feature = "gfx-volumetrics")]
pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    gpu.layout(
        "volumetrics",
        &[
            bgl_uniform(0, Stage::FRAGMENT),
            bgl_tex(1, Stage::FRAGMENT, true),
            bgl_sampler(2, Stage::FRAGMENT),
            bgl_storage(3, Stage::FRAGMENT, true),
            bgl_storage(4, Stage::FRAGMENT, true),
            bgl_tex_dim(5, Stage::FRAGMENT, false, wgpu::TextureViewDimension::D2Array),
        ],
    )
}

#[cfg(feature = "gfx-volumetrics")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, vol_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let plus = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    b.fullscreen(
        "volumetrics",
        &b.module("volumetrics", &["light_cookie.wgsl", "volumetrics.wgsl"]),
        "fs",
        &[globals, vol_layout],
        &[
            color_target(Fmt::Rgba16Float),
            Some(wgpu::ColorTargetState { format: Fmt::Rgba16Float, blend: Some(wgpu::BlendState { color: plus, alpha: keep }), write_mask: wgpu::ColorWrites::ALL }),
        ],
    )
}

#[cfg(feature = "gfx-volumetrics")]
struct VolumetricsState {
    tex: Tex,
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: VolumetricsPass,
}

/// Lazy adapter for volumetric SDF god rays (zero VRAM and zero pipelines until first use).
#[cfg(feature = "gfx-volumetrics")]
pub(crate) struct VolumetricsAdapter {
    internal: (u32, u32),
    state: Option<VolumetricsState>,
}

#[cfg(feature = "gfx-volumetrics")]
impl VolumetricsAdapter {
    pub(crate) fn new(internal: (u32, u32)) -> VolumetricsAdapter {
        VolumetricsAdapter { internal, state: None }
    }

    pub(crate) fn rebind_atlas(&mut self, gpu: &Gpu, t: &Targets, linear: &wgpu::Sampler, atlas: &Atlas) {
        if let Some(s) = &mut self.state {
            s.pass.rebind_atlas(gpu, &s.layout, t, linear, atlas);
        }
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn ran_on(&self, frame_no: u64) -> bool {
        self.state.as_ref().is_some_and(|s| s.pass.ran_on(frame_no))
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        self.state.as_ref().map_or(&standins.rgba16f.view, |s| &s.tex.view)
    }

    /// Lazily allocates target, buffers, bind group, and pipeline on first active frame.
    /// Returns `true` if the target texture was freshly created.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        globals: &wgpu::BindGroup,
        t: &Targets,
        linear: &wgpu::Sampler,
        atlas: &Atlas,
        settings: VolumetricSettings,
        lights: &[VolLightRaw],
        frame_no: u64,
    ) -> bool {
        if !settings.enabled || lights.is_empty() || settings.density <= 0.0 {
            return false;
        }
        let mut created = false;
        if self.state.is_none() {
            let (iw, ih) = self.internal;
            let tex = gpu.tex("volumetrics", iw, ih, Fmt::Rgba16Float);
            let vol_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &vol_layout))
                .unwrap_or_else(|e| panic!("the volumetrics shader does not compile: {e}"));
            let pass = VolumetricsPass::new(gpu, &vol_layout, t, linear, atlas);
            self.state = Some(VolumetricsState { tex, layout: vol_layout, pipe, pass });
            created = true;
        }
        let s = self.state.as_mut().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, &s.tex.view, settings, lights, frame_no);
        created
    }
}

#[cfg(feature = "gfx-volumetrics")]
impl OptionalPass for VolumetricsAdapter {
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
        self.state.as_ref().map_or(0, |s| tex_vram_bytes(&s.tex.tex))
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.state.is_some())
    }
}

/// GPU buffers and bind group for the volumetric SDF god-ray pass.
#[cfg(feature = "gfx-volumetrics")]
struct VolumetricsPass {
    params_buf: wgpu::Buffer,
    lights_buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
    last_frame: u64,
}

#[cfg(feature = "gfx-volumetrics")]
impl VolumetricsPass {
    fn make_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        linear: &wgpu::Sampler,
        params_buf: &wgpu::Buffer,
        lights_buf: &wgpu::Buffer,
        atlas: &Atlas,
    ) -> wgpu::BindGroup {
        gpu.bind(
            "volumetrics",
            layout,
            &[
                params_buf.as_entire_binding(),
                wgpu::BindingResource::TextureView(&t.sdf.view),
                wgpu::BindingResource::Sampler(linear),
                lights_buf.as_entire_binding(),
                atlas.table.as_entire_binding(),
                wgpu::BindingResource::TextureView(&atlas.view),
            ],
        )
    }

    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, linear: &wgpu::Sampler, atlas: &Atlas) -> VolumetricsPass {
        let params_buf = gpu.uniform_buffer("volumetrics params", std::mem::size_of::<VolParams>() as u64);
        let lights_buf = gpu.buffer(
            "volumetric lights",
            (MAX_VOLUMETRIC_LIGHTS * std::mem::size_of::<VolLightRaw>()) as u64,
            wgpu::BufferUsages::STORAGE,
        );
        let bg = Self::make_bg(gpu, layout, t, linear, &params_buf, &lights_buf, atlas);
        VolumetricsPass { params_buf, lights_buf, bg, last_frame: 0 }
    }

    /// Rebuilds the volumetrics bind group after the sprite atlas grows a page (ADR-0001).
    fn rebind_atlas(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, linear: &wgpu::Sampler, atlas: &Atlas) {
        self.bg = Self::make_bg(gpu, layout, t, linear, &self.params_buf, &self.lights_buf, atlas);
    }

    /// Whether the volumetric pass ran on `frame_no`.
    #[cfg(feature = "gfx-inspect")]
    fn ran_on(&self, frame_no: u64) -> bool {
        frame_no != 0 && self.last_frame == frame_no
    }

    /// Uploads the frame's opt-in volumetric lights and settings, and encodes the single MRT pass
    /// writing isolated scatter to `vol_view` and blending additively into `t.lit[0]`.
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
        vol_view: &wgpu::TextureView,
        settings: VolumetricSettings,
        lights: &[VolLightRaw],
        frame_no: u64,
    ) {
        if !settings.enabled || lights.is_empty() || settings.density <= 0.0 {
            return;
        }
        let count = lights.len().min(MAX_VOLUMETRIC_LIGHTS);
        let params = VolParams {
            counts: [count as u32, settings.steps.clamp(8, 48), settings.bands, 0],
            params: [
                settings.density.max(0.0),
                settings.dust_strength.clamp(0.0, 1.0),
                settings.dust_scale.clamp(4.0, 256.0),
                settings.dust_speed.max(0.0),
            ],
        };
        gpu.queue.write_buffer(&self.params_buf, 0, bytemuck::bytes_of(&params));
        gpu.queue.write_buffer(&self.lights_buf, 0, bytemuck::cast_slice(&lights[..count]));

        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("volumetrics"),
            color_attachments: &[
                color_attachment(vol_view, Some(wgpu::Color::TRANSPARENT)),
                color_attachment(&t.lit[0].view, None),
            ],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.bg, &[]);
        pass.draw(0..3, 0..1);
        self.last_frame = frame_no;
    }
}
