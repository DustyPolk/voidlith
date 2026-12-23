use super::frame::{Frame, FrameData, FxEntry, MAX_SILHOUETTES, Marks, SpriteBuilder, SpriteInstance};
use super::{GfxConfig, Sprite};
use bytemuck::Zeroable;
use glam::Vec2;
use voidlith_sim::workers;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};

const MAX_RECORD_THREADS: usize = workers::DEFAULT_MAX_THREADS;
const MIN_CHUNK_SLOTS: usize = 1024;
const MAX_CHUNKS: usize = 1024;
const SLOTS_PER_THREAD: usize = 4096;
const NO_SPRITE: u32 = u32::MAX;

/// Records sprites for `Frame::split_sprites`, on whichever thread runs the item.
pub struct SpriteWriter<'a> {
    slots: &'a mut [MaybeUninit<SpriteInstance>],
    written: usize,
    base: u32,
    fx: &'a mut Vec<FxEntry>,
    owners: Option<&'a mut Vec<u32>>,
    fx_seen: usize,
    silhouettes: &'a mut Vec<u32>,
    marks: &'a mut Marks,
    dropped: &'a mut u32,
    scratch: SpriteInstance,
}

impl SpriteWriter<'_> {
    /// Draws a sprite in the world, as `Frame::sprite` does, and returns the same builder.
    pub fn sprite(&mut self, sprite: Sprite, pos: Vec2) -> SpriteBuilder<'_> {
        self.note_owner();
        let inst = SpriteInstance { pos: pos.into(), sprite: sprite.0, fx: 0, layer: 0, order: 0, flags: 0, opacity: 255 };
        match self.slots.get_mut(self.written) {
            Some(slot) => {
                let index = self.base + self.written as u32;
                self.written += 1;
                SpriteBuilder::world(slot.write(inst), index, self.fx, self.dropped, self.silhouettes, self.marks)
            }
            None => {
                self.scratch = inst;
                SpriteBuilder::lost(&mut self.scratch, self.fx, self.dropped)
            }
        }
    }

    #[inline]
    fn note_owner(&mut self) {
        if self.fx.len() != self.fx_seen {
            if let Some(owners) = self.owners.as_deref_mut() {
                owners.push(self.base + self.written as u32 - 1);
            }
            self.fx_seen = self.fx.len();
        }
    }

    fn finish(mut self) -> usize {
        self.note_owner();
        self.written
    }
}

struct Lane {
    fx: Vec<FxEntry>,
    owners: Vec<u32>,
    silhouettes: Vec<u32>,
    marks: Marks,
    dropped: u32,
    runs: Vec<Run>,
}

#[derive(Copy, Clone)]
struct Run {
    chunk: usize,
    sprites: usize,
    ends: Ends,
}

#[derive(Copy, Clone)]
struct Ends {
    fx: usize,
    silhouettes: usize,
    translucent: usize,
    materials: usize,
    shadows: usize,
    treads: usize,
    dropped: u32,
}

impl Ends {
    const OF_A_RESET_LANE: Ends = Ends { fx: 1, silhouettes: 0, translucent: 0, materials: 0, shadows: 0, treads: 0, dropped: 0 };
}

impl Lane {
    fn new(cfg: &GfxConfig) -> Lane {
        let max_fx = cfg.max_fx.min(65_536);
        Lane {
            fx: Vec::with_capacity(max_fx),
            owners: Vec::with_capacity(max_fx),
            silhouettes: Vec::with_capacity(MAX_SILHOUETTES),
            marks: Marks::new(cfg.max_translucent, cfg.max_material_sprites),
            dropped: 0,
            runs: Vec::with_capacity(MAX_CHUNKS),
        }
    }

    fn reset(&mut self) {
        self.fx.clear();
        self.fx.push(FxEntry::IDENTITY);
        self.owners.clear();
        self.owners.push(NO_SPRITE);
        self.silhouettes.clear();
        self.marks.clear();
        self.dropped = 0;
        self.runs.clear();
    }

    fn ends(&self) -> Ends {
        let m = &self.marks;
        Ends { fx: self.fx.len(), silhouettes: self.silhouettes.len(), translucent: m.translucent.len(), materials: m.materials.len(), shadows: m.contact_shadows.marks.len(), treads: m.treads.len(), dropped: self.dropped }
    }

