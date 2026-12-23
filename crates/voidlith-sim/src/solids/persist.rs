//! Moving Solids in a World Save: building the save, checking one that was read, and putting
//! one back. A save is untrusted input, so `check_save` is where every rule the store relies
//! on is tested, and `load_save` does nothing that can fail.

#[cfg(feature = "sim-actors")]
use super::Crush;
use super::{
    PathMode, PathState, SolidPath, Blocker, MAX_BOX_SIDE, MAX_CRUSHES, MAX_MASK_WORDS, MAX_MOVING_SOLIDS, MAX_SHAPE_WORDS, MAX_SOLID_PIXELS, MovingSolids, ONE, Shape, Slot, Solid, SolidId, SolidPixel, in_world, shape,
};
#[cfg(feature = "sim-actors")]
use super::Obstacle;
#[cfg(feature = "sim-actors")]
use crate::actors::ActorId;
use crate::bubbles::{ActorTime, ActorTimeSave, MAX_SPEED};
use crate::world::materials::Material;
use super::path::Follower;
use super::save::{BlockerSave, CrushSave, PIXEL_BYTES, PathModeSave, PathSave, SolidSave, SolidShapeSave, SolidSlotSave, SolidsSave};
use glam::{IVec2, UVec2};

fn blocker_to(b: Blocker) -> BlockerSave {
    match b {
        Blocker::World => BlockerSave::World,
        Blocker::Solid(id) => BlockerSave::Solid(id.index(), id.generation()),
        #[cfg(feature = "sim-actors")]
        Blocker::Actor(id) => BlockerSave::Actor(id.index() as u32, id.generation()),
    }
}

fn blocker_from(b: BlockerSave) -> Option<Blocker> {
    match b {
        BlockerSave::World => Some(Blocker::World),
        BlockerSave::Solid(i, g) => Some(Blocker::Solid(SolidId::from_parts(i, g))),
        #[cfg(feature = "sim-actors")]
        BlockerSave::Actor(i, g) => Some(Blocker::Actor(ActorId::from_parts(i, g))),
        #[cfg(not(feature = "sim-actors"))]
        BlockerSave::Actor(_, _) => None,
    }
}

