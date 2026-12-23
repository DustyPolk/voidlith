//! The renderer's bind group layouts, which never change, and its core pipelines, built in
//! `Pipelines::build` from the engine's shader text (SPEC.md section 10.4). Optional passes own
//! their own layouts and pipelines behind lazy adapters; rarely-used core sub-variants compile
//! lazily on first demand and are rebuilt on shader reload only when already active.

use super::engine_shaders::{Build, EngineShaders, Jobs, Slot};
use super::gpu::{Gpu, bgl_sampler, bgl_storage, bgl_tex, bgl_tex_dim, bgl_uniform, color_target};
use wgpu::ShaderStages as Stage;
use wgpu::TextureFormat as Fmt;

/// The layout of the sprite instance buffer (`SpriteInstance`), for every pipeline that draws sprites.
pub(crate) const INSTANCE_ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x2, 1 => Uint16x2, 2 => Uint8x4];

pub(crate) fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout { array_stride: 16, step_mode: wgpu::VertexStepMode::Instance, attributes: &INSTANCE_ATTRS }
}

fn uint_texture(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: Stage::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Uint, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

/// What the renderer's core bind groups and pipelines are built against. Made once.
pub(crate) struct Layouts {
    /// Group 0 of every pass.
    pub globals: wgpu::BindGroupLayout,
    pub sprite: wgpu::BindGroupLayout,
    /// Paint layers, group 2 of the passes that draw scene layers; `PaintLayers` made it.
    pub paint: wgpu::BindGroupLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub terrain: wgpu::BindGroupLayout,
    /// Moving Solids: their instances, mask pool, rank table and texels.
    #[cfg(feature = "gfx-world-mirrors")]
    pub solids: wgpu::BindGroupLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub tilemap: wgpu::BindGroupLayout,
    pub sdf: wgpu::BindGroupLayout,
    pub psim: wgpu::BindGroupLayout,
    pub pspawn: wgpu::BindGroupLayout,
    pub pburst: wgpu::BindGroupLayout,
    pub pdraw: wgpu::BindGroupLayout,
    pub light: wgpu::BindGroupLayout,
    pub light_terrain: wgpu::BindGroupLayout,
    pub bloom: wgpu::BindGroupLayout,
    pub rings: wgpu::BindGroupLayout,
    pub distort: wgpu::BindGroupLayout,
    pub composite: wgpu::BindGroupLayout,
    pub quant: wgpu::BindGroupLayout,
    pub upscale: wgpu::BindGroupLayout,
    /// The stamps drawn into paint chunks.
    pub paint_stamps: wgpu::BindGroupLayout,
    /// The light buffer, group 3 of the translucent pass.
    pub translucent_light: wgpu::BindGroupLayout,
    /// Per-material 256-byte `Params` uniform buffer (`@group(3) @binding(0)`).
    #[cfg(feature = "gfx-custom-shaders")]
    pub material_params: wgpu::BindGroupLayout,
    #[cfg(feature = "debug-overlay")]
    pub debug: wgpu::BindGroupLayout,
    /// The sprite passes without paint, the built-in opaque passes for sprites and tile
    /// layers, and the custom-material variants that add group 3 (`material_params`).
    pub sprite_pl: wgpu::PipelineLayout,
    pub sprite_paint_pl: wgpu::PipelineLayout,
    pub grass: wgpu::BindGroupLayout,
    pub grass_pl: wgpu::PipelineLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub tilemap_pl: wgpu::PipelineLayout,
    #[cfg(feature = "gfx-custom-shaders")]
    pub material_sprite_pl: wgpu::PipelineLayout,
    #[cfg(all(feature = "gfx-custom-shaders", feature = "gfx-world-mirrors"))]
    pub material_tile_pl: wgpu::PipelineLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub terrain_pl: wgpu::PipelineLayout,
    #[cfg(feature = "gfx-world-mirrors")]
    pub solids_pl: wgpu::PipelineLayout,
    pub translucent_pl: wgpu::PipelineLayout,
    pub psim_pl: wgpu::PipelineLayout,
    pub pspawn_pl: wgpu::PipelineLayout,
    pub pburst_pl: wgpu::PipelineLayout,
    pub pdraw_pl: wgpu::PipelineLayout,
}

impl Layouts {
    pub fn new(gpu: &Gpu) -> Layouts {
        let globals = gpu.layout("globals", &[bgl_uniform(0, Stage::VERTEX_FRAGMENT | Stage::COMPUTE)]);
        let array = wgpu::TextureViewDimension::D2Array;
        // The paint layers and the colour cycles (`paint_read.wgsl`).
        let paint = gpu.layout("paint", &[bgl_storage(0, Stage::FRAGMENT, true), bgl_tex_dim(1, Stage::FRAGMENT, false, array), bgl_uniform(2, Stage::FRAGMENT)]);
        let paint_stamps = gpu.layout("paint stamps", &[bgl_storage(0, Stage::VERTEX, true), bgl_tex_dim(1, Stage::FRAGMENT, false, array)]);
        let translucent_light = gpu.layout("translucent light", &[bgl_tex(0, Stage::FRAGMENT, false)]);
        #[cfg(feature = "gfx-custom-shaders")]
        let material_params = gpu.layout(
            "material params",
            &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: Stage::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(super::custom_material::MATERIAL_UNIFORM_BYTES as u64),
                },
                count: None,
            }],
        );
        #[cfg(feature = "debug-overlay")]
        let debug = gpu.layout("debug layer", &[bgl_uniform(0, Stage::VERTEX), bgl_storage(1, Stage::VERTEX_FRAGMENT, true), bgl_tex_dim(2, Stage::FRAGMENT, false, array)]);
        let sprite = gpu.layout(
            "sprites",
            &[
                bgl_storage(0, Stage::VERTEX_FRAGMENT, true),
                // The vertex stage reads a swaying sprite's amount from its effect entry.
                bgl_storage(1, Stage::VERTEX_FRAGMENT, true),
                bgl_tex_dim(2, Stage::FRAGMENT, true, wgpu::TextureViewDimension::D2Array),
                bgl_uniform(3, Stage::VERTEX),
                bgl_tex_dim(4, Stage::FRAGMENT, false, wgpu::TextureViewDimension::D2Array),
                bgl_tex(5, Stage::FRAGMENT, false),
                // Interactive `.sway()` foliage Push Field uniform and optional fluid velocity texture (ADR-0002).
                bgl_uniform(6, Stage::VERTEX),
                bgl_tex(7, Stage::VERTEX, false),
                // Atlas samplers: bilinear + mipmaps (8) and opt-in nearest (9).
                bgl_sampler(8, Stage::FRAGMENT),
                bgl_sampler(9, Stage::FRAGMENT),
            ],
        );
        #[cfg(feature = "gfx-world-mirrors")]
        let terrain = gpu.layout(
            "terrain",
            &[
                bgl_uniform(0, Stage::VERTEX_FRAGMENT),
                bgl_tex(1, Stage::FRAGMENT, false),
                bgl_tex(2, Stage::FRAGMENT, false),
                uint_texture(3),
                bgl_uniform(4, Stage::FRAGMENT),
                bgl_uniform(5, Stage::FRAGMENT),
            ],
        );
        #[cfg(feature = "gfx-world-mirrors")]
        let solids = gpu.layout(
            "solids",
            &[bgl_uniform(0, Stage::VERTEX_FRAGMENT), bgl_storage(1, Stage::FRAGMENT, true), bgl_storage(2, Stage::FRAGMENT, true), bgl_storage(3, Stage::FRAGMENT, true)],
        );
        #[cfg(feature = "gfx-world-mirrors")]
        let tilemap = gpu.layout(
            "tilemap",
            &[
                bgl_uniform(0, Stage::VERTEX_FRAGMENT),
                uint_texture(1),
                bgl_storage(2, Stage::FRAGMENT, true),
                bgl_tex_dim(3, Stage::FRAGMENT, false, wgpu::TextureViewDimension::D2Array),
                bgl_tex_dim(4, Stage::FRAGMENT, false, wgpu::TextureViewDimension::D2Array),
                // Animated tiles (SPEC 8.8): the index by sprite id, and the frames.
                bgl_storage(5, Stage::FRAGMENT, true),
                bgl_storage(6, Stage::FRAGMENT, true),
                // The chunk drawn (SPEC 8.8): its first cell, its size and the layer's reach.
                bgl_uniform(7, Stage::FRAGMENT),
            ],
        );
        let sdf = gpu.layout("sdf", &[bgl_tex(0, Stage::FRAGMENT, false), bgl_uniform(1, Stage::FRAGMENT)]);
        let psim = gpu.layout(
            "particle sim",
            &[
                bgl_storage(0, Stage::COMPUTE, false),
                bgl_uniform(1, Stage::COMPUTE),
                bgl_tex(2, Stage::COMPUTE, true),
                bgl_sampler(3, Stage::COMPUTE),
                bgl_uniform(4, Stage::COMPUTE),
                bgl_storage(5, Stage::COMPUTE, true),
                bgl_storage(6, Stage::COMPUTE, false),
                bgl_tex(7, Stage::COMPUTE, false),
            ],
        );
        let pspawn = gpu.layout(
            "particle spawn",
            &[
                bgl_storage(0, Stage::COMPUTE, false),
                bgl_uniform(1, Stage::COMPUTE),
                bgl_uniform(2, Stage::COMPUTE),
                bgl_storage(3, Stage::COMPUTE, true),
                bgl_tex_dim(4, Stage::COMPUTE, false, wgpu::TextureViewDimension::D2Array),
            ],
        );
        let pburst = gpu.layout("particle burst", &[bgl_storage(0, Stage::COMPUTE, false), bgl_uniform(1, Stage::COMPUTE)]);
        let pdraw_stages = Stage::VERTEX | Stage::FRAGMENT;
        let pdraw = gpu.layout(
            "particle draw",
            &[bgl_storage(0, pdraw_stages, true), bgl_uniform(1, pdraw_stages), bgl_storage(2, Stage::FRAGMENT, false), bgl_uniform(3, pdraw_stages)],
        );
        let light = gpu.layout(
            "light",
            &[
                bgl_uniform(0, Stage::FRAGMENT),
                bgl_tex(1, Stage::FRAGMENT, false),
                bgl_tex(2, Stage::FRAGMENT, false),
                bgl_tex(3, Stage::FRAGMENT, true),
                bgl_tex(4, Stage::FRAGMENT, false),
                bgl_sampler(5, Stage::FRAGMENT),
                bgl_storage(6, Stage::FRAGMENT, true),
                bgl_storage(7, Stage::FRAGMENT, true),
                bgl_tex(8, Stage::FRAGMENT, false),
                bgl_storage(9, Stage::FRAGMENT, true),
                bgl_tex_dim(10, Stage::FRAGMENT, false, wgpu::TextureViewDimension::D2Array),
            ],
        );
        let light_terrain = gpu.layout("light terrain", &[uint_texture(0), bgl_uniform(1, Stage::FRAGMENT), bgl_uniform(2, Stage::FRAGMENT), uint_texture(3), bgl_uniform(4, Stage::FRAGMENT)]);
        let textures = |label: &str, uniform: bool, count: u32| {
            let mut entries: Vec<wgpu::BindGroupLayoutEntry> = Vec::new();
            if uniform {
                entries.push(bgl_uniform(0, Stage::FRAGMENT));
            }
            let first = entries.len() as u32;
            entries.extend((first..first + count).map(|b| bgl_tex(b, Stage::FRAGMENT, false)));
            gpu.layout(label, &entries)
        };
        let bloom = textures("bloom", false, 2);
        let rings = gpu.layout("rings", &[bgl_uniform(0, Stage::FRAGMENT)]);
        let distort = textures("distort", true, 5);
        let composite = gpu.layout(
            "composite",
            &[
                bgl_tex(0, Stage::FRAGMENT, false),
                bgl_tex(1, Stage::FRAGMENT, false),
                bgl_tex(2, Stage::FRAGMENT, false),
                bgl_storage(3, Stage::FRAGMENT, true),
                bgl_tex(4, Stage::FRAGMENT, false),
                bgl_tex(5, Stage::FRAGMENT, false),
                bgl_uniform(6, Stage::FRAGMENT),
                uint_texture(7),
                bgl_tex(8, Stage::FRAGMENT, false),
                uint_texture(super::film::MARKS_BINDING),
            ],
        );
        let quant = gpu.layout(
            "quantize",
            &[
                bgl_tex(0, Stage::FRAGMENT, false),
                bgl_storage(1, Stage::FRAGMENT, true),
                bgl_tex(2, Stage::FRAGMENT, false),
                bgl_uniform(3, Stage::FRAGMENT),
                bgl_tex(4, Stage::FRAGMENT, false),
                bgl_tex(5, Stage::FRAGMENT, false),
                bgl_uniform(6, Stage::FRAGMENT),
                uint_texture(7),
                bgl_tex(8, Stage::FRAGMENT, false),
                bgl_tex(9, Stage::FRAGMENT, false),
                uint_texture(super::film::MARKS_BINDING),
            ],
        );
        let upscale = gpu.layout("upscale", &[bgl_uniform(0, Stage::FRAGMENT), bgl_tex(1, Stage::FRAGMENT, true), bgl_sampler(2, Stage::FRAGMENT), bgl_tex(3, Stage::FRAGMENT, true)]);
        let pipeline_layout = |label: &str, groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(|g| Some(*g)).collect();
            gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &groups, immediate_size: 0 })
        };
        let sprite_pl = pipeline_layout("sprite", &[&globals, &sprite]);
        // Only the opaque pass lays paint over sprites.
        let sprite_paint_pl = pipeline_layout("sprite", &[&globals, &sprite, &paint]);
        let grass = gpu.layout("grass", &[bgl_uniform(0, Stage::VERTEX)]);
        let grass_pl = pipeline_layout("grass", &[&globals, &sprite, &paint, &grass]);
        #[cfg(feature = "gfx-world-mirrors")]
        let tilemap_pl = pipeline_layout("tilemap", &[&globals, &tilemap, &paint]);
        #[cfg(feature = "gfx-custom-shaders")]
        let material_sprite_pl = pipeline_layout("material sprite", &[&globals, &sprite, &paint, &material_params]);
        #[cfg(all(feature = "gfx-custom-shaders", feature = "gfx-world-mirrors"))]
        let material_tile_pl = pipeline_layout("material tile", &[&globals, &tilemap, &paint, &material_params]);
        #[cfg(feature = "gfx-world-mirrors")]
        let terrain_pl = pipeline_layout("terrain", &[&globals, &terrain, &paint]);
        #[cfg(feature = "gfx-world-mirrors")]
        let solids_pl = pipeline_layout("solids", &[&globals, &solids]);
        let translucent_pl = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("translucent"),
            bind_group_layouts: &[Some(&globals), Some(&sprite), None, Some(&translucent_light)],
            immediate_size: 0,
        });
        let psim_pl = pipeline_layout("particle sim", &[&globals, &psim]);
        let pspawn_pl = pipeline_layout("particle spawn", &[&globals, &pspawn]);
        let pburst_pl = pipeline_layout("particle burst", &[&globals, &pburst]);
        let pdraw_pl = pipeline_layout("particle draw", &[&globals, &pdraw]);
        Layouts {
            paint_stamps,
            translucent_light,
            #[cfg(feature = "gfx-custom-shaders")]
            material_params,
            #[cfg(feature = "debug-overlay")]
            debug,
            translucent_pl,
            globals,
            sprite,
            paint,
            grass,
            grass_pl,
            #[cfg(feature = "gfx-world-mirrors")]
            terrain,
            #[cfg(feature = "gfx-world-mirrors")]
            solids,
            #[cfg(feature = "gfx-world-mirrors")]
            tilemap,
            sdf,
            psim,
            pspawn,
            pburst,
            pdraw,
            light,
            light_terrain,
            bloom,
            rings,
            distort,
            composite,
            quant,
            upscale,
            sprite_pl,
            sprite_paint_pl,
            #[cfg(feature = "gfx-world-mirrors")]
            tilemap_pl,
            #[cfg(feature = "gfx-custom-shaders")]
            material_sprite_pl,
            #[cfg(all(feature = "gfx-custom-shaders", feature = "gfx-world-mirrors"))]
            material_tile_pl,
            #[cfg(feature = "gfx-world-mirrors")]
            terrain_pl,
            #[cfg(feature = "gfx-world-mirrors")]
            solids_pl,
            psim_pl,
            pspawn_pl,
            pburst_pl,
            pdraw_pl,
        }
    }
}

