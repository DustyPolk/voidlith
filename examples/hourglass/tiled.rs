//! The set pieces' Tiled maps, read through the engine's `TiledMap`, and a tileset's picture
//! pixel by pixel, for the data a piece reads from them: the back wall, the tufts, the heartwood.
//! The ground is not read here: the engine makes it from the maps' terrain layers when it
//! enters a level. A bad file gives an error that names it, never a panic (rule R10).
//! `shared` keeps what a piece makes from its files, once a process.

use voidlith::assets::decode_png;
use voidlith::prelude::{Ctx, Material, Terrain};
use voidlith::tiled::{TiledMap, TiledObject};
use std::path::PathBuf;
use std::sync::OnceLock;

/// The tile ids of the tile layer `name`, `cols` by `rows` of them, row by row: a tile's id
/// plus its tileset's first gid, 1; 0 is no tile. Flips are left out, which no piece uses.
pub fn layer_ids(map: &TiledMap, name: &str) -> Result<Vec<u32>, String> {
    let layer = map.layer(name).ok_or_else(|| format!("{}: no layer {name}", map.path.display()))?;
    let (cols, rows) = map.size;
    Ok((0..rows as i32).flat_map(|y| (0..cols as i32).map(move |x| (x, y))).map(|(x, y)| layer.cell(x, y).id()).collect())
}

/// The first object called `name`.
pub fn object<'a>(map: &'a TiledMap, name: &str) -> Result<&'a TiledObject, String> {
    map.objects.iter().find(|o| o.name == name).ok_or_else(|| format!("{}: no object {name}", map.path.display()))
}

/// A tileset's picture, read pixel by pixel.
pub struct TileSheet {
    /// The picture, as its file names it beside the tileset.
    pub image: PathBuf,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    /// Each tile's top-left corner in the picture, by id.
    origins: Vec<(u32, u32)>,
}

impl TileSheet {
    /// The picture of the first tileset of `map`, with each tile where the map's tileset says.
    pub fn of(map: &TiledMap) -> Result<TileSheet, String> {
        TileSheet::nth(map, 0)
    }

    /// The picture of the tileset of `map` at index `n` (in first-gid order).
    pub fn nth(map: &TiledMap, n: usize) -> Result<TileSheet, String> {
        let path = map.path.display();
        let set = map.tilesets.get(n).ok_or_else(|| format!("{path}: no tileset {n}"))?;
        let image = set.image.clone().ok_or_else(|| format!("{path}: the tileset is not made from one image"))?;
        let (width, height, rgba) = decode_png(&image)?;
        let origins = set.tiles.iter().map(|t| t.as_ref().map_or((u32::MAX, u32::MAX), |t| (t.image.x, t.image.y))).collect();
        Ok(TileSheet { image, width, height, rgba, origins })
    }

    /// A picture of tiles `tile` pixels square, `columns` of them to a row.
    pub fn with_picture(image: PathBuf, tile: u32, columns: u32) -> Result<TileSheet, String> {
        let (width, height, rgba) = decode_png(&image)?;
        if tile == 0 || columns * tile > width {
            return Err(format!("{}: {width} pixels wide, too narrow for {columns} tiles of {tile}", image.display()));
        }
        let origins = (0..columns * (height / tile)).map(|i| ((i % columns) * tile, (i / columns) * tile)).collect();
        Ok(TileSheet { image, width, height, rgba, origins })
    }

    /// The pixel (`u`, `v`) of tile `id` (from 0), clear outside the picture.
    pub fn pixel(&self, id: u32, u: u32, v: u32) -> [u8; 4] {
        let Some(&(x0, y0)) = self.origins.get(id as usize) else { return [0; 4] };
        let (x, y) = (x0.saturating_add(u), y0.saturating_add(v));
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// What a piece makes from its files alone, made once a process and kept: every setup,
/// every load and every clip's engine share it. An error is kept as well.
pub type Shared<T> = OnceLock<Result<T, String>>;

/// The value `cell` keeps, made by `make` the first time.
pub fn shared<T: Send + Sync>(cell: &'static Shared<T>, make: impl FnOnce() -> Result<T, String>) -> Result<&'static T, String> {
    cell.get_or_init(make).as_ref().map_err(Clone::clone)
}

/// The tile maps of the level the engine entered, emptied: a piece draws its back wall and
/// decor itself, and nothing blocks with its `back` and `decor` tile layers. The map is the
/// level's, so it stays loaded.
pub fn clear_tiles(ctx: &mut Ctx) {
    let indices: Vec<usize> = ctx.world.level().map(|l| l.maps.iter().map(|m| m.index).collect()).unwrap_or_default();
    for index in indices {
        let tm = &mut ctx.world.tilemaps[index];
        let (cols, rows) = (tm.size.0 as i32, tm.size.1 as i32);
        for layer in 0..tm.layers.len() {
            for y in 0..rows {
                for x in 0..cols {
                    tm.set_cell(layer, x, y, 0);
                }
            }
        }
    }
}

/// One terrain pixel: its colour (the fourth byte is its solidity)
/// and what it is made of, `None` where it is empty.
pub type Pixel = Option<([u8; 4], Material)>;

/// Every pixel of the terrain, row by row.
pub fn pixels_of(terrain: &Terrain) -> Vec<Pixel> {
    let (w, h) = terrain.size();
    (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| terrain.material_at(x, y).zip(terrain.pixel(x, y)).map(|(m, p)| (p, m))).collect()
}

/// The pixels that the tiles of the tile layer `name` draw, from the tileset `set` of `map`
/// read as `sheet`, where a tile's alpha is at least half: each pixel's index in the map's
/// pixels (row by row) and its colour. A layer that the engine does not draw, such as a terrain
/// layer, is read the same.
pub fn layer_picture(map: &TiledMap, name: &str, set: usize, sheet: &TileSheet) -> Result<Vec<(u32, [u8; 4])>, String> {
    let layer = map.layer(name).ok_or_else(|| format!("{}: no layer {name}", map.path.display()))?;
    let first = map.tilesets.get(set).ok_or_else(|| format!("{}: no tileset {set}", map.path.display()))?.first_gid;
    let ((cols, rows), tile) = (map.size, map.tile.0);
    let mut out = Vec::new();
    for row in 0..rows as i32 {
        for col in 0..cols as i32 {
            let gid = layer.cell(col, row).id();
            if gid < first {
                continue;
            }
            for v in 0..tile {
                for u in 0..tile {
                    let px = sheet.pixel(gid - first, u, v);
                    if px[3] >= 128 {
                        out.push((((row as u32 * tile + v) * cols * tile) + col as u32 * tile + u, px));
                    }
                }
            }
        }
    }
    Ok(out)
}
