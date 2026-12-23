//! Tall grass (SPEC 8.6, ADR-0011): an Optional Pass that is always compiled and built on first
//! use. A `Meadow` goes up once as one instance buffer of tufts sorted by base row. Each frame
//! draws the bands in view with one instanced draw inside the opaque pass, after the
//! silhouettes. `shaders/grass.wgsl` bends, squashes and sorts each tuft by its own base row.

use super::atlas::{Atlas, Sprite};
use super::engine_shaders::{Build, EngineShaders};
use super::frame::{FLIP_X, FLIP_Y, Frame, FrameData, FxEntry, SpriteInstance};
use super::gpu::Gpu;
use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-hot-reload")]
use super::optional_pass::{Staged, stage, unstage};
use super::pipelines::{Layouts, depth_state, gbuffer_targets};
use super::Renderer;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use voidlith_sim::sim::{Footsteps, MAX_MEADOW_ROWS, MAX_TRACKS, MAX_TUFT_VARIANTS, Meadow, RowIndex, STEPS_PER_TRACK};
use std::mem::size_of;

/// How many meadows the renderer keeps, and so the most a frame can draw.
pub const MAX_MEADOWS: usize = 8;
/// How many treaders bend one meadow in a frame.
pub const MAX_TREADERS: usize = 8;
/// How many sprites a frame can mark with `SpriteBuilder::treads`, out of view included.
pub const MAX_TREAD_MARKS: usize = 64;
const PART_PX: f32 = 6.0;
const FORESHORTEN: f32 = 1.8;
const SQUASH_EDGE: f32 = 6.0;
const MAX_FOOTPRINTS: usize = MAX_TRACKS * STEPS_PER_TRACK;
#[cfg(feature = "debug-overlay")]
const DEBUG_CUTS: usize = MAX_TREADERS;
#[cfg(feature = "debug-overlay")]
const DEBUG_BANDS: usize = 128;
pub(crate) const FULL_TREAD_MARKS: u8 = 8;

/// A meadow on the graphics card. Like `BatchId`, it carries a generation, so an old id never
/// names a later meadow.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MeadowId {
    slot: u16,
    generation: u16,
}

/// How a meadow looks and moves in one frame. It is all live: nothing here is baked.
/// `Frame::grass` holds each field to its range and replaces one that is not a number with its
/// default.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GrassLook {
    /// How far the wind and the Push Field move a tuft's tip, as `SpriteBuilder::sway`. 0 to
    /// 16; 2.
    pub sway: f32,
    /// How much tufts differ in how easily they give, 0 to 1, and how far each one's own stir
    /// moves it in the wind. At 0 a tuft bends exactly as a sprite with the same `.sway()` does,
    /// up to 45 degrees. 0.3.
    pub variation: f32,
    /// How far from a body, and from a footprint, grass is pushed, in pixels. 1 to 64; 20.
    pub bend_radius: f32,
    /// The strength of both the parting and the spring behind it (`uPush`). 0 to 4; 1.
    pub push: f32,
    pub spring: GrassSpring,
    /// The share of its height kept by a tuft right in front of a body, 0 to 1. 0.45.
    pub squash: f32,
    /// How many bands the meadow is cut into for culling. 200; held to 1 to 65,536 and to the
    /// number of rows the meadow spans.
    pub bands: u32,
    /// Draws the bands drawn and each treader's foot cut over the picture, and colours the
    /// tufts in reach by their side of the cut. Nothing without `debug-overlay`. False.
    pub debug: bool,
}

impl Default for GrassLook {
    fn default() -> Self {
        GrassLook { sway: 2.0, variation: 0.3, bend_radius: 20.0, push: 1.0, spring: GrassSpring::default(), squash: 0.45, bands: 200, debug: false }
    }
}

impl GrassLook {
    fn sanitized(self) -> GrassLook {
        let d = GrassLook::default();
        let pick = |v: f32, lo: f32, hi: f32, default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        GrassLook {
            sway: pick(self.sway, 0.0, 16.0, d.sway),
            variation: pick(self.variation, 0.0, 1.0, d.variation),
            bend_radius: pick(self.bend_radius, 1.0, 64.0, d.bend_radius),
            push: pick(self.push, 0.0, 4.0, d.push),
            spring: GrassSpring {
                damping: pick(self.spring.damping, 0.0, 32.0, d.spring.damping),
                frequency: pick(self.spring.frequency, 0.0, 64.0, d.spring.frequency),
            },
            squash: pick(self.squash, 0.0, 1.0, d.squash),
            bands: self.bands.clamp(1, MAX_MEADOW_ROWS),
            debug: self.debug,
        }
    }
}

