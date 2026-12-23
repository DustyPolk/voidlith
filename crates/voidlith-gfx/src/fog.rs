//! GPU SDF Fog of War pass (ADR-0003).
//!
//! Runs as Pass 9d right after Pass 9c `water` and before Pass 11a `bloom`, reading the low-res
//! HDR `lit[0]` image, the Jump-Flood `sdf` texture, and an optional dirty-tracked `128 × 128`
//! `R8Unorm` explored map (`sim::FogMap`). Sphere-traces up to `MAX_FOG_VIEWERS` (`8`) live
//! circle or directional-cone viewers against `sdf` with configurable wall-face `penetration`,
//! MRT-writing fog-shaded HDR colour to `lit[1]` and the `R8Unorm` visibility/explored mask to
//! `FogAdapter`'s lazy fog target, then copying `lit[1]` back into `lit[0]` so Pass 11a `bloom`
//! never leaks emissive glow across unexplored walls.
//!
//! Lazily allocates its GPU buffers, textures, staging slice, bind group, and pipeline upon first
//! active frame (`Settings::fog.enabled`), costing zero VRAM and zero compiled pipelines while off (rule R9).

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-fog", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-fog", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
use super::Targets;
#[cfg(feature = "gfx-fog")]
use super::engine_shaders::Build;
use super::engine_shaders::EngineShaders;
use super::gpu::Gpu;
#[cfg(feature = "gfx-inspect")]
use super::gpu::Standins;
#[cfg(feature = "gfx-fog")]
use super::gpu::{Tex, bgl_sampler, bgl_tex, bgl_uniform, color_attachment, color_target, tex_vram_bytes};
use super::timing::GpuTimer;
use voidlith_sim::color::Color;
#[cfg(feature = "gfx-fog")]
use voidlith_sim::sim::FOG_MAP_SIZE;
use voidlith_sim::sim::FogMap;
#[cfg(feature = "gfx-fog")]
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "gfx-fog")]
use wgpu::ShaderStages as Stage;
#[cfg(feature = "gfx-fog")]
use wgpu::TextureFormat as Fmt;

/// Maximum number of live SDF Fog of War viewers evaluated in a single frame.
/// Excess viewers passed to `Frame::fog_viewer` are dropped cleanly and counted in `Renderer::dropped`.
pub const MAX_FOG_VIEWERS: usize = 8;

const DEFAULT_UNEXPLORED_COLOR: Color = Color::linear(0.015, 0.015, 0.025);
const DEFAULT_EXPLORED_TINT: Color = Color::linear(0.28, 0.30, 0.38);
const DEFAULT_EXPLORED_DESATURATE: f32 = 0.65;
const DEFAULT_PENETRATION: f32 = 8.0;
const DEFAULT_SOFT_EDGE: f32 = 4.0;

/// One live GPU SDF Fog of War sight source recorded via `Frame::fog_viewer`.
///
/// Use `FogViewer::circle` for 360-degree vision or `FogViewer::cone` for a directional field of
/// view. By default `soft_edge` is negative (`-1.0`), which inherits `FogSettings::soft_edge`;
/// chain `.soft_edge(px)` (including `0.0` for a crisp edge) to override it for this viewer.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FogViewer {
    /// World-space viewer position in pixels.
    pub pos: Vec2,
    /// Sight radius in world pixels.
    pub radius: f32,
    /// Normalized facing direction for cone viewers (`Vec2::X` for circles).
    pub dir: Vec2,
    /// Half-angle of the sight cone in radians (`PI` for full 360-degree circles).
    pub half_angle: f32,
    /// Optional edge feather in pixels (`>= 0.0`); `< 0.0` inherits `FogSettings::soft_edge`.
    pub soft_edge: f32,
}

impl FogViewer {
    /// Full 360-degree live sight viewer centered at `pos` with sight `radius` in world pixels.
    pub fn circle(pos: Vec2, radius: f32) -> FogViewer {
        FogViewer {
            pos,
            radius,
            dir: Vec2::X,
            half_angle: std::f32::consts::PI,
            soft_edge: -1.0,
        }
    }

    /// Directional live sight cone from `pos` looking along `dir` within `half_angle` radians
    /// out to `radius` world pixels.
    pub fn cone(pos: Vec2, radius: f32, dir: Vec2, half_angle: f32) -> FogViewer {
        FogViewer {
            pos,
            radius,
            dir,
            half_angle,
            soft_edge: -1.0,
        }
    }

