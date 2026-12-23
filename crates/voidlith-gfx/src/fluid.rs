//! The fluid (SPEC.md section 12): a grid solver on the graphics card,
//! at the internal resolution or half of it, made when `Settings::fluid` is first set and
//! costing nothing before.
//!
//! Each frame, before any step, the grid is shifted by the camera's whole-pixel movement
//! and the frame's splats (pushes and dye, `Frame::fluid_impulse` and `fluid_emit`) are
//! added. Then each tick that passed, up to three, is one step: advect the velocity (with
//! buoyancy from the dye's temperature) and the dye, work out the divergence, run the
//! pressure iterations, and take the pressure's gradient off the velocity. Cells in an
//! occluder are obstacles. In a time bubble a cell's step is scaled by the rate
//! at its middle: the flow carries, fades and rises that much. The pressure acts at any rate
//! above 0 and not in a frozen cell, which keeps its dye and its flow. Everything is
//! fragment passes over small textures; the CPU only writes one uniform a frame.

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-fluid", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-fluid", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts as RendererLayouts;
#[cfg(feature = "gfx-fluid")]
use super::engine_shaders::Build;
use super::engine_shaders::EngineShaders;
use super::gpu::{Gpu, Standins};
use super::terrain_gpu::MaterialBindings;
#[cfg(feature = "gfx-fluid")]
use super::terrain_gpu::{MATERIALS_BYTES, TERRAIN_BYTES};
#[cfg(feature = "gfx-fluid")]
use super::gpu::{Tex, bgl_sampler, bgl_tex, bgl_uniform, color_attachment, tex_vram_bytes};
use voidlith_sim::color::Color;
use super::timing::GpuTimer;
#[cfg(feature = "gfx-fluid")]
use voidlith_sim::bubbles::{BubbleRaw, MAX_BUBBLES};
use voidlith_sim::bubbles::Bubbles;
#[cfg(feature = "gfx-fluid")]
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "gfx-fluid")]
use wgpu::TextureFormat as Fmt;

/// How the fluid runs. `Settings::fluid` is `None`, off, by default.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FluidSettings {
    /// A cell for every 2 by 2 internal pixels instead of every pixel: a quarter of the cost.
    pub half: bool,
    /// Pressure iterations a step. 20.
    pub iterations: u32,
    /// How hard hot dye rises: cells a tick, a tick, for each unit of temperature. 0.05.
    pub buoyancy: f32,
    /// Share of the dye kept each step. 0.995.
    pub keep_dye: f32,
    /// Share of the velocity kept each step. 0.999.
    pub keep_velocity: f32,
    /// How much the wind (`Settings::wind`, with its gusts) carries the fluid: the share of
    /// the way to the wind's speed that the flow along the wind moves each step. The flow
    /// across the wind, the rise of hot dye included, is left alone, and in still air
    /// nothing changes. 0 leaves the fluid out of the wind. 0.02.
    pub wind: f32,
    /// How much the terrain's moving liquid carries the fluid beside it: the share of the way
    /// to the liquid's speed that the flow along the liquid's direction moves each step, where
    /// the speed is the mean step of the liquid that moved in each region of 16 by 16 pixels
    /// in the last tick, blended between regions and at most 2 pixels. Whatever its value,
    /// the advection keeps no flow and no dye in a cell of liquid. 0 leaves the fluid out of
    /// the liquid's flow. 0.1.
    pub liquid_push: f32,
    /// How the dye is drawn.
    pub look: FluidLook,
}

impl Default for FluidSettings {
    fn default() -> Self {
        FluidSettings { half: false, iterations: 20, buoyancy: 0.05, keep_dye: 0.995, keep_velocity: 0.999, wind: 0.02, liquid_push: 0.1, look: FluidLook::fire() }
    }
}

/// How the fluid's dye is drawn over the lit image, before the palette (SPEC 12): a colour
/// from its density, thin to thick, and from its temperature, warm to hot, with the hot end
/// glowing so that bloom takes it; its opacity grows with its density.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FluidLook {
    /// Cold dye: thin, and thick.
    pub thin: Color,
    pub thick: Color,
    /// Hot dye: warm (temperature 0.5), and hottest (1).
    pub warm: Color,
    pub hot: Color,
    /// How opaque dye of density 1 is; more is more opaque, up to fully.
    pub opacity: f32,
    /// How much brighter than its colour the hottest dye is: 0 none.
    pub glow: f32,
    /// Whether cold dye is lit by the scene light buffer while `Settings::lighting` is on.
    pub lit: bool,
    /// How strongly hot dye illuminates nearby surfaces through global illumination.
    pub gi_emit: f32,
    /// Density threshold at which dense smoke blocks global illumination rays; 0 is off.
    pub smoke_occlude: f32,
}