impl MovingSolids {
    /// The store as a World Save holds it; `None` while no solid was ever made, as in
    /// `hash_into`, so that a save of format 5 loads and saves again unchanged.
    #[doc(hidden)]
    pub fn to_save(&self) -> Option<SolidsSave> {
        if self.slots.is_empty() {
            return None;
        }
        let slots = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, slot)| SolidSlotSave {
                generation: slot.generation,
                solid: slot.solid.as_ref().map(|s| SolidSave {
                    pos: s.pos.into(),
                    size: s.size.into(),
                    shape: match s.shape {
                        Shape::Box => SolidShapeSave::Box,
                        Shape::Pixels { words, first, count } => SolidShapeSave::Pixels { words, first, count },
                    },
                    vel: s.vel,
                    rem: s.rem,
                    blocked: s.blocked.map(|b| b.map(blocker_to)),
                    time: ActorTimeSave {
                        rate: s.time.rate,
                        count: s.time.count,
                        steps: s.time.steps,
                    },
                    layer: s.layer,
                    color: s.color,
                    fragment: s.fragment,
                    path: self.paths.get(i).and_then(Option::as_ref).map(path_to),
                }),
            })
            .collect();
        #[cfg(feature = "sim-actors")]
        let crushes = self
            .crushes
            .iter()
            .map(|c| CrushSave {
                solid: (c.solid.index(), c.solid.generation()),
                actor: (c.actor.index() as u32, c.actor.generation()),
                dir: c.dir.into(),
                against: match c.against {
                    Obstacle::World => None,
                    Obstacle::Solid(id) => Some((id.index(), id.generation())),
                },
            })
            .collect();
        #[cfg(not(feature = "sim-actors"))]
        let crushes: Vec<CrushSave> = Vec::new();
        let mut pixels = Vec::with_capacity(self.texels.len() * PIXEL_BYTES);
        for px in self.texels.all() {
            pixels.extend_from_slice(&px.rgba);
            pixels.push(px.material.id());
        }
        Some(SolidsSave {
            slots,
            free: self.free.clone(),
            crushes,
            masks: self.masks.all().to_vec(),
            pixels,
        })
    }

    /// Refuses a save the store could not hold without breaking a rule its queries and steps
    /// rely on. Pure: it changes nothing. `load_save` may be called with a save that passed.
    #[doc(hidden)]
    pub fn check_save(save: &SolidsSave) -> Result<(), String> {
        if save.slots.is_empty() {
            return Err("world save holds Moving Solids with no slot (a world that never had one saves none)".into());
        }
        if save.slots.len() > MAX_MOVING_SOLIDS {
            return Err(format!("world save has {} Moving Solid slots (max {MAX_MOVING_SOLIDS})", save.slots.len()));
        }
        let mut listed = vec![false; save.slots.len()];
        for &i in &save.free {
            let i = i as usize;
            match save.slots.get(i) {
                None => return Err(format!("world save Moving Solid free list names slot {i}, which does not exist")),
                Some(slot) if slot.solid.is_some() => return Err(format!("world save Moving Solid free list names slot {i}, which is in use")),
                Some(_) if listed[i] => return Err(format!("world save Moving Solid free list names slot {i} twice")),
                Some(_) => listed[i] = true,
            }
        }
        if let Some(i) = save.slots.iter().zip(&listed).position(|(slot, &free)| slot.solid.is_none() && !free) {
            return Err(format!("world save Moving Solid slot {i} is empty but missing from the free list"));
        }
        if save.masks.len() > MAX_MASK_WORDS {
            return Err(format!("world save has {} Moving Solid mask words (max {MAX_MASK_WORDS})", save.masks.len()));
        }
        if save.pixels.len() % PIXEL_BYTES != 0 {
            return Err(format!("world save Moving Solid pixel bytes ({}) are not a multiple of {PIXEL_BYTES}", save.pixels.len()));
        }
        let texels = save.pixels.len() / PIXEL_BYTES;
        if texels > MAX_SOLID_PIXELS {
            return Err(format!("world save has {texels} Moving Solid pixels (max {MAX_SOLID_PIXELS})"));
        }
        if let Some(n) = save.pixels.chunks_exact(PIXEL_BYTES).position(|px| px[4] as usize >= Material::MAX) {
            return Err(format!("world save Moving Solid pixel {n} has an unknown material id {}", save.pixels[n * PIXEL_BYTES + 4]));
        }

        let mut shapes = Vec::new();
        for (i, slot) in save.slots.iter().enumerate() {
            let Some(solid) = &slot.solid else { continue };
            check_solid(i, solid)?;
            if let SolidShapeSave::Pixels { words, first, count } = solid.shape {
                shapes.push((i, words as u64, first as u64, count as u64));
            }
        }
        // The pools hold the shapes in the order they were made, which is not the slot order.
        shapes.sort_by_key(|&(_, words, ..)| words);
        let (mut next_word, mut next_pixel) = (0u64, 0u64);
        for (i, words, first, count) in shapes {
            let Some(SolidSave { size, .. }) = &save.slots[i].solid else { continue };
            if words != next_word {
                let fault = if words < next_word { "overlaps another shape's" } else { "leaves a gap in the" };
                return Err(format!("world save Moving Solid {i}'s mask span starts at word {words} and {fault} mask pool (expected {next_word})"));
            }
            if first != next_pixel {
                let fault = if first < next_pixel { "overlaps another shape's" } else { "leaves a gap in the" };
                return Err(format!(
                    "world save Moving Solid {i}'s pixel span starts at pixel {first} and {fault} pixel pool (expected {next_pixel})"
                ));
            }
            let stride = shape::stride(size[0]);
            next_word = words + stride as u64 * size[1] as u64;
            next_pixel = first + count;
            if next_word > save.masks.len() as u64 {
                return Err(format!("world save Moving Solid {i}'s mask span reaches past the end of the mask pool"));
            }
            let mask = &save.masks[words as usize..next_word as usize];
            let set: u64 = mask.iter().map(|w| w.count_ones() as u64).sum();
            if set != count {
                return Err(format!("world save Moving Solid {i} counts {count} pixels but its mask sets {set}"));
            }
            let tail = size[0] % 64;
            if tail != 0 && mask.chunks_exact(stride).any(|row| row[stride - 1] >> tail != 0) {
                return Err(format!("world save Moving Solid {i} has a mask bit past its width of {}", size[0]));
            }
            if next_pixel > texels as u64 {
                return Err(format!("world save Moving Solid {i}'s pixel span reaches past the end of the pixel pool"));
            }
        }
        if next_word != save.masks.len() as u64 {
            return Err(format!("world save Moving Solid mask pool holds {} words that no shape owns", save.masks.len() as u64 - next_word));
        }
        if next_pixel != texels as u64 {
            return Err(format!("world save Moving Solid pixel pool holds {} pixels that no shape owns", texels as u64 - next_pixel));
        }

        if save.crushes.len() > MAX_CRUSHES {
            return Err(format!("world save has {} Moving Solid Crush reports (max {MAX_CRUSHES})", save.crushes.len()));
        }
        for (n, c) in save.crushes.iter().enumerate() {
            if !matches!(c.dir, [1 | -1, 0] | [0, 1 | -1]) {
                return Err(format!("world save Moving Solid Crush report {n} has direction {:?}, not one pixel along one axis", c.dir));
            }
        }
        Ok(())
    }

    /// Puts the saved solids in, replacing everything: the records, the free list, the
    /// reports and both pools, byte for byte. `save` must have passed `check_save`. `None`
    /// takes the store back to one that never held a solid. Nothing else changes while the
    /// store was never used and there is nothing to load.
    #[doc(hidden)]
    pub fn load_save(&mut self, save: Option<&SolidsSave>) {
        let Some(save) = save else {
            if !self.slots.is_empty() {
                self.slots.clear();
                self.paths.clear();
                self.free.clear();
                #[cfg(feature = "sim-actors")]
                self.crushes.clear();
                self.masks.clear();
                self.texels.clear();
                self.finish_load();
            }
            return;
        };
        self.reserve();
        self.masks.reserve(MAX_MASK_WORDS);
        self.texels.reserve(MAX_SOLID_PIXELS);
        self.masks.clear();
        self.texels.clear();
        let (words, pixels) = (save.masks.len(), save.pixels.len() / PIXEL_BYTES);
        if let Some(at) = self.masks.take(words, MAX_MASK_WORDS) {
            self.masks.span_mut(at, words).copy_from_slice(&save.masks);
        }
        if let Some(at) = self.texels.take(pixels, MAX_SOLID_PIXELS) {
            for (out, px) in self.texels.span_mut(at, pixels).iter_mut().zip(save.pixels.chunks_exact(PIXEL_BYTES)) {
                *out = SolidPixel {
                    rgba: [px[0], px[1], px[2], px[3]],
                    material: Material::from_number(px[4]),
                };
            }
        }
        self.slots.clear();
        self.slots.extend(save.slots.iter().map(|slot| Slot {
            generation: slot.generation,
            solid: slot.solid.as_ref().map(solid_from),
        }));
        self.free.clear();
        self.free.extend_from_slice(&save.free);
        self.paths.clear();
        if save.slots.iter().any(|s| s.solid.as_ref().is_some_and(|s| s.path.is_some())) {
            self.paths.resize_with(MAX_MOVING_SOLIDS, || None);
            for (slot, saved) in self.paths.iter_mut().zip(&save.slots) {
                *slot = saved.solid.as_ref().and_then(|s| s.path.as_ref()).and_then(path_from);
            }
        }
        #[cfg(feature = "sim-actors")]
        {
            self.crushes.clear();
            self.crushes.extend(save.crushes.iter().map(|c| Crush {
                solid: SolidId::from_parts(c.solid.0, c.solid.1),
                actor: ActorId::from_parts(c.actor.0, c.actor.1),
                dir: IVec2::from(c.dir),
                against: c.against.map_or(Obstacle::World, |(i, g)| Obstacle::Solid(SolidId::from_parts(i, g))),
            }));
        }
        self.finish_load();
    }

    /// What follows from the pools and records having been replaced as a whole.
    fn finish_load(&mut self) {
        self.log.forget();
        self.shape_version = crate::types::Version::next();
        self.records_replaced();
    }
}

