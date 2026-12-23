//! The translucent pass (SPEC 8.7, pass 9 of 9.2): sprites with soft alpha, blended over the
//! lit image after the opaque scene, the lighting and the fluid. They are recorded with the
//! frame's other sprites and marked (`SpriteBuilder::translucent`); before the frame is drawn
//! they are copied out, hidden from the opaque pass, sorted back to front on the CPU by a
//! radix sort, and drawn depth-tested but not depth-written: alpha and additive sprites by
//! one pipeline, premultiplied, multiply ones by another, one draw call for each run of
//! sprites that one pipeline draws. A frame with none runs no pass.

use super::atlas::{Atlas, Sprite};
use super::frame::{FLIP_Y, SpriteInstance};
use super::gpu::Gpu;
use glam::Vec2;
use wgpu::TextureFormat as Fmt;

/// How a translucent sprite mixes with what is behind it (`SpriteBuilder::translucent`).
/// `a` is the texel's alpha times the sprite's opacity.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Blend {
    /// Over what is behind it: `sprite × a + behind × (1 − a)`. Smoke, mist, soft shadows.
    Alpha,
    /// Adds its light: `behind + sprite × a`. Glows, sparks, fire.
    Additive,
    /// Filters what is behind it like coloured glass: `behind × mix(1, sprite, a)`. The
    /// sprite's colour is used as it is, not lit: the light behind it already is.
    Multiply,
}

impl Blend {
    /// The number the shader reads: 0 alpha, 1 additive, 2 multiply.
    fn code(self) -> u32 {
        self as u32
    }
}

/// A sprite of the frame marked translucent: its index in the frame's sprites, and its blend.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Marked {
    pub index: u32,
    pub blend: Blend,
}

/// The layer depth of the opaque pass (SPEC 8.2), `layer + frac`, as a key that sorts the
/// same way: a smaller key is farther away. It repeats the sprite vertex shader's sum, so
/// the order is the order the depth test sees: `order` breaks ties on a normal layer, and on
/// a y-sorted one (`layer[2]`) the sprite's base row on screen does, squeezed as there.
/// `extent` is the sprite's size and pivot; `origin` the world position of the internal
/// image's first pixel, `internal_h` its height.
pub(crate) fn depth_key(inst: &SpriteInstance, layer: [f32; 4], extent: Option<((u32, u32), (i32, i32))>, origin: Vec2, internal_h: f32, zoom: f32, pixel_snap: bool) -> u32 {
    let mut frac = inst.order as f32 / 256.0;
    if layer[2] > 0.5 {
        let ((_, h), (_, py)) = extent.unwrap_or(((0, 0), (0, 0)));
        let pivot_y = if inst.flags & FLIP_Y != 0 { h as f32 - py as f32 } else { py as f32 };
        let z = zoom.max(1e-3);
        let top = if pixel_snap {
            ((inst.pos[1] + 0.5).floor() - (origin.y * layer[1] + 0.5).floor() - pivot_y) * z
        } else {
            (inst.pos[1] - origin.y * layer[1] - pivot_y) * z
        };
        let base = (top + h as f32 * z) / internal_h;
        frac = (0.5 + (base - 0.5) * 0.3).clamp(0.0, 0.996) + inst.order as f32 / 65536.0;
    }
    // Positive floats sort as their bits do.
    (inst.layer as f32 + frac).to_bits()
}

/// Sorts `order` to list the indices of `keys` by key, smallest first, keeping equal keys in
/// the order they came: a radix sort from the lowest byte up, four passes through `scratch`;
/// a pass in which every key has the same byte is skipped. Neither list grows past the
/// capacity it has when `keys` fits in it.
fn radix_sort(keys: &[u32], order: &mut Vec<u32>, scratch: &mut Vec<u32>) {
    let n = keys.len();
    order.clear();
    order.extend(0..n as u32);
    scratch.clear();
    scratch.resize(n, 0);
    for shift in [0, 8, 16, 24] {
        let mut start = [0u32; 256];
        for &k in keys {
            start[((k >> shift) & 255) as usize] += 1;
        }
        if start.iter().any(|&c| c as usize == n) {
            continue;
        }
        let mut sum = 0;
        for c in start.iter_mut() {
            (*c, sum) = (sum, sum + *c);
        }
        for &i in order.iter() {
            let b = ((keys[i as usize] >> shift) & 255) as usize;
            scratch[start[b] as usize] = i;
            start[b] += 1;
        }
        std::mem::swap(order, scratch);
    }
}

