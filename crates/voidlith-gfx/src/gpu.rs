//! Device setup and small helpers shared by every pass.

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: wgpu::AdapterInfo,
    /// Whether passes can be timed with timestamp queries (section 18). Optional: not every adapter has them.
    pub timestamps: bool,
    /// Whether this device supports loading build-time precompiled SPIR-V engine shaders via
    /// Vulkan `PASSTHROUGH_SHADERS`.
    #[cfg(feature = "gfx-precompiled-spirv")]
    pub(crate) passthrough_shaders: bool,
}

pub struct Tex {
    pub tex: wgpu::Texture,
    pub view: wgpu::TextureView,
}

/// Exact GPU memory footprint in bytes of a 2D texture (or 2D texture array) from its dimensions and format.
pub(crate) fn tex_vram_bytes(tex: &wgpu::Texture) -> u64 {
    let bpp: u64 = match tex.format() {
        wgpu::TextureFormat::R8Unorm | wgpu::TextureFormat::R8Uint => 1,
        wgpu::TextureFormat::R16Float => 2,
        wgpu::TextureFormat::R32Float
        | wgpu::TextureFormat::Rgba8Unorm
        | wgpu::TextureFormat::Rgba8UnormSrgb
        | wgpu::TextureFormat::Bgra8Unorm
        | wgpu::TextureFormat::Bgra8UnormSrgb
        | wgpu::TextureFormat::Depth24Plus
        | wgpu::TextureFormat::R32Uint => 4,
        wgpu::TextureFormat::Rg32Float | wgpu::TextureFormat::Rgba16Float => 8,
        wgpu::TextureFormat::Rgba32Float => 16,
        other => other.block_copy_size(None).unwrap_or(4) as u64,
    };
    tex.width() as u64 * tex.height() as u64 * tex.depth_or_array_layers() as u64 * bpp
}

/// Shared 1×1 stand-in textures bound in place of unallocated optional render targets.
pub(crate) struct Standins {
    pub rgba16f: Tex,
    pub r8unorm: Tex,
    pub r8uint: Tex,
    pub rg32f: Tex,
}

impl Standins {
    pub(crate) fn new(gpu: &Gpu) -> Standins {
        use wgpu::TextureFormat as Fmt;
        Standins {
            rgba16f: gpu.tex("standin rgba16f", 1, 1, Fmt::Rgba16Float),
            r8unorm: gpu.tex("standin r8unorm", 1, 1, Fmt::R8Unorm),
            r8uint: gpu.tex("standin r8uint", 1, 1, Fmt::R8Uint),
            rg32f: gpu.tex("standin rg32f", 1, 1, Fmt::Rg32Float),
        }
    }
}

/// Depth value matching `shaders/sprite.wgsl` and `shaders/primitive.wgsl` for `(layer, order = 0)`.
#[inline]
pub(crate) fn layer_depth(layer: u8) -> f32 {
    1.0 - (layer as f32 / 256.0) * 0.999 - 0.0005
}

pub use voidlith_sim::types::MAX_TEXTURE_SIDE;

/// Instance flags for creating a `wgpu::Instance`.
///
/// In pure precompiled SPIR-V builds (`gfx-precompiled-spirv` without `wgpu-wgsl`), clears
/// `VALIDATION_INDIRECT_CALL` because voidlith issues no indirect draws or dispatches and
/// keeping it enabled would compile wgpu-core's internal WGSL validation shaders at boot
/// (and panic if wgpu-core is built without `wgsl`).
pub fn instance_flags() -> wgpu::InstanceFlags {
    #[allow(unused_mut)]
    let mut flags = wgpu::InstanceDescriptor::new_without_display_handle().flags;
    #[cfg(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl")))]
    {
        flags.remove(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL);
    }
    flags
}

/// The error `Gpu::headless` returns under `VOIDLITH_NO_GPU`. `scripts/no-gpu-tests.mjs`
/// matches this text to tell a test skipped for want of a GPU from one that failed.
const NO_GPU: &str = "VOIDLITH_NO_GPU is set: no GPU device is made";

impl Gpu {
    pub fn from_adapter(adapter: &wgpu::Adapter) -> Result<Gpu, String> {
        pollster::block_on(Gpu::from_adapter_async(adapter))
    }