fn path_to(f: &Follower) -> PathSave {
    let (p, s) = (&f.path, &f.state);
    PathSave {
        points: p.points().iter().map(|&q| q.into()).collect(),
        speed: p.speed(),
        mode: match p.mode() {
            PathMode::BackAndForth => PathModeSave::BackAndForth,
            PathMode::Loop => PathModeSave::Loop,
            PathMode::Once => PathModeSave::Once,
        },
        wait: p.wait(),
        leg: s.leg,
        forward: s.forward,
        along: s.along,
        waiting: s.waiting,
        done: s.done,
    }
}

fn path_from(p: &PathSave) -> Option<Follower> {
    let points: Vec<IVec2> = p.points.iter().map(|&q| IVec2::from(q)).collect();
    let mode = match p.mode {
        PathModeSave::BackAndForth => PathMode::BackAndForth,
        PathModeSave::Loop => PathMode::Loop,
        PathModeSave::Once => PathMode::Once,
    };
    let path = SolidPath::new(&points, p.speed, mode, p.wait).ok()?;
    let state = PathState { leg: p.leg, forward: p.forward, along: p.along, waiting: p.waiting, done: p.done };
    (path.points().len() == points.len() && path.speed() == p.speed && path.accepts(&state)).then_some(Follower { path, state })
}

