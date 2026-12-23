//! Signed distance field pass by jump flooding (SPEC.md section 9.3).
//!
//! Owns the jump-flood init, step, and resolve bind groups and uniforms while borrowing shared
//! intermediate render targets (`&Targets`). Also exposes `encode_jfa` and `seeds_final` so the
//! global illumination pass reuses the same jump-flood steps and final seed texture without
//! duplicating bind groups.

use super::Targets;
use super::gpu::{Gpu, Tex, fullscreen_pass};
use super::pipelines::Pipelines;
use super::timing::GpuTimer;

/// Creates the 16-byte jump-step uniform buffer used by `shaders/sdf.wgsl`.
pub(crate) fn jump_buf(gpu: &Gpu, step: f32) -> wgpu::Buffer {
    let b = gpu.uniform_buffer("jump", 16);
    gpu.queue.write_buffer(&b, 0, bytemuck::cast_slice(&[step, 0.0, 0.0, 0.0]));
    b
}

/// The jump-flooding distance field pass.
pub(crate) struct SdfPass {
    init_bg: wgpu::BindGroup,
    step_bgs: Vec<wgpu::BindGroup>,
    resolve_bg: wgpu::BindGroup,
    seeds_final_idx: usize,
    /// The last `frame_no` in which the scene distance field ran.
    last_frame: u64,
}

impl SdfPass {
    pub(crate) fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, internal: (u32, u32)) -> SdfPass {
        let (iw, ih) = internal;
        let jump_count = (iw.max(ih) as f32).log2().ceil() as u32;
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }

        let init_bg = gpu.bind("sdf init", layout, &[view(&t.material), jump_buf(gpu, 0.0).as_entire_binding()]);
        let step_bgs: Vec<wgpu::BindGroup> = (0..jump_count)
            .map(|i| {
                let step = (1u32 << (jump_count - 1 - i)) as f32;
                gpu.bind("sdf step", layout, &[view(&t.seed[(i % 2) as usize]), jump_buf(gpu, step).as_entire_binding()])
            })
            .collect();
        let seeds_final_idx = (jump_count % 2) as usize;
        let resolve_bg = gpu.bind("sdf resolve", layout, &[view(&t.seed[seeds_final_idx]), jump_buf(gpu, 0.0).as_entire_binding()]);

        SdfPass { init_bg, step_bgs, resolve_bg, seeds_final_idx, last_frame: 0 }
    }

    /// The seed texture that holds the final jump-flood result (`t.seed[jump_count % 2]`).
    /// Shared by `LightPass` and `GiPass`.
    pub(crate) fn seeds_final<'a>(&self, t: &'a Targets) -> &'a Tex {
        &t.seed[self.seeds_final_idx]
    }

    /// Whether the scene distance field ran on `frame_no`.
    #[cfg(feature = "gfx-inspect")]
    pub(crate) fn ran_on(&self, frame_no: u64) -> bool {
        frame_no > 0 && self.last_frame == frame_no
    }

    /// Encodes the scene distance field pass (init from `t.material`, jump-flood steps, resolve to
    /// `t.sdf`) and records that it ran on `frame_no`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipes: &Pipelines,
        globals: &wgpu::BindGroup,
        t: &Targets,
        frame_no: u64,
    ) {
        self.encode_jfa(
            enc,
            timer,
            row,
            pipes,
            globals,
            &pipes.sdf_init,
            &self.init_bg,
            &t.sdf.view,
            t,
            ("sdf init", "sdf step", "sdf resolve"),
        );
        self.last_frame = frame_no;
    }

    /// Runs a full jump-flood pass using a custom init pipeline/bind-group (`init_pipe`, `init_bg`)
    /// into `t.seed[0]`, followed by this pass's prebuilt jump-flood steps and resolve into
    /// `out_view`. Reused by the global illumination pass for `t.gi_sdf`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_jfa(
        &self,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipes: &Pipelines,
        globals: &wgpu::BindGroup,
        init_pipe: &wgpu::RenderPipeline,
        init_bg: &wgpu::BindGroup,
        out_view: &wgpu::TextureView,
        t: &Targets,
        labels: (&str, &str, &str),
    ) {
        fullscreen_pass(enc, labels.0, timer.pass(row), &t.seed[0].view, init_pipe, globals, init_bg);
        for (i, bg) in self.step_bgs.iter().enumerate() {
            fullscreen_pass(enc, labels.1, timer.pass(row), &t.seed[(i + 1) % 2].view, &pipes.sdf_step, globals, bg);
        }
        fullscreen_pass(enc, labels.2, timer.pass(row), out_view, &pipes.sdf_resolve, globals, &self.resolve_bg);
    }
}
