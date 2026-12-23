//! Custom passes (SPEC.md section 10.2): full-screen passes a game writes in WGSL, run at
//! one of five stages of the pipeline, reading the scene buffers they name.
//!
//! A pass changes one picture: the stage's own buffer (`albedo`, `light`, `lit`, `final`)
//! or, at `Screen`, the upscaled picture in the window. It reads that picture as `src` and
//! writes a scratch image, which is then copied back over the stage's buffer, so a pass can
//! read every pixel of what it changes. At `Screen` the upscale draws into a window-sized
//! copy first and the last pass of the stage draws into the window.

use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-custom-shaders")]
use super::gpu::{Gpu, Tex, bgl_sampler, bgl_tex, color_target, tex_vram_bytes};
#[cfg(feature = "gfx-custom-shaders")]
use super::shader_source::{Expanded, ShaderSource};
#[cfg(feature = "gfx-custom-shaders")]
use super::temporal::TemporalStep;
#[cfg(feature = "gfx-custom-shaders")]
use super::timing::GpuTimer;
#[cfg(feature = "gfx-custom-shaders")]
use voidlith_sim::error_sink::{ErrorSink, Overflow};
use bytemuck::Pod;
#[cfg(feature = "gfx-custom-shaders")]
use std::borrow::Cow;
#[cfg(feature = "gfx-custom-shaders")]
use wgpu::ShaderStages as Vis;
#[cfg(feature = "gfx-custom-shaders")]
use wgpu::TextureFormat as Fmt;

/// How many custom passes a renderer holds (rule R6).
pub const MAX_CUSTOM_PASSES: usize = 16;
/// The most bytes a pass's uniform can hold.
pub const PASS_UNIFORM_BYTES: usize = 256;
/// Refusals kept for the screen and for `take_shader_errors`; older ones are dropped.
#[cfg(feature = "gfx-custom-shaders")]
const MAX_ERRORS: usize = 8;
/// The pass's own uniform, then the engine's `PassInfo`, each at a 256-byte boundary.
#[cfg(feature = "gfx-custom-shaders")]
const INFO_OFFSET: u64 = PASS_UNIFORM_BYTES as u64;

/// Where in the pipeline (SPEC 9.2) a custom pass runs, and which picture it changes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// After the opaque sprites and the particles (passes 1 to 4), before the light: changes `albedo`.
    AfterOpaque,
    /// After direct light and global illumination (5 and 6), before the composite: changes `light`.
    /// Skipped while lighting is off, since the composite then reads no light.
    AfterLighting,
    /// After bloom, trails, translucent sprites and distortion (8 to 11), before the quantizer:
    /// changes `lit`, the HDR picture.
    BeforeQuantize,
    /// After the quantizer (12), before the overlay: changes `final`. What it writes is not
    /// put back on the palette.
    AfterQuantize,
    /// After the upscale (14), before the debug layer: changes the picture in the window, at
    /// window size.
    Screen,
}

impl Stage {
    pub const ALL: [Stage; 5] = [Stage::AfterOpaque, Stage::AfterLighting, Stage::BeforeQuantize, Stage::AfterQuantize, Stage::Screen];

    /// The scene buffer a pass at this stage changes; `None` at `Screen`.
    pub fn target(self) -> Option<Buf> {
        match self {
            Stage::AfterOpaque => Some(Buf::Albedo),
            Stage::AfterLighting => Some(Buf::Light),
            Stage::BeforeQuantize => Some(Buf::Lit),
            Stage::AfterQuantize => Some(Buf::Final),
            Stage::Screen => None,
        }
    }

    /// Whether `buf` holds a valid picture by the time this stage runs. `Buf::History` holds the
    /// previous frame's HDR `lit` (Frame History) and is readable at every stage.
    pub fn can_read(self, buf: Buf) -> bool {
        if buf == Buf::History {
            return true;
        }
        let written = match buf {
            Buf::Albedo | Buf::Normal | Buf::Material | Buf::Depth | Buf::Sdf => Stage::AfterOpaque,
            Buf::Light => Stage::AfterLighting,
            Buf::Lit => Stage::BeforeQuantize,
            Buf::Final => Stage::AfterQuantize,
            Buf::History => unreachable!(),
        };
        written as u8 <= self as u8
    }

