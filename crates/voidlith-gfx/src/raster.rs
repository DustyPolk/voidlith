//! Per-row raster effects pass and presets (SPEC.md section 9.9).
//!
//! Preallocates a fixed-capacity GPU storage buffer (`MAX_INTERNAL_SIZE` = 2048 rows)
//! and matching CPU staging slice so frame recording performs zero heap allocations (R4)
//! and zero GPU object churn (R6). Runs in low-res HDR (`lit`) after distortion and before
//! `Stage::BeforeQuantize` custom passes and Pass 12 `quantize`, snapping all output to the
//! active palette(s) (R2). Skipped completely at zero GPU cost when no raster effects are
//! recorded in the frame (R9).

use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-hot-reload")]
use super::optional_pass::{Staged, stage, unstage};
#[cfg(feature = "gfx-hot-reload")]
use super::pipelines::Layouts;
use super::engine_shaders::{Build, EngineShaders};
use super::gpu::{Gpu, bgl_storage, bgl_tex, color_target, fullscreen_pass};
use super::timing::GpuTimer;
use super::{MAX_INTERNAL_SIZE, Targets};
use voidlith_sim::color::Color;
use bytemuck::{Pod, Zeroable};
use std::f32::consts::TAU;
use wgpu::ShaderStages as Stage;
use wgpu::TextureFormat as Fmt;

/// Sentinel value for `RasterRow::src_y` meaning "read from the row's own Y coordinate".
pub const RASTER_ROW_IDENTITY_Y: f32 = -1.0;

/// Built-in composable raster presets recorded with `Frame::raster` (SPEC 9.9).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RasterPreset {
    /// Sinusoidal horizontal row displacement: `amplitude * sin(2π * (vy / wavelength + time * speed) + phase)`.
    Wave {
        /// Peak horizontal displacement in pixels.
        amplitude: f32,
        /// Vertical wavelength in virtual pixels.
        wavelength: f32,
        /// Cycles per second (driven by the frame's simulated time).
        speed: f32,
        /// Phase offset in radians.
        phase: f32,
    },
    /// Multi-frequency rising horizontal shimmer (desert heat / lava air).
    HeatShimmer {
        /// Peak horizontal displacement in pixels.
        strength: f32,
        /// Base vertical wavelength in virtual pixels.
        wavelength: f32,
        /// Upward drift speed in cycles per second.
        speed: f32,
        /// First virtual row affected (`0..virt_h`).
        y_start: u32,
        /// Exclusive end virtual row (clamped to `virt_h`).
        y_end: u32,
    },
    /// Classic 16-bit mirrored waterline reflection for virtual rows `vy >= y`.
    Waterline {
        /// Waterline row in virtual pixels (`0..virt_h`). Rows `>= y` mirror rows above `y`.
        y: u32,
        /// Horizontal ripple amplitude in pixels (`0.0` for a crisp still mirror).
        amplitude: f32,
        /// Vertical ripple wavelength in virtual pixels.
        wavelength: f32,
        /// Ripple animation speed in cycles per second.
        speed: f32,
        /// Linear RGB tint multiplied onto reflected rows (`Color::WHITE` for untinted).
        tint: Color,
    },
}

impl RasterPreset {
    /// Sinusoidal wave preset with zero phase offset.
    pub const fn wave(amplitude: f32, wavelength: f32, speed: f32) -> RasterPreset {
        RasterPreset::Wave {
            amplitude,
            wavelength,
            speed,
            phase: 0.0,
        }
    }

    /// Full-height rising heat shimmer with sensible default wavelength (`8.0`) and speed (`2.0`).
    pub const fn heat_shimmer(strength: f32) -> RasterPreset {
        RasterPreset::HeatShimmer {
            strength,
            wavelength: 8.0,
            speed: 2.0,
            y_start: 0,
            y_end: u32::MAX,
        }
    }

    /// A crisp, still, untinted waterline mirror at virtual row `y`.
    pub const fn waterline(y: u32) -> RasterPreset {
        RasterPreset::Waterline {
            y,
            amplitude: 0.0,
            wavelength: 8.0,
            speed: 1.5,
            tint: Color::WHITE,
        }
    }
}

