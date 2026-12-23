//! Moving Solids (SPEC.md section 15.3): rigid shapes that block movement as terrain does and
//! move in whole pixels without turning. A Moving Solid carries the actors standing on it,
//! pushes the actors in its way, and reports a Crush for an actor it cannot push because
//! something solid is behind it. Platforms, lifts and crushers are Moving Solids.
//!
//! They are not actors. They live in `World::solids`, a store of fixed size that holds no
//! memory until the first one is made and never allocates again after that.
//!
//! They are simulation state, as actors are. The store can be saved and put back exactly
//! (`SolidsSnapshot`), it adds itself to a state hash, and each solid has its own clock in a
//! time bubble (`MovingSolids::clock`).
//!
//! A Fragment (SPEC.md section 13.1) is a Moving Solid the engine makes itself, of terrain
//! that nothing holds any more. Gravity moves it, and where it first touches the ground
//! `World::step_solids` writes it back into the terrain.

#[doc(hidden)]
pub mod draw;
mod log;
pub mod path;
#[cfg(feature = "save")]
mod persist;
#[cfg(feature = "save")]
pub mod save;
mod shape;
mod state;

#[cfg(feature = "save")]
pub use save::{BlockerSave, CrushSave, PathModeSave, PathSave, SolidSave, SolidShapeSave, SolidSlotSave, SolidsSave};

#[cfg(feature = "sim-actors")]
use crate::actors::{Actor, ActorId};
use crate::bubbles::{ActorTime, Bubbles, MAX_SPEED};
use crate::sim_state::ActorsSlot;
use crate::world::materials::Material;
use crate::world::Ground;
use glam::{IVec2, UVec2, Vec2};
use log::ShapeLog;
use path::Follower;
pub use path::{PathError, PathMode, PathState, SolidPath};
use shape::{Bank, IRect, Mask};
#[doc(hidden)]
pub use state::SolidsSnapshot;

/// The most Moving Solids at once. One more is refused with `SolidError::Full`.
pub const MAX_MOVING_SOLIDS: usize = 64;

/// The most Crush reports of one tick. More are dropped and counted.
pub const MAX_CRUSHES: usize = 64;

/// The most pixels all pixel-shaped Moving Solids keep between them.
pub const MAX_SOLID_PIXELS: usize = 65_536;

/// The most mask words (64 pixels of a row each) one pixel shape's bounding box may take:
/// 256 by 256 pixels, or 1024 by 64. A box shape takes none.
pub const MAX_SHAPE_WORDS: usize = 1024;

/// The mask words all pixel shapes share: 1,048,576 pixels of bounding box, 128 KiB.
#[doc(hidden)]
pub const MAX_MASK_WORDS: usize = 16_384;

/// The longest side of a box shape, in pixels.
const MAX_BOX_SIDE: u32 = 65_536;

/// The most bytes of pixel shapes kept for undoing, whatever `MovingSolids::keep_edits` is
/// given: 4 MiB, about nine times what all pixel shapes can hold at once.
const MAX_SHAPE_LOG_BYTES: usize = 4 << 20;

/// How far from the origin a solid's top-left pixel may be, on each axis: 2^30 pixels. It
/// keeps every sum of a position and a size inside the numbers.
const WORLD_EDGE: i32 = 1 << 30;

/// One whole pixel of motion. Velocity and the part of a pixel a solid has gathered are
/// whole numbers of 1/65536 pixel, so that a replay moves it exactly as the first run did.
#[doc(hidden)]
pub const ONE: i32 = 1 << 16;

/// A handle to a Moving Solid. Safe to keep after the solid is removed: it then names nothing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SolidId {
    index: u16,
    generation: u32,
}

impl SolidId {
    /// A number that names this handle exactly, for a game that keeps handles in its own
    /// saved state (`Game::save_state`).
    pub fn to_number(self) -> f64 {
        self.index as f64 + self.generation as f64 * 65_536.0
    }

    /// The handle `to_number` gave the number for.
    pub fn from_number(n: f64) -> SolidId {
        let n = n.max(0.0) as u64;
        SolidId { index: (n % 65_536) as u16, generation: (n / 65_536) as u32 }
    }

    #[doc(hidden)]
    pub fn index(self) -> u16 {
        self.index
    }

    #[doc(hidden)]
    pub fn generation(self) -> u32 {
        self.generation
    }

    #[doc(hidden)]
    pub fn from_parts(index: u16, generation: u32) -> SolidId {
        SolidId { index, generation }
    }
}

/// Something solid that does not give way: what an actor was pushed against.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// Terrain, a solid tile or a tile object's box.
    World,
    /// Another Moving Solid.
    Solid(SolidId),
}

/// What stopped a Moving Solid on one axis.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Blocker {
    /// Terrain, a solid tile or a tile object's box.
    World,
    /// Another Moving Solid. Moving Solids block each other and never carry each other.
    Solid(SolidId),
    /// An actor it could not push out of the way. A `Crush` was reported for it.
    #[cfg(feature = "sim-actors")]
    Actor(ActorId),
}

/// A Moving Solid pushed an actor into something solid. The solid stopped and the actor is
/// where it was: the engine does nothing else to it, and the game decides what it means.
///
/// There is one report for a solid and an actor in each tick in which the solid was stopped
/// that way, however many pixels or steps it pressed. It comes again in the next tick while
/// the solid still presses.
#[cfg(feature = "sim-actors")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Crush {
    pub solid: SolidId,
    pub actor: ActorId,
    /// The way the solid was moving: (1, 0), (-1, 0), (0, 1) or (0, -1).
    pub dir: IVec2,
    /// What the actor could not be pushed into.
    pub against: Obstacle,
}