    /// Overrides `FogSettings::soft_edge` for this viewer (`0.0..=32.0`, including `0.0` for a crisp edge).
    pub fn soft_edge(mut self, px: f32) -> FogViewer {
        self.soft_edge = if px.is_finite() { px.clamp(0.0, 32.0) } else { -1.0 };
        self
    }
}

/// Global settings for the GPU SDF Fog of War pass (`Settings::fog`).
///
/// Defaults to disabled (`enabled: false`), skipping Pass 9d at zero GPU cost (rule R9).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FogSettings {
    /// Master switch. When `false`, Pass 9d skips completely at `0.000 ms` GPU cost.
    pub enabled: bool,
    /// Linear RGB colour shown for unexplored pixels outside every live viewer.
    pub unexplored_color: Color,
    /// Linear RGB tint multiplied onto desaturated explored-only pixels.
    pub explored_tint: Color,
    /// Desaturation applied to explored-only pixels (`0.0..=1.0`, default `0.65`).
    pub explored_desaturate: f32,
    /// How many pixels live sight penetrates into blocking solid wall faces (`0.0..=32.0`, default `8.0`).
    pub penetration: f32,
    /// Default outer distance feather in pixels for live sight viewers (`0.0..=32.0`, default `4.0`).
    pub soft_edge: f32,
}

impl Default for FogSettings {
    fn default() -> Self {
        FogSettings {
            enabled: false,
            unexplored_color: DEFAULT_UNEXPLORED_COLOR,
            explored_tint: DEFAULT_EXPLORED_TINT,
            explored_desaturate: DEFAULT_EXPLORED_DESATURATE,
            penetration: DEFAULT_PENETRATION,
            soft_edge: DEFAULT_SOFT_EDGE,
        }
    }
}

impl FogSettings {
    /// Default Fog of War look with `enabled: true`.
    pub const fn on() -> FogSettings {
        FogSettings {
            enabled: true,
            unexplored_color: DEFAULT_UNEXPLORED_COLOR,
            explored_tint: DEFAULT_EXPLORED_TINT,
            explored_desaturate: DEFAULT_EXPLORED_DESATURATE,
            penetration: DEFAULT_PENETRATION,
            soft_edge: DEFAULT_SOFT_EDGE,
        }
    }

    /// Clamps every float to its valid finite range and replaces non-finite colour channels with
    /// their defaults so NaN or infinity can never corrupt the HDR buffer.
    pub fn sanitized(self) -> FogSettings {
        let clamp_finite = |v: f32, lo: f32, hi: f32, fallback: f32| if v.is_finite() { v.clamp(lo, hi) } else { fallback };
        let sanitize_color = |c: Color, fallback: Color| {
            let ch = |v: f32, fb: f32| if v.is_finite() { v.max(0.0) } else { fb };
            Color::linear(ch(c.r, fallback.r), ch(c.g, fallback.g), ch(c.b, fallback.b))
        };
        FogSettings {
            enabled: self.enabled,
            unexplored_color: sanitize_color(self.unexplored_color, DEFAULT_UNEXPLORED_COLOR),
            explored_tint: sanitize_color(self.explored_tint, DEFAULT_EXPLORED_TINT),
            explored_desaturate: clamp_finite(self.explored_desaturate, 0.0, 1.0, DEFAULT_EXPLORED_DESATURATE),
            penetration: clamp_finite(self.penetration, 0.0, 32.0, DEFAULT_PENETRATION),
            soft_edge: clamp_finite(self.soft_edge, 0.0, 32.0, DEFAULT_SOFT_EDGE),
        }
    }
}

#[cfg(not(feature = "gfx-fog"))]
pub(crate) struct FogAdapter;

#[cfg(not(feature = "gfx-fog"))]
const _: () = assert!(std::mem::size_of::<FogAdapter>() == 0);

#[cfg(not(feature = "gfx-fog"))]
impl FogAdapter {
    pub(crate) fn new(_internal: (u32, u32)) -> FogAdapter {
        FogAdapter
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn ran_on(&self, _frame_no: u64) -> bool {
        false
    }

    pub(crate) fn upload_count(&self) -> u64 {
        0
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.r8unorm.view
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
        _settings: FogSettings,
        _viewers: &[FogViewer],
        _fog_map: Option<&FogMap>,
        _frame_no: u64,
    ) -> bool {
        false
    }
}

#[cfg(not(feature = "gfx-fog"))]
impl OptionalPass for FogAdapter {}

#[cfg(feature = "gfx-fog")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FogViewerRaw {
    /// xy: world position (px), z: radius (px), w: effective soft edge (px).
    pos_rad_soft: [f32; 4],
    /// xy: normalized facing direction, z: half_angle (rad), w: unused.
    dir_angle: [f32; 4],
}

