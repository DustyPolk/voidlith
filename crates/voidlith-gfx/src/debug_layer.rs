use super::font::FontId;
use super::frame::Frame;
use voidlith_sim::color::Color;
use glam::{UVec2, Vec2};

#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub(crate) use gpu_side::{DebugInstance, DebugLayer, pipe};

/// A debug instance's sprite word holds the atlas sprite's id plus one (0 is a plain
/// rectangle) in its low bits, and the text scale above them. The shader gets the same two
/// numbers as `SPRITE_ID_MASK` and `SPRITE_SCALE_SHIFT`.
#[cfg(feature = "debug-overlay")]
const SPRITE_SCALE_SHIFT: u32 = 24;
#[cfg(feature = "debug-overlay")]
const SPRITE_ID_MASK: u32 = (1 << SPRITE_SCALE_SHIFT) - 1;
// Kept in lockstep with `crates/voidlith-gfx/build.rs::DEBUG_LAYER_CONSTS`.
#[cfg(feature = "debug-overlay")]
const _: () = assert!(SPRITE_SCALE_SHIFT == 24 && SPRITE_ID_MASK == 16_777_215);

#[cfg(feature = "debug-overlay")]
fn sprite_word(sprite_id: u32, scale: u32) -> u32 {
    (sprite_id + 1) | scale << SPRITE_SCALE_SHIFT
}

pub(crate) fn debug_scale_for(window: UVec2) -> u32 {
    ((window.y + 180) / 360).clamp(1, 8)
}

/// The most boxes in world space a frame can put on the debug layer: one for each object of
/// a level the Object Editor shows (SPEC 18.7), and the actor inspector's. A box asked for
/// past that is not drawn, and `Frame::debug_box` says so: the Object Editor counts those and
/// shows the count in its tab's message row.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub const MAX_DEBUG_BOXES: usize = 256;

/// The most texts anchored in world space a frame can put on the debug layer.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub const MAX_DEBUG_LABELS: usize = 256;

/// A box in world space on the debug layer. Its four edges hold their place in the list from
/// when it was asked for, so that what was drawn after it stays on top, and are put in window
/// pixels once the frame's view is known (`place_boxes`).
#[cfg(feature = "debug-overlay")]
#[derive(Copy, Clone)]
#[doc(hidden)]
pub struct DebugBox {
    at: usize,
    min: Vec2,
    max: Vec2,
    color: Color,
}

/// Text anchored at a world point on the debug layer: its glyphs, `from..to` in the list,
/// were laid out from the window's corner and are moved by where the anchor is in the window
/// once the frame's view is known (`place_boxes`).
#[cfg(feature = "debug-overlay")]
#[derive(Copy, Clone)]
#[doc(hidden)]
pub struct DebugLabel {
    from: usize,
    to: usize,
    anchor: Vec2,
}

/// Puts each box's edges, a line one debug scale thick just outside it, where `to_window`
/// maps its corners, and moves each label's glyphs by where its anchor is in the window: the
/// view of the frame being drawn, so that boxes and labels keep up with a moving camera.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub fn place_boxes(data: &mut super::frame::FrameData, to_window: impl Fn(Vec2) -> Vec2) {
    let t = debug_scale_for(data.window) as f32;
    for b in &data.debug_boxes {
        let (lo, hi) = (to_window(b.min).round(), to_window(b.max).round());
        let (w, h) = (hi.x - lo.x + 2.0 * t, hi.y - lo.y);
        let edges = [
            (Vec2::new(lo.x - t, lo.y - t), Vec2::new(w, t)),
            (Vec2::new(lo.x - t, hi.y), Vec2::new(w, t)),
            (Vec2::new(lo.x - t, lo.y), Vec2::new(t, h)),
            (Vec2::new(hi.x, lo.y), Vec2::new(t, h)),
        ];
        for (i, (pos, size)) in edges.into_iter().enumerate() {
            data.debug[b.at + i] = DebugInstance::new(pos, [size.x as u16, size.y as u16], b.color, 0);
        }
    }
    for l in &data.debug_labels {
        let by = to_window(l.anchor).round();
        for g in &mut data.debug[l.from..l.to] {
            g.shift(by);
        }
    }
}

