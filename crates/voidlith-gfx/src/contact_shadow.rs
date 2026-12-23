//! Depth-tested, sky-clipped Contact Shadow rendering pass.
//!
//! Preallocates fixed-capacity CPU staging and GPU storage buffers for up to
//! `MAX_CONTACT_SHADOWS` (`256`) Contact Shadows per frame, ensuring zero per-frame heap
//! allocations (R4) and zero GPU object churn (R6). Runs in low-res HDR (`lit[0]`) right
//! after composite/trails with multiplicative darkening, discarding empty sky (`depth >= 1`)
//! and nearer occluders, and skips completely at zero GPU cost when empty (R9).

use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-hot-reload")]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(feature = "gfx-hot-reload")]
use super::pipelines::Layouts;
use super::Targets;
use super::atlas::{Atlas, Sprite};
use super::engine_shaders::{Build, EngineShaders};
use super::frame::{FLIP_X, FLIP_Y, FxEntry, SpriteInstance, TRANSFORM};
use super::gpu::{Gpu, bgl_storage, color_attachment, layer_depth};
use super::timing::GpuTimer;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use wgpu::ShaderStages as Stage;
use wgpu::TextureFormat as Fmt;

/// Maximum number of Contact Shadows rendered in a single frame (standalone + sprite-attached).
/// Excess Contact Shadows beyond this capacity are dropped cleanly and counted in `Renderer::dropped()`.
pub const MAX_CONTACT_SHADOWS: usize = 256;

/// Bit in `SpriteBuilder::full` tracking that contact-shadow overflow was already counted.
pub(crate) const FULL_CONTACT_SHADOW: u8 = 4;

/// Default darkening strength (`0.0..=1.0`).
const DEFAULT_STRENGTH: f32 = 0.45;
/// Default edge softness (`0.0..=1.0`).
const DEFAULT_SOFTNESS: f32 = 0.5;

#[inline]
fn finite_clamp01(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { fallback }
}

/// GPU record for one Contact Shadow (32 bytes, matches `ContactShadow` in `shaders/contact_shadow.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct ContactShadowRaw {
    /// `[pos.x, pos.y, radius.x, radius.y]` in world pixels.
    pub pos_rad: [f32; 4],
    /// `[strength (0..=1), softness (0..=1), layer_depth, 0.0]`.
    pub params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ContactShadowRaw>() == 32);

impl ContactShadowRaw {
    pub(crate) fn new(pos: Vec2, radius: Vec2, strength: f32, softness: f32, layer: u8) -> Self {
        Self::with_depth(pos, radius, strength, softness, layer_depth(layer))
    }

    pub(crate) fn with_depth(pos: Vec2, radius: Vec2, strength: f32, softness: f32, depth: f32) -> Self {
        ContactShadowRaw {
            pos_rad: [pos.x, pos.y, radius.x, radius.y],
            params: [strength, softness, depth, 0.0],
        }
    }
}

/// A sprite marked for an automatic foot-anchored Contact Shadow (`SpriteBuilder::contact_shadow`).
#[derive(Copy, Clone, Debug)]
pub(crate) struct ContactShadowMark {
    pub index: u32,
    pub strength: f32,
}

/// Preallocated per-frame CPU staging buffer for Contact Shadows (standalone + sprite-attached).
pub(crate) struct ContactShadowBatch {
    pub shadows: Vec<ContactShadowRaw>,
    pub marks: Vec<ContactShadowMark>,
}

impl ContactShadowBatch {
    pub(crate) fn new() -> Self {
        ContactShadowBatch {
            shadows: Vec::with_capacity(MAX_CONTACT_SHADOWS),
            marks: Vec::with_capacity(MAX_CONTACT_SHADOWS),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.shadows.clear();
        self.marks.clear();
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.shadows.len() + self.marks.len()
    }

    pub(crate) fn fits_with_one_to_spare(&self, marks: usize) -> bool {
        self.len() + marks < MAX_CONTACT_SHADOWS
    }

    #[inline]
    pub(crate) fn resolved(&self) -> &[ContactShadowRaw] {
        &self.shadows
    }

    /// Records a standalone Contact Shadow in place and returns a fluent `ContactShadowBuilder`
    /// mutating it with zero allocation. Invalid (non-finite or non-positive) inputs return a
    /// no-op builder; capacity overflow beyond `MAX_CONTACT_SHADOWS` increments `dropped`.
    pub(crate) fn push(&mut self, pos: Vec2, radius: Vec2, dropped: &mut u32) -> ContactShadowBuilder<'_> {
        if !pos.is_finite() || !radius.is_finite() || radius.x <= 0.0 || radius.y <= 0.0 {
            return ContactShadowBuilder { entry: None };
        }
        if self.len() >= MAX_CONTACT_SHADOWS {
            *dropped += 1;
            return ContactShadowBuilder { entry: None };
        }
        self.shadows.push(ContactShadowRaw::new(pos, radius, DEFAULT_STRENGTH, DEFAULT_SOFTNESS, 0));
        ContactShadowBuilder { entry: self.shadows.last_mut() }
    }

