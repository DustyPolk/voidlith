//! Built-in HDR Feedback pass and presets.
//!
//! Blends camera-aligned **Frame History** into the current low-resolution HDR `lit` image
//! after Pass 10b `raster` and before `Stage::BeforeQuantize` custom passes and Pass 12
//! `quantize`, using nearest whole-pixel sampling (`textureLoad`) so every output pixel snaps
//! cleanly to the active palette(s) (rules R2, R3). Preallocates its uniform buffer and both
//! ping-pong bind groups at startup (rule R6) and skips completely at `0.000 ms` GPU cost
//! whenever `decay <= 0.0` (rule R9).

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-feedback", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-feedback", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
use super::Targets;
#[cfg(feature = "gfx-feedback")]
use super::engine_shaders::Build;
use super::engine_shaders::EngineShaders;
use super::gpu::{Gpu, Standins, Tex};
#[cfg(feature = "gfx-feedback")]
use super::gpu::{bgl_tex, bgl_uniform, color_target, fullscreen_pass};
#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
use super::gpu::tex_vram_bytes;
#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
use super::temporal::TemporalState;
use super::temporal::TemporalStep;
use super::timing::GpuTimer;
use voidlith_sim::color::Color;
#[cfg(feature = "gfx-feedback")]
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "gfx-feedback")]
use wgpu::ShaderStages as Stage;
#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
use wgpu::TextureFormat as Fmt;

/// Blend mode used by the built-in HDR **Feedback** pass when combining **Frame History**
/// with the current `lit` image.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum FeedbackBlend {
    /// Channel-wise maximum of current colour and decayed history (`max(cur, history * tint * decay)`).
    /// Keeps static bright pixels stable without blowing out.
    Max,
    /// Linear blend between current colour and tinted history by `decay` (`mix(cur, history * tint, decay)`).
    #[default]
    Mix,
    /// Additive accumulation (`cur + history * tint * decay`).
    Add,
}

impl FeedbackBlend {
    /// Every blend mode in F3 tuning order.
    pub const ALL: [FeedbackBlend; 3] = [FeedbackBlend::Max, FeedbackBlend::Mix, FeedbackBlend::Add];

    /// Lower-case name used in the F3 tuning panel and JSON tuning files.
    pub const fn name(self) -> &'static str {
        match self {
            FeedbackBlend::Max => "max",
            FeedbackBlend::Mix => "mix",
            FeedbackBlend::Add => "add",
        }
    }

    #[cfg(feature = "gfx-feedback")]
    pub(crate) const fn shader_id(self) -> f32 {
        match self {
            FeedbackBlend::Max => 0.0,
            FeedbackBlend::Mix => 1.0,
            FeedbackBlend::Add => 2.0,
        }
    }
}

/// Configuration for the built-in HDR **Feedback** pass (`Settings::feedback`, `Frame::feedback`).
///
/// Defaults to `Feedback::off()` (`decay == 0.0`), which skips the pass and **Frame History**
/// capture at zero GPU cost (rule R9).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Feedback {
    /// Carry-over strength per frame (`0.0..=0.98`; `0.0` disables the pass completely).
    pub decay: f32,
    /// Radial scale applied to **Frame History** around `center` (`0.8..=1.2`, default `1.0`).
    /// Values above `1.0` zoom outward into a tunnel; values below `1.0` zoom inward.
    pub zoom: f32,
    /// Normalized zoom pivot within the visible viewport (`0.0..=1.0`, default `(0.5, 0.5)`).
    pub center: Vec2,
    /// Per-frame pixel drift applied to **Frame History** (clamped to `-64.0..=64.0`, default `Vec2::ZERO`).
    pub offset: Vec2,
    /// Rec. 709 linear luminance gate (`>= 0.0`; `0.0` feeds back the full frame).
    pub threshold: f32,
    /// Linear RGB tint multiplied onto **Frame History** each frame (default `Color::WHITE`).
    pub tint: Color,
    /// When `true` (default), **Frame History** compensates for whole-pixel camera scroll.
    /// When `false`, feedback stays anchored to screen pixels (ideal for radial zoom tunnels).
    pub world_locked: bool,
    /// How **Frame History** combines with the current frame's `lit` image.
    pub blend: FeedbackBlend,
}

