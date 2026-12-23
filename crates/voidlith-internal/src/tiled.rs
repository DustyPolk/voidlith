//! Reading and loading maps made in the Tiled editor: `.tmj` or `.tmx` maps with `.tsj` or
//! `.tsx` tilesets, in any mix. Pure-CPU parsing (`TiledMap::read`, `TiledWorld::read`,
//! `parse`) lives in `voidlith-sim::tiled`; `load_tiled` uploads tile images into `Renderer`
//! and adds the resulting `Tilemap` to `World`.

pub use voidlith_sim::tiled::{
    Chunk, EncodedProp, Frame, Gid, ImageLayer, ImageRect, LayerFillResult, Look, MapEdit, MapEditOutcome, MapInspection, ObjectLayer, ObjectLayerBuilder, PropTypeHint, Tile, TileLayer,
    TileLayerBuilder, TileShape, TiledInspection, TiledMap, TiledMapBuilder, TiledObject, TiledObjectBuilder, TiledSchema, TiledWorld, TiledWorldBuilder, Tileset, TilesetBuilder,
    TilesetInspection, WorldInspection, WorldMap, class_member, class_member_in, edit_map, edit_map_outcome, edit_map_with_schema, editable, enum_values, fill_map_layer, format_tiled_color,
    inspect_tiled, next_object_id, object_classes, object_classes_in, parse_tiled_color, property, set_map_layer_property,
};

pub(crate) use voidlith_sim::tiled::{Parsed, parse};

use crate::gfx::Renderer;
use crate::gfx::atlas::Sprite;
use crate::world::World;
use crate::world::tile_mask::TileMasks;
use crate::world::tilemap::{FLIP_D, FLIP_H, FLIP_V, LayerDesc, MapImage, MapObject, ObjectDraw, TileAnimation, TileFrame, Tilemap, encode_cell};
use glam::Vec2;
use voidlith_sim::tiled::{TileImage, TilesetArt, stretched};
use std::path::{Path, PathBuf};

/// The sprite of every tile, per tileset in first-gid order and by tile id; `None` for an id
/// the tileset has no tile for.
type TileSprites = Vec<Vec<Option<Sprite>>>;

/// What a loaded map needs in order to be loaded again in place.
pub(crate) struct MapSource {
    pub index: usize,
    origin: Vec2,
    base_layer: u8,
    tilesets: TileSprites,
    /// The sprite of each image layer, in the map's order; `None` for a picture that did not fit.
    images: Vec<Option<Sprite>>,
    /// The copies of tiles that tinted object layers show.
    tinted: Vec<Sprite>,
    /// The map's `Tilemap::serial`: a map unloaded since, or another map in its index, has
    /// another.
    pub serial: u64,
}

/// One chunk of an infinite map's layer, ready to be written into the built map: its
/// top-left cell in map coordinates, its width, and its cells row by row.
struct Fill {
    at: (i32, i32),
    width: u32,
    cells: Vec<u32>,
}

/// A map ready to be added to World (with its tile images uploaded to the renderer).
struct Built {
    /// The map coordinates of its top-left cell, its size and its tile size.
    start: (i32, i32),
    size: (u32, u32),
    tile: (u32, u32),
    /// The layers, whose `cells` are given for a fixed-size map and empty for an infinite
    /// one, whose chunks are in `fills`.
    layers: Vec<LayerDesc>,
    /// Which of the layers collide with nothing (`passable`).
    passable: Vec<bool>,
    /// An infinite map's chunks, each with its layer.
    fills: Vec<(usize, Fill)>,
    objects: Vec<MapObject>,
    animations: Vec<TileAnimation>,
    /// The tile objects to draw, in Tiled's order; the boxes where tile objects collide; and
    /// the engine layers of y-sorted object layers.
    object_draws: Vec<ObjectDraw>,
    object_solids: Vec<(Vec2, Vec2)>,
    ysort: Vec<u8>,
    /// The pictures of the image layers that were uploaded.
    images: Vec<MapImage>,
    /// What went wrong without making the map fail: an image layer left out.
    notes: Vec<String>,
    /// The solid pixels of the tiles that are not a whole cell, by sprite.
    masks: TileMasks,
}