    #[cfg(feature = "gfx-custom-shaders")]
    fn format(self, screen: Fmt) -> Fmt {
        match self {
            Stage::AfterOpaque | Stage::AfterQuantize => Fmt::Rgba8UnormSrgb,
            Stage::AfterLighting | Stage::BeforeQuantize => Fmt::Rgba16Float,
            Stage::Screen => screen,
        }
    }
}

pub use voidlith_sim::shader_prep::Buf;

/// A custom pass to add with `Renderer::custom_pass`.
#[derive(Copy, Clone, Debug)]
pub struct CustomPass<'a> {
    /// The WGSL file. It defines `fn custom(in: PassIn) -> vec4f`, the colour of one pixel.
    pub shader: &'a str,
    pub stage: Stage,
    /// The scene buffers it reads besides its own picture.
    pub reads: &'a [Buf],
}

/// What `Renderer::reload_shaders` did: the shaders compiled again, by name, and the
/// messages of those that could not be, which keep their old pipelines.
#[derive(Clone, Debug, Default)]
pub struct ShaderReload {
    pub reloaded: Vec<String>,
    pub errors: Vec<String>,
}

/// A custom pass the renderer holds. Ask for it in a frame with `Frame::pass`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PassId(pub(crate) u16);

/// What a frame asked of the custom passes: which ones run, and the uniforms it gave them.
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) struct PassRequests {
    pub asked: u32,
    pub set: u32,
    pub uniforms: Box<[[u8; PASS_UNIFORM_BYTES]; MAX_CUSTOM_PASSES]>,
}

#[cfg(feature = "gfx-custom-shaders")]
impl Default for PassRequests {
    fn default() -> Self {
        PassRequests { asked: 0, set: 0, uniforms: Box::new([[0; PASS_UNIFORM_BYTES]; MAX_CUSTOM_PASSES]) }
    }
}

#[cfg(feature = "gfx-custom-shaders")]
impl PassRequests {
    pub(crate) fn clear(&mut self) {
        self.asked = 0;
        self.set = 0;
    }

    pub(crate) fn ask(&mut self, i: usize) {
        self.asked |= 1 << i;
    }

    pub(crate) fn asked(&self) -> u32 {
        self.asked
    }
}

#[cfg(not(feature = "gfx-custom-shaders"))]
#[derive(Default)]
pub(crate) struct PassRequests;

#[cfg(not(feature = "gfx-custom-shaders"))]
const _: () = assert!(std::mem::size_of::<PassRequests>() == 0);

#[cfg(not(feature = "gfx-custom-shaders"))]
impl PassRequests {
    pub(crate) fn clear(&mut self) {}
    pub(crate) fn ask(&mut self, _i: usize) {}
    pub(crate) fn asked(&self) -> u32 {
        0
    }
}

/// One custom pass asked for in this frame, from `Frame::pass`.
pub struct PassFrame<'a> {
    #[cfg_attr(not(feature = "gfx-custom-shaders"), allow(dead_code))]
    pub(crate) r: &'a mut PassRequests,
    #[cfg_attr(not(feature = "gfx-custom-shaders"), allow(dead_code))]
    pub(crate) i: usize,
}

impl PassFrame<'_> {
    /// Gives the pass a uniform for this frame: any plain value of up to 256 bytes, laid out
    /// as the shader's `struct Params`. A frame that gives none keeps the last one.
    pub fn uniform<T: Pod>(self, value: T) -> Self {
        const { assert!(std::mem::size_of::<T>() <= PASS_UNIFORM_BYTES, "a custom pass's uniform holds at most 256 bytes") };
        #[cfg(feature = "gfx-custom-shaders")]
        {
            let bytes = bytemuck::bytes_of(&value);
            self.r.uniforms[self.i][..bytes.len()].copy_from_slice(bytes);
            self.r.set |= 1 << self.i;
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        let _ = value;
        self
    }
}

#[cfg(not(feature = "gfx-custom-shaders"))]
pub(crate) struct CustomPasses;

#[cfg(not(feature = "gfx-custom-shaders"))]
const _: () = assert!(std::mem::size_of::<CustomPasses>() == 0);

#[cfg(not(feature = "gfx-custom-shaders"))]
impl CustomPasses {
    pub fn new(_screen_format: wgpu::TextureFormat, _globals: &wgpu::BindGroup, _globals_layout: &wgpu::BindGroupLayout) -> CustomPasses {
        CustomPasses
    }