    fn writer<'a>(&'a mut self, slots: &'a mut [MaybeUninit<SpriteInstance>], base: usize) -> SpriteWriter<'a> {
        let fx_seen = self.fx.len();
        SpriteWriter { slots, written: 0, base: base as u32, fx: &mut self.fx, owners: Some(&mut self.owners), fx_seen, silhouettes: &mut self.silhouettes, marks: &mut self.marks, dropped: &mut self.dropped, scratch: SpriteInstance::zeroed() }
    }
}

pub(crate) struct Lanes(Vec<Lane>);

impl Lanes {
    pub(crate) fn none() -> Lanes {
        Lanes(Vec::new())
    }

    pub(crate) fn new(cfg: &GfxConfig) -> Lanes {
        let threads = if cfg.record_threads == 0 { workers::threads() } else { cfg.record_threads }.min(MAX_RECORD_THREADS);
        if threads < 2 {
            return Lanes::none();
        }
        workers::start_helpers();
        Lanes((0..threads).map(|_| Lane::new(cfg)).collect())
    }
}

#[derive(Copy, Clone)]
struct Plan {
    base: usize,
    fit: usize,
    per_item: usize,
    chunk_items: usize,
    chunks: usize,
}

impl Plan {
    fn new(base: usize, fit: usize, per_item: usize) -> Plan {
        let chunk_items = (MIN_CHUNK_SLOTS / per_item).max(1).max(fit.div_ceil(MAX_CHUNKS));
        Plan { base, fit, per_item, chunk_items, chunks: fit.div_ceil(chunk_items) }
    }

    fn items_of(&self, chunk: usize) -> std::ops::Range<usize> {
        let first = chunk * self.chunk_items;
        first..(first + self.chunk_items).min(self.fit)
    }

    fn first_slot(&self, chunk: usize) -> usize {
        self.base + chunk * self.chunk_items * self.per_item
    }
}

struct Slots(*mut MaybeUninit<SpriteInstance>);

// SAFETY: each thread reaches only the slots of the chunks the shared counter gave it.
unsafe impl Sync for Slots {}

impl Slots {
    /// Through a method, so that a closure captures the whole `Slots`, which is `Sync`, and not its pointer.
    fn get(&self) -> *mut MaybeUninit<SpriteInstance> {
        self.0
    }
}

impl Frame<'_> {
    /// Records sprites for `count` items, on several threads (SPEC 8.2): calls `draw(i, writer)`
    /// for every `i` in `0..count`, and the frame ends up holding what this loop records on one
    /// thread, `for i in 0..count { draw(i, writer) }`, where `writer.sprite` is `Frame::sprite`:
    /// the same sprites in the same order, with the same effect entries, silhouettes, marks and
    /// `Renderer::dropped`, so the picture is the same to the bit. `per_item` is the most sprites
    /// one item draws: an item may draw fewer, and a chunk of items where one draws more is
    /// drawn again in turn. `draw` runs on the sim helpers (`sim::workers`) as well as here, so
    /// it may read what it captures but should change nothing: an item is drawn a second time,
    /// on this thread, when the threads' work does not fit the frame's lists. With
    /// `GfxConfig::record_threads` at 1, one sim thread, the web build, or
    /// `count * per_item.max(1)` under 8,192, it is that loop.
    pub fn split_sprites<F>(&mut self, count: usize, per_item: usize, draw: F)
    where
        F: Fn(usize, &mut SpriteWriter<'_>) + Sync,
    {
        let d = &mut *self.d;
        let per_item = per_item.max(1);
        let base = d.sprites.len();
        let fit = count.min((d.sprites.capacity() - base) / per_item);
        let threads = d.lanes.0.len().min(workers::threads()).min(fit * per_item / SLOTS_PER_THREAD);
        let done = if threads >= 2 { record(d, Plan::new(base, fit, per_item), threads, &draw) } else { 0 };
        if done < count {
            in_turn(d, done..count, &draw);
        }
    }
}

fn in_turn<F: Fn(usize, &mut SpriteWriter<'_>)>(d: &mut FrameData, items: std::ops::Range<usize>, draw: &F) {
    let FrameData { sprites, fx, silhouettes, marks, dropped, .. } = d;
    let start = sprites.len();
    let fx_seen = fx.len();
    let mut w = SpriteWriter { slots: sprites.spare_capacity_mut(), written: 0, base: start as u32, fx, owners: None, fx_seen, silhouettes, marks, dropped, scratch: SpriteInstance::zeroed() };
    for i in items {
        draw(i, &mut w);
    }
    let written = w.finish();
    // SAFETY: the writer wrote the first `written` slots past the old length.
    unsafe { sprites.set_len(start + written) };
}