impl FluidLook {
    /// Grey smoke, dark when thick; heat makes it a little paler.
    pub fn smoke() -> FluidLook {
        FluidLook {
            thin: Color::linear(0.35, 0.35, 0.38),
            thick: Color::linear(0.12, 0.12, 0.13),
            warm: Color::linear(0.5, 0.5, 0.5),
            hot: Color::linear(0.6, 0.6, 0.6),
            opacity: 0.9,
            glow: 0.0,
            lit: true,
            gi_emit: 0.0,
            smoke_occlude: 0.0,
        }
    }
    /// Smoke when cold, flame when hot: orange to yellow, glowing.
    pub fn fire() -> FluidLook {
        FluidLook { warm: Color::linear(1.0, 0.3, 0.05), hot: Color::linear(1.0, 0.85, 0.35), glow: 2.0, gi_emit: 1.0, ..FluidLook::smoke() }
    }
    /// A sickly green gas.
    pub fn poison() -> FluidLook {
        FluidLook {
            thin: Color::linear(0.25, 0.6, 0.15),
            thick: Color::linear(0.08, 0.3, 0.05),
            warm: Color::linear(0.5, 0.9, 0.2),
            hot: Color::linear(0.8, 1.0, 0.4),
            opacity: 0.8,
            glow: 0.6,
            lit: true,
            gi_emit: 1.0,
            smoke_occlude: 0.0,
        }
    }
    /// Violet mist that glows cyan where hot.
    pub fn magic() -> FluidLook {
        FluidLook {
            thin: Color::linear(0.45, 0.2, 0.7),
            thick: Color::linear(0.2, 0.05, 0.4),
            warm: Color::linear(0.5, 0.4, 1.0),
            hot: Color::linear(0.5, 1.0, 1.0),
            opacity: 0.7,
            glow: 1.5,
            lit: true,
            gi_emit: 1.0,
            smoke_occlude: 0.0,
        }
    }
}

/// The most splats one frame adds; more are dropped and counted.
pub const MAX_FLUID_SPLATS: usize = 32;

/// A push or some dye for the fluid, in world pixels, recorded with the frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FluidSplat {
    /// Adds a velocity, in pixels a tick, in a disc.
    Impulse { pos: Vec2, velocity: Vec2, radius: f32 },
    /// Adds dye (density, temperature, two free channels) in a disc.
    Emit { pos: Vec2, dye: [f32; 4], radius: f32 },
    /// Pushes outward from `pos` at `speed`, pixels a tick, in a disc: a blast.
    Burst { pos: Vec2, speed: f32, radius: f32 },
}

#[cfg(feature = "gfx-fluid")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FluidU {
    size: [f32; 2],
    scale: f32,
    dt: f32,
    shift: [f32; 2],
    buoyancy: f32,
    keep_dye: f32,
    keep_vel: f32,
    splats: u32,
    wind: f32,
    liquid_push: f32,
    splat: [[f32; 4]; MAX_FLUID_SPLATS * 2],
    /// The world point at the grid's top-left corner, for the bubbles.
    origin: [f32; 2],
    bubble_count: u32,
    _pad2: u32,
    bubbles: [BubbleRaw; MAX_BUBBLES],
}

/// What a test reads back: the grid, the dye and the velocity of every cell.
#[derive(Clone, Debug)]
pub struct FluidState {
    pub size: (u32, u32),
    /// Internal pixels a cell.
    pub scale: u32,
    pub dye: Vec<[f32; 4]>,
    /// Pixels a tick.
    pub velocity: Vec<[f32; 2]>,
}

#[cfg(feature = "save")]
pub(crate) const VEL_BYTES_PER_TEXEL: u32 = 8;
#[cfg(feature = "save")]
pub(crate) const DYE_BYTES_PER_TEXEL: u32 = 8;
#[cfg(feature = "save")]
pub(crate) const PRESSURE_BYTES_PER_TEXEL: u32 = 4;

#[cfg(all(not(feature = "gfx-fluid"), feature = "save"))]
pub(crate) struct Fluid;

#[cfg(not(feature = "gfx-fluid"))]
pub(crate) struct FluidAdapter;

#[cfg(not(feature = "gfx-fluid"))]
const _: () = assert!(std::mem::size_of::<FluidAdapter>() == 0);

#[cfg(not(feature = "gfx-fluid"))]
impl FluidAdapter {
    pub(crate) fn new() -> FluidAdapter {
        FluidAdapter
    }

    pub(crate) fn push_pending(&mut self, _active: bool, _splat: FluidSplat) {}

    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    pub(crate) fn show_flow(&mut self, _gpu: &Gpu, _across: usize, _flow: &[[i16; 4]], _moving: bool) {}

    pub(crate) fn flow_uploads(&self) -> u64 {
        0
    }

    pub(crate) fn drain_pending_into(&mut self, _dst: &mut Vec<FluidSplat>) {}

    #[cfg(feature = "save")]
    pub(crate) fn clear_pending(&mut self) {}

    pub(crate) fn is_active(&self, _settings: Option<FluidSettings>) -> bool {
        false
    }

    pub(crate) fn scale(&self) -> u32 {
        0
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn last_frame(&self) -> u64 {
        0
    }

    pub(crate) fn vel_view<'a>(&'a self, _active: bool, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.rg32f.view
    }

    pub(crate) fn dye_views<'a>(&'a self, _active: bool, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        [&standins.rgba16f.view, &standins.rgba16f.view]
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn inspect_info(&self, _frame_no: u64) -> (u32, u32) {
        (0, 1)
    }

    pub(crate) fn gi_info(&self, _settings: Option<FluidSettings>, _frame_no: u64) -> Option<(usize, u32, FluidLook)> {
        None
    }

