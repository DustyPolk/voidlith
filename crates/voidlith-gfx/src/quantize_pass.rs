//! Palette quantization and stable-dither hold pass (SPEC.md sections 9.10, 9.11, 9.14, 15.5).
//!
//! Owns the transition wipe mask texture, built-in 64×64 void-and-cluster blue-noise texture,
//! custom dither texture, dither-hold uniform, ping-pong bind groups, and `TemporalState`. Palette
//! storage buffers, `256×8` palette texture, and region uniforms live in `PaletteRegistry` and
//! update in-place without rebuilding bind groups.

use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-hot-reload")]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(feature = "gfx-hot-reload")]
use super::pipelines::Layouts;
use super::Targets;
use super::engine_shaders::{Build, EngineShaders};
use super::gpu::{Gpu, Standins, Tex, color_attachment, color_target, fullscreen_pass, tex_vram_bytes};
use super::palette_regions::{MaskViews, PaletteRegistry};
use super::pipelines::Pipelines;
use super::temporal::TemporalState;
use super::timing::GpuTimer;
use glam::Vec2;
use std::sync::OnceLock;
use wgpu::TextureFormat as Fmt;

/// Ordered-dither pattern used by the palette quantizer (SPEC.md section 9.11).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum DitherPattern {
    /// 2×2 Bayer matrix: bold retro checkerboard dithering.
    Bayer2,
    /// 4×4 Bayer matrix (default): classic pixel-art ordered dither, zero extra texture loads.
    #[default]
    Bayer4,
    /// 8×8 Bayer matrix: finer tonal steps with a subtle ordered grid.
    Bayer8,
    /// Built-in deterministic tileable 64×64 void-and-cluster blue noise for organic gradients.
    BlueNoise,
    /// User-supplied greyscale threshold texture uploaded via `Renderer::set_dither_texture`.
    Custom,
}

impl DitherPattern {
    #[cfg(feature = "tuning")]
    pub(crate) const ALL: [DitherPattern; 5] = [DitherPattern::Bayer2, DitherPattern::Bayer4, DitherPattern::Bayer8, DitherPattern::BlueNoise, DitherPattern::Custom];

    #[cfg(feature = "tuning")]
    pub(crate) fn name(self) -> &'static str {
        match self {
            DitherPattern::Bayer2 => "bayer2",
            DitherPattern::Bayer4 => "bayer4",
            DitherPattern::Bayer8 => "bayer8",
            DitherPattern::BlueNoise => "blue_noise",
            DitherPattern::Custom => "custom",
        }
    }

    pub(crate) fn shader_id(self) -> f32 {
        match self {
            DitherPattern::Bayer4 => 0.0,
            DitherPattern::Bayer2 => 1.0,
            DitherPattern::Bayer8 => 2.0,
            DitherPattern::BlueNoise => 3.0,
            DitherPattern::Custom => 4.0,
        }
    }
}

/// Coordinate space that anchors the quantizer's dither pattern (SPEC.md section 9.11).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum DitherAnchor {
    /// Anchored to world pixel coordinates (default): dither stays locked to surfaces under camera pan.
    #[default]
    World,
    /// Anchored to virtual screen pixel coordinates: dither stays fixed to the display like film grain.
    Screen,
}

impl DitherAnchor {
    #[cfg(feature = "tuning")]
    pub(crate) const ALL: [DitherAnchor; 2] = [DitherAnchor::World, DitherAnchor::Screen];

    #[cfg(feature = "tuning")]
    pub(crate) fn name(self) -> &'static str {
        match self {
            DitherAnchor::World => "world",
            DitherAnchor::Screen => "screen",
        }
    }

    pub(crate) fn shader_id(self) -> f32 {
        match self {
            DitherAnchor::World => 0.0,
            DitherAnchor::Screen => 1.0,
        }
    }
}

const BLUE_NOISE_SIDE: usize = 64;
const BLUE_NOISE_PIXELS: usize = BLUE_NOISE_SIDE * BLUE_NOISE_SIDE;

