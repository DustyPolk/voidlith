//! The Forge's map: where everything is, read from the map's markers.

use super::super::tiled::object;
use voidlith::tiled::TiledMap;
use super::CRUCIBLES;
use voidlith::prelude::*;
use serde::{Deserialize, Serialize};

/// A rectangle of the world, kept as arrays so that it saves.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Area {
    fn new(min: Vec2, size: Vec2) -> Area {
        Area { min: min.into(), max: (min + size).into() }
    }
    pub fn min(&self) -> Vec2 {
        self.min.into()
    }
    pub fn max(&self) -> Vec2 {
        self.max.into()
    }
    pub fn center(&self) -> Vec2 {
        (self.min() + self.max()) * 0.5
    }
    pub fn contains(&self, p: Vec2) -> bool {
        p.x >= self.min[0] && p.x <= self.max[0] && p.y >= self.min[1] && p.y <= self.max[1]
    }
}

/// Where everything is, as the map's markers place it.
#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Layout {
    pub start: [f32; 2],
    pub bubble: Area,
    pub lavafall: Area,
    pub pool: Area,
    pub bridge: Area,
    /// The oil channel in the corridor's floor, and where the ember drips from above it.
    pub trough: Area,
    pub drip: [f32; 2],
    pub plate: [f32; 2],
    pub gate: Area,
    pub cave_in: Area,
    pub hole: Area,
    pub exit: Area,
    pub lever: [f32; 2],
    pub furnace: [f32; 2],
    pub anvil: [f32; 2],
    pub rat: [f32; 2],
    /// Crucibles of molten metal hanging on chains: where each one's foot is.
    pub crucibles: [[f32; 2]; CRUCIBLES],
    /// The world's size in pixels.
    pub size: [f32; 2],
}

/// Reads the layout from the Forge's map.
pub(super) fn read_map(map: &TiledMap) -> Result<Layout, String> {
    let path = map.path.display();
    let point = |name: &str| object(map, name).map(|o| <[f32; 2]>::from(o.pos));
    let area = |name: &str| object(map, name).map(|o| Area::new(o.pos, o.size));
    let crucibles: Vec<[f32; 2]> = map.objects_named("crucible").take(CRUCIBLES).map(|o| o.pos.into()).collect();
    let (w, h) = map.pixel_size();
    Ok(Layout {
        start: point("start")?,
        bubble: area("time_bubble")?,
        lavafall: area("lavafall")?,
        pool: area("lava_pool")?,
        bridge: area("bridge")?,
        trough: area("oil_trough")?,
        drip: point("drip")?,
        plate: point("plate")?,
        gate: area("gate")?,
        cave_in: area("cave_in")?,
        hole: area("hole")?,
        exit: area("exit")?,
        lever: point("lever")?,
        furnace: point("furnace")?,
        anvil: point("anvil")?,
        rat: point("rat")?,
        crucibles: crucibles.try_into().map_err(|_| format!("{path}: fewer than {CRUCIBLES} crucibles"))?,
        size: [w as f32, h as f32],
    })
}

/// The lowest pixel row of the cracked roof's rock at column `x`, above its beam: ragged.
pub(super) fn roof_bottom(x: u32, roof: Area) -> f32 {
    let k = (x as f32 - roof.min[0]) * 0.11;
    roof.max[1] - 4.0 - 3.0 * (k.sin() + 0.6 * (k * 2.3).sin()).abs()
}