/// Which lazy sub-variant pipelines should be built during `Pipelines::build` (all false at boot;
/// matches currently materialized `Option`s during shader hot-reload).
#[derive(Copy, Clone, Default)]
pub(crate) struct LazyMask {
    pub silhouette: bool,
    pub distort_sprite: bool,
    pub rings: bool,
    pub psim_splat: bool,
    pub psplat: bool,
    pub pspawn: bool,
    pub pburst: bool,
    pub pdraw_line: bool,
    pub presolve: bool,
    pub pdraw_additive_lines: bool,
    pub bloom_h: bool,
    pub bloom_v: bool,
    pub bloom_v_add: bool,
    pub paint: bool,
}

pub(crate) fn depth_state(write: bool, compare: wgpu::CompareFunction) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: Fmt::Depth24Plus,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

pub(crate) fn gbuffer_targets() -> [Option<wgpu::ColorTargetState>; 3] {
    [color_target(Fmt::Rgba8UnormSrgb), color_target(Fmt::Rgba8Unorm), color_target(Fmt::Rgba8Unorm)]
}

fn render_pipe(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    (vs, fs): (&str, &str),
    buffers: &[Option<wgpu::VertexBufferLayout>],
    topology: wgpu::PrimitiveTopology,
    depth: Option<wgpu::DepthStencilState>,
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some(vs), compilation_options: Default::default(), buffers },
        primitive: wgpu::PrimitiveState { topology, ..Default::default() },
        depth_stencil: depth,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module, entry_point: Some(fs), compilation_options: Default::default(), targets }),
        multiview_mask: None,
        cache: None,
    })
}

