//! Tile maps: CPU cell storage, collision, animations, objects and glow (SPEC.md section 8.8).
//! GPU textures and draw buffers live in `tilemap_gpu::TilemapGpus`, synced lazily by `Renderer`.

use super::glow::{Glow, TileGlow};
use super::tile_mask::{PxRect, TileMasks};
use crate::color::Color;
use crate::types::{Light, MaterialId, Shadow, Sprite};
use crate::sim::{EditLog, StateHash};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "save")]
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TileChunkSave {
    pub chunk_index: u32,
    pub cells: Vec<u32>,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TileLayerSave {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub parallax: [f32; 2],
    pub offset: [f32; 2],
    pub chunks: Vec<TileChunkSave>,
}

#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TilemapSave {
    pub index: usize,
    pub origin: [f32; 2],
    pub size: (u32, u32),
    pub tile_size: (u32, u32),
    pub start: (i32, i32),
    pub layers: Vec<TileLayerSave>,
    /// The sprite ids of the map's own tiles in the engine that saved it, in the order its
    /// loader made them (`Tilemap::tiles`). A cell names its tile by sprite id, and an engine
    /// that made other sprites first gives the same map's tiles other ids: a load renumbers
    /// each cell whose tile is one of these to the loading map's tile in the same place.
    /// Empty for a map built from the game's own sprites, whose cells are kept as saved.
    #[serde(default)]
    pub tiles: Vec<u16>,
}

#[cfg(feature = "save")]
impl TilemapSave {
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<TilemapSave>()
            + self
                .layers
                .iter()
                .map(|l| {
                    std::mem::size_of::<TileLayerSave>()
                        + l.name.len()
                        + l.chunks.iter().map(|c| std::mem::size_of::<TileChunkSave>() + c.cells.len() * std::mem::size_of::<u32>()).sum::<usize>()
                })
                .sum::<usize>()
    }
}

/// How a load renumbers each tile of the saving map (`saved`, by sprite id) to the loading
/// map's tile in the same place (`live`), as cell values: a cell holds its sprite's id plus
/// one in its low 16 bits (`encode_cell`). `None` when every tile has the same id in both.
#[cfg(feature = "save")]
fn tile_renumbering(saved: &[u16], live: &[Sprite]) -> Option<HashMap<u32, u32>> {
    if saved.iter().zip(live).all(|(s, l)| *s == l.0) {
        return None;
    }
    Some(saved.iter().zip(live).map(|(s, l)| (*s as u32 + 1, l.0 as u32 + 1)).collect())
}

/// `cells` renumbered by `to` (`tile_renumbering`); other cells, and the flip and solid
/// bits, are kept.
#[cfg(feature = "save")]
fn renumber_tiles(cells: &[u32], to: &HashMap<u32, u32>) -> Vec<u32> {
    cells.iter().map(|&c| to.get(&(c & 0xffff)).map_or(c, |&n| (c & !0xffff) | n)).collect()
}

/// Monotonic identity for every constructed `Tilemap`, used by `TilemapGpus` to detect new or
/// replaced maps even when `serial` is preserved across reloads.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Sentinel for a clean per-chunk dirty texel rectangle.
const CLEAN: [u16; 4] = [u16::MAX; 4];

pub const FLIP_H: u32 = 0x8000_0000;
pub const FLIP_V: u32 = 0x4000_0000;
pub const FLIP_D: u32 = 0x2000_0000;
/// The tile blocks movement, light and particles.
pub const SOLID: u32 = 0x1000_0000;
/// What the map's grid of solid cells holds for a cell whose tile is solid where its mask is.
const SHAPED: u8 = 3;

/// A value stored in an object's or layer's custom properties, by Tiled's property type
/// (SPEC 8.8). An `int` or `float` is a `Number`; a `string`, and an enum's value, `Text`.
#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    Bool(bool),
    Number(f64),
    Text(String),
    /// A `color`: red, green, blue and alpha as Tiled stores them, sRGB bytes.
    Color([u8; 4]),
    /// A `file`, joined to the folder of the map it was read from.
    File(PathBuf),
    /// An `object`: the id of another object of the same map (`MapObject::id`), 0 for none.
    Object(u32),
    /// A `class`: the members that were set, by name; Tiled saves no others.
    Class(Vec<(String, Prop)>),
}

/// A placed object from a map's object layer: spawn points, triggers, lights, and tile
/// objects, which show a tile and which the engine draws (SPEC 8.8).
#[derive(Clone, Debug)]
pub struct MapObject {
    /// Tiled's id for the object, unique in its map, which `object` properties refer to
    /// (`Tilemap::object`). 0 for an object a game makes.
    pub id: u32,
    pub name: String,
    /// Tiled's "class" (called "type" in older files).
    pub class: String,
    /// World position of the object's top-left corner, before it is turned by `rotation`.
    pub pos: Vec2,
    pub size: Vec2,
    pub props: Vec<(String, Prop)>,
    /// A tile object's picture: the sprite of its tile, whether Tiled shows it mirrored, and
    /// `None` for a rectangle, point or other shape. The Tiled loader gives tile sprites a
    /// top-left pivot.
    pub tile: Option<Sprite>,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Tiled's `rotation`, in degrees clockwise, about the object's bottom-left corner for a
    /// tile object (where Tiled places it) and about its top-left for any other.
    pub rotation: f32,
    /// The engine layer of the object's object layer, which a tile object is drawn on.
    pub layer: u8,
    /// Whether the engine draws the object every frame (SPEC 8.8), a tile object's picture or
    /// a `light` object's light: the Tiled loader sets it for a visible object on a visible
    /// object layer that does not have the property `draw` set to false. A game can clear it
    /// to hide the object, or draw it itself. False by default, so a map a game builds draws
    /// no object unless asked.
    pub drawn: bool,
    /// How much of a drawn object shows, 0 to 1, dithered: its object layer's opacity.
    pub opacity: f32,
    /// The colour its picture is multiplied by, red, green, blue and alpha from 0 to 1 as Tiled writes them (sRGB),
    /// the alpha multiplying `opacity`: its object layer's tint colour.
    /// The Tiled loader makes the colour part of the picture it gives the object, so that
    /// changing it later changes nothing but the alpha. White leaves the picture as it is.
    pub tint: [f32; 4],
    /// The pixels of a tile object of the class `solid`, as `Ctx::spawn_solid_object` makes a
    /// Moving Solid of them: its tile's picture mirrored as Tiled shows it and stretched to
    /// the object's size. `None` for every other object.
    pub picture: Option<std::sync::Arc<ObjectPicture>>,
    /// The points of a polyline or polygon object in world pixels, with its position, its
    /// `rotation` and its layer's offset already applied.
    /// Empty for any other object.
    pub points: Vec<Vec2>,
    /// A polygon: its last point joins its first.
    pub closed: bool,
}

/// An image of whole pixels, RGBA, row by row, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectPicture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[cfg(feature = "foresight")]
impl MapObject {
    /// `World::copy_from` for an object: its texts are copied into the texts this one has.
    fn copy_from(&mut self, from: &MapObject) {
        let MapObject { id, name, class, pos, size, props, tile, flip_x, flip_y, rotation, layer, drawn, opacity, tint, picture, points, closed } = from;
        (self.id, self.pos, self.size, self.tile) = (*id, *pos, *size, *tile);
        self.name.clone_from(name);
        self.class.clone_from(class);
        copy_props(&mut self.props, props);
        (self.flip_x, self.flip_y, self.rotation, self.layer, self.drawn, self.opacity, self.tint) = (*flip_x, *flip_y, *rotation, *layer, *drawn, *opacity, *tint);
        self.picture.clone_from(picture);
        self.points.clone_from(points);
        self.closed = *closed;
    }
}

/// Copies custom properties into the names and texts `to` has: nothing is allocated while
/// their kinds and number stay as they were.
#[cfg(feature = "foresight")]
fn copy_props(to: &mut Vec<(String, Prop)>, from: &[(String, Prop)]) {
    to.truncate(from.len());
    let both = to.len();
    for ((name, prop), (from_name, from_prop)) in to.iter_mut().zip(from) {
        name.clone_from(from_name);
        match (prop, from_prop) {
            (Prop::Text(to), Prop::Text(from)) => to.clone_from(from),
            (Prop::File(to), Prop::File(from)) => to.clone_from(from),
            (Prop::Class(to), Prop::Class(from)) => copy_props(to, from),
            (to, from) => *to = from.clone(),
        }
    }
    to.extend_from_slice(&from[both..]);
}

impl Default for MapObject {
    fn default() -> Self {
        MapObject { id: 0, name: String::new(), class: String::new(), pos: Vec2::ZERO, size: Vec2::ZERO, props: Vec::new(), tile: None, flip_x: false, flip_y: false, rotation: 0.0, layer: 0, drawn: false, opacity: 1.0, tint: [1.0; 4], picture: None, points: Vec::new(), closed: false }
    }
}

impl MapObject {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
    pub fn number(&self, name: &str, default: f64) -> f64 {
        match self.prop(name) {
            Some(Prop::Number(n)) => *n,
            _ => default,
        }
    }
    pub fn text(&self, name: &str) -> Option<&str> {
        match self.prop(name) {
            Some(Prop::Text(s)) => Some(s),
            _ => None,
        }
    }
    /// A `bool` property, or `default` when there is none.
    pub fn flag(&self, name: &str, default: bool) -> bool {
        match self.prop(name) {
            Some(Prop::Bool(b)) => *b,
            _ => default,
        }
    }
    /// A `color` property, its alpha left out, or `default` when there is none.
    pub fn color(&self, name: &str, default: Color) -> Color {
        match self.prop(name) {
            Some(Prop::Color([r, g, b, _])) => Color::rgb8(*r, *g, *b),
            _ => default,
        }
    }
    /// A `file` property: the path, joined to the map's folder. `None` when there is none or
    /// it was left empty.
    pub fn file(&self, name: &str) -> Option<&Path> {
        match self.prop(name) {
            Some(Prop::File(p)) if !p.as_os_str().is_empty() => Some(p),
            _ => None,
        }
    }
    /// An `object` property: the id of the object it refers to, `None` when it refers to none.
    pub fn object(&self, name: &str) -> Option<u32> {
        match self.prop(name) {
            Some(Prop::Object(id)) if *id != 0 => Some(*id),
            _ => None,
        }
    }
    /// A `class` property's members that were set.
    pub fn members(&self, name: &str) -> Option<&[(String, Prop)]> {
        match self.prop(name) {
            Some(Prop::Class(m)) => Some(m),
            _ => None,
        }
    }

    /// The light of an object of the class `light` (SPEC 8.8), as the engine draws it while
    /// the object is `drawn`; `None` for any other class. It shines from the object's centre
    /// (a point object's position): a `point` light, or for `kind` `spot` one along
    /// `direction`, in degrees clockwise from the right (90 shines down), `angle` degrees
    /// wide. Missing members take the values of `assets/tiled/voidlith.tiled-project`.
    pub fn light(&self) -> Option<Light> {
        if self.class != "light" {
            return None;
        }
        let n = |k: &str, d: f32| self.number(k, d as f64) as f32;
        let radius = n("radius", 64.0).max(0.0);
        let light = if self.text("kind") == Some("spot") {
            let a = n("direction", 90.0).to_radians();
            Light::spot(self.center(), radius, Vec2::new(a.cos(), a.sin()), n("angle", 60.0).to_radians() * 0.5)
        } else {
            Light::point(self.center(), radius)
        };
        let mut light = light.color(self.color("color", Color::WHITE)).intensity(n("intensity", 1.0).max(0.0));
        light.height = n("height", 12.0);
        light.shadow = match self.text("shadow") {
            Some("none") => Shadow::None,
            Some("hard") => Shadow::Hard,
            _ => Shadow::Soft(n("softness", 8.0)),
        };
        Some(light)
    }
    /// Centre of the object's rectangle, before it is turned.
    pub fn center(&self) -> Vec2 {
        self.pos + self.size * 0.5
    }
    /// The middle of the object's bottom edge, a point object's position: where the feet of
    /// an actor go that is spawned from it (`Ctx::spawn_object`) or that arrives at it.
    pub fn feet(&self) -> Vec2 {
        self.pos + Vec2::new(self.size.x * 0.5, self.size.y)
    }