    pub fn len(&self) -> usize {
        0
    }

    pub fn errors(&self) -> &[String] {
        &[]
    }

    pub fn error_sink(&self) -> &voidlith_sim::error_sink::ErrorSink {
        voidlith_sim::error_sink::ErrorSink::none()
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        Vec::new()
    }

    #[cfg(feature = "gfx-hot-reload")]
    pub fn refuse(&mut self, _name: &str, msg: String) -> String {
        eprintln!("voidlith: {msg}");
        msg
    }

    #[cfg(feature = "gfx-hot-reload")]
    pub fn forget(&mut self, _name: &str) {}

    pub(crate) fn summary(&self, _asked: u32) -> crate::frame_plan::CustomPassSummary {
        crate::frame_plan::CustomPassSummary::default()
    }
}

#[cfg(not(feature = "gfx-custom-shaders"))]
impl OptionalPass for CustomPasses {}

/// Where the engine says, for one pass, how its target's pixels map to the internal image,
/// and the Frame History continuity state for passes that read `Buf::History`.
#[cfg(feature = "gfx-custom-shaders")]
#[repr(C)]
#[derive(Copy, Clone, Pod, bytemuck::Zeroable)]
struct PassInfo {
    size: [f32; 2],
    target_origin: [f32; 2],
    scale: [f32; 2],
    scene_origin: [f32; 2],
    history_shift: [f32; 2],
    history_valid: f32,
    _history_pad: f32,
}

#[cfg(feature = "gfx-custom-shaders")]
const _: () = assert!(std::mem::size_of::<PassInfo>() == 48 && std::mem::size_of::<PassInfo>() <= PASS_UNIFORM_BYTES);

#[cfg(feature = "gfx-custom-shaders")]
struct Entry {
    name: String,
    /// Where its text came from, read again when one of its files is saved.
    src: ShaderSource,
    stage: Stage,
    reads: Vec<Buf>,
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    /// Made when the images it binds exist: at once for the scene stages, with the
    /// window-sized copy for `Screen`. Slot 0 binds `frame_history[0]` for `Buf::History`
    /// and slot 1 binds `frame_history[1]` (both share one handle when not reading history).
    bind: Option<[wgpu::BindGroup; 2]>,
    row: usize,
}

