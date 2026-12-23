//! GPU time per pass, measured with timestamp queries (SPEC.md section 18).
//!
//! Each timed pass writes a timestamp when it begins and when it ends. The values are
//! resolved into a buffer and read back a frame or two later, so measuring never waits
//! for the GPU. When the adapter has no timestamp queries, or the timer is switched off,
//! every call here does nothing and the passes run untimed.

use super::gpu::Gpu;
use voidlith_sim::time_ring::TimeRing;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Timed passes a frame has room for at first. The renderer runs at most 70 today: two jump
/// floods of 11 steps at the largest internal image, 32 other passes and 16 custom passes. A
/// frame that needs more is not reported and makes room for the frames after it.
const FIRST_SLOTS: usize = 80;
/// Named rows in the report: the renderer's 24, and one for each custom pass (SPEC 10.2).
/// Passes that share a name are added together.
pub const MAX_PASSES: usize = 24 + super::custom::MAX_CUSTOM_PASSES;
/// Frames whose results can be on their way back at once. A frame that finds none free is not timed.
const RING: usize = 4;

const FREE: u8 = 0;
const PENDING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

/// One row of the report.
#[derive(Copy, Clone, Debug, Default)]
pub struct PassTime {
    pub name: &'static str,
    /// Smoothed over recent frames, for the overlay.
    pub ms: f32,
    /// Mean over every frame measured since `reset`, for benchmarks.
    pub mean_ms: f32,
}

struct Readback {
    buf: wgpu::Buffer,
    state: Arc<AtomicU8>,
    slots: usize,
    slot_pass: Vec<u8>,
}

struct Queries {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    ring: [Readback; RING],
    /// Nanoseconds per timestamp unit.
    period: f32,
}

impl Queries {
    fn new(gpu: &Gpu, slots: usize) -> Queries {
        let bytes = (slots * 2 * wgpu::QUERY_SIZE as usize) as u64;
        Queries {
            set: gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("pass timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: (slots * 2) as u32,
            }),
            resolve: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timestamp resolve"),
                size: bytes,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            ring: std::array::from_fn(|_| Readback {
                buf: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("timestamp readback"),
                    size: bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(FREE)),
                slots: 0,
                slot_pass: vec![0; slots],
            }),
            period: gpu.queue.get_timestamp_period(),
        }
    }
}

pub struct GpuTimer {
    queries: Option<Queries>,
    names: Vec<&'static str>,
    /// The ring entry this frame writes to, when this frame is timed.
    active: Option<usize>,
    slots: usize,
    /// Slots this frame asked for, which is more than `slots` when they ran out.
    asked: usize,
    /// The most slots a frame asked for; the query set grows to it once nothing is waiting on it.
    needed: usize,
    slot_pass: Vec<u8>,
    smooth: [f32; MAX_PASSES],
    sum: [f64; MAX_PASSES],
    frames: u32,
    rows: [PassTime; MAX_PASSES],
    totals: TimeRing,
}