    /// Records a sprite-attached Contact Shadow mark (`SpriteBuilder::contact_shadow`) resolved
    /// during rendering so chained `.layer()`, `.flip_x()`, `.scale()`, and `.crop()` take effect.
    pub(crate) fn mark_sprite(&mut self, index: u32, strength: f32, dropped: &mut u32, full: &mut u8) {
        if !strength.is_finite() || strength <= 0.0 {
            if self.marks.last().is_some_and(|m| m.index == index) {
                self.marks.pop();
            }
            return;
        }
        let s = strength.clamp(0.0, 1.0);
        if let Some(last) = self.marks.last_mut().filter(|m| m.index == index) {
            last.strength = s;
        } else if self.len() < MAX_CONTACT_SHADOWS {
            self.marks.push(ContactShadowMark { index, strength: s });
        } else if *full & FULL_CONTACT_SHADOW == 0 {
            *dropped += 1;
            *full |= FULL_CONTACT_SHADOW;
        }
    }

    /// Resolves deferred sprite-attached Contact Shadow marks into `self.shadows` using each
    /// sprite's final instance fields, `FxEntry`, atlas extent/pivot, and layer parallax.
    /// Must run before `TranslucentPass::prepare` and `Materials::prepare` zero sprite opacities.
    pub(crate) fn resolve(&mut self, sprites: &[SpriteInstance], fx_table: &[FxEntry], atlas: &Atlas, layers: &[[f32; 4]], origin: Vec2) {
        for i in 0..self.marks.len() {
            if self.shadows.len() >= MAX_CONTACT_SHADOWS {
                break;
            }
            let mark = self.marks[i];
            let Some(inst) = sprites.get(mark.index as usize) else {
                continue;
            };
            if inst.opacity == 0 {
                continue;
            }
            let Some(((raw_w, raw_h), (raw_px, raw_py))) = atlas.extent(Sprite(inst.sprite)) else {
                continue;
            };
            let fx = fx_table.get(inst.fx as usize).copied().unwrap_or(FxEntry::IDENTITY);
            let mut w = raw_w as f32;
            let mut h = raw_h as f32;
            if fx.crop[0] > 0.0 {
                w = w.min(fx.crop[0]);
            }
            if fx.crop[1] > 0.0 {
                h = h.min(fx.crop[1]);
            }
            let mut pivot_x = raw_px as f32;
            let mut pivot_y = raw_py as f32;
            if inst.flags & FLIP_X != 0 {
                pivot_x = w - pivot_x;
            }
            if inst.flags & FLIP_Y != 0 {
                pivot_y = h - pivot_y;
            }
            let lay = layers[inst.layer as usize];
            let at = Vec2::new((inst.pos[0] + 0.5).floor(), (inst.pos[1] + 0.5).floor()) - Vec2::new((origin.x * lay[0] + 0.5).floor(), (origin.y * lay[1] + 0.5).floor());

            let (foot_screen, rw, rh) = if inst.flags & TRANSFORM != 0 {
                let [m0, m1, m2, m3] = fx.transform;
                let a = Vec2::new(-pivot_x, -pivot_y);
                let b = Vec2::new(w - pivot_x, h - pivot_y);
                let c0 = Vec2::new(m0 * a.x + m1 * a.y, m2 * a.x + m3 * a.y);
                let c1 = Vec2::new(m0 * b.x + m1 * a.y, m2 * b.x + m3 * a.y);
                let c2 = Vec2::new(m0 * a.x + m1 * b.y, m2 * a.x + m3 * b.y);
                let c3 = Vec2::new(m0 * b.x + m1 * b.y, m2 * b.x + m3 * b.y);
                let lo = c0.min(c1).min(c2).min(c3);
                let hi = c0.max(c1).max(c2).max(c3);
                (at + Vec2::new((lo.x + hi.x) * 0.5, hi.y), (hi.x - lo.x).max(1.0), (hi.y - lo.y).max(1.0))
            } else {
                let top_left = at - Vec2::new(pivot_x, pivot_y);
                (top_left + Vec2::new(w * 0.5, h), w, h)
            };

            let world_pos = foot_screen + origin;
            let rx = (rw * 0.42).max(1.0);
            let ry = (rh * 0.16).clamp(1.5, 6.0);
            let shadow_depth = if inst.layer > 0 {
                layer_depth(inst.layer - 1)
            } else {
                // Keep layer-0 sprite shadows strictly behind layer 0 so the sprite never self-shadows
                // while staying below the 1.0 empty-sky cutoff.
                layer_depth(0) + 0.0002
            };
            self.shadows.push(ContactShadowRaw::with_depth(world_pos, Vec2::new(rx, ry), mark.strength, DEFAULT_SOFTNESS, shadow_depth));
        }
        self.marks.clear();
    }
}

