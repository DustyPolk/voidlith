//! Visuals-only GPU state readback, upload, and non-blocking async staging for `WorldSave`
//! (SPEC.md section 15.2, ADR-0004).
//!
//! Captures and restores GPU-resident `Particles` (ring buffer + streak slice + cursors +
//! live chunks), active 256x256 `PaintLayers` chunks, and active `Fluid` velocity/dye/pressure
//! textures. Payloads are strictly opaque visual state uploaded back to the GPU on load and
//! never read by CPU simulation logic (preserving Rule R7 determinism).

use crate::fluid::{DYE_BYTES_PER_TEXEL, Fluid, PRESSURE_BYTES_PER_TEXEL, VEL_BYTES_PER_TEXEL};
use crate::gpu::Gpu;
use crate::paint::{PAINT_CHUNK, PaintLayers};
use crate::particles::{PARTICLE_BYTES, Particles};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Visuals-only GPU state captured by GPU save readback (ADR-0004).
/// Never read by CPU simulation logic (preserves Rule R7 determinism).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuSave {
    pub particles: Option<ParticlesSave>,
    pub paint: Option<PaintSave>,
    pub fluid: Option<FluidSave>,
}

impl GpuSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<GpuSave>()
            + self.particles.as_ref().map_or(0, ParticlesSave::approx_bytes)
            + self.paint.as_ref().map_or(0, PaintSave::approx_bytes)
            + self.fluid.as_ref().map_or(0, FluidSave::approx_bytes)
    }
}

/// Captured GPU particle ring buffer, streak slice, cursors, and chunk liveness state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParticlesSave {
    pub capacity: u32,
    pub max_streaks: u32,
    pub cursor: u32,
    pub streak_cursor: u32,
    pub live_chunks: Vec<u32>,
    pub raw_bytes: Vec<u8>,
}

impl ParticlesSave {
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<ParticlesSave>() + self.live_chunks.len() * std::mem::size_of::<u32>() + self.raw_bytes.len()
    }
}

/// Captured active 256x256 GPU paint layer chunks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintSave {
    pub chunks: Vec<PaintChunkSave>,
}

impl PaintSave {
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<PaintSave>()
            + self.chunks.iter().map(|c| std::mem::size_of::<PaintChunkSave>() + c.rgba.len()).sum::<usize>()
    }
}

/// One allocated 256x256 `Rgba8UnormSrgb` GPU paint chunk and its LRU stamp.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintChunkSave {
    pub layer: u8,
    pub cx: i32,
    pub cy: i32,
    pub used: u64,
    pub rgba: Vec<u8>,
}

/// Captured GPU fluid velocity, dye, and pressure textures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FluidSave {
    pub size: (u32, u32),
    pub scale: u32,
    pub origin: Option<[f32; 2]>,
    pub vel_bytes: Vec<u8>,
    pub dye_bytes: Vec<u8>,
    pub pressure_bytes: Vec<u8>,
    pub vel_format: u32,
    pub dye_format: u32,
    pub pressure_format: u32,
}

impl FluidSave {
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<FluidSave>() + self.vel_bytes.len() + self.dye_bytes.len() + self.pressure_bytes.len()
    }
}

/// `FluidSave::vel_format` tag for `wgpu::TextureFormat::Rg32Float` (8 bytes/texel).
pub const FLUID_FMT_RG32F: u32 = 1;
/// `FluidSave::dye_format` tag for `wgpu::TextureFormat::Rgba16Float` (8 bytes/texel).
pub const FLUID_FMT_RGBA16F: u32 = 2;
/// `FluidSave::pressure_format` tag for `wgpu::TextureFormat::R32Float` (4 bytes/texel).
pub const FLUID_FMT_R32F: u32 = 3;

const COPY_ALIGN: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;
const PAINT_CHUNK_ROW_BYTES: u32 = PAINT_CHUNK as u32 * 4;
const PAINT_CHUNK_BYTES: usize = (PAINT_CHUNK as usize) * (PAINT_CHUNK as usize) * 4;