/// The views a pass's bind group can name, by `Buf`, and the picture each stage changes.
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) struct Views<'a> {
    pub bufs: [&'a wgpu::TextureView; 8],
    pub frame_history: [&'a wgpu::TextureView; 2],
    pub sampler: &'a wgpu::Sampler,
    /// The internal image's size.
    pub internal: (u32, u32),
}

/// The renderer's custom passes and the images they work in.
#[cfg(feature = "gfx-custom-shaders")]
pub(crate) struct CustomPasses {
    entries: Vec<Entry>,
    /// The scratch image of `AfterOpaque` and `AfterQuantize`, made with the first pass at
    /// either. The other two scene stages write the first `lit` image, free at both.
    scratch8: Option<Tex>,
    /// What the upscale draws into while a `Screen` pass runs, and a second image for a
    /// chain of them. Made at the window's size, again when it changes.
    screen: Option<[Tex; 2]>,
    screen_size: (u32, u32),
    screen_format: Fmt,
    /// Active Frame History read slot (`0` or `1`), shift, and validity for this frame.
    history_slot: usize,
    history_shift: [f32; 2],
    history_valid: f32,
    errors: ErrorSink,
    /// Group 0 of every pass: the renderer's globals, and their layout.
    globals: wgpu::BindGroup,
    globals_layout: wgpu::BindGroupLayout,
}

#[cfg(feature = "gfx-custom-shaders")]
impl CustomPasses {
    pub fn new(screen_format: Fmt, globals: &wgpu::BindGroup, globals_layout: &wgpu::BindGroupLayout) -> CustomPasses {
        CustomPasses {
            entries: Vec::new(),
            scratch8: None,
            screen: None,
            screen_size: (0, 0),
            screen_format,
            history_slot: 0,
            history_shift: [0.0; 2],
            history_valid: 0.0,
            errors: ErrorSink::new(MAX_ERRORS, Overflow::DropOldest),
            globals: globals.clone(),
            globals_layout: globals_layout.clone(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Refusals since the last `take_errors`, newest last.
    pub fn errors(&self) -> &[String] {
        self.errors.messages()
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        self.errors.take()
    }

    pub fn error_sink(&self) -> &ErrorSink {
        &self.errors
    }

    /// Prints a message about the shader `name`, keeps it for the screen and returns it.
    pub fn refuse(&mut self, name: &str, msg: String) -> String {
        eprintln!("voidlith: {msg}");
        self.errors.push_tagged(name, msg.clone());
        msg
    }

    /// Takes the messages about the shader `name` off the screen, once it compiles.
    pub fn forget(&mut self, name: &str) {
        self.errors.clear_tag(name);
    }

    /// Compiles a pass and keeps it. A refusal is returned, printed and kept for the screen.
    /// `src` names the pass in messages and timings and holds its text.
    /// `common` is the engine's `common.wgsl` as the renderer has it.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, gpu: &Gpu, common: &str, timer: &mut GpuTimer, mut src: ShaderSource, stage: Stage, reads: &[Buf], views: &Views) -> Result<PassId, String> {
        let name = src.name().to_string();
        let name = name.as_str();
        let internal = views.internal;
        if self.entries.len() == MAX_CUSTOM_PASSES {
            return Err(self.refuse(name, format!("custom pass refused: {name}: all {MAX_CUSTOM_PASSES} custom passes are in use")));
        }
        if let Some(b) = reads.iter().find(|b| !stage.can_read(**b)) {
            return Err(self.refuse(name, format!("custom pass refused: {name}: a pass at {stage:?} cannot read Buf::{b:?}, which is written later in the frame")));
        }
        let bufs: Vec<Buf> = Buf::ALL.into_iter().filter(|b| reads.contains(b)).collect();
        let format = stage.format(self.screen_format);
        let layout = bind_layout(gpu, name, &bufs);
        let pipe = match src.read().and_then(|text| compile(gpu, common, &self.globals_layout, &layout, &text, &bufs, format)) {
            Ok(p) => p,
            Err(e) => return Err(self.refuse(name, format!("custom pass refused: {e}"))),
        };
        let uniform = gpu.uniform_buffer(name, INFO_OFFSET * 2);
        if stage != Stage::Screen {
            let (w, h) = (internal.0 as f32, internal.1 as f32);
            let info = PassInfo {
                size: [w, h],
                target_origin: [0.0; 2],
                scale: [1.0; 2],
                scene_origin: [0.0; 2],
                history_shift: [0.0; 2],
                history_valid: 0.0,
                _history_pad: 0.0,
            };
            gpu.queue.write_buffer(&uniform, INFO_OFFSET, bytemuck::bytes_of(&info));
            if self.scratch8.is_none() && format == Fmt::Rgba8UnormSrgb {
                self.scratch8 = Some(gpu.tex("custom pass scratch", internal.0, internal.1, Fmt::Rgba8UnormSrgb));
            }
        }
        let row = timer.add_row(row_name(name));
        let mut entry = Entry { name: name.to_string(), src, stage, reads: bufs, pipe, layout, uniform, bind: None, row };
        if stage != Stage::Screen {
            entry.bind = Some(bind_pair(gpu, &entry, views.bufs[stage.target().unwrap() as usize], views));
        }
        self.entries.push(entry);
        Ok(PassId(self.entries.len() as u16 - 1))
    }

    /// Compiles again each pass one of whose files was saved since it was last read, or
    /// every one if `all` (the engine's `common.wgsl`, `common` here, changed), pushing its
    /// name to `done`, or its name and the message to `failed` while its old pipeline stays.
    #[cfg(feature = "gfx-hot-reload")]
    pub fn reload(&mut self, gpu: &Gpu, common: &str, all: bool, done: &mut Vec<String>, failed: &mut Vec<(String, String)>) {
        for e in self.entries.iter_mut().filter(|e| all || e.src.changed()) {
            let format = e.stage.format(self.screen_format);
            match e.src.read().and_then(|text| compile(gpu, common, &self.globals_layout, &e.layout, &text, &e.reads, format)) {
                Ok(pipe) => {
                    e.pipe = pipe;
                    done.push(e.name.clone());
                }
                Err(msg) => failed.push((e.name.clone(), format!("custom pass not reloaded, the old one stays: {msg}"))),
            }
        }
    }

    /// The asked passes that exist, as a mask.
    pub fn live(&self, asked: u32) -> u32 {
        asked & ((1u64 << self.entries.len()) - 1) as u32
    }

    /// Whether a pass this frame runs reads the distance field.
    pub fn reads_sdf(&self, asked: u32) -> bool {
        self.entries.iter().enumerate().any(|(i, e)| asked & (1 << i) != 0 && e.reads.contains(&Buf::Sdf))
    }

    /// Whether a pass this frame runs reads Frame History (`Buf::History`).
    pub fn reads_history(&self, asked: u32) -> bool {
        self.entries.iter().enumerate().any(|(i, e)| asked & (1 << i) != 0 && e.reads.contains(&Buf::History))
    }

    /// Updates Frame History fields in `PassInfo` for asked scene-stage passes reading `Buf::History`
    /// and records the read slot for `encode`, `screen_target`, and `encode_screen`. Zero heap allocations.
    pub fn prepare_history(&mut self, gpu: &Gpu, asked: u32, internal: (u32, u32), step: Option<TemporalStep>) {
        let (slot, shift, valid) = match step {
            Some(s) => (s.read, [s.shift.x, s.shift.y], if s.carried { 1.0 } else { 0.0 }),
            None => (0, [0.0; 2], 0.0),
        };
        self.history_slot = slot;
        self.history_shift = shift;
        self.history_valid = valid;
        if step.is_none() {
            return;
        }
        let info = PassInfo {
            size: [internal.0 as f32, internal.1 as f32],
            target_origin: [0.0; 2],
            scale: [1.0; 2],
            scene_origin: [0.0; 2],
            history_shift: shift,
            history_valid: valid,
            _history_pad: 0.0,
        };
        for (i, e) in self.entries.iter().enumerate() {
            if asked & (1 << i) != 0 && e.stage != Stage::Screen && e.reads.contains(&Buf::History) {
                gpu.queue.write_buffer(&e.uniform, INFO_OFFSET, bytemuck::bytes_of(&info));
            }
        }
    }

    /// Whether a pass at `stage` runs this frame.
    pub fn any_at(&self, asked: u32, stage: Stage) -> bool {
        self.entries.iter().enumerate().any(|(i, e)| asked & (1 << i) != 0 && e.stage == stage)
    }

    /// How many passes at `stage` run this frame.
    pub fn count_at(&self, asked: u32, stage: Stage) -> usize {
        self.entries.iter().enumerate().filter(|(i, e)| asked & (1 << i) != 0 && e.stage == stage).count()
    }

    /// Whether any pass running this frame targets `Stage::BeforeQuantize` or reads `Buf::Lit`.
    pub fn uses_lit(&self, asked: u32) -> bool {
        self.entries
            .iter()
            .enumerate()
            .any(|(i, e)| asked & (1 << i) != 0 && (e.stage == Stage::BeforeQuantize || e.reads.contains(&Buf::Lit)))
    }

    /// Whether any pass running this frame reads `Buf::Final` (e.g. a `Stage::Screen` pass).
    pub fn reads_final(&self, asked: u32) -> bool {
        self.entries.iter().enumerate().any(|(i, e)| asked & (1 << i) != 0 && e.reads.contains(&Buf::Final))
    }

    /// Pure-CPU summary of the active custom passes requested on this frame for `FramePlan`.
    pub(crate) fn summary(&self, asked: u32) -> crate::frame_plan::CustomPassSummary {
        let live_mask = self.live(asked);
        if live_mask == 0 {
            return crate::frame_plan::CustomPassSummary::default();
        }
        crate::frame_plan::CustomPassSummary {
            live_mask,
            reads_sdf: self.reads_sdf(live_mask),
            reads_history: self.reads_history(live_mask),
            uses_lit: self.uses_lit(live_mask),
            reads_final: self.reads_final(live_mask),
            any_after_opaque: self.any_at(live_mask, Stage::AfterOpaque),
            any_after_lighting: self.any_at(live_mask, Stage::AfterLighting),
            any_before_quantize: self.any_at(live_mask, Stage::BeforeQuantize),
            any_after_quantize: self.any_at(live_mask, Stage::AfterQuantize),
            any_screen: self.any_at(live_mask, Stage::Screen),
        }
    }

    /// Uploads the uniforms the frame gave.
    pub fn upload(&self, gpu: &Gpu, r: &PassRequests) {
        for (i, e) in self.entries.iter().enumerate() {
            if r.set & (1 << i) != 0 {
                gpu.queue.write_buffer(&e.uniform, 0, &r.uniforms[i]);
            }
        }
    }

    /// Runs the asked passes at a scene stage, in the order they were added. Each reads
    /// `target` and writes `scratch`, which is copied back over `target`.
    pub fn encode(&self, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, asked: u32, stage: Stage, target: &Tex, lit_a: &Tex) {
        let scratch = match stage.format(self.screen_format) {
            Fmt::Rgba16Float => lit_a,
            _ => match &self.scratch8 {
                Some(s) => s,
                None => return,
            },
        };
        for (i, e) in self.entries.iter().enumerate() {
            let Some(bgs) = &e.bind else { continue };
            if asked & (1 << i) == 0 || e.stage != stage {
                continue;
            }
            draw(enc, &e.name, timer.pass(e.row), &scratch.view, &e.pipe, &self.globals, &bgs[self.history_slot]);
            copy(enc, &scratch.tex, &target.tex);
        }
    }

    /// Where the upscale draws in a frame with a `Screen` pass: the window-sized copy, made
    /// or made again at `size`, with every `Screen` pass bound to it. `map` takes a window
    /// pixel to an internal one, `(p - map[0..2]) * map[2..4] + map[4..6]`, and goes to each
    /// asked pass's `PassInfo`.
    pub fn screen_target(&mut self, gpu: &Gpu, asked: u32, size: (u32, u32), map: [f32; 6], views: &Views) -> &wgpu::TextureView {
        if self.screen.is_none() || self.screen_size != size {
            let (w, h) = (size.0.max(1), size.1.max(1));
            let screen = [gpu.tex("custom screen a", w, h, self.screen_format), gpu.tex("custom screen b", w, h, self.screen_format)];
            for e in self.entries.iter_mut().filter(|e| e.stage == Stage::Screen) {
                e.bind = Some(bind_pair(gpu, e, &screen[0].view, views));
            }
            self.screen = Some(screen);
            self.screen_size = size;
        }
        let [ox, oy, sx, sy, tx, ty] = map;
        let info = PassInfo {
            size: [size.0 as f32, size.1 as f32],
            target_origin: [ox, oy],
            scale: [sx, sy],
            scene_origin: [tx, ty],
            history_shift: self.history_shift,
            history_valid: self.history_valid,
            _history_pad: 0.0,
        };
        for (i, e) in self.entries.iter().enumerate() {
            if asked & (1 << i) != 0 && e.stage == Stage::Screen {
                gpu.queue.write_buffer(&e.uniform, INFO_OFFSET, bytemuck::bytes_of(&info));
            }
        }
        &self.screen.as_ref().unwrap()[0].view
    }

    /// Runs the asked `Screen` passes. Each reads the copy the upscale drew; all but the last
    /// write the second image, copied back, and the last writes the window.
    pub fn encode_screen(&self, enc: &mut wgpu::CommandEncoder, timer: &mut GpuTimer, asked: u32, out: &wgpu::TextureView) {
        let Some(screen) = &self.screen else { return };
        let last = self.entries.iter().enumerate().rposition(|(i, e)| asked & (1 << i) != 0 && e.stage == Stage::Screen && e.bind.is_some());
        let Some(last) = last else { return };
        for (i, e) in self.entries.iter().enumerate().take(last + 1) {
            let Some(bgs) = &e.bind else { continue };
            if asked & (1 << i) == 0 || e.stage != Stage::Screen {
                continue;
            }
            let bg = &bgs[self.history_slot];
            if i == last {
                draw(enc, &e.name, timer.pass(e.row), out, &e.pipe, &self.globals, bg);
            } else {
                draw(enc, &e.name, timer.pass(e.row), &screen[1].view, &e.pipe, &self.globals, bg);
                copy(enc, &screen[1].tex, &screen[0].tex);
            }
        }
    }
}

#[cfg(feature = "gfx-custom-shaders")]
impl OptionalPass for CustomPasses {
    fn vram_bytes(&self) -> u64 {
        let s8 = self.scratch8.as_ref().map_or(0, |t| tex_vram_bytes(&t.tex));
        let scr = self.screen.as_ref().map_or(0, |s| tex_vram_bytes(&s[0].tex) + tex_vram_bytes(&s[1].tex));
        s8 + scr
    }

    fn pipeline_count(&self) -> usize {
        self.entries.len()
    }
}

/// The timing report's row for a pass: its file's name without the folder or `.wgsl`. The
/// report keeps row names for the renderer's life, so each pass's is leaked once; there
/// are at most `MAX_CUSTOM_PASSES` of them.
#[cfg(feature = "gfx-custom-shaders")]
fn row_name(name: &str) -> &'static str {
    let stem = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = stem.strip_suffix(".wgsl").unwrap_or(stem);
    Box::leak(stem.to_string().into_boxed_str())
}

#[cfg(feature = "gfx-custom-shaders")]
fn draw(enc: &mut wgpu::CommandEncoder, label: &str, timestamp_writes: Option<wgpu::RenderPassTimestampWrites>, target: &wgpu::TextureView, pipe: &wgpu::RenderPipeline, globals: &wgpu::BindGroup, bg: &wgpu::BindGroup) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: crate::gpu::pass_label(label),
        color_attachments: &[super::gpu::color_attachment(target, None)],
        timestamp_writes,
        ..Default::default()
    });
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, globals, &[]);
    pass.set_bind_group(1, bg, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(feature = "gfx-custom-shaders")]