/// Deterministic tileable 64×64 void-and-cluster blue-noise threshold table (`0..=255`, 16 of each).
/// Generated once per process in pure Rust with integer fixed-point Gaussian energy so there is
/// zero floating-point drift across incremental updates and zero external crate dependencies.
pub(crate) fn blue_noise_64() -> &'static [u8; BLUE_NOISE_PIXELS] {
    static TABLE: OnceLock<[u8; BLUE_NOISE_PIXELS]> = OnceLock::new();
    TABLE.get_or_init(generate_blue_noise_64)
}

fn generate_blue_noise_64() -> [u8; BLUE_NOISE_PIXELS] {
    const N: usize = BLUE_NOISE_SIDE;
    const M: usize = BLUE_NOISE_PIXELS;
    const R: usize = 6;
    const K: usize = 2 * R + 1;
    const M_INIT: usize = 410; // ~10% initial minority pixels

    // Precompute truncated toroidal Gaussian kernel (sigma = 1.5) in fixed-point integer units.
    let mut kernel = [[0i32; K]; K];
    let two_sigma2 = 2.0f64 * 1.5 * 1.5;
    for (ky, row) in kernel.iter_mut().enumerate() {
        let dy = ky as isize - R as isize;
        for (kx, cell) in row.iter_mut().enumerate() {
            let dx = kx as isize - R as isize;
            let d2 = (dx * dx + dy * dy) as f64;
            *cell = ((-d2 / two_sigma2).exp() * 1_000_000.0).round() as i32;
        }
    }

    let add_kernel = |energy: &mut [i32; M], idx: usize, sign: i32| {
        let cx = idx & (N - 1);
        let cy = idx >> 6;
        for (ky, row) in kernel.iter().enumerate() {
            let y = (cy + N + ky - R) & (N - 1);
            let base = y << 6;
            for (kx, &w) in row.iter().enumerate() {
                let x = (cx + N + kx - R) & (N - 1);
                energy[base | x] += sign * w;
            }
        }
    };

    let argmax_ones = |bits: &[u8; M], energy: &[i32; M]| -> usize {
        let mut best_idx = 0usize;
        let mut best_val = i32::MIN;
        for i in 0..M {
            if bits[i] != 0 && energy[i] > best_val {
                best_val = energy[i];
                best_idx = i;
            }
        }
        best_idx
    };

    let argmin_zeros = |bits: &[u8; M], energy: &[i32; M]| -> usize {
        let mut best_idx = 0usize;
        let mut best_val = i32::MAX;
        for i in 0..M {
            if bits[i] == 0 && energy[i] < best_val {
                best_val = energy[i];
                best_idx = i;
            }
        }
        best_idx
    };

    // Stage 0: deterministic initial minority set, then swap tightest cluster into largest void until converged.
    let mut proto_bits = [0u8; M];
    let mut proto_energy = [0i32; M];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut placed = 0usize;
    while placed < M_INIT {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let idx = (z as usize) & (M - 1);
        if proto_bits[idx] == 0 {
            proto_bits[idx] = 1;
            add_kernel(&mut proto_energy, idx, 1);
            placed += 1;
        }
    }

    for _ in 0..M {
        let cluster = argmax_ones(&proto_bits, &proto_energy);
        proto_bits[cluster] = 0;
        add_kernel(&mut proto_energy, cluster, -1);
        let void = argmin_zeros(&proto_bits, &proto_energy);
        if proto_energy[void] >= proto_energy[cluster] {
            proto_bits[cluster] = 1;
            add_kernel(&mut proto_energy, cluster, 1);
            break;
        }
        proto_bits[void] = 1;
        add_kernel(&mut proto_energy, void, 1);
    }

    let mut ranks = [0u16; M];

    // Phase 1: remove tightest cluster from prototype for ranks (M_INIT - 1) down to 0.
    let mut bits = proto_bits;
    let mut energy = proto_energy;
    for rank in (0..M_INIT).rev() {
        let cluster = argmax_ones(&bits, &energy);
        bits[cluster] = 0;
        add_kernel(&mut energy, cluster, -1);
        ranks[cluster] = rank as u16;
    }

    // Phases 2 & 3: insert into largest void for ranks M_INIT..M. Because the toroidal kernel has
    // constant row sum, argmin(energy over zeros) == argmax(inverted_energy over zeros) identically.
    bits = proto_bits;
    energy = proto_energy;
    for rank in M_INIT..M {
        let void = argmin_zeros(&bits, &energy);
        bits[void] = 1;
        add_kernel(&mut energy, void, 1);
        ranks[void] = rank as u16;
    }

    let mut out = [0u8; M];
    for i in 0..M {
        out[i] = (ranks[i] >> 4) as u8;
    }
    out
}