    /// Where a point of a tile object's picture lands in the world, as Tiled places it: the
    /// picture, `w` by `h` pixels and already mirrored, is stretched over the object's box
    /// and turned about its bottom-left corner. `u` is in pixels from the picture's top-left.
    pub fn tile_point(&self, u: Vec2, w: u32, h: u32) -> Vec2 {
        let s = self.size / Vec2::new(w as f32, h as f32);
        let anchor = self.pos + Vec2::new(0.0, self.size.y);
        anchor + self.turn(u * s - Vec2::new(0.0, self.size.y))
    }

    /// A vector turned by the object's rotation, clockwise on screen (y points down).
    /// Quarter turns are exact.
    #[doc(hidden)]
    pub fn turn(&self, v: Vec2) -> Vec2 {
        let (s, c) = turn_sin_cos(self.rotation);
        Vec2::new(c * v.x - s * v.y, s * v.x + c * v.y)
    }

    /// The world box a tile object's picture covers, `w` by `h` pixels: min and max.
    pub fn tile_bounds(&self, w: u32, h: u32) -> (Vec2, Vec2) {
        let corners = [Vec2::ZERO, Vec2::new(w as f32, 0.0), Vec2::new(0.0, h as f32), Vec2::new(w as f32, h as f32)].map(|u| self.tile_point(u, w, h));
        corners.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| (lo.min(*p), hi.max(*p)))
    }
}

/// The sine and cosine of an angle in degrees, exact at quarter turns, so that a tile object
/// turned by one lands on whole pixels.
fn turn_sin_cos(degrees: f32) -> (f32, f32) {
    let d = degrees.rem_euclid(360.0);
    match d {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        _ => d.to_radians().sin_cos(),
    }
}

/// How a tile object is drawn: an index into the map's `objects`, and whether the object's
/// picture casts a shadow, which it does when its tile collides.
#[derive(Copy, Clone, Debug)]
#[doc(hidden)]
pub struct ObjectDraw {
    pub index: u32,
    pub shadow: bool,
}

/// A Tiled image layer's picture, which the renderer draws each frame (SPEC 8.8): once at
/// `pos`, or repeated along an axis to fill the view on it.
#[derive(Clone, Debug, PartialEq)]
#[doc(hidden)]
pub struct MapImage {
    pub sprite: Sprite,
    /// World position of the picture's top-left corner, the layer's offset added.
    pub pos: Vec2,
    pub size: Vec2,
    /// The engine layer it is drawn on.
    pub layer: u8,
    /// How much it moves with the camera, as `LayerDesc::parallax`.
    pub parallax: Vec2,
    /// Repeated along x, and along y.
    pub repeat: (bool, bool),
    /// As `LayerDesc::opacity` and `visible`; the layer's tint, alpha included, is part of
    /// the picture's pixels and of `opacity`.
    pub opacity: f32,
    pub visible: bool,
}

/// The side, in world pixels, of the squares by which a map files its object boxes, so that
/// a collision test looks only at the boxes near it.
const BUCKET: f32 = 64.0;

/// One frame of an animated tile: the tile shown, for how long, and whether it is solid then.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TileFrame {
    pub sprite: Sprite,
    pub ms: u32,
    pub solid: bool,
}

/// An animated tile (SPEC 8.8): wherever a cell shows `tile`, it shows its frames in turn,
/// looping, by the world's time (`tile_clock_ms`). The frame shown brings its own aux data and glow, and its own
/// solidity, on top of the cell's `SOLID` bit.
#[derive(Clone, Debug, PartialEq)]
pub struct TileAnimation {
    pub tile: Sprite,
    pub frames: Vec<TileFrame>,
}

/// The bit of an animation frame's word that says the frame's tile is solid.
const FRAME_SOLID: u32 = 0x1_0000;

/// A layer's cells are kept, uploaded and drawn in square chunks of this many tiles on a
/// side, smaller at the map's right and bottom edges (SPEC 8.8).
pub const CHUNK: u32 = 256;

/// How many cells a tile picture may reach past its own cell, up and to the right (SPEC
/// 8.8): a picture larger than the cell is drawn whole over the cells above it and to its
/// right, up to this many; anything beyond is cut.
pub const MAX_REACH: u32 = 7;

/// One layer before it is uploaded: `cells` holds `encode_cell` values, row by row, or is
/// empty for a layer with no tiles yet.
pub struct LayerDesc {
    pub name: String,
    /// Engine layer (depth). Higher draws in front.
    pub layer: u8,
    pub cells: Vec<u32>,
    /// How much the layer moves with the camera, as Tiled's `parallaxx` and `parallaxy`: 1
    /// with the world, 0.5 half as far, 0 not at all. A layer other than 1 is scenery: it
    /// neither collides nor casts shadows (SPEC 8.8).
    pub parallax: Vec2,
    /// Where the layer is drawn, in pixels from the map's origin, as Tiled's `offsetx` and
    /// `offsety`.
    pub offset: Vec2,
    /// The custom material (SPEC 10.3) that draws the layer's tiles, from the Tiled layer
    /// property `material`; `None` draws them plainly.
    pub material: Option<MaterialId>,
    /// How much of the layer shows, 0 to 1, as Tiled's `opacity`. Below 1 the layer is
    /// dithered, not blended, as a sprite's opacity is (SPEC 8.2).
    pub opacity: f32,
    /// The colour the layer's tiles are multiplied by, as Tiled's `tintcolor`: red, green, blue
    /// and alpha from 0 to 1 as Tiled writes them (sRGB), the alpha multiplying `opacity`. White draws them as they are.
    pub tint: [f32; 4],
    /// Whether the layer is drawn, as Tiled's `visible`. A hidden layer still collides.
    pub visible: bool,
}

impl Default for LayerDesc {
    fn default() -> Self {
        LayerDesc { name: String::new(), layer: 0, cells: Vec::new(), parallax: Vec2::ONE, offset: Vec2::ZERO, material: None, opacity: 1.0, tint: [1.0; 4], visible: true }
    }
}

/// Cells kept in chunks of `CHUNK` by `CHUNK`, by their place in the map's storage. A chunk
/// that nothing but the default was ever written to takes no memory, so a map with a few
/// tiles far apart, as an infinite map from Tiled can be, costs what its tiles cost.
#[doc(hidden)]
pub struct Grid<T> {
    size: (u32, u32),
    /// Chunks across.
    cols: u32,
    chunks: Vec<Option<Box<[T]>>>,
}

impl<T: Clone> Clone for Grid<T> {
    fn clone(&self) -> Self {
        Grid { size: self.size, cols: self.cols, chunks: self.chunks.clone() }
    }

    /// Copies into the chunks `self` has: one that is in both takes no new memory.
    fn clone_from(&mut self, from: &Self) {
        let Grid { size, cols, chunks } = from;
        (self.size, self.cols) = (*size, *cols);
        self.chunks.clone_from(chunks);
    }
}

impl<T: Copy + Default + PartialEq> Grid<T> {
    fn new(size: (u32, u32)) -> Grid<T> {
        let cols = size.0.div_ceil(CHUNK);
        let n = cols as usize * size.1.div_ceil(CHUNK) as usize;
        Grid { size, cols, chunks: (0..n).map(|_| None).collect() }
    }

    /// A grid of cells given row by row; a chunk with nothing but the default stays empty.
    fn from_rows(size: (u32, u32), rows: &[T]) -> Grid<T> {
        let mut g = Grid::new(size);
        for c in 0..g.chunks.len() {
            let (x0, y0, w, h) = g.rect(c);
            let row = |y: u32| &rows[(y0 + y) as usize * size.0 as usize + x0 as usize..][..w as usize];
            if (0..h).any(|y| row(y).iter().any(|v| *v != T::default())) {
                g.chunks[c] = Some((0..h).flat_map(row).copied().collect());
            }
        }
        g
    }

    #[doc(hidden)]
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    #[doc(hidden)]
    pub fn cols(&self) -> u32 {
        self.cols
    }

    #[doc(hidden)]
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    #[doc(hidden)]
    pub fn chunk(&self, c: usize) -> Option<&[T]> {
        self.chunks[c].as_deref()
    }

    /// A chunk's first cell and its size in cells: x0, y0, width, height.
    #[doc(hidden)]
    pub fn rect(&self, c: usize) -> (u32, u32, u32, u32) {
        let (x0, y0) = ((c as u32 % self.cols) * CHUNK, (c as u32 / self.cols) * CHUNK);
        (x0, y0, CHUNK.min(self.size.0 - x0), CHUNK.min(self.size.1 - y0))
    }

    /// The chunk a cell is in, and the cell's place in that chunk. The cell lies in the grid.
    fn locate(&self, x: u32, y: u32) -> (usize, usize) {
        let (cx, cy) = (x / CHUNK, y / CHUNK);
        let w = CHUNK.min(self.size.0 - cx * CHUNK);
        ((cy * self.cols + cx) as usize, ((y % CHUNK) * w + x % CHUNK) as usize)
    }

    fn get(&self, x: u32, y: u32) -> T {
        let (c, i) = self.locate(x, y);
        self.chunks[c].as_ref().map_or_else(T::default, |k| k[i])
    }

    /// Appends the cells of row `y` from column `x0` to `x1` (exclusive), all in the grid, a
    /// run of each chunk at a time.
    #[doc(hidden)]
    pub fn extend_row(&self, out: &mut Vec<T>, y: u32, mut x0: u32, x1: u32) {
        while x0 < x1 {
            let (c, i) = self.locate(x0, y);
            let n = (x1 - x0).min(CHUNK - x0 % CHUNK);
            match &self.chunks[c] {
                Some(k) => out.extend_from_slice(&k[i..i + n as usize]),
                None => out.resize(out.len() + n as usize, T::default()),
            }
            x0 += n;
        }
    }

    /// Writes a cell, making its chunk if the value is not the default. Returns the chunk.
    fn set(&mut self, x: u32, y: u32, v: T) -> usize {
        let (c, i) = self.locate(x, y);
        if self.chunks[c].is_none() && v != T::default() {
            let (.., w, h) = self.rect(c);
            self.chunks[c] = Some(vec![T::default(); (w * h) as usize].into_boxed_slice());
        }
        if let Some(k) = &mut self.chunks[c] {
            k[i] = v;
        }
        c
    }
}

/// Per-layer dirty-rect and unmeasured-tile queues drained by `TilemapGpus::sync` from `&Tilemap`.
struct TileLayerSync {
    /// Per chunk, the texel rectangle changed since the last GPU mirror sync (x0, y0, x1, y1
    /// exclusive), or `CLEAN` when none.
    dirty_rects: Vec<[u16; 4]>,
    /// Chunks with a non-empty entry in `dirty_rects`, drained by `TilemapGpus::sync`.
    dirty_chunks: Vec<u32>,
    /// Tiles not yet measured for `reach`, which `TilemapGpus::sync` measures.
    fresh: Vec<u32>,
}

clone_in_place!(TileLayerSync { dirty_rects, dirty_chunks, fresh });

pub struct TileLayer {
    pub name: String,
    pub layer: u8,
    /// Whether the layer is drawn. Starts as `LayerDesc::visible`; a hidden layer still
    /// collides.
    pub visible: bool,
    /// `visible` as the map's description gave it, so that a reload can tell whether the
    /// game changed it since.
    pub(crate) desc_visible: bool,
    /// How much of the layer shows, 0 to 1, dithered (`LayerDesc::opacity`). Can be changed
    /// at any time.
    pub opacity: f32,
    /// As `LayerDesc::tint`. Can be changed at any time; a World Save does not keep it.
    pub tint: [f32; 4],
    /// As in `LayerDesc`. Changing them moves the layer on screen; what collides is decided
    /// when the map is built.
    pub parallax: Vec2,
    pub offset: Vec2,
    /// The custom material that draws the layer's tiles (SPEC 10.3), or `None` for the plain
    /// look. Can be changed at any time; a material that does not exist draws plainly.
    pub material: Option<MaterialId>,
    /// Whether the layer takes part in collision at all (`Tilemap::set_layer_collides`): off
    /// turns off whatever its cells say, an animated solid tile's frames included.
    collides: bool,
    pub(crate) cells: Grid<u32>,
    /// Dirty-rect and unmeasured-tile queues drained during GPU mirror sync.
    sync: std::cell::RefCell<TileLayerSync>,
    /// How many cells the layer's largest tile picture reaches past its cell, to the right
    /// and up, at most `MAX_REACH`: (0, 0) when every picture fits its cell. Updated by
    /// `TilemapGpus::sync` when `fresh` tiles are measured against the atlas. Only grows.
    reach: std::cell::Cell<(u32, u32)>,
    /// Every tile (sprite id, and whether it is turned on its side) the layer has held, one
    /// bit each.
    seen: Vec<u64>,
    /// Last GPU mirror counts, updated by `TilemapGpus::sync` (0 before first render).
    chunks_uploaded: std::cell::Cell<usize>,
    chunks_drawn: std::cell::Cell<usize>,
}