    #[cfg(feature = "save")]
    pub(crate) fn active_ref(&self, _settings: Option<FluidSettings>) -> Option<&Fluid> {
        None
    }

    pub(crate) fn read(&self, _gpu: &Gpu, _settings: Option<FluidSettings>) -> Option<FluidState> {
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(
        &mut self,
        _gpu: &Gpu,
        _shaders: &EngineShaders,
        _globals_layout: &wgpu::BindGroupLayout,
        _enc: &mut wgpu::CommandEncoder,
        _timer: &mut GpuTimer,
        _slot: usize,
        _globals: &wgpu::BindGroup,
        _sdf_view: &wgpu::TextureView,
        _light_view: &wgpu::TextureView,
        _internal: (u32, u32),
        _settings: Option<FluidSettings>,
        _origin: Vec2,
        _splats: &[FluidSplat],
        _steps: u32,
        _bubbles: &Bubbles,
        _frame_no: u64,
        _terrain: Option<MaterialBindings<'_>>,
        _standins: &Standins,
    ) -> bool {
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &self,
        _gpu: &Gpu,
        _enc: &mut wgpu::CommandEncoder,
        _timer: &mut GpuTimer,
        _slot: usize,
        _globals: &wgpu::BindGroup,
        _target: &wgpu::TextureView,
        _settings: Option<FluidSettings>,
    ) {
    }

    #[cfg(feature = "save")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restore_from_save(
        &mut self,
        _gpu: &Gpu,
        _sdf_view: &wgpu::TextureView,
        _light_view: &wgpu::TextureView,
        _internal: (u32, u32),
        _save: Option<&super::gpu_save::FluidSave>,
        _settings: Option<FluidSettings>,
        _frame_no: u64,
        _standins: &Standins,
    ) -> bool {
        false
    }

    pub(crate) fn clear(&mut self) {}
}

#[cfg(not(feature = "gfx-fluid"))]
impl OptionalPass for FluidAdapter {}

#[cfg(feature = "gfx-fluid")]
pub(crate) struct Fluid {
    pub settings: FluidSettings,
    size: (u32, u32),
    scale: u32,
    vel: [Tex; 2],
    dye: [Tex; 2],
    pressure: [Tex; 2],
    div: Tex,
    /// The velocity as the last step left it, copied out each frame for particles carried by
    /// the fluid, which bind it while the fluid lasts.
    pub(crate) vel_out: Tex,
    ubuf: wgpu::Buffer,
    /// A bind group for every choice of which velocity, dye and pressure texture is read:
    /// index `v + 2d + 4p`.
    groups: Vec<wgpu::BindGroup>,
    div_group: wgpu::BindGroup,
    terrain_group: wgpu::BindGroup,
    terrain_serial: (Option<u64>, u64),
    no_materials: wgpu::Buffer,
    no_terrain: wgpu::Buffer,
    no_flow: Tex,
    /// Which of each pair holds the field now.
    v: usize,
    d: usize,
    p: usize,
    /// The internal image's origin at the last frame, for the shift.
    origin: Option<Vec2>,
    /// Drawing the dye over the lit image: the look's uniform, and a bind group for each dye
    /// texture.
    look_buf: wgpu::Buffer,
    draw_groups: [wgpu::BindGroup; 2],
}

#[cfg(feature = "gfx-fluid")]
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct LookU {
    thin: [f32; 4],
    thick: [f32; 4],
    warm: [f32; 4],
    hot: [f32; 4],
    /// x opacity, y glow, z the grid's cells to internal pixels (1 or 2).
    params: [f32; 4],
}

/// The fluid's pipelines, built lazily on first active fluid use (and rebuilt on shader reload
/// once materialized): the simulation steps, and the blending that draws the dye.
#[cfg(feature = "gfx-fluid")]
pub(crate) struct Pipes {
    shift_vel: wgpu::RenderPipeline,
    shift_dye: wgpu::RenderPipeline,
    splat_vel: wgpu::RenderPipeline,
    splat_dye: wgpu::RenderPipeline,
    advect_vel: wgpu::RenderPipeline,
    advect_dye: wgpu::RenderPipeline,
    divergence: wgpu::RenderPipeline,
    jacobi: wgpu::RenderPipeline,
    project: wgpu::RenderPipeline,
    draw: wgpu::RenderPipeline,
}

/// What the fluid's bind groups and pipelines are built against: the fields, the divergence,
/// the terrain, and the drawing.
#[cfg(feature = "gfx-fluid")]
pub(crate) struct Layouts {
    fields: wgpu::BindGroupLayout,
    div: wgpu::BindGroupLayout,
    terrain: wgpu::BindGroupLayout,
    draw: wgpu::BindGroupLayout,
}

#[cfg(feature = "gfx-fluid")]
impl Layouts {
    pub(crate) fn new(gpu: &Gpu) -> Layouts {
        let stage = wgpu::ShaderStages::FRAGMENT;
        Layouts {
            fields: gpu.layout("fluid", &[bgl_uniform(0, stage), bgl_tex(1, stage, false), bgl_tex(2, stage, false), bgl_tex(3, stage, false), bgl_tex(4, stage, false)]),
            div: gpu.layout("fluid divergence", &[bgl_tex(0, stage, false)]),
            terrain: gpu.layout(
                "fluid terrain",
                &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: stage,
                        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Uint, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                        count: None,
                    },
                    bgl_uniform(1, stage),
                    bgl_uniform(2, stage),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: stage,
                        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Sint, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                        count: None,
                    },
                ],
            ),
            draw: gpu.layout("fluid draw", &[bgl_uniform(0, stage), bgl_tex(1, stage, true), bgl_sampler(2, stage), bgl_tex(3, stage, false)]),
        }
    }
}

