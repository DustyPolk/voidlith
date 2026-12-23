//! Pure-CPU builders for standard Tiled JSON files (`.tsj`, `.tmj`, `.world`, SPEC 8.8, ADR-0006).
//!
//! Every builder produces standard Tiled JSON and validates against the engine's own Tiled parser
//! (`Tileset::parse`, `TiledMap::parse`, `TiledWorld::parse`) before touching disk so refusals
//! leave existing files untouched.

use super::read::{Frame, Gid, MAX_LAYER_CELLS, MAX_SIDE, MAX_TILE_ID, TiledMap, Tileset};
use super::schema::{TiledSchema, json_number};
use super::world::TiledWorld;
use crate::assets::decode::Normals;
use crate::world::tilemap::Prop;
use glam::Vec2;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const TILED_VERSION: &str = "1.12.2";
const TILED_JSON_VERSION: &str = "1.10";

/// Inserts or replaces a `(name, Prop)` entry in `props`, preserving insertion order.
pub(super) fn upsert_prop(props: &mut Vec<(String, Prop)>, name: String, value: Prop) {
    if let Some(existing) = props.iter_mut().find(|(k, _)| k == &name) {
        existing.1 = value;
    } else {
        props.push((name, value));
    }
}

/// Checks that a path does not use an XML Tiled extension when writing JSON.
pub(super) fn reject_xml_extension(path: &Path, expected_ext: &str) -> Result<(), String> {
    if path.extension().is_some_and(|e| ["tmx", "tsx", "tx"].iter().any(|x| e.eq_ignore_ascii_case(x))) {
        return Err(format!("{}: builder writes Tiled JSON ({expected_ext}), not XML", path.display()));
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum TilesetSource {
    Sheet {
        image: String,
        tile_width: u32,
        tile_height: u32,
        columns: u32,
        tile_count: u32,
        image_size: Option<(u32, u32)>,
        margin: u32,
        spacing: u32,
    },
    Collection {
        tiles: BTreeMap<u32, CollectionTile>,
    },
}

#[derive(Clone, Debug)]
struct CollectionTile {
    image: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    sub_rect: bool,
}

#[derive(Clone, Debug, Default)]
struct TileMeta {
    properties: Vec<(String, Prop)>,
    animation: Vec<Frame>,
    collision: Vec<Collision>,
}

/// One shape of a tile's collision editor.
#[derive(Clone, Debug)]
enum Collision {
    /// x, y, width, height.
    Rect([f32; 4]),
    /// x, y, width, height.
    Ellipse([f32; 4]),
    /// The points, from the tile's top-left.
    Polygon(Vec<Vec2>),
}

/// Pure-CPU builder for standard Tiled JSON tilesets (`.tsj`) and embedded tilesets.
///
/// Supports both single-image grid sheets (`TilesetBuilder::from_image`) and image collections
/// (`TilesetBuilder::collection`), with tileset- and tile-level properties (`solid`, `material`,
/// `emissive`, `normals`, `aseprite`, and custom properties), tile animations, and collision boxes.
#[derive(Clone, Debug)]
pub struct TilesetBuilder {
    name: String,
    source: TilesetSource,
    properties: Vec<(String, Prop)>,
    tiles: BTreeMap<u32, TileMeta>,
    errors: Vec<String>,
}

impl TilesetBuilder {
    /// Starts a grid tileset cut from a single sheet image (`image` relative to the `.tsj` or map).
    pub fn from_image(name: impl Into<String>, image: impl Into<String>, tile_width: u32, tile_height: u32, columns: u32, tile_count: u32) -> Self {
        Self {
            name: name.into(),
            source: TilesetSource::Sheet {
                image: image.into(),
                tile_width,
                tile_height,
                columns,
                tile_count,
                image_size: None,
                margin: 0,
                spacing: 0,
            },
            properties: Vec::new(),
            tiles: BTreeMap::new(),
            errors: Vec::new(),
        }
    }

    /// Starts an image-collection tileset where each tile has its own image file (or sub-rectangle).
    pub fn collection(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: TilesetSource::Collection { tiles: BTreeMap::new() },
            properties: Vec::new(),
            tiles: BTreeMap::new(),
            errors: Vec::new(),
        }
    }

    /// Sets explicit `imagewidth` and `imageheight` for a sheet tileset. When omitted, they are
    /// derived from `columns`, `tile_count`, `tile_width`, `tile_height`, `margin`, and `spacing`.
    pub fn image_size(mut self, width: u32, height: u32) -> Self {
        match &mut self.source {
            TilesetSource::Sheet { image_size, .. } => *image_size = Some((width, height)),
            TilesetSource::Collection { .. } => self.errors.push("image_size applies only to a sheet tileset, not an image collection".into()),
        }
        self
    }

    /// Sets the outer pixel margin around tiles in a sheet tileset.
    pub fn margin(mut self, margin: u32) -> Self {
        match &mut self.source {
            TilesetSource::Sheet { margin: m, .. } => *m = margin,
            TilesetSource::Collection { .. } => self.errors.push("margin applies only to a sheet tileset, not an image collection".into()),
        }
        self
    }

    /// Sets the pixel spacing between adjacent tiles in a sheet tileset.
    pub fn spacing(mut self, spacing: u32) -> Self {
        match &mut self.source {
            TilesetSource::Sheet { spacing: s, .. } => *s = spacing,
            TilesetSource::Collection { .. } => self.errors.push("spacing applies only to a sheet tileset, not an image collection".into()),
        }
        self
    }

    /// Adds a whole-image tile `id` to an image-collection tileset.
    pub fn collection_tile(mut self, id: u32, image: impl Into<String>, width: u32, height: u32) -> Self {
        match &mut self.source {
            TilesetSource::Collection { tiles } => {
                tiles.insert(
                    id,
                    CollectionTile {
                        image: image.into(),
                        x: 0,
                        y: 0,
                        width,
                        height,
                        sub_rect: false,
                    },
                );
            }
            TilesetSource::Sheet { .. } => self.errors.push("collection_tile applies only to an image collection tileset".into()),
        }
        self
    }

    /// Adds a sub-rectangle tile `id` from `image` to an image-collection tileset (Tiled 1.9+).
    pub fn collection_tile_rect(mut self, id: u32, image: impl Into<String>, x: u32, y: u32, width: u32, height: u32) -> Self {
        match &mut self.source {
            TilesetSource::Collection { tiles } => {
                tiles.insert(
                    id,
                    CollectionTile {
                        image: image.into(),
                        x,
                        y,
                        width,
                        height,
                        sub_rect: true,
                    },
                );
            }
            TilesetSource::Sheet { .. } => self.errors.push("collection_tile_rect applies only to an image collection tileset".into()),
        }
        self
    }

    /// Sets a custom property on the tileset itself.
    pub fn property(mut self, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.properties, name.into(), value);
        self
    }

    /// Sets the engine `solid` boolean property on the whole tileset.
    pub fn solid(self, solid: bool) -> Self {
        self.property("solid", Prop::Bool(solid))
    }

    /// Sets the engine `material` terrain-material name property on the whole tileset.
    pub fn material(self, material: impl Into<String>) -> Self {
        self.property("material", Prop::Text(material.into()))
    }

    /// Sets the engine `emissive` glow strength (`0.0..=1.0`) on the whole tileset.
    pub fn emissive(self, emissive: f32) -> Self {
        self.property("emissive", Prop::Number(emissive as f64))
    }

    /// Sets the engine `normals` automatic-normal preset string on the whole tileset.
    pub fn normals(self, normals: impl Into<String>) -> Self {
        self.property("normals", Prop::Text(normals.into()))
    }

    /// Sets the engine `aseprite` lighting-source file property on a sheet tileset.
    pub fn aseprite(self, path: impl Into<String>) -> Self {
        self.property("aseprite", Prop::File(path.into().into()))
    }

    /// Sets a custom property on tile `id`.
    pub fn tile_property(mut self, id: u32, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.tiles.entry(id).or_default().properties, name.into(), value);
        self
    }

    /// Sets the engine `solid` property on tile `id`.
    pub fn tile_solid(self, id: u32, solid: bool) -> Self {
        self.tile_property(id, "solid", Prop::Bool(solid))
    }

    /// Sets the engine `material` terrain-material name property on tile `id`.
    pub fn tile_material(self, id: u32, material: impl Into<String>) -> Self {
        self.tile_property(id, "material", Prop::Text(material.into()))
    }

    /// Sets the engine `emissive` glow strength (`0.0..=1.0`) on tile `id`.
    pub fn tile_emissive(self, id: u32, emissive: f32) -> Self {
        self.tile_property(id, "emissive", Prop::Number(emissive as f64))
    }

    /// Sets the engine `normals` automatic-normal preset string on tile `id`.
    pub fn tile_normals(self, id: u32, normals: impl Into<String>) -> Self {
        self.tile_property(id, "normals", Prop::Text(normals.into()))
    }

    /// Sets Tiled's tile animation frames for tile `id`.
    pub fn tile_animation(mut self, id: u32, frames: impl IntoIterator<Item = Frame>) -> Self {
        self.tiles.entry(id).or_default().animation = frames.into_iter().collect();
        self
    }

    /// Appends a collision rectangle (in pixels from the tile's top-left) to tile `id`.
    pub fn tile_collision_rect(mut self, id: u32, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.tiles.entry(id).or_default().collision.push(Collision::Rect([x, y, width, height]));
        self
    }

    /// Appends a collision polygon to tile `id`: its points in pixels from the tile's top-left.
    pub fn tile_collision_polygon(mut self, id: u32, points: &[Vec2]) -> Self {
        self.tiles.entry(id).or_default().collision.push(Collision::Polygon(points.to_vec()));
        self
    }

    /// Appends a collision ellipse to tile `id`, drawn in the box at `x`, `y` of `width` by
    /// `height` pixels from the tile's top-left.
    pub fn tile_collision_ellipse(mut self, id: u32, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.tiles.entry(id).or_default().collision.push(Collision::Ellipse([x, y, width, height]));
        self
    }

    /// Returns the tile id span (`tilecount` for a sheet, or `max_id + 1` for a collection).
    pub(super) fn tile_span(&self) -> u32 {
        match &self.source {
            TilesetSource::Sheet { tile_count, .. } => *tile_count,
            TilesetSource::Collection { tiles } => tiles.keys().next_back().map_or(0, |k| k.saturating_add(1)),
        }
    }

    /// Validates and builds the Tiled JSON object for either standalone `.tsj` (`first_gid: None`)
    /// or embedded map tileset (`first_gid: Some(n)`).
    pub(super) fn to_value(&self, first_gid: Option<u32>, schema: &TiledSchema) -> Result<Value, String> {
        if let Some(err) = self.errors.first() {
            return Err(err.clone());
        }
        validate_tile_props("tileset", &self.properties, matches!(self.source, TilesetSource::Collection { .. }))?;
        let mut obj = Map::new();
        if let Some(fg) = first_gid {
            if fg == 0 {
                return Err("tileset firstgid must be at least 1".into());
            }
            obj.insert("firstgid".into(), Value::from(fg));
        } else {
            obj.insert("tiledversion".into(), Value::from(TILED_VERSION));
            obj.insert("type".into(), Value::from("tileset"));
            obj.insert("version".into(), Value::from(TILED_JSON_VERSION));
        }
        obj.insert("name".into(), Value::from(self.name.as_str()));

        let has_tile = |id: u32| -> bool {
            match &self.source {
                TilesetSource::Sheet { tile_count, .. } => id < *tile_count,
                TilesetSource::Collection { tiles } => tiles.contains_key(&id),
            }
        };

        let mut tile_entries: Vec<Value> = Vec::new();
        match &self.source {
            TilesetSource::Sheet {
                image,
                tile_width,
                tile_height,
                columns,
                tile_count,
                image_size,
                margin,
                spacing,
            } => {
                if image.trim().is_empty() {
                    return Err("tileset image path must not be empty".into());
                }
                if *tile_width == 0 || *tile_height == 0 {
                    return Err("tileset has a zero tile size".into());
                }
                if *columns == 0 {
                    return Err("tileset columns must be at least 1".into());
                }
                if *tile_count == 0 {
                    return Err("tileset tilecount must be at least 1".into());
                }
                if *tile_count as u64 > MAX_TILE_ID as u64 + 1 {
                    return Err(format!("tilecount {tile_count} is more than this engine's {}", MAX_TILE_ID + 1));
                }
                let rows = tile_count.div_ceil(*columns);
                let derived_w = (*margin as u64) * 2 + (*columns as u64) * (*tile_width as u64) + ((*columns - 1) as u64) * (*spacing as u64);
                let derived_h = (*margin as u64) * 2 + (rows as u64) * (*tile_height as u64) + ((rows - 1) as u64) * (*spacing as u64);
                let (iw, ih) = match image_size {
                    Some((w, h)) => {
                        if *w == 0 || *h == 0 {
                            return Err("tileset image_size must be non-zero".into());
                        }
                        if (*w as u64) < derived_w || (*h as u64) < derived_h {
                            return Err(format!(
                                "tileset image_size {w}x{h} is too small for {tile_count} tiles ({columns}x{rows} of {tile_width}x{tile_height})"
                            ));
                        }
                        (*w as u64, *h as u64)
                    }
                    None => (derived_w, derived_h),
                };
                obj.insert("columns".into(), Value::from(*columns));
                obj.insert("image".into(), Value::from(image.as_str()));
                obj.insert("imageheight".into(), Value::from(ih));
                obj.insert("imagewidth".into(), Value::from(iw));
                obj.insert("margin".into(), Value::from(*margin));
                obj.insert("spacing".into(), Value::from(*spacing));
                obj.insert("tilecount".into(), Value::from(*tile_count));
                obj.insert("tileheight".into(), Value::from(*tile_height));
                obj.insert("tilewidth".into(), Value::from(*tile_width));

                for (&id, meta) in &self.tiles {
                    if !has_tile(id) {
                        return Err(format!("tile {id} is out of range for a tileset with {tile_count} tiles"));
                    }
                    let entry = serialize_tile_meta(id, None, meta, &has_tile, schema)?;
                    tile_entries.push(entry);
                }
            }
            TilesetSource::Collection { tiles } => {
                if tiles.is_empty() {
                    return Err("image collection tileset has no tiles".into());
                }
                let mut max_w = 0u32;
                let mut max_h = 0u32;
                for (&id, ct) in tiles {
                    if id > MAX_TILE_ID {
                        return Err(format!("tile id {id} is more than this engine's {MAX_TILE_ID}"));
                    }
                    if ct.image.trim().is_empty() {
                        return Err(format!("collection tile {id} has an empty image path"));
                    }
                    if ct.width == 0 || ct.height == 0 {
                        return Err(format!("collection tile {id} has a zero image size"));
                    }
                    max_w = max_w.max(ct.width);
                    max_h = max_h.max(ct.height);
                }
                for &id in self.tiles.keys() {
                    if !has_tile(id) {
                        return Err(format!("tile {id} does not exist in image collection tileset"));
                    }
                }
                obj.insert("columns".into(), Value::from(0));
                obj.insert("grid".into(), json!({ "height": 1, "orientation": "orthogonal", "width": 1 }));
                obj.insert("margin".into(), Value::from(0));
                obj.insert("spacing".into(), Value::from(0));
                obj.insert("tilecount".into(), Value::from(tiles.len()));
                obj.insert("tileheight".into(), Value::from(max_h));
                obj.insert("tilewidth".into(), Value::from(max_w));

                let empty_meta = TileMeta::default();
                for (&id, ct) in tiles {
                    let meta = self.tiles.get(&id).unwrap_or(&empty_meta);
                    tile_entries.push(serialize_tile_meta(id, Some(ct), meta, &has_tile, schema)?);
                }
            }
        }

        if !self.properties.is_empty() {
            obj.insert("properties".into(), Value::Array(schema.encode_props(Some("tile"), &self.properties)?));
        }
        if !tile_entries.is_empty() {
            obj.insert("tiles".into(), Value::Array(tile_entries));
        }
        Ok(Value::Object(obj))
    }

    /// Validates the tileset structure in memory and renders standard Tiled JSON (`.tsj`).
    pub fn to_json(&self) -> Result<String, String> {
        self.to_json_with_schema(TiledSchema::engine())
    }

    /// Like [`to_json`](Self::to_json), validating custom properties and enums against `schema`.
    pub fn to_json_with_schema(&self, schema: &TiledSchema) -> Result<String, String> {
        let val = self.to_value(None, schema)?;
        serde_json::to_string_pretty(&val).map_err(|e| e.to_string())
    }

    /// Renders standard Tiled JSON (`.tsj`), validates it through `Tileset::parse` (including
    /// checking referenced PNG headers on disk), and writes it to `path`. Refusals never touch
    /// `path`.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        reject_xml_extension(path, ".tsj")?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let schema = TiledSchema::for_dir(dir)?;
        let json = self.to_json_with_schema(&schema)?;
        Tileset::parse(path, &json)?;
        std::fs::write(path, json).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn validate_tile_props(context: &str, props: &[(String, Prop)], is_collection: bool) -> Result<(), String> {
    for (name, val) in props {
        match name.as_str() {
            "emissive" => match val {
                Prop::Number(n) if n.is_finite() && (0.0..=1.0).contains(n) => {}
                Prop::Number(n) => return Err(format!("{context}: emissive must be in 0.0..=1.0, got {n}")),
                other => return Err(format!("{context}: emissive must be a number, got {other:?}")),
            },
            "normals" => match val {
                Prop::Text(s) if !s.is_empty() => {
                    Normals::parse(s).map_err(|e| format!("{context}: {e}"))?;
                }
                Prop::Text(_) => {}
                other => return Err(format!("{context}: normals must be a string, got {other:?}")),
            },
            "aseprite" if is_collection => {
                return Err("the property aseprite lights a tileset made from one image; an image collection takes side files".into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn serialize_tile_meta(id: u32, collection: Option<&CollectionTile>, meta: &TileMeta, has_tile: &impl Fn(u32) -> bool, schema: &TiledSchema) -> Result<Value, String> {
    validate_tile_props(&format!("tile {id}"), &meta.properties, collection.is_some())?;
    let mut entry = Map::new();
    entry.insert("id".into(), Value::from(id));
    if let Some(ct) = collection {
        entry.insert("image".into(), Value::from(ct.image.as_str()));
        if ct.sub_rect {
            entry.insert("x".into(), Value::from(ct.x));
            entry.insert("y".into(), Value::from(ct.y));
            entry.insert("width".into(), Value::from(ct.width));
            entry.insert("height".into(), Value::from(ct.height));
        } else {
            entry.insert("imagewidth".into(), Value::from(ct.width));
            entry.insert("imageheight".into(), Value::from(ct.height));
        }
    }
    if !meta.animation.is_empty() {
        let mut frames = Vec::with_capacity(meta.animation.len());
        for f in &meta.animation {
            if !has_tile(f.tile) {
                return Err(format!("tile {id} is animated with tile {}, which the tileset does not have", f.tile));
            }
            if f.ms == 0 {
                return Err(format!("tile {id} animation frame for tile {} has zero duration", f.tile));
            }
            frames.push(json!({ "duration": f.ms, "tileid": f.tile }));
        }
        entry.insert("animation".into(), Value::Array(frames));
    }
    if !meta.collision.is_empty() {
        let mut objects = Vec::with_capacity(meta.collision.len());
        for (idx, shape) in meta.collision.iter().enumerate() {
            let object = match shape {
                Collision::Rect([x, y, w, h]) | Collision::Ellipse([x, y, w, h]) => {
                    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || *w <= 0.0 || *h <= 0.0 {
                        return Err(format!("tile {id} collision shape has invalid geometry ({x}, {y}, {w}, {h})"));
                    }
                    let mut o = json!({ "height": json_number(*h as f64)?, "width": json_number(*w as f64)?, "x": json_number(*x as f64)?, "y": json_number(*y as f64)? });
                    if matches!(shape, Collision::Ellipse(_)) {
                        o["ellipse"] = json!(true);
                    }
                    o
                }
                Collision::Polygon(points) => {
                    if points.len() < 3 || points.iter().any(|p| !p.is_finite()) {
                        return Err(format!("tile {id} collision polygon needs 3 or more finite points"));
                    }
                    let list = points.iter().map(|p| Ok(json!({ "x": json_number(p.x as f64)?, "y": json_number(p.y as f64)? }))).collect::<Result<Vec<_>, String>>()?;
                    json!({ "height": 0, "width": 0, "x": 0, "y": 0, "polygon": list })
                }
            };
            let Value::Object(mut o) = object else { unreachable!("an object") };
            o.extend([("id".to_string(), json!(idx + 1)), ("name".into(), json!("")), ("opacity".into(), json!(1)), ("rotation".into(), json!(0)), ("type".into(), json!("")), ("visible".into(), json!(true))]);
            objects.push(Value::Object(o));
        }
        entry.insert(
            "objectgroup".into(),
            json!({
                "draworder": "index",
                "id": 2,
                "name": "",
                "objects": objects,
                "opacity": 1,
                "type": "objectgroup",
                "visible": true,
                "x": 0,
                "y": 0
            }),
        );
    }
    if !meta.properties.is_empty() {
        entry.insert("properties".into(), Value::Array(schema.encode_props(Some("tile"), &meta.properties)?));
    }
    Ok(Value::Object(entry))
}

#[derive(Clone, Debug)]
struct LayerLook {
    offset: Vec2,
    parallax: Vec2,
    opacity: f32,
    visible: bool,
}

impl Default for LayerLook {
    fn default() -> Self {
        Self {
            offset: Vec2::ZERO,
            parallax: Vec2::ONE,
            opacity: 1.0,
            visible: true,
        }
    }
}

impl LayerLook {
    fn write_fields(&self, context: &str, obj: &mut Map<String, Value>) -> Result<(), String> {
        if !self.offset.x.is_finite() || !self.offset.y.is_finite() {
            return Err(format!("{context}: offset must be finite, got {:?}", self.offset));
        }
        if !self.parallax.x.is_finite() || !self.parallax.y.is_finite() {
            return Err(format!("{context}: parallax must be finite, got {:?}", self.parallax));
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(format!("{context}: opacity must be in 0.0..=1.0, got {}", self.opacity));
        }
        if self.offset.x != 0.0 {
            obj.insert("offsetx".into(), json_number(self.offset.x as f64)?);
        }
        if self.offset.y != 0.0 {
            obj.insert("offsety".into(), json_number(self.offset.y as f64)?);
        }
        if self.parallax.x != 1.0 {
            obj.insert("parallaxx".into(), json_number(self.parallax.x as f64)?);
        }
        if self.parallax.y != 1.0 {
            obj.insert("parallaxy".into(), json_number(self.parallax.y as f64)?);
        }
        obj.insert("opacity".into(), json_number(self.opacity as f64)?);
        obj.insert("visible".into(), Value::from(self.visible));
        Ok(())
    }
}

/// Pure-CPU builder for a fixed-size Tiled tile layer (`type: "tilelayer"`).
///
/// Out-of-bounds cell/rectangle writes or invalid dimensions are recorded as validation errors
/// and surfaced by `TiledMapBuilder::to_json` / `TiledMapBuilder::write` instead of panicking.
#[derive(Clone, Debug)]
pub struct TileLayerBuilder {
    name: String,
    width: u32,
    height: u32,
    cells: Vec<u32>,
    look: LayerLook,
    properties: Vec<(String, Prop)>,
    errors: Vec<String>,
}

impl TileLayerBuilder {
    /// Starts an empty (`Gid(0)`) fixed-size tile layer of `width` by `height` cells.
    pub fn new(name: impl Into<String>, width: u32, height: u32) -> Self {
        let name = name.into();
        let mut errors = Vec::new();
        let cells = if width == 0 || height == 0 {
            errors.push(format!("layer '{name}' has a zero size ({width}x{height})"));
            Vec::new()
        } else if width > MAX_SIDE || height > MAX_SIDE || (width as u64) * (height as u64) > MAX_LAYER_CELLS {
            errors.push(format!(
                "layer '{name}' is {width}x{height} tiles; this engine takes at most {MAX_SIDE} on a side and {MAX_LAYER_CELLS} in all"
            ));
            Vec::new()
        } else {
            vec![0u32; (width as usize) * (height as usize)]
        };
        Self {
            name,
            width,
            height,
            cells,
            look: LayerLook::default(),
            properties: Vec::new(),
            errors,
        }
    }

    /// Sets the single cell at `(x, y)` to `gid`. Out-of-bounds coordinates record a validation error.
    pub fn set_cell(mut self, x: u32, y: u32, gid: Gid) -> Self {
        if x >= self.width || y >= self.height {
            self.errors.push(format!("layer '{}': cell ({x}, {y}) is out of bounds for {}x{}", self.name, self.width, self.height));
        } else if let Some(slot) = self.cells.get_mut((y as usize) * (self.width as usize) + (x as usize)) {
            *slot = gid.0;
        }
        self
    }

    /// Fills every cell in the layer with `gid`.
    pub fn fill(mut self, gid: Gid) -> Self {
        self.cells.fill(gid.0);
        self
    }

    /// Fills a rectangle `[x..x+w, y..y+h)` with `gid`. Out-of-bounds rectangles record a validation error.
    pub fn fill_rect(mut self, x: u32, y: u32, w: u32, h: u32, gid: Gid) -> Self {
        let end_x = (x as u64) + (w as u64);
        let end_y = (y as u64) + (h as u64);
        if end_x > self.width as u64 || end_y > self.height as u64 {
            self.errors
                .push(format!("layer '{}': rect ({x}, {y}, {w}x{h}) is out of bounds for {}x{}", self.name, self.width, self.height));
        } else {
            for row in y..y + h {
                let start = (row as usize) * (self.width as usize) + (x as usize);
                self.cells[start..start + w as usize].fill(gid.0);
            }
        }
        self
    }

    /// Replaces the entire row-major cell buffer. A length other than `width * height` records a validation error.
    pub fn set_cells(mut self, gids: impl IntoIterator<Item = Gid>) -> Self {
        let expected = (self.width as u64) * (self.height as u64);
        let values: Vec<u32> = gids.into_iter().map(|g| g.0).collect();
        if values.len() as u64 != expected {
            self.errors.push(format!("layer '{}' has {} cells, expected {expected}", self.name, values.len()));
        } else {
            self.cells = values;
        }
        self
    }

    /// Sets the engine `layer` integer depth property.
    pub fn layer(self, depth: u8) -> Self {
        self.property("layer", Prop::Number(depth as f64))
    }

    /// Sets the engine `solid` boolean property (every non-empty tile on this layer collides).
    pub fn solid(self, solid: bool) -> Self {
        self.property("solid", Prop::Bool(solid))
    }

    /// Sets the engine `terrain` boolean property (layer becomes destructible terrain on Level entry).
    pub fn terrain(self, terrain: bool) -> Self {
        self.property("terrain", Prop::Bool(terrain))
    }

    /// Sets the engine `material` file property naming a WGSL shader relative to the map.
    pub fn material(self, shader_file: impl Into<String>) -> Self {
        self.property("material", Prop::File(shader_file.into().into()))
    }

    /// Sets Tiled's `parallaxx` and `parallaxy` factors (default `(1, 1)`).
    pub fn parallax(mut self, parallax: Vec2) -> Self {
        self.look.parallax = parallax;
        self
    }

    /// Sets Tiled's `offsetx` and `offsety` pixel offset (default `(0, 0)`).
    pub fn offset(mut self, offset: Vec2) -> Self {
        self.look.offset = offset;
        self
    }

    /// Sets layer opacity in `0.0..=1.0` (default `1.0`).
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.look.opacity = opacity;
        self
    }

    /// Sets layer visibility (default `true`).
    pub fn visible(mut self, visible: bool) -> Self {
        self.look.visible = visible;
        self
    }

    /// Sets a custom property on this tile layer.
    pub fn property(mut self, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.properties, name.into(), value);
        self
    }

    fn to_value(&self, id: u32, map_w: u32, map_h: u32, schema: &TiledSchema) -> Result<Value, String> {
        if let Some(err) = self.errors.first() {
            return Err(err.clone());
        }
        if self.width != map_w || self.height != map_h {
            return Err(format!("layer '{}' is {}x{}, expected map size {map_w}x{map_h}", self.name, self.width, self.height));
        }
        let mut obj = Map::new();
        obj.insert("class".into(), Value::from("tile_layer"));
        obj.insert("data".into(), Value::Array(self.cells.iter().map(|&g| Value::from(g)).collect()));
        obj.insert("height".into(), Value::from(self.height));
        obj.insert("id".into(), Value::from(id));
        obj.insert("name".into(), Value::from(self.name.as_str()));
        self.look.write_fields(&format!("layer '{}'", self.name), &mut obj)?;
        if !self.properties.is_empty() {
            obj.insert("properties".into(), Value::Array(schema.encode_props(Some("tile_layer"), &self.properties)?));
        }
        obj.insert("type".into(), Value::from("tilelayer"));
        obj.insert("width".into(), Value::from(self.width));
        obj.insert("x".into(), Value::from(0));
        obj.insert("y".into(), Value::from(0));
        Ok(Value::Object(obj))
    }
}

#[derive(Clone, Debug)]
enum MapTileset {
    External { first_gid: u32, source: String },
    Embedded { first_gid: u32, tileset: TilesetBuilder },
}

impl MapTileset {
    fn first_gid(&self) -> u32 {
        match self {
            MapTileset::External { first_gid, .. } | MapTileset::Embedded { first_gid, .. } => *first_gid,
        }
    }
}

/// Pure-CPU builder for a single Tiled object placed inside an `ObjectLayerBuilder`.
///
/// Positions (`pos`) are always top-left in map pixels (matching `TiledObject::pos` and
/// `MapObject::pos`); tile objects are written using Tiled's bottom-left `y` convention so they
/// round-trip identically through `TiledMap::read`.
#[derive(Clone, Debug)]
pub struct TiledObjectBuilder {
    id: Option<u32>,
    name: String,
    class: String,
    pos: Vec2,
    size: Vec2,
    rotation: f32,
    visible: bool,
    point: bool,
    gid: Gid,
    require_gid: bool,
    properties: Vec<(String, Prop)>,
}

impl TiledObjectBuilder {
    /// Starts a rectangle object with top-left `pos` and pixel `size`.
    pub fn rect(name: impl Into<String>, class: impl Into<String>, pos: Vec2, size: Vec2) -> Self {
        Self {
            id: None,
            name: name.into(),
            class: class.into(),
            pos,
            size,
            rotation: 0.0,
            visible: true,
            point: false,
            gid: Gid(0),
            require_gid: false,
            properties: Vec::new(),
        }
    }

    /// Starts a point object (`point: true`, zero size) at `pos`.
    pub fn point(name: impl Into<String>, class: impl Into<String>, pos: Vec2) -> Self {
        Self {
            id: None,
            name: name.into(),
            class: class.into(),
            pos,
            size: Vec2::ZERO,
            rotation: 0.0,
            visible: true,
            point: true,
            gid: Gid(0),
            require_gid: false,
            properties: Vec::new(),
        }
    }

    /// Starts a tile object showing `gid` with top-left `pos` and pixel `size`.
    pub fn tile(name: impl Into<String>, class: impl Into<String>, pos: Vec2, size: Vec2, gid: Gid) -> Self {
        Self {
            id: None,
            name: name.into(),
            class: class.into(),
            pos,
            size,
            rotation: 0.0,
            visible: true,
            point: false,
            gid,
            require_gid: true,
            properties: Vec::new(),
        }
    }

    /// Starts an engine `entry` point object named `name` at `pos`.
    pub fn entry(name: impl Into<String>, pos: Vec2) -> Self {
        Self::point(name, "entry", pos)
    }

    /// Starts an engine `spawn` rectangle object at `pos` with `size`.
    pub fn spawn(name: impl Into<String>, pos: Vec2, size: Vec2) -> Self {
        Self::rect(name, "spawn", pos, size)
    }

    /// Starts an engine `player` rectangle object at `pos` with `size`.
    pub fn player(name: impl Into<String>, pos: Vec2, size: Vec2) -> Self {
        Self::rect(name, "player", pos, size)
    }

    /// Starts an engine `light` point object at `pos`.
    pub fn light(name: impl Into<String>, pos: Vec2) -> Self {
        Self::point(name, "light", pos)
    }

    /// Starts an engine `sound` point object at `pos` referencing audio `file`.
    pub fn sound(name: impl Into<String>, pos: Vec2, file: impl Into<String>) -> Self {
        Self::point(name, "sound", pos).property("file", Prop::File(file.into().into()))
    }

    /// Starts an engine `solid` (**Moving Solid**) box object at `pos` with `size`.
    pub fn solid(name: impl Into<String>, pos: Vec2, size: Vec2) -> Self {
        Self::rect(name, "solid", pos, size)
    }

    /// Starts an engine `solid` (**Moving Solid**) tile object at top-left `pos` with `size` and tile `gid`.
    pub fn solid_tile(name: impl Into<String>, pos: Vec2, size: Vec2, gid: Gid) -> Self {
        Self::tile(name, "solid", pos, size, gid)
    }

    /// Starts an engine `door` rectangle object leading to `map` at entry `to`.
    pub fn door(name: impl Into<String>, pos: Vec2, size: Vec2, map: impl Into<String>, to: impl Into<String>) -> Self {
        Self::rect(name, "door", pos, size).property("map", Prop::File(map.into().into())).property("to", Prop::Text(to.into()))
    }

    /// Starts an engine `bubble` (time-bubble) rectangle object with time `rate`.
    pub fn bubble(name: impl Into<String>, pos: Vec2, size: Vec2, rate: f32) -> Self {
        Self::rect(name, "bubble", pos, size).property("rate", Prop::Number(rate as f64))
    }

    /// Sets an explicit Tiled object ID (`>= 1`, unique within the map). When omitted, IDs are
    /// assigned automatically in file order.
    pub fn id(mut self, id: u32) -> Self {
        self.id = Some(id);
        self
    }

    /// Sets clockwise rotation in degrees (default `0.0`).
    pub fn rotation(mut self, degrees: f32) -> Self {
        self.rotation = degrees;
        self
    }

    /// Sets object visibility (default `true`).
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Assigns a tile `gid` to this object (making it a tile object).
    pub fn gid(mut self, gid: Gid) -> Self {
        self.gid = gid;
        self
    }

    /// Sets a typed custom property on this object.
    pub fn property(mut self, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.properties, name.into(), value);
        self
    }

    fn to_value(&self, id: u32, schema: &TiledSchema) -> Result<Value, String> {
        let label = if self.name.is_empty() {
            format!("object {id}")
        } else {
            format!("object '{}' (id {id})", self.name)
        };
        if !self.pos.x.is_finite() || !self.pos.y.is_finite() {
            return Err(format!("{label}: position must be finite, got {:?}", self.pos));
        }
        if !self.size.x.is_finite() || !self.size.y.is_finite() || self.size.x < 0.0 || self.size.y < 0.0 {
            return Err(format!("{label}: size must be finite and non-negative, got {:?}", self.size));
        }
        if !self.rotation.is_finite() {
            return Err(format!("{label}: rotation must be finite, got {}", self.rotation));
        }
        if self.require_gid && self.gid.id() == 0 {
            return Err(format!("{label}: tile object must have a non-zero gid"));
        }
        if self.point && (self.gid.id() != 0 || self.size != Vec2::ZERO) {
            return Err(format!("{label}: point object cannot have a non-zero size or tile gid"));
        }
        let y = if self.gid.id() != 0 { self.pos.y + self.size.y } else { self.pos.y };
        let mut obj = Map::new();
        if self.gid.id() != 0 {
            obj.insert("gid".into(), Value::from(self.gid.0));
        }
        obj.insert("height".into(), json_number(self.size.y as f64)?);
        obj.insert("id".into(), Value::from(id));
        obj.insert("name".into(), Value::from(self.name.as_str()));
        obj.insert("opacity".into(), Value::from(1));
        if self.point {
            obj.insert("point".into(), Value::from(true));
        }
        if !self.properties.is_empty() {
            let class_opt = (!self.class.is_empty()).then_some(self.class.as_str());
            obj.insert("properties".into(), Value::Array(schema.encode_props(class_opt, &self.properties).map_err(|e| format!("{label}: {e}"))?));
        }
        obj.insert("rotation".into(), json_number(self.rotation as f64)?);
        obj.insert("type".into(), Value::from(self.class.as_str()));
        obj.insert("visible".into(), Value::from(self.visible));
        obj.insert("width".into(), json_number(self.size.x as f64)?);
        obj.insert("x".into(), json_number(self.pos.x as f64)?);
        obj.insert("y".into(), json_number(y as f64)?);
        Ok(Value::Object(obj))
    }
}

/// Pure-CPU builder for a Tiled object layer (`type: "objectgroup"`).
#[derive(Clone, Debug)]
pub struct ObjectLayerBuilder {
    name: String,
    objects: Vec<TiledObjectBuilder>,
    look: LayerLook,
    topdown: bool,
    properties: Vec<(String, Prop)>,
}

impl ObjectLayerBuilder {
    /// Starts an empty object layer with Tiled's default `topdown` draw order.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            objects: Vec::new(),
            look: LayerLook::default(),
            topdown: true,
            properties: Vec::new(),
        }
    }

    /// Appends an object to this layer in file order.
    pub fn object(mut self, object: TiledObjectBuilder) -> Self {
        self.objects.push(object);
        self
    }

    /// Sets the engine `layer` integer depth property.
    pub fn layer(self, depth: u8) -> Self {
        self.property("layer", Prop::Number(depth as f64))
    }

    /// Sets the engine `ysort` boolean property.
    pub fn ysort(self, ysort: bool) -> Self {
        self.property("ysort", Prop::Bool(ysort))
    }

    /// Sets the engine `draw` boolean property (`false` leaves drawing to game code).
    pub fn draw(self, draw: bool) -> Self {
        self.property("draw", Prop::Bool(draw))
    }

    /// Uses file-order (`draworder: "index"`) instead of Tiled's default `topdown` draw order.
    pub fn draw_order_index(mut self) -> Self {
        self.topdown = false;
        self
    }

    /// Sets Tiled's `parallaxx` and `parallaxy` factors (default `(1, 1)`).
    pub fn parallax(mut self, parallax: Vec2) -> Self {
        self.look.parallax = parallax;
        self
    }

    /// Sets Tiled's `offsetx` and `offsety` pixel offset (default `(0, 0)`).
    pub fn offset(mut self, offset: Vec2) -> Self {
        self.look.offset = offset;
        self
    }

    /// Sets layer opacity in `0.0..=1.0` (default `1.0`).
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.look.opacity = opacity;
        self
    }

    /// Sets layer visibility (default `true`).
    pub fn visible(mut self, visible: bool) -> Self {
        self.look.visible = visible;
        self
    }

    /// Sets a custom property on this object layer.
    pub fn property(mut self, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.properties, name.into(), value);
        self
    }

    fn to_value(&self, id: u32, next_auto: &mut u32, used_ids: &mut BTreeSet<u32>, max_id: &mut u32, schema: &TiledSchema) -> Result<Value, String> {
        let mut objects_json = Vec::with_capacity(self.objects.len());
        for o in &self.objects {
            let oid = match o.id {
                Some(explicit) => explicit,
                None => {
                    while used_ids.contains(next_auto) {
                        *next_auto = next_auto.checked_add(1).ok_or_else(|| "object id overflow".to_string())?;
                    }
                    let assigned = *next_auto;
                    used_ids.insert(assigned);
                    *next_auto = assigned.saturating_add(1);
                    assigned
                }
            };
            *max_id = (*max_id).max(oid);
            objects_json.push(o.to_value(oid, schema).map_err(|e| format!("layer '{}': {e}", self.name))?);
        }
        let mut obj = Map::new();
        obj.insert("class".into(), Value::from("object_layer"));
        obj.insert("draworder".into(), Value::from(if self.topdown { "topdown" } else { "index" }));
        obj.insert("id".into(), Value::from(id));
        obj.insert("name".into(), Value::from(self.name.as_str()));
        obj.insert("objects".into(), Value::Array(objects_json));
        self.look.write_fields(&format!("layer '{}'", self.name), &mut obj)?;
        if !self.properties.is_empty() {
            obj.insert("properties".into(), Value::Array(schema.encode_props(Some("object_layer"), &self.properties)?));
        }
        obj.insert("type".into(), Value::from("objectgroup"));
        obj.insert("x".into(), Value::from(0));
        obj.insert("y".into(), Value::from(0));
        Ok(Value::Object(obj))
    }
}