clone_in_place!(TileLayer { name, layer, visible, desc_visible, opacity, tint, parallax, offset, material, collides, cells, sync, reach, seen, chunks_uploaded, chunks_drawn });

#[derive(Clone)]
pub struct Tilemap {
    /// World position of the map's top-left corner, which is the cell `start()`.
    pub origin: Vec2,
    /// Map size in tiles.
    pub size: (u32, u32),
    /// Tile size in pixels.
    pub tile: (u32, u32),
    pub layers: Vec<TileLayer>,
    /// The map's objects, in file order. Its tile objects are drawn, and its `light` objects
    /// lit, while their `drawn` is set, as found when the map was built (SPEC 8.8): an object
    /// can be moved, hidden or changed, but one added afterwards is not drawn by the engine.
    pub objects: Vec<MapObject>,
    /// The map coordinates of the top-left cell: (0, 0), or for an infinite map from Tiled
    /// the first cell of its leftmost and topmost chunks, which can be negative.
    pub(crate) start: (i32, i32),
    /// Per cell: 0 not solid, 1 solid, 2 solid while an animated tile shows a solid frame,
    /// `SHAPED` solid where a tile's mask is (`TileMasks`), which a reader asks each layer.
    solid: Grid<u8>,
    /// The solid pixels of the map's tiles that are not a whole cell, by sprite: from the
    /// map's file, as the animations are, and not saved.
    masks: TileMasks,
    /// How many of `solid` are not 0, so that a map that cannot collide is passed over at once.
    solid_cells: usize,
    /// The columns of cells changed since the sky line last looked, and the highest row
    /// changed: tx0, tx1 (exclusive), ty0, in the map's storage.
    pub(crate) sky_dirty: Option<(u32, u32, u32)>,
    /// The layer and old value of every cell `set_cell` changed, so that edits can be undone,
    /// by the cell's place in the map's storage, row by row.
    log: EditLog<(u32, u32)>,
    /// How many cells the last frame sent to the graphics card, over every layer.
    last_upload: std::cell::Cell<u32>,
    /// Animated tiles: for each sprite id, 0 or one past where its animation starts in
    /// `anim_words`, which holds per animation its length in ms, its frame count, and per
    /// frame the frame's sprite id (with `FRAME_SOLID`) and the ms at which it ends.
    pub(crate) anim_index: Vec<u32>,
    pub(crate) anim_words: Vec<u32>,
    /// The version of the animation table, by which `TilemapGpus` knows when to upload it.
    pub(crate) anim_version: crate::types::Version,
    /// The time in ms the animations are at for collision, set in each tick that moves the
    /// world (`tile_clock_ms`).
    anim_ms: u64,
    /// The sprites made for this map's tiles, which `Renderer::unload_tilemap` frees: the
    /// Tiled loader's; empty for a map built from sprites the game owns.
    pub(crate) tiles: Vec<Sprite>,
    tile_place: Vec<Option<std::num::NonZeroU32>>,
    /// The Tiled loader's other sprites for this map, freed with `tiles`: its image layers'
    /// pictures and the tinted copies of tiles its tile objects show. No cell names one, so a
    /// World Save leaves them out of `TilemapSave::tiles`.
    pub(crate) pictures: Vec<Sprite>,
    /// Monotonic identity unique to this `Tilemap` instance, used by `TilemapGpus` to detect
    /// replaced or swapped maps.
    pub(crate) id: u64,
    /// Which map this is: a number `World` gives each map it adds, kept when the map is
    /// replaced in place, and 0 once it is unloaded. Lets a loader that kept the index
    /// tell its map from a later one in the same place.
    pub(crate) serial: u64,
    /// The tile objects the renderer draws each frame, in the order Tiled draws them: each
    /// object layer in file order, and in a layer whose draw order is `topdown` (Tiled's
    /// default) by the object's bottom edge. An object is drawn while its `drawn` is set.
    pub(crate) object_draws: Vec<ObjectDraw>,
    /// The pictures of the map's image layers, in file order.
    pub(crate) images: Vec<MapImage>,
    /// The indices in `objects` of the objects of the class `light`, which the renderer
    /// lights each frame while their `drawn` is set.
    pub(crate) light_objects: Vec<u32>,
    /// The world boxes, min and max, in which tile objects collide (`set_object_solids`),
    /// and by square of `BUCKET` pixels the boxes that touch it.
    object_solids: Vec<(Vec2, Vec2)>,
    buckets: std::collections::HashMap<(i32, i32), Vec<u32>>,
    /// The glowing tiles, for the light the game reads: made on a reading; made
    /// again when a cell, a layer's place or showing, the map's place or a picture changed.
    glow: std::cell::RefCell<Option<TileGlow>>,
    /// What changed since the walk map last looked: taken by it on a reading.
    pub(super) walk_stale: std::cell::Cell<MapChange>,
}

/// What of a tile map changed since the walk map last looked at it.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
#[doc(hidden)]
pub enum MapChange {
    #[default]
    None,
    /// Cells in the map's storage: x0, y0, x1, y1 (exclusive).
    Cells(u32, u32, u32, u32),
    /// The whole map and its tile objects.
    All,
}

impl MapChange {
    fn cell(self, x: u32, y: u32) -> MapChange {
        match self {
            MapChange::None => MapChange::Cells(x, y, x + 1, y + 1),
            MapChange::Cells(a, b, c, d) => MapChange::Cells(a.min(x), b.min(y), c.max(x + 1), d.max(y + 1)),
            MapChange::All => MapChange::All,
        }
    }
}

/// The time, in ms, at which animated tiles show their frames, and collision sees them, in
/// the tick whose world clock (`Time::world_ticks`) reads `world_tick`. It stands still while
/// the world is held, so a hold does not shift them. Between ticks they are at the clock of
/// the tick that last moved the world (`Time::tile_clock_ms`).
pub fn tile_clock_ms(world_tick: u64, tick_rate: u32) -> u64 {
    world_tick.saturating_mul(1000) / tick_rate.max(1) as u64
}

/// Packs a tile into a cell value. `None` is an empty cell.
pub fn encode_cell(sprite: Option<Sprite>, flips: u32, solid: bool) -> u32 {
    match sprite {
        None => 0,
        Some(s) => (s.0 as u32 + 1) | (flips & (FLIP_H | FLIP_V | FLIP_D)) | if solid { SOLID } else { 0 },
    }
}

/// Records a cell's tile as one the layer holds; one not seen before goes to `fresh`, to be
/// measured for the layer's reach.
fn note(seen: &mut Vec<u64>, fresh: &mut Vec<u32>, cell: u32) {
    let id = cell & 0xffff;
    if id == 0 {
        return;
    }
    let key = id as usize * 2 + (cell & FLIP_D != 0) as usize;
    let (word, bit) = (key / 64, 1u64 << (key % 64));
    if seen.len() <= word {
        seen.resize(word + 1, 0);
    }
    if seen[word] & bit == 0 {
        seen[word] |= bit;
        fresh.push(id | (cell & FLIP_D));
    }
}

impl TileLayer {
    /// How many cells the layer's tile pictures reach past their cells, to the right and up
    /// (`MAX_REACH` at most): (0, 0) when every picture fits its cell.
    pub fn reach(&self) -> (u32, u32) {
        self.reach.get()
    }

    #[doc(hidden)]
    pub fn set_reach(&self, reach: (u32, u32)) {
        self.reach.set(reach);
    }

    #[doc(hidden)]
    pub fn cells(&self) -> &Grid<u32> {
        &self.cells
    }

    /// Drains any unmeasured tile entries (`fresh`) into `f`, returning whether any were drained.
    #[doc(hidden)]
    pub fn drain_fresh(&self, mut f: impl FnMut(u32)) -> bool {
        let mut sync = self.sync.borrow_mut();
        if sync.fresh.is_empty() {
            return false;
        }
        for v in sync.fresh.drain(..) {
            f(v);
        }
        true
    }

    /// Whether chunk `c` has anything to draw: tiles of its own, or tiles in the chunks left
    /// of it or below it whose pictures reach into it.
    #[doc(hidden)]
    pub fn has_pictures(&self, c: usize) -> bool {
        let g = &self.cells;
        if g.chunks[c].is_some() {
            return true;
        }
        let reach = self.reach.get();
        let (cols, rows) = (g.cols as usize, g.chunks.len() / g.cols as usize);
        let (cx, cy) = (c % cols, c / cols);
        let left = reach.0 > 0 && cx > 0;
        let below = reach.1 > 0 && cy + 1 < rows;
        (left && g.chunks[c - 1].is_some()) || (below && g.chunks[c + cols].is_some()) || (left && below && g.chunks[c + cols - 1].is_some())
    }

    /// Marks texel (tx, ty) of chunk `c`'s index texture as changed for the next GPU sync.
    fn mark(&mut self, c: usize, tx: u32, ty: u32) {
        let (tx, ty) = (tx as u16, ty as u16);
        let sync = self.sync.get_mut();
        let r = &mut sync.dirty_rects[c];
        if r[0] == u16::MAX {
            sync.dirty_chunks.push(c as u32);
            *r = [tx, ty, tx + 1, ty + 1];
        } else {
            r[0] = r[0].min(tx);
            r[1] = r[1].min(ty);
            r[2] = r[2].max(tx + 1);
            r[3] = r[3].max(ty + 1);
        }
    }

    /// Pops one dirty chunk and its texel rectangle (x0, y0, x1, y1 exclusive). Preserves
    /// buffer capacity so steady-state sync allocates nothing.
    #[doc(hidden)]
    pub fn pop_dirty(&self) -> Option<(u32, (u32, u32, u32, u32))> {
        let mut sync = self.sync.borrow_mut();
        while let Some(c) = sync.dirty_chunks.pop() {
            let r = &mut sync.dirty_rects[c as usize];
            if r[0] != u16::MAX {
                let rect = (r[0] as u32, r[1] as u32, r[2] as u32, r[3] as u32);
                *r = CLEAN;
                return Some((c, rect));
            }
        }
        None
    }

    #[doc(hidden)]
    pub fn collides(&self) -> bool {
        self.collides
    }

    /// Discards all pending dirty chunk rectangles (e.g. when `reach` grows and all GPU
    /// chunks will be re-uploaded whole).
    #[doc(hidden)]
    pub fn clear_dirty(&self) {
        let mut sync = self.sync.borrow_mut();
        let TileLayerSync { dirty_rects, dirty_chunks, .. } = &mut *sync;
        for c in dirty_chunks.drain(..) {
            dirty_rects[c as usize] = CLEAN;
        }
    }

    /// Records the GPU mirror's uploaded and drawn chunk counts for telemetry.
    #[doc(hidden)]
    pub fn set_gpu_stats(&self, uploaded: usize, drawn: usize) {
        self.chunks_uploaded.set(uploaded);
        self.chunks_drawn.set(drawn);
    }

    /// Whether the layer counts in the map's grid of solid cells: it collides (no parallax)
    /// and has no offset.
    fn on_grid(&self) -> bool {
        self.collides && self.parallax == Vec2::ONE && self.offset == Vec2::ZERO
    }

    /// How many of the layer's chunks hold tiles.
    pub fn chunks(&self) -> usize {
        self.cells.chunks.iter().filter(|k| k.is_some()).count()
    }

