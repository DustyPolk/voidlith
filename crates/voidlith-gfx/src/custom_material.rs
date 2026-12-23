//! Custom materials (SPEC.md section 10.3): a WGSL function a game writes,
//! `fn material(in: MaterialIn) -> MaterialOut`, that takes the place of the body of the
//! sprite fragment shader, or of the tile shader's for a tile layer that names it.
//!
//! Each material owns a preallocated 256-byte Material Uniform (`Params`) buffer bound at
//! `@group(3) @binding(0)` when the WGSL defines `struct Params`, shared across frame sprites,
//! tile layers, and `StaticBatch` chunks. Sprites marked with `SpriteBuilder::material` are
//! recorded with the frame's others (or grouped by material in a `StaticBatch`). Before the
//! frame is drawn they are copied out, grouped by material, and hidden from the frame's own
//! draw (opacity 0, as the translucent pass does); in the opaque pass each material then
//! draws its sprites in one draw call, with a pipeline built from the game's text and the
//! engine's sprite shader. A tile layer with a material is drawn by that material's tile
//! pipeline instead of the plain one. A frame with no marked sprite draws nothing more.

use super::optional_pass::OptionalPass;
use super::frame::{MaterialUniformRequests, SpriteInstance};
#[cfg(feature = "gfx-custom-shaders")]
use bytemuck::Zeroable as _;
#[cfg(feature = "gfx-custom-shaders")]
use super::engine_shaders::EngineShaders;
use super::gpu::Gpu;
#[cfg(feature = "gfx-custom-shaders")]
use super::shader_source::{Expanded, ShaderSource};
#[cfg(feature = "gfx-custom-shaders")]
use voidlith_sim::shader_prep::{CUSTOM_MATERIAL_HINT, MaterialEngineSources, MaterialTarget, assemble_custom_material};
#[cfg(feature = "gfx-custom-shaders")]
use std::borrow::Cow;
#[cfg(feature = "gfx-custom-shaders")]
use wgpu::TextureFormat as Fmt;

/// How many materials a renderer holds (rule R6).
pub const MAX_MATERIALS: usize = 16;
/// The most bytes a Material Uniform (`Params` at `@group(3) @binding(0)`) can hold.
pub const MATERIAL_UNIFORM_BYTES: usize = 256;

/// Engine shader slices for `target` (`sprite.wgsl` or `tilemap.wgsl`) from the live
/// `EngineShaders` table (honouring hot-reloaded overrides).
#[cfg(feature = "gfx-custom-shaders")]
fn engine_sources<'a>(engine: &'a EngineShaders, target: MaterialTarget) -> MaterialEngineSources<'a> {
    MaterialEngineSources {
        common: engine.get("common.wgsl"),
        material: engine.get("material.wgsl"),
        paint_read: engine.get("paint_read.wgsl"),
        target: engine.get(target.shader_file()),
    }
}

pub use voidlith_sim::types::MaterialId;

/// A sprite of the frame drawn with a material: its index in the frame's sprites.
#[derive(Copy, Clone, Debug)]
pub(crate) struct MaterialMark {
    pub index: u32,
    pub material: MaterialId,
}

#[cfg(not(feature = "gfx-custom-shaders"))]
pub(crate) struct Materials;

#[cfg(not(feature = "gfx-custom-shaders"))]
const _: () = assert!(std::mem::size_of::<Materials>() == 0);

#[cfg(not(feature = "gfx-custom-shaders"))]
impl Materials {
    pub fn len(&self) -> usize {
        0
    }

    pub fn set_uniform_bytes(&self, _gpu: &Gpu, _id: MaterialId, _bytes: &[u8]) {}

    pub fn upload(&self, _gpu: &Gpu, _req: &MaterialUniformRequests) {}

    pub fn sprite_pipe_and_bg(&self, _id: MaterialId) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        None
    }

    #[cfg(feature = "gfx-world-mirrors")]
    pub fn tile_pipe_and_bg(&self, _id: MaterialId) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        None
    }

    pub fn count(&self) -> usize {
        0
    }

    pub fn prepare(&mut self, _gpu: &Gpu, _sprites: &mut [SpriteInstance], _marked: &[MaterialMark]) {}

    pub fn draw(&self, _pass: &mut wgpu::RenderPass) {}
}

