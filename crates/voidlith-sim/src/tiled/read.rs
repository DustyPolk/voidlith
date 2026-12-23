//! Reading a Tiled map as data (SPEC 8.8): the map, its tilesets, layers and objects, with
//! no GPU and nothing drawn. `TiledMap::read` is the one parser; the loader that puts a map
//! on the screen (`load_tiled`) is a step on top of what it returns.
//!
//! The map is read as the loader reads it: `.tmj` or `.tmx` with `.tsj` or `.tsx`
//! tilesets in any mix, groups flattened into their layers (their offset, parallax, opacity
//! and visibility passed down), templates merged into their objects, the engine's Tiled
//! project's class defaults filled in, and every property typed (`Prop`). No picture is
//! decoded: a tile's picture is where it lies (`ImageRect`), which is all a tool needs to
//! cut it out.

use super::schema::TiledSchema;
use super::xml;
use crate::world::tilemap::{MapObject, Prop};
use glam::Vec2;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The largest tile id a tileset may have: a cell holds a sprite in 16 bits.
pub(super) const MAX_TILE_ID: u32 = 0xfffe;

/// The most tiles a map may have on a side, so that a cell's place in the map fits in 32
/// bits. An infinite map's side is the span of its chunks.
pub(super) const MAX_SIDE: u32 = 65_535;

/// The most cells a layer's data may hold in a file (16,384 by 16,384), which bounds the
/// memory a file can ask for: a fixed-size map's width times height, the sum of an infinite
/// map's chunks.
pub(super) const MAX_LAYER_CELLS: u64 = 1 << 28;

/// A tile's id in the map with the flips Tiled keeps in its top bits, as a layer's cell or a
/// tile object holds it: 0 is no tile, and a tile's own id is `id() - tileset.first_gid`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Gid(pub u32);

impl Gid {
    /// The tile's id in the map, without the flips; 0 for no tile.
    pub fn id(self) -> u32 {
        self.0 & 0x0fff_ffff
    }
    /// The tile is mirrored left to right.
    pub fn flip_h(self) -> bool {
        self.0 & crate::world::tilemap::FLIP_H != 0
    }
    /// The tile is mirrored top to bottom.
    pub fn flip_v(self) -> bool {
        self.0 & crate::world::tilemap::FLIP_V != 0
    }
    /// The tile is mirrored across its diagonal (applied before the other two flips).
    pub fn flip_d(self) -> bool {
        self.0 & crate::world::tilemap::FLIP_D != 0
    }
}

/// What a group passes to the layers in it, and what a layer ends with: offsets add up,
/// parallax, opacity and tint multiply, and a layer in a hidden group is hidden.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Look {
    /// Tiled's `offsetx` and `offsety` in pixels, 0 when left out.
    pub offset: Vec2,
    /// Tiled's `parallaxx` and `parallaxy`, 1 when left out.
    pub parallax: Vec2,
    /// 0 to 1.
    pub opacity: f32,
    /// Tiled's `tintcolor` as red, green, blue and alpha from 0 to 1: white when left out.
    pub tint: [f32; 4],
    pub visible: bool,
}

/// A colour Tiled writes as `#RRGGBB` or `#AARRGGBB` (the `#` is optional), as red, green,
/// blue and alpha from 0 to 1; `None` for text that is neither.
pub fn parse_color(text: &str) -> Option<[f32; 4]> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    let [r, g, b, a] = super::schema::parse_hex_color(hex)?;
    Some([r, g, b, a].map(|c| c as f32 / 255.0))
}

impl Look {
    const PLAIN: Look = Look { offset: Vec2::ZERO, parallax: Vec2::ONE, opacity: 1.0, tint: [1.0; 4], visible: true };

    /// This look inside `layer`, a layer or a group.
    fn within(self, layer: &Value) -> Look {
        let f = |key: &str, default: f64| layer.get(key).and_then(Value::as_f64).unwrap_or(default) as f32;
        Look {
            offset: self.offset + Vec2::new(f("offsetx", 0.0), f("offsety", 0.0)),
            parallax: self.parallax * Vec2::new(f("parallaxx", 1.0), f("parallaxy", 1.0)),
            opacity: self.opacity * f("opacity", 1.0).clamp(0.0, 1.0),
            tint: layer.get("tintcolor").and_then(Value::as_str).and_then(parse_color).map_or(self.tint, |t| std::array::from_fn(|i| self.tint[i] * t[i])),
            visible: self.visible && layer.get("visible").and_then(Value::as_bool).unwrap_or(true),
        }
    }
}

/// Where a tile's picture lies: a rectangle of an image file, in pixels from the image's
/// top-left. A tile of a tileset made from one image lies in that image, in its grid; a tile
/// of an image collection lies in its own image, whole or the rectangle of it the tile names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRect {
    pub path: PathBuf,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// One frame of a tile's animation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The tile shown, by its id in the same tileset.
    pub tile: u32,
    pub ms: u32,
}

/// A tile of a tileset.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub image: ImageRect,
    /// The tile's own custom properties; those of its tileset are on `Tileset::properties`.
    pub properties: Vec<(String, Prop)>,
    /// Tiled's tile animation, empty for a tile that is not animated.
    pub animation: Vec<Frame>,
    /// The shapes of the tile's collision editor, in pixels from the tile's top-left; none
    /// for a tile with no shape that has an area.
    pub collision: Vec<TileShape>,
}