fn copy(enc: &mut wgpu::CommandEncoder, from: &wgpu::Texture, to: &wgpu::Texture) {
    enc.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), from.size());
}

#[cfg(feature = "gfx-custom-shaders")]
fn bind_pair(gpu: &Gpu, e: &Entry, src: &wgpu::TextureView, views: &Views) -> [wgpu::BindGroup; 2] {
    if e.reads.contains(&Buf::History) {
        [bind(gpu, e, src, views, 0), bind(gpu, e, src, views, 1)]
    } else {
        let bg = bind(gpu, e, src, views, 0);
        [bg.clone(), bg]
    }
}

#[cfg(feature = "gfx-custom-shaders")]
fn bind(gpu: &Gpu, e: &Entry, src: &wgpu::TextureView, views: &Views, history_slot: usize) -> wgpu::BindGroup {
    let part = |offset: u64| {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &e.uniform, offset, size: wgpu::BufferSize::new(PASS_UNIFORM_BYTES as u64) })
    };
    let mut entries = vec![
        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
        wgpu::BindGroupEntry { binding: 1, resource: part(INFO_OFFSET) },
        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(views.sampler) },
        wgpu::BindGroupEntry { binding: 3, resource: part(0) },
    ];
    for b in &e.reads {
        let view = match b {
            Buf::History => views.frame_history[history_slot],
            _ => views.bufs[*b as usize],
        };
        entries.push(wgpu::BindGroupEntry { binding: b.binding(), resource: wgpu::BindingResource::TextureView(view) });
    }
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(&e.name), layout: &e.layout, entries: &entries })
}

