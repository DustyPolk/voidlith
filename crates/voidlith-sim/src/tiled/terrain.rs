//! Terrain layers (SPEC 8.8, 13.1): tile layers with the boolean property `terrain`, which a
//! level makes its destructible terrain of instead of drawing them as tiles.
//!
//! The terrain of a level is one picture: the smallest rectangle that holds every tile the
//! terrain layers of all its maps place, with each tile's pixels put where Tiled draws them.
//! Only CPU work is done here, once, when the level is read.

use super::{FLIP_D, FLIP_H, FLIP_V, Parsed, RawLayer, TileImage};
use crate::world::materials::Material;
use glam::Vec2;
use std::path::Path;

/// The most pixels a terrain may span in either direction: the terrain is one GPU texture.
const MAX_SIDE: i64 = crate::types::MAX_TEXTURE_SIDE as i64;

/// A tile pixel counts as terrain from this alpha up, as the tile shader's does (half).
const SOLID_ALPHA: u8 = 128;

/// The terrain a level's layers make: `size` pixels with the top-left one at world position
/// `origin`.
#[doc(hidden)]
#[derive(Clone)]
pub struct TerrainImage {
    pub origin: Vec2,
    pub size: (u32, u32),
    /// The engine layer the terrain is drawn on: the first terrain layer's, as a tile layer's
    /// would be.
    pub layer: u8,
    /// Row by row; alpha 0 is empty.
    pixels: Vec<[u8; 4]>,
    materials: Vec<Material>,
    /// The names of tiles' materials that no built-in row has, each with the pixels made of
    /// it (rock for now). Empty for a level whose names are all built in.
    pub names: Vec<Unnamed>,
}

/// A material name that is not a built-in row, which the game may define in
/// `Game::level_entered`: the pixels that asked for it, and what to tell the game if no row
/// has the name.
#[doc(hidden)]
#[derive(Clone)]
pub struct Unnamed {
    pub name: String,
    pub note: String,
    /// Indices into the terrain's pixels, row by row.
    pub pixels: Vec<u32>,
}

/// What a tile type is made of.
#[derive(Clone, Copy)]
enum Made {
    Is(Material),
    /// The row of `names` of the name that is not built in.
    Named(usize),
}

impl TerrainImage {
    /// What the pixel `x`, `y` of the terrain is: its colour, opaque, and what it is made of.
    pub fn pixel(&self, x: u32, y: u32) -> Option<([u8; 4], Material)> {
        let i = (y * self.size.0 + x) as usize;
        (self.pixels[i][3] != 0).then(|| (self.pixels[i], self.materials[i]))
    }
}

/// One tile of a terrain layer, placed: where its picture's top-left corner lies, and which
/// tile it is, in the map it came from.
struct Stamp {
    map: usize,
    /// The tile: its tileset in the map and its id in that.
    tile: (usize, usize),
    /// The cell value's flips.
    flips: u32,
    at: (i32, i32),
}

/// A map of a level: its file, what was read from it, and where its cell (0, 0) lies.
pub(crate) struct Source<'a> {
    pub path: &'a Path,
    pub parsed: &'a Parsed,
    pub origin: Vec2,
}

/// Makes the one terrain of the terrain layers of `maps`, or `None` when they have no tile.
/// A tile that names a material the built-in table does not have is made of rock, and its
/// name is kept in `names` for the game to define. `level` names the level in an error. Later
/// layers lie over earlier ones, and later maps over earlier ones, where their pixels overlap.
pub(crate) fn build(level: &Path, maps: &[Source], base_layer: u8) -> Result<Option<TerrainImage>, String> {
    let mut names = Vec::new();
    // Each tile's material, worked out the first time the tile is placed.
    let mut resolved: Vec<Vec<Vec<Option<Made>>>> = maps.iter().map(|m| m.parsed.tilesets.iter().map(|t| vec![None; t.images.len()]).collect()).collect();
    let (mut stamps, mut layer) = (Vec::new(), None);
    let (mut lo, mut hi) = ((i64::MAX, i64::MAX), (i64::MIN, i64::MIN));
    for (map, source) in maps.iter().enumerate() {
        for l in &source.parsed.terrain_layers {
            let first = stamps.len();
            place(source, l, |(k, local), flips, at| {
                let art = source.parsed.tilesets[k].images[local].as_ref().expect("place gives tiles with art");
                resolved[map][k][local].get_or_insert_with(|| material(source, l, (k, local), &mut names));
                let (w, h) = shown(art, flips);
                lo = (lo.0.min(at.0 as i64), lo.1.min(at.1 as i64));
                hi = (hi.0.max(at.0 as i64 + w as i64), hi.1.max(at.1 as i64 + h as i64));
                stamps.push(Stamp { map, tile: (k, local), flips, at });
            });
            if layer.is_none() && stamps.len() > first {
                layer = Some(l.depth.unwrap_or(base_layer.saturating_add(l.slot.min(255) as u8)));
            }
        }
    }
    let Some(layer) = layer else { return Ok(None) };
    let (w, h) = (hi.0 - lo.0, hi.1 - lo.1);
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("{}: the terrain layers cover {w} by {h} pixels, more than {MAX_SIDE} on a side", level.display()));
    }
    let mut image = TerrainImage {
        origin: Vec2::new(lo.0 as f32, lo.1 as f32),
        size: (w as u32, h as u32),
        layer,
        pixels: vec![[0; 4]; (w * h) as usize],
        materials: vec![Material::Rock; (w * h) as usize],
        names: Vec::new(),
    };
    let mut named = Vec::new();
    for s in &stamps {
        let (k, local) = s.tile;
        let art = maps[s.map].parsed.tilesets[k].images[local].as_ref().expect("a placed stamp has art");
        let made = resolved[s.map][k][local].expect("a placed stamp has a material");
        paint(&mut image, lo, s, art, made, &mut named);
    }
    for (at, &n) in named.iter().enumerate() {
        if n != 0 {
            names[n as usize - 1].pixels.push(at as u32);
        }
    }
    image.names = names;
    Ok(Some(image))
}