/// Why a Moving Solid was not made. Nothing changes when one is returned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SolidError {
    /// `MAX_MOVING_SOLIDS` exist already.
    Full,
    /// The pixel shapes that exist leave no room for this one (`MAX_SOLID_PIXELS`, or the
    /// bounding boxes of all of them). Removing one makes room.
    NoPixelRoom,
    /// The shape is too large to ever fit: a pixel shape whose bounding box takes more than
    /// `MAX_SHAPE_WORDS`, or a box with a side above 65,536 pixels.
    TooLarge,
    /// The shape has no pixel: a side of 0, or an image with no opaque pixel.
    Empty,
    /// The position is more than 2^30 pixels from the origin on an axis.
    OutOfWorld,
    /// The image is not `w * h * 4` bytes.
    BadPixels,
}

impl std::fmt::Display for SolidError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SolidError::Full => "the Moving Solid store is full",
            SolidError::NoPixelRoom => "the Moving Solid store has no room left for this shape's pixels",
            SolidError::TooLarge => "the shape is too large for a Moving Solid",
            SolidError::Empty => "the shape has no pixel",
            SolidError::OutOfWorld => "the position is too far from the origin for a Moving Solid",
            SolidError::BadPixels => "the image is not w * h * 4 bytes",
        })
    }
}

impl std::error::Error for SolidError {}

/// One pixel of a pixel-shaped Moving Solid: what a terrain pixel holds, so that a shape
/// lifted out of the terrain can be put back as it was.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SolidPixel {
    pub rgba: [u8; 4],
    pub material: Material,
}

/// What a game reads of one Moving Solid: a copy, made on request. The game writes only its
/// velocity (`MovingSolids::set_velocity`); the engine writes the rest.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MovingSolid {
    /// The top-left pixel of its bounding box, in world pixels. Always whole.
    pub pos: IVec2,
    /// The size of its bounding box, in pixels.
    pub size: UVec2,
    /// Pixels a tick, as last set, to the nearest 1/65536. The engine never changes it: a
    /// blocked solid keeps its velocity and tries again. A Fragment's is the engine's: it
    /// grows by gravity in each step.
    pub vel: Vec2,
    /// What stopped it along x in its last step; `None` if it moved freely or did not try.
    pub blocked_x: Option<Blocker>,
    /// What stopped it along y in its last step.
    pub blocked_y: Option<Blocker>,
    /// How many pixels its shape keeps (`MovingSolids::pixels`); 0 for a box.
    pub pixels: u32,
    /// Its own time, as an actor's: how many steps it takes in a tick. One by default.
    pub time: ActorTime,
    /// The layer it is drawn on (`MovingSolids::set_layer`).
    pub layer: u8,
    /// The colour a box is drawn in (`MovingSolids::set_color`). A pixel shape draws its own pixels.
    pub color: [u8; 3],
    /// It is a Fragment: terrain that nothing held any more (`Terrain::set_fragments`). It
    /// falls, and the engine makes it terrain again where it first touches the ground.
    pub fragment: bool,
}

impl MovingSolid {
    /// What stopped it in its last step, on either axis; x first.
    pub fn blocked(&self) -> Option<Blocker> {
        self.blocked_x.or(self.blocked_y)
    }

    /// Its bounding box in the world as (min, max), the form `World::solid_box` takes.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        (self.pos.as_vec2(), (self.pos + self.size.as_ivec2()).as_vec2())
    }
}

/// Which pixels of a solid's bounding box are solid.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Shape {
    /// All of them. Keeps nothing.
    Box,
    /// Those set in a bit mask of the box: `stride(w) * h` words of `MovingSolids::masks`
    /// from `words`. Each set pixel keeps a `SolidPixel`, in row order, `count` of them from
    /// `first` in `MovingSolids::texels`.
    Pixels { words: u32, first: u32, count: u32 },
}

/// One Moving Solid. Plain data of a fixed size.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Solid {
    pos: IVec2,
    size: UVec2,
    shape: Shape,
    /// Each axis in 1/65536 pixel a tick, within `MAX_SPEED`.
    vel: [i32; 2],
    /// The part of a pixel gathered on each axis, in 1/65536 pixel, less than a pixel in
    /// size. Exactly one pixel marks a pixel that was blocked and stays due.
    rem: [i32; 2],
    blocked: [Option<Blocker>; 2],
    time: ActorTime,
    /// How it is drawn; not state of the motion.
    layer: u8,
    color: [u8; 3],
    /// A piece of terrain that is falling (SPEC 13.1). Gravity moves it, and it goes back
    /// into the terrain where it first touches the ground (`World::step_solids`).
    fragment: bool,
}

/// The colour of a box nobody coloured: a neutral stone grey.
const DEFAULT_SOLID_COLOR: [u8; 3] = [112, 112, 124];

impl Solid {
    fn rect(&self) -> IRect {
        IRect::new(self.pos, self.size.x, self.size.y)
    }
}

#[derive(Copy, Clone, Debug)]
struct Slot {
    generation: u32,
    solid: Option<Solid>,
}

/// The Moving Solids of a world: `World::solids`.
#[derive(Clone, Debug, Default)]
pub struct MovingSolids {
    /// The slots ever used.
    slots: Vec<Slot>,
    /// Slots freed, the last freed taken first.
    free: Vec<u16>,
    /// How many exist: the one thing a query or a tick reads while there are none.
    live: u32,
    /// A rectangle that holds every solid. Exact at the start of each step and grown by
    /// every solid made or moved since, so a query outside it stops there.
    bounds: IRect,
    /// The bit masks of the pixel shapes, end to end.
    masks: Bank<u64>,
    /// The pixels of the pixel shapes, end to end.
    texels: Bank<SolidPixel>,
    /// The Crushes of the last step. Never grows past `MAX_CRUSHES`.
    #[cfg(feature = "sim-actors")]
    crushes: Vec<Crush>,
    /// Counted since the start, as the actors' dropped events are: not state, so a rewind
    /// does not take it back.
    #[cfg(feature = "sim-actors")]
    dropped_crushes: u32,
    /// What makes the two pools something a rewind can take back (`keep_edits`).
    log: ShapeLog,
    /// Some solid's clock may be off the default, so `clock` has to look. Not state.
    timed: bool,
    /// The actor slots near the solid being moved. Working memory, not state.
    #[cfg(feature = "sim-actors")]
    near: Vec<u32>,
    /// What the solids did to each actor slot in this tick. Working memory, not state.
    #[cfg(feature = "sim-actors")]
    touched: Vec<Touched>,
    /// The version of the pools, new with each shape made or taken away and each rewind or
    /// load that put other pools back, so that the GPU copy of the pools can tell when to
    /// upload them again. A moving solid changes no pool. Not state.
    shape_version: crate::types::Version,
    /// The Fragments whose fall ended in this step, in slot order, until `settle` takes
    /// them out. Working memory, not state: empty between ticks.
    landed: Vec<SolidId>,
    paths: Vec<Option<Follower>>,
}