impl Default for Feedback {
    fn default() -> Self {
        Feedback::off()
    }
}

impl Feedback {
    /// Disabled feedback (`decay: 0.0`), skipped at zero GPU cost.
    pub const fn off() -> Feedback {
        Feedback {
            decay: 0.0,
            zoom: 1.0,
            center: Vec2::splat(0.5),
            offset: Vec2::ZERO,
            threshold: 0.0,
            tint: Color::WHITE,
            world_locked: true,
            blend: FeedbackBlend::Mix,
        }
    }

    /// World-locked full-frame temporal echo (`FeedbackBlend::Mix`).
    pub const fn echo(decay: f32) -> Feedback {
        Feedback { decay, blend: FeedbackBlend::Mix, world_locked: true, ..Feedback::off() }
    }

    /// World-locked luminance-gated bright trails (`FeedbackBlend::Max`), trailing pixels
    /// whose linear luminance is at least `threshold` without blowing out static lights.
    pub const fn bright_trails(threshold: f32, decay: f32) -> Feedback {
        Feedback { decay, threshold, blend: FeedbackBlend::Max, world_locked: true, ..Feedback::off() }
    }

    /// Screen-locked radial feedback tunnel (`FeedbackBlend::Mix`, `world_locked: false`).
    pub const fn zoom(zoom: f32, decay: f32) -> Feedback {
        Feedback { decay, zoom, blend: FeedbackBlend::Mix, world_locked: false, ..Feedback::off() }
    }

    /// World-locked directional pixel smear (`FeedbackBlend::Max`), drifting history by `offset`
    /// pixels per frame.
    pub const fn smear(offset: Vec2, decay: f32) -> Feedback {
        Feedback { decay, offset, blend: FeedbackBlend::Max, world_locked: true, ..Feedback::off() }
    }

    /// Sets `decay` (`0.0..=0.98`).
    pub const fn with_decay(mut self, decay: f32) -> Feedback {
        self.decay = decay;
        self
    }

    /// Sets radial `zoom` (`0.8..=1.2`).
    pub const fn with_zoom(mut self, zoom: f32) -> Feedback {
        self.zoom = zoom;
        self
    }

    /// Sets normalized zoom `center` (`0.0..=1.0`).
    pub const fn with_center(mut self, center: Vec2) -> Feedback {
        self.center = center;
        self
    }

    /// Sets per-frame pixel drift `offset` (`-64.0..=64.0`).
    pub const fn with_offset(mut self, offset: Vec2) -> Feedback {
        self.offset = offset;
        self
    }

    /// Sets linear luminance gate `threshold` (`>= 0.0`).
    pub const fn with_threshold(mut self, threshold: f32) -> Feedback {
        self.threshold = threshold;
        self
    }

    /// Sets linear RGB `tint` multiplied onto carried **Frame History**.
    pub const fn with_tint(mut self, tint: Color) -> Feedback {
        self.tint = tint;
        self
    }

    /// Sets whether **Frame History** follows whole-pixel camera scroll (`true`) or stays
    /// screen-anchored (`false`).
    pub const fn with_world_locked(mut self, world_locked: bool) -> Feedback {
        self.world_locked = world_locked;
        self
    }

    /// Sets the `FeedbackBlend` mode.
    pub const fn with_blend(mut self, blend: FeedbackBlend) -> Feedback {
        self.blend = blend;
        self
    }

    /// Clamps every parameter to its safe finite range (`decay` to `0.0..=0.98`, `zoom` to
    /// `0.8..=1.2`, `center` to `0.0..=1.0`, `offset` to `-64.0..=64.0`, `threshold` to `>= 0.0`,
    /// non-finite tint channels to `1.0`).
    pub fn sanitized(self) -> Feedback {
        let clamp_finite = |v: f32, lo: f32, hi: f32, fallback: f32| if v.is_finite() { v.clamp(lo, hi) } else { fallback };
        let tint_ch = |v: f32| if v.is_finite() { v.max(0.0) } else { 1.0 };
        Feedback {
            decay: clamp_finite(self.decay, 0.0, 0.98, 0.0),
            zoom: clamp_finite(self.zoom, 0.8, 1.2, 1.0),
            center: Vec2::new(clamp_finite(self.center.x, 0.0, 1.0, 0.5), clamp_finite(self.center.y, 0.0, 1.0, 0.5)),
            offset: Vec2::new(clamp_finite(self.offset.x, -64.0, 64.0, 0.0), clamp_finite(self.offset.y, -64.0, 64.0, 0.0)),
            threshold: if self.threshold.is_finite() { self.threshold.max(0.0) } else { 0.0 },
            tint: Color::linear(tint_ch(self.tint.r), tint_ch(self.tint.g), tint_ch(self.tint.b)),
            world_locked: self.world_locked,
            blend: self.blend,
        }
    }
}

