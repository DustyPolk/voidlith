//! Buffer inspector pass (SPEC.md section 18.2).
//!
//! `InspectAdapter` lazily allocates the inspector uniform buffer, bind groups, layout, and
//! pipeline upon the first live `Settings::buffer_view != BufferView::Off` or `Renderer::read_buffer`
//! call, costing zero GPU buffers and zero compiled pipelines while inspection is unused.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-inspect", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-inspect", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-inspect")]
use super::Targets;
#[cfg(feature = "gfx-inspect")]
use super::engine_shaders::Build;
#[cfg(feature = "gfx-inspect")]
use super::engine_shaders::EngineShaders;
#[cfg(feature = "gfx-inspect")]
use super::gi_pass::GiAdapter;
#[cfg(feature = "gfx-inspect")]
use super::gpu::{Gpu, Tex, bgl_sampler, bgl_tex, bgl_uniform, color_target, fullscreen_pass};
#[cfg(feature = "gfx-inspect")]
use super::sdf::SdfPass;
#[cfg(feature = "gfx-inspect")]
use super::trails_pass::TrailsAdapter;
#[cfg(feature = "gfx-inspect")]
use std::sync::Mutex;
#[cfg(feature = "gfx-inspect")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-inspect")]
use wgpu::TextureFormat as Fmt;

/// What the buffer inspector shows (SPEC.md section 18.2). The numbers are the ones `inspect.wgsl` switches on.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum BufferView {
    /// The finished image.
    #[default]
    Off = 0,
    /// Base colour.
    Albedo = 1,
    /// Surface normal: x and y as stored, z rebuilt. A flat surface is (128, 128, 255).
    Normal = 2,
    /// Red = emissive strength, green = occluder, blue = lit amount.
    Material = 3,
    /// Brighter is nearer (a higher layer); black where nothing was drawn.
    Depth = 4,
    /// Distance to the nearest solid edge: orange inside solids, blue outside, a band every 8 pixels.
    Sdf = 5,
    /// Accumulated light. White while lighting is off, because the composite then uses 1.
    Light = 6,
    /// The lit image the quantizer receives, after bloom and distortion.
    Lit = 7,
    /// The light global illumination added, on its own. Black while it is off.
    Gi = 8,
    /// The trails left by sprites drawn with `.trail(..)`, dimmer as they fade. Black while trails are off.
    History = 9,
    /// How far each pixel is pushed: grey is not at all, redder is to the right, greener is down.
    Distortion = 10,
    /// The fluid dye field: cyan/white for smoke density, orange/yellow for heat. Black while off.
    Fluid = 11,
    /// Isolated volumetric SDF god-ray scatter. Black while off or with no volumetric lights.
    Volumetrics = 12,
    /// Per-pixel specular gloss (`normal.a`) as exact grayscale `0..255`.
    Gloss = 13,
    /// Captured full-frame HDR `lit` image stored for Frame History, soft-clipped. Black while unused.
    FrameHistory = 14,
    /// GPU SDF Fog of War visibility and explored mask (`0` unexplored, `0.5` explored, `1.0` visible). Black while off.
    Fog = 15,
}

impl BufferView {
    /// Every buffer that can be shown, in the order `next` steps through them.
    pub const ALL: [BufferView; 15] = [
        BufferView::Albedo,
        BufferView::Normal,
        BufferView::Material,
        BufferView::Depth,
        BufferView::Sdf,
        BufferView::Light,
        BufferView::Lit,
        BufferView::Gi,
        BufferView::History,
        BufferView::Distortion,
        BufferView::Fluid,
        BufferView::Volumetrics,
        BufferView::Gloss,
        BufferView::FrameHistory,
        BufferView::Fog,
    ];

    /// Lower-case name, used for file names and the on-screen label.
    pub fn name(self) -> &'static str {
        match self {
            BufferView::Off => "off",
            BufferView::Albedo => "albedo",
            BufferView::Normal => "normal",
            BufferView::Material => "material",
            BufferView::Depth => "depth",
            BufferView::Sdf => "sdf",
            BufferView::Light => "light",
            BufferView::Lit => "lit",
            BufferView::Gi => "gi",
            BufferView::History => "history",
            BufferView::Distortion => "distortion",
            BufferView::Fluid => "fluid",
            BufferView::Volumetrics => "volumetrics",
            BufferView::Gloss => "gloss",
            BufferView::FrameHistory => "frame_history",
            BufferView::Fog => "fog",
        }
    }

    /// The next view, for a hotkey: off, each buffer in turn, then off again.
    pub fn next(self) -> BufferView {
        match self {
            BufferView::Off => BufferView::ALL[0],
            v => BufferView::ALL.get(v as usize).copied().unwrap_or(BufferView::Off),
        }
    }
}

