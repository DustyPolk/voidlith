//! Multi-palette registry (`MAX_PALETTES = 8`), world-space analytic palette regions
//! (`MAX_PALETTE_REGIONS = 32`), and optional sprite palette masks (`MAX_PALETTE_MASKS = 1024`)
//! shared by `composite.wgsl` and `quantize.wgsl` (T4/T5).

use super::optional_pass::OptionalPass;
#[cfg(all(feature = "gfx-palette-regions", feature = "gfx-hot-reload"))]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(all(feature = "gfx-palette-regions", feature = "gfx-hot-reload"))]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-palette-regions")]
use super::engine_shaders::Build;
#[cfg(feature = "gfx-palette-regions")]
use super::engine_shaders::EngineShaders;
use super::gpu::{Gpu, Standins};
#[cfg(feature = "gfx-palette-regions")]
use super::gpu::{Tex, color_attachment, color_target, tex_vram_bytes};
use super::palette::Palette;
use super::timing::GpuTimer;
use voidlith_sim::color::Color;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use wgpu::TextureFormat as Fmt;

/// Maximum number of palettes loaded at once: slot 0 (`PaletteId::DEFAULT`) plus 7 alternate slots.
pub const MAX_PALETTES: usize = 8;

/// Maximum number of world-space analytic palette regions recorded in a single frame.
pub const MAX_PALETTE_REGIONS: usize = 32;

/// Maximum number of sprite palette masks recorded in a single frame (`Frame::palette_mask`).
pub const MAX_PALETTE_MASKS: usize = 1024;

/// Flag bits for `PaletteMaskInstance::flags` (matches `shaders/palette_mask.wgsl`).
pub(crate) const MASK_FLIP_X: u8 = 1;
pub(crate) const MASK_FLIP_Y: u8 = 2;
pub(crate) const MASK_TRANSFORM: u8 = 8;
pub(crate) const MASK_CLEAN_OVERRIDE: u8 = 16;
pub(crate) const MASK_CLEAN_ON: u8 = 32;

/// Byte size of one `Pal` entry (`count: vec4u` + `lab: array<vec4f, 256>`).
pub(crate) const PAL_LAB_SLOT_BYTES: usize = 16 + 256 * 16;

/// Total byte size of the 8-slot OKLab palette storage buffer (`32,896` B).
pub(crate) const PAL_LAB_TOTAL_BYTES: usize = MAX_PALETTES * PAL_LAB_SLOT_BYTES;

/// Total byte size of the 8-slot composite ramps storage buffer (`82,048` B).
pub(crate) const PAL_RAMPS_TOTAL_BYTES: usize = MAX_PALETTES * Palette::RAMP_UNIFORM_SIZE;

pub use voidlith_sim::types::PaletteId;

/// The two images that say, for each internal pixel, what the composite and the quantizer
/// do there: the game's palette masks (`Frame::palette_mask`) and the marks of Foresight's
/// film (`film::FilmAdapter`). Each is a stand-in until its first use.
#[derive(Copy, Clone)]
pub(crate) struct MaskViews<'a> {
    pub palette: &'a wgpu::TextureView,
    pub film: &'a wgpu::TextureView,
}

impl<'a> MaskViews<'a> {
    pub(crate) fn of(palette_mask: &'a PaletteMaskAdapter, film: &'a super::film::FilmAdapter, standins: &'a Standins) -> MaskViews<'a> {
        MaskViews { palette: palette_mask.view(standins), film: film.view(standins) }
    }
}

/// GPU record for one analytic palette region (48 bytes, matches `PaletteRegion` in `shaders/palette_regions.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct PaletteRegionRaw {
    /// Circle: `[cx, cy, radius, 0.0]`; rect: `[min_x, min_y, max_x, max_y]`.
    pub shape: [f32; 4],
    /// `[kind (0=circle, 1=rect), palette_id (0..7 or -1 for rim-only), feather_px, has_rim (0 or 1)]`.
    pub params: [f32; 4],
    /// Linear rim RGB + alpha.
    pub rim: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<PaletteRegionRaw>() == 48);