/// A frame's translucent sprites, back to front, in lists of fixed capacity.
pub(crate) struct Sorted {
    staged: Vec<(SpriteInstance, Blend)>,
    keys: Vec<u32>,
    order: Vec<u32>,
    scratch: Vec<u32>,
    /// In drawing order, farthest first, with each one's `Blend::code`.
    pub instances: Vec<SpriteInstance>,
    pub blends: Vec<u32>,
}

impl Sorted {
    pub fn new(capacity: usize) -> Sorted {
        Sorted {
            staged: Vec::with_capacity(capacity),
            keys: Vec::with_capacity(capacity),
            order: Vec::with_capacity(capacity),
            scratch: Vec::with_capacity(capacity),
            instances: Vec::with_capacity(capacity),
            blends: Vec::with_capacity(capacity),
        }
    }

    /// Copies the `marked` sprites out of `sprites`, sorted by `key`, and leaves each one in
    /// `sprites` with opacity 0, which the opaque pass skips without drawing a pixel. The
    /// frame holds at most the capacity, so nothing grows.
    pub fn sort(&mut self, sprites: &mut [SpriteInstance], marked: &[Marked], key: impl Fn(&SpriteInstance) -> u32) {
        self.staged.clear();
        self.keys.clear();
        for m in marked {
            let inst = &mut sprites[m.index as usize];
            self.staged.push((*inst, m.blend));
            self.keys.push(key(inst));
            inst.opacity = 0;
        }
        radix_sort(&self.keys, &mut self.order, &mut self.scratch);
        self.instances.clear();
        self.blends.clear();
        for &i in &self.order {
            let (inst, blend) = self.staged[i as usize];
            self.instances.push(inst);
            self.blends.push(blend.code());
        }
    }

    /// The runs of sprites, in drawing order, that one pipeline draws, one draw call each:
    /// multiply sprites, or alpha and additive ones, which share a pipeline. True for a run of
    /// multiply sprites.
    pub fn runs(&self) -> impl Iterator<Item = (bool, std::ops::Range<u32>)> + '_ {
        let multiply = Blend::Multiply.code();
        let mut at = 0;
        std::iter::from_fn(move || {
            let first = *self.blends.get(at)? == multiply;
            let start = at;
            while self.blends.get(at).is_some_and(|&b| (b == multiply) == first) {
                at += 1;
            }
            Some((first, start as u32..at as u32))
        })
    }
}

/// The pass's buffers of instances and of their blends, and the light it reads. Its
/// pipelines, one for alpha and additive sprites and one for multiply ones, are built with the
/// renderer's others (`pipes`).
pub(crate) struct TranslucentPass {
    buf: wgpu::Buffer,
    blend_buf: wgpu::Buffer,
    light: wgpu::BindGroup,
    pub sorted: Sorted,
}