/// How grass springs back from a footprint: `exp(-damping * t) * cos(frequency * t)` of its age
/// `t` in seconds. Damping 2.4 a second and frequency 9 radians a second.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GrassSpring {
    pub damping: f32,
    pub frequency: f32,
}

impl Default for GrassSpring {
    fn default() -> Self {
        GrassSpring { damping: 2.4, frequency: 9.0 }
    }
}

/// What the last frame drew, over all its meadows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GrassStats {
    /// One quad each.
    pub tufts: u32,
    /// Submitted: whole bands, before the sideways cull on the graphics card.
    pub tufts_drawn: u32,
    pub bands: u32,
    pub bands_drawn: u32,
    pub draws: u32,
    /// These two count once for each meadow they reach.
    pub treaders: u32,
    pub footprints: u32,
}

pub(crate) struct GrassFrame {
    asked: [Option<(MeadowId, GrassLook)>; MAX_MEADOWS],
    footsteps: Option<Footsteps>,
    debug_at: Option<usize>,
}

impl GrassFrame {
    pub(crate) fn new() -> GrassFrame {
        GrassFrame { asked: [None; MAX_MEADOWS], footsteps: None, debug_at: None }
    }

    pub(crate) fn clear(&mut self) {
        self.asked = [None; MAX_MEADOWS];
        self.footsteps = None;
        self.debug_at = None;
    }

    fn ask(&mut self, id: MeadowId, look: GrassLook) -> bool {
        if let Some(entry) = self.asked.iter_mut().flatten().find(|(have, _)| *have == id) {
            entry.1 = look;
            return true;
        }
        match self.asked.iter_mut().find(|e| e.is_none()) {
            Some(free) => {
                *free = Some((id, look));
                true
            }
            None => false,
        }
    }
}

pub(crate) struct TreadMarks {
    list: [TreadMark; MAX_TREAD_MARKS],
    len: usize,
}

#[derive(Copy, Clone)]
struct TreadMark {
    sprite: u32,
    width: f32,
}