/// How one step of a solid ended.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Step {
    /// It is where its velocity took it, or where something stopped it.
    Done,
    /// It is a Fragment and it touched the ground: its fall is over.
    Landed,
}

/// What the solids did to one actor in this tick: each field is a solid's slot, or `NO_SOLID`.
#[cfg(feature = "sim-actors")]
#[derive(Copy, Clone, Debug)]
struct Touched {
    /// The solid that carried it along x and along y: an actor that stands on two solids
    /// moving together is carried once, by the first.
    carrier: [u8; 2],
    /// The solid that last reported a Crush for it, whether the report was kept or dropped.
    crusher: u8,
}

#[cfg(feature = "sim-actors")]
const NO_SOLID: u8 = u8::MAX;

fn in_world(pos: IVec2) -> bool {
    let near = -WORLD_EDGE..=WORLD_EDGE;
    near.contains(&pos.x) && near.contains(&pos.y)
}

/// Each axis in 1/65536 pixel, held to `MAX_SPEED`; not a number counts as none.
fn fixed(vel: Vec2) -> [i32; 2] {
    let axis = |v: f32| if v.is_finite() { (v.clamp(-MAX_SPEED, MAX_SPEED) * ONE as f32).round() as i32 } else { 0 };
    [axis(vel.x), axis(vel.y)]
}

impl MovingSolids {
    /// `World::copy_from` for the Moving Solids: everything but the log that makes the
    /// shapes something a rewind can take back (`keep_edits`).
    #[cfg(feature = "foresight")]
    pub(crate) fn copy_from(&mut self, from: &MovingSolids) {
        let MovingSolids {
            slots,
            free,
            live,
            bounds,
            masks,
            texels,
            #[cfg(feature = "sim-actors")]
            crushes,
            #[cfg(feature = "sim-actors")]
            dropped_crushes,
            log: _,
            timed,
            #[cfg(feature = "sim-actors")]
            near,
            #[cfg(feature = "sim-actors")]
            touched,
            shape_version,
            landed,
            paths,
        } = from;
        self.slots.clone_from(slots);
        self.free.clone_from(free);
        (self.live, self.bounds, self.timed, self.shape_version) = (*live, *bounds, *timed, *shape_version);
        self.masks.clone_from(masks);
        self.texels.clone_from(texels);
        #[cfg(feature = "sim-actors")]
        {
            self.crushes.clone_from(crushes);
            self.dropped_crushes = *dropped_crushes;
            self.near.clone_from(near);
            self.touched.clone_from(touched);
        }
        self.landed.clone_from(landed);
        self.paths.clone_from(paths);
    }

    /// Adds a Moving Solid that fills a box: `size` pixels with its top-left pixel at `pos`.
    /// It starts at rest. Nothing is checked or moved if it covers an actor or the world.
    pub fn add_box(&mut self, pos: IVec2, size: UVec2) -> Result<SolidId, SolidError> {
        if size.x == 0 || size.y == 0 {
            return Err(SolidError::Empty);
        }
        if size.x > MAX_BOX_SIDE || size.y > MAX_BOX_SIDE {
            return Err(SolidError::TooLarge);
        }
        if !in_world(pos) {
            return Err(SolidError::OutOfWorld);
        }
        self.insert(pos, size, Shape::Box)
    }