fn compute_pipe(device: &wgpu::Device, label: &str, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule, entry: &str) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

fn added_target() -> [Option<wgpu::ColorTargetState>; 1] {
    let plus = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    [Some(wgpu::ColorTargetState { format: Fmt::Rgba16Float, blend: Some(wgpu::BlendState { color: plus, alpha: plus }), write_mask: wgpu::ColorWrites::ALL })]
}

fn additive_particle_target() -> [Option<wgpu::ColorTargetState>; 1] {
    let plus = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    [Some(wgpu::ColorTargetState { format: Fmt::Rgba16Float, blend: Some(wgpu::BlendState { color: plus, alpha: keep }), write_mask: wgpu::ColorWrites::ALL })]
}

fn build_silhouette(device: &wgpu::Device, l: &Layouts, sprite_module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    let only = |format, write_mask| Some(wgpu::ColorTargetState { format, blend: None, write_mask });
    let instances = [Some(instance_layout())];
    render_pipe(
        device,
        "silhouettes",
        &l.sprite_paint_pl,
        sprite_module,
        ("vs", "fs_silhouette"),
        &instances,
        wgpu::PrimitiveTopology::TriangleStrip,
        Some(depth_state(false, wgpu::CompareFunction::Greater)),
        &[only(Fmt::Rgba8UnormSrgb, wgpu::ColorWrites::ALL), only(Fmt::Rgba8Unorm, wgpu::ColorWrites::empty()), only(Fmt::Rgba8Unorm, wgpu::ColorWrites::BLUE)],
    )
}

