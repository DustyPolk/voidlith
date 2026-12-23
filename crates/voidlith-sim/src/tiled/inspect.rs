//! Structured, serializable inspection summaries for Tiled `.tmj`, `.tmx`, `.tsj`, `.tsx`,
//! and `.world` files (ADR-0013), matching `save_container::inspect_save_file` so the
//! companion CLI remains a thin formatting shell over `voidlith-sim`.

use super::read::{TiledMap, Tileset};
use super::schema::format_tiled_color;
use super::world::TiledWorld;
use crate::world::tilemap::Prop;
use serde_json::Value;
use std::path::Path;

/// A custom property rendered as a structured summary (`name`, `type`, `value`).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct PropSummary {
    pub name: String,
    #[cfg_attr(feature = "save", serde(rename = "type"))]
    pub kind: &'static str,
    pub value: Value,
}

/// Summary of one tileset referenced or embedded by a Tiled map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct TilesetRefSummary {
    pub first_gid: u32,
    pub source: Option<String>,
    pub image: Option<String>,
    pub tile_count: usize,
    pub properties: Vec<PropSummary>,
}

/// Summary of one tile layer in a Tiled map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct TileLayerSummary {
    pub name: String,
    pub slot: usize,
    pub visible: bool,
    pub opacity: f32,
    pub non_empty_cells: usize,
    pub properties: Vec<PropSummary>,
}

/// Summary of one object layer in a Tiled map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct ObjectLayerSummary {
    pub name: String,
    pub slot: usize,
    pub visible: bool,
    pub opacity: f32,
    pub topdown: bool,
    pub object_count: usize,
    pub properties: Vec<PropSummary>,
}

/// Summary of one object in a Tiled map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct ObjectSummary {
    pub id: u32,
    pub name: String,
    pub class: String,
    pub layer: String,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub rotation: f32,
    pub visible: bool,
    pub gid: u32,
    pub properties: Vec<PropSummary>,
}

/// Structured summary of a Tiled `.tmj` or `.tmx` map.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct MapInspection {
    pub path: String,
    pub size: [u32; 2],
    pub tile_size: [u32; 2],
    pub pixel_size: [u32; 2],
    pub start: [i32; 2],
    pub properties: Vec<PropSummary>,
    pub tilesets: Vec<TilesetRefSummary>,
    pub tile_layers: Vec<TileLayerSummary>,
    pub object_layers: Vec<ObjectLayerSummary>,
    pub objects: Vec<ObjectSummary>,
}

/// Summary of an annotated tile (with properties, animation, or collision shapes) in a tileset.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct TileMetaSummary {
    pub id: u32,
    pub properties: Vec<PropSummary>,
    pub animation_frames: usize,
    pub collision_boxes: usize,
}

/// Structured summary of a standalone Tiled `.tsj` or `.tsx` tileset.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct TilesetInspection {
    pub path: String,
    pub image: Option<String>,
    pub tile_count: usize,
    pub tile_size: Option<[u32; 2]>,
    pub properties: Vec<PropSummary>,
    pub tiles: Vec<TileMetaSummary>,
}

/// Summary of one map placement inside a Tiled `.world` file.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct WorldMapSummary {
    pub path: String,
    pub pos: [f32; 2],
}

/// Structured summary of a Tiled `.world` file.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
pub struct WorldInspection {
    pub path: String,
    pub maps: Vec<WorldMapSummary>,
}

/// Structured inspection summary for any Tiled asset (`.tmj`, `.tmx`, `.tsj`, `.tsx`, `.world`).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "save", derive(serde::Serialize))]
#[cfg_attr(feature = "save", serde(tag = "kind", rename_all = "snake_case"))]
pub enum TiledInspection {
    Map(MapInspection),
    Tileset(TilesetInspection),
    World(WorldInspection),
}

fn prop_value_summary(prop: &Prop) -> (&'static str, Value) {
    match prop {
        Prop::Bool(b) => ("bool", Value::from(*b)),
        Prop::Number(n) => ("number", Value::from(*n)),
        Prop::Text(s) => ("string", Value::from(s.as_str())),
        Prop::Color(c) => ("color", Value::from(format_tiled_color(*c))),
        Prop::File(p) => ("file", Value::from(p.display().to_string())),
        Prop::Object(id) => ("object", Value::from(*id)),
        Prop::Class(fields) => {
            let mut m = serde_json::Map::new();
            for (k, v) in fields {
                m.insert(k.clone(), prop_value_summary(v).1);
            }
            ("class", Value::Object(m))
        }
    }
}

fn summarize_props(props: &[(String, Prop)]) -> Vec<PropSummary> {
    props
        .iter()
        .map(|(name, prop)| {
            let (kind, value) = prop_value_summary(prop);
            PropSummary { name: name.clone(), kind, value }
        })
        .collect()
}