const STATE_PENDING: u8 = 0;
const STATE_READY: u8 = 1;
const STATE_FAILED: u8 = 2;

#[inline]
fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

#[cfg(any(test, feature = "gfx-fluid"))]
#[inline]
fn aligned_row_bytes(width: u32, bytes_per_texel: u32) -> u32 {
    (width * bytes_per_texel).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

struct ParticlesPlan {
    offset: u64,
    len: usize,
    capacity: u32,
    max_streaks: u32,
    cursor: u32,
    streak_cursor: u32,
    live_chunks: Vec<u32>,
}

struct PaintChunkPlan {
    offset: u64,
    slot: u16,
    layer: u8,
    cx: i32,
    cy: i32,
    used: u64,
}

#[cfg(feature = "gfx-fluid")]
struct FluidTexPlan {
    offset: u64,
    padded_row: u32,
    unpadded_row: u32,
    height: u32,
}

#[cfg(feature = "gfx-fluid")]
struct FluidPlan {
    size: (u32, u32),
    scale: u32,
    origin: Option<[f32; 2]>,
    vel: FluidTexPlan,
    dye: FluidTexPlan,
    pressure: FluidTexPlan,
}

pub(crate) struct CapturePlan {
    particles: Option<ParticlesPlan>,
    paint: Vec<PaintChunkPlan>,
    #[cfg(feature = "gfx-fluid")]
    fluid: Option<FluidPlan>,
    total_bytes: u64,
}

impl CapturePlan {
    pub(crate) fn is_empty(&self) -> bool {
        self.total_bytes == 0
    }
}

enum InFlight {
    /// Nothing GPU-resident was active at `begin_gpu_save`: delivers empty `GpuSave` on next poll with zero GPU submission.
    Immediate { token: u64 },
    /// GPU-to-staging copies were submitted and `map_async` is in progress on `GpuReadback::staging`.
    Mapped { token: u64, used_bytes: u64, plan: CapturePlan, state: Arc<AtomicU8> },
}

/// Non-blocking async GPU staging state owned by `Renderer` (rule R9: allocates zero GPU buffers until used).
pub(crate) struct GpuReadback {
    next_token: u64,
    staging: Option<wgpu::Buffer>,
    in_flight: Option<InFlight>,
}

impl GpuReadback {
    pub(crate) fn new() -> GpuReadback {
        GpuReadback { next_token: 1, staging: None, in_flight: None }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Whether an async staging buffer has been lazily allocated on the GPU.
    pub(crate) fn has_staging(&self) -> bool {
        self.staging.is_some()
    }

    /// Starts a non-blocking async GPU readback, returning a unique token or `None` if one is already in flight.
    /// When `plan` is empty, completes immediately with zero GPU submission and zero staging allocation.
    pub(crate) fn begin(
        &mut self,
        gpu: &Gpu,
        particles: &Particles,
        paint: &PaintLayers,
        fluid: Option<&Fluid>,
        mut enc: Option<wgpu::CommandEncoder>,
        plan: CapturePlan,
    ) -> Option<u64> {
        if self.in_flight.is_some() {
            return None;
        }
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);

        if plan.is_empty() {
            if let Some(enc) = enc {
                gpu.queue.submit([enc.finish()]);
            }
            self.in_flight = Some(InFlight::Immediate { token });
            return Some(token);
        }

        let need = plan.total_bytes;
        if self.staging.as_ref().is_none_or(|b| b.size() < need) {
            self.staging = Some(create_staging_buffer(gpu, "gpu save async staging", need));
        }
        let staging = self.staging.as_ref().unwrap();
        let mut enc = enc.take().unwrap_or_else(|| gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gpu save async") }));
        encode_copies(particles, paint, fluid, &plan, &mut enc, staging);
        gpu.queue.submit([enc.finish()]);

        let state = Arc::new(AtomicU8::new(STATE_PENDING));
        let cb_state = state.clone();
        staging.slice(..need).map_async(wgpu::MapMode::Read, move |res| {
            cb_state.store(if res.is_ok() { STATE_READY } else { STATE_FAILED }, Ordering::Release);
        });
        self.in_flight = Some(InFlight::Mapped { token, used_bytes: need, plan, state });
        Some(token)
    }

    /// Polls an in-flight async GPU readback without blocking (`PollType::Poll`).
    /// Returns `Some((token, gpu_save))` once the staging mapping has completed, else `None`.
    pub(crate) fn poll(&mut self, gpu: &Gpu) -> Option<(u64, GpuSave)> {
        match self.in_flight.as_ref()? {
            InFlight::Immediate { .. } => {
                let Some(InFlight::Immediate { token }) = self.in_flight.take() else { unreachable!() };
                Some((token, GpuSave::default()))
            }
            InFlight::Mapped { state, .. } => {
                let _ = gpu.device.poll(wgpu::PollType::Poll);
                match state.load(Ordering::Acquire) {
                    STATE_PENDING => None,
                    STATE_FAILED => {
                        self.in_flight = None;
                        None
                    }
                    STATE_READY => {
                        let Some(InFlight::Mapped { token, used_bytes, plan, .. }) = self.in_flight.take() else {
                            unreachable!()
                        };
                        let staging = self.staging.as_ref().expect("staging buffer present while mapped");
                        let save = match staging.slice(..used_bytes).get_mapped_range() {
                            Ok(view) => unpack_gpu_save(&plan, &view),
                            Err(_) => GpuSave::default(),
                        };
                        staging.unmap();
                        Some((token, save))
                    }
                    _ => {
                        self.in_flight = None;
                        None
                    }
                }
            }
        }
    }
}

/// Plans the combined staging buffer layout for all active GPU-resident simulation subsystems.
pub(crate) fn plan_capture(particles: &Particles, paint: &PaintLayers, fluid: Option<&Fluid>) -> CapturePlan {
    let mut cursor = 0u64;

    let particles_plan = if particles.any_live() {
        let offset = align_up(cursor, COPY_ALIGN);
        let len = particles.buffer_bytes() as usize;
        let (main_cursor, streak_cursor) = particles.cursors();
        cursor = offset + len as u64;
        Some(ParticlesPlan {
            offset,
            len,
            capacity: particles.capacity() as u32,
            max_streaks: particles.streak_capacity() as u32,
            cursor: main_cursor,
            streak_cursor,
            live_chunks: particles.live_chunks().to_vec(),
        })
    } else {
        None
    };

    let active_paint = paint.active_chunks();
    let mut paint_plans = Vec::with_capacity(active_paint.len());
    for (slot, layer, cx, cy, used) in active_paint {
        let offset = align_up(cursor, COPY_ALIGN);
        cursor = offset + PAINT_CHUNK_BYTES as u64;
        paint_plans.push(PaintChunkPlan { offset, slot, layer, cx, cy, used });
    }

    #[cfg(feature = "gfx-fluid")]
    let fluid_plan = fluid.map(|f| {
        let (w, h) = f.size();
        let vel_padded = aligned_row_bytes(w, VEL_BYTES_PER_TEXEL);
        let vel_offset = align_up(cursor, COPY_ALIGN);
        cursor = vel_offset + (vel_padded as u64) * (h as u64);

        let dye_padded = aligned_row_bytes(w, DYE_BYTES_PER_TEXEL);
        let dye_offset = align_up(cursor, COPY_ALIGN);
        cursor = dye_offset + (dye_padded as u64) * (h as u64);

        let pressure_padded = aligned_row_bytes(w, PRESSURE_BYTES_PER_TEXEL);
        let pressure_offset = align_up(cursor, COPY_ALIGN);
        cursor = pressure_offset + (pressure_padded as u64) * (h as u64);

        FluidPlan {
            size: (w, h),
            scale: f.scale(),
            origin: f.origin().map(|o| [o.x, o.y]),
            vel: FluidTexPlan { offset: vel_offset, padded_row: vel_padded, unpadded_row: w * VEL_BYTES_PER_TEXEL, height: h },
            dye: FluidTexPlan { offset: dye_offset, padded_row: dye_padded, unpadded_row: w * DYE_BYTES_PER_TEXEL, height: h },
            pressure: FluidTexPlan { offset: pressure_offset, padded_row: pressure_padded, unpadded_row: w * PRESSURE_BYTES_PER_TEXEL, height: h },
        }
    });
    #[cfg(not(feature = "gfx-fluid"))]
    let _ = fluid;

    let total_bytes = if cursor == 0 { 0 } else { align_up(cursor, COPY_ALIGN) };
    CapturePlan {
        particles: particles_plan,
        paint: paint_plans,
        #[cfg(feature = "gfx-fluid")]
        fluid: fluid_plan,
        total_bytes,
    }
}

/// Executes a synchronous one-shot GPU readback into a fresh staging buffer (or returns
/// an empty `GpuSave` with zero GPU submission when nothing is active).
pub(crate) fn capture_sync(
    gpu: &Gpu,
    particles: &Particles,
    paint: &PaintLayers,
    fluid: Option<&Fluid>,
    enc: Option<wgpu::CommandEncoder>,
    plan: CapturePlan,
) -> GpuSave {
    if plan.is_empty() {
        if let Some(enc) = enc {
            gpu.queue.submit([enc.finish()]);
        }
        return GpuSave::default();
    }

    let staging = create_staging_buffer(gpu, "gpu save sync staging", plan.total_bytes);
    let mut enc = enc.unwrap_or_else(|| gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gpu save sync") }));
    encode_copies(particles, paint, fluid, &plan, &mut enc, &staging);
    gpu.queue.submit([enc.finish()]);

    let state = Arc::new(AtomicU8::new(STATE_PENDING));
    let cb_state = state.clone();
    staging.slice(..plan.total_bytes).map_async(wgpu::MapMode::Read, move |res| {
        cb_state.store(if res.is_ok() { STATE_READY } else { STATE_FAILED }, Ordering::Release);
    });
    let _ = gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
    if state.load(Ordering::Acquire) != STATE_READY {
        return GpuSave::default();
    }
    let save = match staging.slice(..plan.total_bytes).get_mapped_range() {
        Ok(view) => unpack_gpu_save(&plan, &view),
        Err(_) => GpuSave::default(),
    };
    staging.unmap();
    save
}

/// Atomically validates a `GpuSave` against renderer capacities, internal dimensions, and fluid settings (rule R10).
pub(crate) fn validate_gpu_save(
    particles: &Particles,
    paint: &PaintLayers,
    internal: (u32, u32),
    expected_fluid_half: Option<bool>,
    gpu: &GpuSave,
) -> Result<(), String> {
    if let Some(ps) = &gpu.particles {
        particles.validate_save(ps)?;
    }
    if let Some(paint_save) = &gpu.paint {
        paint.validate_save(paint_save)?;
    }
    if let Some(fs) = &gpu.fluid {
        validate_fluid_save(internal, expected_fluid_half, fs)?;
    }
    Ok(())
}

fn validate_fluid_save(internal: (u32, u32), expected_fluid_half: Option<bool>, fs: &FluidSave) -> Result<(), String> {
    if fs.scale != 1 && fs.scale != 2 {
        return Err(format!("fluid save has invalid scale {} (expected 1 or 2)", fs.scale));
    }
    if let Some(half) = expected_fluid_half {
        let want = if half { 2 } else { 1 };
        if fs.scale != want {
            return Err(format!("fluid save scale {} does not match fluid settings scale {want}", fs.scale));
        }
    }
    let expected_size = (internal.0.div_ceil(fs.scale), internal.1.div_ceil(fs.scale));
    if fs.size.0 == 0 || fs.size.1 == 0 || fs.size != expected_size {
        return Err(format!("fluid save size {:?} does not match expected {expected_size:?} for internal {internal:?} at scale {}", fs.size, fs.scale));
    }
    if fs.vel_format != FLUID_FMT_RG32F {
        return Err(format!("fluid save velocity format {} is unsupported (expected {FLUID_FMT_RG32F})", fs.vel_format));
    }
    if fs.dye_format != FLUID_FMT_RGBA16F {
        return Err(format!("fluid save dye format {} is unsupported (expected {FLUID_FMT_RGBA16F})", fs.dye_format));
    }
    if fs.pressure_format != FLUID_FMT_R32F {
        return Err(format!("fluid save pressure format {} is unsupported (expected {FLUID_FMT_R32F})", fs.pressure_format));
    }
    if let Some([ox, oy]) = fs.origin
        && (!ox.is_finite() || !oy.is_finite())
    {
        return Err(format!("fluid save origin [{ox}, {oy}] is non-finite"));
    }
    let cells = (fs.size.0 as usize)
        .checked_mul(fs.size.1 as usize)
        .ok_or_else(|| "fluid save cell count overflow".to_string())?;
    let want_vel = cells.checked_mul(VEL_BYTES_PER_TEXEL as usize).ok_or_else(|| "fluid vel byte size overflow".to_string())?;
    let want_dye = cells.checked_mul(DYE_BYTES_PER_TEXEL as usize).ok_or_else(|| "fluid dye byte size overflow".to_string())?;
    let want_pressure = cells.checked_mul(PRESSURE_BYTES_PER_TEXEL as usize).ok_or_else(|| "fluid pressure byte size overflow".to_string())?;
    if fs.vel_bytes.len() != want_vel {
        return Err(format!("fluid save vel_bytes length {} does not match expected {want_vel}", fs.vel_bytes.len()));
    }
    if fs.dye_bytes.len() != want_dye {
        return Err(format!("fluid save dye_bytes length {} does not match expected {want_dye}", fs.dye_bytes.len()));
    }
    if fs.pressure_bytes.len() != want_pressure {
        return Err(format!("fluid save pressure_bytes length {} does not match expected {want_pressure}", fs.pressure_bytes.len()));
    }
    Ok(())
}

fn create_staging_buffer(gpu: &Gpu, label: &str, size: u64) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

fn encode_copies(
    particles: &Particles,
    paint: &PaintLayers,
    fluid: Option<&Fluid>,
    plan: &CapturePlan,
    enc: &mut wgpu::CommandEncoder,
    staging: &wgpu::Buffer,
) {
    if let Some(p) = &plan.particles {
        enc.copy_buffer_to_buffer(&particles.buf, 0, staging, p.offset, p.len as u64);
    }

    if !plan.paint.is_empty()
        && let Some(pool_tex) = paint.pool_texture()
    {
        for c in &plan.paint {
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: pool_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: c.slot as u32 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: c.offset,
                        bytes_per_row: Some(PAINT_CHUNK_ROW_BYTES),
                        rows_per_image: Some(PAINT_CHUNK as u32),
                    },
                },
                wgpu::Extent3d { width: PAINT_CHUNK as u32, height: PAINT_CHUNK as u32, depth_or_array_layers: 1 },
            );
        }
    }

    #[cfg(feature = "gfx-fluid")]
    if let (Some(fp), Some(f)) = (&plan.fluid, fluid) {
        let (vel_tex, dye_tex, pressure_tex) = f.active_textures();
        let extent = wgpu::Extent3d { width: fp.size.0, height: fp.size.1, depth_or_array_layers: 1 };
        let copy_tex = |enc: &mut wgpu::CommandEncoder, tex: &wgpu::Texture, tp: &FluidTexPlan| {
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo {
                    buffer: staging,
                    layout: wgpu::TexelCopyBufferLayout { offset: tp.offset, bytes_per_row: Some(tp.padded_row), rows_per_image: Some(tp.height) },
                },
                extent,
            );
        };
        copy_tex(enc, vel_tex, &fp.vel);
        copy_tex(enc, dye_tex, &fp.dye);
        copy_tex(enc, pressure_tex, &fp.pressure);
    }
    #[cfg(not(feature = "gfx-fluid"))]
    let _ = fluid;
}