fn build_distort_sprite(device: &wgpu::Device, l: &Layouts, sprite_module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    let instances = [Some(instance_layout())];
    render_pipe(device, "distortion sprites", &l.sprite_pl, sprite_module, ("vs", "fs_distort"), &instances, wgpu::PrimitiveTopology::TriangleStrip, None, &added_target())
}

fn build_rings(b: &Build, l: &Layouts, distort_module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    b.fullscreen("rings", distort_module, "fs_rings", &[&l.globals, &l.rings], &added_target())
}

fn build_bloom_h(b: &Build, l: &Layouts, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    b.fullscreen("bloom h", module, "fs_h", &[&l.globals, &l.bloom], &[color_target(Fmt::Rgba16Float)])
}

fn build_bloom_v(b: &Build, l: &Layouts, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    b.fullscreen("bloom v", module, "fs_v", &[&l.globals, &l.bloom], &[color_target(Fmt::Rgba16Float)])
}

fn build_bloom_v_add(b: &Build, l: &Layouts, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    b.fullscreen("bloom v add", module, "fs_v_add", &[&l.globals, &l.bloom], &additive_particle_target())
}

/// Core pipelines of the renderer's own passes (SPEC 9.2), plus lazy sub-variant slots.
pub(crate) struct Pipelines {
    pub sprite: wgpu::RenderPipeline,
    pub silhouette: Option<wgpu::RenderPipeline>,
    pub overlay: wgpu::RenderPipeline,
    pub distort_sprite: Option<wgpu::RenderPipeline>,
    pub sdf_init: wgpu::RenderPipeline,
    pub sdf_step: wgpu::RenderPipeline,
    pub sdf_resolve: wgpu::RenderPipeline,
    pub psim: wgpu::ComputePipeline,
    /// The same step, in which every particle also offers its pixel a key: the last step of a
    /// frame that splats.
    pub psim_splat: Option<wgpu::ComputePipeline>,
    /// The points without a primitive each: every particle offers its pixel a key, then one
    /// triangle draws each pixel's winner. Takes the place of the point draw when many are
    /// alive. This pass offers the keys in a frame without a step.
    pub psplat: Option<wgpu::ComputePipeline>,
    /// Turns shattered sprites into particles; runs only in a frame where one was shattered.
    pub pspawn: Option<wgpu::ComputePipeline>,
    /// Expands GPU Particle Bursts; runs only in a frame where at least one burst was recorded.
    pub pburst: Option<wgpu::ComputePipeline>,
    pub pdraw: wgpu::RenderPipeline,
    /// The same draw as lines, over the streak slice.
    pub pdraw_line: Option<wgpu::RenderPipeline>,
    pub presolve: Option<wgpu::RenderPipeline>,
    /// Pass 9 additive particles onto HDR `lit[0]`, depth-tested with depth writes off.
    pub pdraw_additive_points: wgpu::RenderPipeline,
    /// Pass 9 additive particle streaks onto HDR `lit[0]`, depth-tested with depth writes off.
    pub pdraw_additive_lines: Option<wgpu::RenderPipeline>,
    pub light: wgpu::RenderPipeline,
    /// Horizontal bloom blur, built lazily when `Settings::bloom > 0.0`.
    pub bloom_h: Option<wgpu::RenderPipeline>,
    /// Vertical bloom blur into `bloom.b`, built lazily when `Settings::bloom > 0.0` with distortion active.
    pub bloom_v: Option<wgpu::RenderPipeline>,
    /// Additive vertical bloom blur directly onto `lit[0]`, built lazily when `Settings::bloom > 0.0` without distortion.
    pub bloom_v_add: Option<wgpu::RenderPipeline>,
    pub rings: Option<wgpu::RenderPipeline>,
    pub distort: wgpu::RenderPipeline,
    pub composite: wgpu::RenderPipeline,
    pub quant: wgpu::RenderPipeline,
    pub upscale: wgpu::RenderPipeline,
    /// The translucent pass (SPEC 8.7): alpha and additive, premultiplied; multiply.
    pub translucent: [wgpu::RenderPipeline; 2],
    /// Pixel-perfect primitives and ribbons: Pass 1 opaque and Pass 9 translucent.
    pub prim_opaque: wgpu::RenderPipeline,
    pub prim_trans_alpha: wgpu::RenderPipeline,
    pub prim_trans_mul: wgpu::RenderPipeline,
    /// Paint stamps, in the order of `PaintMode`, built lazily on first paint stamp.
    pub paint: Option<[wgpu::RenderPipeline; 4]>,
    #[cfg(feature = "debug-overlay")]
    pub debug: wgpu::RenderPipeline,
}