    /// How many of the layer's chunks the graphics card holds: those that have come into
    /// view.
    pub fn chunks_uploaded(&self) -> usize {
        self.chunks_uploaded.get()
    }

    /// How many chunks the last frame drew of the layer: those with tiles that touch the view.
    pub fn chunks_drawn(&self) -> usize {
        self.chunks_drawn.get()
    }
}

impl Tilemap {
    #[doc(hidden)]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[doc(hidden)]
    pub fn serial(&self) -> u64 {
        self.serial
    }

    #[doc(hidden)]
    pub fn set_start(&mut self, start: (i32, i32)) {
        self.start = start;
    }

    #[doc(hidden)]
    pub fn set_tiles(&mut self, tiles: Vec<Sprite>) {
        self.tile_place.clear();
        self.tile_place.resize(tiles.iter().map(|s| s.0 as usize + 1).max().unwrap_or(0), None);
        for (i, sprite) in tiles.iter().enumerate() {
            self.tile_place[sprite.0 as usize].get_or_insert(std::num::NonZeroU32::MIN.saturating_add(i as u32));
        }
        self.tiles = tiles;
    }

    #[doc(hidden)]
    pub fn set_pictures(&mut self, pictures: Vec<Sprite>) {
        self.pictures = pictures;
    }

    #[doc(hidden)]
    pub fn anim_index(&self) -> &[u32] {
        &self.anim_index
    }

    #[doc(hidden)]
    pub fn anim_words(&self) -> &[u32] {
        &self.anim_words
    }

    #[doc(hidden)]
    pub fn anim_version(&self) -> crate::types::Version {
        self.anim_version
    }

    #[doc(hidden)]
    pub fn object_draws(&self) -> &[ObjectDraw] {
        &self.object_draws
    }

    #[doc(hidden)]
    pub fn set_object_draws(&mut self, draws: Vec<ObjectDraw>) {
        self.object_draws = draws;
    }

    /// The pictures of the map's image layers.
    #[doc(hidden)]
    pub fn images(&self) -> &[MapImage] {
        &self.images
    }

    #[doc(hidden)]
    pub fn set_images(&mut self, images: Vec<MapImage>) {
        self.images = images;
    }

    #[doc(hidden)]
    pub fn light_objects(&self) -> &[u32] {
        &self.light_objects
    }

    /// Builds a tile map purely on CPU from layers of `encode_cell` values and map objects.
    /// No GPU device is required; `Renderer` allocates GPU chunk textures lazily when drawn.
    pub fn new(origin: Vec2, size: (u32, u32), tile: (u32, u32), layers: Vec<LayerDesc>, objects: Vec<MapObject>) -> Tilemap {
        let cells = size.0 as u64 * size.1 as u64;
        assert!(cells <= u32::MAX as u64, "a tile map has at most 2^32 cells; this one is {}x{}", size.0, size.1);
        let mut layers: Vec<TileLayer> = layers
            .into_iter()
            .map(|d| {
                assert!(d.cells.is_empty() || d.cells.len() as u64 == cells, "tile layer '{}' has the wrong number of cells", d.name);
                let cells = if d.cells.is_empty() { Grid::new(size) } else { Grid::from_rows(size, &d.cells) };
                let dirty_rects = vec![CLEAN; cells.chunks.len()];
                TileLayer {
                    name: d.name,
                    layer: d.layer,
                    visible: d.visible,
                    desc_visible: d.visible,
                    opacity: d.opacity,
                    tint: d.tint,
                    parallax: d.parallax,
                    offset: d.offset,
                    material: d.material,
                    collides: true,
                    cells,
                    sync: std::cell::RefCell::new(TileLayerSync { dirty_rects, dirty_chunks: Vec::new(), fresh: Vec::new() }),
                    reach: std::cell::Cell::new((0, 0)),
                    seen: Vec::new(),
                    chunks_uploaded: std::cell::Cell::new(0),
                    chunks_drawn: std::cell::Cell::new(0),
                }
            })
            .collect();
        for l in &mut layers {
            let fresh = &mut l.sync.get_mut().fresh;
            for k in l.cells.chunks.iter().flatten() {
                for &cell in k.iter() {
                    note(&mut l.seen, fresh, cell);
                }
            }
        }
        let mut map = Tilemap {
            origin,
            size,
            tile,
            layers,
            objects,
            start: (0, 0),
            solid: Grid::new(size),
            masks: TileMasks::default(),
            solid_cells: 0,
            sky_dirty: Some((0, size.0, 0)),
            log: EditLog::new(0),
            last_upload: std::cell::Cell::new(0),
            anim_index: Vec::new(),
            anim_words: Vec::new(),
            anim_version: Default::default(),
            anim_ms: 0,
            tiles: Vec::new(),
            tile_place: Vec::new(),
            pictures: Vec::new(),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            serial: 1,
            glow: Default::default(),
            walk_stale: std::cell::Cell::new(MapChange::All),
            object_draws: Vec::new(),
            images: Vec::new(),
            light_objects: Vec::new(),
            object_solids: Vec::new(),
            buckets: Default::default(),
        };
        map.object_draws = map.objects.iter().enumerate().filter(|(_, o)| o.tile.is_some()).map(|(i, _)| ObjectDraw { index: i as u32, shadow: false }).collect();
        map.light_objects = map.objects.iter().enumerate().filter(|(_, o)| o.class == "light").map(|(i, _)| i as u32).collect();
        map.update_solid();
        map
    }

    /// An empty unloaded placeholder kept in `World::tilemaps` after `unload_tilemap` so
    /// other maps keep their indices.
    #[doc(hidden)]
    pub fn unloaded(origin: Vec2, tile: (u32, u32)) -> Tilemap {
        let mut map = Tilemap::new(origin, (0, 0), tile, Vec::new(), Vec::new());
        map.serial = 0;
        map
    }

    /// `World::copy_from` for a tile map: everything but the history of edits and the
    /// glowing tiles found for the light the game reads, which are found again on a reading.
    #[cfg(feature = "foresight")]
    pub(crate) fn copy_from(&mut self, from: &Tilemap) {
        let Tilemap {
            origin,
            size,
            tile,
            layers,
            objects,
            start,
            solid,
            masks,
            solid_cells,
            sky_dirty,
            log: _,
            last_upload,
            anim_index,
            anim_words,
            anim_version,
            anim_ms,
            tiles,
            tile_place,
            pictures,
            id,
            serial,
            object_draws,
            images,
            light_objects,
            object_solids,
            buckets,
            glow: _,
            walk_stale,
        } = from;
        (self.origin, self.size, self.tile, self.start) = (*origin, *size, *tile, *start);
        self.layers.clone_from(layers);
        self.objects.truncate(objects.len());
        let both = self.objects.len();
        for (to, from) in self.objects.iter_mut().zip(objects) {
            to.copy_from(from);
        }
        self.objects.extend_from_slice(&objects[both..]);
        self.solid.clone_from(solid);
        self.masks.clone_from(masks);
        (self.solid_cells, self.sky_dirty) = (*solid_cells, *sky_dirty);
        self.last_upload.set(last_upload.get());
        self.anim_index.clone_from(anim_index);
        self.anim_words.clone_from(anim_words);
        (self.anim_version, self.anim_ms) = (*anim_version, *anim_ms);
        self.tiles.clone_from(tiles);
        self.tile_place.clone_from(tile_place);
        self.pictures.clone_from(pictures);
        (self.id, self.serial) = (*id, *serial);
        self.object_draws.clone_from(object_draws);
        self.images.clone_from(images);
        self.light_objects.clone_from(light_objects);
        self.object_solids.clone_from(object_solids);
        // `HashMap::clone_from` drops and clones every list, which allocates each again. A
        // map's squares stay the same from one copy to the next, so each list is copied into
        // the one this map has for its square, and the map is cloned whole only when they differ.
        let same_squares = self.buckets.len() == buckets.len()
            && self.buckets.iter_mut().all(|(square, boxes)| buckets.get(square).map(|from| boxes.clone_from(from)).is_some());
        if !same_squares {
            self.buckets.clone_from(buckets);
        }
        *self.glow.get_mut() = None;
        self.walk_stale.set(walk_stale.get());
    }

    /// Gives the map the boxes in which its tile objects collide, world min and max each,
    /// replacing any it had. The Tiled loader makes them from each tile's collision shapes.
    #[doc(hidden)]
    pub fn set_object_solids(&mut self, boxes: Vec<(Vec2, Vec2)>) {
        self.buckets.clear();
        for (i, (lo, hi)) in boxes.iter().enumerate() {
            let (a, b) = ((*lo / BUCKET).floor(), ((*hi / BUCKET).ceil() - 1.0).max((*lo / BUCKET).floor()));
            for y in a.y as i32..=b.y as i32 {
                for x in a.x as i32..=b.x as i32 {
                    self.buckets.entry((x, y)).or_default().push(i as u32);
                }
            }
        }
        self.object_solids = boxes;
        self.walk_stale.set(MapChange::All);
    }

    /// The world boxes, min and max, in which the map's tile objects collide: from each
    /// tile's collision shapes, or the whole object for a `solid` tile with none (SPEC 8.8).
    pub fn object_solids(&self) -> &[(Vec2, Vec2)] {
        &self.object_solids
    }

    /// Whether a world box, min and max, overlaps a box in which a tile object collides.
    /// Boxes that only touch do not overlap.
    fn object_overlaps(&self, min: Vec2, max: Vec2) -> bool {
        if self.object_solids.is_empty() {
            return false;
        }
        let (a, b) = ((min / BUCKET).floor(), (max / BUCKET).floor());
        if (b.x - a.x + 1.0) * (b.y - a.y + 1.0) > 64.0 {
            return self.object_solids.iter().any(|(lo, hi)| min.x < hi.x && max.x > lo.x && min.y < hi.y && max.y > lo.y);
        }
        (a.y as i32..=b.y as i32).any(|y| {
            (a.x as i32..=b.x as i32).any(|x| {
                self.buckets.get(&(x, y)).is_some_and(|list| {
                    list.iter().any(|&i| {
                        let (lo, hi) = self.object_solids[i as usize];
                        min.x < hi.x && max.x > lo.x && min.y < hi.y && max.y > lo.y
                    })
                })
            })
        })
    }

    /// Whether a world point lies in a box in which a tile object collides.
    fn object_solid(&self, p: Vec2) -> bool {
        if self.object_solids.is_empty() {
            return false;
        }
        let b = (p / BUCKET).floor();
        self.buckets.get(&(b.x as i32, b.y as i32)).is_some_and(|list| {
            list.iter().any(|&i| {
                let (lo, hi) = self.object_solids[i as usize];
                p.x >= lo.x && p.x < hi.x && p.y >= lo.y && p.y < hi.y
            })
        })
    }

    /// Whether the map is there: false once `World::unload_tilemap` has taken it away,
    /// until another map is added in its index.
    pub fn is_loaded(&self) -> bool {
        self.serial != 0
    }

    /// The map coordinates of the top-left cell, the one at `origin`: (0, 0) for a map that
    /// is not infinite; for an infinite map from Tiled, the first cell of its leftmost and
    /// topmost chunks, which can be negative. Cells are named by map coordinates everywhere
    /// (`cell`, `set_cell`, `solid_at`), so a cell keeps the coordinates Tiled shows for it.
    pub fn start(&self) -> (i32, i32) {
        self.start
    }

    /// Turns a layer's collision off, as a Tiled layer with the property `passable` is, or
    /// on again: the layer is drawn as before and nothing collides with it.
    #[doc(hidden)]
    pub fn set_layer_collides(&mut self, layer: usize, collides: bool) {
        if self.layers[layer].collides != collides {
            self.layers[layer].collides = collides;
            self.sky_dirty = Some((0, self.size.0, 0));
            self.update_solid();
        }
    }

    /// Gives the map the masks of its tiles, replacing any it had, and works out which cells
    /// are solid by them.
    pub fn set_masks(&mut self, masks: TileMasks) {
        self.masks = masks;
        self.sky_dirty = Some((0, self.size.0, 0));
        self.update_solid();
    }