impl PaletteRegionRaw {
    /// Sentinel `palette_id` value meaning "keep existing palette, only draw rim".
    pub(crate) const KEEP_PALETTE: f32 = -1.0;

    pub(crate) fn circle(center: Vec2, radius: f32, palette: Option<PaletteId>) -> Self {
        Self {
            shape: [center.x, center.y, radius.max(0.0), 0.0],
            params: [0.0, palette.map_or(Self::KEEP_PALETTE, |id| id.0 as f32), 0.0, 0.0],
            rim: [0.0; 4],
        }
    }

    pub(crate) fn rect(min: Vec2, max: Vec2, palette: Option<PaletteId>) -> Self {
        let lo = min.min(max);
        let hi = min.max(max);
        Self {
            shape: [lo.x, lo.y, hi.x, hi.y],
            params: [1.0, palette.map_or(Self::KEEP_PALETTE, |id| id.0 as f32), 0.0, 0.0],
            rim: [0.0; 4],
        }
    }

    pub(crate) fn with_feather(mut self, px: f32) -> Self {
        self.params[2] = if px.is_finite() { px.max(0.0) } else { 0.0 };
        self
    }

    pub(crate) fn with_rim(mut self, color: Color) -> Self {
        self.params[3] = 1.0;
        self.rim = [color.r, color.g, color.b, 1.0];
        self
    }

    /// Converts a Time Bubble with visual metadata (`BubbleVisual`) into an analytic palette region,
    /// or `None` when it has neither a palette override nor a rim (or degenerate geometry).
    pub(crate) fn from_bubble(b: &voidlith_sim::bubbles::Bubble) -> Option<Self> {
        if b.visual.palette.is_none() && b.visual.rim.is_none() {
            return None;
        }
        let mut raw = match b.shape {
            voidlith_sim::bubbles::BubbleShape::Circle { center, radius } => {
                if !radius.is_finite() || radius <= 0.0 || !center.is_finite() {
                    return None;
                }
                Self::circle(center, radius, b.visual.palette)
            }
            voidlith_sim::bubbles::BubbleShape::Rect { min, max } => {
                if !min.is_finite() || !max.is_finite() || min.x == max.x || min.y == max.y {
                    return None;
                }
                Self::rect(min, max, b.visual.palette)
            }
        };
        if b.visual.feather > 0.0 {
            raw = raw.with_feather(b.visual.feather);
        }
        if let Some(rim) = b.visual.rim {
            raw = raw.with_rim(rim);
        }
        Some(raw)
    }
}

/// GPU vertex instance for one sprite palette mask (32 bytes, vertex step mode `Instance`).
/// Carries its own 2×2 transform matrix directly so no `FxEntry` slot is consumed.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct PaletteMaskInstance {
    pub pos: [f32; 2],
    pub transform: [f32; 4],
    pub sprite: u16,
    pub _pad0: u16,
    pub layer: u8,
    pub palette: u8,
    pub flags: u8,
    pub _pad1: u8,
}

const _: () = assert!(std::mem::size_of::<PaletteMaskInstance>() == 32);

#[cfg(feature = "gfx-palette-regions")]
pub(crate) const PALETTE_MASK_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4, 2 => Uint16x2, 3 => Uint8x4];

#[cfg(feature = "gfx-palette-regions")]
pub(crate) fn palette_mask_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PaletteMaskInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &PALETTE_MASK_ATTRS,
    }
}

/// Configures a sprite palette mask just recorded via `Frame::palette_mask`.
pub struct PaletteMaskBuilder<'a> {
    inst: Option<&'a mut PaletteMaskInstance>,
}

impl<'a> PaletteMaskBuilder<'a> {
    pub(crate) fn new(inst: Option<&'a mut PaletteMaskInstance>) -> Self {
        Self { inst }
    }