impl Built {
    /// Where the map's top-left cell lies in the world, for a map whose cell (0, 0) is at
    /// `origin`.
    fn corner(&self, origin: Vec2) -> Vec2 {
        origin + Vec2::new(self.start.0 as f32 * self.tile.0 as f32, self.start.1 as f32 * self.tile.1 as f32)
    }

    /// Builds a self-contained [`Tilemap`] ready to mount into `World` (with its tile/picture
    /// sprites attached) and returns the engine layers that need y-sorting on `Renderer`.
    fn into_tilemap(self, origin: Vec2, tiles: Vec<Sprite>, pictures: Vec<Sprite>) -> (Tilemap, Vec<u8>) {
        let corner = self.corner(origin);
        let mut map = Tilemap::new(corner, self.size, self.tile, self.layers, self.objects);
        map.set_start(self.start);
        for (layer, f) in &self.fills {
            map.fill(*layer, f.at, f.width, &f.cells);
        }
        map.set_object_draws(self.object_draws);
        map.set_object_solids(self.object_solids);
        map.set_images(self.images);
        for (layer, _) in self.passable.iter().enumerate().filter(|(_, p)| **p) {
            map.set_layer_collides(layer, false);
        }
        map.set_masks(self.masks);
        map.set_animations(&self.animations);
        map.set_tiles(tiles);
        map.set_pictures(pictures);
        (map, self.ysort)
    }

    /// Puts the map in `world.tilemaps[index]`, built a moment ago from `layers`:
    /// its chunks, its start, its animations, its tile objects' drawing and collision, and
    /// the y-sorting of its object layers.
    fn finish(self, gfx: &mut Renderer, world: &mut World, index: usize) {
        let map = &mut world.tilemaps[index];
        map.set_start(self.start);
        for (layer, f) in &self.fills {
            map.fill(*layer, f.at, f.width, &f.cells);
        }
        map.set_object_draws(self.object_draws);
        map.set_object_solids(self.object_solids);
        map.set_images(self.images);
        for (layer, _) in self.passable.iter().enumerate().filter(|(_, p)| **p) {
            map.set_layer_collides(layer, false);
        }
        map.set_masks(self.masks);
        world.animate_tiles(index, &self.animations);
        for layer in self.ysort {
            gfx.y_sort_layer(layer);
        }
    }
}

/// A tile's lighting data: its image's, with the glow its tileset or tile gives it. A glowing
/// tile glows on every pixel: over its own lighting data, the larger glow wins; without any, it
/// gets a flat normal, its glow and no occluder.
fn tile_aux(ts: &TilesetArt, i: usize, img: &TileImage) -> Option<Vec<u8>> {
    let (w, h) = img.size;
    let glow = (ts.emissive[i] * 255.0).round() as u8;
    let mut aux = img.aux.clone();
    if glow > 0 {
        let data = aux.get_or_insert_with(|| [128, 128, 0, 0].repeat((w * h) as usize));
        data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[2] = p[2].max(glow));
    }
    aux
}

/// Tiled's tint on a picture's bytes: each colour channel times the tint's, rounded, as Tiled
/// multiplies them.
fn tint_pixels(pixels: &[u8], tint: [f32; 4]) -> Vec<u8> {
    let t = tint.map(|v| v.clamp(0.0, 1.0));
    let mut out = pixels.to_vec();
    out.chunks_exact_mut(4).for_each(|p| (0..3).for_each(|k| p[k] = (p[k] as f32 * t[k]).round() as u8));
    out
}