/// One per-row entry in the raster effects table (SPEC 9.9).
///
/// Stored in a preallocated GPU storage buffer of `MAX_INTERNAL_SIZE` (`2048`) rows.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct RasterRow {
    /// Linear RGB colour multiplier applied before quantization (default `[1.0, 1.0, 1.0]`).
    pub tint: [f32; 3],
    /// Horizontal shift in pixels, rounded to whole pixels on the GPU (positive moves pixels right).
    pub shift_x: f32,
    /// Optional source row override; negative (`RASTER_ROW_IDENTITY_Y`) reads the current row.
    pub src_y: f32,
    /// Padding for 16-byte GPU storage alignment.
    pub _pad: [f32; 3],
}

const _: () = assert!(std::mem::size_of::<RasterRow>() == 32);

impl RasterRow {
    /// Identity row: zero shift, own source row, neutral `[1, 1, 1]` tint.
    pub const IDENTITY: RasterRow = RasterRow {
        tint: [1.0, 1.0, 1.0],
        shift_x: 0.0,
        src_y: RASTER_ROW_IDENTITY_Y,
        _pad: [0.0; 3],
    };

    /// Creates a row with horizontal shift `shift_x` and linear colour multiplier `tint`.
    pub const fn new(shift_x: f32, tint: Color) -> RasterRow {
        RasterRow {
            tint: [tint.r, tint.g, tint.b],
            shift_x,
            src_y: RASTER_ROW_IDENTITY_Y,
            _pad: [0.0; 3],
        }
    }

    /// Sets the virtual source row override (negative restores identity).
    pub const fn with_src_y(mut self, src_y: f32) -> RasterRow {
        self.src_y = src_y;
        self
    }

    /// Returns the row's linear colour multiplier as a `Color`.
    pub const fn tint_color(self) -> Color {
        Color::linear(self.tint[0], self.tint[1], self.tint[2])
    }
}

impl Default for RasterRow {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[inline]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn sanitize_tint_channel(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 1.0 }
}

/// Preallocated CPU staging table for per-row raster effects inside `FrameData`.
pub(crate) struct RasterTable {
    rows: Vec<RasterRow>,
    pub active: bool,
    dirty_end: usize,
}

impl RasterTable {
    pub(crate) fn new() -> RasterTable {
        RasterTable {
            rows: vec![RasterRow::IDENTITY; MAX_INTERNAL_SIZE as usize],
            active: false,
            dirty_end: 0,
        }
    }

    /// Resets only touched rows back to `RasterRow::IDENTITY`. O(1) when inactive.
    pub(crate) fn clear(&mut self) {
        if self.active {
            self.rows[..self.dirty_end].fill(RasterRow::IDENTITY);
            self.active = false;
            self.dirty_end = 0;
        }
    }

    #[inline]
    fn mark(&mut self, iy: usize) {
        self.active = true;
        if iy + 1 > self.dirty_end {
            self.dirty_end = iy + 1;
        }
    }

    /// Composes horizontal shift (additive) and linear RGB tint (multiplicative) into virtual row `vy`.
    pub(crate) fn compose_row(&mut self, vy: u32, virt_h: u32, guard: u32, shift_x: f32, tint: Color) {
        if vy >= virt_h {
            return;
        }
        let iy = (vy + guard) as usize;
        if iy >= self.rows.len() {
            return;
        }
        let r = &mut self.rows[iy];
        r.shift_x += finite_or(shift_x, 0.0);
        r.tint[0] *= sanitize_tint_channel(tint.r);
        r.tint[1] *= sanitize_tint_channel(tint.g);
        r.tint[2] *= sanitize_tint_channel(tint.b);
        self.mark(iy);
    }

    /// Replaces virtual row `vy` directly with `row` (translating non-negative virtual `src_y` by `guard`).
    pub(crate) fn set_row(&mut self, vy: u32, virt_h: u32, guard: u32, row: RasterRow) {
        if vy >= virt_h {
            return;
        }
        let iy = (vy + guard) as usize;
        if iy >= self.rows.len() {
            return;
        }
        let src_y = if row.src_y.is_finite() && row.src_y >= 0.0 {
            row.src_y + guard as f32
        } else {
            RASTER_ROW_IDENTITY_Y
        };
        self.rows[iy] = RasterRow {
            tint: [sanitize_tint_channel(row.tint[0]), sanitize_tint_channel(row.tint[1]), sanitize_tint_channel(row.tint[2])],
            shift_x: finite_or(row.shift_x, 0.0),
            src_y,
            _pad: [0.0; 3],
        };
        self.mark(iy);
    }