#[derive(Clone, Debug)]
enum MapLayer {
    Tile(TileLayerBuilder),
    Object(ObjectLayerBuilder),
}

/// Pure-CPU builder for standard Tiled JSON maps (`.tmj`).
///
/// Emits fixed-size orthogonal Tiled JSON compatible with Tiled GUI, `TiledMap::read`,
/// `load_tiled`, `Ctx::enter_level`, and `edit_map` (the **Object Editor**). `write` validates
/// the generated JSON through `TiledMap::parse` before touching disk.
#[derive(Clone, Debug)]
pub struct TiledMapBuilder {
    width: u32,
    height: u32,
    tile_width: u32,
    tile_height: u32,
    tilesets: Vec<MapTileset>,
    layers: Vec<MapLayer>,
    properties: Vec<(String, Prop)>,
}

impl TiledMapBuilder {
    /// Starts a fixed-size orthogonal Tiled map of `width` by `height` tiles, each `tile_width` by `tile_height` pixels.
    pub fn new(width: u32, height: u32, tile_width: u32, tile_height: u32) -> Self {
        Self {
            width,
            height,
            tile_width,
            tile_height,
            tilesets: Vec::new(),
            layers: Vec::new(),
            properties: Vec::new(),
        }
    }

    /// References an external `.tsj` or `.tsx` tileset file starting at `first_gid` (`>= 1`).
    pub fn external_tileset(mut self, first_gid: u32, source: impl Into<String>) -> Self {
        self.tilesets.push(MapTileset::External { first_gid, source: source.into() });
        self
    }