#[cfg(not(feature = "gfx-inspect"))]
pub(crate) struct InspectAdapter;

#[cfg(not(feature = "gfx-inspect"))]
const _: () = assert!(std::mem::size_of::<InspectAdapter>() == 0);

#[cfg(not(feature = "gfx-inspect"))]
impl InspectAdapter {
    pub(crate) fn new() -> InspectAdapter {
        InspectAdapter
    }

    pub(crate) fn mark_dirty(&self) {}
}

#[cfg(not(feature = "gfx-inspect"))]
impl OptionalPass for InspectAdapter {}

/// Which optional scene passes produced fresh output on a frame, shared between live
/// rendering (`Settings::buffer_view`) and offline readback (`Renderer::read_buffer`).
#[cfg(feature = "gfx-inspect")]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InspectFlags {
    pub sdf_ran: bool,
    pub gi_ran: bool,
    /// `1` or `2` for `t.history[0]` / `t.history[1]`, or `0` if trails did not run.
    pub history_slot: u32,
    pub distorted: bool,
    /// `1` or `2` for fluid dye slot 0 / 1, or `0` if fluid did not run on this frame.
    pub fluid_slot: u32,
    /// Internal pixels per fluid cell (`1` or `2`).
    pub fluid_scale: u32,
    /// Whether the volumetric SDF god-ray pass ran on this frame.
    pub volumetrics_ran: bool,
    /// `1` or `2` for `t.frame_history[0]` / `t.frame_history[1]`, or `0` if Frame History was not captured.
    pub frame_history_slot: u32,
    /// Whether Pass 9d (`fog`) ran on this frame.
    pub fog_ran: bool,
}

#[cfg(feature = "gfx-inspect")]
impl InspectFlags {
    /// Reads the active-pass inspect flags for `frame_no` from the renderer's passes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_passes(
        sdf: &SdfPass,
        gi: &GiAdapter,
        trails: &TrailsAdapter,
        volumetrics_ran: bool,
        distortion_frame: u64,
        fluid_frame: u64,
        fluid_slot: u32,
        fluid_scale: u32,
        frame_history_slot: u32,
        fog_ran: bool,
        frame_no: u64,
    ) -> InspectFlags {
        Self::compute(
            frame_no,
            sdf.ran_on(frame_no),
            gi.ran_on(frame_no),
            trails.history_slot_on(frame_no),
            distortion_frame,
            if fluid_frame == frame_no { fluid_slot } else { 0 },
            fluid_scale,
            volumetrics_ran,
            frame_history_slot,
            fog_ran,
        )
    }

    /// Pure-CPU computation of the active-pass inspect flags for `frame_no`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute(
        frame_no: u64,
        sdf_ran: bool,
        gi_ran: bool,
        history_slot: u32,
        distortion_frame: u64,
        fluid_slot: u32,
        fluid_scale: u32,
        volumetrics_ran: bool,
        frame_history_slot: u32,
        fog_ran: bool,
    ) -> InspectFlags {
        if frame_no == 0 {
            return InspectFlags::default();
        }
        InspectFlags {
            sdf_ran,
            gi_ran,
            history_slot: if history_slot <= 2 { history_slot } else { 0 },
            distorted: distortion_frame == frame_no,
            fluid_slot: if fluid_slot <= 2 { fluid_slot } else { 0 },
            fluid_scale: fluid_scale.max(1),
            volumetrics_ran,
            frame_history_slot: if frame_history_slot <= 2 { frame_history_slot } else { 0 },
            fog_ran,
        }
    }

    /// Packs the 48-byte uniform consumed by `shaders/inspect.wgsl`:
    /// `[view, gi_ran, history_slot, distorted, fluid_slot, fluid_scale, volumetrics_ran, frame_history_slot, fog_ran, 0, 0, 0]`.
    pub(crate) fn uniform(self, view: BufferView) -> [u32; 12] {
        [
            view as u32,
            self.gi_ran as u32,
            self.history_slot,
            self.distorted as u32,
            self.fluid_slot,
            self.fluid_scale,
            self.volumetrics_ran as u32,
            self.frame_history_slot,
            self.fog_ran as u32,
            0,
            0,
            0,
        ]
    }

    /// Whether `view` asks for the distance field on a frame where the SDF pass did not run.
    pub(crate) fn is_missing_sdf(self, view: BufferView) -> bool {
        view == BufferView::Sdf && !self.sdf_ran
    }
}