    /// Mirrors the mask sprite horizontally about its pivot.
    pub fn flip_x(mut self, on: bool) -> Self {
        if let Some(inst) = self.inst.as_deref_mut() {
            if on {
                inst.flags |= MASK_FLIP_X;
            } else {
                inst.flags &= !MASK_FLIP_X;
            }
        }
        self
    }

    /// Mirrors the mask sprite vertically about its pivot.
    pub fn flip_y(mut self, on: bool) -> Self {
        if let Some(inst) = self.inst.as_deref_mut() {
            if on {
                inst.flags |= MASK_FLIP_Y;
            } else {
                inst.flags &= !MASK_FLIP_Y;
            }
        }
        self
    }

    /// Sets the layer whose parallax the mask sprite follows.
    pub fn layer(mut self, layer: u8) -> Self {
        if let Some(inst) = self.inst.as_deref_mut() {
            inst.layer = layer;
        }
        self
    }

    /// Multiplies the mask sprite's 2×2 transform matrix by `[a b; c d]` about its pivot.
    pub fn transform(mut self, a: f32, b: f32, c: f32, d: f32) -> Self {
        if let Some(inst) = self.inst.as_deref_mut() {
            let [p, q, r, s] = inst.transform;
            inst.transform = [a * p + b * r, a * q + b * s, c * p + d * r, c * q + d * s];
            inst.flags |= MASK_TRANSFORM;
        }
        self
    }

    /// Rotates the mask sprite by `radians` clockwise on screen about its pivot.
    pub fn rotate(self, radians: f32) -> Self {
        let (s, c) = radians.sin_cos();
        self.transform(c, -s, s, c)
    }

    /// Scales the mask sprite by `(x, y)` about its pivot.
    pub fn scale(self, x: f32, y: f32) -> Self {
        self.transform(x, 0.0, 0.0, y)
    }

    /// Overrides `Settings::clean_rotation` for this transformed palette mask sprite.
    pub fn clean_rotation(mut self, enabled: bool) -> Self {
        if let Some(inst) = self.inst.as_deref_mut() {
            inst.flags |= MASK_CLEAN_OVERRIDE;
            if enabled {
                inst.flags |= MASK_CLEAN_ON;
            } else {
                inst.flags &= !MASK_CLEAN_ON;
            }
        }
        self
    }
}

/// Uniform buffer layout shared by `composite.wgsl` and `quantize.wgsl` (`@binding(6)`).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub(crate) struct PaletteRegionsUniform {
    /// `[region_count, mask_active, 0, 0]`.
    pub header: [u32; 4],
    pub regions: [PaletteRegionRaw; MAX_PALETTE_REGIONS],
}

const _: () = assert!(std::mem::size_of::<PaletteRegionsUniform>() == 16 + MAX_PALETTE_REGIONS * 48);

/// Configures an analytic palette region just recorded on a `Frame`
/// (`Frame::palette_circle`, `Frame::palette_rect`).
pub struct PaletteRegionBuilder<'a> {
    region: Option<&'a mut PaletteRegionRaw>,
}

impl<'a> PaletteRegionBuilder<'a> {
    pub(crate) fn new(region: Option<&'a mut PaletteRegionRaw>) -> Self {
        Self { region }
    }

    /// Adds a world-anchored 4×4 Bayer dithered transition band of `px` pixels outside the edge.
    /// `0.0` (the default) produces a crisp pixel boundary.
    pub fn feather(mut self, px: f32) -> Self {
        if let Some(r) = self.region.as_deref_mut() {
            r.params[2] = if px.is_finite() { px.max(0.0) } else { 0.0 };
        }
        self
    }

    /// Draws a 1 px world-aligned border highlight in `color` along the region perimeter.
    pub fn rim(mut self, color: Color) -> Self {
        if let Some(r) = self.region.as_deref_mut() {
            r.params[3] = 1.0;
            r.rim = [color.r, color.g, color.b, 1.0];
        }
        self
    }
}

#[cfg(not(feature = "gfx-palette-regions"))]
pub(crate) struct PaletteMaskAdapter;

