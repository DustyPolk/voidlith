//! Low-resolution HDR 2D water volume rendering pass.
//!
//! Preallocates fixed-capacity CPU staging and GPU storage buffers for up to
//! `MAX_WATER_VOLUMES` (`16`) water volumes per frame and their interpolated
//! `sim::WaterSurface` wave-height slices (`MAX_WATER_VOLUMES * MAX_WATER_COLS`),
//! ensuring zero per-frame heap allocations (R4) and zero GPU object churn (R6).
//! Runs in low-res HDR (`lit`) after translucent/volumetrics and before bloom &
//! distortion, and skips completely at zero GPU cost when no volumes are recorded (R9).

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-water", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-water", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
use super::Targets;
#[cfg(feature = "gfx-water")]
use super::engine_shaders::Build;
use super::engine_shaders::EngineShaders;
use super::gpu::Gpu;
#[cfg(feature = "gfx-water")]
use super::gpu::{bgl_storage, bgl_tex, color_attachment, color_target, layer_depth};
use super::timing::GpuTimer;
use voidlith_sim::color::Color;
#[cfg(feature = "gfx-water")]
use voidlith_sim::sim::MAX_WATER_COLS;
use voidlith_sim::sim::WaterSurface;
#[cfg(feature = "gfx-water")]
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "gfx-water")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-water")]
use wgpu::TextureFormat as Fmt;

/// Maximum number of 2D water volumes rendered in a single frame.
/// Excess volumes beyond this capacity are dropped cleanly and counted in `Renderer::dropped()`.
pub const MAX_WATER_VOLUMES: usize = 16;

#[cfg(not(feature = "gfx-water"))]
pub(crate) struct WaterBatch;

#[cfg(not(feature = "gfx-water"))]
const _: () = assert!(std::mem::size_of::<WaterBatch>() == 0);

#[cfg(not(feature = "gfx-water"))]
impl WaterBatch {
    pub(crate) fn new() -> Self {
        WaterBatch
    }

    pub(crate) fn clear(&mut self) {}

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        true
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        0
    }

    pub(crate) fn push(&mut self, _min: Vec2, _size: Vec2, _alpha: f32, _dropped: &mut u32) -> WaterBuilder<'_> {
        WaterBuilder { _marker: std::marker::PhantomData }
    }
}

/// Fluent builder returned by `Frame::water` (no-op when the `gfx-water` feature is disabled).
#[cfg(not(feature = "gfx-water"))]
pub struct WaterBuilder<'a> {
    _marker: std::marker::PhantomData<&'a mut ()>,
}

#[cfg(not(feature = "gfx-water"))]
impl<'a> WaterBuilder<'a> {
    pub fn surface(self, _surface: &WaterSurface) -> Self { self }
    pub fn shallow(self, _color: Color) -> Self { self }
    pub fn deep(self, _color: Color) -> Self { self }
    pub fn opacity(self, _opacity: f32) -> Self { self }
    pub fn reflection(self, _strength: f32) -> Self { self }
    pub fn refraction(self, _px: f32) -> Self { self }
    pub fn caustics(self, _strength: f32) -> Self { self }
    pub fn caustics_scale(self, _scale: f32) -> Self { self }
    pub fn foam(self, _width: f32, _color: Color) -> Self { self }
    pub fn surface_highlight(self, _color: Color) -> Self { self }
    pub fn layer(self, _layer: u8) -> Self { self }
}

#[cfg(not(feature = "gfx-water"))]
pub(crate) struct WaterAdapter;

#[cfg(not(feature = "gfx-water"))]
const _: () = assert!(std::mem::size_of::<WaterAdapter>() == 0);

#[cfg(not(feature = "gfx-water"))]
impl WaterAdapter {
    pub(crate) fn new() -> WaterAdapter {
        WaterAdapter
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
        _batch: &WaterBatch,
    ) {
    }
}

#[cfg(not(feature = "gfx-water"))]
impl OptionalPass for WaterAdapter {}

/// Default shallow water tint (linear RGB).
#[cfg(feature = "gfx-water")]
const DEFAULT_SHALLOW: Color = Color::linear(0.06, 0.34, 0.48);
/// Default deep water tint (linear RGB).
#[cfg(feature = "gfx-water")]
const DEFAULT_DEEP: Color = Color::linear(0.015, 0.07, 0.18);
/// Default shoreline foam colour (linear RGB).
#[cfg(feature = "gfx-water")]
const DEFAULT_FOAM_COLOR: Color = Color::linear(0.85, 0.95, 1.0);
/// Default 1 px surface meniscus highlight colour (linear RGB).
#[cfg(feature = "gfx-water")]
const DEFAULT_HIGHLIGHT: Color = Color::linear(0.75, 0.95, 1.0);