/// One shape of a tile's collision editor, in pixels from the tile's top-left, with Tiled's
/// `rotation` applied. An ellipse is a polygon of 16 sides. A polyline has a box but no
/// area, so a tile object collides by it and a tile does not. A point is no shape.
#[derive(Clone, Debug, PartialEq)]
pub enum TileShape {
    Rect { min: Vec2, max: Vec2 },
    /// `min` and `max` are the box Tiled's own shape has, which for a turned ellipse is
    /// that of its turned rectangle and not of the polygon.
    Polygon { points: Vec<Vec2>, min: Vec2, max: Vec2 },
    Line { min: Vec2, max: Vec2 },
}

impl TileShape {
    /// The box round the shape: min and max.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        match self {
            TileShape::Rect { min, max } | TileShape::Polygon { min, max, .. } | TileShape::Line { min, max } => (*min, *max),
        }
    }
}

/// A tileset, embedded in the map or read from its own file.
#[derive(Clone, Debug, PartialEq)]
pub struct Tileset {
    /// The gid of tile 0 (Tiled's `firstgid`): tile `id` of this tileset is `first_gid + id`.
    pub first_gid: u32,
    /// An external tileset's file, as `canonicalize` gives it; `None` for an embedded one.
    pub source: Option<PathBuf>,
    /// The folder the tileset's files are relative to: that of its file, or of the map.
    pub dir: PathBuf,
    /// The one image the tileset is cut from; `None` for an image collection, whose tiles
    /// each have an image of their own.
    pub image: Option<PathBuf>,
    pub properties: Vec<(String, Prop)>,
    /// Each tile by its id, up to one past the largest. `None` for an id an image collection
    /// has no tile for, as after a tile is deleted in Tiled.
    pub tiles: Vec<Option<Tile>>,
}

impl Tileset {
    /// Reads a standalone `.tsj` or `.tsx` tileset file and checks its image headers.
    /// `first_gid` is `0` because the tileset is not bound to a map.
    pub fn read(path: impl AsRef<Path>) -> Result<Tileset, String> {
        let path = path.as_ref();
        let data = read_doc(path)?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let schema = TiledSchema::for_dir(&dir)?;
        let source = Some(crate::files::canonical(path));
        let mut files = vec![path.to_path_buf()];
        parse_tileset_value(0, &data, dir, source, &schema, &mut files).map_err(|m| format!("{}: {m}", path.display()))
    }

    /// Reads the tileset file at `path` as `read` does, using `text` as its contents, so a
    /// tileset can be validated before writing it to disk. Referenced images are read from
    /// disk relative to `path`'s folder.
    pub fn parse(path: impl AsRef<Path>, text: &str) -> Result<Tileset, String> {
        let path = path.as_ref();
        let data = parse_doc(path, text)?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let schema = TiledSchema::for_dir(&dir)?;
        let source = Some(crate::files::canonical(path));
        let mut files = vec![path.to_path_buf()];
        parse_tileset_value(0, &data, dir, source, &schema, &mut files).map_err(|m| format!("{}: {m}", path.display()))
    }