#[cfg(feature = "gfx-fog")]
const _: () = assert!(std::mem::size_of::<FogViewerRaw>() == 32);

#[cfg(feature = "gfx-fog")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FogUniform {
    /// rgb: linear unexplored colour, w: unused.
    unexplored_color: [f32; 4],
    /// rgb: linear explored tint multiplier, w: explored_desaturate (0..=1).
    explored_tint_desat: [f32; 4],
    /// x: penetration (px), y: default soft_edge (px), z: has_map (1 or 0), w: map_cell_size (px).
    params: [f32; 4],
    /// xy: map_origin (world px), zw: unused.
    map_origin: [f32; 4],
    /// x: viewer_count (0..=MAX_FOG_VIEWERS), yzw: unused.
    counts: [u32; 4],
    /// Active live SDF viewers packed contiguously in `0..counts[0]`.
    viewers: [FogViewerRaw; MAX_FOG_VIEWERS],
}

#[cfg(feature = "gfx-fog")]
const _: () = assert!(std::mem::size_of::<FogUniform>() == 80 + MAX_FOG_VIEWERS * 32);

#[cfg(feature = "gfx-fog")]
fn pack_viewer(v: FogViewer, default_soft: f32) -> Option<FogViewerRaw> {
    if !v.pos.is_finite() || !v.radius.is_finite() || v.radius <= 0.0 || !v.half_angle.is_finite() || v.half_angle <= 0.0 {
        return None;
    }
    let half_angle = v.half_angle.min(std::f32::consts::PI);
    let dir = if half_angle >= std::f32::consts::PI - 1e-4 {
        Vec2::X
    } else {
        if !v.dir.is_finite() {
            return None;
        }
        v.dir.try_normalize()?
    };
    let soft = if v.soft_edge.is_finite() && v.soft_edge >= 0.0 {
        v.soft_edge.clamp(0.0, 32.0)
    } else {
        default_soft
    };
    Some(FogViewerRaw {
        pos_rad_soft: [v.pos.x, v.pos.y, v.radius, soft],
        dir_angle: [dir.x, dir.y, half_angle, 0.0],
    })
}

#[cfg(feature = "gfx-fog")]
pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    gpu.layout(
        "fog",
        &[
            bgl_uniform(0, Stage::FRAGMENT),
            bgl_tex(1, Stage::FRAGMENT, false),
            bgl_tex(2, Stage::FRAGMENT, true),
            bgl_sampler(3, Stage::FRAGMENT),
            bgl_tex(4, Stage::FRAGMENT, false),
        ],
    )
}

#[cfg(feature = "gfx-fog")]
fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, fog_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    b.fullscreen_file("fog", "fog.wgsl", "fs", &[globals, fog_layout], &[color_target(Fmt::Rgba16Float), color_target(Fmt::R8Unorm)])
}

#[cfg(feature = "gfx-fog")]
struct FogState {
    fog_tex: Tex,
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: FogPass,
}

/// Lazy adapter for Pass 9d GPU SDF Fog of War (zero VRAM and zero pipelines until first use).
#[cfg(feature = "gfx-fog")]
pub(crate) struct FogAdapter {
    internal: (u32, u32),
    state: Option<FogState>,
}

#[cfg(feature = "gfx-fog")]
impl FogAdapter {
    pub(crate) fn new(internal: (u32, u32)) -> FogAdapter {
        FogAdapter { internal, state: None }
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn ran_on(&self, frame_no: u64) -> bool {
        self.state.as_ref().is_some_and(|s| s.pass.ran_on(frame_no))
    }

    pub(crate) fn upload_count(&self) -> u64 {
        self.state.as_ref().map_or(0, |s| s.pass.upload_count())
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        self.state.as_ref().map_or(&standins.r8unorm.view, |s| &s.fog_tex.view)
    }

    /// Lazily allocates fog mask target, explored map texture, uniform buffer, bind group, and
    /// pipeline on first active frame. Returns `true` if targets were freshly created.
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
        settings: FogSettings,
        viewers: &[FogViewer],
        fog_map: Option<&FogMap>,
        frame_no: u64,
    ) -> bool {
        if !settings.enabled {
            return false;
        }
        let mut created = false;
        if self.state.is_none() {
            let (iw, ih) = self.internal;
            let fog_tex = gpu.tex("fog", iw, ih, Fmt::R8Unorm);
            let fog_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &fog_layout))
                .unwrap_or_else(|e| panic!("the fog shader does not compile: {e}"));
            let pass = FogPass::new(gpu, &fog_layout, t, linear);
            self.state = Some(FogState { fog_tex, layout: fog_layout, pipe, pass });
            created = true;
        }
        let s = self.state.as_mut().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, &s.fog_tex.view, settings, viewers, fog_map, frame_no);
        created
    }
}