    /// Gives the map its animated tiles, replacing any it had: the GPU mirror uploads the
    /// table lazily on the next render, and collision follows `set_anim_clock` immediately.
    /// An animation with no frames, or whose frames last 0 ms in all, is left out.
    pub fn set_animations(&mut self, anims: &[TileAnimation]) {
        let (mut index, mut words) = (Vec::new(), Vec::new());
        for a in anims {
            let total: u32 = a.frames.iter().map(|f| f.ms).sum();
            if total == 0 {
                continue;
            }
            let id = a.tile.0 as usize;
            if index.len() <= id {
                index.resize(id + 1, 0);
            }
            index[id] = words.len() as u32 + 1;
            words.extend([total, a.frames.len() as u32]);
            let mut end = 0;
            for f in &a.frames {
                end += f.ms;
                words.extend([f.sprite.0 as u32 | if f.solid { FRAME_SOLID } else { 0 }, end]);
            }
        }
        (self.anim_index, self.anim_words) = (index, words);
        self.anim_version = crate::types::Version::next();
        // Which tiles can be solid changed, and the sky line counts those.
        self.sky_dirty = Some((0, self.size.0, 0));
        // An animation's frames can be larger than its tile: measure every tile again.
        for l in &mut self.layers {
            let fresh = &mut l.sync.get_mut().fresh;
            fresh.clear();
            for (word, &bits) in l.seen.iter().enumerate() {
                fresh.extend((0..64).filter(|b| bits >> b & 1 != 0).map(|b| {
                    let key = (word * 64 + b) as u32;
                    (key / 2) | if key & 1 != 0 { FLIP_D } else { 0 }
                }));
            }
        }
        self.update_solid();
    }