    /// Embeds a `TilesetBuilder` directly into the map starting at `first_gid` (`>= 1`).
    pub fn embedded_tileset(mut self, first_gid: u32, tileset: TilesetBuilder) -> Self {
        self.tilesets.push(MapTileset::Embedded { first_gid, tileset });
        self
    }

    /// Appends a tile layer in file order.
    pub fn tile_layer(mut self, layer: TileLayerBuilder) -> Self {
        self.layers.push(MapLayer::Tile(layer));
        self
    }

    /// Appends an object layer in file order.
    pub fn object_layer(mut self, layer: ObjectLayerBuilder) -> Self {
        self.layers.push(MapLayer::Object(layer));
        self
    }

    /// Sets a custom property on the map itself.
    pub fn property(mut self, name: impl Into<String>, value: Prop) -> Self {
        upsert_prop(&mut self.properties, name.into(), value);
        self
    }

    /// Validates the map in memory against the built-in engine schema and renders standard Tiled
    /// JSON (`.tmj`).
    pub fn to_json(&self) -> Result<String, String> {
        self.to_json_with_schema(TiledSchema::engine())
    }

    /// Validates the map in memory against `schema` (including any game-defined custom classes and
    /// enums) and renders standard Tiled JSON (`.tmj`).
    pub fn to_json_with_schema(&self, schema: &TiledSchema) -> Result<String, String> {
        if self.width == 0 || self.height == 0 || self.tile_width == 0 || self.tile_height == 0 {
            return Err("map has a zero size".into());
        }
        if self.width > MAX_SIDE || self.height > MAX_SIDE || (self.width as u64) * (self.height as u64) > MAX_LAYER_CELLS {
            return Err(format!(
                "the map is {}x{} tiles; this engine takes at most {MAX_SIDE} on a side and {MAX_LAYER_CELLS} in all",
                self.width, self.height
            ));
        }

        let mut sorted_ts: Vec<&MapTileset> = self.tilesets.iter().collect();
        sorted_ts.sort_by_key(|ts| ts.first_gid());
        let mut tilesets_json = Vec::with_capacity(sorted_ts.len());
        let mut prev_end: Option<(u32, Option<u32>)> = None;
        for ts in sorted_ts {
            let fg = ts.first_gid();
            if fg == 0 {
                return Err("tileset firstgid must be at least 1".into());
            }
            if let Some((prev_fg, prev_limit)) = prev_end {
                if fg == prev_fg {
                    return Err(format!("duplicate tileset firstgid {fg}"));
                }
                if let Some(limit) = prev_limit
                    && fg < limit
                {
                    return Err(format!("tileset firstgid {fg} overlaps previous tileset ending at {}", limit - 1));
                }
            }
            match ts {
                MapTileset::External { first_gid, source } => {
                    if source.trim().is_empty() {
                        return Err(format!("external tileset with firstgid {first_gid} has an empty source path"));
                    }
                    tilesets_json.push(json!({ "firstgid": first_gid, "source": source }));
                    prev_end = Some((*first_gid, None));
                }
                MapTileset::Embedded { first_gid, tileset } => {
                    let val = tileset.to_value(Some(*first_gid), schema)?;
                    let span = tileset.tile_span();
                    let limit = first_gid
                        .checked_add(span)
                        .filter(|&end| end <= 0x0fff_ffff)
                        .ok_or_else(|| format!("firstgid {first_gid} is too large"))?;
                    tilesets_json.push(val);
                    prev_end = Some((*first_gid, Some(limit)));
                }
            }
        }

        let mut used_ids = BTreeSet::new();
        for layer in &self.layers {
            if let MapLayer::Object(ol) = layer {
                for o in &ol.objects {
                    if let Some(oid) = o.id {
                        if oid == 0 {
                            return Err(format!("layer '{}': object id must be at least 1", ol.name));
                        }
                        if !used_ids.insert(oid) {
                            return Err(format!("duplicate object id {oid}"));
                        }
                    }
                }
            }
        }

        let mut next_auto = 1u32;
        let mut max_id = 0u32;
        let mut layers_json = Vec::with_capacity(self.layers.len());
        for (i, layer) in self.layers.iter().enumerate() {
            let layer_id = (i + 1) as u32;
            match layer {
                MapLayer::Tile(tl) => layers_json.push(tl.to_value(layer_id, self.width, self.height, schema)?),
                MapLayer::Object(ol) => layers_json.push(ol.to_value(layer_id, &mut next_auto, &mut used_ids, &mut max_id, schema)?),
            }
        }

        let mut map = Map::new();
        map.insert("compressionlevel".into(), Value::from(-1));
        map.insert("height".into(), Value::from(self.height));
        map.insert("infinite".into(), Value::from(false));
        map.insert("layers".into(), Value::Array(layers_json));
        map.insert("nextlayerid".into(), Value::from(self.layers.len() + 1));
        map.insert("nextobjectid".into(), Value::from(max_id.saturating_add(1)));
        map.insert("orientation".into(), Value::from("orthogonal"));
        if !self.properties.is_empty() {
            map.insert("properties".into(), Value::Array(schema.encode_props(None, &self.properties)?));
        }
        map.insert("renderorder".into(), Value::from("right-down"));
        map.insert("tiledversion".into(), Value::from(TILED_VERSION));
        map.insert("tileheight".into(), Value::from(self.tile_height));
        map.insert("tilesets".into(), Value::Array(tilesets_json));
        map.insert("tilewidth".into(), Value::from(self.tile_width));
        map.insert("type".into(), Value::from("map"));
        map.insert("version".into(), Value::from(TILED_JSON_VERSION));
        map.insert("width".into(), Value::from(self.width));
        serde_json::to_string_pretty(&Value::Object(map)).map_err(|e| e.to_string())
    }