impl Pipelines {
    /// Captures which lazy sub-variant pipelines are currently compiled so shader reload rebuilds
    /// only active ones.
    #[cfg(feature = "gfx-hot-reload")]
    pub fn lazy_mask(&self) -> LazyMask {
        LazyMask {
            silhouette: self.silhouette.is_some(),
            distort_sprite: self.distort_sprite.is_some(),
            rings: self.rings.is_some(),
            psim_splat: self.psim_splat.is_some(),
            psplat: self.psplat.is_some(),
            pspawn: self.pspawn.is_some(),
            pburst: self.pburst.is_some(),
            pdraw_line: self.pdraw_line.is_some(),
            presolve: self.presolve.is_some(),
            pdraw_additive_lines: self.pdraw_additive_lines.is_some(),
            bloom_h: self.bloom_h.is_some(),
            bloom_v: self.bloom_v.is_some(),
            bloom_v_add: self.bloom_v_add.is_some(),
            paint: self.paint.is_some(),
        }
    }

    /// Total number of compiled GPU pipelines currently held by `Pipelines`.
    pub fn compiled_count(&self) -> usize {
        // Core always-compiled pipelines:
        // sprite(1), overlay(1), translucent(2), prims(3), sdf(3), psim(1), pdraw(1),
        // pdraw_additive_points(1), light(1), distort(1), composite(1), quant(1), upscale(1) = 18
        // (+ 1 debug when feature "debug-overlay" is enabled).
        let core = 18 + usize::from(cfg!(feature = "debug-overlay"));
        let lazy = usize::from(self.silhouette.is_some())
            + usize::from(self.distort_sprite.is_some())
            + usize::from(self.rings.is_some())
            + usize::from(self.psim_splat.is_some())
            + usize::from(self.psplat.is_some())
            + usize::from(self.pspawn.is_some())
            + usize::from(self.pburst.is_some())
            + usize::from(self.pdraw_line.is_some())
            + usize::from(self.presolve.is_some())
            + usize::from(self.pdraw_additive_lines.is_some())
            + usize::from(self.bloom_h.is_some())
            + usize::from(self.bloom_v.is_some())
            + usize::from(self.bloom_v_add.is_some())
            + if self.paint.is_some() { 4 } else { 0 };
        core + lazy
    }