/// The copies of tiles an object layer's tint colour made, so that a tile object shows its
/// picture times the tint as Tiled draws it: by tileset, tile and tint.
#[derive(Default)]
struct TintedTiles {
    made: std::collections::HashMap<(usize, usize, [u32; 3]), Option<Sprite>>,
    sprites: Vec<Sprite>,
    animations: Vec<TileAnimation>,
    notes: Vec<String>,
}

impl TintedTiles {
    /// The copy of tile `local` of tileset `k` times `tint`, with copies of its animation's
    /// frames; the tile itself if a copy cannot be made.
    fn of(&mut self, gfx: &mut Renderer, tilesets: &[TilesetArt], plain: &TileSprites, (k, local): (usize, usize), tint: [f32; 4]) -> Option<Sprite> {
        let key = (k, local, [tint[0].to_bits(), tint[1].to_bits(), tint[2].to_bits()]);
        if let Some(s) = self.made.get(&key) {
            return *s;
        }
        let ts = &tilesets[k];
        let copy = |this: &mut TintedTiles, gfx: &mut Renderer, i: usize| -> Option<Sprite> {
            let img = ts.images.get(i)?.as_ref()?;
            let aux = tile_aux(ts, i, img);
            match gfx.add_sprite(img.size.0, img.size.1, &tint_pixels(&img.pixels, tint), aux.as_deref(), (0, 0)) {
                Ok(s) => {
                    this.sprites.push(s);
                    Some(s)
                }
                Err(e) => {
                    this.notes.push(format!("a tinted copy of tile {i} of '{}' is not made, the tile shows untinted: {e}", ts.label));
                    None
                }
            }
        };
        let base = copy(self, gfx, local);
        self.made.insert(key, base);
        if let (Some(base), Some((_, frames))) = (base, ts.animations.iter().find(|a| a.0 as usize == local)) {
            let mut out = Vec::with_capacity(frames.len());
            for &(f, ms) in frames {
                let f = f as usize;
                let sprite = if f == local { base } else { copy(self, gfx, f).unwrap_or(plain[k][f].unwrap_or(Sprite::MISSING)) };
                out.push(TileFrame { sprite, ms, solid: ts.solid[f] });
            }
            self.animations.push(TileAnimation { tile: base, frames: out });
        }
        base
    }
}