#[cfg(feature = "gfx-fluid")]
impl Pipes {
    pub(crate) fn build(b: &Build, globals: &wgpu::BindGroupLayout, l: &Layouts) -> Pipes {
        let module = b.module("fluid", &["fluid.wgsl"]);
        let target = |f| [Some(wgpu::ColorTargetState { format: f, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let pipe = |entry: &str, f, third: Option<&wgpu::BindGroupLayout>| {
            let layouts: &[&wgpu::BindGroupLayout] = match third {
                Some(third) => &[globals, &l.fields, third],
                None => &[globals, &l.fields],
            };
            b.fullscreen(entry, &module, entry, layouts, &target(f))
        };
        let over = wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::SrcAlpha, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add }, alpha: wgpu::BlendComponent::OVER };
        Pipes {
            shift_vel: pipe("fs_shift_vel", VEL, None),
            shift_dye: pipe("fs_shift_dye", DYE, None),
            splat_vel: pipe("fs_splat_vel", VEL, None),
            splat_dye: pipe("fs_splat_dye", DYE, None),
            advect_vel: pipe("fs_advect_vel", VEL, Some(&l.terrain)),
            advect_dye: pipe("fs_advect_dye", DYE, Some(&l.terrain)),
            divergence: pipe("fs_divergence", SCALAR, None),
            jacobi: pipe("fs_jacobi", SCALAR, Some(&l.div)),
            project: pipe("fs_project", VEL, None),
            // Drawing: the dye, read with bilinear weights, over the lit image.
            draw: b.fullscreen_file("fluid draw", "fluid_draw.wgsl", "fs", &[globals, &l.draw], &[Some(wgpu::ColorTargetState { format: Fmt::Rgba16Float, blend: Some(over), write_mask: wgpu::ColorWrites::COLOR })]),
        }
    }
}

#[cfg(feature = "gfx-fluid")]
const VEL: Fmt = Fmt::Rg32Float;
#[cfg(feature = "gfx-fluid")]
const DYE: Fmt = Fmt::Rgba16Float;
#[cfg(feature = "gfx-fluid")]
const SCALAR: Fmt = Fmt::R32Float;
#[cfg(feature = "gfx-fluid")]
const FLOW: Fmt = Fmt::Rgba16Sint;

/// Where the terrain's liquid went in the last tick (`MaterialEvents::flow`): a texel a
/// region of 16 by 16 terrain pixels, the sum of the liquid's steps in pixels and how many
/// steps it took.
#[cfg(feature = "gfx-fluid")]
struct Flow {
    tex: Tex,
    size: (u32, u32),
    /// Whether the texture holds any flow.
    held: bool,
    /// Which texture this is, so the fluid's bind group follows a new one.
    serial: u64,
}

#[cfg(feature = "gfx-fluid")]
fn flow_tex(gpu: &Gpu, label: &str, w: u32, h: u32) -> Tex {
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FLOW,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    Tex { tex, view }
}

#[cfg(feature = "gfx-fluid")]
impl Fluid {
    fn terrain_group(gpu: &Gpu, l: &Layouts, mat: &wgpu::TextureView, materials: &wgpu::Buffer, terrain: &wgpu::Buffer, flow: &wgpu::TextureView) -> wgpu::BindGroup {
        gpu.bind(
            "fluid terrain",
            &l.terrain,
            &[wgpu::BindingResource::TextureView(mat), materials.as_entire_binding(), terrain.as_entire_binding(), wgpu::BindingResource::TextureView(flow)],
        )
    }

    fn bind_terrain(&mut self, gpu: &Gpu, l: &Layouts, standins: &Standins, shown: Option<MaterialBindings<'_>>, flow: Option<&Flow>) {
        let flow = flow.filter(|_| shown.is_some());
        let serial = (shown.map(|b| b.serial), flow.map_or(0, |f| f.serial));
        if serial == self.terrain_serial {
            return;
        }
        let flow_view = flow.map_or(&self.no_flow.view, |f| &f.tex.view);
        self.terrain_group = match shown {
            Some(b) => Self::terrain_group(gpu, l, b.mat, b.materials, b.terrain, flow_view),
            None => Self::terrain_group(gpu, l, &standins.r8uint.view, &self.no_materials, &self.no_terrain, flow_view),
        };
        self.terrain_serial = serial;
    }