    /// The tile with `id` in this tileset.
    pub fn tile(&self, id: u32) -> Option<&Tile> {
        self.tiles.get(id as usize)?.as_ref()
    }
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

impl Tile {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// A rectangle of a tile layer's cells, row by row: the whole of a fixed-size map's layer, or
/// one chunk of an infinite map's.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    /// Its top-left cell, in map coordinates.
    pub at: (i32, i32),
    pub size: (u32, u32),
    pub gids: Vec<Gid>,
}

/// A tile layer.
#[derive(Clone, Debug, PartialEq)]
pub struct TileLayer {
    pub name: String,
    /// Its place among the map's tile and object layers, in file order and through groups,
    /// which sets its depth when it has no `layer` property.
    pub slot: usize,
    pub properties: Vec<(String, Prop)>,
    /// Its own offset, parallax, opacity and visibility combined with those of its groups.
    pub look: Look,
    /// One for a fixed-size map, covering it; any number for an infinite map.
    pub chunks: Vec<Chunk>,
}

impl TileLayer {
    /// The cell at map coordinates (`col`, `row`); no tile outside the layer's chunks.
    pub fn cell(&self, col: i32, row: i32) -> Gid {
        for c in &self.chunks {
            let (dx, dy) = (col as i64 - c.at.0 as i64, row as i64 - c.at.1 as i64);
            if dx >= 0 && dy >= 0 && dx < c.size.0 as i64 && dy < c.size.1 as i64 {
                return c.gids[(dy as u64 * c.size.0 as u64 + dx as u64) as usize];
            }
        }
        Gid(0)
    }
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// An image layer: one picture, drawn at the layer's offset, once or repeated along either
/// axis, with the look the layer and its groups give it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageLayer {
    pub name: String,
    /// As `TileLayer::slot`.
    pub slot: usize,
    pub properties: Vec<(String, Prop)>,
    pub look: Look,
    /// The picture's file, from the map's folder.
    pub image: PathBuf,
    /// Tiled's `repeatx` and `repeaty`.
    pub repeat: (bool, bool),
    /// Tiled's `transparentcolor`: the picture's pixels of exactly this colour are clear.
    pub transparent: Option<[u8; 3]>,
}

impl ImageLayer {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// An object layer: whether Tiled draws its objects by their bottom edge (`draworder`
/// `topdown`, the default) rather than in file order (`index`), and its place and look.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectLayer {
    pub name: String,
    /// As `TileLayer::slot`.
    pub slot: usize,
    pub properties: Vec<(String, Prop)>,
    pub look: Look,
    pub topdown: bool,
}

impl ObjectLayer {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// An object of an object layer, with its template merged in and its class's defaults from
/// the engine's Tiled project filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct TiledObject {
    /// Tiled's id, unique in the map, which `Prop::Object` refers to.
    pub id: u32,
    pub name: String,
    /// Tiled's "class" (called "type" in older files).
    pub class: String,
    /// The object's top-left corner in map pixels, the offsets of its layer and groups added,
    /// before `rotation` turns it. Tiled places a tile object by its bottom-left corner; this
    /// is its top-left, as for any other object.
    pub pos: Vec2,
    pub size: Vec2,
    /// Degrees clockwise.
    pub rotation: f32,
    pub visible: bool,
    /// The tile a tile object shows, with its flips; `Gid(0)` for an object that is not one.
    pub gid: Gid,
    pub properties: Vec<(String, Prop)>,
    /// Its object layer, an index into `TiledMap::object_layers`.
    pub layer: usize,
    /// The points of a polyline or polygon in map pixels, the object's position, rotation and
    /// the offsets of its layer and groups applied. Empty for any other object.
    pub points: Vec<Vec2>,
    /// A polygon: its last point joins its first.
    pub closed: bool,
}

impl TiledObject {
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// A Tiled map read as data (`TiledMap::read`).
#[derive(Clone, Debug, PartialEq)]
pub struct TiledMap {
    pub path: PathBuf,
    /// The map coordinates of its top-left cell: (0, 0), or for an infinite map the corner of
    /// its chunks, which can be negative.
    pub start: (i32, i32),
    /// In cells.
    pub size: (u32, u32),
    /// A cell's size in pixels.
    pub tile: (u32, u32),
    pub properties: Vec<(String, Prop)>,
    /// In first-gid order.
    pub tilesets: Vec<Tileset>,
    /// The tile layers, in file order.
    pub layers: Vec<TileLayer>,
    pub image_layers: Vec<ImageLayer>,
    pub object_layers: Vec<ObjectLayer>,
    /// In the order the map lists them, through groups.
    pub objects: Vec<TiledObject>,
    /// Every file the map was read from: the map, external tilesets, templates and tileset
    /// images.
    pub files: Vec<PathBuf>,
}

impl TiledMap {
    /// Reads a `.tmj` or `.tmx` map and everything it refers to. An error names the file it
    /// is about. Touches no GPU state and decodes no picture. A layer of any size reads, up
    /// to 65,535 tiles on a side and 2^28 cells of data.
    pub fn read(path: impl AsRef<Path>) -> Result<TiledMap, String> {
        let path = path.as_ref();
        let dir = path.parent().unwrap_or(Path::new("."));
        let (schema, project_file) = TiledSchema::load_for_dir(dir)?;
        read_map(path, read_doc(path)?, &schema, project_file)
    }

    /// Reads the map file at `path` as `read` does, but with `text` as its text, as if the file
    /// held it: so that a text can be checked to load before it is written. What it refers to
    /// is read from disk, from the folder of `path`.
    pub fn parse(path: impl AsRef<Path>, text: &str) -> Result<TiledMap, String> {
        let path = path.as_ref();
        let dir = path.parent().unwrap_or(Path::new("."));
        let (schema, project_file) = TiledSchema::load_for_dir(dir)?;
        read_map(path, parse_doc(path, text)?, &schema, project_file)
    }

    /// Like [`parse`](Self::parse), using an explicit [`TiledSchema`] without searching the
    /// filesystem for a `.tiled-project` file.
    pub fn parse_with_schema(path: impl AsRef<Path>, text: &str, schema: &TiledSchema) -> Result<TiledMap, String> {
        let path = path.as_ref();
        read_map(path, parse_doc(path, text)?, schema, None)
    }

    /// The map's size in pixels.
    pub fn pixel_size(&self) -> (u32, u32) {
        (self.size.0 * self.tile.0, self.size.1 * self.tile.1)
    }

    /// The tile layer called `name`.
    pub fn layer(&self, name: &str) -> Option<&TileLayer> {
        self.layers.iter().find(|l| l.name == name)
    }

    /// The tileset a gid belongs to, and the tile in it.
    pub fn tile(&self, gid: Gid) -> Option<(&Tileset, &Tile)> {
        let id = gid.id();
        let ts = self.tilesets.iter().rev().find(|t| id >= t.first_gid && ((id - t.first_gid) as usize) < t.tiles.len())?;
        Some((ts, ts.tile(id - ts.first_gid)?))
    }