#[cfg(feature = "gfx-feedback")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FeedbackUniform {
    /// x: decay, y: zoom, z: threshold, w: blend (0 Max, 1 Mix, 2 Add).
    params0: [f32; 4],
    /// xy: normalized center, zw: per-frame pixel offset.
    params1: [f32; 4],
    /// xy: camera shift, z: world_locked (1 or 0), w: history valid (1 or 0).
    params2: [f32; 4],
    /// rgb: linear tint multiplier, w: unused.
    tint: [f32; 4],
}

#[cfg(feature = "gfx-feedback")]
const _: () = assert!(std::mem::size_of::<FeedbackUniform>() == 64);

#[cfg(feature = "gfx-feedback")]
pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    gpu.layout(
        "feedback",
        &[bgl_uniform(0, Stage::FRAGMENT), bgl_tex(1, Stage::FRAGMENT, false), bgl_tex(2, Stage::FRAGMENT, false)],
    )
}

#[cfg(feature = "gfx-feedback")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, fb_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    b.fullscreen_file("feedback", "feedback.wgsl", "fs", &[globals, fb_layout], &[color_target(Fmt::Rgba16Float)])
}

/// Demand-gated ping-pong **Frame History** targets (`Rgba16Float` pair), allocated lazily upon
/// first use by built-in Feedback, a `CustomPass` reading `Buf::History`, or `BufferView::FrameHistory`.
#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
pub(crate) struct FrameHistory {
    internal: (u32, u32),
    textures: Option<[Tex; 2]>,
    temporal: TemporalState,
}

#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
impl FrameHistory {
    pub(crate) fn new(internal: (u32, u32)) -> FrameHistory {
        FrameHistory { internal, textures: None, temporal: TemporalState::new() }
    }

    /// Allocates the ping-pong pair if not yet created. Returns `true` if freshly allocated.
    pub(crate) fn ensure(&mut self, gpu: &Gpu) -> bool {
        if self.textures.is_some() {
            return false;
        }
        let (iw, ih) = self.internal;
        self.textures = Some([gpu.tex("frame history a", iw, ih, Fmt::Rgba16Float), gpu.tex("frame history b", iw, ih, Fmt::Rgba16Float)]);
        true
    }

    pub(crate) fn step(&mut self, frame_no: u64, origin: Vec2) -> TemporalStep {
        self.temporal.step(frame_no, origin, self.internal)
    }

    pub(crate) fn capture(&self, enc: &mut wgpu::CommandEncoder, src: &Tex, write_slot: usize) {
        if let Some(texs) = &self.textures {
            enc.copy_texture_to_texture(src.tex.as_image_copy(), texs[write_slot].tex.as_image_copy(), src.tex.size());
        }
    }

    pub(crate) fn views<'a>(&'a self, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        match &self.textures {
            Some(texs) => [&texs[0].view, &texs[1].view],
            None => [&standins.rgba16f.view, &standins.rgba16f.view],
        }
    }

    pub(crate) fn slot_on(&self, frame_no: u64) -> u32 {
        if self.temporal.ran_on(frame_no) { self.temporal.current_slot() as u32 + 1 } else { 0 }
    }
}

#[cfg(any(feature = "gfx-feedback", feature = "gfx-custom-shaders"))]
impl OptionalPass for FrameHistory {
    fn vram_bytes(&self) -> u64 {
        self.textures.as_ref().map_or(0, |t| tex_vram_bytes(&t[0].tex) + tex_vram_bytes(&t[1].tex))
    }
}

#[cfg(not(any(feature = "gfx-feedback", feature = "gfx-custom-shaders")))]
pub(crate) struct FrameHistory;