#[cfg(not(feature = "gfx-palette-regions"))]
const _: () = assert!(std::mem::size_of::<PaletteMaskAdapter>() == 0);

#[cfg(not(feature = "gfx-palette-regions"))]
impl PaletteMaskAdapter {
    pub(crate) fn new(_internal: (u32, u32)) -> PaletteMaskAdapter {
        PaletteMaskAdapter
    }

    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.r8uint.view
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        _enc: &mut wgpu::CommandEncoder,
        _timer: &mut GpuTimer,
        _row: usize,
        _globals: &wgpu::BindGroup,
        _sprite_bg: &wgpu::BindGroup,
        _count: u32,
    ) {
    }
}

#[cfg(not(feature = "gfx-palette-regions"))]
impl OptionalPass for PaletteMaskAdapter {}

#[cfg(feature = "gfx-palette-regions")]
fn build_mask_pipe(b: &Build, sprite_pl: &wgpu::PipelineLayout) -> wgpu::RenderPipeline {
    let module = b.module("palette mask", &["palette_mask.wgsl"]);
    let mask_instances = [Some(palette_mask_instance_layout())];
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("palette mask"),
        layout: Some(sprite_pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &mask_instances },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[color_target(Fmt::R8Uint)] }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(feature = "gfx-palette-regions")]
struct PaletteMaskState {
    tex: Tex,
    mask_buf: wgpu::Buffer,
    pipe: wgpu::RenderPipeline,
}

/// Lazy adapter for Pass 6b sprite palette masks (`r8uint` target, vertex buffer, and pipeline).
/// Allocates zero VRAM and zero pipelines until the first frame with `Frame::palette_mask`.
#[cfg(feature = "gfx-palette-regions")]
pub(crate) struct PaletteMaskAdapter {
    internal: (u32, u32),
    state: Option<PaletteMaskState>,
}

#[cfg(feature = "gfx-palette-regions")]
impl PaletteMaskAdapter {
    pub(crate) fn new(internal: (u32, u32)) -> PaletteMaskAdapter {
        PaletteMaskAdapter { internal, state: None }
    }

    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        self.state.as_ref().map_or(&standins.r8uint.view, |s| &s.tex.view)
    }

    /// Lazily allocates the `r8uint` mask texture, instance buffer, and pipeline, then uploads `masks`.
    /// Returns `true` if the target texture was freshly allocated (so `composite` & `quantize` rebind).
    pub(crate) fn ensure_and_upload(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        sprite_pl: &wgpu::PipelineLayout,
        masks: &[PaletteMaskInstance],
    ) -> bool {
        let n = masks.len().min(MAX_PALETTE_MASKS);
        if n == 0 {
            return false;
        }
        let mut created = false;
        if self.state.is_none() {
            let (iw, ih) = self.internal;
            let tex = gpu.tex("palette mask", iw, ih, Fmt::R8Uint);
            let mask_buf = gpu.buffer("palette mask instances", (MAX_PALETTE_MASKS * std::mem::size_of::<PaletteMaskInstance>()) as u64, wgpu::BufferUsages::VERTEX);
            let pipe = Build::attempt(gpu, shaders, |b| build_mask_pipe(b, sprite_pl))
                .unwrap_or_else(|e| panic!("the palette mask shader does not compile: {e}"));
            self.state = Some(PaletteMaskState { tex, mask_buf, pipe });
            created = true;
        }
        let s = self.state.as_ref().unwrap();
        gpu.queue.write_buffer(&s.mask_buf, 0, bytemuck::cast_slice(&masks[..n]));
        created
    }

    /// Encodes the sprite palette-mask pass into the adapter's `r8uint` target.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        globals: &wgpu::BindGroup,
        sprite_bg: &wgpu::BindGroup,
        count: u32,
    ) {
        let Some(s) = &self.state else { return };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: crate::gpu::pass_label("palette mask"),
            color_attachments: &[color_attachment(&s.tex.view, Some(wgpu::Color::TRANSPARENT))],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(&s.pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, sprite_bg, &[]);
        pass.set_vertex_buffer(0, s.mask_buf.slice(..));
        pass.draw(0..4, 0..count);
    }
}