#[cfg(feature = "gfx-fluid")]
fn unpack_rows(src: &[u8], tp: &FluidTexPlan) -> Vec<u8> {
    let start = tp.offset as usize;
    let padded = tp.padded_row as usize;
    let unpadded = tp.unpadded_row as usize;
    let h = tp.height as usize;
    let mut out = Vec::with_capacity(unpadded * h);
    for y in 0..h {
        let row = start + y * padded;
        out.extend_from_slice(&src[row..row + unpadded]);
    }
    out
}

fn unpack_gpu_save(plan: &CapturePlan, mapped: &[u8]) -> GpuSave {
    let particles = plan.particles.as_ref().map(|p| {
        let start = p.offset as usize;
        let raw_bytes = mapped[start..start + p.len].to_vec();
        // Sanity check against PARTICLE_BYTES invariant.
        debug_assert_eq!(raw_bytes.len(), (p.capacity as usize + p.max_streaks as usize) * PARTICLE_BYTES);
        ParticlesSave {
            capacity: p.capacity,
            max_streaks: p.max_streaks,
            cursor: p.cursor,
            streak_cursor: p.streak_cursor,
            live_chunks: p.live_chunks.clone(),
            raw_bytes,
        }
    });

    let paint = if plan.paint.is_empty() {
        None
    } else {
        let chunks = plan
            .paint
            .iter()
            .map(|c| {
                let start = c.offset as usize;
                PaintChunkSave { layer: c.layer, cx: c.cx, cy: c.cy, used: c.used, rgba: mapped[start..start + PAINT_CHUNK_BYTES].to_vec() }
            })
            .collect();
        Some(PaintSave { chunks })
    };

    #[cfg(feature = "gfx-fluid")]
    let fluid = plan.fluid.as_ref().map(|fp| FluidSave {
        size: fp.size,
        scale: fp.scale,
        origin: fp.origin,
        vel_bytes: unpack_rows(mapped, &fp.vel),
        dye_bytes: unpack_rows(mapped, &fp.dye),
        pressure_bytes: unpack_rows(mapped, &fp.pressure),
        vel_format: FLUID_FMT_RG32F,
        dye_format: FLUID_FMT_RGBA16F,
        pressure_format: FLUID_FMT_R32F,
    });
    #[cfg(not(feature = "gfx-fluid"))]
    let fluid = None;

    GpuSave { particles, paint, fluid }
}