    pub(crate) fn new(gpu: &Gpu, l: &Layouts, sdf: &wgpu::TextureView, light: &wgpu::TextureView, internal: (u32, u32), settings: FluidSettings, standins: &Standins) -> Fluid {
        let scale = if settings.half { 2 } else { 1 };
        let size = (internal.0.div_ceil(scale), internal.1.div_ceil(scale));
        let tex = |label: &str, f| gpu.tex(label, size.0, size.1, f);
        let (vel, dye, pressure) = ([tex("fluid velocity a", VEL), tex("fluid velocity b", VEL)], [tex("fluid dye a", DYE), tex("fluid dye b", DYE)], [tex("fluid pressure a", SCALAR), tex("fluid pressure b", SCALAR)]);
        let div = tex("fluid divergence", SCALAR);
        let vel_out = tex("fluid velocity for particles", VEL);
        let ubuf = gpu.uniform_buffer("fluid", std::mem::size_of::<FluidU>() as u64);
        let mut groups = Vec::with_capacity(8);
        for i in 0..8 {
            let (v, d, p) = (i & 1, (i >> 1) & 1, i >> 2);
            let res = [ubuf.as_entire_binding(), wgpu::BindingResource::TextureView(&vel[v].view), wgpu::BindingResource::TextureView(&dye[d].view), wgpu::BindingResource::TextureView(&pressure[p].view), wgpu::BindingResource::TextureView(sdf)];
            groups.push(gpu.bind("fluid", &l.fields, &res));
        }
        let div_group = gpu.bind("fluid divergence", &l.div, &[wgpu::BindingResource::TextureView(&div.view)]);
        let (no_materials, no_terrain) = (gpu.uniform_buffer("fluid no materials", MATERIALS_BYTES), gpu.uniform_buffer("fluid no terrain", TERRAIN_BYTES));
        let no_flow = flow_tex(gpu, "fluid no flow", 1, 1);
        let terrain_group = Self::terrain_group(gpu, l, &standins.r8uint.view, &no_materials, &no_terrain, &no_flow.view);
        let look_buf = gpu.uniform_buffer("fluid look", std::mem::size_of::<LookU>() as u64);
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let draw_group = |d: &Tex| gpu.bind("fluid draw", &l.draw, &[look_buf.as_entire_binding(), wgpu::BindingResource::TextureView(&d.view), wgpu::BindingResource::Sampler(&sampler), wgpu::BindingResource::TextureView(light)]);
        let draw_groups = [draw_group(&dye[0]), draw_group(&dye[1])];
        Fluid { settings, size, scale, vel, dye, pressure, div, vel_out, ubuf, groups, div_group, terrain_group, terrain_serial: (None, 0), no_materials, no_terrain, no_flow, v: 0, d: 0, p: 0, origin: None, look_buf, draw_groups }
    }

    /// Whether this fluid was made for these settings and this image: a change of `half`
    /// makes a new one.
    pub(crate) fn fits(&self, settings: &FluidSettings) -> bool {
        self.settings.half == settings.half
    }