impl TreadMarks {
    pub(crate) fn new() -> TreadMarks {
        TreadMarks { list: [TreadMark { sprite: 0, width: 0.0 }; MAX_TREAD_MARKS], len: 0 }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn extend_shifted(&mut self, from: &TreadMarks, range: std::ops::Range<usize>, shift: u32) {
        for m in &from.list[range] {
            self.list[self.len] = TreadMark { sprite: m.sprite - shift, width: m.width };
            self.len += 1;
        }
    }

    pub(crate) fn mark(&mut self, sprite: u32, width: f32, dropped: &mut u32, full: &mut u8) {
        if !width.is_finite() || width < 0.0 {
            return;
        }
        if self.len > 0 && self.list[self.len - 1].sprite == sprite {
            self.list[self.len - 1].width = width;
        } else if self.len < MAX_TREAD_MARKS {
            self.list[self.len] = TreadMark { sprite, width };
            self.len += 1;
        } else if *full & FULL_TREAD_MARKS == 0 {
            *dropped += 1;
            *full |= FULL_TREAD_MARKS;
        }
    }
}

fn base_of(inst: &SpriteInstance, fx: &FxEntry, ((w, h), (px, py)): ((u32, u32), (i32, i32))) -> (f32, i32) {
    let (mut w, mut h) = (w as f32, h as f32);
    if fx.crop[0] > 0.0 {
        w = w.min(fx.crop[0]);
    }
    if fx.crop[1] > 0.0 {
        h = h.min(fx.crop[1]);
    }
    let (mut px, mut py) = (px as f32, py as f32);
    if inst.flags & FLIP_X != 0 {
        px = w - px;
    }
    if inst.flags & FLIP_Y != 0 {
        py = h - py;
    }
    ((inst.pos[0] + 0.5).floor() - px + w * 0.5, ((inst.pos[1] + 0.5).floor() - py + h) as i32)
}

#[derive(Copy, Clone)]
struct Treader {
    x: f32,
    row: i32,
    half_width: f32,
    layer: u8,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct TreaderRaw {
    x: f32,
    row: i32,
    half_width: f32,
    pad: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FootprintRaw {
    pos: [f32; 2],
    swing: f32,
    pad: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct MeadowUniform {
    layer: u32,
    treader_count: u32,
    footprint_count: u32,
    show_cut: u32,
    sway: f32,
    variation: f32,
    bend_radius: f32,
    part_px: f32,
    squash: f32,
    foreshorten: f32,
    squash_edge: f32,
    pad: f32,
    busy_lo: [f32; 2],
    busy_hi: [f32; 2],
    sprites: [[u32; 4]; 2],
    treaders: [TreaderRaw; MAX_TREADERS],
    footprints: [FootprintRaw; MAX_FOOTPRINTS],
}
const _: () = assert!(size_of::<MeadowUniform>() == 1760);
const HEAD_BYTES: usize = std::mem::offset_of!(MeadowUniform, footprints);

struct GpuMeadow {
    layer: u8,
    sprites: [Sprite; MAX_TUFT_VARIANTS],
    variants: u8,
    tufts: wgpu::Buffer,
    count: u32,
    rows: RowIndex,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

#[derive(Copy, Clone)]
struct Planned {
    slot: usize,
    first: u32,
    end: u32,
    #[cfg(feature = "debug-overlay")]
    debug: Option<DebugPlan>,
}

#[cfg(feature = "debug-overlay")]
#[derive(Copy, Clone)]
struct DebugPlan {
    at: Vec2,
    reach: f32,
    bands: u32,
    bands_drawn: (u32, u32),
    treaders: [TreaderRaw; MAX_TREADERS],
    treader_count: usize,
}

const TUFT_ATTRS: [wgpu::VertexAttribute; 2] = [
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Sint32x2, offset: 0, shader_location: 0 },
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 8, shader_location: 1 },
];

fn build_pipe(b: &Build, l: &Layouts) -> wgpu::RenderPipeline {
    let module = b.module("grass", &["material.wgsl", "paint_read.wgsl", "sprite.wgsl", "grass.wgsl"]);
    let tufts = wgpu::VertexBufferLayout { array_stride: 12, step_mode: wgpu::VertexStepMode::Instance, attributes: &TUFT_ATTRS };
    b.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("grass"),
        layout: Some(&l.grass_pl),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_grass"), compilation_options: Default::default(), buffers: &[Some(tufts)] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: Some(depth_state(true, wgpu::CompareFunction::LessEqual)),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_grass"), compilation_options: Default::default(), targets: &gbuffer_targets() }),
        multiview_mask: None,
        cache: None,
    })
}

#[derive(Default)]
pub(crate) struct GrassPass {
    pipe: Option<wgpu::RenderPipeline>,
    slots: [Option<GpuMeadow>; MAX_MEADOWS],
    generations: [u16; MAX_MEADOWS],
    planned: [Option<Planned>; MAX_MEADOWS],
    stats: GrassStats,
}