#[cfg(feature = "debug-overlay")]
pub(crate) fn reserve(data: &mut super::frame::FrameData, n: usize) -> Option<usize> {
    let at = data.debug.len();
    if at + n > data.debug.capacity() {
        data.dropped += 1;
        return None;
    }
    for _ in 0..n {
        data.debug.push(DebugInstance::new(Vec2::ZERO, [0, 0], Color::BLACK, 0));
    }
    Some(at)
}

#[cfg(feature = "debug-overlay")]
pub(crate) fn set_rect(data: &mut super::frame::FrameData, at: usize, pos: Vec2, size: Vec2, color: Color) {
    let pos = pos.round();
    data.debug[at] = DebugInstance::new(pos, [size.x.clamp(0.0, 65535.0) as u16, size.y.clamp(0.0, 65535.0) as u16], color, 0);
}

impl Frame<'_> {
    /// The window's size in pixels as of the last rendered frame; the virtual size before the first.
    pub fn window_size(&self) -> UVec2 {
        self.d.window
    }

    /// The whole-number scale of debug drawing: the window's height over 360 pixels, rounded, 1 to 8.
    pub fn debug_scale(&self) -> u32 {
        debug_scale_for(self.d.window)
    }
}

#[cfg(feature = "debug-overlay")]
impl Frame<'_> {
    /// A filled rectangle on the debug layer at `pos`, `size` window pixels. Opaque, drawn after
    /// the upscale and never quantized (SPEC 18.4). Counted in `dropped` when the list is full.
    pub fn debug_rect(&mut self, pos: Vec2, size: Vec2, color: Color) {
        if size.x < 1.0 || size.y < 1.0 {
            return;
        }
        let at = pos.round();
        self.push_debug(DebugInstance::new(at, [size.x as u16, size.y as u16], color, 0));
    }

    /// An atlas sprite on the debug layer, its top-left corner at `pos` window pixels, each of
    /// its pixels `scale` window pixels wide (1 to 255), its colour times `color` (white keeps
    /// it), pixels under half opacity left out. Opaque and never quantized, as `debug_rect`.
    #[doc(hidden)]
    pub fn debug_sprite(&mut self, sprite: super::atlas::Sprite, pos: Vec2, scale: u32, color: Color) {
        self.push_debug(DebugInstance::new(pos.round(), [0, 0], color, sprite_word(sprite.0 as u32, scale.clamp(1, 255))));
    }

    /// Text on the debug layer at `debug_scale`, `pos` the top left of the first line in window
    /// pixels; `\n` starts a new line. Returns the width of the widest line in window pixels.
    pub fn debug_text(&mut self, font: FontId, pos: Vec2, text: &str, color: Color) -> f32 {
        let scale = self.debug_scale();
        let s = scale as f32;
        let font = Self::font_of(&self.d.fonts, font);
        let (mut pen, mut top, mut prev, mut widest) = (0.0f32, pos.y, None, 0.0f32);
        let mut lost = 0;
        for c in text.chars() {
            if c == '\n' {
                (pen, top, prev) = (0.0, top + font.line_height() * s, None);
                continue;
            }
            if let Some(p) = prev {
                pen += font.kern(p, c) as f32;
            }
            let g = font.glyph(c);
            if let Some(sprite) = g.sprite {
                let at = Vec2::new(pos.x + (pen + g.offset.0 as f32) * s, top + g.offset.1 as f32 * s).round();
                let list = &mut self.d.debug;
                if list.len() < list.capacity() {
                    list.push(DebugInstance::new(at, [0, 0], color, sprite_word(sprite.0 as u32, scale)));
                } else {
                    lost += 1;
                }
            }
            pen += g.advance as f32;
            widest = widest.max(pen);
            prev = Some(c);
        }
        self.d.dropped += lost;
        widest * s
    }

    /// How wide `debug_text` would draw `text`, to where its last glyph ends, in window pixels. Shorter than the width `debug_text` returns by the last glyph's side space.
    #[doc(hidden)]
    pub fn debug_text_ink_width(&self, font: FontId, text: &str) -> f32 {
        Self::font_of(&self.d.fonts, font).width(text) * self.debug_scale() as f32
    }

    /// A box round the world rectangle `min` to `max` on the debug layer, under what is drawn
    /// on the layer after it. Nothing when the list or the boxes are full: false then.
    #[doc(hidden)]
    pub fn debug_box(&mut self, min: Vec2, max: Vec2, color: Color) -> bool {
        let d = &mut *self.d;
        let room = d.debug_boxes.len() < MAX_DEBUG_BOXES && d.debug.len() + 4 <= d.debug.capacity();
        if room {
            d.debug_boxes.push(DebugBox { at: d.debug.len(), min, max, color });
            for _ in 0..4 {
                d.debug.push(DebugInstance::new(Vec2::ZERO, [0, 0], color, 0));
            }
        }
        room
    }

    /// Text on the debug layer as `debug_text` draws it, but `offset` window pixels from where
    /// the world point `anchor` is in the window, so that it keeps up with a moving camera as a
    /// `debug_box` does. Nothing when the labels are full.
    #[doc(hidden)]
    pub fn debug_label(&mut self, font: FontId, anchor: Vec2, offset: Vec2, text: &str, color: Color) {
        if self.d.debug_labels.len() >= MAX_DEBUG_LABELS {
            return;
        }
        let from = self.d.debug.len();
        self.debug_text(font, offset, text, color);
        let to = self.d.debug.len();
        self.d.debug_labels.push(DebugLabel { from, to, anchor });
    }

    fn push_debug(&mut self, inst: DebugInstance) {
        if self.d.debug.len() < self.d.debug.capacity() {
            self.d.debug.push(inst);
        } else {
            self.d.dropped += 1;
        }
    }
}