fn build_hold_pipe(b: &Build, globals: &wgpu::BindGroupLayout, quant: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    let module = b.module("quantize", &["film.wgsl", "palette_regions.wgsl", "quantize.wgsl"]);
    b.fullscreen("quantize held", &module, "fs_hold", &[globals, quant], &[color_target(Fmt::Rgba8UnormSrgb), color_target(Fmt::Rgba16Float)])
}

/// Palette quantization, transitions, and optional temporal dither-hold pass.
/// Lazily allocates `choices[2]`, the 64×64 void-and-cluster `blue_noise` texture, and the
/// `quant_hold` pipeline on first active use.
pub(crate) struct QuantizePass {
    /// `bgs[lit_idx][i]` reads `t.lit[lit_idx]` and `choices[i]` (or a 1×1 stand-in until `dither_hold > 0.0` is used).
    bgs: [[wgpu::BindGroup; 2]; 2],
    hold_buf: wgpu::Buffer,
    /// Stable dither: rgb = the target a pixel chose its palette colour for (OKLab), a = the choice + 1.
    choices: Option<[Tex; 2]>,
    /// Pipeline for `fs_hold`, compiled lazily when `dither_hold > 0.0 && any_palette`.
    quant_hold: Option<wgpu::RenderPipeline>,
    /// The image a mask wipe follows (`set_transition_mask`); one white pixel until set.
    wipe_mask: wgpu::TextureView,
    /// Built-in 64×64 tileable void-and-cluster blue-noise threshold texture, lazily generated on first `DitherPattern::BlueNoise`.
    blue_noise: Option<wgpu::TextureView>,
    /// User-supplied custom dither texture (`set_dither_texture`); 1×1 neutral stand-in until set.
    custom_dither: wgpu::TextureView,
    internal: (u32, u32),
    temporal: TemporalState,
    last_pattern: DitherPattern,
    last_anchor: DitherAnchor,
}

impl QuantizePass {
    pub(crate) fn new(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &PaletteRegistry,
        masks: MaskViews<'_>,
        standins: &Standins,
        internal: (u32, u32),
    ) -> QuantizePass {
        let hold_buf = gpu.uniform_buffer("dither hold", 16);
        let wipe_mask = Self::make_r8_texture(gpu, "transition mask", 1, 1, &[255]);
        let custom_dither = Self::make_r8_texture(gpu, "custom dither", 1, 1, &[128]);
        let bgs = Self::make_bgs(gpu, layout, t, registry, &hold_buf, None, &wipe_mask, masks, None, &custom_dither, standins);
        QuantizePass {
            bgs,
            hold_buf,
            choices: None,
            quant_hold: None,
            wipe_mask,
            blue_noise: None,
            custom_dither,
            internal,
            temporal: TemporalState::new(),
            last_pattern: DitherPattern::default(),
            last_anchor: DitherAnchor::default(),
        }
    }

    /// Invalidates carried dither-hold choices (called when any palette slot, dither pattern,
    /// dither anchor, or custom dither texture changes).
    pub(crate) fn invalidate_temporal(&mut self) {
        self.temporal.invalidate();
    }