#[cfg(feature = "gfx-custom-shaders")]
fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: Vis::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            // A shader whose `Params` is larger than the uniform is refused when it is compiled.
            min_binding_size: wgpu::BufferSize::new(PASS_UNIFORM_BYTES as u64),
        },
        count: None,
    }
}

#[cfg(feature = "gfx-custom-shaders")]
use voidlith_sim::shader_prep::{CUSTOM_PASS_HINT, assemble_custom_pass};

/// The layout of a pass's own bind group, which stays when the pass is compiled again.
#[cfg(feature = "gfx-custom-shaders")]
fn bind_layout(gpu: &Gpu, name: &str, bufs: &[Buf]) -> wgpu::BindGroupLayout {
    let mut entries = vec![
        bgl_tex(0, Vis::FRAGMENT, true),
        uniform_entry(1),
        bgl_sampler(2, Vis::FRAGMENT),
        uniform_entry(3),
    ];
    for b in bufs {
        entries.push(match b {
            Buf::Depth => wgpu::BindGroupLayoutEntry {
                binding: b.binding(),
                visibility: Vis::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            },
            _ => bgl_tex(b.binding(), Vis::FRAGMENT, true),
        });
    }
    gpu.layout(name, &entries)
}

/// Builds a pass's pipeline, or the reason it cannot. The game's text comes first, so the
/// compiler's line numbers are its own.
#[cfg(feature = "gfx-custom-shaders")]
fn compile(gpu: &Gpu, common: &str, globals: &wgpu::BindGroupLayout, layout: &wgpu::BindGroupLayout, src: &Expanded, bufs: &[Buf], format: Fmt) -> Result<wgpu::RenderPipeline, String> {
    let (name, source) = (src.name(), src.text.as_str());
    let full = assemble_custom_pass(source, common, bufs);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(name), source: wgpu::ShaderSource::Wgsl(Cow::Owned(full)) });
    let pipe_layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(name),
        bind_group_layouts: &[Some(globals), Some(layout)],
        immediate_size: 0,
    });
    let pipe = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(name),
        layout: Some(&pipe_layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("fullscreen_vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("custom_fs"), compilation_options: Default::default(), targets: &[color_target(format)] }),
        multiview_mask: None,
        cache: None,
    });
    check(CUSTOM_PASS_HINT, src, scope, &[&module])?;
    Ok(pipe)
}