#[cfg(not(feature = "debug-overlay"))]
impl Frame<'_> {
    /// Records nothing: the library was built without `debug-overlay`.
    pub fn debug_rect(&mut self, _pos: Vec2, _size: Vec2, _color: Color) {}

    /// Records nothing and returns 0: the library was built without `debug-overlay`.
    pub fn debug_text(&mut self, _font: FontId, _pos: Vec2, _text: &str, _color: Color) -> f32 {
        0.0
    }
}

#[cfg(feature = "debug-overlay")]
mod gpu_side {
    use super::super::atlas::Atlas;
    use super::super::engine_shaders::Build;
    use super::super::gpu::{Gpu, color_attachment, color_target};
    use super::super::timing::GpuTimer;
    use super::{Color, SPRITE_ID_MASK, SPRITE_SCALE_SHIFT, Vec2};
    use bytemuck::{Pod, Zeroable};
    use glam::UVec2;

    #[repr(C)]
    #[derive(Copy, Clone, Pod, Zeroable)]
    #[doc(hidden)]
    pub struct DebugInstance {
        pos: [i16; 2],
        size: [u16; 2],
        color: [u8; 4],
        sprite: u32,
    }
    const _: () = assert!(std::mem::size_of::<DebugInstance>() == 16);

    impl DebugInstance {
        pub(super) fn new(pos: Vec2, size: [u16; 2], color: Color, sprite: u32) -> DebugInstance {
            let [r, g, b] = color.to_rgb8();
            DebugInstance { pos: [pos.x as i16, pos.y as i16], size, color: [r, g, b, 255], sprite }
        }

        /// Moves it by `by` window pixels, a whole number.
        pub(super) fn shift(&mut self, by: Vec2) {
            self.pos = [(self.pos[0] as f32 + by.x) as i16, (self.pos[1] as f32 + by.y) as i16];
        }
    }

    #[doc(hidden)]
    pub struct DebugLayer {
        bind: wgpu::BindGroup,
        screen: wgpu::Buffer,
        instances: wgpu::Buffer,
    }