    /// Renders standard Tiled JSON (`.tmj`), validates it through `TiledMap::parse` (checking
    /// external tilesets, game `.tiled-project` enums/types, and referenced PNG headers), and
    /// writes it to `path`. Refusals never touch `path`.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        reject_xml_extension(path, ".tmj")?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let schema = TiledSchema::for_dir(dir)?;
        let json = self.to_json_with_schema(&schema)?;
        TiledMap::parse_with_schema(path, &json, &schema)?;
        std::fs::write(path, json).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[derive(Clone, Debug)]
struct WorldMapEntry {
    file_name: String,
    pos: Vec2,
    size: Option<(u32, u32)>,
}

/// Pure-CPU builder for standard Tiled `.world` JSON files placing multiple maps by relative path
/// and pixel coordinates.
#[derive(Clone, Debug, Default)]
pub struct TiledWorldBuilder {
    maps: Vec<WorldMapEntry>,
    only_show_adjacent_maps: bool,
}

impl TiledWorldBuilder {
    /// Starts an empty `.world` builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Places `file_name` (relative to the `.world` file) with its cell `(0, 0)` at pixel `pos`.
    pub fn map(mut self, file_name: impl Into<String>, pos: Vec2) -> Self {
        self.maps.push(WorldMapEntry {
            file_name: file_name.into(),
            pos,
            size: None,
        });
        self
    }