fn record<F: Fn(usize, &mut SpriteWriter<'_>) + Sync>(d: &mut FrameData, plan: Plan, threads: usize, draw: &F) -> usize {
    let slots = Slots(d.sprites.spare_capacity_mut().as_mut_ptr());
    let next = AtomicUsize::new(0);
    let lanes = &mut d.lanes.0[..threads];
    for lane in lanes.iter_mut() {
        lane.reset();
    }
    workers::each_seat(lanes, |_, lane| loop {
        let chunk = next.fetch_add(1, Ordering::Relaxed);
        if chunk >= plan.chunks {
            return;
        }
        let items = plan.items_of(chunk);
        let first = plan.first_slot(chunk);
        // SAFETY: the counter gives each chunk to one thread, chunks' slots do not overlap, all lie
        // in the spare capacity (`plan.fit * per_item` fits), and `d` stays borrowed until every
        // thread has left the job.
        let run = unsafe { std::slice::from_raw_parts_mut(slots.get().add(first - plan.base), items.len() * plan.per_item) };
        let mut w = lane.writer(run, first);
        for i in items {
            draw(i, &mut w);
        }
        let sprites = w.finish();
        let ends = lane.ends();
        lane.runs.push(Run { chunk, sprites, ends });
    });
    join(d, plan, threads)
}

fn join(d: &mut FrameData, plan: Plan, threads: usize) -> usize {
    let FrameData { sprites, fx, silhouettes, marks, lanes, .. } = d;
    let lanes = &lanes.0[..threads];
    let slot = sprites.as_mut_ptr();
    let mut heads = [0; MAX_RECORD_THREADS];
    let mut starts = [Ends::OF_A_RESET_LANE; MAX_RECORD_THREADS];
    let mut out = plan.base;
    for chunk in 0..plan.chunks {
        let l = (0..threads).find(|&l| lanes[l].runs.get(heads[l]).is_some_and(|r| r.chunk == chunk)).expect("every chunk was recorded");
        let (lane, run, from) = (&lanes[l], lanes[l].runs[heads[l]], starts[l]);
        let to = run.ends;
        let m = &lane.marks;
        let fits = to.dropped == from.dropped
            && fx.len() + (to.fx - from.fx) <= fx.capacity()
            && silhouettes.len() + (to.silhouettes - from.silhouettes) <= silhouettes.capacity()
            && marks.translucent.len() + (to.translucent - from.translucent) <= marks.translucent.capacity()
            && marks.materials.len() + (to.materials - from.materials) <= marks.materials.capacity()
            && marks.contact_shadows.fits_with_one_to_spare(to.shadows - from.shadows)
            && marks.treads.len() + (to.treads - from.treads) <= super::grass::MAX_TREAD_MARKS;
        if !fits {
            // SAFETY: every slot in `plan.base..out` holds a sprite the lanes wrote and the join kept.
            unsafe { sprites.set_len(out) };
            return plan.items_of(chunk).start;
        }
        let src = plan.first_slot(chunk);
        let shift = (src - out) as u32;
        // SAFETY: `src..src + run.sprites` was written by the lane, `out <= src`, and both lie in
        // the capacity; `copy` allows the overlap. Each owner is a slot of this run, so after the
        // shift it lies in `out..out + run.sprites`, which now holds the run's sprites.
        unsafe {
            if shift != 0 {
                std::ptr::copy(slot.add(src), slot.add(out), run.sprites);
            }
            for j in from.fx..to.fx {
                (*slot.add((lane.owners[j] - shift) as usize)).fx = fx.len() as u16;
                fx.push(lane.fx[j]);
            }
        }
        silhouettes.extend(lane.silhouettes[from.silhouettes..to.silhouettes].iter().map(|&i| i - shift));
        marks.translucent.extend(m.translucent[from.translucent..to.translucent].iter().map(|&t| super::translucent::Marked { index: t.index - shift, ..t }));
        marks.materials.extend(m.materials[from.materials..to.materials].iter().map(|&t| super::custom_material::MaterialMark { index: t.index - shift, ..t }));
        marks.contact_shadows.marks.extend(m.contact_shadows.marks[from.shadows..to.shadows].iter().map(|&t| super::contact_shadow::ContactShadowMark { index: t.index - shift, ..t }));
        marks.treads.extend_shifted(&m.treads, from.treads..to.treads, shift);
        out += run.sprites;
        heads[l] += 1;
        starts[l] = to;
    }
    // SAFETY: every slot in `plan.base..out` holds a sprite the lanes wrote and the join kept.
    unsafe { sprites.set_len(out) };
    plan.fit
}