#[cfg(not(any(feature = "gfx-feedback", feature = "gfx-custom-shaders")))]
const _: () = assert!(std::mem::size_of::<FrameHistory>() == 0);

#[cfg(not(any(feature = "gfx-feedback", feature = "gfx-custom-shaders")))]
impl FrameHistory {
    pub(crate) fn new(_internal: (u32, u32)) -> FrameHistory {
        FrameHistory
    }

    pub(crate) fn ensure(&mut self, _gpu: &Gpu) -> bool {
        false
    }

    pub(crate) fn step(&mut self, _frame_no: u64, _origin: Vec2) -> TemporalStep {
        TemporalStep { read: 0, write: 0, shift: Vec2::ZERO, carried: false }
    }

    pub(crate) fn capture(&self, _enc: &mut wgpu::CommandEncoder, _src: &Tex, _write_slot: usize) {}

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn views<'a>(&'a self, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        [&standins.rgba16f.view, &standins.rgba16f.view]
    }

    pub(crate) fn slot_on(&self, _frame_no: u64) -> u32 {
        0
    }
}

#[cfg(not(any(feature = "gfx-feedback", feature = "gfx-custom-shaders")))]
impl OptionalPass for FrameHistory {}

#[cfg(feature = "gfx-feedback")]
struct FeedbackState {
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: FeedbackPass,
}

/// Lazy adapter for Pass 10c built-in HDR **Feedback** (zero buffers and zero pipelines until first use).
#[cfg(feature = "gfx-feedback")]
pub(crate) struct FeedbackAdapter {
    state: Option<FeedbackState>,
}

#[cfg(feature = "gfx-feedback")]
impl FeedbackAdapter {
    pub(crate) fn new() -> FeedbackAdapter {
        FeedbackAdapter { state: None }
    }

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
        lit_idx: usize,
        history: &FrameHistory,
        standins: &Standins,
        fb: Feedback,
        step: TemporalStep,
    ) -> usize {
        if self.state.is_none() {
            let fb_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &fb_layout))
                .unwrap_or_else(|e| panic!("the feedback shader does not compile: {e}"));
            let pass = FeedbackPass::new(gpu, &fb_layout, t, history.views(standins));
            self.state = Some(FeedbackState { layout: fb_layout, pipe, pass });
        }
        let s = self.state.as_ref().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, lit_idx, fb, step)
    }
}

#[cfg(feature = "gfx-feedback")]
impl OptionalPass for FeedbackAdapter {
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

    fn pipeline_count(&self) -> usize {
        usize::from(self.state.is_some())
    }
}

#[cfg(not(feature = "gfx-feedback"))]
pub(crate) struct FeedbackAdapter;

#[cfg(not(feature = "gfx-feedback"))]
const _: () = assert!(std::mem::size_of::<FeedbackAdapter>() == 0);

#[cfg(not(feature = "gfx-feedback"))]
impl FeedbackAdapter {
    pub(crate) fn new() -> FeedbackAdapter {
        FeedbackAdapter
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
        lit_idx: usize,
        _history: &FrameHistory,
        _standins: &Standins,
        _fb: Feedback,
        _step: TemporalStep,
    ) -> usize {
        lit_idx
    }
}

#[cfg(not(feature = "gfx-feedback"))]
impl OptionalPass for FeedbackAdapter {}

/// Preallocated uniform buffer and ping-pong bind groups (`[lit_idx][history_slot]`) for the built-in HDR **Feedback** pass.
#[cfg(feature = "gfx-feedback")]
struct FeedbackPass {
    uniform_buf: wgpu::Buffer,
    bg: [[wgpu::BindGroup; 2]; 2],
}