/// Uploads a parsed map's tiles and builds its layers. `sprites` holds the tile sprites of the
/// version being replaced (empty for a first load): tiles that still exist are rewritten in place,
/// new ones are added and ones that are gone are freed.
fn build(gfx: &mut Renderer, map: Parsed, origin: Vec2, base_layer: u8, sprites: &mut TileSprites, image_sprites: &mut Vec<Option<Sprite>>, tinted_sprites: &mut Vec<Sprite>) -> Result<Built, String> {
    sprites.resize_with(map.tilesets.len().max(sprites.len()), Vec::new);
    for (ts, ids) in map.tilesets.iter().zip(sprites.iter_mut()) {
        let n = ts.images.len();
        ids.resize(n.max(ids.len()), None);
        for (i, image) in ts.images.iter().enumerate() {
            match (image, ids[i]) {
                (Some(img), id) => {
                    let (w, h) = img.size;
                    let aux = tile_aux(ts, i, img);
                    match id {
                        Some(s) => gfx.replace_sprite(s, w, h, &img.pixels, aux.as_deref(), (0, 0))?,
                        None => ids[i] = Some(gfx.add_sprite(w, h, &img.pixels, aux.as_deref(), (0, 0))?),
                    }
                }
                (None, Some(s)) => {
                    gfx.free_sprite(s);
                    ids[i] = None;
                }
                (None, None) => {}
            }
        }
        for s in ids.drain(n..).flatten() {
            gfx.free_sprite(s);
        }
    }
    for s in sprites.drain(map.tilesets.len()..).flatten().flatten() {
        gfx.free_sprite(s);
    }

    let slot_depth = |depth: Option<u8>, slot: usize| depth.unwrap_or(base_layer.saturating_add(slot.min(255) as u8));

    let (mut images, mut notes) = (Vec::with_capacity(map.images.len()), map.notes);
    image_sprites.resize(map.images.len().max(image_sprites.len()), None);
    for (l, slot) in map.images.iter().zip(image_sprites.iter_mut()) {
        let (w, h) = l.size;
        let pixels = if l.look.tint[..3] == [1.0; 3] { std::borrow::Cow::Borrowed(&l.pixels[..]) } else { std::borrow::Cow::Owned(tint_pixels(&l.pixels, l.look.tint)) };
        let uploaded = match *slot {
            Some(s) => gfx.replace_sprite(s, w, h, &pixels, None, (0, 0)).map(|()| s),
            None => gfx.add_sprite(w, h, &pixels, None, (0, 0)),
        };
        match uploaded {
            Ok(sprite) => {
                *slot = Some(sprite);
                images.push(MapImage {
                    sprite,
                    pos: origin + l.look.offset,
                    size: Vec2::new(w as f32, h as f32),
                    layer: slot_depth(l.depth, l.slot),
                    parallax: l.look.parallax,
                    repeat: l.repeat,
                    opacity: l.look.opacity * l.look.tint[3],
                    visible: l.look.visible,
                });
            }
            Err(e) => {
                notes.push(format!("image layer '{}' ({w}x{h}) is not drawn: {e}", l.name));
                if let Some(old) = slot.take() {
                    gfx.free_sprite(old);
                }
            }
        }
    }
    for s in image_sprites.drain(map.images.len()..).flatten() {
        gfx.free_sprite(s);
    }

    // A gid's tileset and tile, and the tile's sprite; the placeholder for a gid no tileset has.
    let tile_of = |gid: u32| -> (Option<(usize, usize)>, Sprite) {
        match map.tilesets.iter().rposition(|t| gid >= t.first_gid && gid < t.first_gid + t.count) {
            Some(k) => {
                let local = (gid - map.tilesets[k].first_gid) as usize;
                (Some((k, local)), sprites[k][local].unwrap_or(Sprite::MISSING))
            }
            None => (None, Sprite::MISSING),
        }
    };

    let mut layers: Vec<LayerDesc> = Vec::with_capacity(map.layers.len());
    let passable: Vec<bool> = map.layers.iter().map(|l| l.passable).collect();
    let mut fills = Vec::new();
    let whole = |c: &Chunk| c.at == map.start && c.size == map.size;
    for l in map.layers {
        let encode = |gids: &[Gid]| -> Vec<u32> {
            gids.iter()
                .map(|&Gid(raw)| {
                    let gid = raw & 0x0fff_ffff;
                    if gid == 0 {
                        return 0;
                    }
                    let (at, sprite) = tile_of(gid);
                    // An animated tile is solid by its frames; only the layer makes the cell solid always.
                    let solid = at.is_some_and(|(k, local)| map.tilesets[k].solid[local] && !map.tilesets[k].animations.iter().any(|a| a.0 as usize == local));
                    let passable = l.passable || at.is_some_and(|(k, local)| map.tilesets[k].passable[local]);
                    encode_cell(Some(sprite), raw & (FLIP_H | FLIP_V | FLIP_D), !passable && (l.solid || solid))
                })
                .collect()
        };
        // A fixed-size map's layer is one chunk covering it, given whole; an infinite map's
        // chunks are written into the map once it is built.
        let cells = match &l.chunks[..] {
            [c] if whole(c) => encode(&c.gids),
            chunks => {
                fills.extend(chunks.iter().map(|c| (layers.len(), Fill { at: c.at, width: c.size.0, cells: encode(&c.gids) })));
                Vec::new()
            }
        };
        // A material that is refused is reported (SPEC 10.3), and the layer drawn plainly.
        let material = l.material.and_then(|file| gfx.material(file).ok());
        let look = l.look;
        let layer = slot_depth(l.depth, l.slot);
        layers.push(LayerDesc { name: l.name, layer, cells, parallax: look.parallax, offset: look.offset, material, opacity: look.opacity, tint: look.tint, visible: look.visible });
    }
    let mut tints = TintedTiles::default();
    let (mut objects, mut object_draws, mut object_solids) = (Vec::with_capacity(map.objects.len()), Vec::new(), Vec::new());
    for (mut o, raw, li) in map.objects {
        let ol = &map.object_layers[li];
        o.pos += origin;
        o.points.iter_mut().for_each(|p| *p += origin);
        o.layer = slot_depth(ol.depth, ol.slot);
        // Of the objects that show a tile, only one with a picture is drawn; a `light`
        // object is lit (`MapObject::light`).
        let shown = std::mem::take(&mut o.drawn);
        o.drawn = shown && raw & 0x0fff_ffff == 0 && o.class == "light";
        if raw & 0x0fff_ffff != 0 {
            let (at, sprite) = tile_of(raw & 0x0fff_ffff);
            let tinted = o.tint[..3] != [1.0; 3];
            let sprite = match at {
                Some(at) if tinted => tints.of(gfx, &map.tilesets, sprites, at, o.tint).unwrap_or(sprite),
                _ => sprite,
            };
            o.tile = Some(sprite);
            (o.flip_x, o.flip_y) = (raw & FLIP_H != 0, raw & FLIP_V != 0);
            let image = at.and_then(|(k, local)| map.tilesets[k].images[local].as_ref().map(|i| (i.size, k, local)));
            if let Some(((w, h), k, local)) = image {
                // An object saved with no size, as old files have, is its tile's size.
                if o.size.x <= 0.0 || o.size.y <= 0.0 {
                    o.pos.y += o.size.y - h as f32;
                    o.size = Vec2::new(w as f32, h as f32);
                }
                // Its collision shapes, mirrored as the picture is and placed as it is; or the
                // whole picture for a solid tile with none.
                let ts = &map.tilesets[k];
                let whole = [TileShape::Rect { min: Vec2::ZERO, max: Vec2::new(w as f32, h as f32) }];
                let shapes = if !ts.shapes[local].is_empty() { &ts.shapes[local][..] } else if ts.solid[local] { &whole[..] } else { &[] };
                let mirror = |p: Vec2| Vec2::new(if o.flip_x { w as f32 - p.x } else { p.x }, if o.flip_y { h as f32 - p.y } else { p.y });
                for (lo, hi) in shapes.iter().map(TileShape::bounds) {
                    let corners = [lo, Vec2::new(hi.x, lo.y), Vec2::new(lo.x, hi.y), hi].map(|p| o.tile_point(mirror(p), w, h));
                    let (a, b) = corners.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
                    object_solids.push((a, b));
                }
                if o.class == voidlith_sim::level::SOLID_CLASS
                    && let Some(img) = &ts.images[local]
                {
                    let pixels = if tinted { tint_pixels(&img.pixels, o.tint) } else { img.pixels.clone() };
                    o.picture = Some(std::sync::Arc::new(stretched(&pixels, (w, h), o.size, (o.flip_x, o.flip_y))));
                }
                let index = objects.len() as u32;
                o.drawn = shown;
                object_draws.push((li, ObjectDraw { index, shadow: !shapes.is_empty() }));
            }
        }
        objects.push(o);
    }
    // Tiled draws an object layer's objects by their bottom edge (`topdown`) or in file order.
    object_draws.sort_by(|(la, a), (lb, b)| {
        let key = |d: &ObjectDraw| objects[d.index as usize].pos.y + objects[d.index as usize].size.y;
        la.cmp(lb).then(if map.object_layers[*la].topdown { key(a).total_cmp(&key(b)) } else { std::cmp::Ordering::Equal })
    });
    let object_draws = object_draws.into_iter().map(|(_, d)| d).collect();
    let ysort = map.object_layers.iter().filter(|l| l.ysort).map(|l| slot_depth(l.depth, l.slot)).collect();
    let mut animations: Vec<TileAnimation> = map
        .tilesets
        .iter()
        .zip(sprites.iter())
        .flat_map(|(ts, ids)| {
            // Parsing made sure every tile an animation names has a picture.
            let id = |t: u32| ids[t as usize].unwrap_or(Sprite::MISSING);
            ts.animations.iter().map(move |(tile, frames)| TileAnimation {
                tile: id(*tile),
                frames: frames.iter().map(|&(f, ms)| TileFrame { sprite: id(f), ms, solid: ts.solid[f as usize] && !ts.passable[f as usize] && !ts.passable[*tile as usize] }).collect(),
            })
        })
        .collect();
    animations.append(&mut tints.animations);
    notes.append(&mut tints.notes);
    for s in std::mem::replace(tinted_sprites, tints.sprites) {
        gfx.free_sprite(s);
    }
    let still = map.tilesets.iter().zip(sprites.iter()).flat_map(|(ts, ids)| ts.masks.iter().zip(ids).filter_map(|(mask, id)| Some((id.as_ref().copied()?, mask.clone()?))));
    let masks = TileMasks::build(map.tile, still);
    Ok(Built { start: map.start, size: map.size, tile: map.tile, layers, passable, fills, objects, animations, object_draws, object_solids, ysort, images, notes, masks })
}