    /// The frame's work: shift by the camera, add the splats, then `steps` steps, each
    /// scaled cell by cell by the time `bubbles`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(&mut self, gpu: &Gpu, p: &Pipes, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, slot: usize, globals: &wgpu::BindGroup, origin: Vec2, splats: &[FluidSplat], steps: u32, bubbles: &Bubbles) {
        let scale = self.scale as f32;
        let moved = self.origin.map_or(Vec2::ZERO, |o| origin - o);
        self.origin = Some(origin);
        let mut u = FluidU {
            size: [self.size.0 as f32, self.size.1 as f32],
            scale,
            dt: 1.0,
            shift: (moved / scale).into(),
            buoyancy: self.settings.buoyancy,
            keep_dye: self.settings.keep_dye,
            keep_vel: self.settings.keep_velocity,
            splats: 0,
            wind: self.settings.wind.clamp(0.0, 1.0),
            liquid_push: self.settings.liquid_push.clamp(0.0, 1.0),
            splat: [[0.0; 4]; MAX_FLUID_SPLATS * 2],
            origin: origin.into(),
            bubble_count: bubbles.len() as u32,
            _pad2: 0,
            bubbles: bubbles.raw(),
        };
        let cells = |p: Vec2| (p - origin) / scale;
        for s in splats.iter().take(MAX_FLUID_SPLATS) {
            let i = u.splats as usize * 2;
            (u.splat[i], u.splat[i + 1]) = match *s {
                FluidSplat::Impulse { pos, velocity, radius } => {
                    let c = cells(pos);
                    ([c.x, c.y, radius / scale, 0.0], [velocity.x / scale, velocity.y / scale, 0.0, 0.0])
                }
                FluidSplat::Emit { pos, dye, radius } => {
                    let c = cells(pos);
                    ([c.x, c.y, radius / scale, 1.0], dye)
                }
                FluidSplat::Burst { pos, speed, radius } => {
                    let c = cells(pos);
                    ([c.x, c.y, radius / scale, 2.0], [speed / scale, 0.0, 0.0, 0.0])
                }
            };
            u.splats += 1;
        }
        gpu.queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(&u));
        let (mut v, mut d, mut pr) = (self.v, self.d, self.p);
        let (groups, div_group, terrain_group) = (&self.groups, &self.div_group, &self.terrain_group);
        let mut draw = |enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, pipe: &wgpu::RenderPipeline, group: usize, third: Option<&wgpu::BindGroup>| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: crate::gpu::pass_label("fluid"), color_attachments: &[color_attachment(target, None)], timestamp_writes: timer.pass(slot), ..Default::default() });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, &groups[group], &[]);
            if let Some(third) = third {
                pass.set_bind_group(2, third, &[]);
            }
            pass.draw(0..3, 0..1);
        };
        let at = |v: usize, d: usize, pr: usize| v + 2 * d + 4 * pr;
        if moved != Vec2::ZERO {
            draw(enc, &self.vel[1 - v].view, &p.shift_vel, at(v, d, pr), None);
            draw(enc, &self.dye[1 - d].view, &p.shift_dye, at(v, d, pr), None);
            (v, d) = (1 - v, 1 - d);
        }
        if u.splats > 0 {
            draw(enc, &self.vel[1 - v].view, &p.splat_vel, at(v, d, pr), None);
            draw(enc, &self.dye[1 - d].view, &p.splat_dye, at(v, d, pr), None);
            (v, d) = (1 - v, 1 - d);
        }
        for _ in 0..steps {
            // Both advections read the fields as they were.
            draw(enc, &self.vel[1 - v].view, &p.advect_vel, at(v, d, pr), Some(terrain_group));
            draw(enc, &self.dye[1 - d].view, &p.advect_dye, at(v, d, pr), Some(terrain_group));
            (v, d) = (1 - v, 1 - d);
            draw(enc, &self.div.view, &p.divergence, at(v, d, pr), None);
            for _ in 0..self.settings.iterations {
                draw(enc, &self.pressure[1 - pr].view, &p.jacobi, at(v, d, pr), Some(div_group));
                pr = 1 - pr;
            }
            draw(enc, &self.vel[1 - v].view, &p.project, at(v, d, pr), None);
            v = 1 - v;
        }
        (self.v, self.d, self.p) = (v, d, pr);
        // Where particles read the flow.
        let full = wgpu::Extent3d { width: self.size.0, height: self.size.1, depth_or_array_layers: 1 };
        enc.copy_texture_to_texture(self.vel[v].tex.as_image_copy(), self.vel_out.tex.as_image_copy(), full);
    }

    /// Internal pixels a cell: 1 or 2.
    pub(crate) fn scale(&self) -> u32 {
        self.scale
    }

    /// Grid dimensions in cells.
    #[cfg(feature = "save")]
    pub(crate) fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The internal image's origin at the last frame, if any.
    #[cfg(feature = "save")]
    pub(crate) fn origin(&self) -> Option<Vec2> {
        self.origin
    }

    /// The active `(velocity, dye, pressure)` ping-pong textures holding the current fluid fields.
    #[cfg(feature = "save")]
    pub(crate) fn active_textures(&self) -> (&wgpu::Texture, &wgpu::Texture, &wgpu::Texture) {
        (&self.vel[self.v].tex, &self.dye[self.d].tex, &self.pressure[self.p].tex)
    }

    /// Uploads tight-packed saved velocity, dye, and pressure texels into slot 0 (and `vel_out`),
    /// resetting ping-pong indices to 0 and restoring the camera origin.
    #[cfg(feature = "save")]
    pub(crate) fn restore_from_save(&mut self, gpu: &Gpu, origin: Option<Vec2>, vel_bytes: &[u8], dye_bytes: &[u8], pressure_bytes: &[u8]) {
        self.v = 0;
        self.d = 0;
        self.p = 0;
        self.origin = origin;
        let (w, h) = self.size;
        let write = |tex: &wgpu::Texture, bpp: u32, data: &[u8]| {
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        };
        write(&self.vel[0].tex, VEL_BYTES_PER_TEXEL, vel_bytes);
        write(&self.vel_out.tex, VEL_BYTES_PER_TEXEL, vel_bytes);
        write(&self.dye[0].tex, DYE_BYTES_PER_TEXEL, dye_bytes);
        write(&self.pressure[0].tex, PRESSURE_BYTES_PER_TEXEL, pressure_bytes);
    }

    /// Both dye ping-pong texture views, for GI emission and the buffer inspector.
    pub(crate) fn dye_views(&self) -> [&wgpu::TextureView; 2] {
        [&self.dye[0].view, &self.dye[1].view]
    }

    /// Which dye ping-pong slot holds the current field (`0` or `1`).
    pub(crate) fn dye_slot(&self) -> usize {
        self.d
    }

    /// Draws the dye over the lit image `target`, by the look.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(&self, gpu: &Gpu, p: &Pipes, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, slot: usize, globals: &wgpu::BindGroup, target: &wgpu::TextureView) {
        let l = self.settings.look;
        let c = |c: Color| [c.r, c.g, c.b, 1.0];
        let u = LookU { thin: c(l.thin), thick: c(l.thick), warm: c(l.warm), hot: c(l.hot), params: [l.opacity, l.glow, self.scale as f32, if l.lit { 1.0 } else { 0.0 }] };
        gpu.queue.write_buffer(&self.look_buf, 0, bytemuck::bytes_of(&u));
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: crate::gpu::pass_label("fluid draw"), color_attachments: &[color_attachment(target, None)], timestamp_writes: timer.pass(slot), ..Default::default() });
        pass.set_pipeline(&p.draw);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.draw_groups[self.d], &[]);
        pass.draw(0..3, 0..1);
    }

    /// Exact GPU memory in bytes of the fluid's simulation and velocity-out textures.
    pub(crate) fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.vel[0].tex)
            + tex_vram_bytes(&self.vel[1].tex)
            + tex_vram_bytes(&self.dye[0].tex)
            + tex_vram_bytes(&self.dye[1].tex)
            + tex_vram_bytes(&self.pressure[0].tex)
            + tex_vram_bytes(&self.pressure[1].tex)
            + tex_vram_bytes(&self.div.tex)
            + tex_vram_bytes(&self.vel_out.tex)
    }

    /// The grid as it is now, read back. Slow; for tests.
    pub(crate) fn read(&self, gpu: &Gpu) -> FluidState {
        let n = (self.size.0 * self.size.1) as usize;
        let vel = gpu.read_texture(&self.vel[self.v].tex, 8);
        let dye = gpu.read_texture(&self.dye[self.d].tex, 8);
        let s = self.scale as f32;
        let velocity = (0..n).map(|i| [f32_at(&vel, i * 8) * s, f32_at(&vel, i * 8 + 4) * s]).collect();
        let dye = (0..n).map(|i| std::array::from_fn(|k| f16_to_f32(u16::from_le_bytes([dye[i * 8 + k * 2], dye[i * 8 + k * 2 + 1]])))).collect();
        FluidState { size: self.size, scale: self.scale, dye, velocity }
    }
}