    /// Rebinds quantize bind groups after `PaletteMaskAdapter` allocates its `r8uint` target.
    #[cfg(any(feature = "gfx-palette-regions", feature = "gfx-foresight"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebind_masks(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &PaletteRegistry,
        masks: MaskViews<'_>,
        standins: &Standins,
    ) {
        self.bgs = Self::make_bgs(
            gpu,
            layout,
            t,
            registry,
            &self.hold_buf,
            self.choices.as_ref(),
            &self.wipe_mask,
            masks,
            self.blue_noise.as_ref(),
            &self.custom_dither,
            standins,
        );
    }

    /// Sets the greyscale image a mask wipe (`Wipe::Mask`) follows from `w`x`h` RGBA pixels
    /// (red channel counts). Rebuilds the quantizer bind groups against the new mask texture.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_transition_mask(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &PaletteRegistry,
        masks: MaskViews<'_>,
        standins: &Standins,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), String> {
        let max = gpu.device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max || rgba.len() as u64 != w as u64 * h as u64 * 4 {
            return Err(format!("a transition mask of {w}x{h} needs {} bytes of RGBA, not {}, and sides from 1 to {max}", w as u64 * h as u64 * 4, rgba.len()));
        }
        let grey: Vec<u8> = rgba.chunks_exact(4).map(|p| p[0]).collect();
        self.wipe_mask = Self::make_r8_texture(gpu, "transition mask", w, h, &grey);
        self.bgs = Self::make_bgs(
            gpu,
            layout,
            t,
            registry,
            &self.hold_buf,
            self.choices.as_ref(),
            &self.wipe_mask,
            masks,
            self.blue_noise.as_ref(),
            &self.custom_dither,
            standins,
        );
        Ok(())
    }

    /// Sets the custom ordered-dither threshold texture used by `DitherPattern::Custom` from
    /// `w`×`h` RGBA pixels (red channel counts). Rebuilds only the quantizer bind groups and
    /// invalidates temporal dither-hold memory.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_dither_texture(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &PaletteRegistry,
        masks: MaskViews<'_>,
        standins: &Standins,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), String> {
        let max = gpu.device.limits().max_texture_dimension_2d;
        if w == 0 || h == 0 || w > max || h > max || rgba.len() as u64 != w as u64 * h as u64 * 4 {
            return Err(format!("a dither texture of {w}x{h} needs {} bytes of RGBA, not {}, and sides from 1 to {max}", w as u64 * h as u64 * 4, rgba.len()));
        }
        let grey: Vec<u8> = rgba.chunks_exact(4).map(|p| p[0]).collect();
        self.custom_dither = Self::make_r8_texture(gpu, "custom dither", w, h, &grey);
        self.bgs = Self::make_bgs(
            gpu,
            layout,
            t,
            registry,
            &self.hold_buf,
            self.choices.as_ref(),
            &self.wipe_mask,
            masks,
            self.blue_noise.as_ref(),
            &self.custom_dither,
            standins,
        );
        self.temporal.invalidate();
        Ok(())
    }

    /// Bind group reading `t.lit[lit_idx]` for the plain (non-held) quantize pass, used by
    /// `Renderer::read_final` to materialize `t.final_` on demand when Pass 12 was bypassed.
    pub(crate) fn plain_bg(&self, lit_idx: usize) -> &wgpu::BindGroup {
        &self.bgs[lit_idx][0]
    }

    /// Encodes either the stable-dither held quantizer (when `dither_hold > 0.0` and any palette is
    /// loaded) or the plain quantizer from `t.lit[lit_idx]` into `t.final_`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        gpu: &Gpu,
        shaders: &EngineShaders,
        globals_layout: &wgpu::BindGroupLayout,
        quant_layout: &wgpu::BindGroupLayout,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipes: &Pipelines,
        globals: &wgpu::BindGroup,
        t: &Targets,
        lit_idx: usize,
        registry: &PaletteRegistry,
        masks: MaskViews<'_>,
        standins: &Standins,
        dither_hold: f32,
        dither_pattern: DitherPattern,
        dither_anchor: DitherAnchor,
        any_palette: bool,
        origin: Vec2,
        frame_no: u64,
    ) {
        if dither_pattern != self.last_pattern || dither_anchor != self.last_anchor {
            self.temporal.invalidate();
            self.last_pattern = dither_pattern;
            self.last_anchor = dither_anchor;
        }
        let mut need_rebind = false;
        if dither_pattern == DitherPattern::BlueNoise && any_palette && self.blue_noise.is_none() {
            self.blue_noise = Some(Self::make_r8_texture(gpu, "blue noise dither", BLUE_NOISE_SIDE as u32, BLUE_NOISE_SIDE as u32, blue_noise_64()));
            need_rebind = true;
        }
        let held = dither_hold > 0.0 && any_palette;
        if held && self.choices.is_none() {
            let (iw, ih) = self.internal;
            self.choices = Some([gpu.tex("choices a", iw, ih, Fmt::Rgba16Float), gpu.tex("choices b", iw, ih, Fmt::Rgba16Float)]);
            need_rebind = true;
        }
        if need_rebind {
            self.bgs = Self::make_bgs(
                gpu,
                quant_layout,
                t,
                registry,
                &self.hold_buf,
                self.choices.as_ref(),
                &self.wipe_mask,
                masks,
                self.blue_noise.as_ref(),
                &self.custom_dither,
                standins,
            );
        }
        if held {
            if self.quant_hold.is_none() {
                self.quant_hold = Some(
                    Build::attempt(gpu, shaders, |b| build_hold_pipe(b, globals_layout, quant_layout))
                        .unwrap_or_else(|e| panic!("the quantize held shader does not compile: {e}")),
                );
            }
            let choices = self.choices.as_ref().unwrap();
            let quant_hold = self.quant_hold.as_ref().unwrap();
            // The quantizer with a memory: it also writes what each pixel chose, for the next frame to keep.
            let temporal_origin = match dither_anchor {
                DitherAnchor::World => origin,
                DitherAnchor::Screen => Vec2::ZERO,
            };
            let step = self.temporal.step(frame_no, temporal_origin, self.internal);
            let u = [step.shift.x, step.shift.y, dither_hold, if step.carried { 1.0 } else { 0.0 }];
            gpu.queue.write_buffer(&self.hold_buf, 0, bytemuck::cast_slice(&u));
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("quantize held"),
                color_attachments: &[
                    color_attachment(&t.final_.view, Some(wgpu::Color::BLACK)),
                    color_attachment(&choices[step.write].view, Some(wgpu::Color::TRANSPARENT)),
                ],
                timestamp_writes: timer.pass(row),
                ..Default::default()
            });
            pass.set_pipeline(quant_hold);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, &self.bgs[lit_idx][step.read], &[]);
            pass.draw(0..3, 0..1);
        } else {
            fullscreen_pass(enc, "quantize", timer.pass(row), &t.final_.view, &pipes.quant, globals, &self.bgs[lit_idx][0]);
        }
    }

    /// A one-channel texture of `w` by `h` grey levels (`R8Unorm`).
    fn make_r8_texture(gpu: &Gpu, label: &str, w: u32, h: u32, grey: &[u8]) -> wgpu::TextureView {
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Fmt::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            grey,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: None },
            size,
        );
        tex.create_view(&Default::default())
    }

    #[allow(clippy::too_many_arguments)]
    fn make_bgs(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &PaletteRegistry,
        hold: &wgpu::Buffer,
        choices: Option<&[Tex; 2]>,
        wipe_mask: &wgpu::TextureView,
        masks: MaskViews<'_>,
        blue_noise: Option<&wgpu::TextureView>,
        custom_dither: &wgpu::TextureView,
        standins: &Standins,
    ) -> [[wgpu::BindGroup; 2]; 2] {
        let bn = blue_noise.unwrap_or(&standins.r8unorm.view);
        [0, 1].map(|lit| {
            [0, 1].map(|i| {
                let choice_view = choices.map_or(&standins.rgba16f.view, |c| &c[i].view);
                gpu.bind(
                    "quantize",
                    layout,
                    &[
                        wgpu::BindingResource::TextureView(&t.lit[lit].view),
                        registry.pal_buf().as_entire_binding(),
                        wgpu::BindingResource::TextureView(registry.pal_view()),
                        hold.as_entire_binding(),
                        wgpu::BindingResource::TextureView(choice_view),
                        wgpu::BindingResource::TextureView(wipe_mask),
                        registry.regions_buf().as_entire_binding(),
                        wgpu::BindingResource::TextureView(masks.palette),
                        wgpu::BindingResource::TextureView(bn),
                        wgpu::BindingResource::TextureView(custom_dither),
                        wgpu::BindingResource::TextureView(masks.film),
                    ],
                )
            })
        })
    }
}