    /// Builds core pipelines plus any lazy sub-variants requested in `mask`.
    pub fn build(b: &Build, l: &Layouts, output: Fmt, mask: LazyMask) -> Pipelines {
        let device = &b.gpu.device;
        let gbuffer = gbuffer_targets();
        let opaque_depth = depth_state(true, wgpu::CompareFunction::LessEqual);
        let trans_depth = depth_state(false, wgpu::CompareFunction::LessEqual);
        let rgba16 = [color_target(Fmt::Rgba16Float)];
        use wgpu::PrimitiveTopology::{LineList, PointList, TriangleList, TriangleStrip};

        let mut jobs = Jobs::default();
        let mut shared = |label: &'static str, files: &'static [&'static str]| jobs.add(move || b.module(label, files));
        let sprite_module = shared("sprite", &["material.wgsl", "paint_read.wgsl", "sprite.wgsl"]);
        let prim_module = shared("primitive", &["primitive.wgsl"]);
        let sdf_module = shared("sdf", &["sdf.wgsl"]);
        let psim_module = shared("particle sim", &["particle_sim.wgsl"]);
        let pspawn_module = (mask.pspawn || mask.pburst).then(|| shared("particle spawn", &["particle_spawn.wgsl"]));
        let pdraw_module = shared("particle draw", &["particle_draw.wgsl"]);
        let bloom_module = (mask.bloom_h || mask.bloom_v || mask.bloom_v_add).then(|| shared("bloom", &["bloom.wgsl"]));
        let distort_module = shared("distort", &["distort.wgsl"]);
        let quant_module = shared("quantize", &["film.wgsl", "palette_regions.wgsl", "quantize.wgsl"]);
        b.run(jobs);
        let (sprite_module, prim_module, sdf_module, psim_module, pdraw_module) =
            (sprite_module.take(), prim_module.take(), sdf_module.take(), psim_module.take(), pdraw_module.take());
        let pspawn_module = pspawn_module.map(Slot::take);
        let bloom_module = bloom_module.map(Slot::take);
        let (distort_module, quant_module) = (distort_module.take(), quant_module.take());

        let instances = [Some(instance_layout())];
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let sdf_layouts = [&l.globals, &l.sdf];
        let quant_layouts = [&l.globals, &l.quant];
        let pdraw_additive_blend = additive_particle_target();
        let mut jobs = Jobs::default();

        // Sprites.
        let sprite = jobs.add(|| render_pipe(device, "sprite", &l.sprite_paint_pl, &sprite_module, ("vs", "fs"), &instances, TriangleStrip, Some(opaque_depth.clone()), &gbuffer));
        let silhouette = mask.silhouette.then(|| jobs.add(|| build_silhouette(device, l, &sprite_module)));
        let premul = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let overlay_target = [Some(wgpu::ColorTargetState {
            format: Fmt::Rgba8UnormSrgb,
            blend: Some(wgpu::BlendState { color: premul, alpha: premul }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let overlay = jobs.add(|| render_pipe(device, "overlay", &l.sprite_pl, &sprite_module, ("vs", "fs_overlay"), &instances, TriangleStrip, None, &overlay_target));
        let distort_sprite = mask.distort_sprite.then(|| jobs.add(|| build_distort_sprite(device, l, &sprite_module)));
        let translucent = jobs.add(|| super::translucent::pipes(b.gpu, &sprite_module, &l.translucent_pl));

        // Pixel-perfect primitives and ribbons (Pass 1 opaque + Pass 9 translucent).
        let prim_verts = [Some(super::primitives::vertex_layout())];
        let prim_opaque = jobs.add(|| render_pipe(device, "primitives opaque", &l.sprite_pl, &prim_module, ("vs", "fs_opaque"), &prim_verts, TriangleList, Some(opaque_depth.clone()), &gbuffer));
        let prim_alpha_blend = [Some(wgpu::ColorTargetState {
            format: Fmt::Rgba16Float,
            blend: Some(wgpu::BlendState {
                color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
                alpha: keep,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let prim_mul_blend = [Some(wgpu::ColorTargetState {
            format: Fmt::Rgba16Float,
            blend: Some(wgpu::BlendState {
                color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add },
                alpha: keep,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let prim_trans_alpha = jobs.add(|| render_pipe(device, "primitives translucent alpha/add", &l.translucent_pl, &prim_module, ("vs", "fs_translucent"), &prim_verts, TriangleList, Some(trans_depth.clone()), &prim_alpha_blend));
        let prim_trans_mul = jobs.add(|| render_pipe(device, "primitives translucent multiply", &l.translucent_pl, &prim_module, ("vs", "fs_translucent_multiply"), &prim_verts, TriangleList, Some(trans_depth.clone()), &prim_mul_blend));

        // Distance field: init, log2(size) jump steps, resolve.
        let sdf_init = jobs.add(|| b.fullscreen("sdf init", &sdf_module, "fs_init", &sdf_layouts, &rgba16));
        let sdf_step = jobs.add(|| b.fullscreen("sdf step", &sdf_module, "fs_step", &sdf_layouts, &rgba16));
        let sdf_resolve = jobs.add(|| b.fullscreen("sdf resolve", &sdf_module, "fs_resolve", &sdf_layouts, &[color_target(Fmt::R16Float)]));

        // Particles.
        let psim = jobs.add(|| compute_pipe(device, "particle sim", &l.psim_pl, &psim_module, "sim"));
        let psim_splat = mask.psim_splat.then(|| jobs.add(|| compute_pipe(device, "particle sim and splat", &l.psim_pl, &psim_module, "sim_splat")));
        let psplat = mask.psplat.then(|| jobs.add(|| compute_pipe(device, "particle splat", &l.psim_pl, &psim_module, "splat")));
        let pspawn = mask.pspawn.then(|| {
            let m = pspawn_module.as_ref().unwrap();
            jobs.add(move || compute_pipe(device, "particle spawn", &l.pspawn_pl, m, "spawn"))
        });
        let pburst = mask.pburst.then(|| {
            let m = pspawn_module.as_ref().unwrap();
            jobs.add(move || compute_pipe(device, "particle burst", &l.pburst_pl, m, "burst"))
        });
        let pdraw = jobs.add(|| render_pipe(device, "particle draw", &l.pdraw_pl, &pdraw_module, ("vs", "fs"), &[], PointList, Some(opaque_depth.clone()), &gbuffer));
        let pdraw_line = mask.pdraw_line.then(|| jobs.add(|| render_pipe(device, "particle draw", &l.pdraw_pl, &pdraw_module, ("vs_line", "fs"), &[], LineList, Some(opaque_depth.clone()), &gbuffer)));
        let presolve = mask.presolve.then(|| jobs.add(|| render_pipe(device, "particle resolve", &l.pdraw_pl, &pdraw_module, ("fullscreen_vs", "fs_resolve"), &[], TriangleList, Some(opaque_depth.clone()), &gbuffer)));
        let pdraw_additive_points = jobs.add(|| render_pipe(device, "particle additive points", &l.pdraw_pl, &pdraw_module, ("vs_additive", "fs_additive"), &[], PointList, Some(trans_depth.clone()), &pdraw_additive_blend));
        let pdraw_additive_lines = mask.pdraw_additive_lines.then(|| jobs.add(|| render_pipe(device, "particle additive lines", &l.pdraw_pl, &pdraw_module, ("vs_line_additive", "fs_additive"), &[], LineList, Some(trans_depth.clone()), &pdraw_additive_blend)));

        // Direct lighting, bloom, distortion, composite, quantizer, upscale.
        let light = jobs.add(|| b.fullscreen("light", &b.module("light", &["light_cookie.wgsl", "light.wgsl"]), "fs", &[&l.globals, &l.light, &l.light_terrain], &rgba16));
        let bloom_h = mask.bloom_h.then(|| {
            let m = bloom_module.as_ref().unwrap();
            jobs.add(move || build_bloom_h(b, l, m))
        });
        let bloom_v = mask.bloom_v.then(|| {
            let m = bloom_module.as_ref().unwrap();
            jobs.add(move || build_bloom_v(b, l, m))
        });
        let bloom_v_add = mask.bloom_v_add.then(|| {
            let m = bloom_module.as_ref().unwrap();
            jobs.add(move || build_bloom_v_add(b, l, m))
        });
        let rings = mask.rings.then(|| jobs.add(|| build_rings(b, l, &distort_module)));
        let distort = jobs.add(|| b.fullscreen("distort", &distort_module, "fs", &[&l.globals, &l.distort], &rgba16));
        let composite = jobs.add(|| b.fullscreen("composite", &b.module("composite", &["film.wgsl", "palette_regions.wgsl", "composite.wgsl"]), "fs", &[&l.globals, &l.composite], &rgba16));
        let quant = jobs.add(|| b.fullscreen("quantize", &quant_module, "fs", &quant_layouts, &[color_target(Fmt::Rgba8UnormSrgb)]));
        let upscale = jobs.add(|| b.fullscreen_file("upscale", "upscale.wgsl", "fs", &[&l.globals, &l.upscale], &[color_target(output)]));
        let paint = mask.paint.then(|| jobs.add(|| super::paint::stamp_pipes(b, &l.globals, &l.paint_stamps)));
        #[cfg(feature = "debug-overlay")]
        let debug = jobs.add(|| super::debug_layer::pipe(b, &l.debug, output));
        b.run(jobs);

        Pipelines {
            sprite: sprite.take(),
            silhouette: silhouette.map(Slot::take),
            overlay: overlay.take(),
            distort_sprite: distort_sprite.map(Slot::take),
            sdf_init: sdf_init.take(),
            sdf_step: sdf_step.take(),
            sdf_resolve: sdf_resolve.take(),
            psim: psim.take(),
            psim_splat: psim_splat.map(Slot::take),
            psplat: psplat.map(Slot::take),
            pspawn: pspawn.map(Slot::take),
            pburst: pburst.map(Slot::take),
            pdraw: pdraw.take(),
            pdraw_line: pdraw_line.map(Slot::take),
            presolve: presolve.map(Slot::take),
            pdraw_additive_points: pdraw_additive_points.take(),
            pdraw_additive_lines: pdraw_additive_lines.map(Slot::take),
            light: light.take(),
            bloom_h: bloom_h.map(Slot::take),
            bloom_v: bloom_v.map(Slot::take),
            bloom_v_add: bloom_v_add.map(Slot::take),
            rings: rings.map(Slot::take),
            distort: distort.take(),
            composite: composite.take(),
            quant: quant.take(),
            upscale: upscale.take(),
            translucent: translucent.take(),
            prim_opaque: prim_opaque.take(),
            prim_trans_alpha: prim_trans_alpha.take(),
            prim_trans_mul: prim_trans_mul.take(),
            paint: paint.map(Slot::take),
            #[cfg(feature = "debug-overlay")]
            debug: debug.take(),
        }
    }

    pub fn ensure_silhouette(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.silhouette.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("sprite", &["material.wgsl", "paint_read.wgsl", "sprite.wgsl"]);
                build_silhouette(&b.gpu.device, l, &m)
            })
            .unwrap_or_else(|e| panic!("the silhouette shader does not compile: {e}"))
        })
    }

    pub fn ensure_distort_sprite(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.distort_sprite.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("sprite", &["material.wgsl", "paint_read.wgsl", "sprite.wgsl"]);
                build_distort_sprite(&b.gpu.device, l, &m)
            })
            .unwrap_or_else(|e| panic!("the distortion sprite shader does not compile: {e}"))
        })
    }

    pub fn ensure_rings(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.rings.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("distort", &["distort.wgsl"]);
                build_rings(b, l, &m)
            })
            .unwrap_or_else(|e| panic!("the distortion rings shader does not compile: {e}"))
        })
    }

    pub fn ensure_psim_splat(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::ComputePipeline {
        self.psim_splat.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle sim", &["particle_sim.wgsl"]);
                compute_pipe(&b.gpu.device, "particle sim and splat", &l.psim_pl, &m, "sim_splat")
            })
            .unwrap_or_else(|e| panic!("the particle sim_splat shader does not compile: {e}"))
        })
    }

    pub fn ensure_psplat(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::ComputePipeline {
        self.psplat.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle sim", &["particle_sim.wgsl"]);
                compute_pipe(&b.gpu.device, "particle splat", &l.psim_pl, &m, "splat")
            })
            .unwrap_or_else(|e| panic!("the particle splat shader does not compile: {e}"))
        })
    }

    pub fn ensure_pspawn(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::ComputePipeline {
        self.pspawn.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle spawn", &["particle_spawn.wgsl"]);
                compute_pipe(&b.gpu.device, "particle spawn", &l.pspawn_pl, &m, "spawn")
            })
            .unwrap_or_else(|e| panic!("the particle spawn shader does not compile: {e}"))
        })
    }

    pub fn ensure_pburst(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::ComputePipeline {
        self.pburst.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle spawn", &["particle_spawn.wgsl"]);
                compute_pipe(&b.gpu.device, "particle burst", &l.pburst_pl, &m, "burst")
            })
            .unwrap_or_else(|e| panic!("the particle burst shader does not compile: {e}"))
        })
    }

    pub fn ensure_pdraw_line(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.pdraw_line.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle draw", &["particle_draw.wgsl"]);
                render_pipe(&b.gpu.device, "particle draw", &l.pdraw_pl, &m, ("vs_line", "fs"), &[], wgpu::PrimitiveTopology::LineList, Some(depth_state(true, wgpu::CompareFunction::LessEqual)), &gbuffer_targets())
            })
            .unwrap_or_else(|e| panic!("the particle line shader does not compile: {e}"))
        })
    }

    pub fn ensure_presolve(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.presolve.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle draw", &["particle_draw.wgsl"]);
                render_pipe(&b.gpu.device, "particle resolve", &l.pdraw_pl, &m, ("fullscreen_vs", "fs_resolve"), &[], wgpu::PrimitiveTopology::TriangleList, Some(depth_state(true, wgpu::CompareFunction::LessEqual)), &gbuffer_targets())
            })
            .unwrap_or_else(|e| panic!("the particle resolve shader does not compile: {e}"))
        })
    }

    pub fn ensure_pdraw_additive_lines(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &wgpu::RenderPipeline {
        self.pdraw_additive_lines.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| {
                let m = b.module("particle draw", &["particle_draw.wgsl"]);
                render_pipe(&b.gpu.device, "particle additive lines", &l.pdraw_pl, &m, ("vs_line_additive", "fs_additive"), &[], wgpu::PrimitiveTopology::LineList, Some(depth_state(false, wgpu::CompareFunction::LessEqual)), &additive_particle_target())
            })
            .unwrap_or_else(|e| panic!("the particle additive lines shader does not compile: {e}"))
        })
    }

    pub fn ensure_bloom(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) {
        if self.bloom_h.is_some() && self.bloom_v.is_some() {
            return;
        }
        let need_h = self.bloom_h.is_none();
        let need_v = self.bloom_v.is_none();
        let (h, v) = Build::attempt(gpu, shaders, |b| {
            let m = b.module("bloom", &["bloom.wgsl"]);
            (need_h.then(|| build_bloom_h(b, l, &m)), need_v.then(|| build_bloom_v(b, l, &m)))
        })
        .unwrap_or_else(|e| panic!("the bloom shader does not compile: {e}"));
        if let Some(p) = h {
            self.bloom_h = Some(p);
        }
        if let Some(p) = v {
            self.bloom_v = Some(p);
        }
    }

    pub fn ensure_bloom_add(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) {
        if self.bloom_h.is_some() && self.bloom_v_add.is_some() {
            return;
        }
        let need_h = self.bloom_h.is_none();
        let need_v = self.bloom_v_add.is_none();
        let (h, v) = Build::attempt(gpu, shaders, |b| {
            let m = b.module("bloom", &["bloom.wgsl"]);
            (need_h.then(|| build_bloom_h(b, l, &m)), need_v.then(|| build_bloom_v_add(b, l, &m)))
        })
        .unwrap_or_else(|e| panic!("the bloom shader does not compile: {e}"));
        if let Some(p) = h {
            self.bloom_h = Some(p);
        }
        if let Some(p) = v {
            self.bloom_v_add = Some(p);
        }
    }

    pub fn ensure_paint(&mut self, gpu: &Gpu, shaders: &EngineShaders, l: &Layouts) -> &[wgpu::RenderPipeline; 4] {
        self.paint.get_or_insert_with(|| {
            Build::attempt(gpu, shaders, |b| super::paint::stamp_pipes(b, &l.globals, &l.paint_stamps))
                .unwrap_or_else(|e| panic!("the paint shader does not compile: {e}"))
        })
    }
}