    /// Every layer cell whose gid no tileset of the map holds, as (layer name, (col, row),
    /// gid), in layer order. The engine draws such a cell as a missing sprite.
    pub fn unknown_tiles(&self) -> impl Iterator<Item = (&str, (i32, i32), Gid)> + '_ {
        self.layers.iter().flat_map(move |layer| {
            layer.chunks.iter().flat_map(move |c| {
                c.gids.iter().enumerate().filter(|&(_, &gid)| gid.id() != 0 && self.tile(gid).is_none()).map(move |(i, &gid)| {
                    let (dx, dy) = ((i % c.size.0 as usize) as i32, (i / c.size.0 as usize) as i32);
                    (layer.name.as_str(), (c.at.0 + dx, c.at.1 + dy), gid)
                })
            })
        })
    }

    /// The gids the map's tilesets hold, such as `1..=16, 17..=20`, for messages.
    pub fn tile_gids(&self) -> String {
        let ranges: Vec<String> = self
            .tilesets
            .iter()
            .filter(|t| !t.tiles.is_empty())
            .map(|t| format!("{}..={}", t.first_gid, t.first_gid as usize + t.tiles.len() - 1))
            .collect();
        if ranges.is_empty() { "none: the map has no tiles".into() } else { ranges.join(", ") }
    }

    /// The objects called `name`, in the order the map lists them.
    pub fn objects_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a TiledObject> + 'a {
        self.objects.iter().filter(move |o| o.name == name)
    }

    pub fn prop(&self, name: &str) -> Option<&Prop> {
        property(&self.properties, name)
    }
}

/// The property called `name` in a list of properties.
pub fn property<'a>(list: &'a [(String, Prop)], name: &str) -> Option<&'a Prop> {
    list.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn num(v: &Value, key: &str) -> u32 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0) as u32
}

/// Reads a map, tileset or template file, JSON or XML by its extension, as Tiled's JSON.
pub(super) fn read_doc(path: &Path) -> Result<Value, String> {
    let text = crate::files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_doc(path, &text)
}

/// The text `text` of the file at `path` as Tiled's JSON, read as JSON or XML by the extension.
fn parse_doc(path: &Path, text: &str) -> Result<Value, String> {
    let xml = path.extension().is_some_and(|e| ["tmx", "tsx", "tx"].iter().any(|x| e.eq_ignore_ascii_case(x)));
    if xml { xml::to_json(text) } else { serde_json::from_str(text).map_err(|e| e.to_string()) }.map_err(|e| format!("{}: {e}", path.display()))
}

/// Standard base64, padded or not; whitespace, which Tiled puts round it in XML, is skipped.
fn base64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("the layer data has '{}', which is not base64", c as char)),
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// A tile layer's gids, `count` of them, from `data`, the layer's or one of its chunks', in
/// any of Tiled's layer formats: an array (CSV), or base64 text, plain or compressed with
/// zlib, gzip or zstd, of little-endian 32-bit gids, as the layer's `encoding` and
/// `compression` say. A stream is read no further than the map needs, so a file cannot make
/// it inflate without end.
fn layer_gids(layer: &Value, data: Option<&Value>, count: usize) -> Result<Vec<Gid>, String> {
    let text = match data {
        Some(Value::Array(a)) => {
            if a.len() != count {
                return Err(format!("has {} tiles, expected {count}", a.len()));
            }
            return Ok(a.iter().map(|v| Gid(v.as_u64().unwrap_or(0) as u32)).collect());
        }
        Some(Value::String(s)) => s,
        _ => return Err("has no tile data".into()),
    };
    match layer.get("encoding").and_then(Value::as_str) {
        Some("base64") => {}
        other => return Err(format!("has tile data in the encoding {other:?}; Tiled's are csv and base64")),
    }
    let bytes = base64(text)?;
    let want = count * 4;
    let mut raw = Vec::with_capacity(want);
    let limit = want as u64 + 1;
    let compression = layer.get("compression").and_then(Value::as_str).unwrap_or("");
    let read = match compression {
        "" => {
            raw = bytes;
            Ok(0)
        }
        "zlib" => flate2::read::ZlibDecoder::new(&bytes[..]).take(limit).read_to_end(&mut raw),
        "gzip" => flate2::read::GzDecoder::new(&bytes[..]).take(limit).read_to_end(&mut raw),
        "zstd" => match ruzstd::decoding::StreamingDecoder::new(&bytes[..]) {
            Ok(d) => d.take(limit).read_to_end(&mut raw),
            Err(e) => return Err(format!("has zstd data that does not decode: {e}")),
        },
        other => return Err(format!("is compressed with {other}, which Tiled does not write")),
    };
    read.map_err(|e| format!("has {compression} data that does not decode: {e}"))?;
    if raw.len() != want {
        return Err(format!("has {} bytes of tile data, expected {want} for {count} tiles", raw.len()));
    }
    Ok(raw.as_chunks::<4>().0.iter().map(|b| Gid(u32::from_le_bytes(*b))).collect())
}