/// Validates fluid save compatibility without needing a GPU device (unit test helper).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_up_and_row_alignment_match_wgpu_256_rule() {
        assert_eq!(align_up(0, 256), 0);
        assert_eq!(align_up(1, 256), 256);
        assert_eq!(align_up(256, 256), 256);
        assert_eq!(align_up(257, 256), 512);
        assert_eq!(aligned_row_bytes(1, 4), 256);
        assert_eq!(aligned_row_bytes(32, 8), 256);
        assert_eq!(aligned_row_bytes(33, 8), 512);
        assert_eq!(PAINT_CHUNK_ROW_BYTES % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0);
    }

    #[test]
    fn validate_fluid_save_rejects_bad_dimensions_formats_and_lengths() {
        let internal = (144, 88);
        let cells = (144 * 88) as usize;
        let good = FluidSave {
            size: (144, 88),
            scale: 1,
            origin: Some([-8.0, -8.0]),
            vel_bytes: vec![0; cells * 8],
            dye_bytes: vec![0; cells * 8],
            pressure_bytes: vec![0; cells * 4],
            vel_format: FLUID_FMT_RG32F,
            dye_format: FLUID_FMT_RGBA16F,
            pressure_format: FLUID_FMT_R32F,
        };
        assert!(validate_fluid_save(internal, Some(false), &good).is_ok());

        let mut bad = good.clone();
        bad.scale = 3;
        assert!(validate_fluid_save(internal, None, &bad).is_err());

        let mut bad = good.clone();
        bad.vel_format = 99;
        assert!(validate_fluid_save(internal, Some(false), &bad).is_err());

        let mut bad = good.clone();
        bad.vel_bytes.pop();
        assert!(validate_fluid_save(internal, Some(false), &bad).is_err());

        let mut bad = good.clone();
        bad.origin = Some([f32::NAN, 0.0]);
        assert!(validate_fluid_save(internal, Some(false), &bad).is_err());

        assert!(validate_fluid_save(internal, Some(true), &good).is_err());
    }
}