/// A parsed Tiled map whose tile and image sprites are uploaded to `Renderer` and whose CPU
/// [`Tilemap`] is built, ready to be mounted atomically into `World` (or freed cleanly on abort).
pub(crate) struct PreparedMap {
    pub tilemap: Tilemap,
    pub source: MapSource,
    pub files: Vec<PathBuf>,
    pub notes: Vec<String>,
    pub ysort: Vec<u8>,
}

impl PreparedMap {
    /// Takes the built CPU [`Tilemap`] out of this prepared map so it can be mounted into `World`,
    /// leaving an empty placeholder behind until [`Self::finish_mount`] or [`Self::free_sprites`].
    pub(crate) fn take_tilemap(&mut self) -> Tilemap {
        std::mem::replace(&mut self.tilemap, Tilemap::unloaded(Vec2::ZERO, (1, 1)))
    }

    /// Frees every uploaded atlas sprite (last-first) when a multi-map level load aborts before
    /// mounting into `World`.
    pub(crate) fn free_sprites(self, gfx: &mut Renderer) {
        let sprites: Vec<Sprite> = self
            .source
            .tilesets
            .into_iter()
            .flatten()
            .flatten()
            .chain(self.source.images.into_iter().flatten())
            .chain(self.source.tinted)
            .collect();
        for s in sprites.into_iter().rev() {
            gfx.free_sprite(s);
        }
    }