    /// Adds a Moving Solid shaped like an image's opaque pixels: alpha 128 or more, the
    /// engine's rule for sprites. `rgba` is `w * h * 4` bytes, row by row, the bytes a sprite
    /// is made from. `pos` is where the image's top-left pixel sits, and transparent margins
    /// are kept, so the sprite drawn at `pos` lines up with it. Its pixels are kept as rock.
    pub fn add_pixels(&mut self, pos: IVec2, w: u32, h: u32, rgba: &[u8]) -> Result<SolidId, SolidError> {
        if rgba.len() % 4 != 0 || (rgba.len() / 4) as u64 != w as u64 * h as u64 {
            return Err(SolidError::BadPixels);
        }
        self.add_pixels_with(pos, UVec2::new(w, h), |x, y| {
            let i = (y as usize * w as usize + x as usize) * 4;
            (rgba[i + 3] >= 128).then(|| SolidPixel { rgba: [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]], material: Material::Rock })
        })
    }

    /// Adds a Moving Solid of the pixels `pixel` gives: it is asked for each pixel of the
    /// bounding box, row by row, and `None` leaves that one out. Each pixel keeps its colour
    /// and material (`pixels`). It starts at rest.
    pub fn add_pixels_with(&mut self, pos: IVec2, size: UVec2, mut pixel: impl FnMut(u32, u32) -> Option<SolidPixel>) -> Result<SolidId, SolidError> {
        if size.x == 0 || size.y == 0 {
            return Err(SolidError::Empty);
        }
        let words = shape::stride(size.x) as u64 * size.y as u64;
        if words > MAX_SHAPE_WORDS as u64 {
            return Err(SolidError::TooLarge);
        }
        if !in_world(pos) {
            return Err(SolidError::OutOfWorld);
        }
        if self.is_full() {
            return Err(SolidError::Full);
        }
        // All the room pixel shapes can ever take, once, so that no later one allocates.
        self.masks.reserve(MAX_MASK_WORDS);
        self.texels.reserve(MAX_SOLID_PIXELS);
        let (masks_before, first) = (self.masks.len(), self.texels.len());
        let Some(at) = self.masks.take(words as usize, MAX_MASK_WORDS) else {
            return Err(SolidError::NoPixelRoom);
        };
        let mut refused = None;
        'fill: for y in 0..size.y {
            for x in 0..size.x {
                let Some(px) = pixel(x, y) else { continue };
                let Some(slot) = self.texels.take(1, MAX_SOLID_PIXELS) else {
                    refused = Some(SolidError::NoPixelRoom);
                    break 'fill;
                };
                self.texels.span_mut(slot, 1)[0] = px;
                shape::set(self.masks.span_mut(at, words as usize), size.x, x, y);
            }
        }
        let count = self.texels.len() - first;
        if count == 0 {
            refused = refused.or(Some(SolidError::Empty));
        }
        if let Some(why) = refused {
            self.masks.truncate(masks_before);
            self.texels.truncate(first);
            return Err(why);
        }
        self.log.record(true, at, self.masks.span(at, words as usize), first as u32, self.texels.span(first as u32, count));
        self.insert(pos, size, Shape::Pixels { words: at, first: first as u32, count: count as u32 })
    }

    /// Adds a Fragment: a pixel shape, as `add_pixels_with` makes one, that falls and is
    /// drawn on `layer`. It starts at `vel`, in pixels a tick, held as `set_velocity` holds it.
    #[doc(hidden)]
    pub fn add_fragment(&mut self, pos: IVec2, size: UVec2, vel: Vec2, layer: u8, pixel: impl FnMut(u32, u32) -> Option<SolidPixel>) -> Result<SolidId, SolidError> {
        let id = self.add_pixels_with(pos, size, pixel)?;
        if let Some(solid) = self.slot_mut(id) {
            (solid.fragment, solid.vel, solid.layer) = (true, fixed(vel), layer);
        }
        Ok(id)
    }

    fn is_full(&self) -> bool {
        self.free.is_empty() && self.slots.len() == MAX_MOVING_SOLIDS
    }

    fn insert(&mut self, pos: IVec2, size: UVec2, shape: Shape) -> Result<SolidId, SolidError> {
        let index = match self.free.pop() {
            Some(i) => i as usize,
            None if self.slots.len() < MAX_MOVING_SOLIDS => {
                self.reserve();
                self.slots.push(Slot { generation: 0, solid: None });
                self.slots.len() - 1
            }
            None => return Err(SolidError::Full),
        };
        let solid = Solid { pos, size, shape, vel: [0; 2], rem: [0; 2], blocked: [None; 2], time: ActorTime::default(), layer: 0, color: DEFAULT_SOLID_COLOR, fragment: false };
        self.shape_version = crate::types::Version::next();
        self.bounds = if self.live == 0 { solid.rect() } else { self.bounds.union(solid.rect()) };
        self.live += 1;
        let slot = &mut self.slots[index];
        slot.solid = Some(solid);
        Ok(SolidId { index: index as u16, generation: slot.generation })
    }

    /// Takes the memory of every record and report at once, so that adding and reporting
    /// never allocate again.
    fn reserve(&mut self) {
        if self.slots.capacity() < MAX_MOVING_SOLIDS {
            self.slots.reserve_exact(MAX_MOVING_SOLIDS - self.slots.len());
            self.free.reserve_exact(MAX_MOVING_SOLIDS - self.free.len());
        #[cfg(feature = "sim-actors")]
        {
            self.crushes.reserve_exact(MAX_CRUSHES - self.crushes.len());
        }
            self.landed.reserve_exact(MAX_MOVING_SOLIDS - self.landed.len());
        }
    }

    /// The smallest rectangle that holds every solid.
    fn exact_bounds(&self) -> IRect {
        self.slots.iter().filter_map(|s| s.solid.as_ref()).fold(IRect::NOWHERE, |all, s| all.union(s.rect()))
    }

    /// Sets what follows from the records, after they were put in as a whole: a query before
    /// the next step must find every solid, and a record may hold a clock that is in a bubble.
    fn records_replaced(&mut self) {
        self.live = self.slots.iter().filter(|s| s.solid.is_some()).count() as u32;
        self.bounds = self.exact_bounds();
        self.timed = true;
    }

    fn slot_of(&self, id: SolidId) -> Option<&Solid> {
        self.slots.get(id.index as usize).filter(|s| s.generation == id.generation)?.solid.as_ref()
    }

    fn id_at(&self, i: usize) -> SolidId {
        SolidId { index: i as u16, generation: self.slots[i].generation }
    }

    /// Takes the solid out of the world. False if it was gone already. Reports that name it
    /// stay until the next step.
    pub fn remove(&mut self, id: SolidId) -> bool {
        let Some(slot) = self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation) else { return false };
        let Some(solid) = slot.solid.take() else { return false };
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index);
        self.clear_path_at(id.index as usize);
        self.live -= 1;
        self.shape_version = crate::types::Version::next();
        if let Shape::Pixels { words, first, count } = solid.shape {
            let len = shape::stride(solid.size.x) * solid.size.y as usize;
            self.log.record(false, words, self.masks.span(words, len), first, self.texels.span(first, count as usize));
            self.masks.give_back(words, len);
            self.texels.give_back(first, count as usize);
            for other in self.slots.iter_mut().filter_map(|s| s.solid.as_mut()) {
                if let Shape::Pixels { words: w, first: f, .. } = &mut other.shape
                    && *w > words
                {
                    *w -= len as u32;
                    *f -= count;
                }
            }
        }
        true
    }

    /// Removes every Moving Solid and every report, and keeps the memory.
    pub fn clear(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate().rev() {
            if slot.solid.take().is_some() {
                slot.generation = slot.generation.wrapping_add(1);
                self.free.push(i as u16);
            }
        }
        self.live = 0;
        self.paths.iter_mut().for_each(|p| *p = None);
        self.shape_version = crate::types::Version::next();
        if self.masks.len() != 0 {
            self.log.record(false, 0, self.masks.all(), 0, self.texels.all());
        }
        self.masks.clear();
        self.texels.clear();
        #[cfg(feature = "sim-actors")]
        self.crushes.clear();
    }

    /// Makes the adding and the removal of pixel shapes something a rewind can take back, as
    /// `World::keep_edits` does for terrain and tiles, and with its number: 12 bytes of
    /// shapes are kept for each entry, at most 4 MiB. A shape's mask and pixels are kept
    /// when it is made and again when it is removed. 0, the default, keeps nothing: a rewind
    /// then cannot cross either. Box solids need none of this. Forgets what was kept before.
    #[doc(hidden)]
    pub fn keep_edits(&mut self, entries: usize) {
        self.log.keep(entries.saturating_mul(12).min(MAX_SHAPE_LOG_BYTES));
    }

    /// Runs each solid's clock for this tick, before the scripts, as `Actors::clock` runs the
    /// actors': how many steps it takes, from the rate of the time bubbles round the centre
    /// of its bounding box. With no bubbles every solid takes one step, and this costs
    /// nothing once their clocks are back to the default.
    pub fn clock(&mut self, bubbles: &Bubbles) {
        if bubbles.is_empty() {
            if std::mem::take(&mut self.timed) {
                for solid in self.slots.iter_mut().filter_map(|s| s.solid.as_mut()) {
                    solid.time = ActorTime::default();
                }
            }
            return;
        }
        self.timed = true;
        for solid in self.slots.iter_mut().filter_map(|s| s.solid.as_mut()) {
            solid.time.advance(bubbles.rate_at(solid.pos.as_vec2() + solid.size.as_vec2() * 0.5));
        }
    }

    /// Sets how far the solid moves in a tick, in pixels. Fractions are kept and add up, and
    /// it stays set until set again. Each axis is held to `actors::MAX_SPEED`, and a value
    /// that is not a number counts as 0. False, and nothing changes, if the solid is gone or
    /// follows a path.
    pub fn set_velocity(&mut self, id: SolidId, vel: Vec2) -> bool {
        if self.path(id).is_some() {
            return false;
        }
        let Some(solid) = self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation).and_then(|s| s.solid.as_mut()) else {
            return false;
        };
        solid.vel = fixed(vel);
        true
    }

    /// Makes the solid follow `path` from its first point: the solid
    /// stays where it is until its first step, and goes to the pixel it is due at in each step
    /// from there, so a path that does not begin at its position brings it there at up to 16
    /// pixels a step. While it has a path, `set_velocity` is refused. A Fragment cannot have
    /// one. False, and nothing changes, if the solid is gone or a Fragment.
    pub fn set_path(&mut self, id: SolidId, path: SolidPath) -> bool {
        if self.slot_of(id).is_none_or(|s| s.fragment) {
            return false;
        }
        if self.paths.is_empty() {
            self.paths.resize_with(MAX_MOVING_SOLIDS, || None);
        }
        self.paths[id.index as usize] = Some(Follower::new(path));
        self.slots[id.index as usize].solid.as_mut().unwrap().vel = [0; 2];
        true
    }

    /// Takes the path off the solid, which keeps the velocity it has now. False if it had none or is gone.
    pub fn clear_path(&mut self, id: SolidId) -> bool {
        if self.path(id).is_none() {
            return false;
        }
        self.clear_path_at(id.index as usize);
        true
    }

    /// The path of the solid and where it is on it.
    pub fn path(&self, id: SolidId) -> Option<(&SolidPath, PathState)> {
        self.slot_of(id)?;
        let f = self.paths.get(id.index as usize)?.as_ref()?;
        Some((&f.path, f.state))
    }

    fn clear_path_at(&mut self, i: usize) {
        if let Some(p) = self.paths.get_mut(i) {
            *p = None;
        }
    }

    /// Sets the layer the solid is drawn on, as `Frame::sprite(..).layer(n)` takes it: it
    /// sorts with the sprites, tiles and terrain of that layer, and takes that layer's parallax.
    /// Zero until set. False, and nothing changes, if the solid is gone.
    pub fn set_layer(&mut self, id: SolidId, layer: u8) -> bool {
        self.slot_mut(id).map(|s| s.layer = layer).is_some()
    }

    /// Sets the colour a box is drawn in (sRGB). False, and nothing changes, if the solid is
    /// gone or has a pixel shape, which draws its own pixels.
    pub fn set_color(&mut self, id: SolidId, rgb: [u8; 3]) -> bool {
        self.slot_mut(id).filter(|s| s.shape == Shape::Box).map(|s| s.color = rgb).is_some()
    }

    fn slot_mut(&mut self, id: SolidId) -> Option<&mut Solid> {
        self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation)?.solid.as_mut()
    }

    fn view(solid: &Solid) -> MovingSolid {
        MovingSolid {
            pos: solid.pos,
            size: solid.size,
            vel: Vec2::new(solid.vel[0] as f32, solid.vel[1] as f32) / ONE as f32,
            blocked_x: solid.blocked[0],
            blocked_y: solid.blocked[1],
            pixels: match solid.shape {
                Shape::Box => 0,
                Shape::Pixels { count, .. } => count,
            },
            time: solid.time,
            layer: solid.layer,
            color: solid.color,
            fragment: solid.fragment,
        }
    }

    /// The solid as it is now, while it exists.
    pub fn get(&self, id: SolidId) -> Option<MovingSolid> {
        self.slot_of(id).map(Self::view)
    }

    /// Every Moving Solid, in the order of its slot, which is the order they move in.
    pub fn iter(&self) -> impl Iterator<Item = (SolidId, MovingSolid)> + '_ {
        self.slots.iter().enumerate().filter_map(|(i, s)| Some((SolidId { index: i as u16, generation: s.generation }, Self::view(s.solid.as_ref()?))))
    }

    /// The pixels of a pixel-shaped solid, row by row: where each is in its bounding box,
    /// and its colour and material. Nothing for a box, or a solid that is gone.
    pub fn pixels(&self, id: SolidId) -> impl Iterator<Item = (UVec2, SolidPixel)> + Clone + '_ {
        let (cells, texels) = match self.slot_of(id) {
            Some(Solid { shape: Shape::Pixels { first, count, .. }, .. }) => {
                let i = id.index as usize;
                (self.mask(i).map(|m| m.cells()), self.texels.span(*first, *count as usize))
            }
            _ => (None, &[][..]),
        };
        cells.into_iter().flatten().zip(texels).map(|((x, y), px)| (UVec2::new(x, y), *px))
    }

    pub fn len(&self) -> usize {
        self.live as usize
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// The Crushes of the last step: actors a Moving Solid pushed into something solid.
    /// They are made when the solids move, after `update` and the scripts; `update` reads
    /// them in the next tick, and the next step replaces them.
    #[cfg(feature = "sim-actors")]
    pub fn crushes(&self) -> &[Crush] {
        &self.crushes
    }

    /// How many Crushes were dropped because a tick had more than `MAX_CRUSHES`, since the
    /// start: one for a solid and an actor in a tick, as a report is. A rewind does not take
    /// it back.
    #[cfg(feature = "sim-actors")]
    pub fn dropped_crushes(&self) -> u32 {
        self.dropped_crushes
    }

    /// Is the world position inside a Moving Solid? One test while there are none.
    #[inline]
    pub fn solid(&self, p: Vec2) -> bool {
        self.live != 0 && self.first_covering(IRect::pixel(p)).is_some()
    }

    /// Does a world-space box overlap a Moving Solid? The box covers the pixels it covers
    /// in `Terrain::overlaps`. One test while there are none.
    #[inline]
    pub fn overlaps(&self, min: Vec2, max: Vec2) -> bool {
        self.live != 0 && self.first_covering(IRect::from_box(min, max)).is_some()
    }

    /// The first solid, in slot order, with a pixel inside these world pixels.
    #[inline(never)]
    fn first_covering(&self, pixels: IRect) -> Option<usize> {
        if !self.bounds.intersects(pixels) {
            return None;
        }
        (0..self.slots.len()).find(|&i| self.covers(i, pixels))
    }

    /// The bit mask of solid `i`, if its shape is one.
    fn mask(&self, i: usize) -> Option<Mask<'_>> {
        let solid = self.slots[i].solid.as_ref()?;
        let Shape::Pixels { words, .. } = solid.shape else { return None };
        let len = shape::stride(solid.size.x) * solid.size.y as usize;
        Some(Mask { words: self.masks.span(words, len), w: solid.size.x, h: solid.size.y })
    }

    /// Does solid `i` have a pixel inside these world pixels?
    fn covers(&self, i: usize, pixels: IRect) -> bool {
        let Some(solid) = &self.slots[i].solid else { return false };
        if !solid.rect().intersects(pixels) {
            return false;
        }
        matches!(solid.shape, Shape::Box) || self.mask_covers(i, pixels)
    }

    #[inline(never)]
    fn mask_covers(&self, i: usize, pixels: IRect) -> bool {
        let (Some(solid), Some(mask)) = (&self.slots[i].solid, self.mask(i)) else { return false };
        mask.any_in(pixels.shifted(-solid.pos))
    }

    /// Calls `hit` with strips of the world pixels solid `i` would newly cover by moving one
    /// pixel along `d`; true as soon as one call is.
    ///
    /// Only the pixels it newly covers, not its whole shape: the two agree while it overlaps
    /// nothing, and a solid that something solid came to rest in (sand that fell into it)
    /// can still move away.
    fn entering(&self, i: usize, d: IVec2, mut hit: impl FnMut(IRect) -> bool) -> bool {
        let Some(solid) = &self.slots[i].solid else { return false };
        match self.mask(i) {
            None => {
                let r = solid.rect();
                hit(match (d.x, d.y) {
                    (1, _) => IRect { x0: r.x1, x1: r.x1 + 1, ..r },
                    (-1, _) => IRect { x0: r.x0 - 1, x1: r.x0, ..r },
                    (_, 1) => IRect { y0: r.y1, y1: r.y1 + 1, ..r },
                    _ => IRect { y0: r.y0 - 1, y1: r.y0, ..r },
                })
            }
            Some(mask) => mask.entering(d, |x, y| hit(IRect::new(solid.pos + IVec2::new(x, y), 1, 1))),
        }
    }

    /// Nothing to do: no solid exists and no report waits.
    #[inline]
    #[doc(hidden)]
    pub fn idle(&self) -> bool {
        #[cfg(feature = "sim-actors")]
        {
            self.live == 0 && self.crushes.is_empty()
        }
        #[cfg(not(feature = "sim-actors"))]
        {
            self.live == 0
        }
    }

    /// Moves every Moving Solid one tick, in slot order (`World::step_solids`). Each takes
    /// as many steps as its clock says (`ActorTime::steps`), one after another, before the
    /// next solid moves. Its motion belongs to its own time: it carries and pushes an actor
    /// at its own rate whatever the actor's is, an actor in still time included, and reports
    /// a Crush for one it cannot push. A solid that takes no step in a tick does not move,
    /// keeps what blocked it and reports no Crush in that tick.
    ///
    /// A Fragment gains gravity in each step, loses speed to the liquid it is in, and its
    /// fall ends at the first step in which the ground stops it, on either axis. `settle`
    /// then takes it out. With no terrain in the world its fall is over at once.
    #[doc(hidden)]
    pub fn step(&mut self, ground: &Ground<'_>, actors: &mut ActorsSlot) {
        #[cfg(feature = "sim-actors")]
        #[cfg(feature = "sim-actors")]
        self.crushes.clear();
        self.landed.clear();
        if self.live == 0 {
            return;
        }
        self.bounds = self.exact_bounds();
        #[cfg(feature = "sim-actors")]
        {
            if self.near.capacity() < actors.capacity() {
                self.near.reserve_exact(actors.capacity() - self.near.len());
                self.touched.reserve_exact(actors.capacity() - self.touched.len());
            }
            self.touched.clear();
            self.touched.resize(actors.used(), Touched { carrier: [NO_SOLID; 2], crusher: NO_SOLID });
        }
        for i in 0..self.slots.len() {
            let Some(solid) = &self.slots[i].solid else { continue };
            // Its terrain is gone, and with it the place it would become terrain in.
            let mut landed = solid.fragment && ground.terrain.is_none();
            for _ in 0..solid.time.steps {
                landed = landed || self.step_one(i, ground, actors) == Step::Landed;
            }
            if landed {
                self.landed.push(self.id_at(i));
            }
        }
    }

    /// Takes out every Fragment whose fall ended in the last step, in slot order. `stamp`
    /// is called for each one before it goes, while `get` and `pixels` still give it.
    #[doc(hidden)]
    pub fn settle(&mut self, mut stamp: impl FnMut(&MovingSolids, SolidId)) {
        for n in 0..self.landed.len() {
            let id = self.landed[n];
            stamp(self, id);
            self.remove(id);
        }
        self.landed.clear();
    }

    /// One step of one solid: along x, then along y, a whole pixel at a time, as actors move.
    fn step_one(&mut self, i: usize, ground: &Ground<'_>, actors: &mut ActorsSlot) -> Step {
        let Some(Solid { pos, fragment, .. }) = self.slots[i].solid else { return Step::Done };
        if let Some(Some(follower)) = self.paths.get_mut(i) {
            let to_goal = follower.advance_goal(pos) - pos;
            let limit = (MAX_SPEED * ONE as f32) as i64;
            let axis = |d: i32| (d as i64 * ONE as i64).clamp(-limit, limit) as i32;
            self.slots[i].solid.as_mut().unwrap().vel = [axis(to_goal.x), axis(to_goal.y)];
        }
        // Liquid takes its share of the speed before gravity adds to it, so a Fragment
        // sinks at no less than one step's gravity however thick the liquid: nothing floats.
        let drag = if fragment { self.mask(i).map_or(0, |mask| ground.fragment_drag(pos, mask.cells())) } else { 0 };
        let solid = self.slots[i].solid.as_mut().unwrap();
        if fragment {
            for vel in &mut solid.vel {
                *vel -= (*vel as i64 * drag as i64 / ONE as i64) as i32;
            }
            solid.vel[1] = (solid.vel[1] + ground.fragment_gravity()).min(MAX_SPEED as i32 * ONE);
        }
        let mut whole = [0; 2];
        for (axis, whole) in whole.iter_mut().enumerate() {
            let vel = solid.vel[axis];
            let rem = &mut solid.rem[axis];
            // A pixel that was blocked stays due while it presses the same way, as that one
            // pixel and no more; once it no longer presses that way, the pixel is dropped.
            let due = match (rem.abs() == ONE, vel.signum() == rem.signum()) {
                (true, true) => vel.signum() * vel.abs().max(ONE),
                (true, false) => vel,
                (false, _) => *rem + vel,
            };
            // Truncating, so that going left is the mirror image of going right.
            *whole = due / ONE;
            *rem = due % ONE;
            solid.blocked[axis] = None;
        }
        if whole == [0, 0] {
            return Step::Done;
        }
        // Every actor it can reach in this step, found once and not once a pixel. The extra
        // pixel finds those standing on it.
        #[cfg(feature = "sim-actors")]
        {
            let reach = solid.rect().union(solid.rect().shifted(IVec2::new(whole[0], whole[1]))).grown(1);
            self.near.clear();
            for slot in 0..actors.used() as u32 {
                if let Some((_, a)) = actors.at_slot(slot)
                    && a.collides
                    && cells(a).intersects(reach)
                {
                    self.near.push(slot);
                }
            }
        }
        for axis in 0..2 {
            let d = if axis == 0 { IVec2::new(whole[0].signum(), 0) } else { IVec2::new(0, whole[1].signum()) };
            for _ in 0..whole[axis].abs() {
                if let Err(by) = self.move_pixel(i, d, ground, actors) {
                    let solid = self.slots[i].solid.as_mut().unwrap();
                    solid.blocked[axis] = Some(by);
                    // The pixel it could not take stays due, and only that one: it tries again
                    // in every step while it presses this way, so `blocked` and the Crush hold
                    // steady however slow it is, and when the way clears it has not saved up
                    // the ticks it waited.
                    solid.rem[axis] = d[axis] * ONE;
                    if solid.fragment {
                        // The ground ends its fall where it is, before it takes another
                        // pixel on either axis.
                        if by == Blocker::World {
                            return Step::Landed;
                        }
                        // A solid or an actor only holds it up. It loses its speed that
                        // way, so that it does not shoot off when the way clears, and
                        // gravity presses it down again in the next step.
                        solid.vel[axis] = 0;
                    }
                    break;
                }
            }
        }
        Step::Done
    }

    /// Moves solid `i` one pixel along `d` with every actor that must move with it, or moves
    /// nothing at all and says what stopped it.
    fn move_pixel(&mut self, i: usize, d: IVec2, ground: &Ground<'_>, actors: &mut ActorsSlot) -> Result<(), Blocker> {
        #[cfg(not(feature = "sim-actors"))]
        let _ = actors;
        let Solid { pos: from, fragment, .. } = *self.slots[i].solid.as_ref().unwrap();
        let in_ground = |strip: IRect| {
            let (min, max) = strip.to_box();
            if fragment { ground.stops_fragment(min, max) } else { ground.solid_box(min, max) }
        };
        // The world ends where a position may no longer be (`WORLD_EDGE`).
        if !in_world(from + d) || self.entering(i, d, in_ground) {
            return Err(Blocker::World);
        }
        let ahead = self.slots[i].solid.as_ref().unwrap().rect().shifted(d);
        let meets = |j: usize| j != i && self.slots[j].solid.as_ref().is_some_and(|other| other.rect().intersects(ahead)) && self.entering(i, d, |strip| self.covers(j, strip));
        if let Some(j) = (0..self.slots.len()).find(|&j| meets(j)) {
            return Err(Blocker::Solid(self.id_at(j)));
        }
        // It takes the pixel. From here every query sees it where it now is, so the actors
        // below are tested against it with the test the rest of the engine uses.
        self.slots[i].solid.as_mut().unwrap().pos = from + d;
        self.bounds = self.bounds.union(self.slots[i].solid.as_ref().unwrap().rect());

        #[cfg(feature = "sim-actors")]
        {
            // An actor is in its way if its box meets the solid now and did not before. One that
            // was inside it already (it spawned there, or a script put it there) is left to its
            // own step, which lifts it out.
            let mut pinned = None;
            for n in 0..self.near.len() {
                let Some((id, a)) = actors.at_slot(self.near[n]) else { continue };
                let at = cells(a);
                if self.covers(i, at.shifted(d)) || !self.covers(i, at) {
                    continue;
                }
                if let Err(against) = self.give_way(a, d, ground) {
                    self.report(self.near[n] as usize, Crush { solid: self.id_at(i), actor: id, dir: d, against });
                    pinned.get_or_insert(id);
                }
            }
            // One actor it cannot push stops it, and then nobody is moved: the solid goes back,
            // so no actor is inside it, and each actor is exactly where it was.
            if let Some(actor) = pinned {
                self.slots[i].solid.as_mut().unwrap().pos = from;
                return Err(Blocker::Actor(actor));
            }
            for n in 0..self.near.len() {
                let Some((_, a)) = actors.at_slot(self.near[n]) else { continue };
                let at = cells(a);
                if self.covers(i, at.shifted(d)) {
                    continue;
                }
                let pushed = self.covers(i, at);
                // It stands on the solid if it falls, is not on its way up, and the solid had a
                // pixel in the row of pixels under its feet. Seen from above nothing stands on
                // a solid: the floor carries everything.
                let (slot, axis) = (self.near[n] as usize, (d.y != 0) as usize);
                let free = self.touched[slot].carrier[axis] == NO_SOLID || self.touched[slot].carrier[axis] == i as u8;
                let carried = ground.view.falls() && !pushed && free && a.gravity > 0.0 && a.vel.y >= 0.0 && self.covers(i, feet_row(a).shifted(d));
                if !(pushed || carried) {
                    continue;
                }
                // A carried actor that cannot follow (a wall beside the platform) is left behind.
                // That is no Crush: nothing pressed it.
                let Ok(to) = self.give_way(a, d, ground) else { continue };
                let by = to - a.pos;
                if carried {
                    self.touched[slot].carrier[axis] = i as u8;
                }
                let (_, a) = actors.at_slot_mut(self.near[n]).unwrap();
                a.pos += by;
                // Not blended in: it is drawn where the solid, which moves in whole pixels, took it.
                a.prev += by;
            }
        }
        Ok(())
    }

    /// Where an actor goes when a solid moves it one pixel along `d`, or what is in the way.
    /// It is moved as it moves itself: sideways it climbs a ledge of up to its `step_up`
    /// pixels, so a solid that slides an actor along bumpy ground reports no Crush at every
    /// pebble; seen from above it climbs nothing and is pushed through lying snow
    /// (`Ground::blocks_walker`). Every place is tested free of the world and of every Moving Solid, the mover
    /// where it now is included.
    #[cfg(feature = "sim-actors")]
    fn give_way(&self, a: &Actor, d: IVec2, ground: &Ground<'_>) -> Result<Vec2, Obstacle> {
        let hits = |feet: Vec2| {
            let (min, max) = (feet + Vec2::new(-a.half_width, -a.height), feet + Vec2::new(a.half_width, 0.0));
            if ground.blocks_walker(min, max) { Some(Obstacle::World) } else { self.first_covering(IRect::from_box(min, max)).map(|j| Obstacle::Solid(self.id_at(j))) }
        };
        let next = a.pos + d.as_vec2();
        let Some(against) = hits(next) else { return Ok(next) };
        if ground.view.falls()
            && d.y == 0
            && let Some(up) = (1..=a.step_up).find(|&up| hits(next - Vec2::new(0.0, up as f32)).is_none())
        {
            return Ok(next - Vec2::new(0.0, up as f32));
        }
        Err(against)
    }

    /// Queues a Crush of the actor in `slot`, once for a solid and an actor in a tick,
    /// whether it is kept or dropped. A solid takes all its steps of a tick before the next
    /// solid moves, so the last solid that reported an actor is all there is to remember.
    #[cfg(feature = "sim-actors")]
    fn report(&mut self, slot: usize, crush: Crush) {
        let crusher = &mut self.touched[slot].crusher;
        if *crusher == crush.solid.index as u8 {
            return;
        }
        *crusher = crush.solid.index as u8;
        if self.crushes.len() == MAX_CRUSHES {
            self.dropped_crushes += 1;
        } else {
            self.crushes.push(crush);
        }
    }
}

/// The pixels an actor's box covers.
#[cfg(feature = "sim-actors")]
fn cells(a: &Actor) -> IRect {
    let (min, max) = a.bounds();
    IRect::from_box(min, max)
}

/// The row of pixels under an actor's feet: its box's columns, from its feet one pixel down.
#[cfg(feature = "sim-actors")]
fn feet_row(a: &Actor) -> IRect {
    IRect::from_box(a.pos - Vec2::new(a.half_width, 0.0), a.pos + Vec2::new(a.half_width, 1.0))
}