    /// The same, awaited: in a browser nothing may block, so the window loop awaits this
    /// there.
    pub async fn from_adapter_async(adapter: &wgpu::Adapter) -> Result<Gpu, String> {
        let info = adapter.get_info();
        let adapter_features = adapter.features();
        // Optional features the engine asks for; everything else is WebGPU core.
        #[allow(unused_mut)]
        let mut features = adapter_features & wgpu::Features::TIMESTAMP_QUERY;
        let timestamps = features.contains(wgpu::Features::TIMESTAMP_QUERY);
        #[cfg(feature = "gfx-precompiled-spirv")]
        let passthrough_shaders = {
            let supports_spirv = info.backend == wgpu::Backend::Vulkan && adapter_features.contains(wgpu::Features::PASSTHROUGH_SHADERS);
            if supports_spirv {
                features |= wgpu::Features::PASSTHROUGH_SHADERS;
            } else {
                #[cfg(not(feature = "wgpu-wgsl"))]
                return Err(format!(
                    "GPU adapter '{}' ({:?}) does not support Vulkan PASSTHROUGH_SHADERS required by `gfx-precompiled-spirv` without `wgpu-wgsl`",
                    info.name, info.backend
                ));
            }
            supports_spirv
        };
        // In a browser, the most the adapter allows: WebGPU's own defaults are below some of
        // what the engine binds.
        let required_limits = if cfg!(target_arch = "wasm32") { adapter.limits() } else { wgpu::Limits::default() };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor { label: Some("voidlith"), required_features: features, required_limits, ..Default::default() })
            .await
            .map_err(|e| format!("no usable GPU device: {e}"))?;
        Ok(Gpu {
            device,
            queue,
            info,
            timestamps,
            #[cfg(feature = "gfx-precompiled-spirv")]
            passthrough_shaders,
        })
    }

    /// Forces the WGSL shader adapter on this device when both `gfx-precompiled-spirv` and
    /// `wgpu-wgsl` are compiled in (for SPIR-V vs WGSL parity tests).
    #[cfg(all(feature = "gfx-precompiled-spirv", feature = "wgpu-wgsl"))]
    #[doc(hidden)]
    pub fn disable_precompiled_spirv(&mut self) {
        self.passthrough_shaders = false;
    }

    /// A device with no window, for tests and tools. With `VOIDLITH_NO_GPU` set it makes
    /// none and returns `NO_GPU` at once: `scripts/no-gpu-tests.mjs` counts those tests as skipped.
    pub fn headless() -> Result<Gpu, String> {
        if std::env::var_os("VOIDLITH_NO_GPU").is_some() {
            return Err(NO_GPU.into());
        }
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.flags = instance_flags();
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        Gpu::from_adapter(&adapter)
    }

    /// A device that draws nothing, for a game's tests on a machine with no GPU: wgpu's noop
    /// backend. Every call a real device takes succeeds on it, so a `Renderer` is made and a
    /// frame is recorded as on a real one, and nothing reaches a graphics driver: no pixel is
    /// written. Reading pixels back from it panics (`read_texture`, `read_buffer`). It does
    /// not look at `VOIDLITH_NO_GPU`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn noop() -> Result<Gpu, String> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.flags = wgpu::InstanceFlags::empty();
        desc.backends = wgpu::Backends::NOOP;
        desc.backend_options.noop = wgpu::NoopBackendOptions { enable: true, features: Some(wgpu::Features::empty()), ..Default::default() };
        let adapter = pollster::block_on(wgpu::Instance::new(desc).request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("no noop adapter: {e}"))?;
        Gpu::from_adapter(&adapter)
    }

    /// Whether this is the device of `Gpu::noop`, which draws nothing.
    pub fn is_noop(&self) -> bool {
        self.info.backend == wgpu::Backend::Noop
    }

    fn assert_draws(&self) {
        assert!(!self.is_noop(), "pixels were asked of a device that draws nothing (`Gpu::noop`, `HeadlessGame::without_gpu`): assert on the game's state there, and make the game with `HeadlessGame::new` to assert on a picture");
    }

    pub fn tex(&self, label: &str, w: u32, h: u32, format: wgpu::TextureFormat) -> Tex {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        Tex { tex, view }
    }

    pub fn uniform_buffer(&self, label: &str, size: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn buffer(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn layout(&self, label: &str, entries: &[wgpu::BindGroupLayoutEntry]) -> wgpu::BindGroupLayout {
        self.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
    }

    pub fn bind(
        &self,
        label: &str,
        layout: &wgpu::BindGroupLayout,
        resources: &[wgpu::BindingResource],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = resources
            .iter()
            .enumerate()
            .map(|(i, r)| wgpu::BindGroupEntry { binding: i as u32, resource: r.clone() })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
    }

    /// `bind` for a layout whose binding numbers are not 0, 1, 2 and on: each resource with
    /// its number.
    pub fn bind_at(&self, label: &str, layout: &wgpu::BindGroupLayout, resources: &[(u32, wgpu::BindingResource)]) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = resources.iter().map(|(binding, r)| wgpu::BindGroupEntry { binding: *binding, resource: r.clone() }).collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
    }

    /// Reads the first `size` bytes of a buffer made with `COPY_SRC` back to the CPU. Slow;
    /// for tests only. Panics on the device of `Gpu::noop`.
    pub fn read_buffer(&self, src: &wgpu::Buffer, size: u64) -> Vec<u8> {
        self.assert_draws();
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(src, 0, &buf, 0, size);
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("readback map failed"));
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .expect("device poll failed");
        let data = buf.slice(..).get_mapped_range().expect("readback range");
        data.to_vec()
    }

    /// Reads an RGBA8 texture back to the CPU. Slow; for tests and screenshots only.
    pub fn read_rgba8(&self, tex: &wgpu::Texture) -> Vec<u8> {
        self.read_texture(tex, 4)
    }

    /// Reads a texture of `bytes` bytes a texel back to the CPU, rows packed. Slow; for tests.
    /// Panics on the device of `Gpu::noop`.
    pub fn read_texture(&self, tex: &wgpu::Texture, bytes: u32) -> Vec<u8> {
        self.assert_draws();
        let (w, h) = (tex.width(), tex.height());
        let row = (w * bytes).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("readback map failed"));
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .expect("device poll failed");
        let data = buf.slice(..).get_mapped_range().expect("readback range");
        let mut out = Vec::with_capacity((w * h * bytes) as usize);
        for y in 0..h {
            let start = (y * row) as usize;
            out.extend_from_slice(&data[start..start + (w * bytes) as usize]);
        }
        out
    }
}

