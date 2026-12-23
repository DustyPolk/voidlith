//! The Moving Solids in a World Save (SPEC.md section 15.3): plain data, built by
//! `MovingSolids::to_save` and checked by `MovingSolids::check_save` before it is loaded.

use crate::bubbles::ActorTimeSave;
use serde::{Deserialize, Serialize};

/// Bytes a pixel takes in `SolidsSave::pixels`: red, green, blue, alpha, material id.
#[doc(hidden)]
pub const PIXEL_BYTES: usize = 5;

/// Every record of the store, in slot order, with the free list and the reports that wait.
/// The pixel shapes' masks and pixels are two pools, kept end to end in shape order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SolidsSave {
    pub slots: Vec<SolidSlotSave>,
    /// The empty slots; the one taken next is the last.
    pub free: Vec<u16>,
    pub crushes: Vec<CrushSave>,
    /// The mask words of all pixel shapes.
    pub masks: Vec<u64>,
    /// The pixels of all pixel shapes, 5 bytes each: red, green, blue, alpha, material id.
    pub pixels: Vec<u8>,
}

impl SolidsSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.slots.len() * std::mem::size_of::<SolidSlotSave>()
            + self.free.len() * std::mem::size_of::<u16>()
            + self.crushes.len() * std::mem::size_of::<CrushSave>()
            + self.masks.len() * std::mem::size_of::<u64>()
            + self.pixels.len()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidSlotSave {
    pub generation: u32,
    pub solid: Option<SolidSave>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SolidSave {
    pub pos: [i32; 2],
    pub size: [u32; 2],
    pub shape: SolidShapeSave,
    /// In 1/65536 pixel a tick.
    pub vel: [i32; 2],
    /// In 1/65536 pixel.
    pub rem: [i32; 2],
    pub blocked: [Option<BlockerSave>; 2],
    pub time: ActorTimeSave,
    pub layer: u8,
    pub color: [u8; 3],
    /// It is a Fragment. Left out of the file when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fragment: bool,
    /// The path it follows and where it is on it. Left out of the file when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathSave>,
}

/// A `SolidPath` and its `PathState`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathSave {
    pub points: Vec<[i32; 2]>,
    /// In 1/65536 pixel a tick.
    pub speed: i32,
    pub mode: PathModeSave,
    pub wait: u16,
    pub leg: u16,
    pub forward: bool,
    pub along: i64,
    pub waiting: u16,
    pub done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathModeSave {
    BackAndForth,
    Loop,
    Once,
}

/// Where a pixel shape's mask and pixels are in the two pools of `SolidsSave`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SolidShapeSave {
    Box,
    Pixels { words: u32, first: u32, count: u32 },
}

/// A solid is its slot and generation; an actor is its slot and generation.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum BlockerSave {
    World,
    Solid(u16, u32),
    Actor(u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CrushSave {
    pub solid: (u16, u32),
    pub actor: (u32, u32),
    pub dir: [i32; 2],
    /// A solid; `None` is the world.
    pub against: Option<(u16, u32)>,
}