/// Waits for the compiler's verdict on a shader whose `modules` each start with the game's
/// text `src`: `Ok`, or the first module's errors, with the file and line where the compiler
/// gives them (an included file's own, where the line came from one). An error in the
/// engine's text after the game's is most often a name the game did not define, or one it
/// took that the engine's text uses; `hint` says which. The browser build cannot wait, so
/// there a broken shader is reported by wgpu itself.
#[cfg(all(feature = "gfx-custom-shaders", not(target_arch = "wasm32")))]
pub(crate) fn check(hint: &str, src: &Expanded, scope: wgpu::ErrorScopeGuard, modules: &[&wgpu::ShaderModule]) -> Result<(), String> {
    let error = pollster::block_on(scope.pop());
    let mut msg = String::new();
    for module in modules {
        msg = super::shader_source::errors_in(hint, src, module);
        if !msg.is_empty() {
            break;
        }
    }
    if msg.is_empty()
        && let Some(e) = error
    {
        msg = format!("{}: {}", src.name(), super::shader_source::first_line(&e.to_string()));
    }
    if msg.is_empty() { Ok(()) } else { Err(msg) }
}

#[cfg(all(feature = "gfx-custom-shaders", target_arch = "wasm32"))]
pub(crate) fn check(_: &str, _: &Expanded, scope: wgpu::ErrorScopeGuard, _: &[&wgpu::ShaderModule]) -> Result<(), String> {
    drop(scope.pop());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "gfx-custom-shaders")]
    use voidlith_sim::shader_prep::{custom_pass_prelude as prelude, has_params};

    #[cfg(feature = "gfx-custom-shaders")]
    #[test]
    fn params_are_found_only_as_a_whole_struct_name() {
        assert!(has_params("struct Params { a: f32 }"));
        assert!(has_params("// x\nstruct   Params{a: f32}"));
        assert!(!has_params("struct ParamsMore { a: f32 }"));
        assert!(!has_params("struct MyParams { a: f32 }"));
        assert!(!has_params("fn f() {}"));
    }

    #[test]
    fn a_stage_reads_only_buffers_written_before_it() {
        assert!(Stage::AfterOpaque.can_read(Buf::Sdf));
        assert!(!Stage::AfterOpaque.can_read(Buf::Light));
        assert!(Stage::AfterLighting.can_read(Buf::Light));
        assert!(!Stage::BeforeQuantize.can_read(Buf::Final));
        assert!(Stage::Screen.can_read(Buf::Final));
        for stage in Stage::ALL {
            assert!(stage.can_read(Buf::History), "{stage:?} must be able to read Buf::History");
        }
        assert_eq!(Buf::History.name(), "history");
    }

    #[cfg(feature = "gfx-custom-shaders")]
    #[test]
    fn history_prelude_injects_aligned_and_raw_helpers() {
        let text = prelude("", &[Buf::History], false);
        assert!(text.contains("var history_tex: texture_2d<f32>;"));
        assert!(text.contains("fn history_at(scene: vec2i) -> vec4f"));
        assert!(text.contains("fn history_raw_at(scene: vec2i) -> vec4f"));
        assert!(text.contains("history_shift: vec2f"));
        assert!(text.contains("history_valid: f32"));
    }

    #[cfg(feature = "gfx-custom-shaders")]
    #[test]
    fn row_names_are_file_stems() {
        assert_eq!(row_name("shaders/rain.wgsl"), "rain");
        assert_eq!(row_name("tint"), "tint");
    }
}