pub fn color_target(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })
}

pub fn bgl_uniform(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub fn bgl_storage(binding: u32, visibility: wgpu::ShaderStages, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub fn bgl_tex(binding: u32, visibility: wgpu::ShaderStages, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    bgl_tex_dim(binding, visibility, filterable, wgpu::TextureViewDimension::D2)
}

pub fn bgl_tex_dim(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filterable: bool,
    dim: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: dim,
            multisampled: false,
        },
        count: None,
    }
}

pub fn bgl_sampler(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

pub fn color_attachment(view: &wgpu::TextureView, clear: Option<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
            store: wgpu::StoreOp::Store,
        },
    })
}

/// wgpu copies a pass's label into two allocations for each pass.
#[doc(hidden)]
pub fn pass_label(label: &str) -> Option<&str> {
    cfg!(debug_assertions).then_some(label)
}

/// Runs a full-screen triangle render pass, clearing `target` to black and binding `globals` as
/// group 0 and `bg` as group 1.
#[doc(hidden)]
pub fn fullscreen_pass(
    enc: &mut wgpu::CommandEncoder,
    label: &str,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
    target: &wgpu::TextureView,
    pipe: &wgpu::RenderPipeline,
    globals: &wgpu::BindGroup,
    bg: &wgpu::BindGroup,
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: crate::gpu::pass_label(label),
        color_attachments: &[color_attachment(target, Some(wgpu::Color::BLACK))],
        timestamp_writes,
        ..Default::default()
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, globals, &[]);
    pass.set_bind_group(1, bg, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_texture_side_limit_is_the_one_the_device_is_asked_for() {
        assert_eq!(super::MAX_TEXTURE_SIDE, wgpu::Limits::default().max_texture_dimension_2d);
    }
}