impl GpuTimer {
    /// `names` lists the passes in pipeline order; `pass` takes an index into it.
    pub(crate) fn new(gpu: &Gpu, names: &'static [&'static str]) -> GpuTimer {
        assert!(names.len() <= MAX_PASSES);
        let queries = gpu.timestamps.then(|| Queries::new(gpu, FIRST_SLOTS));
        let mut rows = [PassTime::default(); MAX_PASSES];
        for (row, name) in rows.iter_mut().zip(names) {
            row.name = name;
        }
        GpuTimer {
            queries,
            names: names.to_vec(),
            active: None,
            slots: 0,
            asked: 0,
            needed: FIRST_SLOTS,
            slot_pass: vec![0; FIRST_SLOTS],
            smooth: [0.0; MAX_PASSES],
            sum: [0.0; MAX_PASSES],
            frames: 0,
            rows,
            totals: TimeRing::default(),
        }
    }

    /// Adds a row at the end of the report and returns its index, for `pass`. Rows past
    /// `MAX_PASSES` share the last one.
    #[cfg(any(test, feature = "gfx-custom-shaders"))]
    pub(crate) fn add_row(&mut self, name: &'static str) -> usize {
        if self.names.len() == MAX_PASSES {
            return MAX_PASSES - 1;
        }
        self.rows[self.names.len()].name = name;
        self.names.push(name);
        self.names.len() - 1
    }

    /// False when the adapter cannot time passes; the report then stays empty.
    pub fn supported(&self) -> bool {
        self.queries.is_some()
    }

    /// One row per pass, in pipeline order. All zero until the first results arrive.
    pub fn passes(&self) -> &[PassTime] {
        &self.rows[..self.names.len()]
    }

    /// Smoothed GPU time of all timed passes together.
    pub fn total_ms(&self) -> f32 {
        self.passes().iter().map(|p| p.ms).sum()
    }

    /// Mean GPU time of all timed passes together since `reset`.
    pub fn mean_total_ms(&self) -> f32 {
        self.passes().iter().map(|p| p.mean_ms).sum()
    }

    /// Frames measured since `reset`.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// The GPU time of each frame measured, all passes together, oldest first through `recent`.
    /// Empty while the adapter cannot time passes or the timer is off.
    pub fn history(&self) -> &TimeRing {
        &self.totals
    }

    /// Forgets everything measured so far, for example after a warm-up.
    pub fn reset(&mut self) {
        self.totals.clear();
        self.smooth = [0.0; MAX_PASSES];
        self.sum = [0.0; MAX_PASSES];
        self.frames = 0;
        for row in &mut self.rows {
            row.ms = 0.0;
            row.mean_ms = 0.0;
        }
    }

    /// Starts a frame: takes in results that have arrived and, when `on`, claims a readback buffer.
    pub(crate) fn begin(&mut self, gpu: &Gpu, on: bool) {
        self.active = None;
        self.slots = 0;
        self.asked = 0;
        let Some(q) = &self.queries else { return };
        let waiting = q.ring.iter().any(|r| r.state.load(Ordering::Acquire) != FREE);
        if waiting {
            // Lets wgpu run the map callbacks of finished frames. Does not block.
            let _ = gpu.device.poll(wgpu::PollType::Poll);
            self.collect();
        }
        let q = self.queries.as_ref().unwrap();
        if self.needed > self.slot_pass.len() && q.ring.iter().all(|r| r.state.load(Ordering::Acquire) == FREE) {
            self.queries = Some(Queries::new(gpu, self.needed));
            self.slot_pass = vec![0; self.needed];
        }
        if on {
            let q = self.queries.as_ref().unwrap();
            self.active = q.ring.iter().position(|r| r.state.load(Ordering::Acquire) == FREE);
        }
    }

    /// Reserves a timestamp query slot for `pass` and returns its first query index, or `None` when not timing.
    pub(crate) fn reserve(&mut self, pass: usize) -> Option<u32> {
        self.active?;
        self.asked += 1;
        if self.slots == self.slot_pass.len() {
            return None;
        }
        let i = self.slots;
        self.slot_pass[i] = pass as u8;
        self.slots += 1;
        self.queries.as_ref()?;
        Some(i as u32 * 2)
    }

    /// Builds render-pass timestamp writes from a slot returned by [`Self::reserve`].
    pub(crate) fn render_writes(&self, first: Option<u32>) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let first = first?;
        let query_set = &self.queries.as_ref()?.set;
        Some(wgpu::RenderPassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(first),
            end_of_pass_write_index: Some(first + 1),
        })
    }

    /// Timestamp writes for a render pass that belongs to row `pass`, or `None` when not timing.
    pub(crate) fn pass(&mut self, pass: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let first = self.reserve(pass);
        self.render_writes(first)
    }

    /// The same for a compute pass.
    pub(crate) fn compute_pass(&mut self, pass: usize) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let first = self.reserve(pass)?;
        let query_set = &self.queries.as_ref()?.set;
        Some(wgpu::ComputePassTimestampWrites {
            query_set,
            beginning_of_pass_write_index: Some(first),
            end_of_pass_write_index: Some(first + 1),
        })
    }

    /// Call after the last pass and before the encoder is finished.
    pub(crate) fn resolve(&mut self, enc: &mut wgpu::CommandEncoder) {
        let (Some(i), Some(q)) = (self.active, &mut self.queries) else { return };
        // A frame that ran out of slots would report its last passes as taking no time.
        self.needed = self.needed.max(self.asked).min(wgpu::QUERY_SET_MAX_QUERIES as usize / 2);
        if self.slots == 0 || self.asked > self.slots {
            self.active = None;
            return;
        }
        let count = self.slots as u32 * 2;
        enc.resolve_query_set(&q.set, 0..count, &q.resolve, 0);
        enc.copy_buffer_to_buffer(&q.resolve, 0, &q.ring[i].buf, 0, (count * wgpu::QUERY_SIZE) as u64);
        q.ring[i].slots = self.slots;
        q.ring[i].slot_pass[..self.slots].copy_from_slice(&self.slot_pass[..self.slots]);
    }

    /// Call after the frame's commands are submitted.
    pub(crate) fn end(&mut self) {
        let (Some(i), Some(q)) = (self.active.take(), &self.queries) else { return };
        let r = &q.ring[i];
        r.state.store(PENDING, Ordering::Release);
        let state = r.state.clone();
        let bytes = (r.slots * 2 * wgpu::QUERY_SIZE as usize) as u64;
        r.buf.slice(..bytes).map_async(wgpu::MapMode::Read, move |result| {
            state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
    }

    /// Waits for every frame still on its way back. For benchmarks and headless runs; it blocks.
    pub fn flush(&mut self, gpu: &Gpu) {
        if self.queries.is_none() {
            return;
        }
        let _ = gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        self.collect();
    }

    fn collect(&mut self) {
        let Some(q) = &self.queries else { return };
        for r in &q.ring {
            match r.state.load(Ordering::Acquire) {
                READY => {}
                FAILED => {
                    r.state.store(FREE, Ordering::Release);
                    continue;
                }
                _ => continue,
            }
            let mut frame = [0.0f32; MAX_PASSES];
            let bytes = (r.slots * 2 * wgpu::QUERY_SIZE as usize) as u64;
            if let Ok(view) = r.buf.slice(..bytes).get_mapped_range() {
                for (slot, pair) in view.as_chunks::<16>().0.iter().enumerate() {
                    let begin = u64::from_le_bytes(pair[..8].try_into().unwrap());
                    let end = u64::from_le_bytes(pair[8..].try_into().unwrap());
                    // A pass the driver did not time reports zero or an end before its beginning.
                    if begin != 0 && end > begin {
                        frame[r.slot_pass[slot] as usize] += ((end - begin) as f64 * q.period as f64 / 1e6) as f32;
                    }
                }
            }
            r.buf.unmap();
            r.state.store(FREE, Ordering::Release);

            self.frames += 1;
            self.totals.push(frame[..self.names.len()].iter().sum());
            for (i, row) in self.rows.iter_mut().enumerate().take(self.names.len()) {
                self.sum[i] += frame[i] as f64;
                self.smooth[i] = if self.frames == 1 { frame[i] } else { self.smooth[i] + (frame[i] - self.smooth[i]) * 0.1 };
                row.ms = self.smooth[i];
                row.mean_ms = (self.sum[i] / self.frames as f64) as f32;
            }
        }
    }
}

/// The benchmark report: mean milliseconds per pass, one line each.
impl std::fmt::Display for GpuTimer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.supported() {
            return writeln!(f, "gpu passes: not supported (this adapter has no timestamp queries)");
        }
        if self.frames == 0 {
            return writeln!(f, "gpu passes: nothing measured (turn on Settings::gpu_timings)");
        }
        writeln!(f, "gpu passes, mean of {} frames:", self.frames)?;
        for p in self.passes() {
            writeln!(f, "  {:<16}{:>7.3} ms", p.name, p.mean_ms)?;
        }
        writeln!(f, "  {:<16}{:>7.3} ms", "all passes", self.mean_total_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs one frame of `passes` passes and returns how many of them got a timestamp.
    fn frame(gpu: &Gpu, timer: &mut GpuTimer, passes: usize) -> usize {
        timer.begin(gpu, true);
        let timed = (0..passes).filter(|_| timer.pass(0).is_some()).count();
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        timer.resolve(&mut enc);
        gpu.queue.submit([enc.finish()]);
        timer.end();
        timed
    }

    #[test]
    fn every_pass_of_a_frame_is_timed_however_many_there_are() {
        let gpu = Gpu::headless().unwrap();
        if !gpu.timestamps {
            return;
        }
        let mut timer = GpuTimer::new(&gpu, &["pass"]);
        // The most the renderer runs today: two jump floods of 11 steps at a 2048-pixel internal image, and 28 others.
        assert_eq!(frame(&gpu, &mut timer, 50), 50);
        // A frame that needs more than the timer has room for is not reported. Once the frames
        // before it are read back, the timer has room for all of them.
        frame(&gpu, &mut timer, 200);
        timer.flush(&gpu);
        assert_eq!(frame(&gpu, &mut timer, 200), 200);
        timer.flush(&gpu);
        assert!(timer.frames() >= 2, "{} frames measured", timer.frames());
    }
}