/// The tileset and the id in it of the tile a cell value shows; `None` for no tile, or one no
/// tileset has.
fn locate(parsed: &Parsed, gid: u32) -> Option<(usize, usize)> {
    let id = gid & 0x0fff_ffff;
    let k = parsed.tilesets.iter().rposition(|t| id != 0 && id >= t.first_gid && id < t.first_gid + t.count)?;
    Some((k, (id - parsed.tilesets[k].first_gid) as usize))
}

/// The size of a tile's picture as drawn: a diagonal flip turns it on its side.
fn shown(art: &TileImage, flips: u32) -> (u32, u32) {
    if flips & FLIP_D != 0 { (art.size.1, art.size.0) } else { art.size }
}

/// Calls `put` for each tile with a picture in a layer, in the order Tiled draws them (rows
/// top to bottom, each left to right), with the tile, the flips of its cell and the world
/// position of its picture's top-left corner: on the bottom-left of its cell, as Tiled draws a
/// picture of any size, moved by the layer's offset.
fn place(source: &Source, layer: &RawLayer, mut put: impl FnMut((usize, usize), u32, (i32, i32))) {
    let (tw, th) = (source.parsed.tile.0 as i64, source.parsed.tile.1 as i64);
    let corner = (
        source.origin.x.round() as i64 + layer.look.offset.x.round() as i64,
        source.origin.y.round() as i64 + layer.look.offset.y.round() as i64,
    );
    let mut each = |col: i64, row: i64, gid: u32| {
        if gid & 0x0fff_ffff == 0 {
            return;
        }
        let Some((k, local)) = locate(source.parsed, gid) else { return };
        let Some(art) = &source.parsed.tilesets[k].images[local] else { return };
        let (_, h) = shown(art, gid);
        put(
            (k, local),
            gid & (FLIP_H | FLIP_V | FLIP_D),
            ((corner.0 + col * tw) as i32, (corner.1 + (row + 1) * th - h as i64) as i32),
        );
    };
    match &layer.chunks[..] {
        [chunk] => {
            for (i, gid) in chunk.gids.iter().enumerate() {
                each(chunk.at.0 as i64 + i as i64 % chunk.size.0 as i64, chunk.at.1 as i64 + i as i64 / chunk.size.0 as i64, gid.0);
            }
        }
        chunks => {
            let mut cells = Vec::new();
            for chunk in chunks {
                for (i, gid) in chunk.gids.iter().enumerate() {
                    cells.push((chunk.at.1 as i64 + i as i64 / chunk.size.0 as i64, chunk.at.0 as i64 + i as i64 % chunk.size.0 as i64, gid.0));
                }
            }
            cells.sort_by_key(|&(row, col, _)| (row, col));
            for (row, col, gid) in cells {
                each(col, row, gid);
            }
        }
    }
}

/// What a tile is made of: the material its `material` property names, or its tileset's, and
/// rock when it has none. A name no built-in row has is kept as a new entry of `names`.
fn material(source: &Source, layer: &RawLayer, (k, local): (usize, usize), names: &mut Vec<Unnamed>) -> Made {
    let Some(name) = &source.parsed.tilesets[k].materials[local] else { return Made::Is(Material::Rock) };
    if let Some(built_in) = Material::named(name) {
        return Made::Is(built_in);
    }
    names.push(Unnamed {
        name: name.clone(),
        note: format!(
            "{}: terrain layer '{}': tile {local} of {} names the material '{name}', which the materials table does not have; it is made of rock",
            source.path.display(),
            layer.name,
            source.parsed.tilesets[k].label
        ),
        pixels: Vec::new(),
    });
    Made::Named(names.len() - 1)
}

/// Draws a tile's picture into the terrain: each pixel at least half opaque replaces what
/// was there, as the tile shader shows a tile, flips as it does.
/// `named` says, for each pixel, which entry of the names (plus one) made it, 0 for none; it is
/// filled in only once a tile with such a name is painted.
fn paint(image: &mut TerrainImage, lo: (i64, i64), s: &Stamp, art: &TileImage, made: Made, named: &mut Vec<u32>) {
    let (sw, sh) = shown(art, s.flips);
    let (x0, y0) = (s.at.0 as i64 - lo.0, s.at.1 as i64 - lo.1);
    for sy in 0..sh {
        for sx in 0..sw {
            let (mut x, mut y) = (sx, sy);
            if s.flips & FLIP_H != 0 {
                x = sw - 1 - x;
            }
            if s.flips & FLIP_V != 0 {
                y = sh - 1 - y;
            }
            if s.flips & FLIP_D != 0 {
                (x, y) = (y, x);
            }
            let src = ((y * art.size.0 + x) * 4) as usize;
            let px = &art.pixels[src..src + 4];
            if px[3] < SOLID_ALPHA {
                continue;
            }
            let at = ((y0 + sy as i64) * image.size.0 as i64 + x0 + sx as i64) as usize;
            image.pixels[at] = [px[0], px[1], px[2], 255];
            let n = match made {
                Made::Is(material) => {
                    image.materials[at] = material;
                    0
                }
                Made::Named(i) => {
                    image.materials[at] = Material::Rock;
                    i as u32 + 1
                }
            };
            if n != 0 && named.is_empty() {
                named.resize(image.pixels.len(), 0);
            }
            if !named.is_empty() {
                named[at] = n;
            }
        }
    }
}