/// An image's size in pixels, from its PNG header.
fn png_size(path: &Path) -> Result<(u32, u32), String> {
    let mut head = [0u8; 24];
    let mut file = crate::files::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    file.read_exact(&mut head).map_err(|e| format!("{}: {e}", path.display()))?;
    if head[..8] != [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] || &head[12..16] != b"IHDR" {
        return Err(format!("{}: not a PNG image", path.display()));
    }
    Ok((u32::from_be_bytes([head[16], head[17], head[18], head[19]]), u32::from_be_bytes([head[20], head[21], head[22], head[23]])))
}

/// The tiles of a tileset made from one image, in rows.
fn grid_tiles(data: &Value, image_name: &str, image: &Path) -> Result<Vec<Option<Tile>>, String> {
    let (iw, ih) = png_size(image)?;
    let (tw, th) = (num(data, "tilewidth"), num(data, "tileheight"));
    let (margin, spacing) = (num(data, "margin"), num(data, "spacing"));
    if tw == 0 || th == 0 {
        return Err("tileset has a zero tile size".into());
    }
    // How many tiles fit across or down the image, in u64 so that no number in the file can overflow.
    let fit = |image: u32, tile: u32| (image as u64 + spacing as u64).saturating_sub(2 * margin as u64) / (tile as u64 + spacing as u64);
    let (across, down) = (fit(iw, tw), fit(ih, th));
    if across == 0 || down == 0 {
        return Err(format!("the tileset image {image_name} is smaller than one tile"));
    }
    let columns = match num(data, "columns") {
        0 => across as u32,
        c => c,
    };
    let count = match num(data, "tilecount") {
        0 => columns as u64 * down,
        c => c as u64,
    };
    if count > across * down {
        return Err(format!("tilecount {count} is more than the {} tiles the image {image_name} holds", across * down));
    }
    if count > MAX_TILE_ID as u64 + 1 {
        return Err(format!("tilecount {count} is more than this engine's {}", MAX_TILE_ID + 1));
    }
    (0..count as u32)
        .map(|i| {
            let (x, y) = (margin + (i % columns) * (tw + spacing), margin + (i / columns) * (th + spacing));
            if x + tw > iw || y + th > ih {
                return Err(format!("tile {i} lies outside the tileset image {image_name}"));
            }
            Ok(Some(Tile::new(ImageRect { path: image.to_path_buf(), x, y, w: tw, h: th })))
        })
        .collect()
}

/// The tiles of an image collection: each tile its own image, or the rectangle of it that
/// its `x`, `y`, `width` and `height` give (Tiled 1.9 on), of any size.
fn collection_tiles(data: &Value, dir: &Path, files: &mut Vec<PathBuf>) -> Result<Vec<Option<Tile>>, String> {
    let mut tiles: Vec<Option<Tile>> = Vec::new();
    for t in data.get("tiles").and_then(Value::as_array).into_iter().flatten() {
        let Some(image) = t.get("image").and_then(Value::as_str) else { continue };
        let id = num(t, "id");
        if id > MAX_TILE_ID {
            return Err(format!("tile id {id} is more than this engine's {MAX_TILE_ID}"));
        }
        let path = dir.join(image);
        files.push(path.clone());
        let (iw, ih) = png_size(&path)?;
        let (x, y) = (num(t, "x"), num(t, "y"));
        let w = match num(t, "width") {
            0 => iw.saturating_sub(x),
            w => w,
        };
        let h = match num(t, "height") {
            0 => ih.saturating_sub(y),
            h => h,
        };
        if w == 0 || h == 0 || x as u64 + w as u64 > iw as u64 || y as u64 + h as u64 > ih as u64 {
            return Err(format!("tile {id}'s rectangle lies outside its image {image}"));
        }
        if tiles.len() <= id as usize {
            tiles.resize_with(id as usize + 1, || None);
        }
        tiles[id as usize] = Some(Tile::new(ImageRect { path, x, y, w, h }));
    }
    Ok(tiles)
}

impl Tile {
    fn new(image: ImageRect) -> Tile {
        Tile { image, properties: Vec::new(), animation: Vec::new(), collision: Vec::new() }
    }
}

fn read_tileset(entry: &Value, map_dir: &Path, schema: &TiledSchema, files: &mut Vec<PathBuf>) -> Result<Tileset, String> {
    let first_gid = num(entry, "firstgid");
    // An external tileset is referenced by file; an embedded one is the entry itself.
    let (data, dir, source) = match entry.get("source").and_then(Value::as_str) {
        Some(src) => {
            let path = map_dir.join(src);
            let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            files.push(path.clone());
            (read_doc(&path)?, dir, Some(crate::files::canonical(&path)))
        }
        None => (entry.clone(), map_dir.to_path_buf(), None),
    };
    parse_tileset_value(first_gid, &data, dir, source, schema, files)
}