#[cfg(feature = "gfx-feedback")]
impl FeedbackPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, history_views: [&wgpu::TextureView; 2]) -> FeedbackPass {
        let uniform_buf = gpu.uniform_buffer("feedback", std::mem::size_of::<FeedbackUniform>() as u64);
        let bg = [0, 1].map(|lit| {
            [0, 1].map(|i| {
                gpu.bind(
                    "feedback",
                    layout,
                    &[
                        uniform_buf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(&t.lit[lit].view),
                        wgpu::BindingResource::TextureView(history_views[i]),
                    ],
                )
            })
        });
        FeedbackPass { uniform_buf, bg }
    }

    /// Uploads the sanitized `Feedback` parameters, runs `shaders/feedback.wgsl` from `t.lit[lit_idx]`
    /// and `frame_history[step.read]` into `t.lit[1 - lit_idx]`, and returns `1 - lit_idx`.
    #[allow(clippy::too_many_arguments)]
    fn encode(
        &self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipe: &wgpu::RenderPipeline,
        globals: &wgpu::BindGroup,
        t: &Targets,
        lit_idx: usize,
        fb: Feedback,
        step: TemporalStep,
    ) -> usize {
        let dst = 1 - lit_idx;
        let uniform = FeedbackUniform {
            params0: [fb.decay, fb.zoom, fb.threshold, fb.blend.shader_id()],
            params1: [fb.center.x, fb.center.y, fb.offset.x, fb.offset.y],
            params2: [step.shift.x, step.shift.y, if fb.world_locked { 1.0 } else { 0.0 }, if step.carried { 1.0 } else { 0.0 }],
            tint: [fb.tint.r, fb.tint.g, fb.tint.b, 1.0],
        };
        gpu.queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniform));
        fullscreen_pass(enc, "feedback", timer.pass(row), &t.lit[dst].view, pipe, globals, &self.bg[lit_idx][step.read]);
        dst
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_sanitization_behave_as_specified() {
        assert_eq!(Feedback::default(), Feedback::off());
        assert_eq!(Feedback::off().decay, 0.0);
        assert_eq!(Feedback::off().zoom, 1.0);
        assert_eq!(Feedback::off().center, Vec2::splat(0.5));
        assert_eq!(Feedback::off().offset, Vec2::ZERO);
        assert_eq!(Feedback::off().threshold, 0.0);
        assert_eq!(Feedback::off().tint, Color::WHITE);
        assert!(Feedback::off().world_locked);
        assert_eq!(Feedback::off().blend, FeedbackBlend::Mix);

        let echo = Feedback::echo(0.5);
        assert_eq!((echo.decay, echo.blend, echo.world_locked), (0.5, FeedbackBlend::Mix, true));

        let trails = Feedback::bright_trails(0.9, 0.75);
        assert_eq!((trails.threshold, trails.decay, trails.blend, trails.world_locked), (0.9, 0.75, FeedbackBlend::Max, true));

        let zoom = Feedback::zoom(1.04, 0.85);
        assert_eq!((zoom.zoom, zoom.decay, zoom.blend, zoom.world_locked), (1.04, 0.85, FeedbackBlend::Mix, false));

        let smear = Feedback::smear(Vec2::new(2.0, -1.0), 0.7);
        assert_eq!((smear.offset, smear.decay, smear.blend, smear.world_locked), (Vec2::new(2.0, -1.0), 0.7, FeedbackBlend::Max, true));

        let dirty = Feedback {
            decay: f32::NAN,
            zoom: f32::INFINITY,
            center: Vec2::new(-2.0, f32::NAN),
            offset: Vec2::new(999.0, f32::NEG_INFINITY),
            threshold: -5.0,
            tint: Color::linear(f32::NAN, -1.0, f32::INFINITY),
            world_locked: false,
            blend: FeedbackBlend::Add,
        }
        .sanitized();
        assert_eq!(dirty.decay, 0.0);
        assert_eq!(dirty.zoom, 1.0);
        assert_eq!(dirty.center, Vec2::new(0.0, 0.5));
        assert_eq!(dirty.offset, Vec2::new(64.0, 0.0));
        assert_eq!(dirty.threshold, 0.0);
        assert_eq!(dirty.tint, Color::linear(1.0, 0.0, 1.0));
        assert!(!dirty.world_locked);
        assert_eq!(dirty.blend, FeedbackBlend::Add);

        let clamped = Feedback::echo(2.0).with_zoom(5.0).with_offset(Vec2::new(-100.0, 100.0)).with_center(Vec2::new(2.0, -1.0)).sanitized();
        assert_eq!(clamped.decay, 0.98);
        assert_eq!(clamped.zoom, 1.2);
        assert_eq!(clamped.offset, Vec2::new(-64.0, 64.0));
        assert_eq!(clamped.center, Vec2::new(1.0, 0.0));
    }
}