    /// Applies any y-sorted object layers to `gfx` and finalizes `MapSource` with the mounted
    /// `(index, serial)`.
    pub(crate) fn finish_mount(mut self, gfx: &mut Renderer, index: usize, serial: u64) -> (MapSource, Vec<PathBuf>, Vec<String>) {
        for layer in self.ysort {
            gfx.y_sort_layer(layer);
        }
        self.source.index = index;
        self.source.serial = serial;
        (self.source, self.files, self.notes)
    }
}

/// Uploads a parsed Tiled map's tiles and pictures to `gfx` and builds its CPU [`Tilemap`]
/// without mutating `World`. Fails only when the map's tiles do not fit in the atlas.
pub(crate) fn prepare_parsed(gfx: &mut Renderer, path: &Path, mut map: Parsed, origin: Vec2, base_layer: u8) -> Result<PreparedMap, String> {
    let files = std::mem::take(&mut map.files);
    let (mut tilesets, mut images, mut tinted) = (Vec::new(), Vec::new(), Vec::new());
    match build(gfx, map, origin, base_layer, &mut tilesets, &mut images, &mut tinted) {
        Ok(mut built) => {
            let notes = std::mem::take(&mut built.notes).into_iter().map(|n| format!("{}: {n}", path.display())).collect();
            let tiles: Vec<Sprite> = tilesets.iter().flatten().flatten().copied().collect();
            let pictures: Vec<Sprite> = images.iter().flatten().chain(&tinted).copied().collect();
            let (tilemap, ysort) = built.into_tilemap(origin, tiles, pictures);
            let source = MapSource { index: 0, origin, base_layer, tilesets, images, tinted, serial: 0 };
            Ok(PreparedMap { tilemap, source, files, notes, ysort })
        }
        Err(e) => {
            // Leave nothing behind from a map that did not fit.
            for s in tilesets.into_iter().flatten().flatten().chain(images.into_iter().flatten()).chain(tinted) {
                gfx.free_sprite(s);
            }
            Err(format!("{}: {e}", path.display()))
        }
    }
}