/// Scene buffer views bound by `InspectPass` (using shared 1×1 stand-ins for unallocated optional passes).
#[cfg(feature = "gfx-inspect")]
pub(crate) struct InspectViews<'a> {
    pub t: &'a Targets,
    pub gi: &'a wgpu::TextureView,
    pub history: [&'a wgpu::TextureView; 2],
    pub distortion: &'a wgpu::TextureView,
    pub fluid_dye: [&'a wgpu::TextureView; 2],
    pub volumetrics: &'a wgpu::TextureView,
    pub frame_history: [&'a wgpu::TextureView; 2],
    pub fog: &'a wgpu::TextureView,
    pub linear: &'a wgpu::Sampler,
}

#[cfg(feature = "gfx-inspect")]
fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    let depth_tex = wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: Stage::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    };
    gpu.layout(
        "inspect",
        &[
            bgl_uniform(0, Stage::FRAGMENT),
            bgl_tex(1, Stage::FRAGMENT, false),
            bgl_tex(2, Stage::FRAGMENT, false),
            bgl_tex(3, Stage::FRAGMENT, false),
            depth_tex,
            bgl_tex(5, Stage::FRAGMENT, false),
            bgl_tex(6, Stage::FRAGMENT, false),
            bgl_tex(7, Stage::FRAGMENT, false),
            bgl_tex(8, Stage::FRAGMENT, false),
            bgl_tex(9, Stage::FRAGMENT, false),
            bgl_tex(10, Stage::FRAGMENT, false),
            bgl_tex(11, Stage::FRAGMENT, true),
            bgl_sampler(12, Stage::FRAGMENT),
            bgl_tex(13, Stage::FRAGMENT, false),
            bgl_tex(14, Stage::FRAGMENT, false),
            bgl_tex(15, Stage::FRAGMENT, false),
        ],
    )
}

#[cfg(feature = "gfx-inspect")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, inspect_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    b.fullscreen_file("inspect", "inspect.wgsl", "fs", &[globals, inspect_layout], &[color_target(Fmt::Rgba8UnormSrgb)])
}

#[cfg(feature = "gfx-inspect")]
struct InspectState {
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: InspectPass,
}

#[cfg(feature = "gfx-inspect")]
struct InspectInner {
    state: Option<InspectState>,
    dirty: bool,
}

/// Lazy adapter for the buffer inspector pass. Uses internal locking so `Renderer::read_buffer(&self, ..)`
/// can materialize the inspector on demand without mutating `&mut self`.
#[cfg(feature = "gfx-inspect")]
pub(crate) struct InspectAdapter {
    inner: Mutex<InspectInner>,
}

#[cfg(feature = "gfx-inspect")]
impl InspectAdapter {
    pub(crate) fn new() -> InspectAdapter {
        InspectAdapter { inner: Mutex::new(InspectInner { state: None, dirty: false }) }
    }

    /// Marks the inspector bind groups for rebuild on next use (no-op while inspector is uninitialized).
    pub(crate) fn mark_dirty(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.state.is_some() {
            inner.dirty = true;
        }
    }

    fn ensure_ready<'a>(
        inner: &'a mut InspectInner,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        views: &InspectViews<'_>,
    ) -> &'a InspectState {
        if inner.state.is_none() {
            let inspect_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &inspect_layout))
                .unwrap_or_else(|e| panic!("the inspect shader does not compile: {e}"));
            let pass = InspectPass::new(gpu, &inspect_layout, views);
            inner.state = Some(InspectState { layout: inspect_layout, pipe, pass });
            inner.dirty = false;
        } else if inner.dirty {
            let s = inner.state.as_mut().unwrap();
            s.pass.rebind(gpu, &s.layout, views);
            inner.dirty = false;
        }
        inner.state.as_ref().unwrap()
    }

    /// Encodes the inspector pass into `views.t.final_` for live display (`Settings::buffer_view`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        enc: &mut wgpu::CommandEncoder,
        ts: Option<wgpu::RenderPassTimestampWrites<'_>>,
        globals: &wgpu::BindGroup,
        views: &InspectViews<'_>,
        lit_idx: usize,
        view: BufferView,
        flags: InspectFlags,
    ) {
        let mut inner = self.inner.lock().unwrap();
        let s = Self::ensure_ready(&mut inner, gpu, shaders, globals_layout, views);
        s.pass.encode_into(gpu, enc, ts, &s.pipe, globals, &views.t.final_.view, lit_idx, view, flags);
    }

    /// Renders `view` into an internal-size scratch texture for `Renderer::read_buffer`, or
    /// returns `None` when `view` asks for `BufferView::Sdf` on a frame where SDF did not run.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_scratch(
        &self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        globals: &wgpu::BindGroup,
        internal: (u32, u32),
        views: &InspectViews<'_>,
        lit_idx: usize,
        view: BufferView,
        flags: InspectFlags,
    ) -> Option<Tex> {
        if flags.is_missing_sdf(view) {
            return None;
        }
        let mut inner = self.inner.lock().unwrap();
        let s = Self::ensure_ready(&mut inner, gpu, shaders, globals_layout, views);
        let (iw, ih) = internal;
        let scratch = gpu.tex("inspect readback", iw, ih, Fmt::Rgba8UnormSrgb);
        let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("inspect readback") });
        s.pass.encode_into(gpu, &mut enc, None, &s.pipe, globals, &scratch.view, lit_idx, view, flags);
        gpu.queue.submit([enc.finish()]);
        Some(scratch)
    }
}