/// The pass's pipelines from the sprite shader `module`, whose vertex stage places the quads
/// as for the opaque pass and whose translucent fragment stages read the light buffer, bound
/// as group 3. The lit image is `rgba16float`, the depth `depth24plus`.
pub(crate) fn pipes(gpu: &Gpu, module: &wgpu::ShaderModule, layout: &wgpu::PipelineLayout) -> [wgpu::RenderPipeline; 2] {
    use wgpu::{BlendComponent, BlendFactor as F, BlendOperation};
    let blend = |src_factor, dst_factor| BlendComponent { src_factor, dst_factor, operation: BlendOperation::Add };
    // The lit image's alpha is left as it is.
    let keep = blend(F::Zero, F::One);
    let instances = super::pipelines::instance_layout();
    let blends = wgpu::VertexBufferLayout { array_stride: 4, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![3 => Uint32] };
    let pipe = |label: &str, entry: &str, color: BlendComponent| {
        gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState { module, entry_point: Some("vs_translucent"), compilation_options: Default::default(), buffers: &[Some(instances.clone()), Some(blends.clone())] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: Fmt::Depth24Plus,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: Fmt::Rgba16Float,
                    blend: Some(wgpu::BlendState { color, alpha: keep }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    [
        pipe("translucent alpha and additive", "fs_translucent", blend(F::One, F::OneMinusSrcAlpha)),
        pipe("translucent multiply", "fs_translucent_multiply", blend(F::Zero, F::Src)),
    ]
}

impl TranslucentPass {
    /// `light` is the light buffer, bound with `light_layout` as group 3.
    pub fn new(gpu: &Gpu, light_layout: &wgpu::BindGroupLayout, light: &wgpu::TextureView, capacity: usize) -> TranslucentPass {
        let light = gpu.bind("translucent light", light_layout, &[wgpu::BindingResource::TextureView(light)]);
        let buf = gpu.buffer("translucent instances", (capacity.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX);
        let blend_buf = gpu.buffer("translucent blends", (capacity.max(1) * 4) as u64, wgpu::BufferUsages::VERTEX);
        TranslucentPass { buf, blend_buf, light, sorted: Sorted::new(capacity) }
    }

    /// Takes the frame's translucent sprites out of the opaque pass, sorts them back to front
    /// and uploads them. Call before `sprites` goes to the graphics card.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(&mut self, gpu: &Gpu, sprites: &mut [SpriteInstance], marked: &[Marked], atlas: &Atlas, layers: &[[f32; 4]], origin: Vec2, internal_h: f32, zoom: f32, pixel_snap: bool) {
        self.sorted.sort(sprites, marked, |inst| depth_key(inst, layers[inst.layer as usize], atlas.extent(Sprite(inst.sprite)), origin, internal_h, zoom, pixel_snap));
        if !self.sorted.instances.is_empty() {
            gpu.queue.write_buffer(&self.buf, 0, bytemuck::cast_slice(&self.sorted.instances));
            gpu.queue.write_buffer(&self.blend_buf, 0, bytemuck::cast_slice(&self.sorted.blends));
        }
    }

    /// How many translucent sprites the last frame drew.
    pub fn count(&self) -> usize {
        self.sorted.instances.len()
    }

    /// Group 3 bind group holding the scene light buffer, shared with translucent primitives.
    pub fn light_bg(&self) -> &wgpu::BindGroup {
        &self.light
    }

    /// Draws the sorted sprites inside an already-begun translucent render pass.
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, pipes: &'a [wgpu::RenderPipeline; 2], globals: &'a wgpu::BindGroup, sprite: &'a wgpu::BindGroup) {
        if self.count() == 0 {
            return;
        }
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, sprite, &[]);
        pass.set_bind_group(3, &self.light, &[]);
        pass.set_vertex_buffer(0, self.buf.slice(..));
        pass.set_vertex_buffer(1, self.blend_buf.slice(..));
        for (multiply, range) in self.sorted.runs() {
            pass.set_pipeline(&pipes[multiply as usize]);
            pass.draw(0..4, range);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }
    struct Counting;
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }
    #[global_allocator]
    static GLOBAL: Counting = Counting;

    /// Allocations recorded on this thread by the lib test crate's counting global allocator.
    pub(crate) fn alloc_count() -> u64 {
        ALLOCATIONS.with(|c| c.get())
    }

    fn inst(layer: u8, order: u8, sprite: u16) -> SpriteInstance {
        SpriteInstance { pos: [0.0; 2], sprite, fx: 0, layer, order, flags: 0, opacity: 200 }
    }

    #[test]
    fn the_radix_sort_orders_by_key_and_keeps_ties_in_recorded_order() {
        let keys = [5u32, 0x0300_0001, 2, 5, 0x0300_0000, 0, 0xffff_ffff, 2];
        let (mut order, mut scratch) = (Vec::with_capacity(8), Vec::with_capacity(8));
        radix_sort(&keys, &mut order, &mut scratch);
        assert_eq!(order, [5, 2, 7, 0, 3, 4, 1, 6]);
    }

    #[test]
    fn sprites_sort_back_to_front_by_layer_then_order_and_leave_the_opaque_pass() {
        let mut sprites = vec![inst(9, 0, 1), inst(3, 7, 2), inst(250, 0, 3), inst(3, 2, 4), inst(9, 0, 5)];
        let marked: Vec<Marked> = [0, 1, 3, 4].iter().map(|&index| Marked { index, blend: Blend::Alpha }).collect();
        let layers = [[1.0, 1.0, 0.0, 0.0]; 256];
        let mut s = Sorted::new(8);
        s.sort(&mut sprites, &marked, |i| depth_key(i, layers[i.layer as usize], None, Vec2::ZERO, 100.0, 1.0, true));
        let ids: Vec<u16> = s.instances.iter().map(|i| i.sprite).collect();
        assert_eq!(ids, [4, 2, 1, 5], "layer 3 order 2, layer 3 order 7, then layer 9 in recorded order");
        assert!(s.instances.iter().all(|i| i.opacity == 200), "the drawn copies keep their opacity");
        let left: Vec<u8> = sprites.iter().map(|i| i.opacity).collect();
        assert_eq!(left, [0, 0, 200, 0, 0], "only the marked sprites are hidden from the opaque pass");
    }

    #[test]
    fn on_a_y_sorted_layer_the_lower_base_is_nearer() {
        let layer = [1.0, 1.0, 1.0, 0.0];
        let at = |y: f32| SpriteInstance { pos: [0.0, y], ..inst(4, 0, 0) };
        let key = |i: &SpriteInstance| depth_key(i, layer, Some(((8, 8), (0, 0))), Vec2::ZERO, 100.0, 1.0, true);
        assert!(key(&at(10.0)) < key(&at(40.0)));
        assert!(key(&at(40.0)) < depth_key(&inst(5, 0, 0), layer, Some(((8, 8), (0, 0))), Vec2::ZERO, 100.0, 1.0, true), "a higher layer is nearer still");
    }

    #[test]
    fn runs_group_alpha_with_additive_and_multiply_apart() {
        let mut sprites: Vec<SpriteInstance> = (0..7).map(|i| inst(i, 0, i as u16)).collect();
        let blends = [Blend::Alpha, Blend::Additive, Blend::Alpha, Blend::Multiply, Blend::Multiply, Blend::Additive, Blend::Alpha];
        let marked: Vec<Marked> = blends.iter().enumerate().map(|(i, &blend)| Marked { index: i as u32, blend }).collect();
        let mut s = Sorted::new(8);
        s.sort(&mut sprites, &marked, |i| i.layer as u32);
        let runs: Vec<_> = s.runs().collect();
        assert_eq!(runs, [(false, 0..3), (true, 3..5), (false, 5..7)]);
        assert_eq!(s.blends, [0, 1, 0, 2, 2, 1, 0]);
    }

    #[test]
    fn sorting_4096_translucent_sprites_allocates_nothing_once_warm() {
        const N: usize = 4096;
        let mut sprites: Vec<SpriteInstance> = (0..N).map(|i| SpriteInstance { pos: [(i % 300) as f32, (i / 300) as f32], ..inst((i * 7 % 256) as u8, (i % 13) as u8, 0) }).collect();
        let marked: Vec<Marked> = (0..N as u32).map(|index| Marked { index, blend: [Blend::Alpha, Blend::Additive, Blend::Multiply][index as usize % 3] }).collect();
        let mut layers = [[1.0, 1.0, 0.0, 0.0]; 256];
        layers[7][2] = 1.0;
        let mut s = Sorted::new(N);
        let key = |i: &SpriteInstance| depth_key(i, layers[i.layer as usize], Some(((6, 6), (3, 3))), Vec2::new(-32.0, -32.0), 244.0, 1.0, true);
        s.sort(&mut sprites, &marked, key);
        let before = ALLOCATIONS.with(|c| c.get());
        for _ in 0..5 {
            s.sort(&mut sprites, &marked, key);
            assert!(s.runs().count() >= 3);
        }
        let after = ALLOCATIONS.with(|c| c.get());
        assert_eq!(after - before, 0, "sorting allocated {} times", after - before);
        assert!(s.instances.windows(2).all(|w| key(&w[0]) <= key(&w[1])), "back to front");
    }
}