#[cfg(feature = "gfx-fog")]
impl OptionalPass for FogAdapter {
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
        self.state.as_ref().map_or(0, |s| tex_vram_bytes(&s.fog_tex.tex) + tex_vram_bytes(&s.pass.map_tex.tex))
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.state.is_some())
    }
}

/// Preallocated uniform buffer, `128 × 128` `R8Unorm` explored-map texture, staging slice,
/// dirty-tracking key, and bind group for Pass 9d (`shaders/fog.wgsl`).
#[cfg(feature = "gfx-fog")]
struct FogPass {
    uniform_buf: wgpu::Buffer,
    map_tex: Tex,
    map_bytes: Vec<u8>,
    last_uploaded: Option<([u32; 2], u32, u64)>,
    upload_count: u64,
    last_frame: u64,
    bg: wgpu::BindGroup,
}

#[cfg(feature = "gfx-fog")]
impl FogPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, linear: &wgpu::Sampler) -> FogPass {
        let uniform_buf = gpu.uniform_buffer("fog", std::mem::size_of::<FogUniform>() as u64);
        let map_tex = gpu.tex("fog map", FOG_MAP_SIZE as u32, FOG_MAP_SIZE as u32, Fmt::R8Unorm);
        let map_bytes = vec![0u8; FOG_MAP_SIZE * FOG_MAP_SIZE];
        let bg = gpu.bind(
            "fog",
            layout,
            &[
                uniform_buf.as_entire_binding(),
                wgpu::BindingResource::TextureView(&t.lit[0].view),
                wgpu::BindingResource::TextureView(&t.sdf.view),
                wgpu::BindingResource::Sampler(linear),
                wgpu::BindingResource::TextureView(&map_tex.view),
            ],
        );
        FogPass {
            uniform_buf,
            map_tex,
            map_bytes,
            last_uploaded: None,
            upload_count: 0,
            last_frame: 0,
            bg,
        }
    }

    /// Whether Pass 9d ran on `frame_no`.
    #[cfg(feature = "gfx-inspect")]
    fn ran_on(&self, frame_no: u64) -> bool {
        frame_no != 0 && self.last_frame == frame_no
    }

    /// Number of `R8Unorm` explored-map GPU uploads performed since renderer startup.
    fn upload_count(&self) -> u64 {
        self.upload_count
    }

    /// Dirty-tracks and uploads the optional `FogMap`, uploads the uniform, encodes Pass 9d MRT
    /// into `(t.lit[1], fog_view)`, and copies `t.lit[1]` back to `t.lit[0]` before Pass 11a `bloom`.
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
        fog_view: &wgpu::TextureView,
        settings: FogSettings,
        viewers: &[FogViewer],
        fog_map: Option<&FogMap>,
        frame_no: u64,
    ) {
        let s = settings.sanitized();
        if !s.enabled {
            return;
        }

        let (has_map, map_origin, map_cell_size) = match fog_map {
            Some(map) => {
                let origin = map.origin();
                let cell_size = map.cell_size();
                let key = ([origin.x.to_bits(), origin.y.to_bits()], cell_size.to_bits(), map.generation());
                if self.last_uploaded != Some(key) {
                    map.write_r8(&mut self.map_bytes);
                    gpu.queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.map_tex.tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        &self.map_bytes,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(FOG_MAP_SIZE as u32),
                            rows_per_image: Some(FOG_MAP_SIZE as u32),
                        },
                        wgpu::Extent3d {
                            width: FOG_MAP_SIZE as u32,
                            height: FOG_MAP_SIZE as u32,
                            depth_or_array_layers: 1,
                        },
                    );
                    self.last_uploaded = Some(key);
                    self.upload_count += 1;
                }
                (1.0, [origin.x, origin.y, 0.0, 0.0], cell_size)
            }
            None => (0.0, [0.0; 4], 8.0),
        };

        let mut packed = [FogViewerRaw::zeroed(); MAX_FOG_VIEWERS];
        let mut count = 0usize;
        for &v in viewers.iter().take(MAX_FOG_VIEWERS) {
            if let Some(raw) = pack_viewer(v, s.soft_edge) {
                packed[count] = raw;
                count += 1;
            }
        }

        let uniform = FogUniform {
            unexplored_color: [s.unexplored_color.r, s.unexplored_color.g, s.unexplored_color.b, 1.0],
            explored_tint_desat: [s.explored_tint.r, s.explored_tint.g, s.explored_tint.b, s.explored_desaturate],
            params: [s.penetration, s.soft_edge, has_map, map_cell_size],
            map_origin,
            counts: [count as u32, 0, 0, 0],
            viewers: packed,
        };
        gpu.queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniform));

        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("fog"),
                color_attachments: &[color_attachment(&t.lit[1].view, Some(wgpu::Color::BLACK)), color_attachment(fog_view, Some(wgpu::Color::BLACK))],
                timestamp_writes: timer.pass(row),
                ..Default::default()
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, &self.bg, &[]);
            pass.draw(0..3, 0..1);
        }
        enc.copy_texture_to_texture(t.lit[1].tex.as_image_copy(), t.lit[0].tex.as_image_copy(), t.lit[0].tex.size());
        self.last_frame = frame_no;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_and_sanitization_behave_as_specified() {
        let def = FogSettings::default();
        assert!(!def.enabled);
        assert_eq!(def.unexplored_color, Color::linear(0.015, 0.015, 0.025));
        assert_eq!(def.explored_tint, Color::linear(0.28, 0.30, 0.38));
        assert_eq!(def.explored_desaturate, 0.65);
        assert_eq!(def.penetration, 8.0);
        assert_eq!(def.soft_edge, 4.0);

        let on = FogSettings::on();
        assert!(on.enabled);
        assert_eq!(FogSettings { enabled: false, ..on }, def);

        let dirty = FogSettings {
            enabled: true,
            unexplored_color: Color::linear(f32::NAN, -1.0, f32::INFINITY),
            explored_tint: Color::linear(f32::NEG_INFINITY, 0.5, f32::NAN),
            explored_desaturate: f32::NAN,
            penetration: 999.0,
            soft_edge: -5.0,
        }
        .sanitized();
        assert!(dirty.enabled);
        assert_eq!(dirty.unexplored_color, Color::linear(0.015, 0.0, 0.025));
        assert_eq!(dirty.explored_tint, Color::linear(0.28, 0.5, 0.38));
        assert_eq!(dirty.explored_desaturate, 0.65);
        assert_eq!(dirty.penetration, 32.0);
        assert_eq!(dirty.soft_edge, 0.0);
    }

    #[cfg(feature = "gfx-fog")]
    #[test]
    fn viewer_constructors_and_packing_handle_valid_and_degenerate_inputs() {
        let c = FogViewer::circle(Vec2::new(10.0, 20.0), 40.0);
        assert_eq!(c.dir, Vec2::X);
        assert_eq!(c.half_angle, std::f32::consts::PI);
        assert!(c.soft_edge < 0.0);
        let raw = pack_viewer(c, 4.0).unwrap();
        assert_eq!(raw.pos_rad_soft, [10.0, 20.0, 40.0, 4.0]);

        let crisp = FogViewer::circle(Vec2::new(10.0, 20.0), 40.0).soft_edge(0.0);
        assert_eq!(crisp.soft_edge, 0.0);
        let raw_crisp = pack_viewer(crisp, 4.0).unwrap();
        assert_eq!(raw_crisp.pos_rad_soft, [10.0, 20.0, 40.0, 0.0]);

        let custom = FogViewer::cone(Vec2::new(5.0, 6.0), 30.0, Vec2::new(3.0, 4.0), 0.7).soft_edge(9.0);
        let raw = pack_viewer(custom, 4.0).unwrap();
        assert_eq!(raw.pos_rad_soft, [5.0, 6.0, 30.0, 9.0]);
        assert!((raw.dir_angle[0] - 0.6).abs() < 1e-6 && (raw.dir_angle[1] - 0.8).abs() < 1e-6);
        assert_eq!(raw.dir_angle[2], 0.7);

        assert!(pack_viewer(FogViewer::circle(Vec2::NAN, 30.0), 4.0).is_none());
        assert!(pack_viewer(FogViewer::circle(Vec2::ZERO, 0.0), 4.0).is_none());
        assert!(pack_viewer(FogViewer::cone(Vec2::ZERO, 30.0, Vec2::ZERO, 0.5), 4.0).is_none());
        assert!(pack_viewer(FogViewer::cone(Vec2::ZERO, 30.0, Vec2::X, 0.0), 4.0).is_none());
    }
}