impl GrassPass {
    #[allow(clippy::too_many_arguments)]
    fn add(&mut self, gpu: &Gpu, shaders: &EngineShaders, layouts: &Layouts, layers: &[[f32; 4]], atlas: &Atlas, meadow: &Meadow, layer: u8, sprites: &[Sprite]) -> Result<MeadowId, String> {
        let variants = meadow.variants() as usize;
        if variants == 0 || variants > MAX_TUFT_VARIANTS || sprites.len() < variants {
            return Err(format!("the meadow has {variants} tuft variants and {} sprites were given", sprites.len()));
        }
        if sprites[..variants].iter().any(|s| atlas.extent(*s).is_none_or(|((w, h), _)| w == 0 || h == 0)) {
            return Err("a tuft sprite is not in the atlas".into());
        }
        if layers[layer as usize][2] < 0.5 {
            return Err(format!("grass needs layer {layer} to be y-sorted (`LayerCfg::y_sort`), so that characters on it sort against the tufts"));
        }
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return Err(format!("the renderer keeps at most {MAX_MEADOWS} meadows"));
        };
        let bytes = meadow.tufts().len().max(1) as u64 * size_of::<voidlith_sim::sim::Tuft>() as u64;
        if bytes > gpu.device.limits().max_buffer_size {
            return Err(format!("the meadow's {} tufts do not fit in one buffer", meadow.tufts().len()));
        }
        if self.pipe.is_none() {
            self.pipe = Some(Build::attempt(gpu, shaders, |b| build_pipe(b, layouts)).map_err(|e| format!("the grass shader does not compile: {e}"))?);
        }
        let tufts = gpu.buffer("meadow tufts", bytes, wgpu::BufferUsages::VERTEX);
        gpu.queue.write_buffer(&tufts, 0, bytemuck::cast_slice(meadow.tufts()));
        let uniform = gpu.uniform_buffer("meadow", size_of::<MeadowUniform>() as u64);
        let bind = gpu.bind("meadow", &layouts.grass, &[uniform.as_entire_binding()]);
        let mut held = [Sprite(0); MAX_TUFT_VARIANTS];
        held[..variants].copy_from_slice(&sprites[..variants]);
        self.slots[slot] = Some(GpuMeadow { layer, sprites: held, variants: variants as u8, tufts, count: meadow.tufts().len() as u32, rows: meadow.rows().clone(), uniform, bind });
        Ok(MeadowId { slot: slot as u16, generation: self.generations[slot] })
    }

    fn remove(&mut self, id: MeadowId) -> bool {
        let slot = id.slot as usize;
        if slot >= MAX_MEADOWS || self.generations[slot] != id.generation || self.slots[slot].is_none() {
            return false;
        }
        self.slots[slot] = None;
        self.generations[slot] = self.generations[slot].wrapping_add(1);
        true
    }

    fn meadow(&self, id: MeadowId) -> Option<(usize, &GpuMeadow)> {
        let slot = id.slot as usize;
        let m = self.slots.get(slot)?.as_ref()?;
        (self.generations[slot] == id.generation).then_some((slot, m))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(&mut self, gpu: &Gpu, data: &mut FrameData, atlas: &Atlas, layers: &[[f32; 4]], origin: Vec2, internal: (u32, u32), tick_rate: f32) {
        self.planned = [None; MAX_MEADOWS];
        self.stats = GrassStats::default();
        if data.grass.asked.iter().all(Option::is_none) {
            return;
        }

        let mut all = [Treader { x: 0.0, row: 0, half_width: 0.0, layer: 0 }; MAX_TREAD_MARKS];
        let mut n_all = 0;
        for mark in &data.marks.treads.list[..data.marks.treads.len] {
            let Some(inst) = data.sprites.get(mark.sprite as usize) else { continue };
            if inst.opacity == 0 {
                continue;
            }
            let Some(extent) = atlas.extent(Sprite(inst.sprite)) else { continue };
            let fx = data.fx.get(inst.fx as usize).copied().unwrap_or(FxEntry::IDENTITY);
            let (x, row) = base_of(inst, &fx, extent);
            all[n_all] = Treader { x, row, half_width: mark.width * 0.5, layer: inst.layer };
            n_all += 1;
        }
        let mut dropped = 0;
        let (iw, ih) = (internal.0 as f32, internal.1 as f32);

        for ask in 0..MAX_MEADOWS {
            let Some((id, look)) = data.grass.asked[ask] else { continue };
            let Some((slot, m)) = self.meadow(id) else { continue };
            let look = look.sanitized();
            let lay = layers[m.layer as usize];
            let at = Vec2::new((origin.x * lay[0] + 0.5).floor(), (origin.y * lay[1] + 0.5).floor());
            let (mut tall, mut wide) = (1.0f32, 1.0f32);
            for s in &m.sprites[..m.variants as usize] {
                if let Some(((w, h), _)) = atlas.extent(*s) {
                    (wide, tall) = (wide.max(w as f32), tall.max(h as f32));
                }
            }
            let rows = &m.rows;
            let bands = rows.band_count(look.bands);
            let view = rows.view(look.bands, at.y as i32 + 1..(at.y + ih + tall) as i32);

            let (view_lo, view_hi) = (Vec2::new(at.x - wide - tall, at.y), Vec2::new(at.x + iw + wide + tall, at.y + ih + tall));
            let reach = look.bend_radius;
            let down = (reach / FORESHORTEN).max(tall);
            let up = reach / FORESHORTEN;

            let mut u: MeadowUniform = Zeroable::zeroed();
            let (mut busy_lo, mut busy_hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
            let mut n_tread = 0;
            for t in &all[..n_all] {
                if t.layer != m.layer {
                    continue;
                }
                let rx = t.half_width + reach.max(wide * 0.5 + SQUASH_EDGE);
                let (lo, hi) = (Vec2::new(t.x - rx, t.row as f32 - up), Vec2::new(t.x + rx, t.row as f32 + down));
                if hi.x < view_lo.x || lo.x > view_hi.x || hi.y < view_lo.y || lo.y > view_hi.y {
                    continue;
                }
                if n_tread == MAX_TREADERS {
                    dropped += 1;
                    continue;
                }
                u.treaders[n_tread] = TreaderRaw { x: t.x, row: t.row, half_width: t.half_width, pad: 0 };
                n_tread += 1;
                (busy_lo, busy_hi) = (busy_lo.min(lo), busy_hi.max(hi));
            }

            let mut n_foot = 0;
            if let Some(f) = &data.grass.footsteps {
                let strongest = PART_PX * look.push * (1.0 + look.variation);
                for (pos, age, presence) in f.steps() {
                    let t = age / tick_rate;
                    let amp = PART_PX * look.push * presence * (-look.spring.damping * t).exp();
                    if amp * (1.0 + look.variation) < 0.125 || strongest <= 0.0 {
                        continue;
                    }
                    let (lo, hi) = (Vec2::new(pos.x - reach, pos.y - up), Vec2::new(pos.x + reach, pos.y + up));
                    if hi.x < view_lo.x || lo.x > view_hi.x || hi.y < view_lo.y || lo.y > view_hi.y {
                        continue;
                    }
                    u.footprints[n_foot] = FootprintRaw { pos: pos.into(), swing: amp * (look.spring.frequency * t).cos(), pad: 0.0 };
                    n_foot += 1;
                    (busy_lo, busy_hi) = (busy_lo.min(lo), busy_hi.max(hi));
                }
            }
            if n_tread + n_foot == 0 {
                (busy_lo, busy_hi) = (Vec2::ZERO, Vec2::ZERO);
            }

            (u.layer, u.treader_count, u.footprint_count) = (m.layer as u32, n_tread as u32, n_foot as u32);
            u.show_cut = u32::from(look.debug && cfg!(feature = "debug-overlay"));
            (u.sway, u.variation, u.bend_radius, u.part_px) = (look.sway, look.variation, look.bend_radius, PART_PX * look.push);
            (u.squash, u.foreshorten, u.squash_edge) = (look.squash, FORESHORTEN, SQUASH_EDGE);
            (u.busy_lo, u.busy_hi) = (busy_lo.into(), busy_hi.into());
            for (v, s) in m.sprites[..m.variants as usize].iter().enumerate() {
                u.sprites[v / 4][v % 4] = s.0 as u32;
            }
            gpu.queue.write_buffer(&m.uniform, 0, &bytemuck::bytes_of(&u)[..HEAD_BYTES + n_foot * size_of::<FootprintRaw>()]);

            let count = m.count;
            self.planned[ask] = Some(Planned {
                slot,
                first: view.tufts.start,
                end: view.tufts.end,
                #[cfg(feature = "debug-overlay")]
                debug: look.debug.then_some(DebugPlan { at, reach, bands, bands_drawn: (view.bands.start, view.bands.end), treaders: u.treaders, treader_count: n_tread }),
            });
            let s = &mut self.stats;
            s.tufts += count;
            s.tufts_drawn += view.tufts.len() as u32;
            s.bands += bands;
            s.bands_drawn += view.bands.len() as u32;
            s.draws += u32::from(!view.tufts.is_empty());
            s.treaders += n_tread as u32;
            s.footprints += n_foot as u32;
        }
        data.dropped += dropped;
    }

    #[cfg(feature = "debug-overlay")]
    pub(crate) fn place_debug_lines(&self, data: &mut FrameData, origin: Vec2, to_window: impl Fn(Vec2) -> Vec2) {
        use super::Color;
        use super::debug_layer::{debug_scale_for, set_rect};
        let Some(first) = data.grass.debug_at else { return };
        let thickness = debug_scale_for(data.window) as f32;
        let (mut cuts, mut lines) = (0, 0);
        for planned in self.planned.iter().flatten() {
            let (Some(d), Some(m)) = (&planned.debug, &self.slots[planned.slot]) else { continue };
            for t in d.treaders[..d.treader_count].iter().take(DEBUG_CUTS - cuts) {
                let y = to_window(Vec2::new(origin.x, t.row as f32 - d.at.y + origin.y)).y;
                let half = t.half_width + d.reach;
                let x0 = to_window(Vec2::new(t.x - half - d.at.x + origin.x, 0.0)).x;
                let x1 = to_window(Vec2::new(t.x + half - d.at.x + origin.x, 0.0)).x;
                set_rect(data, first + DEBUG_BANDS + cuts, Vec2::new(x0, y - thickness), Vec2::new(x1 - x0, thickness * 2.0), Color::hex(0xff7f10));
                cuts += 1;
            }
            let bands = d.bands_drawn.0..d.bands_drawn.1;
            data.dropped += (bands.len() as u32).saturating_sub((DEBUG_BANDS - lines) as u32);
            for b in bands.take(DEBUG_BANDS - lines) {
                let edge = m.rows.band_rows(d.bands, b).start;
                let y = to_window(Vec2::new(origin.x, edge as f32 - d.at.y + origin.y)).y;
                let color = if b % 2 == 0 { Color::hex(0x40c8ff) } else { Color::hex(0xb040ff) };
                set_rect(data, first + lines, Vec2::new(0.0, y), Vec2::new(data.window.x as f32, thickness), color);
                lines += 1;
            }
        }
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, globals: &'a wgpu::BindGroup, sprite: &'a wgpu::BindGroup) {
        let Some(pipe) = &self.pipe else { return };
        let mut bound = false;
        for p in self.planned.iter().flatten() {
            let Some(m) = &self.slots[p.slot] else { continue };
            if p.first >= p.end {
                continue;
            }
            if !bound {
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, globals, &[]);
                pass.set_bind_group(1, sprite, &[]);
                bound = true;
            }
            pass.set_bind_group(3, &m.bind, &[]);
            pass.set_vertex_buffer(0, m.tufts.slice(..));
            pass.draw(0..4, p.first..p.end);
        }
    }
}