#[cfg(not(feature = "gfx-custom-shaders"))]
impl OptionalPass for Materials {}

#[cfg(feature = "gfx-custom-shaders")]
struct Entry {
    /// Where its text came from, read again when one of its files is saved.
    src: ShaderSource,
    sprite: wgpu::RenderPipeline,
    #[cfg(feature = "gfx-world-mirrors")]
    tile: wgpu::RenderPipeline,
    /// Preallocated 256-byte Material Uniform buffer (`@group(3) @binding(0)`), zero-initialized.
    uniform: wgpu::Buffer,
    /// Preallocated bind group binding `uniform` at `@group(3) @binding(0)`.
    bind: wgpu::BindGroup,
}

#[cfg(feature = "gfx-custom-shaders")]
impl Entry {
    /// Draws with `pipes` from now on.
    #[cfg(any(feature = "gfx-hot-reload", feature = "sim-actors"))]
    fn install(&mut self, pipes: BuiltPipes) {
        self.sprite = pipes.sprite;
        #[cfg(feature = "gfx-world-mirrors")]
        {
            self.tile = pipes.tile;
        }
    }
}

/// What a material's pipelines are built against: the opaque pass's layouts for sprites and
/// tile layers with group 3 (`material_params`).
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) struct Layouts {
    pub sprite: wgpu::PipelineLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub tile: wgpu::PipelineLayout,
}

/// The renderer's materials and this frame's sprites drawn with them.
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) struct Materials {
    entries: Vec<Entry>,
    layouts: Layouts,
    params_layout: wgpu::BindGroupLayout,
    capacity: usize,
    buf: Option<wgpu::Buffer>,
    /// The marked sprites of this frame, grouped by material, and where each group lies.
    instances: Vec<SpriteInstance>,
    ranges: [(u32, u32); MAX_MATERIALS],
}