fn parse_tileset_value(first_gid: u32, data: &Value, dir: PathBuf, source: Option<PathBuf>, schema: &TiledSchema, files: &mut Vec<PathBuf>) -> Result<Tileset, String> {
    let (image, mut tiles) = match data.get("image").and_then(Value::as_str) {
        Some(name) => {
            let image = dir.join(name);
            files.push(image.clone());
            let tiles = grid_tiles(data, name, &image)?;
            (Some(image), tiles)
        }
        None => (None, collection_tiles(data, &dir, files)?),
    };
    let count = tiles.len() as u32;
    if first_gid.checked_add(count).is_none_or(|end| end > 0x0fff_ffff) {
        return Err(format!("firstgid {first_gid} is too large"));
    }
    let missing = |tiles: &[Option<Tile>], i: u32| tiles.get(i as usize).is_none_or(Option::is_none);
    for t in data.get("tiles").and_then(Value::as_array).into_iter().flatten() {
        let id = num(t, "id");
        // A tile animation: its frames by tile id, each with a duration in ms.
        let frames: Vec<Frame> = t.get("animation").and_then(Value::as_array).into_iter().flatten().map(|f| Frame { tile: num(f, "tileid"), ms: num(f, "duration") }).collect();
        if let Some(bad) = frames.iter().find(|f| missing(&tiles, f.tile)) {
            return Err(format!("tile {id} is animated with tile {}, which the tileset does not have", bad.tile));
        }
        if let Some(Some(tile)) = tiles.get_mut(id as usize) {
            tile.properties = schema.decode_props(t, &dir);
            tile.animation = frames;
            tile.collision = t.get("objectgroup").and_then(|g| g.get("objects")).and_then(Value::as_array).into_iter().flatten().filter_map(tile_shape).collect();
        }
    }
    Ok(Tileset { first_gid, source, properties: schema.decode_props(data, &dir), dir, image, tiles })
}

/// One of a tile's collision shapes, in pixels from the tile's top-left: a rectangle, an
/// ellipse, a polygon or a polyline, turned by its `rotation` about its `x` and `y` as Tiled
/// turns it. A point, or a shape with no area in its box, is no shape.
pub(super) fn tile_shape(o: &Value) -> Option<TileShape> {
    let f = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let at = Vec2::new(f(o, "x"), f(o, "y"));
    if o.get("point").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let turned = MapObject { rotation: f(o, "rotation"), ..Default::default() };
    let place = |points: Vec<Vec2>| -> Vec<Vec2> { points.into_iter().map(|p| at + turned.turn(p)).collect() };
    let bounds = |points: &[Vec2]| points.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let listed = |key: &str| o.get(key).and_then(Value::as_array).map(|list| place(list.iter().map(|p| Vec2::new(f(p, "x"), f(p, "y"))).collect()));
    let (w, h) = (f(o, "width"), f(o, "height"));
    let corners = place(vec![Vec2::ZERO, Vec2::new(w, 0.0), Vec2::new(0.0, h), Vec2::new(w, h)]);
    let (points, (min, max)) = if let Some(points) = listed("polyline") {
        let (min, max) = bounds(&points);
        return (max.x > min.x && max.y > min.y).then_some(TileShape::Line { min, max });
    } else if let Some(points) = listed("polygon") {
        let b = bounds(&points);
        (points, b)
    } else if o.get("ellipse").and_then(Value::as_bool) == Some(true) {
        let (centre, radius) = (Vec2::new(w, h) * 0.5, Vec2::new(w, h) * 0.5);
        let sides = (0..ELLIPSE_SIDES).map(|k| centre + radius * Vec2::from_angle(std::f32::consts::TAU * k as f32 / ELLIPSE_SIDES as f32)).collect();
        (place(sides), bounds(&corners))
    } else if turned.rotation.rem_euclid(360.0) == 0.0 {
        return (w > 0.0 && h > 0.0).then_some(TileShape::Rect { min: at, max: at + Vec2::new(w, h) });
    } else {
        (place(vec![Vec2::ZERO, Vec2::new(w, 0.0), Vec2::new(w, h), Vec2::new(0.0, h)]), bounds(&corners))
    };
    (max.x > min.x && max.y > min.y).then_some(TileShape::Polygon { points, min, max })
}

/// Tiled saves `polyline` and `polygon` points relative to the object's position, turned by
/// its `rotation` about it.
fn shape_points(o: &Value, at: Vec2, rotation: f32) -> (Vec<Vec2>, bool) {
    let (list, closed) = match (o.get("polyline"), o.get("polygon")) {
        (Some(line), _) => (line, false),
        (None, Some(polygon)) => (polygon, true),
        (None, None) => return (Vec::new(), false),
    };
    let (sin, cos) = rotation.to_radians().sin_cos();
    let num_of = |p: &Value, k: &str| p.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    let points = list.as_array().into_iter().flatten().map(|p| {
        let (x, y) = (num_of(p, "x"), num_of(p, "y"));
        at + if rotation == 0.0 { Vec2::new(x, y) } else { Vec2::new(x * cos - y * sin, x * sin + y * cos) }
    });
    (points.collect(), closed)
}

/// How many sides the polygon has that stands for an ellipse of a tile's collision editor.
const ELLIPSE_SIDES: u32 = 16;

/// Reads a map's layers, through its groups, and its objects, through their templates.
struct Layers<'a> {
    dir: &'a Path,
    schema: &'a TiledSchema,
    /// The map's size in tiles, for a map that is not infinite; `None` for an infinite one,
    /// whose layers are stored in chunks.
    fixed: Option<(u32, u32)>,
    tilesets: &'a [Tileset],
    files: &'a mut Vec<PathBuf>,
    /// Every template read so far, by its file.
    templates: HashMap<PathBuf, Value>,
    layers: Vec<TileLayer>,
    image_layers: Vec<ImageLayer>,
    objects: Vec<TiledObject>,
    object_layers: Vec<ObjectLayer>,
    /// How many tile and object layers have been read: the next one's place.
    slots: usize,
}