#[cfg(feature = "gfx-palette-regions")]
impl OptionalPass for PaletteMaskAdapter {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.state.as_ref().map(|_| build_mask_pipe(b, &layouts.sprite_pl)))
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

/// Owns the 8 palette slots and their persistent GPU resources (`pal_buf`, `256×8` `pal_tex`,
/// `ramps_buf`, and `regions_buf`).
///
/// Every slot update writes in-place via `write_buffer` / `write_texture` without recreating
/// textures or bind groups.
pub(crate) struct PaletteRegistry {
    slots: [Option<Palette>; MAX_PALETTES],
    /// Read-only storage buffer holding `array<Pal, 8>` (`32,896` B) for `quantize.wgsl`.
    pal_buf: wgpu::Buffer,
    /// `256 × 8` `Rgba8UnormSrgb` palette lookup texture (row `y = pid`) for `quantize.wgsl`.
    pal_tex: wgpu::Texture,
    pal_view: wgpu::TextureView,
    /// Read-only storage buffer holding `array<Ramps, 8>` (`82,048` B) for `composite.wgsl`.
    ramps_buf: wgpu::Buffer,
    /// Uniform buffer holding `PaletteRegionsUniform` (`1,552` B) for `composite.wgsl` and `quantize.wgsl`.
    regions_buf: wgpu::Buffer,
    /// Whether `regions_buf` currently holds nonzero `region_count` or `mask_active`.
    #[cfg(feature = "gfx-palette-regions")]
    regions_uploaded: bool,
}

impl PaletteRegistry {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let pal_buf = gpu.buffer("palette lab table", PAL_LAB_TOTAL_BYTES as u64, wgpu::BufferUsages::STORAGE);
        let pal_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("palettes"),
            size: wgpu::Extent3d { width: 256, height: MAX_PALETTES as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Fmt::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let pal_view = pal_tex.create_view(&Default::default());
        let ramps_buf = gpu.buffer("palette ramps table", PAL_RAMPS_TOTAL_BYTES as u64, wgpu::BufferUsages::STORAGE);
        let regions_buf = gpu.uniform_buffer("palette regions", std::mem::size_of::<PaletteRegionsUniform>() as u64);
        Self {
            slots: std::array::from_fn(|_| None),
            pal_buf,
            pal_tex,
            pal_view,
            ramps_buf,
            regions_buf,
            #[cfg(feature = "gfx-palette-regions")]
            regions_uploaded: false,
        }
    }

    pub(crate) fn pal_buf(&self) -> &wgpu::Buffer {
        &self.pal_buf
    }

    pub(crate) fn pal_view(&self) -> &wgpu::TextureView {
        &self.pal_view
    }

    pub(crate) fn ramps_buf(&self) -> &wgpu::Buffer {
        &self.ramps_buf
    }

    pub(crate) fn regions_buf(&self) -> &wgpu::Buffer {
        &self.regions_buf
    }

    pub(crate) fn default_palette(&self) -> Option<&Palette> {
        self.slots[0].as_ref()
    }

    pub(crate) fn get(&self, id: PaletteId) -> Option<&Palette> {
        self.slots.get(id.0 as usize).and_then(Option::as_ref)
    }