/// Puts a standalone map that `parse` read from `path` in `world` and uploads its tile sprites to
/// `gfx`, returning what is needed to reload it, plus the files to watch. Fails only when the map's
/// tiles do not fit in the atlas.
pub(crate) fn load_parsed(gfx: &mut Renderer, world: &mut World, path: &Path, map: Parsed, origin: Vec2, base_layer: u8) -> Result<(MapSource, Vec<PathBuf>, Vec<String>), String> {
    let mut prepared = prepare_parsed(gfx, path, map, origin, base_layer)?;
    let tilemap = prepared.take_tilemap();
    let index = world.insert_tilemap(tilemap);
    let serial = world.tilemaps[index].serial();
    Ok(prepared.finish_mount(gfx, index, serial))
}

/// Whether the map `src` loaded is still in its index: not unloaded, nor replaced by another.
pub(crate) fn is_present(world: &World, src: &MapSource) -> bool {
    world.tilemaps.get(src.index).is_some_and(|m| m.serial() == src.serial)
}

/// Loads the map again into the same tile map index and the same tile sprites. Returns the files
/// to watch from now on. Tiles changed at run time with `set_cell` are replaced by the file's.
pub(crate) fn reload(gfx: &mut Renderer, world: &mut World, path: &Path, src: &mut MapSource) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let mut map = parse(path)?;
    let files = std::mem::take(&mut map.files);
    let mut built = build(gfx, map, src.origin, src.base_layer, &mut src.tilesets, &mut src.images, &mut src.tinted)?;
    let notes = std::mem::take(&mut built.notes).into_iter().map(|n| format!("{}: {n}", path.display())).collect();
    let (layers, objects) = (std::mem::take(&mut built.layers), std::mem::take(&mut built.objects));
    world.replace_tilemap(src.index, built.corner(src.origin), built.size, built.tile, layers, objects);
    built.finish(gfx, world, src.index);
    let map = &mut world.tilemaps[src.index];
    map.set_tiles(src.tilesets.iter().flatten().flatten().copied().collect());
    map.set_pictures(src.images.iter().flatten().chain(&src.tinted).copied().collect());
    Ok((files, notes))
}

/// Loads a Tiled map and adds it to `world`, uploading its tile sprites to `gfx`. Returns its
/// index in `World::tilemaps`. `origin` is where Tiled's cell (0, 0) lies in the world: the
/// map's top-left corner, or for an infinite map a point inside it, as its chunks can reach
/// negative coordinates (`Tilemap::start`). Not watched for changes; `Assets::load_tiled` is.
pub fn load_tiled(gfx: &mut Renderer, world: &mut World, path: impl AsRef<Path>, origin: Vec2, base_layer: u8) -> Result<usize, String> {
    let path = path.as_ref();
    let (src, _, notes) = load_parsed(gfx, world, path, parse(path)?, origin, base_layer)?;
    notes.iter().for_each(|n| eprintln!("voidlith: {n}"));
    Ok(src.index)
}