impl Layers<'_> {
    /// The layers of a map or of a group, in file order; `up` is what the groups round them
    /// pass on.
    fn read(&mut self, list: &Value, up: Look, path: &Path) -> Result<(), String> {
        for layer in list.as_array().into_iter().flatten() {
            let name = layer.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let look = up.within(layer);
            let properties = self.schema.decode_props(layer, self.dir);
            match layer.get("type").and_then(Value::as_str) {
                Some("tilelayer") => {
                    let chunks = self.chunks(layer).map_err(|e| format!("layer '{name}' {e}"))?;
                    self.layers.push(TileLayer { name, slot: self.slots, properties, look, chunks });
                    self.slots += 1;
                }
                Some("objectgroup") => {
                    let index = self.object_layers.len();
                    let topdown = layer.get("draworder").and_then(Value::as_str) != Some("index");
                    self.object_layers.push(ObjectLayer { name: name.clone(), slot: self.slots, properties, look, topdown });
                    self.slots += 1;
                    for o in layer.get("objects").and_then(Value::as_array).into_iter().flatten() {
                        let o = self.templated(o).map_err(|e| format!("layer '{name}': {e}"))?;
                        let f = |k: &str| o.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        let class = o.get("class").or_else(|| o.get("type")).and_then(Value::as_str).unwrap_or("");
                        let gid = Gid(o.get("gid").and_then(Value::as_u64).unwrap_or(0) as u32);
                        let size = Vec2::new(f("width"), f("height"));
                        let mut pos = Vec2::new(f("x"), f("y")) + look.offset;
                        // A tile object's position is its bottom-left corner.
                        if gid.id() != 0 {
                            pos.y -= size.y;
                        }
                        let mut properties = self.schema.decode_props(&o, self.dir);
                        self.schema.fill_defaults(class, &mut properties, self.dir);
                        let (points, closed) = shape_points(&o, pos, f("rotation"));
                        self.objects.push(TiledObject {
                            id: num(&o, "id"),
                            name: o.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                            class: class.to_string(),
                            pos,
                            size,
                            rotation: f("rotation"),
                            visible: o.get("visible").and_then(Value::as_bool).unwrap_or(true),
                            gid,
                            properties,
                            layer: index,
                            points,
                            closed,
                        });
                    }
                }
                Some("imagelayer") => {
                    let flag = |k: &str| layer.get(k).and_then(Value::as_bool).unwrap_or(false);
                    let transparent = layer.get("transparentcolor").and_then(Value::as_str).and_then(parse_color).map(|c| [c[0], c[1], c[2]].map(|v| (v * 255.0).round() as u8));
                    if let Some(image) = layer.get("image").and_then(Value::as_str).filter(|i| !i.is_empty()) {
                        let image = self.dir.join(image);
                        self.files.push(image.clone());
                        self.image_layers.push(ImageLayer { name, slot: self.slots, properties, look, image, repeat: (flag("repeatx"), flag("repeaty")), transparent });
                    }
                    self.slots += 1;
                }
                Some("group") => self.read(layer.get("layers").unwrap_or(&Value::Null), look, path)?,
                other => eprintln!("voidlith: {}: skipping layer '{name}' of unsupported type {other:?}", path.display()),
            }
        }
        Ok(())
    }

    /// A tile layer's gids: the whole map's for a map that is not infinite, and each of its
    /// chunks' for an infinite one.
    fn chunks(&self, layer: &Value) -> Result<Vec<Chunk>, String> {
        if let Some((w, h)) = self.fixed {
            return Ok(vec![Chunk { at: (0, 0), size: (w, h), gids: layer_gids(layer, layer.get("data"), (w * h) as usize)? }]);
        }
        let mut cells = 0;
        let mut out = Vec::new();
        for c in layer.get("chunks").and_then(Value::as_array).into_iter().flatten() {
            let coord = |k: &str| c.get(k).and_then(Value::as_i64).unwrap_or(0).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
            let (at, size) = ((coord("x"), coord("y")), (num(c, "width"), num(c, "height")));
            if size.0 == 0 || size.1 == 0 {
                return Err(format!("has a chunk at {at:?} with no size"));
            }
            cells += size.0 as u64 * size.1 as u64;
            if cells > MAX_LAYER_CELLS {
                return Err(format!("has more than this engine's {MAX_LAYER_CELLS} cells in its chunks"));
            }
            let gids = layer_gids(layer, c.get("data"), (size.0 * size.1) as usize).map_err(|e| format!("chunk at {at:?} {e}"))?;
            out.push(Chunk { at, size, gids });
        }
        Ok(out)
    }

    /// An object with its template's members under its own: what the object sets wins, and
    /// properties are merged by name. A template's tile object counts its `gid` in the
    /// template's tileset, which is turned into the map's gid for the same tileset.
    fn templated(&mut self, o: &Value) -> Result<Value, String> {
        let Some(file) = o.get("template").and_then(Value::as_str) else { return Ok(o.clone()) };
        let path = self.dir.join(file);
        if !self.templates.contains_key(&path) {
            self.files.push(path.clone());
            let doc = read_doc(&path)?;
            self.templates.insert(path.clone(), doc);
        }
        let template = &self.templates[&path];
        let mut out: Map<String, Value> = template.get("object").and_then(Value::as_object).cloned().unwrap_or_default();
        let own = o.as_object().cloned().unwrap_or_default();
        if !own.contains_key("gid")
            && let Some(gid) = out.get("gid").and_then(Value::as_u64)
        {
            let tileset = template.get("tileset").ok_or_else(|| format!("the template {file} has a tile and no tileset"))?;
            let src = tileset.get("source").and_then(Value::as_str).ok_or_else(|| format!("the template {file}'s tileset is not a file"))?;
            let src = path.parent().unwrap_or(Path::new(".")).join(src);
            let src = crate::files::canonical(&src);
            let ts = self.tilesets.iter().find(|t| t.source.as_ref() == Some(&src)).ok_or_else(|| format!("the template {file}'s tileset {} is not one of the map's", src.display()))?;
            let (raw, flips) = (gid as u32 & 0x0fff_ffff, gid as u32 & !0x0fff_ffff);
            let local = raw.checked_sub(num(tileset, "firstgid")).ok_or_else(|| format!("the template {file}'s gid {raw} is below its tileset's first"))?;
            out.insert("gid".into(), (ts.first_gid.saturating_add(local) | flips).into());
        }
        for (k, v) in own {
            match k.as_str() {
                "template" => {}
                "properties" => {
                    let mut list: Vec<Value> = out.get("properties").and_then(Value::as_array).cloned().unwrap_or_default();
                    for p in v.as_array().into_iter().flatten() {
                        let name = p.get("name");
                        list.retain(|q| q.get("name") != name);
                        list.push(p.clone());
                    }
                    out.insert(k, Value::Array(list));
                }
                _ => {
                    out.insert(k, v);
                }
            }
        }
        Ok(Value::Object(out))
    }
}