    impl DebugLayer {
        /// `layout` is the layer's group (`pipelines::Layouts::debug`).
        pub fn new(gpu: &Gpu, atlas: &Atlas, layout: &wgpu::BindGroupLayout, max: usize) -> DebugLayer {
            let screen = gpu.uniform_buffer("debug screen", 16);
            let instances = gpu.buffer("debug instances", (max.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX);
            let bind = Self::bind(gpu, layout, &screen, atlas);
            DebugLayer { bind, screen, instances }
        }

        fn bind(gpu: &Gpu, layout: &wgpu::BindGroupLayout, screen: &wgpu::Buffer, atlas: &Atlas) -> wgpu::BindGroup {
            gpu.bind("debug layer", layout, &[screen.as_entire_binding(), atlas.table.as_entire_binding(), wgpu::BindingResource::TextureView(&atlas.view)])
        }

        /// Points the layer at the atlas again after it grew.
        pub fn rebind(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, atlas: &Atlas) {
            self.bind = Self::bind(gpu, layout, &self.screen, atlas);
        }

        #[allow(clippy::too_many_arguments)]
        pub fn encode(&self, gpu: &Gpu, pipeline: &wgpu::RenderPipeline, enc: &mut wgpu::CommandEncoder, out: &wgpu::TextureView, size: UVec2, list: &[DebugInstance], timer: &mut GpuTimer, row: usize) {
            if list.is_empty() {
                return;
            }
            gpu.queue.write_buffer(&self.screen, 0, bytemuck::cast_slice(&[size.x as f32, size.y as f32, 0.0, 0.0]));
            gpu.queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(list));
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("debug layer"),
                color_attachments: &[color_attachment(out, None)],
                timestamp_writes: timer.pass(row),
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..6, 0..list.len() as u32);
        }
    }

    /// The layer's pipeline, built with the renderer's others, drawing straight onto the
    /// window's image of format `output`.
    #[doc(hidden)]
    pub(crate) fn pipe(b: &Build, layout: &wgpu::BindGroupLayout, output: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        #[cfg(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl")))]
        let module = b.module("debug layer", &["debug.wgsl"]);
        #[cfg(not(all(feature = "gfx-precompiled-spirv", not(feature = "wgpu-wgsl"))))]
        let module = {
            let consts = format!("const SPRITE_ID_MASK: u32 = {SPRITE_ID_MASK}u;\nconst SPRITE_SCALE_SHIFT: u32 = {SPRITE_SCALE_SHIFT}u;\n");
            b.module_after("debug layer", Some(("the debug layer's constants", &consts)), &["debug.wgsl"])
        };
        let pl = b.gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("debug layer"), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
        b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("debug layer"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Sint16x2, 1 => Uint16x2, 2 => Unorm8x4, 3 => Uint32],
                })],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[color_target(output)] }),
            multiview_mask: None,
            cache: None,
        })
    }
}

#[cfg(all(test, feature = "debug-overlay"))]
mod tests {
    use super::*;

    #[test]
    fn the_debug_scale_is_the_window_height_over_360_rounded() {
        use crate::GfxConfig;
        use crate::{Renderer, gpu::Gpu};
        let gpu = Gpu::headless().unwrap();
        let mut r = Renderer::new(gpu, GfxConfig { virtual_size: (64, 36), max_particles: 1024, ..Default::default() }, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        for (height, scale) in [(300, 1), (540, 2), (670, 2), (720, 2), (1080, 3), (4000, 8)] {
            r.set_window_size((1256, height));
            assert_eq!(r.begin_frame().debug_scale(), scale, "window height {height}");
        }
    }

    #[test]
    fn the_sprite_word_keeps_the_id_and_the_scale_apart() {
        let word = sprite_word(0x12_3456, 8);
        assert_eq!(word & SPRITE_ID_MASK, 0x12_3457, "ids up to 24 bits come back whole");
        assert_eq!(word >> SPRITE_SCALE_SHIFT, 8);
        assert_eq!(sprite_word(0, 1) & SPRITE_ID_MASK, 1, "id 0 is the first sprite, so the word's 0 stays the rectangle");
    }

    #[test]
    fn the_shader_reads_the_sprite_word_with_the_layout_rust_packs() {
        let shader = include_str!("../../../shaders/debug.wgsl");
        for line in shader.lines().filter(|l| l.contains(".sprite &")) {
            assert!(line.contains("SPRITE_ID_MASK"), "a sprite mask not taken from the shared layout: {line}");
        }
        let literal_shift = shader.lines().find(|l| l.contains(">> 24u"));
        assert!(literal_shift.is_none(), "a scale shift not taken from the shared layout: {literal_shift:?}");
    }
}