/// Builds a [`MapInspection`] summary from an already-read [`TiledMap`].
pub fn summarize_map(path: &Path, map: &TiledMap) -> MapInspection {
    let tilesets = map
        .tilesets
        .iter()
        .map(|ts| TilesetRefSummary {
            first_gid: ts.first_gid,
            source: ts.source.as_ref().map(|p| p.display().to_string()),
            image: ts.image.as_ref().map(|p| p.display().to_string()),
            tile_count: ts.tiles.iter().filter(|t| t.is_some()).count(),
            properties: summarize_props(&ts.properties),
        })
        .collect();

    let tile_layers = map
        .layers
        .iter()
        .map(|l| {
            let non_empty_cells = l.chunks.iter().flat_map(|c| c.gids.iter()).filter(|g| g.id() != 0).count();
            TileLayerSummary {
                name: l.name.clone(),
                slot: l.slot,
                visible: l.look.visible,
                opacity: l.look.opacity,
                non_empty_cells,
                properties: summarize_props(&l.properties),
            }
        })
        .collect();

    let object_layers = map
        .object_layers
        .iter()
        .enumerate()
        .map(|(idx, ol)| {
            let object_count = map.objects.iter().filter(|o| o.layer == idx).count();
            ObjectLayerSummary {
                name: ol.name.clone(),
                slot: ol.slot,
                visible: ol.look.visible,
                opacity: ol.look.opacity,
                topdown: ol.topdown,
                object_count,
                properties: summarize_props(&ol.properties),
            }
        })
        .collect();

    let objects = map
        .objects
        .iter()
        .map(|o| {
            let layer_name = map.object_layers.get(o.layer).map(|l| l.name.as_str()).unwrap_or("");
            ObjectSummary {
                id: o.id,
                name: o.name.clone(),
                class: o.class.clone(),
                layer: layer_name.to_string(),
                pos: [o.pos.x, o.pos.y],
                size: [o.size.x, o.size.y],
                rotation: o.rotation,
                visible: o.visible,
                gid: o.gid.0,
                properties: summarize_props(&o.properties),
            }
        })
        .collect();

    let px = map.pixel_size();
    MapInspection {
        path: path.display().to_string(),
        size: [map.size.0, map.size.1],
        tile_size: [map.tile.0, map.tile.1],
        pixel_size: [px.0, px.1],
        start: [map.start.0, map.start.1],
        properties: summarize_props(&map.properties),
        tilesets,
        tile_layers,
        object_layers,
        objects,
    }
}

/// Builds a [`TilesetInspection`] summary from an already-read [`Tileset`].
pub fn summarize_tileset(path: &Path, ts: &Tileset) -> TilesetInspection {
    let tile_size = ts.tiles.iter().flatten().next().map(|t| [t.image.w, t.image.h]);
    let tile_count = ts.tiles.iter().filter(|t| t.is_some()).count();
    let tiles = ts
        .tiles
        .iter()
        .enumerate()
        .filter_map(|(id, t)| {
            let t = t.as_ref()?;
            if t.properties.is_empty() && t.animation.is_empty() && t.collision.is_empty() {
                return None;
            }
            Some(TileMetaSummary {
                id: id as u32,
                properties: summarize_props(&t.properties),
                animation_frames: t.animation.len(),
                collision_boxes: t.collision.len(),
            })
        })
        .collect();

    TilesetInspection {
        path: path.display().to_string(),
        image: ts.image.as_ref().map(|p| p.display().to_string()),
        tile_count,
        tile_size,
        properties: summarize_props(&ts.properties),
        tiles,
    }
}

/// Builds a [`WorldInspection`] summary from an already-read [`TiledWorld`].
pub fn summarize_world(path: &Path, world: &TiledWorld) -> WorldInspection {
    let maps = world
        .maps
        .iter()
        .map(|m| WorldMapSummary {
            path: m.path.display().to_string(),
            pos: [m.pos.x, m.pos.y],
        })
        .collect();
    WorldInspection {
        path: path.display().to_string(),
        maps,
    }
}

/// Reads and summarizes a Tiled `.tmj`, `.tmx`, `.tsj`, `.tsx`, or `.world` file through
/// `crate::files` without touching GPU state.
pub fn inspect_tiled(path: impl AsRef<Path>) -> Result<TiledInspection, String> {
    let path = path.as_ref();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "tmj" | "tmx" => Ok(TiledInspection::Map(summarize_map(path, &TiledMap::read(path)?))),
        "tsj" | "tsx" => Ok(TiledInspection::Tileset(summarize_tileset(path, &Tileset::read(path)?))),
        "world" => Ok(TiledInspection::World(summarize_world(path, &TiledWorld::read(path)?))),
        _ => Err(format!(
            "{}: unsupported Tiled file extension (expected .tmj, .tmx, .tsj, .tsx, or .world)",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace_path(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
    }

    #[test]
    fn inspect_tiled_summarizes_map_tileset_world_and_rejects_other_extensions() {
        let map_path = workspace_path("tests/assets/tiled/project/classes.tmj");
        let TiledInspection::Map(map) = inspect_tiled(&map_path).unwrap() else {
            panic!("expected Map inspection");
        };
        assert!(!map.objects.is_empty());
        assert!(map.objects.iter().any(|o| o.class == "light"));

        let world_path = workspace_path("tests/assets/tiled/patterns/grid.world");
        let TiledInspection::World(world) = inspect_tiled(&world_path).unwrap() else {
            panic!("expected World inspection");
        };
        assert!(!world.maps.is_empty());

        let err = inspect_tiled("bad.txt").unwrap_err();
        assert!(err.contains("unsupported Tiled file extension"), "{err}");
    }
}