/// Lazy adapter for the 2D fluid solver (zero VRAM, zero layouts, and zero pipelines until first use).
#[cfg(feature = "gfx-fluid")]
pub(crate) struct FluidAdapter {
    fluid: Option<Fluid>,
    layouts: Option<Layouts>,
    pipes: Option<Pipes>,
    pending: Vec<FluidSplat>,
    last_frame: u64,
    flow: Option<Flow>,
    flows_made: u64,
    flow_uploads: u64,
}

#[cfg(feature = "gfx-fluid")]
impl FluidAdapter {
    pub(crate) fn new() -> FluidAdapter {
        FluidAdapter {
            fluid: None,
            layouts: None,
            pipes: None,
            pending: Vec::new(),
            last_frame: 0,
            flow: None,
            flows_made: 0,
            flow_uploads: 0,
        }
    }

    /// Uploads where the terrain's liquid went in the last tick (`MaterialEvents::flow`,
    /// `across` regions to a row), while the liquid is `moving` and once more when it stops.
    /// Made at the terrain's size the first time, and again when the size changes.
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    pub(crate) fn show_flow(&mut self, gpu: &Gpu, across: usize, flow: &[[i16; 4]], moving: bool) {
        let size = (across as u32, flow.len().checked_div(across).unwrap_or(0) as u32);
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        if self.flow.as_ref().is_none_or(|f| f.size != size) {
            self.flows_made += 1;
            self.flow = Some(Flow { tex: flow_tex(gpu, "fluid liquid flow", size.0, size.1), size, held: false, serial: self.flows_made });
        }
        let f = self.flow.as_mut().unwrap();
        if !moving && !f.held {
            return;
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &f.tex.tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(flow),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.0 * 8), rows_per_image: None },
            wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        );
        f.held = moving;
        self.flow_uploads += 1;
    }

    pub(crate) fn flow_uploads(&self) -> u64 {
        self.flow_uploads
    }

    pub(crate) fn push_pending(&mut self, active: bool, splat: FluidSplat) {
        if active && self.pending.len() < MAX_FLUID_SPLATS {
            self.pending.push(splat);
        }
    }

    pub(crate) fn drain_pending_into(&mut self, dst: &mut Vec<FluidSplat>) {
        if self.pending.is_empty() {
            return;
        }
        let room = dst.capacity() - dst.len();
        let n = self.pending.len().min(room);
        dst.extend(self.pending.drain(..n));
        self.pending.clear();
    }

    #[cfg(feature = "save")]
    pub(crate) fn clear_pending(&mut self) {
        self.pending.clear();
    }

    pub(crate) fn is_active(&self, settings: Option<FluidSettings>) -> bool {
        settings.is_some() && self.fluid.is_some()
    }

    pub(crate) fn scale(&self) -> u32 {
        self.fluid.as_ref().map_or(0, Fluid::scale)
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn last_frame(&self) -> u64 {
        self.last_frame
    }

    pub(crate) fn vel_view<'a>(&'a self, active: bool, standins: &'a Standins) -> &'a wgpu::TextureView {
        if active {
            self.fluid.as_ref().map_or(&standins.rg32f.view, |f| &f.vel_out.view)
        } else {
            &standins.rg32f.view
        }
    }

    pub(crate) fn dye_views<'a>(&'a self, active: bool, standins: &'a Standins) -> [&'a wgpu::TextureView; 2] {
        if active {
            self.fluid.as_ref().map_or([&standins.rgba16f.view, &standins.rgba16f.view], Fluid::dye_views)
        } else {
            [&standins.rgba16f.view, &standins.rgba16f.view]
        }
    }

    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn inspect_info(&self, frame_no: u64) -> (u32, u32) {
        match &self.fluid {
            Some(f) if self.last_frame == frame_no => (f.dye_slot() as u32 + 1, f.scale()),
            _ => (0, 1),
        }
    }

    pub(crate) fn gi_info(&self, settings: Option<FluidSettings>, frame_no: u64) -> Option<(usize, u32, FluidLook)> {
        match (settings, &self.fluid) {
            (Some(fs), Some(f)) if self.last_frame == frame_no => Some((f.dye_slot(), f.scale(), fs.look)),
            _ => None,
        }
    }

    #[cfg(feature = "save")]
    pub(crate) fn active_ref(&self, settings: Option<FluidSettings>) -> Option<&Fluid> {
        settings.and(self.fluid.as_ref())
    }

    pub(crate) fn read(&self, gpu: &Gpu, settings: Option<FluidSettings>) -> Option<FluidState> {
        settings.and(self.fluid.as_ref()).map(|f| f.read(gpu))
    }

    /// Runs the fluid step when `settings` is `Some`, lazily allocating grid textures, layouts,
    /// and the 10 fluid pipelines on first use. Returns `true` if grid textures were created/resized.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        slot: usize,
        globals: &wgpu::BindGroup,
        sdf_view: &wgpu::TextureView,
        light_view: &wgpu::TextureView,
        internal: (u32, u32),
        settings: Option<FluidSettings>,
        origin: Vec2,
        splats: &[FluidSplat],
        steps: u32,
        bubbles: &Bubbles,
        frame_no: u64,
        terrain: Option<MaterialBindings<'_>>,
        standins: &Standins,
    ) -> bool {
        let Some(settings) = settings else { return false };
        let mut recreated = false;
        let layouts = self.layouts.get_or_insert_with(|| Layouts::new(gpu));
        if self.fluid.as_ref().is_none_or(|f| !f.fits(&settings)) {
            self.fluid = Some(Fluid::new(gpu, layouts, sdf_view, light_view, internal, settings, standins));
            recreated = true;
        }
        if self.pipes.is_none() {
            let pipes = Build::attempt(gpu, shaders, |b| Pipes::build(b, globals_layout, layouts));
            self.pipes = Some(pipes.unwrap_or_else(|e| panic!("the fluid's shaders do not compile: {e}")));
        }
        let f = self.fluid.as_mut().unwrap();
        f.settings = settings;
        f.bind_terrain(gpu, layouts, standins, terrain, self.flow.as_ref());
        f.run(gpu, self.pipes.as_ref().unwrap(), enc, timer, slot, globals, origin, splats, steps, bubbles);
        self.last_frame = frame_no;
        recreated
    }

    /// Draws the fluid's dye over `target` if fluid is enabled and materialized.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &self,
        gpu: &Gpu,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        slot: usize,
        globals: &wgpu::BindGroup,
        target: &wgpu::TextureView,
        settings: Option<FluidSettings>,
    ) {
        if settings.is_some()
            && let Some(f) = &self.fluid
            && let Some(pipes) = &self.pipes
        {
            f.draw(gpu, pipes, enc, timer, slot, globals, target);
        }
    }

    /// Restores fluid grid state from a validated `FluidSave`, returning `true` if bindings must re-sync.
    #[cfg(feature = "save")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn restore_from_save(
        &mut self,
        gpu: &Gpu,
        sdf_view: &wgpu::TextureView,
        light_view: &wgpu::TextureView,
        internal: (u32, u32),
        save: Option<&super::gpu_save::FluidSave>,
        settings: Option<FluidSettings>,
        frame_no: u64,
        standins: &Standins,
    ) -> bool {
        match (save, settings) {
            (Some(fs), Some(settings)) => {
                let mut recreated = false;
                let layouts = self.layouts.get_or_insert_with(|| Layouts::new(gpu));
                if self.fluid.as_ref().is_none_or(|f| !f.fits(&settings) || f.size() != fs.size) {
                    self.fluid = Some(Fluid::new(gpu, layouts, sdf_view, light_view, internal, settings, standins));
                    recreated = true;
                }
                let f = self.fluid.as_mut().unwrap();
                f.settings = settings;
                f.restore_from_save(gpu, fs.origin.map(Vec2::from), &fs.vel_bytes, &fs.dye_bytes, &fs.pressure_bytes);
                self.last_frame = frame_no;
                recreated
            }
            _ => {
                self.fluid = None;
                self.last_frame = 0;
                true
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.pending.clear();
        self.fluid = None;
        self.flow = None;
        self.last_frame = 0;
    }
}

#[cfg(feature = "gfx-fluid")]
impl OptionalPass for FluidAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &RendererLayouts) -> Staged {
        stage(if self.pipes.is_some() {
            self.layouts.as_ref().map(|l| Pipes::build(b, &layouts.globals, l))
        } else {
            None
        })
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipes: Option<Pipes> = unstage(staged);
        if let Some(p) = pipes {
            self.pipes = Some(p);
        }
    }

    fn vram_bytes(&self) -> u64 {
        self.fluid.as_ref().map_or(0, Fluid::vram_bytes) + self.flow.as_ref().map_or(0, |f| tex_vram_bytes(&f.tex.tex))
    }

    fn pipeline_count(&self) -> usize {
        if self.pipes.is_some() { 10 } else { 0 }
    }
}

#[cfg(feature = "gfx-fluid")]
fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A half-precision float's value.
#[cfg(feature = "gfx-fluid")]
fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 => if frac == 0.0 { f32::INFINITY } else { f32::NAN },
        e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
    }
}