    /// Places `file_name` at pixel `pos` with explicit pixel `(width, height)` metadata for Tiled GUI.
    pub fn map_sized(mut self, file_name: impl Into<String>, pos: Vec2, size: (u32, u32)) -> Self {
        self.maps.push(WorldMapEntry {
            file_name: file_name.into(),
            pos,
            size: Some(size),
        });
        self
    }

    /// Sets Tiled's `onlyShowAdjacentMaps` flag (default `false`).
    pub fn only_show_adjacent_maps(mut self, only_adjacent: bool) -> Self {
        self.only_show_adjacent_maps = only_adjacent;
        self
    }

    /// Validates the world layout in memory and renders standard Tiled `.world` JSON.
    pub fn to_json(&self) -> Result<String, String> {
        if self.maps.is_empty() {
            return Err("the world places no map".into());
        }
        let mut entries = Vec::with_capacity(self.maps.len());
        for (i, m) in self.maps.iter().enumerate() {
            if m.file_name.trim().is_empty() {
                return Err(format!("map {i} has an empty 'fileName'"));
            }
            if !m.pos.x.is_finite() || !m.pos.y.is_finite() {
                return Err(format!("map '{}' position must be finite, got {:?}", m.file_name, m.pos));
            }
            let mut obj = Map::new();
            obj.insert("fileName".into(), Value::from(m.file_name.as_str()));
            if let Some((w, h)) = m.size {
                if w == 0 || h == 0 {
                    return Err(format!("map '{}' has a zero pixel size ({w}x{h})", m.file_name));
                }
                obj.insert("height".into(), Value::from(h));
                obj.insert("width".into(), Value::from(w));
            }
            obj.insert("x".into(), json_number(m.pos.x as f64)?);
            obj.insert("y".into(), json_number(m.pos.y as f64)?);
            entries.push(Value::Object(obj));
        }
        let mut root = Map::new();
        root.insert("maps".into(), Value::Array(entries));
        root.insert("onlyShowAdjacentMaps".into(), Value::from(self.only_show_adjacent_maps));
        root.insert("type".into(), Value::from("world"));
        serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())
    }