#[cfg(feature = "gfx-custom-shaders")]
impl Materials {
    pub fn new(layouts: Layouts, params_layout: wgpu::BindGroupLayout, capacity: usize) -> Materials {
        Materials {
            entries: Vec::new(),
            layouts,
            params_layout,
            capacity,
            buf: None,
            instances: Vec::new(),
            ranges: [(0, 0); MAX_MATERIALS],
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The material compiled under `name`, if there is one.
    pub fn find(&self, name: &str) -> Option<MaterialId> {
        self.entries.iter().position(|e| e.src.name() == name).map(|i| MaterialId(i as u16))
    }

    /// Compiles a material and keeps it, or returns why it cannot: a full table or the
    /// compiler's message, with the file and line where it gives them.
    pub fn add(&mut self, gpu: &Gpu, engine: &EngineShaders, mut src: ShaderSource) -> Result<MaterialId, String> {
        if self.entries.len() == MAX_MATERIALS {
            return Err(format!("material refused: {}: all {MAX_MATERIALS} materials are in use", src.name()));
        }
        let pipes = src.read().and_then(|text| build(gpu, engine, &self.layouts, &text)).map_err(|e| format!("material refused: {e}"))?;
        if self.buf.is_none() {
            self.buf = Some(gpu.buffer("material instances", (self.capacity.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX));
            self.instances.reserve(self.capacity);
        }
        let uniform = gpu.uniform_buffer(src.name(), MATERIAL_UNIFORM_BYTES as u64);
        let bind = gpu.bind(src.name(), &self.params_layout, &[uniform.as_entire_binding()]);
        self.entries.push(Entry {
            src,
            sprite: pipes.sprite,
            #[cfg(feature = "gfx-world-mirrors")]
            tile: pipes.tile,
            uniform,
            bind,
        });
        Ok(MaterialId(self.entries.len() as u16 - 1))
    }

    /// Compiles `src` in the place of material `id`'s shader, which stays, with the
    /// compiler's message returned, if `src` is refused.
    #[cfg(feature = "sim-actors")]
    pub fn replace(&mut self, gpu: &Gpu, engine: &EngineShaders, id: MaterialId, mut src: ShaderSource) -> Result<(), String> {
        let pipes = src.read().and_then(|text| build(gpu, engine, &self.layouts, &text))?;
        let Some(e) = self.entries.get_mut(id.0 as usize) else { return Err("no such material".into()) };
        e.src = src;
        e.install(pipes);
        Ok(())
    }

    /// Compiles again each material one of whose files was saved since it was last read, or
    /// every one if `all` (the engine's sprite or tile shader changed), pushing its name to
    /// `done`, or the message to `failed` while its old pipelines stay.
    #[cfg(feature = "gfx-hot-reload")]
    pub fn reload(&mut self, gpu: &Gpu, engine: &EngineShaders, all: bool, done: &mut Vec<String>, failed: &mut Vec<(String, String)>) {
        for e in self.entries.iter_mut().filter(|e| all || e.src.changed()) {
            match e.src.read().and_then(|text| build(gpu, engine, &self.layouts, &text)) {
                Ok(pipes) => {
                    e.install(pipes);
                    done.push(e.src.name().to_string());
                }
                Err(msg) => failed.push((e.src.name().to_string(), format!("material not reloaded, the old one stays: {msg}"))),
            }
        }
    }

    /// Writes up to `MATERIAL_UNIFORM_BYTES` bytes into material `id`'s uniform buffer,
    /// zero-padding any trailing bytes. Out-of-range ids are ignored.
    pub fn set_uniform_bytes(&self, gpu: &Gpu, id: MaterialId, bytes: &[u8]) {
        let Some(e) = self.entries.get(id.0 as usize) else { return };
        let mut padded = [0u8; MATERIAL_UNIFORM_BYTES];
        let n = bytes.len().min(MATERIAL_UNIFORM_BYTES);
        padded[..n].copy_from_slice(&bytes[..n]);
        gpu.queue.write_buffer(&e.uniform, 0, &padded);
    }

    /// Uploads every Material Uniform set on this frame (zero work when none were set).
    pub fn upload(&self, gpu: &Gpu, req: &MaterialUniformRequests) {
        if req.set == 0 {
            return;
        }
        for (i, e) in self.entries.iter().enumerate() {
            if req.set & (1 << i) != 0 {
                gpu.queue.write_buffer(&e.uniform, 0, &req.uniforms[i]);
            }
        }
    }

    /// The sprite pipeline and Material Uniform bind group for material `id`, if it exists.
    pub fn sprite_pipe_and_bg(&self, id: MaterialId) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        self.entries.get(id.0 as usize).map(|e| (&e.sprite, &e.bind))
    }

    /// The tile pipeline and Material Uniform bind group for material `id`, if it exists.
    #[cfg(feature = "gfx-world-mirrors")]
    pub fn tile_pipe_and_bg(&self, id: MaterialId) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)> {
        self.entries.get(id.0 as usize).map(|e| (&e.tile, &e.bind))
    }

    /// How many sprites the last frame drew with a material.
    pub fn count(&self) -> usize {
        self.instances.len()
    }

    /// Copies the `marked` sprites out of `sprites`, grouped by material, and leaves each one
    /// in `sprites` with opacity 0, which the frame's own draw skips. A sprite already at
    /// opacity 0, such as a translucent one, is left out, and so is one whose material does
    /// not exist. Nothing grows: the frame holds at most the capacity.
    pub fn prepare(&mut self, gpu: &Gpu, sprites: &mut [SpriteInstance], marked: &[MaterialMark]) {
        self.instances.clear();
        self.ranges = [(0, 0); MAX_MATERIALS];
        if marked.is_empty() {
            return;
        }
        let n = self.entries.len();
        let drawn = |m: &MaterialMark, sprites: &[SpriteInstance]| (m.material.0 as usize) < n && sprites[m.index as usize].opacity != 0;
        let mut count = [0u32; MAX_MATERIALS];
        for m in marked.iter().filter(|m| drawn(m, sprites)) {
            count[m.material.0 as usize] += 1;
        }
        let mut start = 0;
        for (r, c) in self.ranges.iter_mut().zip(count) {
            *r = (start, start);
            start += c;
        }
        self.instances.resize(start as usize, SpriteInstance::zeroed());
        for m in marked {
            if !drawn(m, sprites) {
                continue;
            }
            let inst = &mut sprites[m.index as usize];
            let r = &mut self.ranges[m.material.0 as usize];
            self.instances[r.1 as usize] = *inst;
            r.1 += 1;
            inst.opacity = 0;
        }
        if let Some(buf) = &self.buf {
            gpu.queue.write_buffer(buf, 0, bytemuck::cast_slice(&self.instances));
        }
    }

    /// Draws this frame's sprites with a material, one draw call per material that has any.
    /// The opaque pass's bind groups 0 to 2 are set by the caller.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let Some(buf) = &self.buf else { return };
        if self.instances.is_empty() {
            return;
        }
        pass.set_vertex_buffer(0, buf.slice(..));
        for (e, &(a, b)) in self.entries.iter().zip(&self.ranges) {
            if b > a {
                pass.set_pipeline(&e.sprite);
                pass.set_bind_group(3, &e.bind, &[]);
                pass.draw(0..4, a..b);
            }
        }
    }
}