#[cfg(feature = "gfx-water")]
#[inline]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[cfg(feature = "gfx-water")]
#[inline]
fn sanitize_rgb(c: Color) -> [f32; 3] {
    [
        if c.r.is_finite() { c.r.max(0.0) } else { 0.0 },
        if c.g.is_finite() { c.g.max(0.0) } else { 0.0 },
        if c.b.is_finite() { c.b.max(0.0) } else { 0.0 },
    ]
}

/// GPU record for one 2D water volume (128 bytes, matches `WaterVolume` in `shaders/water.wgsl`).
#[cfg(feature = "gfx-water")]
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct WaterVolumeRaw {
    /// `[min.x, min.y, size.x, size.y]` in world pixels.
    pub rect: [f32; 4],
    /// Linear RGB shallow water tint (`rgb`) + `opacity` (`a`, `0..=1`).
    pub shallow_opacity: [f32; 4],
    /// Linear RGB deep water tint (`rgb`) + `reflection` (`a`, `0..=1`).
    pub deep_reflection: [f32; 4],
    /// Linear RGB shoreline foam colour (`rgb`) + `foam_width` (`a`, pixels `>= 0`).
    pub foam: [f32; 4],
    /// Linear RGB surface meniscus highlight (`rgb`) + `active` (`a`: `1.0` when non-black).
    pub highlight: [f32; 4],
    /// `[refraction_px, caustics_strength, caustics_scale, layer_depth]`.
    pub fx: [f32; 4],
    /// `[wave_min_x, wave_max_x, wave_min_h, 0.0]`.
    pub wave_bounds: [f32; 4],
    /// `[wave_offset, wave_cols, layer_u32, flags]`.
    pub wave_meta: [u32; 4],
}

#[cfg(feature = "gfx-water")]
const _: () = assert!(std::mem::size_of::<WaterVolumeRaw>() == 128);

#[cfg(feature = "gfx-water")]
impl WaterVolumeRaw {
    pub(crate) fn new(min: Vec2, size: Vec2, slot: usize) -> Self {
        let s = sanitize_rgb(DEFAULT_SHALLOW);
        let d = sanitize_rgb(DEFAULT_DEEP);
        let f = sanitize_rgb(DEFAULT_FOAM_COLOR);
        let h = sanitize_rgb(DEFAULT_HIGHLIGHT);
        WaterVolumeRaw {
            rect: [min.x, min.y, size.x, size.y],
            shallow_opacity: [s[0], s[1], s[2], 0.55],
            deep_reflection: [d[0], d[1], d[2], 0.45],
            foam: [f[0], f[1], f[2], 3.0],
            highlight: [h[0], h[1], h[2], 1.0],
            fx: [2.0, 0.35, 16.0, layer_depth(0)],
            wave_bounds: [min.x, min.x + size.x, 0.0, 0.0],
            wave_meta: [(slot * MAX_WATER_COLS) as u32, 0, 0, 0],
        }
    }
}

/// Preallocated per-frame CPU staging buffers for 2D water volumes inside `FrameData`.
#[cfg(feature = "gfx-water")]
pub(crate) struct WaterBatch {
    pub volumes: Vec<WaterVolumeRaw>,
    pub wave_heights: Vec<f32>,
}

#[cfg(feature = "gfx-water")]
impl WaterBatch {
    pub(crate) fn new() -> Self {
        WaterBatch {
            volumes: Vec::with_capacity(MAX_WATER_VOLUMES),
            wave_heights: vec![0.0; MAX_WATER_VOLUMES * MAX_WATER_COLS],
        }
    }

    pub(crate) fn clear(&mut self) {
        self.volumes.clear();
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.volumes.is_empty()
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.volumes.len()
    }

    /// Records a water volume in place and returns a fluent `WaterBuilder` mutating it with zero
    /// allocation. Invalid (non-finite or non-positive) sizes return a no-op builder; capacity
    /// overflow beyond `MAX_WATER_VOLUMES` increments `dropped` and returns a no-op builder.
    pub(crate) fn push(&mut self, min: Vec2, size: Vec2, alpha: f32, dropped: &mut u32) -> WaterBuilder<'_> {
        if !min.is_finite() || !size.is_finite() || size.x <= 0.0 || size.y <= 0.0 {
            return WaterBuilder {
                vol: None,
                wave_slice: &mut [],
                alpha,
            };
        }
        if self.volumes.len() >= MAX_WATER_VOLUMES {
            *dropped += 1;
            return WaterBuilder {
                vol: None,
                wave_slice: &mut [],
                alpha,
            };
        }
        let slot = self.volumes.len();
        self.volumes.push(WaterVolumeRaw::new(min, size, slot));
        let start = slot * MAX_WATER_COLS;
        WaterBuilder {
            vol: self.volumes.last_mut(),
            wave_slice: &mut self.wave_heights[start..start + MAX_WATER_COLS],
            alpha,
        }
    }
}