    /// Works out every cell's solidity again, over the chunks that hold tiles on a layer on
    /// the map's grid.
    fn update_solid(&mut self) {
        let mut solid = Grid::new(self.size);
        for c in 0..solid.chunks.len() {
            if !self.layers.iter().any(|l| l.on_grid() && l.cells.chunks[c].is_some()) {
                continue;
            }
            let (x0, y0, w, h) = solid.rect(c);
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let s = self.solidity(x, y);
                    solid.set(x, y, s);
                }
            }
        }
        self.solid_cells = solid.chunks.iter().flatten().map(|k| k.iter().filter(|&&s| s != 0).count()).sum();
        self.solid = solid;
        self.walk_stale.set(MapChange::All);
    }

    /// The world box in which the map can be solid, or `None` if nothing in it can collide (no
    /// solid cell, no layer on a grid of its own, no tile object's box; SPEC 8.8): its grid,
    /// widened by the offsets of the layers drawn with one and round the objects' boxes. For
    /// callers that look at many points, such as the sky line, to skip a map without asking.
    pub fn solid_extent(&self) -> Option<(Vec2, Vec2)> {
        let mut shifted = self.shifted().peekable();
        let objects = self.object_solids.iter().copied().reduce(|(a, b), (c, d)| (a.min(c), b.max(d)));
        if self.solid_cells == 0 && shifted.peek().is_none() {
            return objects;
        }
        let size = Vec2::new((self.size.0 * self.tile.0) as f32, (self.size.1 * self.tile.1) as f32);
        let (lo, hi) = shifted.fold((Vec2::ZERO, Vec2::ZERO), |(lo, hi), l| (lo.min(l.offset), hi.max(l.offset)));
        let grid = (self.origin + lo, self.origin + size + hi);
        Some(objects.map_or(grid, |(a, b)| (grid.0.min(a), grid.1.max(b))))
    }

    /// How many animated tiles the map has.
    pub fn animation_count(&self) -> usize {
        self.anim_index.iter().filter(|&&a| a != 0).count()
    }

    /// Sets the time, in ms, that collision sees animated tiles at. The engine sets it in
    /// every tick that moves the world, from the world's clock (`tile_clock_ms`).
    pub fn set_anim_clock(&mut self, ms: u64) {
        self.anim_ms = ms;
    }

    /// The clock the map's animated tiles are solid by (`set_anim_clock`), in ms.
    pub fn anim_clock(&self) -> u64 {
        self.anim_ms
    }

    /// The frame word an animated tile shows at `ms`, or `None` for a tile that is not animated.
    #[doc(hidden)]
    pub fn frame_at(&self, sprite: u32, ms: u64) -> Option<u32> {
        let at = *self.anim_index.get(sprite as usize)?;
        if at == 0 {
            return None;
        }
        let w = &self.anim_words[at as usize - 1..];
        let (total, n) = (w[0] as u64, w[1] as usize);
        let t = ms % total;
        (0..n).map(|k| (w[2 + k * 2], w[3 + k * 2])).find(|&(_, end)| t < end as u64).map(|(f, _)| f)
    }

    /// What a cell of the map's grid is: the first of its layers' that is 1, solid whole,
    /// wins; else `SHAPED` if one has a tile with a mask, which every reader then asks of the
    /// layers pixel by pixel; else 2 if one has an animated tile with a solid frame; else 0.
    fn solidity(&self, x: u32, y: u32) -> u8 {
        let mut kind = 0;
        for l in self.layers.iter().filter(|l| l.on_grid()) {
            match self.cell_solidity(l.cells.get(x, y)) {
                1 => return 1,
                s => kind = kind.max(s),
            }
        }
        kind
    }

    /// Whether a stored cell is solid: 1 always (a whole tile with the `SOLID` bit), `SHAPED`
    /// where its tile's mask is (the `SOLID` bit and a mask), 2 by the time (an animated tile
    /// with a solid frame), 0 never.
    fn cell_solidity(&self, c: u32) -> u8 {
        let sprite = c & 0xffff;
        if sprite == 0 {
            return 0;
        }
        if c & SOLID != 0 {
            return if self.masks.has(sprite - 1) { SHAPED } else { 1 };
        }
        if self.ever_timed(sprite - 1) { 2 } else { 0 }
    }

    /// Whether an animated tile has a frame that is solid, whatever time it is.
    fn ever_timed(&self, sprite: u32) -> bool {
        let at = self.anim_index.get(sprite as usize).copied().unwrap_or(0) as usize;
        if at == 0 {
            return false;
        }
        let n = self.anim_words[at].min(255) as usize;
        (0..n).any(|k| self.anim_words[at + 1 + k * 2] & FRAME_SOLID != 0)
    }

    /// Whether a stored cell of one layer is solid in the pixels `r` of its cell: by the
    /// tile's mask under the `SOLID` bit, or by a solid animation frame, which is the clock's
    /// now, or with `now` false any frame there is.
    #[inline]
    fn cell_hits(&self, c: u32, r: PxRect, now: bool) -> bool {
        let sprite = c & 0xffff;
        if sprite == 0 {
            return false;
        }
        if c & SOLID != 0 {
            return self.masks.hit(sprite - 1, c & (FLIP_H | FLIP_V | FLIP_D), r);
        }
        if now { self.frame_at(sprite - 1, self.anim_ms).is_some_and(|f| f & FRAME_SOLID != 0) } else { self.ever_timed(sprite - 1) }
    }

    /// Whether cell (x, y) of the map's grid, which `solid` marks `SHAPED`, is solid in the
    /// pixels `r`: on any layer of the grid.
    #[inline]
    fn shaped_hits(&self, x: u32, y: u32, r: PxRect, now: bool) -> bool {
        self.layers.iter().filter(|l| l.on_grid()).any(|l| self.cell_hits(l.cells.get(x, y), r, now))
    }

    /// Whether an animated stored cell is solid at the animation clock: any layer's tile
    /// there showing a solid frame.
    fn solid_now(&self, x: u32, y: u32) -> bool {
        self.layers.iter().filter(|l| l.on_grid()).any(|l| {
            let sprite = l.cells.get(x, y) & 0xffff;
            sprite != 0 && self.frame_at(sprite - 1, self.anim_ms).is_some_and(|f| f & FRAME_SOLID != 0)
        })
    }

    /// The map coordinates of the cell under a world position.
    fn cell_of(&self, world: Vec2) -> (i32, i32) {
        let p = (world - self.origin) / Vec2::new(self.tile.0 as f32, self.tile.1 as f32);
        (super::floor(p.x).saturating_add(self.start.0), super::floor(p.y).saturating_add(self.start.1))
    }

    /// A cell's place in the map's storage, from its map coordinates; `None` outside the map.
    fn stored(&self, tx: i32, ty: i32) -> Option<(u32, u32)> {
        let (x, y) = (tx as i64 - self.start.0 as i64, ty as i64 - self.start.1 as i64);
        (x >= 0 && y >= 0 && x < self.size.0 as i64 && y < self.size.1 as i64).then_some((x as u32, y as u32))
    }

    /// The world position of the top-left corner of cell (`tx`, `ty`) of a layer drawn
    /// `offset` from the map.
    fn corner_of(&self, offset: Vec2, tx: i32, ty: i32) -> Vec2 {
        self.origin + offset + Vec2::new(tx.wrapping_sub(self.start.0) as f32 * self.tile.0 as f32, ty.wrapping_sub(self.start.1) as f32 * self.tile.1 as f32)
    }

    /// The pixels of the cell whose top-left corner is at `corner` that the world box `min`
    /// to `max` touches, with the edge rule of `cell_of`: a box that ends 0.001 into a pixel
    /// does not touch it.
    #[inline]
    fn pixels_of(&self, corner: Vec2, min: Vec2, max: Vec2) -> PxRect {
        let (w, h) = (self.tile.0 as i32, self.tile.1 as i32);
        let (lo, hi) = (min - corner, max - Vec2::splat(0.001) - corner);
        let x0 = super::floor(lo.x).clamp(0, w - 1);
        let y0 = super::floor(lo.y).clamp(0, h - 1);
        let x1 = (-super::floor(-hi.x)).clamp(x0 + 1, w);
        let y1 = (-super::floor(-hi.y)).clamp(y0 + 1, h);
        PxRect { x0: x0 as u32, y0: y0 as u32, x1: x1 as u32, y1: y1 as u32 }
    }

    /// The one pixel of the cell whose top-left corner is at `corner` that holds `world`.
    fn pixel_at(&self, corner: Vec2, world: Vec2) -> PxRect {
        let p = world - corner;
        let x = super::floor(p.x).clamp(0, self.tile.0 as i32 - 1) as u32;
        let y = super::floor(p.y).clamp(0, self.tile.1 as i32 - 1) as u32;
        PxRect { x0: x, y0: y, x1: x + 1, y1: y + 1 }
    }

    /// Is the tile at these map coordinates solid on any layer, in any of its pixels? An
    /// animated tile is solid while it shows a solid frame, by the world's clock of the last
    /// tick that moved it. A tile whose mask leaves pixels out is solid here whenever one is
    /// solid: `solid` and `overlaps` ask by pixel.
    pub fn solid_at(&self, tx: i32, ty: i32) -> bool {
        self.stored(tx, ty).is_some_and(|(x, y)| match self.solid.get(x, y) {
            0 => false,
            1 | SHAPED => true,
            _ => self.solid_now(x, y),
        })
    }

    /// Is the world position inside a solid tile's solid pixels, or where a tile object
    /// collides? A layer drawn with an offset collides on its own grid; one with parallax does
    /// not collide.
    pub fn solid(&self, world: Vec2) -> bool {
        let (tx, ty) = self.cell_of(world);
        let on_grid = self.stored(tx, ty).is_some_and(|(x, y)| match self.solid.get(x, y) {
            0 => false,
            1 => true,
            SHAPED => self.shaped_hits(x, y, self.pixel_at(self.corner_of(Vec2::ZERO, tx, ty), world), true),
            _ => self.solid_now(x, y),
        });
        on_grid || self.shifted().any(|l| self.layer_solid_at(l, world)) || self.object_solid(world)
    }

    /// The first row in `rows` where the column of world x `cx` can be solid at some time:
    /// `solid` at the row's centre, with an animated tile solid whatever frame it shows, so
    /// that the answer does not change with the clock. For the sky line, which a rewind or a
    /// World Save must find as it was.
    pub(crate) fn first_can_be_solid(&self, cx: f32, rows: Range<i32>) -> Option<i32> {
        let mut end = rows.end;
        let grid = |x, y| match self.solid.get(x, y) {
            0 => 0,
            SHAPED => SHAPED,
            _ => 1,
        };
        if let Some(y) = self.first_in_grid(cx, Vec2::ZERO, rows.start..end, grid, |x, y, r| self.shaped_hits(x, y, r, false)) {
            end = y;
        }
        for l in self.shifted() {
            let kind = |x, y| match self.cell_solidity(l.cells.get(x, y)) {
                0 => 0,
                SHAPED => SHAPED,
                _ => 1,
            };
            if let Some(y) = self.first_in_grid(cx, l.offset, rows.start..end, kind, |x, y, r| self.cell_hits(l.cells.get(x, y), r, false)) {
                end = y;
            }
        }
        if !self.object_solids.is_empty()
            && let Some(y) = (rows.start..end).find(|&y| self.object_solid(Vec2::new(cx, y as f32 + 0.5)))
        {
            end = y;
        }
        (end < rows.end).then_some(end)
    }

    /// The first row in `rows` whose centre, less `offset`, is in a cell that `kind` calls 1,
    /// solid whole, or `SHAPED` and solid in the pixel of the row's centre by `pixel`. Every
    /// row of a cell reads the same cell, so the scan goes a cell at a time, and a row at a
    /// time inside a cell of `SHAPED`.
    fn first_in_grid(&self, cx: f32, offset: Vec2, rows: Range<i32>, kind: impl Fn(u32, u32) -> u8, pixel: impl Fn(u32, u32, PxRect) -> bool) -> Option<i32> {
        let cell = |y: i32| self.cell_of(Vec2::new(cx, y as f32 + 0.5) - offset);
        let tx = cell(rows.start).0 as i64 - self.start.0 as i64;
        if tx < 0 || tx >= self.size.0 as i64 {
            return None;
        }
        let top_of = |ty: i32| super::floor((ty as f32 - self.start.1 as f32) * self.tile.1 as f32 + self.origin.y + offset.y - 0.5).saturating_add(1);
        let mut y = rows.start;
        while y < rows.end {
            let (tx, ty) = cell(y);
            let stored = self.stored(tx, ty);
            let here = stored.map_or(0, |(x, sy)| kind(x, sy));
            if here == 1 {
                return Some(y);
            }
            // The first row of the next cell down: a guess, made exact by the cell each row
            // reads, which never goes up as the row goes down.
            let mut next = top_of(ty.saturating_add(1)).clamp(y + 1, rows.end);
            while next > y + 1 && cell(next - 1).1 > ty {
                next -= 1;
            }
            while next < rows.end && cell(next).1 <= ty {
                next += 1;
            }
            if here == SHAPED
                && let Some((x, sy)) = stored
            {
                let corner = self.corner_of(offset, tx, ty);
                if let Some(row) = (y..next).find(|&row| pixel(x, sy, self.pixel_at(corner, Vec2::new(cx, row as f32 + 0.5)))) {
                    return Some(row);
                }
            }
            y = next;
        }
        None
    }

    /// Does a world-space box overlap any solid pixel of a solid tile, or a box where a tile
    /// object collides?
    pub fn overlaps(&self, min: Vec2, max: Vec2) -> bool {
        self.object_overlaps(min, max) || self.box_hits(min, max, None, true) || self.shifted().any(|l| self.box_hits(min, max, Some(l), true))
    }

    /// Whether a world-space box overlaps anything of the map that can be solid at some
    /// time: `overlaps`, with an animated tile solid whatever frame it shows, so that the
    /// answer does not change with the clock. For the walk map.
    #[doc(hidden)]
    pub fn blocks_walk(&self, min: Vec2, max: Vec2) -> bool {
        self.object_overlaps(min, max) || (self.solid_cells > 0 && self.box_hits(min, max, None, false)) || self.shifted().any(|l| self.box_hits(min, max, Some(l), false))
    }

    /// Whether the world box `min` to `max` touches a solid pixel in the cells it covers, on
    /// the map's grid when `layer` is `None` and on the cells of one layer drawn with an offset
    /// otherwise. `now` is `overlaps`' clock, and false for any frame of an animated tile.
    fn box_hits(&self, min: Vec2, max: Vec2, layer: Option<&TileLayer>, now: bool) -> bool {
        let offset = layer.map_or(Vec2::ZERO, |l| l.offset);
        let (x0, y0) = self.cell_of(min - offset);
        let (x1, y1) = self.cell_of(max - offset - Vec2::splat(0.001));
        (y0..=y1).any(|ty| {
            (x0..=x1).any(|tx| {
                let Some((x, y)) = self.stored(tx, ty) else { return false };
                match layer {
                    None => match self.solid.get(x, y) {
                        0 => false,
                        1 => true,
                        SHAPED => self.shaped_hits(x, y, self.pixels_of(self.corner_of(offset, tx, ty), min, max), now),
                        _ => !now || self.solid_now(x, y),
                    },
                    Some(l) => self.cell_hits(l.cells.get(x, y), self.pixels_of(self.corner_of(offset, tx, ty), min, max), now),
                }
            })
        })
    }

    /// A number that changes when the map moves or a layer that collides is moved or starts
    /// or stops colliding: the walk map is made again then, not from changed cells.
    #[doc(hidden)]
    pub fn walk_key(&self) -> u64 {
        let mut k = (self.origin.x.to_bits() as u64) << 32 | self.origin.y.to_bits() as u64;
        for l in self.layers.iter().filter(|l| l.parallax == Vec2::ONE) {
            k = k.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add((l.offset.x.to_bits() as u64) << 32 | l.offset.y.to_bits() as u64).wrapping_add(1);
        }
        k
    }

    /// The layers that collide but are drawn with an offset, so not on the map's grid.
    fn shifted(&self) -> impl Iterator<Item = &TileLayer> {
        self.layers.iter().filter(|l| l.collides && l.parallax == Vec2::ONE && l.offset != Vec2::ZERO)
    }

    fn layer_solid_at(&self, l: &TileLayer, world: Vec2) -> bool {
        let (tx, ty) = self.cell_of(world - l.offset);
        self.stored(tx, ty).is_some_and(|(x, y)| self.cell_hits(l.cells.get(x, y), self.pixel_at(self.corner_of(l.offset, tx, ty), world), true))
    }

    /// Adds the glow of the map's tiles within `GLOW_REACH` of the world point `at` to
    /// `sum`, before `emissive_scale` and the strength of global illumination.
    /// A tile glows where its picture's lighting data does (a tileset's `emissive`
    /// property puts it on every pixel), on a layer that shows and moves with the world
    /// (no parallax). An animated tile glows as its own picture does, whatever frame it
    /// shows.
    #[doc(hidden)]
    pub fn read_glow(
        &self,
        glow_generation: u64,
        sprite_glow: impl Fn(u32) -> Option<(Glow, Vec2)>,
        at: Vec2,
        transmittance: &impl Fn(Vec2, Vec2) -> [f32; 3],
        sum: &mut [f32; 3],
    ) {
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (glow_generation, self.origin.to_array().map(f32::to_bits)).hash(&mut h);
            for l in &self.layers {
                (l.visible, l.parallax == Vec2::ONE, l.offset.to_array().map(f32::to_bits)).hash(&mut h);
            }
            h.finish()
        };
        let mut glow = self.glow.borrow_mut();
        if glow.as_ref().is_none_or(|g| g.key != key) {
            *glow = Some(TileGlow::new(key, self.glowing_tiles(sprite_glow)));
        }
        glow.as_ref().unwrap().read(at, transmittance, sum);
    }

    /// Every glowing tile of the layers that show and move with the world, placed in the
    /// world. A side of a tile against a glowing tile beside it on its layer is hidden.
    fn glowing_tiles(&self, sprite_glow: impl Fn(u32) -> Option<(Glow, Vec2)>) -> Vec<Glow> {
        let mut out = Vec::new();
        let ts = Vec2::new(self.tile.0 as f32, self.tile.1 as f32);
        let glow = |v: u32| (v & 0xffff).checked_sub(1).and_then(&sprite_glow);
        for l in self.layers.iter().filter(|l| l.visible && l.parallax == Vec2::ONE) {
            let g = &l.cells;
            let glows = |x: i64, y: i64| x >= 0 && y >= 0 && x < g.size.0 as i64 && y < g.size.1 as i64 && glow(g.get(x as u32, y as u32)).is_some();
            for (c, chunk) in g.chunks.iter().enumerate() {
                let Some(chunk) = chunk else { continue };
                let (x0, y0, w, _) = g.rect(c);
                for (i, &v) in chunk.iter().enumerate() {
                    let Some((tile, size)) = glow(v) else { continue };
                    let (x, y) = (x0 + i as u32 % w, y0 + i as u32 / w);
                    let diagonal = v & FLIP_D != 0;
                    let shown = if diagonal { Vec2::new(size.y, size.x) } else { size };
                    let at = self.origin + l.offset + Vec2::new(x as f32, y as f32) * ts + Vec2::new(0.0, ts.y - shown.y);
                    let mut tile = tile.turned(size, diagonal, v & FLIP_H != 0, v & FLIP_V != 0).moved(at);
                    let (x, y) = (x as i64, y as i64);
                    tile.hide([glows(x, y - 1), glows(x, y + 1), glows(x - 1, y), glows(x + 1, y)]);
                    out.push(tile);
                }
            }
        }
        out
    }

    /// The cell value on a layer at map coordinates, or 0 when empty or outside the map.
    pub fn cell(&self, layer: usize, tx: i32, ty: i32) -> u32 {
        self.stored(tx, ty).map_or(0, |(x, y)| self.layers[layer].cells.get(x, y))
    }

    /// Changes one tile at run time, at map coordinates. The changed cells are uploaded
    /// before the next frame: only those, in the chunk they are in (and its neighbours when tiles reach over the edge), once the chunk is on the GPU. A cell outside
    /// the map is not changed.
    pub fn set_cell(&mut self, layer: usize, tx: i32, ty: i32, cell: u32) {
        let Some((x, y)) = self.stored(tx, ty) else { return };
        let old = self.layers[layer].cells.get(x, y);
        if old != cell {
            self.log.push(y * self.size.0 + x, (layer as u32, old));
            self.write_cell(layer, x, y, cell);
        }
    }

    /// Writes a rectangle of cells, `w` wide and given row by row, with its top-left at map
    /// coordinates `at`, without keeping them as edits: how the Tiled loader puts in a layer
    /// stored in chunks. Cells outside the map are left out.
    #[doc(hidden)]
    pub fn fill(&mut self, layer: usize, at: (i32, i32), w: u32, cells: &[u32]) {
        for (i, &cell) in cells.iter().enumerate() {
            let (dx, dy) = ((i as u32 % w) as i32, (i as u32 / w) as i32);
            let Some((x, y)) = self.stored(at.0 + dx, at.1 + dy) else { continue };
            if self.layers[layer].cells.get(x, y) != cell {
                self.write_cell(layer, x, y, cell);
            }
        }
    }

    fn write_cell(&mut self, layer: usize, x: u32, y: u32, cell: u32) {
        *self.glow.get_mut() = None;
        let l = &mut self.layers[layer];
        let c = l.cells.set(x, y, cell);
        note(&mut l.seen, &mut l.sync.get_mut().fresh, cell);
        let (x0, y0, w, _) = l.cells.rect(c);
        let (lx, ly) = (x - x0, y - y0);
        let (rx, ry) = l.reach.get();
        l.mark(c, rx + lx, ly);
        // The cell is also in the textures of the chunks its picture can reach into: right
        // of it, above it, and above and right (`upload`). Those are whole chunks.
        let cols = l.cells.cols as usize;
        let right = (lx + rx >= w && c % cols + 1 < cols).then(|| c + 1);
        let above = (ly < ry && c >= cols).then(|| c - cols);
        if let Some(r) = right {
            l.mark(r, lx + rx - w, ly);
        }
        if let Some(a) = above {
            l.mark(a, rx + lx, CHUNK + ly);
        }
        if right.is_some() && above.is_some() {
            l.mark(c + 1 - cols, lx + rx - w, CHUNK + ly);
        }
        self.walk_stale.set(self.walk_stale.get().cell(x, y));
        let was = self.solid.get(x, y);
        let now = self.solidity(x, y);
        self.solid.set(x, y, now);
        self.solid_cells = self.solid_cells + (now != 0) as usize - (was != 0) as usize;
        if now != was || now == SHAPED {
            self.sky_dirty = Some(self.sky_dirty.map_or((x, x + 1, y), |(a, b, c)| (a.min(x), b.max(x + 1), c.min(y))));
        }
    }

    /// Keeps the last `cells` cell changes so that `set_cell` can be undone with
    /// `undo_edits`. 0, the default, keeps none.
    pub fn keep_edits(&mut self, cells: usize) {
        self.log.resize(cells);
    }

    /// The present state of the map's cells, as a number to hand to `undo_edits` later.
    pub fn edit_mark(&self) -> u64 {
        self.log.mark()
    }

    /// Whether `undo_edits(mark)` would succeed.
    pub fn can_undo_edits(&self, mark: u64) -> bool {
        self.log.can_undo_to(mark)
    }

    /// Takes the cells to how they were at `mark`: back, or forward again to a mark that an
    /// earlier call went back past, as long as no cell was set in between. Returns false,
    /// changing nothing, if more cells changed since than `keep_edits` keeps.
    pub fn undo_edits(&mut self, mark: u64) -> bool {
        // The log is taken out while it runs, because putting a cell back needs the whole map.
        let mut log = std::mem::replace(&mut self.log, EditLog::new(0));
        let w = self.size.0;
        let done = log.undo_to(mark, |i, (layer, cell)| {
            let (x, y) = (i % w, i / w);
            let was = self.layers[layer as usize].cells.get(x, y);
            self.write_cell(layer as usize, x, y, cell);
            (layer, was)
        });
        self.log = log;
        done
    }

    /// Carries the edit log of the map this one replaces, with every earlier mark cut off: a
    /// rebuilt map cannot be undone to what it was before.
    #[doc(hidden)]
    pub fn inherit_log(&mut self, old: &mut Tilemap) {
        self.log = std::mem::replace(&mut old.log, EditLog::new(0));
        self.log.forget();
    }

    /// Adds every cell of every layer to a state hash: each chunk that holds tiles, by its
    /// place. A chunk emptied by `set_cell` or an undo stays allocated and is passed over, as
    /// a chunk never written is. Older builds hashed such a chunk, so their Bug
    /// Reports with one replay with a hash mismatch.
    pub fn hash_into(&self, hash: &mut StateHash) {
        self.hash_chunks(hash, |hash, k| hash.write(bytemuck::cast_slice(k)));
    }

    /// `hash_into` with each Tiled tile named by its place in the map's own tiles instead of
    /// its atlas sprite id, which depends on what the atlas held when the map was loaded: for
    /// the maps of a streamed level (SPEC 8.8), which load in an order the focus decides.
    pub fn hash_by_tile_place_into(&self, hash: &mut StateHash) {
        if self.tile_place.is_empty() {
            return self.hash_into(hash);
        }
        self.hash_chunks(hash, |hash, k| {
            for &cell in k {
                let place = (cell & 0xffff).checked_sub(1).and_then(|id| self.tile_place.get(id as usize).copied().flatten());
                hash.write(&place.map_or(cell, |p| (cell & !0xffff) | p.get()).to_le_bytes());
            }
        });
    }

    fn hash_chunks(&self, hash: &mut StateHash, mut cells: impl FnMut(&mut StateHash, &[u32])) {
        for layer in &self.layers {
            for (c, k) in layer.cells.chunks.iter().enumerate() {
                if let Some(k) = k
                    && k.iter().any(|&cell| cell != 0)
                {
                    hash.write(&(c as u32).to_le_bytes());
                    cells(hash, k);
                }
            }
        }
    }

    /// The map's objects of a class, in file order.
    pub fn objects_of_class<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a MapObject> {
        self.objects.iter().filter(move |o| o.class == class)
    }

    /// The object with Tiled's id `id`, which an `object` property refers to.
    pub fn object(&self, id: u32) -> Option<&MapObject> {
        self.objects.iter().find(|o| o.id == id && id != 0)
    }

    /// The light of every drawn `light` object in this map (SPEC 8.8).
    pub fn each_light(&self, mut f: impl FnMut(Light)) {
        for &i in &self.light_objects {
            let o = &self.objects[i as usize];
            if let Some(l) = o.light().filter(|_| o.drawn) {
                f(l);
            }
        }
    }

    /// How many cells were sent to the graphics card at the last frame, over every layer:
    /// the changed cells of chunks it already held, and the whole of each chunk that came
    /// into view for the first time.
    pub fn last_upload(&self) -> u32 {
        self.last_upload.get()
    }

    #[doc(hidden)]
    pub fn set_last_upload(&self, count: u32) {
        self.last_upload.set(count);
    }

    /// Captures this tilemap's origin, geometry, tile table, and sparse layer chunks for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self, index: usize) -> TilemapSave {
        TilemapSave {
            index,
            origin: self.origin.into(),
            size: self.size,
            tile_size: self.tile,
            start: self.start,
            tiles: self.tiles.iter().map(|s| s.0).collect(),
            layers: self
                .layers
                .iter()
                .map(|l| {
                    let mut chunks = Vec::new();
                    for c in 0..l.cells.chunk_count() {
                        if let Some(cells) = l.cells.chunk(c) {
                            chunks.push(TileChunkSave { chunk_index: c as u32, cells: cells.to_vec() });
                        }
                    }
                    TileLayerSave {
                        name: l.name.clone(),
                        visible: l.visible,
                        opacity: l.opacity,
                        parallax: l.parallax.into(),
                        offset: l.offset.into(),
                        chunks,
                    }
                })
                .collect(),
        }
    }

    /// Validates a saved tilemap payload against this loaded tilemap without mutating live state.
    #[cfg(feature = "save")]
    pub fn check_save(&self, save: &TilemapSave) -> Result<(), String> {
        if !self.is_loaded() {
            return Err(format!("world save references tilemap slot {}, which is not loaded", save.index));
        }
        if self.size != save.size {
            return Err(format!("world save tilemap {} size {:?} does not match loaded size {:?}", save.index, save.size, self.size));
        }
        if self.tile != save.tile_size {
            return Err(format!(
                "world save tilemap {} tile size {:?} does not match loaded tile size {:?}",
                save.index, save.tile_size, self.tile
            ));
        }
        if self.start != save.start {
            return Err(format!("world save tilemap {} start {:?} does not match loaded start {:?}", save.index, save.start, self.start));
        }
        if !save.tiles.is_empty() && self.tiles.len() != save.tiles.len() {
            return Err(format!(
                "world save tilemap {} has {} tiles of its own, but the loaded map has {}",
                save.index,
                save.tiles.len(),
                self.tiles.len()
            ));
        }
        if self.layers.len() != save.layers.len() {
            return Err(format!("world save tilemap {} has {} layers, expected {}", save.index, save.layers.len(), self.layers.len()));
        }
        for (layer_idx, (live_layer, saved_layer)) in self.layers.iter().zip(&save.layers).enumerate() {
            let chunk_count = live_layer.cells.chunk_count();
            let mut seen_chunks = HashSet::with_capacity(saved_layer.chunks.len());
            for chunk in &saved_layer.chunks {
                let c = chunk.chunk_index as usize;
                if c >= chunk_count {
                    return Err(format!(
                        "world save tilemap {} layer {} chunk {} is out of range (chunks: {})",
                        save.index, layer_idx, chunk.chunk_index, chunk_count
                    ));
                }
                if !seen_chunks.insert(c) {
                    return Err(format!("world save tilemap {} layer {} contains duplicate chunk {}", save.index, layer_idx, chunk.chunk_index));
                }
                let (_, _, cw, ch) = live_layer.cells.rect(c);
                let expected = (cw * ch) as usize;
                if chunk.cells.len() != expected {
                    return Err(format!(
                        "world save tilemap {} layer {} chunk {} has {} cells (expected {})",
                        save.index,
                        layer_idx,
                        chunk.chunk_index,
                        chunk.cells.len(),
                        expected
                    ));
                }
            }
        }
        Ok(())
    }

    /// Bulk-restores tilemap origin, layer metadata, and sparse chunk cells from a validated
    /// `TilemapSave` (renumbering map-owned tile sprite ids when the loading map assigned
    /// different ids), bumping `Tilemap::id` so `TilemapGpus::sync` re-uploads all GPU chunks,
    /// rebuilding solidity/glow/sky/walk invalidation, and forgetting stale pre-load edit marks.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &TilemapSave, anim_ms: u64) {
        let renumber = tile_renumbering(&save.tiles, &self.tiles);
        self.origin = save.origin.into();
        for (live, saved) in self.layers.iter_mut().zip(&save.layers) {
            live.visible = saved.visible;
            live.opacity = saved.opacity;
            live.parallax = saved.parallax.into();
            live.offset = saved.offset.into();
            let mut grid = Grid::new(self.size);
            for chunk in &saved.chunks {
                let cells = match &renumber {
                    Some(to) => renumber_tiles(&chunk.cells, to).into_boxed_slice(),
                    None => chunk.cells.clone().into_boxed_slice(),
                };
                grid.chunks[chunk.chunk_index as usize] = Some(cells);
            }
            live.cells = grid;
            let sync = live.sync.get_mut();
            sync.dirty_rects = vec![CLEAN; live.cells.chunks.len()];
            sync.dirty_chunks.clear();
            sync.fresh.clear();
            live.reach.set((0, 0));
            live.seen.clear();
            for k in live.cells.chunks.iter().flatten() {
                for &cell in k.iter() {
                    note(&mut live.seen, &mut sync.fresh, cell);
                }
            }
            live.chunks_uploaded.set(0);
            live.chunks_drawn.set(0);
        }
        self.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.anim_ms = anim_ms;
        self.log.forget();
        *self.glow.get_mut() = None;
        self.sky_dirty = Some((0, self.size.0, 0));
        self.update_solid();
    }

    /// Captures all loaded tilemaps in `maps`, preserving their slot indices.
    #[cfg(feature = "save")]
    pub fn save_all(maps: &[Tilemap]) -> Vec<TilemapSave> {
        maps.iter().enumerate().filter(|(_, m)| m.is_loaded()).map(|(index, m)| m.to_save(index)).collect()
    }

    /// Validates saved tilemaps against `maps` at their recorded slot indices without mutating live state.
    #[cfg(feature = "save")]
    pub fn check_all(maps: &[Tilemap], saves: &[TilemapSave]) -> Result<(), String> {
        let live_loaded = maps.iter().filter(|m| m.is_loaded()).count();
        if saves.len() != live_loaded {
            return Err(format!("world save has {} loaded tilemaps, but this engine has {} loaded tilemaps", saves.len(), live_loaded));
        }
        let mut seen_maps = HashSet::with_capacity(saves.len());
        for tm in saves {
            if !seen_maps.insert(tm.index) {
                return Err(format!("world save contains duplicate tilemap slot {}", tm.index));
            }
            let Some(live) = maps.get(tm.index).filter(|m| m.is_loaded()) else {
                return Err(format!("world save references tilemap slot {}, which is not loaded", tm.index));
            };
            live.check_save(tm)?;
        }
        Ok(())
    }

    /// Restores all validated tilemaps into `maps` at their recorded slot indices.
    #[cfg(feature = "save")]
    pub fn load_all(maps: &mut [Tilemap], saves: &[TilemapSave], anim_ms: u64) {
        for tm in saves {
            maps[tm.index].load_save(tm, anim_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::glow::sprite_glow;

    #[test]
    fn the_first_row_that_can_be_solid_is_the_one_every_row_tested_in_turn_finds() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as u32
        };
        for _ in 0..200 {
            let (w, h) = (1 + next(12), 1 + next(12));
            let tile = (1 + next(13), 1 + next(13));
            let origin = Vec2::new(next(400) as f32 / 8.0 - 25.0, next(400) as f32 / 8.0 - 25.0);
            let mut cell = |odds: u32| if next(odds) == 0 { encode_cell(Some(Sprite(0)), 0, true) } else { 0 };
            let base: Vec<u32> = (0..w * h).map(|_| cell(5)).collect();
            let shifted: Vec<u32> = (0..w * h).map(|_| cell(7)).collect();
            let offset = Vec2::new(next(64) as f32 / 4.0 - 8.0, next(64) as f32 / 4.0 - 8.0);
            let layers = vec![
                LayerDesc { name: "ground".into(), cells: base, ..Default::default() },
                LayerDesc { name: "shifted".into(), cells: shifted, offset, ..Default::default() },
            ];
            let mut map = Tilemap::new(origin, (w, h), tile, layers, Vec::new());
            map.set_start((next(7) as i32 - 3, next(7) as i32 - 3));
            let boxes = (0..next(3))
                .map(|_| {
                    let lo = origin + Vec2::new(next(160) as f32 / 2.0, next(160) as f32 / 2.0);
                    (lo, lo + Vec2::new(1.0 + next(40) as f32 / 4.0, 1.0 + next(40) as f32 / 4.0))
                })
                .collect();
            map.set_object_solids(boxes);
            let every_row = |p: Vec2| {
                let stored = |p: Vec2| {
                    let (tx, ty) = map.cell_of(p);
                    map.stored(tx, ty)
                };
                stored(p).is_some_and(|(x, y)| map.solid.get(x, y) != 0)
                    || map.shifted().any(|l| stored(p - l.offset).is_some_and(|(x, y)| map.cell_solidity(l.cells.get(x, y)) != 0))
                    || map.object_solid(p)
            };
            for x in origin.x as i32 - 12..origin.x as i32 + (w * tile.0) as i32 + 12 {
                let cx = x as f32 + 0.5;
                let top = origin.y as i32 - 12 + next(20) as i32;
                let rows = top..top + next(200) as i32;
                let want = rows.clone().find(|&y| every_row(Vec2::new(cx, y as f32 + 0.5)));
                assert_eq!(map.first_can_be_solid(cx, rows.clone()), want, "column {x}, rows {rows:?}, tile {tile:?}, origin {origin}, offset {offset}");
            }
        }
    }

    /// The first row that can be solid, for a map whose tiles have masks and flips on two layers
    /// of the grid and one offset: the same as testing every row's centre with `solid`.
    #[test]
    fn the_first_row_that_can_be_solid_by_shape_is_the_one_every_row_tested_in_turn_finds() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as u32
        };
        for _ in 0..200 {
            let (w, h) = (1 + next(10), 1 + next(10));
            let tile = (1 + next(13), 1 + next(13));
            let origin = Vec2::new(next(400) as f32 / 8.0 - 25.0, next(400) as f32 / 8.0 - 25.0);
            let masks = TileMasks::build(
                tile,
                (0..3).map(|sprite| {
                    let mut raw = super::super::tile_mask::RawMask::empty((1 + next(tile.0 + 3), 1 + next(tile.1 + 3)));
                    for y in 0..raw.size.1 {
                        for x in 0..raw.size.0 {
                            if next(3) == 0 {
                                raw.set(x, y);
                            }
                        }
                    }
                    (Sprite(sprite), raw)
                }),
            );
            let mut cell = |odds: u32| match next(odds) {
                0 => encode_cell(Some(Sprite(next(3) as u16)), [0, FLIP_H, FLIP_V, FLIP_D, FLIP_H | FLIP_D][next(5) as usize], true),
                _ => 0,
            };
            let layers = vec![
                LayerDesc { name: "ground".into(), cells: (0..w * h).map(|_| cell(3)).collect(), ..Default::default() },
                LayerDesc { name: "more".into(), cells: (0..w * h).map(|_| cell(4)).collect(), ..Default::default() },
                LayerDesc { name: "shifted".into(), cells: (0..w * h).map(|_| cell(4)).collect(), offset: Vec2::new(next(64) as f32 / 4.0 - 8.0, next(64) as f32 / 4.0 - 8.0), ..Default::default() },
            ];
            let mut map = Tilemap::new(origin, (w, h), tile, layers, Vec::new());
            map.set_start((next(7) as i32 - 3, next(7) as i32 - 3));
            map.set_masks(masks);
            for x in origin.x as i32 - 12..origin.x as i32 + (w * tile.0) as i32 + 12 {
                let cx = x as f32 + 0.5;
                let top = origin.y as i32 - 12 + next(20) as i32;
                let rows = top..top + next(200) as i32;
                let want = rows.clone().find(|&y| map.solid(Vec2::new(cx, y as f32 + 0.5)));
                assert_eq!(map.first_can_be_solid(cx, rows.clone()), want, "column {x}, rows {rows:?}, tile {tile:?}, origin {origin}");
            }
        }
    }

    /// A box overlaps a map exactly when one of the pixels it covers is solid.
    #[test]
    fn a_box_overlaps_a_shaped_map_exactly_when_a_pixel_it_covers_is_solid() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as u32
        };
        for _ in 0..100 {
            let (w, h) = (1 + next(6), 1 + next(6));
            let tile = (1 + next(9), 1 + next(9));
            let masks = TileMasks::build(
                tile,
                (0..2).map(|sprite| {
                    let mut raw = super::super::tile_mask::RawMask::empty(tile);
                    (0..tile.0 * tile.1).filter(|_| next(2) == 0).for_each(|i| raw.set(i % tile.0, i / tile.0));
                    (Sprite(sprite), raw)
                }),
            );
            let cells: Vec<u32> = (0..w * h).map(|_| if next(3) == 0 { 0 } else { encode_cell(Some(Sprite(next(2) as u16)), [0, FLIP_V, FLIP_D, FLIP_H | FLIP_V][next(4) as usize], true) }).collect();
            let mut map = Tilemap::new(Vec2::new(next(8) as f32, next(8) as f32), (w, h), tile, vec![LayerDesc { name: "g".into(), cells, ..Default::default() }], Vec::new());
            map.set_masks(masks);
            for _ in 0..200 {
                let min = map.origin + Vec2::new(next(w * tile.0 + 6) as f32 - 3.0, next(h * tile.1 + 6) as f32 - 3.0);
                let size = Vec2::new(1.0 + next(6) as f32, 1.0 + next(6) as f32);
                let every_pixel = (min.y as i32..(min.y + size.y).ceil() as i32).any(|y| (min.x as i32..(min.x + size.x).ceil() as i32).any(|x| map.solid(Vec2::new(x as f32 + 0.5, y as f32 + 0.5))));
                assert_eq!(map.overlaps(min, min + size), every_pixel, "box {min} {size}, tile {tile:?}");
            }
        }
    }

    #[test]
    fn a_layer_that_does_not_collide_collides_with_nothing_and_comes_back() {
        let solid = encode_cell(Some(Sprite(0)), 0, true);
        let layers = vec![LayerDesc { name: "g".into(), cells: vec![solid; 4], ..Default::default() }, LayerDesc { name: "shifted".into(), cells: vec![solid; 4], offset: Vec2::new(0.5, 0.0), ..Default::default() }];
        let mut map = Tilemap::new(Vec2::ZERO, (2, 2), (8, 8), layers, Vec::new());
        assert!(map.solid(Vec2::new(4.0, 4.0)));
        map.set_layer_collides(0, false);
        assert!(map.solid(Vec2::new(4.0, 4.0)), "the shifted layer still holds");
        map.set_layer_collides(1, false);
        assert!(!map.solid(Vec2::new(4.0, 4.0)) && !map.overlaps(Vec2::ZERO, Vec2::splat(16.0)) && !map.blocks_walk(Vec2::ZERO, Vec2::splat(16.0)));
        assert_eq!(map.first_can_be_solid(4.5, 0..16), None);
        map.set_layer_collides(0, true);
        assert!(map.solid(Vec2::new(4.0, 4.0)));
    }

    #[test]
    fn cpu_tilemap_reads_glow_and_invalidates_on_edits_without_atlas() {
        let rgba = [255u8, 128, 64, 255].repeat(8 * 8);
        let aux = [128u8, 128, 255, 0].repeat(8 * 8);
        let g = sprite_glow(8, &rgba, &aux).unwrap();
        let glowing = Sprite(1);
        let dark = Sprite(2);

        let mut cells = vec![0u32; 4 * 4];
        cells[4 + 1] = encode_cell(Some(glowing), 0, false);
        let mut map = Tilemap::new(
            Vec2::ZERO,
            (4, 4),
            (8, 8),
            vec![
                LayerDesc { name: "world".into(), layer: 10, cells, ..Default::default() },
                LayerDesc {
                    name: "bg".into(),
                    layer: 5,
                    cells: vec![encode_cell(Some(glowing), 0, false); 4 * 4],
                    parallax: Vec2::splat(0.5),
                    ..Default::default()
                },
            ],
            Vec::new(),
        );
        let lookup = |s: u32| (s == glowing.0 as u32).then_some((g, Vec2::new(8.0, 8.0)));
        let seen = |_: Vec2, _: Vec2| [1.0; 3];

        let mut sum = [0.0; 3];
        map.read_glow(1, lookup, Vec2::new(12.0, 20.0), &seen, &mut sum);
        assert!(sum[0] > 0.0, "glowing world-layer tile emits light");

        // Hiding the layer invalidates the cached glow and yields zero (parallax excluded).
        map.layers[0].visible = false;
        let mut hidden = [0.0; 3];
        map.read_glow(1, lookup, Vec2::new(12.0, 20.0), &seen, &mut hidden);
        assert_eq!(hidden, [0.0; 3]);

        // Showing again and replacing the tile with a non-glowing one clears the glow.
        map.layers[0].visible = true;
        map.set_cell(0, 1, 1, encode_cell(Some(dark), 0, false));
        let mut after_edit = [0.0; 3];
        map.read_glow(1, lookup, Vec2::new(12.0, 20.0), &seen, &mut after_edit);
        assert_eq!(after_edit, [0.0; 3]);
    }

    #[cfg(feature = "save")]
    #[test]
    fn tilemap_save_renumbers_tiles_across_mismatched_sprite_ids_and_preserves_negative_start() {
        let mut src = Tilemap::new(Vec2::new(-32.0, -16.0), (4, 4), (8, 8), vec![LayerDesc { name: "ground".into(), layer: 10, ..Default::default() }], Vec::new());
        src.start = (-2, -1);
        src.tiles = vec![Sprite(5), Sprite(6), Sprite(7)];
        // Map-owned tiles (with flip & solid flags) plus an external game sprite (Sprite(99)) that stays unmapped.
        src.set_cell(0, -2, -1, encode_cell(Some(Sprite(5)), FLIP_H | FLIP_V, true));
        src.set_cell(0, -1, 0, encode_cell(Some(Sprite(7)), FLIP_D, false));
        src.set_cell(0, 1, 2, encode_cell(Some(Sprite(99)), FLIP_H, true));

        let save = src.to_save(0);
        assert_eq!(save.start, (-2, -1));
        assert_eq!(save.tiles, vec![5, 6, 7]);

        // Destination map loaded into an engine that allocated different atlas sprite IDs.
        let mut dst = Tilemap::new(Vec2::ZERO, (4, 4), (8, 8), vec![LayerDesc { name: "ground".into(), layer: 10, ..Default::default() }], Vec::new());
        dst.start = (-2, -1);
        dst.tiles = vec![Sprite(40), Sprite(41), Sprite(42)];

        dst.check_save(&save).unwrap();
        dst.load_save(&save, 0);

        assert_eq!(dst.origin, Vec2::new(-32.0, -16.0));
        assert_eq!(dst.cell(0, -2, -1), encode_cell(Some(Sprite(40)), FLIP_H | FLIP_V, true));
        assert_eq!(dst.cell(0, -1, 0), encode_cell(Some(Sprite(42)), FLIP_D, false));
        assert_eq!(dst.cell(0, 1, 2), encode_cell(Some(Sprite(99)), FLIP_H, true));
        assert!(dst.solid_at(-2, -1));
        assert!(!dst.solid_at(-1, 0));

        // Mismatched owned-tile count or start coordinate is rejected with zero mutation.
        let before = dst.to_save(0);
        let mut wrong_tiles = save.clone();
        wrong_tiles.tiles.pop();
        assert!(dst.check_save(&wrong_tiles).is_err());

        let mut wrong_start = save.clone();
        wrong_start.start = (0, 0);
        assert!(dst.check_save(&wrong_start).is_err());
        assert_eq!(dst.to_save(0), before);
    }
}