    /// Visits every virtual row `0..virt_h` in place, translating `src_y` between virtual and internal rows.
    pub(crate) fn edit_rows(&mut self, virt_h: u32, guard: u32, mut f: impl FnMut(u32, &mut RasterRow)) {
        if virt_h == 0 {
            return;
        }
        let gf = guard as f32;
        for vy in 0..virt_h {
            let iy = (vy + guard) as usize;
            if iy >= self.rows.len() {
                break;
            }
            let cur = self.rows[iy];
            let mut vrow = RasterRow {
                src_y: if cur.src_y >= 0.0 { (cur.src_y - gf).max(0.0) } else { RASTER_ROW_IDENTITY_Y },
                ..cur
            };
            f(vy, &mut vrow);
            let src_y = if vrow.src_y.is_finite() && vrow.src_y >= 0.0 { vrow.src_y + gf } else { RASTER_ROW_IDENTITY_Y };
            self.rows[iy] = RasterRow {
                tint: [sanitize_tint_channel(vrow.tint[0]), sanitize_tint_channel(vrow.tint[1]), sanitize_tint_channel(vrow.tint[2])],
                shift_x: finite_or(vrow.shift_x, 0.0),
                src_y,
                _pad: [0.0; 3],
            };
            self.mark(iy);
        }
    }

    /// Composes a built-in `RasterPreset` onto the preallocated per-row table.
    pub(crate) fn apply_preset(&mut self, preset: RasterPreset, virt_h: u32, guard: u32, time: f32) {
        if virt_h == 0 {
            return;
        }
        let t = finite_or(time, 0.0);
        match preset {
            RasterPreset::Wave { amplitude, wavelength, speed, phase } => {
                let amp = finite_or(amplitude, 0.0);
                let wl = finite_or(wavelength, 16.0).max(1.0);
                let spd = finite_or(speed, 0.0);
                let ph = finite_or(phase, 0.0);
                for vy in 0..virt_h {
                    let iy = (vy + guard) as usize;
                    if iy >= self.rows.len() {
                        break;
                    }
                    let angle = TAU * (vy as f32 / wl + t * spd) + ph;
                    self.rows[iy].shift_x += amp * angle.sin();
                    self.mark(iy);
                }
            }
            RasterPreset::HeatShimmer {
                strength,
                wavelength,
                speed,
                y_start,
                y_end,
            } => {
                let lo = y_start.min(virt_h);
                let hi = y_end.min(virt_h);
                if lo >= hi {
                    return;
                }
                let str_px = finite_or(strength, 0.0);
                let wl = finite_or(wavelength, 8.0).max(1.0);
                let spd = finite_or(speed, 0.0);
                for vy in lo..hi {
                    let iy = (vy + guard) as usize;
                    if iy >= self.rows.len() {
                        break;
                    }
                    let a = TAU * (vy as f32 / wl + t * spd);
                    let b = TAU * (vy as f32 / (wl * 0.53) + t * spd * 1.63 + 1.3);
                    self.rows[iy].shift_x += str_px * (0.65 * a.sin() + 0.35 * b.sin());
                    self.mark(iy);
                }
            }
            RasterPreset::Waterline {
                y,
                amplitude,
                wavelength,
                speed,
                tint,
            } => {
                let start = y.min(virt_h);
                if start >= virt_h {
                    return;
                }
                let amp = finite_or(amplitude, 0.0);
                let wl = finite_or(wavelength, 8.0).max(1.0);
                let spd = finite_or(speed, 0.0);
                let tr = sanitize_tint_channel(tint.r);
                let tg = sanitize_tint_channel(tint.g);
                let tb = sanitize_tint_channel(tint.b);
                let max_vy = (virt_h as i32 - 1).max(0);
                for vy in start..virt_h {
                    let iy = (vy + guard) as usize;
                    if iy >= self.rows.len() {
                        break;
                    }
                    let d = vy - start;
                    let src_vy = (y as i32 - 1 - d as i32).clamp(0, max_vy) as u32;
                    let r = &mut self.rows[iy];
                    r.src_y = (src_vy + guard) as f32;
                    if amp != 0.0 {
                        let phase = TAU * (d as f32 / wl - t * spd);
                        r.shift_x += amp * phase.sin();
                    }
                    r.tint[0] *= tr;
                    r.tint[1] *= tg;
                    r.tint[2] *= tb;
                    self.mark(iy);
                }
            }
        }
    }