/// Fluent builder returned by `Frame::water`, mutating the recorded water volume in place with
/// zero heap allocation.
#[cfg(feature = "gfx-water")]
pub struct WaterBuilder<'a> {
    vol: Option<&'a mut WaterVolumeRaw>,
    wave_slice: &'a mut [f32],
    alpha: f32,
}

#[cfg(feature = "gfx-water")]
impl<'a> WaterBuilder<'a> {
    /// Attaches a deterministic CPU `WaterSurface`, interpolating its column heights at the
    /// current frame's `alpha` into the preallocated wave-height staging buffer.
    pub fn surface(mut self, surface: &WaterSurface) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            let cols = surface.cols().min(self.wave_slice.len());
            let a = if self.alpha.is_finite() { self.alpha.clamp(0.0, 1.0) } else { 1.0 };
            let offset_y = surface.surface_y() - vol.rect[1];
            let cur = surface.heights();
            let prev = surface.prev_heights();
            let mut min_h = 0.0f32;
            for i in 0..cols {
                let h = offset_y + prev[i] + (cur[i] - prev[i]) * a;
                let h = finite_or(h, 0.0);
                self.wave_slice[i] = h;
                if h < min_h {
                    min_h = h;
                }
            }
            vol.wave_bounds = [surface.min_x(), surface.max_x(), min_h, 0.0];
            vol.wave_meta[1] = cols as u32;
        }
        self
    }

    /// Sets the linear RGB water tint near the surface.
    pub fn shallow(mut self, color: Color) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            let rgb = sanitize_rgb(color);
            vol.shallow_opacity[0] = rgb[0];
            vol.shallow_opacity[1] = rgb[1];
            vol.shallow_opacity[2] = rgb[2];
        }
        self
    }

    /// Sets the linear RGB water tint at the bottom of the volume.
    pub fn deep(mut self, color: Color) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            let rgb = sanitize_rgb(color);
            vol.deep_reflection[0] = rgb[0];
            vol.deep_reflection[1] = rgb[1];
            vol.deep_reflection[2] = rgb[2];
        }
        self
    }

    /// Sets water body absorption/opacity (`0.0..=1.0`).
    pub fn opacity(mut self, opacity: f32) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.shallow_opacity[3] = finite_or(opacity, 0.0).clamp(0.0, 1.0);
        }
        self
    }

    /// Sets mirrored overhead reflection strength (`0.0..=1.0`).
    pub fn reflection(mut self, strength: f32) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.deep_reflection[3] = finite_or(strength, 0.0).clamp(0.0, 1.0);
        }
        self
    }

    /// Sets peak horizontal whole-pixel underwater refraction displacement in pixels (`>= 0.0`).
    pub fn refraction(mut self, px: f32) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.fx[0] = finite_or(px, 0.0).max(0.0);
        }
        self
    }

    /// Sets animated underwater caustics strength (`>= 0.0`).
    pub fn caustics(mut self, strength: f32) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.fx[1] = finite_or(strength, 0.0).max(0.0);
        }
        self
    }

    /// Sets world-space caustics pattern scale in pixels (`>= 2.0`).
    pub fn caustics_scale(mut self, scale: f32) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.fx[2] = finite_or(scale, 16.0).max(2.0);
        }
        self
    }

    /// Sets SDF shoreline foam width in pixels (`>= 0.0`, `0.0` disables foam) and linear colour.
    pub fn foam(mut self, width: f32, color: Color) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            let rgb = sanitize_rgb(color);
            vol.foam = [rgb[0], rgb[1], rgb[2], finite_or(width, 0.0).max(0.0)];
        }
        self
    }

    /// Sets the crisp 1 px surface meniscus highlight colour (`Color::BLACK` disables it).
    pub fn surface_highlight(mut self, color: Color) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            let rgb = sanitize_rgb(color);
            let active = if rgb[0] > 0.0 || rgb[1] > 0.0 || rgb[2] > 0.0 { 1.0 } else { 0.0 };
            vol.highlight = [rgb[0], rgb[1], rgb[2], active];
        }
        self
    }

    /// Sets the depth layer for foreground occlusion vs submerged refraction (`0..=255`).
    pub fn layer(mut self, layer: u8) -> Self {
        if let Some(vol) = self.vol.as_deref_mut() {
            vol.fx[3] = layer_depth(layer);
            vol.wave_meta[2] = layer as u32;
        }
        self
    }
}