fn read_map(path: &Path, map: Value, schema: &TiledSchema, project_file: Option<PathBuf>) -> Result<TiledMap, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    let infinite = map.get("infinite").and_then(Value::as_bool) == Some(true);
    if map.get("orientation").and_then(Value::as_str).is_some_and(|o| o != "orthogonal") {
        return Err(err("only orthogonal maps are supported".into()));
    }
    let (w, h) = (num(&map, "width"), num(&map, "height"));
    let (tw, th) = (num(&map, "tilewidth"), num(&map, "tileheight"));
    if (!infinite && (w == 0 || h == 0)) || tw == 0 || th == 0 {
        return Err(err("map has a zero size".into()));
    }
    if !infinite && (w > MAX_SIDE || h > MAX_SIDE || w as u64 * h as u64 > MAX_LAYER_CELLS) {
        return Err(err(format!("the map is {w}x{h} tiles; this engine takes at most {MAX_SIDE} on a side and {MAX_LAYER_CELLS} in all")));
    }
    let dir = path.parent().unwrap_or(Path::new("."));

    let mut files = vec![path.to_path_buf()];
    if let Some(proj) = project_file {
        files.push(proj);
    }
    let mut tilesets = Vec::new();
    for entry in map.get("tilesets").and_then(Value::as_array).into_iter().flatten() {
        tilesets.push(read_tileset(entry, dir, schema, &mut files).map_err(err)?);
    }
    tilesets.sort_by_key(|t| t.first_gid);

    let fixed = (!infinite).then_some((w, h));
    let mut read = Layers { dir, schema, fixed, tilesets: &tilesets, files: &mut files, templates: HashMap::new(), layers: Vec::new(), image_layers: Vec::new(), objects: Vec::new(), object_layers: Vec::new(), slots: 0 };
    read.read(map.get("layers").unwrap_or(&Value::Null), Look::PLAIN, path).map_err(err)?;
    let (layers, image_layers, objects, object_layers) = (read.layers, read.image_layers, read.objects, read.object_layers);
    // An infinite map spans the chunks of all its layers; one with no tiles is one empty cell.
    let (start, size) = match fixed {
        Some(size) => ((0, 0), size),
        None => {
            let corners = layers.iter().flat_map(|l| &l.chunks).map(|c| (c.at.0 as i64, c.at.1 as i64, c.at.0 as i64 + c.size.0 as i64, c.at.1 as i64 + c.size.1 as i64));
            let (x0, y0, x1, y1) = corners.reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))).unwrap_or((0, 0, 1, 1));
            let (w, h) = (x1 - x0, y1 - y0);
            if w > MAX_SIDE as i64 || h > MAX_SIDE as i64 {
                return Err(err(format!("the map's chunks span {w}x{h} tiles; this engine takes at most {MAX_SIDE} on a side")));
            }
            ((x0 as i32, y0 as i32), (w as u32, h as u32))
        }
    };
    Ok(TiledMap { path: path.to_path_buf(), start, size, tile: (tw, th), properties: schema.decode_props(&map, dir), tilesets, layers, image_layers, object_layers, objects, files })
}