#[cfg(feature = "gfx-custom-shaders")]
impl OptionalPass for Materials {
    fn pipeline_count(&self) -> usize {
        self.entries.len() * (1 + usize::from(cfg!(feature = "gfx-world-mirrors")))
    }
}

#[cfg(feature = "gfx-custom-shaders")]
struct BuiltPipes {
    sprite: wgpu::RenderPipeline,
    #[cfg(feature = "gfx-world-mirrors")]
    tile: wgpu::RenderPipeline,
}

/// Builds a material's sprite (and tile when `gfx-world-mirrors` is enabled) pipelines from its
/// text, or says why it cannot.
#[cfg(feature = "gfx-custom-shaders")]
fn build(gpu: &Gpu, engine: &EngineShaders, layouts: &Layouts, src: &Expanded) -> Result<BuiltPipes, String> {
    let (name, source) = (src.name(), src.text.as_str());
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = |label: &str, target: MaterialTarget| {
        let full = assemble_custom_material(source, target, engine_sources(engine, target));
        gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(Cow::Owned(full)) })
    };
    let sprite_module = module(name, MaterialTarget::Sprite);
    #[cfg(feature = "gfx-world-mirrors")]
    let tile_module = module(name, MaterialTarget::Tile);
    let gbuffer = [Fmt::Rgba8UnormSrgb, Fmt::Rgba8Unorm, Fmt::Rgba8Unorm].map(|f| Some(wgpu::ColorTargetState::from(f)));
    let depth = Some(wgpu::DepthStencilState {
        format: Fmt::Depth24Plus,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: Default::default(),
        bias: Default::default(),
    });
    let instances = super::pipelines::instance_layout();
    let pipe = |module: &wgpu::ShaderModule, layout: &wgpu::PipelineLayout, buffers: &[Option<wgpu::VertexBufferLayout>], topology| {
        gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(layout),
            vertex: wgpu::VertexState { module, entry_point: Some("vs"), compilation_options: Default::default(), buffers },
            primitive: wgpu::PrimitiveState { topology, ..Default::default() },
            depth_stencil: depth.clone(),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module, entry_point: Some("fs_material"), compilation_options: Default::default(), targets: &gbuffer }),
            multiview_mask: None,
            cache: None,
        })
    };
    let sprite = pipe(&sprite_module, &layouts.sprite, &[Some(instances)], wgpu::PrimitiveTopology::TriangleStrip);
    #[cfg(feature = "gfx-world-mirrors")]
    let tile = pipe(&tile_module, &layouts.tile, &[], wgpu::PrimitiveTopology::TriangleList);
    // Both modules hold the game's text first, so its own mistakes are found in the first.
    #[cfg(feature = "gfx-world-mirrors")]
    super::custom::check(CUSTOM_MATERIAL_HINT, src, scope, &[&sprite_module, &tile_module])?;
    #[cfg(not(feature = "gfx-world-mirrors"))]
    super::custom::check(CUSTOM_MATERIAL_HINT, src, scope, &[&sprite_module])?;
    Ok(BuiltPipes {
        sprite,
        #[cfg(feature = "gfx-world-mirrors")]
        tile,
    })
}