#[cfg(feature = "gfx-inspect")]
impl OptionalPass for InspectAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        let inner = self.inner.lock().unwrap();
        stage(inner.state.as_ref().map(|s| build_pipe(b, &layouts.globals, &s.layout)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipe: Option<wgpu::RenderPipeline> = unstage(staged);
        if let Some(p) = pipe {
            let mut inner = self.inner.lock().unwrap();
            if let Some(s) = &mut inner.state {
                s.pipe = p;
            }
        }
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.inner.lock().unwrap().state.is_some())
    }
}

/// Full-screen buffer inspector pass, showing one scene buffer in place of the quantized image.
/// `bg[lit_idx][slot_idx]` binds `t.lit[lit_idx]` and ping-pong slot `slot_idx`.
#[cfg(feature = "gfx-inspect")]
struct InspectPass {
    bg: [[wgpu::BindGroup; 2]; 2],
    params_buf: wgpu::Buffer,
}

#[cfg(feature = "gfx-inspect")]
impl InspectPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, views: &InspectViews<'_>) -> InspectPass {
        let params_buf = gpu.uniform_buffer("inspect", 48);
        let bg = [0, 1].map(|lit| [0, 1].map(|slot| Self::make_bg(gpu, layout, &params_buf, views, lit, slot)));
        InspectPass { bg, params_buf }
    }

    fn rebind(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, views: &InspectViews<'_>) {
        self.bg = [0, 1].map(|lit| [0, 1].map(|slot| Self::make_bg(gpu, layout, &self.params_buf, views, lit, slot)));
    }

    fn make_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        params_buf: &wgpu::Buffer,
        v: &InspectViews<'_>,
        lit_idx: usize,
        slot: usize,
    ) -> wgpu::BindGroup {
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }
        let tv = wgpu::BindingResource::TextureView;
        gpu.bind(
            "inspect",
            layout,
            &[
                params_buf.as_entire_binding(),
                view(&v.t.albedo),
                view(&v.t.normal),
                view(&v.t.material),
                view(&v.t.depth),
                view(&v.t.sdf),
                view(&v.t.light),
                view(&v.t.lit[lit_idx]),
                tv(v.gi),
                tv(v.history[slot]),
                tv(v.distortion),
                tv(v.fluid_dye[slot]),
                wgpu::BindingResource::Sampler(v.linear),
                tv(v.volumetrics),
                tv(v.frame_history[slot]),
                tv(v.fog),
            ],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_into(
        &self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
        pipe: &wgpu::RenderPipeline,
        globals: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        lit_idx: usize,
        view: BufferView,
        flags: InspectFlags,
    ) {
        let slot = match view {
            BufferView::History => flags.history_slot,
            BufferView::Fluid => flags.fluid_slot,
            BufferView::FrameHistory => flags.frame_history_slot,
            _ => 1,
        };
        gpu.queue.write_buffer(&self.params_buf, 0, bytemuck::cast_slice(&flags.uniform(view)));
        fullscreen_pass(enc, "inspect", timestamp_writes, target, pipe, globals, &self.bg[lit_idx][usize::from(slot == 2)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn frame_zero_reports_no_active_passes_even_when_distortion_frame_is_zero() {
        let flags = InspectFlags::compute(0, true, true, 1, 0, 1, 1, true, 1, true);
        assert_eq!(flags, InspectFlags { sdf_ran: false, gi_ran: false, history_slot: 0, distorted: false, fluid_slot: 0, fluid_scale: 0, volumetrics_ran: false, frame_history_slot: 0, fog_ran: false });
        assert_eq!(flags.uniform(BufferView::Distortion), [10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(flags.is_missing_sdf(BufferView::Sdf));
    }

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn flags_pack_uniform_words_matching_inspect_shader_layout() {
        let f1 = InspectFlags::compute(3, true, true, 1, 3, 2, 2, true, 2, true);
        assert_eq!(f1, InspectFlags { sdf_ran: true, gi_ran: true, history_slot: 1, distorted: true, fluid_slot: 2, fluid_scale: 2, volumetrics_ran: true, frame_history_slot: 2, fog_ran: true });
        assert_eq!(f1.uniform(BufferView::Gi), [8, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::History), [9, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::Distortion), [10, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::Fluid), [11, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::Volumetrics), [12, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::FrameHistory), [14, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);
        assert_eq!(f1.uniform(BufferView::Fog), [15, 1, 1, 1, 2, 2, 1, 2, 1, 0, 0, 0]);

        let f2 = InspectFlags::compute(4, false, false, 2, 3, 0, 1, false, 0, false);
        assert_eq!(f2, InspectFlags { sdf_ran: false, gi_ran: false, history_slot: 2, distorted: false, fluid_slot: 0, fluid_scale: 1, volumetrics_ran: false, frame_history_slot: 0, fog_ran: false });
        assert_eq!(f2.uniform(BufferView::History), [9, 0, 2, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(f2.uniform(BufferView::Albedo), [1, 0, 2, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(f2.uniform(BufferView::Fog), [15, 0, 2, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn stale_distortion_frame_does_not_mark_current_frame_distorted() {
        let flags = InspectFlags::compute(5, true, false, 0, 4, 0, 1, false, 0, false);
        assert!(!flags.distorted);
        assert_eq!(flags.uniform(BufferView::Distortion), [10, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);

        let fresh = InspectFlags::compute(5, true, false, 0, 5, 0, 1, false, 0, false);
        assert!(fresh.distorted);
        assert_eq!(fresh.uniform(BufferView::Distortion), [10, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn missing_sdf_only_triggers_for_sdf_view_when_sdf_did_not_run() {
        let without_sdf = InspectFlags::compute(2, false, false, 0, 0, 0, 1, false, 0, false);
        assert!(without_sdf.is_missing_sdf(BufferView::Sdf));
        for view in BufferView::ALL {
            if view != BufferView::Sdf {
                assert!(!without_sdf.is_missing_sdf(view), "{view:?} should not be flagged as missing SDF");
            }
        }
        assert!(!without_sdf.is_missing_sdf(BufferView::Off));

        let with_sdf = InspectFlags::compute(2, true, false, 0, 0, 0, 1, false, 0, false);
        assert!(!with_sdf.is_missing_sdf(BufferView::Sdf));
    }

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn invalid_history_slot_normalizes_to_zero() {
        let flags = InspectFlags::compute(7, true, false, 3, 0, 3, 1, false, 3, false);
        assert_eq!(flags.history_slot, 0);
        assert_eq!(flags.fluid_slot, 0);
        assert_eq!(flags.frame_history_slot, 0);
        assert_eq!(flags.uniform(BufferView::History), [9, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(flags.uniform(BufferView::FrameHistory), [14, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[cfg(feature = "gfx-inspect")]
    #[test]
    fn inspect_flags_computation_allocates_nothing() {
        let before = super::super::translucent::tests::alloc_count();
        for frame in 0..=32u64 {
            let slot = (frame % 3) as u32;
            let flags = InspectFlags::compute(frame, frame % 2 == 0, frame % 3 == 0, slot, frame.saturating_sub(1), slot, 1, frame % 2 == 1, slot, frame % 2 == 1);
            for view in BufferView::ALL {
                let u = flags.uniform(view);
                assert_eq!(u[0], view as u32);
                let _ = flags.is_missing_sdf(view);
            }
        }
        let after = super::super::translucent::tests::alloc_count();
        assert_eq!(after - before, 0, "InspectFlags allocated {} times", after - before);
    }

    #[test]
    fn buffer_view_next_cycles_through_fog_and_back_to_off() {
        assert_eq!(BufferView::FrameHistory.name(), "frame_history");
        assert_eq!(BufferView::Fog.name(), "fog");
        assert_eq!(BufferView::Gloss.next(), BufferView::FrameHistory);
        assert_eq!(BufferView::FrameHistory.next(), BufferView::Fog);
        assert_eq!(BufferView::Fog.next(), BufferView::Off);
    }
}