    /// Renders standard Tiled `.world` JSON, validates that every referenced map file exists and
    /// that the output parses through `TiledWorld::parse`, and writes it to `path`. Refusals
    /// never touch `path`.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        reject_xml_extension(path, ".world")?;
        let json = self.to_json()?;
        let dir = path.parent().unwrap_or(Path::new(""));
        for m in &self.maps {
            let target = dir.join(&m.file_name);
            if !crate::files::is_file(&target) {
                return Err(format!("{}: map '{}' does not exist at {}", path.display(), m.file_name, target.display()));
            }
        }
        TiledWorld::parse(path, &json)?;
        std::fs::write(path, json).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiled_world_builder_write_rejects_missing_map_without_touching_disk() {
        let dir = std::env::temp_dir().join(format!("voidlith_world_builder_missing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let existing_map = dir.join("room1.tmj");
        TiledMapBuilder::new(2, 2, 16, 16).write(&existing_map).unwrap();

        let world_path = dir.join("game.world");
        let err = TiledWorldBuilder::new()
            .map("room1.tmj", Vec2::ZERO)
            .map("missing_room.tmj", Vec2::new(32.0, 0.0))
            .write(&world_path)
            .unwrap_err();
        assert!(err.contains("map 'missing_room.tmj' does not exist"), "{err}");
        assert!(!world_path.exists(), "refused world must not be written");

        // Writing when every referenced map exists succeeds.
        TiledWorldBuilder::new().map("room1.tmj", Vec2::ZERO).write(&world_path).unwrap();
        assert!(world_path.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