#[cfg(feature = "gfx-water")]
pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    let depth_tex = wgpu::BindGroupLayoutEntry {
        binding: 1,
        visibility: Stage::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    gpu.layout(
        "water",
        &[
            bgl_tex(0, Stage::FRAGMENT, false),
            depth_tex,
            bgl_tex(2, Stage::FRAGMENT, false),
            bgl_tex(3, Stage::FRAGMENT, false),
            bgl_storage(4, Stage::VERTEX_FRAGMENT, true),
            bgl_storage(5, Stage::FRAGMENT, true),
        ],
    )
}

#[cfg(feature = "gfx-water")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, water_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let pl = b.gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("water"),
        bind_group_layouts: &[Some(globals), Some(water_layout)],
        immediate_size: 0,
    });
    let module = b.module("water", &["water.wgsl"]);
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("water"),
        layout: Some(&pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[color_target(Fmt::Rgba16Float)] }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(feature = "gfx-water")]
struct WaterState {
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: WaterPass,
}

/// Lazy adapter for low-res HDR 2D water volumes (zero buffers and zero pipelines until first use).
#[cfg(feature = "gfx-water")]
pub(crate) struct WaterAdapter {
    state: Option<WaterState>,
}

#[cfg(feature = "gfx-water")]
impl WaterAdapter {
    pub(crate) fn new() -> WaterAdapter {
        WaterAdapter { state: None }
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
        batch: &WaterBatch,
    ) {
        if batch.volumes.is_empty() {
            return;
        }
        if self.state.is_none() {
            let water_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &water_layout))
                .unwrap_or_else(|e| panic!("the water shader does not compile: {e}"));
            let pass = WaterPass::new(gpu, &water_layout, t);
            self.state = Some(WaterState { layout: water_layout, pipe, pass });
        }
        let s = self.state.as_ref().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, batch);
    }
}

#[cfg(feature = "gfx-water")]
impl OptionalPass for WaterAdapter {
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

/// GPU storage buffers and bind group for the 2D water volume rendering pass.
#[cfg(feature = "gfx-water")]
struct WaterPass {
    volumes_buf: wgpu::Buffer,
    waves_buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

#[cfg(feature = "gfx-water")]
impl WaterPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets) -> WaterPass {
        let volumes_buf = gpu.buffer("water volumes", (MAX_WATER_VOLUMES * std::mem::size_of::<WaterVolumeRaw>()) as u64, wgpu::BufferUsages::STORAGE);
        let waves_buf = gpu.buffer(
            "water wave heights",
            (MAX_WATER_VOLUMES * MAX_WATER_COLS * std::mem::size_of::<f32>()) as u64,
            wgpu::BufferUsages::STORAGE,
        );
        let bg = gpu.bind(
            "water",
            layout,
            &[
                wgpu::BindingResource::TextureView(&t.lit[1].view),
                wgpu::BindingResource::TextureView(&t.depth.view),
                wgpu::BindingResource::TextureView(&t.sdf.view),
                wgpu::BindingResource::TextureView(&t.light.view),
                volumes_buf.as_entire_binding(),
                waves_buf.as_entire_binding(),
            ],
        );
        WaterPass { volumes_buf, waves_buf, bg }
    }

    /// Copies `t.lit[0]` -> `t.lit[1]`, uploads active volumes and their wave-height slices, and
    /// draws instanced water volume quads onto `t.lit[0]` (`LoadOp::Load`). Skips completely when
    /// `batch` is empty.
    #[allow(clippy::too_many_arguments)]
    fn encode(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, row: usize, pipe: &wgpu::RenderPipeline, globals: &wgpu::BindGroup, t: &Targets, batch: &WaterBatch) {
        let count = batch.volumes.len().min(MAX_WATER_VOLUMES);
        if count == 0 {
            return;
        }
        gpu.queue.write_buffer(&self.volumes_buf, 0, bytemuck::cast_slice(&batch.volumes[..count]));
        gpu.queue.write_buffer(&self.waves_buf, 0, bytemuck::cast_slice(&batch.wave_heights[..count * MAX_WATER_COLS]));
        enc.copy_texture_to_texture(t.lit[0].tex.as_image_copy(), t.lit[1].tex.as_image_copy(), t.lit[0].tex.size());

        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("water"),
            color_attachments: &[color_attachment(&t.lit[0].view, None)],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.bg, &[]);
        pass.draw(0..4, 0..count as u32);
    }
}