fn check_path(i: usize, p: &PathSave) -> Result<(), String> {
    match path_from(p) {
        Some(_) => Ok(()),
        None => Err(format!("world save Moving Solid {i} has a path that is not one this engine makes: {} points, speed {}, leg {}, along {}", p.points.len(), p.speed, p.leg, p.along)),
    }
}

fn solid_from(s: &SolidSave) -> Solid {
    Solid {
        pos: IVec2::from(s.pos),
        size: UVec2::from(s.size),
        shape: match s.shape {
            SolidShapeSave::Box => Shape::Box,
            SolidShapeSave::Pixels { words, first, count } => Shape::Pixels { words, first, count },
        },
        vel: s.vel,
        rem: s.rem,
        blocked: s.blocked.map(|b| b.and_then(blocker_from)),
        time: ActorTime {
            rate: s.time.rate,
            count: s.time.count,
            steps: s.time.steps,
        },
        layer: s.layer,
        color: s.color,
        fragment: s.fragment,
    }
}

/// The rules for one record that do not depend on the pools.
fn check_solid(i: usize, s: &SolidSave) -> Result<(), String> {
    if !in_world(IVec2::from(s.pos)) {
        return Err(format!("world save Moving Solid {i} is at {:?}, outside the world", s.pos));
    }
    match s.shape {
        SolidShapeSave::Box => {
            if s.size.contains(&0) {
                return Err(format!("world save Moving Solid {i} is a box with a side of 0 ({:?})", s.size));
            }
            if s.size.iter().any(|&side| side > MAX_BOX_SIDE) {
                return Err(format!("world save Moving Solid {i} is a box larger than {MAX_BOX_SIDE} pixels a side ({:?})", s.size));
            }
        }
        SolidShapeSave::Pixels { count, .. } => {
            if s.size.contains(&0) {
                return Err(format!("world save Moving Solid {i} is a pixel shape with a side of 0 ({:?})", s.size));
            }
            let words = shape::stride(s.size[0]) as u64 * s.size[1] as u64;
            if words > MAX_SHAPE_WORDS as u64 {
                return Err(format!("world save Moving Solid {i} is a pixel shape of {words} mask words (max {MAX_SHAPE_WORDS})"));
            }
            if count == 0 {
                return Err(format!("world save Moving Solid {i} is a pixel shape with no pixel"));
            }
        }
    }
    if let Some(path) = &s.path {
        if s.fragment {
            return Err(format!("world save Moving Solid {i} is a Fragment with a path"));
        }
        check_path(i, path)?;
    }
    if s.fragment && matches!(s.shape, SolidShapeSave::Box) {
        return Err(format!("world save Moving Solid {i} is a Fragment with a box shape (a Fragment is always made of pixels)"));
    }
    let limit = (MAX_SPEED * ONE as f32) as u32;
    if s.vel.iter().any(|v| v.unsigned_abs() > limit) {
        return Err(format!("world save Moving Solid {i} has velocity {:?}, over the speed limit of {limit} (1/65536 pixel a tick)", s.vel));
    }
    if s.rem.iter().any(|r| r.unsigned_abs() > ONE as u32) {
        return Err(format!("world save Moving Solid {i} has a remainder {:?} of more than one pixel", s.rem));
    }
    if !s.time.rate.is_finite() || !s.time.count.is_finite() {
        return Err(format!("world save Moving Solid {i} has a clock that is not a number"));
    }
    if s.time.steps > 4 {
        return Err(format!("world save Moving Solid {i} has a clock of {} steps (max 4)", s.time.steps));
    }
    Ok(())
}