    /// Bounded slice covering only the active internal image height (`0..internal_h`).
    pub(crate) fn active_slice(&self, internal_h: usize) -> &[RasterRow] {
        &self.rows[..internal_h.min(self.rows.len())]
    }
}

pub(crate) fn layout(gpu: &Gpu) -> wgpu::BindGroupLayout {
    gpu.layout("raster", &[bgl_tex(0, Stage::FRAGMENT, false), bgl_storage(1, Stage::FRAGMENT, true)])
}

fn build_pipe(b: &Build, globals: &wgpu::BindGroupLayout, raster_layout: &wgpu::BindGroupLayout) -> wgpu::RenderPipeline {
    b.fullscreen_file("raster", "raster.wgsl", "fs", &[globals, raster_layout], &[color_target(Fmt::Rgba16Float)])
}

struct RasterState {
    #[cfg(feature = "gfx-hot-reload")]
    layout: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    pass: RasterPass,
}

/// Lazy adapter for Pass 10b per-row raster effects (zero buffers and zero pipelines until first use).
pub(crate) struct RasterAdapter {
    state: Option<RasterState>,
}

impl RasterAdapter {
    pub(crate) fn new() -> RasterAdapter {
        RasterAdapter { state: None }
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
        rows: &[RasterRow],
    ) -> usize {
        if self.state.is_none() {
            let raster_layout = layout(gpu);
            let pipe = Build::attempt(gpu, shaders, |b| build_pipe(b, globals_layout, &raster_layout))
                .unwrap_or_else(|e| panic!("the raster shader does not compile: {e}"));
            let pass = RasterPass::new(gpu, &raster_layout, t);
            self.state = Some(RasterState {
                #[cfg(feature = "gfx-hot-reload")]
                layout: raster_layout,
                pipe,
                pass,
            });
        }
        let s = self.state.as_ref().unwrap();
        s.pass.encode(gpu, enc, timer, row, &s.pipe, globals, t, lit_idx, rows)
    }
}

impl OptionalPass for RasterAdapter {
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

/// GPU storage buffer and bind groups for Pass 10b (per-row raster effects), indexed by active `lit_idx`.
struct RasterPass {
    rows_buf: wgpu::Buffer,
    bg: [wgpu::BindGroup; 2],
}

impl RasterPass {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets) -> RasterPass {
        let rows_buf = gpu.buffer("raster rows", (MAX_INTERNAL_SIZE as usize * std::mem::size_of::<RasterRow>()) as u64, wgpu::BufferUsages::STORAGE);
        let bg = [0, 1].map(|i| gpu.bind("raster", layout, &[wgpu::BindingResource::TextureView(&t.lit[i].view), rows_buf.as_entire_binding()]));
        RasterPass { rows_buf, bg }
    }

    /// Uploads only the active internal height rows, runs `shaders/raster.wgsl` from `t.lit[lit_idx]`
    /// into `t.lit[1 - lit_idx]`, and returns the new active `lit_idx` (`1 - lit_idx`).
    #[allow(clippy::too_many_arguments)]
    fn encode(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, row: usize, pipe: &wgpu::RenderPipeline, globals: &wgpu::BindGroup, t: &Targets, lit_idx: usize, rows: &[RasterRow]) -> usize {
        let dst = 1 - lit_idx;
        gpu.queue.write_buffer(&self.rows_buf, 0, bytemuck::cast_slice(rows));
        fullscreen_pass(enc, "raster", timer.pass(row), &t.lit[dst].view, pipe, globals, &self.bg[lit_idx]);
        dst
    }
}