    pub(crate) fn any_palette(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    /// Sets slot 0 (`PaletteId::DEFAULT`) in-place.
    pub(crate) fn set_default(&mut self, gpu: &Gpu, palette: Option<Palette>) {
        self.write_slot(gpu, 0, palette.as_ref());
        self.slots[0] = palette;
    }

    /// Registers an alternate palette in the first free slot `1..MAX_PALETTES`.
    pub(crate) fn register(&mut self, gpu: &Gpu, palette: Palette) -> Result<PaletteId, String> {
        let Some(slot) = (1..MAX_PALETTES).find(|&i| self.slots[i].is_none()) else {
            return Err(format!("all {} alternate palette slots are in use (MAX_PALETTES = {MAX_PALETTES})", MAX_PALETTES - 1));
        };
        self.write_slot(gpu, slot, Some(&palette));
        self.slots[slot] = Some(palette);
        Ok(PaletteId(slot as u8))
    }

    /// Replaces or populates slot `id` (`0..MAX_PALETTES`) in-place.
    pub(crate) fn set_slot(&mut self, gpu: &Gpu, id: PaletteId, palette: Palette) -> Result<(), String> {
        let slot = id.0 as usize;
        if slot >= MAX_PALETTES {
            return Err(format!("invalid palette id {}: must be below MAX_PALETTES ({MAX_PALETTES})", id.0));
        }
        self.write_slot(gpu, slot, Some(&palette));
        self.slots[slot] = Some(palette);
        Ok(())
    }

    /// Frees an alternate palette slot (`1..MAX_PALETTES`). Returns `false` if the slot is
    /// `PaletteId::DEFAULT`, out of range, or already empty.
    pub(crate) fn remove(&mut self, gpu: &Gpu, id: PaletteId) -> bool {
        let slot = id.0 as usize;
        if slot == 0 || slot >= MAX_PALETTES || self.slots[slot].is_none() {
            return false;
        }
        self.write_slot(gpu, slot, None);
        self.slots[slot] = None;
        true
    }

    /// Writes lightning impact-frame flash palette indices into `count.y` of every active slot.
    /// Returns `1.0` for `Globals::params2.w` when an impact frame is active and at least one
    /// palette is loaded, or `0.0` otherwise.
    #[cfg_attr(not(feature = "sim-weather"), allow(dead_code))]
    pub(crate) fn prepare_impact(&self, gpu: &Gpu, impact: bool, impact_colours: Option<[Color; 4]>) -> f32 {
        if !impact {
            return 0.0;
        }
        let mut any = false;
        for (slot, pal) in self.slots.iter().enumerate() {
            if let Some(p) = pal {
                let offset = (slot * PAL_LAB_SLOT_BYTES + 4) as u64;
                gpu.queue.write_buffer(&self.pal_buf, offset, &p.flash_colours(impact_colours));
                any = true;
            }
        }
        if any { 1.0 } else { 0.0 }
    }

    /// Uploads this frame's analytic palette regions and `mask_active` flag to `regions_buf`.
    /// Skips GPU writes completely when unused across consecutive frames (Rule R9).
    #[cfg(feature = "gfx-palette-regions")]
    pub(crate) fn upload_regions(&mut self, gpu: &Gpu, regions: &[PaletteRegionRaw], mask_active: bool) {
        let count = regions.len().min(MAX_PALETTE_REGIONS);
        if count == 0 && !mask_active {
            if self.regions_uploaded {
                gpu.queue.write_buffer(&self.regions_buf, 0, bytemuck::cast_slice(&[0u32; 4]));
                self.regions_uploaded = false;
            }
            return;
        }
        let header = [count as u32, u32::from(mask_active), 0, 0];
        gpu.queue.write_buffer(&self.regions_buf, 0, bytemuck::cast_slice(&header));
        if count > 0 {
            gpu.queue.write_buffer(&self.regions_buf, 16, bytemuck::cast_slice(&regions[..count]));
        }
        self.regions_uploaded = true;
    }

    fn write_slot(&self, gpu: &Gpu, slot: usize, pal: Option<&Palette>) {
        let lab = pal.map_or_else(|| vec![0u8; PAL_LAB_SLOT_BYTES], Palette::lab_uniform);
        gpu.queue.write_buffer(&self.pal_buf, (slot * PAL_LAB_SLOT_BYTES) as u64, &lab);

        let texels = pal.map_or_else(|| vec![0u8; 256 * 4], Palette::texels);
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.pal_tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: slot as u32, z: 0 }, aspect: wgpu::TextureAspect::All },
            &texels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256 * 4), rows_per_image: None },
            wgpu::Extent3d { width: 256, height: 1, depth_or_array_layers: 1 },
        );

        let ramps = pal.map_or_else(|| vec![0u8; Palette::RAMP_UNIFORM_SIZE], Palette::ramp_uniform);
        gpu.queue.write_buffer(&self.ramps_buf, (slot * Palette::RAMP_UNIFORM_SIZE) as u64, &ramps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_region_raw_and_uniform_layout_sizes() {
        assert_eq!(std::mem::size_of::<PaletteRegionRaw>(), 48);
        assert_eq!(std::mem::size_of::<PaletteRegionsUniform>(), 16 + MAX_PALETTE_REGIONS * 48);
        assert_eq!(PAL_LAB_SLOT_BYTES, 4_112);
        assert_eq!(PAL_LAB_TOTAL_BYTES, 32_896);
        assert_eq!(PAL_RAMPS_TOTAL_BYTES, 82_048);
        assert_eq!(PaletteId::DEFAULT, PaletteId(0));
    }

    #[test]
    fn rect_normalizes_corners_and_builder_sets_feather_and_rim() {
        let mut raw = PaletteRegionRaw::rect(Vec2::new(30.0, 20.0), Vec2::new(10.0, 5.0), Some(PaletteId(3)));
        assert_eq!(raw.shape, [10.0, 5.0, 30.0, 20.0]);
        assert_eq!(raw.params, [1.0, 3.0, 0.0, 0.0]);
        PaletteRegionBuilder::new(Some(&mut raw)).feather(6.0).rim(Color::linear(0.25, 0.5, 1.0));
        assert_eq!(raw.params, [1.0, 3.0, 6.0, 1.0]);
        assert_eq!(raw.rim, [0.25, 0.5, 1.0, 1.0]);
        // Negative/NaN feather clamps to 0.
        PaletteRegionBuilder::new(Some(&mut raw)).feather(-3.0);
        assert_eq!(raw.params[2], 0.0);
        PaletteRegionBuilder::new(Some(&mut raw)).feather(f32::NAN);
        assert_eq!(raw.params[2], 0.0);
    }

    #[test]
    fn registry_slots_register_replace_remove_and_reuse() {
        let gpu = Gpu::headless().unwrap();
        let mut reg = PaletteRegistry::new(&gpu);
        assert!(!reg.any_palette());
        assert!(reg.default_palette().is_none());

        let pal = |hex: u32| Palette::from_hex(&[0x000000, hex]);
        let mut ids = Vec::new();
        for i in 1..MAX_PALETTES {
            let id = reg.register(&gpu, pal(0x111111 * i as u32)).unwrap();
            assert_eq!(id, PaletteId(i as u8));
            ids.push(id);
        }
        assert!(reg.any_palette());
        assert!(reg.default_palette().is_none());
        // 8th alternate registration fails cleanly.
        let err = reg.register(&gpu, pal(0xffffff)).unwrap_err();
        assert!(err.contains("7"), "error should mention slot limit: {err}");

        // DEFAULT cannot be removed; out-of-range returns false.
        assert!(!reg.remove(&gpu, PaletteId::DEFAULT));
        assert!(!reg.remove(&gpu, PaletteId(99)));
        assert!(reg.set_slot(&gpu, PaletteId(99), pal(0xffffff)).is_err());

        // Removing frees the slot for reuse.
        assert!(reg.remove(&gpu, ids[2]));
        assert!(!reg.remove(&gpu, ids[2]));
        assert!(reg.get(ids[2]).is_none());
        let reused = reg.register(&gpu, pal(0xabcdef)).unwrap();
        assert_eq!(reused, ids[2]);
        assert_eq!(reg.get(reused), Some(&pal(0xabcdef)));

        // Replacing an occupied slot in-place updates its palette.
        reg.set_slot(&gpu, reused, pal(0x123456)).unwrap();
        assert_eq!(reg.get(reused), Some(&pal(0x123456)));
    }
}