impl OptionalPass for QuantizePass {
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.quant_hold.as_ref().map(|_| build_hold_pipe(b, &layouts.globals, &layouts.quant)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        let pipe: Option<wgpu::RenderPipeline> = unstage(staged);
        if let Some(p) = pipe {
            self.quant_hold = Some(p);
        }
    }

    fn vram_bytes(&self) -> u64 {
        let choices = self.choices.as_ref().map_or(0, |c| tex_vram_bytes(&c[0].tex) + tex_vram_bytes(&c[1].tex));
        let bn = if self.blue_noise.is_some() { (BLUE_NOISE_SIDE * BLUE_NOISE_SIDE) as u64 } else { 0 };
        choices + bn
    }

    fn pipeline_count(&self) -> usize {
        usize::from(self.quant_hold.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blue_noise_64_is_deterministic_uniform_and_toroidally_well_spaced() {
        let a = generate_blue_noise_64();
        let b = *blue_noise_64();
        assert_eq!(a, b, "blue-noise generation must be deterministic");

        // Every threshold byte 0..=255 must appear exactly 16 times (4096 / 256).
        let mut counts = [0u32; 256];
        for &v in &a {
            counts[v as usize] += 1;
        }
        assert!(counts.iter().all(|&c| c == 16), "expected uniform histogram of 16 per level");

        // Low-threshold minority pixels (byte < 16 -> top 6.25%, 256 pixels) must be toroidally
        // well-spaced: average nearest-neighbor toroidal distance should be well above white noise (~2.0 px).
        let low: Vec<(isize, isize)> = a
            .iter()
            .enumerate()
            .filter(|&(_, &v)| v < 16)
            .map(|(i, _)| ((i & 63) as isize, (i >> 6) as isize))
            .collect();
        assert_eq!(low.len(), 256);

        let mut min_dist2 = isize::MAX;
        let mut sum_dist = 0.0f64;
        for (idx, &(x0, y0)) in low.iter().enumerate() {
            let mut nearest2 = isize::MAX;
            for (j, &(x1, y1)) in low.iter().enumerate() {
                if idx == j {
                    continue;
                }
                let mut dx = (x1 - x0).abs();
                let mut dy = (y1 - y0).abs();
                if dx > 32 {
                    dx = 64 - dx;
                }
                if dy > 32 {
                    dy = 64 - dy;
                }
                let d2 = dx * dx + dy * dy;
                if d2 < nearest2 {
                    nearest2 = d2;
                }
            }
            min_dist2 = min_dist2.min(nearest2);
            sum_dist += (nearest2 as f64).sqrt();
        }
        let mean_nn = sum_dist / low.len() as f64;
        assert!(min_dist2 >= 4, "blue-noise minority pixels must not clump adjacent (min_dist2={min_dist2})");
        assert!(mean_nn > 3.0, "expected strong toroidal separation for 6.25% blue noise, got mean_nn={mean_nn:.2}");
    }
}