impl OptionalPass for GrassPass {
    fn pipeline_count(&self) -> usize {
        usize::from(self.pipe.is_some())
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        stage(self.pipe.as_ref().map(|_| build_pipe(b, layouts)))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        if let Some(p) = unstage::<wgpu::RenderPipeline>(staged) {
            self.pipe = Some(p);
        }
    }
}

impl Renderer {
    /// Gives a meadow to the graphics card, drawn by `Frame::grass` on layer `layer`, which
    /// must be y-sorted (`LayerCfg::y_sort`): this does not change it, and a game that turns
    /// y-sort off later gets grass that no longer sorts. Variant `i` is drawn as `sprites[i]`,
    /// standing on its bottom row with its pivot ignored. Characters must be on this layer
    /// too. An error, not a crash, when the layer is not y-sorted, when the slots or the
    /// buffer size run out, when there are fewer sprites than variants, or if the shader
    /// fails. The pipeline and the buffers are made here, at load (R6, R10).
    pub fn add_meadow(&mut self, meadow: &Meadow, layer: u8, sprites: &[Sprite]) -> Result<MeadowId, String> {
        self.grass.add(&self.gpu, &self.shaders, &self.layouts, &self.layers, &self.atlas, meadow, layer, sprites)
    }

    /// Takes a meadow off the graphics card. False for an id that no longer names one. A map
    /// that changes is `remove_meadow` then `add_meadow`.
    pub fn remove_meadow(&mut self, id: MeadowId) -> bool {
        self.grass.remove(id)
    }

    /// What the last rendered frame drew of grass.
    pub fn grass_stats(&self) -> GrassStats {
        self.grass.stats
    }
}

impl Frame<'_> {
    /// Draws a meadow in this frame. A meadow that is not asked for costs nothing. Asking twice
    /// keeps the last look. A removed meadow draws nothing. More than `MAX_MEADOWS` different
    /// ids in one frame are counted in `Renderer::dropped`.
    pub fn grass(&mut self, meadow: MeadowId, look: GrassLook) {
        if !self.d.grass.ask(meadow, look) {
            self.d.dropped += 1;
        }
        #[cfg(feature = "debug-overlay")]
        if look.debug && self.d.grass.debug_at.is_none() {
            self.d.grass.debug_at = super::debug_layer::reserve(&mut self.d, DEBUG_CUTS + DEBUG_BANDS);
        }
    }

    /// The footprints this frame's grass springs back from. The last call wins. Their ages
    /// are in ticks, so a frame drawn twice in one tick shows the same spring.
    pub fn footsteps(&mut self, footsteps: &Footsteps) {
        self.d.grass.footsteps = Some(*footsteps);
    }
}