/// Fluent builder returned by `Frame::contact_shadow`, mutating the recorded Contact Shadow
/// in place with zero heap allocation.
pub struct ContactShadowBuilder<'a> {
    entry: Option<&'a mut ContactShadowRaw>,
}

impl<'a> ContactShadowBuilder<'a> {
    /// Sets peak darkening strength (`0.0..=1.0`, default `0.45`).
    pub fn strength(mut self, strength: f32) -> Self {
        if let Some(e) = self.entry.as_deref_mut() {
            e.params[0] = finite_clamp01(strength, DEFAULT_STRENGTH);
        }
        self
    }

    /// Sets elliptical edge softness (`0.0..=1.0`, default `0.5`). `0.0` gives a crisp pixel ellipse.
    pub fn softness(mut self, softness: f32) -> Self {
        if let Some(e) = self.entry.as_deref_mut() {
            e.params[1] = finite_clamp01(softness, DEFAULT_SOFTNESS);
        }
        self
    }

    /// Sets the depth layer for occlusion ordering (`0..=255`, default `0`).
    /// Surfaces on this layer or lower are darkened; sprites on higher layers occlude the shadow.
    pub fn layer(mut self, layer: u8) -> Self {
        if let Some(e) = self.entry.as_deref_mut() {
            e.params[2] = layer_depth(layer);
        }
        self
    }
}

pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    let depth_tex = wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: Stage::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    gpu.layout("contact shadow", &[depth_tex, bgl_storage(1, Stage::VERTEX_FRAGMENT, true)])
}

fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, cs_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let pl = b.gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("contact shadow"),
        bind_group_layouts: &[Some(globals), Some(cs_layout)],
        immediate_size: 0,
    });
    let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    let blend = [Some(wgpu::ColorTargetState {
        format: Fmt::Rgba16Float,
        blend: Some(wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
            alpha: keep,
        }),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    let module = b.module("contact shadow", &["contact_shadow.wgsl"]);
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("contact shadows"),
        layout: Some(&pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &blend }),
        multiview_mask: None,
        cache: None,
    })
}

struct ContactShadowState {
    #[cfg(feature = "gfx-hot-reload")]
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: ContactShadowPass,
}

/// Lazy adapter for depth-tested, sky-clipped Contact Shadows (zero buffers and zero pipelines until first use).
pub(crate) struct ContactShadowAdapter {
    state: Option<ContactShadowState>,
}

impl ContactShadowAdapter {
    pub(crate) fn new() -> ContactShadowAdapter {
        ContactShadowAdapter { state: None }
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
        shadows: &[ContactShadowRaw],
    ) {
        if shadows.is_empty() {
            return;
        }
        if self.state.is_none() {
            let cs_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &cs_layout))
                .unwrap_or_else(|e| panic!("the contact shadow shader does not compile: {e}"));
            let pass = ContactShadowPass::new(gpu, &cs_layout, t);
            self.state = Some(ContactShadowState {
                #[cfg(feature = "gfx-hot-reload")]
                layout: cs_layout,
                pipe,
                pass,
            });
        }
        let s = self.state.as_ref().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, shadows);
    }
}

impl OptionalPass for ContactShadowAdapter {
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

/// GPU storage buffer and bind group for the Contact Shadow rendering pass.
struct ContactShadowPass {
    buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
}

impl ContactShadowPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets) -> ContactShadowPass {
        let buf = gpu.buffer("contact shadows", (MAX_CONTACT_SHADOWS * std::mem::size_of::<ContactShadowRaw>()) as u64, wgpu::BufferUsages::STORAGE);
        let bg = gpu.bind("contact shadow", layout, &[wgpu::BindingResource::TextureView(&t.depth.view), buf.as_entire_binding()]);
        ContactShadowPass { buf, bg }
    }

    /// Uploads active Contact Shadows and blends them multiplicatively onto `t.lit[0]` (`LoadOp::Load`).
    /// Skips upload and render pass completely when `shadows` is empty (Rule R9).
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
        shadows: &[ContactShadowRaw],
    ) {
        let count = shadows.len().min(MAX_CONTACT_SHADOWS);
        if count == 0 {
            return;
        }
        gpu.queue.write_buffer(&self.buf, 0, bytemuck::cast_slice(&shadows[..count]));

        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("contact shadows"),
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
