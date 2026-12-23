//! `voidlith map <action> ... [--json]` — pure-CPU Tiled `.tmj`/`.tmx`/`.tsj`/`.tsx`/`.world`
//! inspection, creation, tile-layer filling, and object editing (SPEC.md, ADR-0006, ADR-0009,
//! ADR-0013).

use crate::cli::{OutputMode, looks_like_negative_number, next_val, parse_f32, parse_pair_f32, parse_pair_u32, parse_rect_u32, parse_u32};
use crate::output;
use glam::Vec2;
use voidlith_sim::tiled::{
    MapEdit, ObjectLayerBuilder, PropTypeHint, TileLayerBuilder, TiledInspection, TiledMap, TiledMapBuilder, TiledSchema, TiledWorldBuilder, TilesetBuilder, edit_map_outcome, fill_map_layer,
    inspect_tiled, set_map_layer_property_text, set_map_object_property_text,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const MAP_USAGE: &str = "\
voidlith map — inspect, create, and edit Tiled .tmj, .tsj, and .world assets

USAGE:
    voidlith map <action> [options] [--json]

ACTIONS:
    inspect <file>
        Inspect a Tiled .tmj, .tmx, .tsj, .tsx, or .world file.

    tileset <out.tsj> --name NAME --image IMG --tile-w W --tile-h H --columns C --count N [options]
        Create a validated Tiled JSON tileset (.tsj) via TilesetBuilder:
          [--margin M] [--spacing S] [--image-size W,H]
          [--solid [true|false|ID,ID...]] [--material NAME|ID:NAME]
          [--emissive F] [--normals PRESET] [--aseprite PATH]

    create <out.tmj> --width W --height H --tile-w TW --tile-h TH [options]
        Create a validated Tiled JSON map (.tmj) via TiledMapBuilder:
          [--tileset FIRST_GID:SOURCE]...
          [--tile-layer NAME]... [--solid-layer NAME]... [--terrain-layer NAME]...
          [--layer-prop LAYER:KEY=VALUE]...
          [--object-layer NAME]...

    world <out.world> --map FILE:X,Y[:W,H]... [--only-adjacent]
        Create a validated Tiled .world layout via TiledWorldBuilder.

    fill <map.tmj> --layer NAME --gid N [--rect X,Y,W,H]... [--cell X,Y]...
        Fill an entire tile layer, rectangles, or individual cells in a .tmj map.

    layer-prop <map.tmj> --layer NAME <key> <value> [--type auto|string|int|float|bool|color|file]
        Set a custom property on a tile layer in a .tmj map.

    object <map.tmj> <op> ...
        Edit objects in a .tmj map via edit_map (Object Editor writer):
          add <class> --x X --y Y [--name NAME]
              <class> is one of the engine's object classes or one the game declares in
              its own Tiled project (a `.tiled-project` file in the map's folder or above:
              a custom class used as an object). A class neither has is refused.
          rename <id> <name>
          move <id> --x X --y Y
          resize <id> --w W --h H [--x X --y Y]
          delete <id>
          set-prop <id> <name> <value> [--type auto|string|int|float|bool|color|file]

GLOBAL OPTIONS:
    --json                Emit machine-readable JSON to stdout
    -h, --help            Print help information";

/// Parsed options for `voidlith map tileset`.
#[derive(Clone, Debug, PartialEq)]
pub struct TilesetOpts {
    pub out: PathBuf,
    pub name: String,
    pub image: String,
    pub tile_w: u32,
    pub tile_h: u32,
    pub columns: u32,
    pub count: u32,
    pub margin: u32,
    pub spacing: u32,
    pub image_size: Option<(u32, u32)>,
    pub solid_all: Option<bool>,
    pub solid_tiles: Vec<u32>,
    pub material_all: Option<String>,
    pub tile_materials: Vec<(u32, String)>,
    pub emissive: Option<f32>,
    pub normals: Option<String>,
    pub aseprite: Option<String>,
}

/// Custom tile-layer property passed via `--layer-prop LAYER:KEY=VALUE` on `map create`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerPropSpec {
    pub layer: String,
    pub name: String,
    pub value: String,
}

/// Parsed options for `voidlith map create`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateMapOpts {
    pub out: PathBuf,
    pub width: u32,
    pub height: u32,
    pub tile_w: u32,
    pub tile_h: u32,
    pub tilesets: Vec<(u32, String)>,
    pub layers: Vec<LayerSpec>,
    pub layer_props: Vec<LayerPropSpec>,
}

/// Parsed options for `voidlith map fill`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillMapOpts {
    pub map: PathBuf,
    pub layer: String,
    pub gid: u32,
    pub rects: Vec<(u32, u32, u32, u32)>,
    pub cells: Vec<(u32, u32)>,
}

/// Parsed options for `voidlith map layer-prop`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerPropOpts {
    pub map: PathBuf,
    pub layer: String,
    pub name: String,
    pub value: String,
    pub ty: PropTypeHint,
}

/// Parsed `voidlith map` action.
#[derive(Clone, Debug, PartialEq)]
pub enum MapCommand {
    Inspect {
        path: PathBuf,
    },
    Tileset(TilesetOpts),
    Create(CreateMapOpts),
    World {
        out: PathBuf,
        maps: Vec<WorldMapSpec>,
        only_adjacent: bool,
    },
    Fill(FillMapOpts),
    LayerProp(LayerPropOpts),
    Object {
        map: PathBuf,
        op: ObjectOp,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerSpec {
    Tile { name: String, solid: bool, terrain: bool },
    Object { name: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldMapSpec {
    pub file_name: String,
    pub pos: Vec2,
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectOp {
    Add { class: String, at: Vec2, name: Option<String> },
    Rename { id: u32, name: String },
    Move { id: u32, to: Vec2 },
    Resize { id: u32, min: Option<Vec2>, size: Vec2 },
    Delete { id: u32 },
    SetProp { id: u32, name: String, value: String, ty: PropTypeHint },
}

// ================================================================================================
// Argument Parsing
// ================================================================================================

pub fn parse_map_args(args: &[String]) -> Result<Option<MapCommand>, String> {
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        return Ok(None);
    }
    let action = args[0].as_str();
    let tail = &args[1..];
    if tail.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }

    let cmd = match action {
        "inspect" => parse_inspect(tail)?,
        "tileset" => parse_tileset(tail)?,
        "create" => parse_create(tail)?,
        "world" => parse_world(tail)?,
        "fill" => parse_fill(tail)?,
        "layer-prop" => parse_layer_prop(tail)?,
        "object" => parse_object(tail)?,
        other => return Err(format!("unknown map action '{other}'. Run `voidlith map --help` for usage.")),
    };
    Ok(Some(cmd))
}

fn parse_inspect(args: &[String]) -> Result<MapCommand, String> {
    let mut path = None;
    for a in args {
        if a.starts_with('-') {
            return Err(format!("unknown option '{a}' for 'map inspect'"));
        }
        if path.is_some() {
            return Err(format!("unexpected extra argument '{a}' for 'map inspect'"));
        }
        path = Some(PathBuf::from(a));
    }
    let path = path.ok_or_else(|| "missing required <file> argument for 'map inspect'".to_string())?;
    Ok(MapCommand::Inspect { path })
}

fn parse_tileset(args: &[String]) -> Result<MapCommand, String> {
    let mut out = None;
    let mut name = None;
    let mut image = None;
    let mut tile_w = None;
    let mut tile_h = None;
    let mut columns = None;
    let mut count = None;
    let mut margin = 0u32;
    let mut spacing = 0u32;
    let mut image_size = None;
    let mut solid_all = None;
    let mut solid_tiles = Vec::new();
    let mut material_all = None;
    let mut tile_materials = Vec::new();
    let mut emissive = None;
    let mut normals = None;
    let mut aseprite = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => name = Some(next_val(args, &mut i, "--name")?.to_string()),
            "--image" => image = Some(next_val(args, &mut i, "--image")?.to_string()),
            "--tile-w" => tile_w = Some(parse_u32(next_val(args, &mut i, "--tile-w")?, "--tile-w")?),
            "--tile-h" => tile_h = Some(parse_u32(next_val(args, &mut i, "--tile-h")?, "--tile-h")?),
            "--columns" => columns = Some(parse_u32(next_val(args, &mut i, "--columns")?, "--columns")?),
            "--count" => count = Some(parse_u32(next_val(args, &mut i, "--count")?, "--count")?),
            "--margin" => margin = parse_u32(next_val(args, &mut i, "--margin")?, "--margin")?,
            "--spacing" => spacing = parse_u32(next_val(args, &mut i, "--spacing")?, "--spacing")?,
            "--image-size" => image_size = Some(parse_pair_u32(next_val(args, &mut i, "--image-size")?, "--image-size")?),
            "--emissive" => emissive = Some(parse_f32(next_val(args, &mut i, "--emissive")?, "--emissive")?),
            "--normals" => normals = Some(next_val(args, &mut i, "--normals")?.to_string()),
            "--aseprite" => aseprite = Some(next_val(args, &mut i, "--aseprite")?.to_string()),
            "--solid" => {
                // Accept bare `--solid`, `--solid true|false`, or `--solid 0,1,2` (tile IDs).
                let next = args.get(i + 1).map(String::as_str);
                match next {
                    Some("true") => {
                        solid_all = Some(true);
                        i += 1;
                    }
                    Some("false") => {
                        solid_all = Some(false);
                        i += 1;
                    }
                    Some(v) if !v.starts_with('-') && v.split(',').all(|p| p.trim().parse::<u32>().is_ok()) => {
                        for p in v.split(',') {
                            solid_tiles.push(parse_u32(p.trim(), "--solid")?);
                        }
                        i += 1;
                    }
                    _ => {
                        solid_all = Some(true);
                    }
                }
            }
            "--material" => {
                let v = next_val(args, &mut i, "--material")?;
                if let Some((id_str, mat)) = v.split_once(':')
                    && let Ok(id) = id_str.trim().parse::<u32>()
                {
                    tile_materials.push((id, mat.to_string()));
                } else {
                    material_all = Some(v.to_string());
                }
            }
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map tileset'")),
            a => {
                if out.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'map tileset'"));
                }
                out = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }

    let out = out.ok_or_else(|| "missing required <out.tsj> argument for 'map tileset'".to_string())?;
    let name = name.ok_or_else(|| "missing required --name NAME for 'map tileset'".to_string())?;
    let image = image.ok_or_else(|| "missing required --image IMG for 'map tileset'".to_string())?;
    let tile_w = tile_w.ok_or_else(|| "missing required --tile-w W for 'map tileset'".to_string())?;
    let tile_h = tile_h.ok_or_else(|| "missing required --tile-h H for 'map tileset'".to_string())?;
    let columns = columns.ok_or_else(|| "missing required --columns C for 'map tileset'".to_string())?;
    let count = count.ok_or_else(|| "missing required --count N for 'map tileset'".to_string())?;

    Ok(MapCommand::Tileset(TilesetOpts {
        out,
        name,
        image,
        tile_w,
        tile_h,
        columns,
        count,
        margin,
        spacing,
        image_size,
        solid_all,
        solid_tiles,
        material_all,
        tile_materials,
        emissive,
        normals,
        aseprite,
    }))
}

fn parse_layer_prop_spec(spec: &str) -> Result<LayerPropSpec, String> {
    let (layer, kv) = spec
        .split_once(':')
        .ok_or_else(|| format!("invalid --layer-prop '{spec}': expected LAYER:KEY=VALUE"))?;
    let (name, value) = kv
        .split_once('=')
        .ok_or_else(|| format!("invalid --layer-prop '{spec}': expected LAYER:KEY=VALUE"))?;
    if layer.is_empty() || name.is_empty() {
        return Err(format!("invalid --layer-prop '{spec}': expected non-empty LAYER and KEY"));
    }
    Ok(LayerPropSpec {
        layer: layer.to_string(),
        name: name.to_string(),
        value: value.to_string(),
    })
}

fn parse_create(args: &[String]) -> Result<MapCommand, String> {
    let mut out = None;
    let mut width = None;
    let mut height = None;
    let mut tile_w = None;
    let mut tile_h = None;
    let mut tilesets = Vec::new();
    let mut layers = Vec::new();
    let mut layer_props = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--width" => width = Some(parse_u32(next_val(args, &mut i, "--width")?, "--width")?),
            "--height" => height = Some(parse_u32(next_val(args, &mut i, "--height")?, "--height")?),
            "--tile-w" => tile_w = Some(parse_u32(next_val(args, &mut i, "--tile-w")?, "--tile-w")?),
            "--tile-h" => tile_h = Some(parse_u32(next_val(args, &mut i, "--tile-h")?, "--tile-h")?),
            "--tileset" => {
                let spec = next_val(args, &mut i, "--tileset")?;
                let (fg_str, src) = spec
                    .split_once(':')
                    .ok_or_else(|| format!("invalid --tileset '{spec}': expected FIRST_GID:SOURCE"))?;
                let fg = parse_u32(fg_str.trim(), "--tileset firstgid")?;
                tilesets.push((fg, src.to_string()));
            }
            "--tile-layer" => {
                let name = next_val(args, &mut i, "--tile-layer")?.to_string();
                layers.push(LayerSpec::Tile { name, solid: false, terrain: false });
            }
            "--solid-layer" => {
                let name = next_val(args, &mut i, "--solid-layer")?.to_string();
                layers.push(LayerSpec::Tile { name, solid: true, terrain: false });
            }
            "--terrain-layer" => {
                let name = next_val(args, &mut i, "--terrain-layer")?.to_string();
                layers.push(LayerSpec::Tile { name, solid: false, terrain: true });
            }
            "--layer-prop" => {
                layer_props.push(parse_layer_prop_spec(next_val(args, &mut i, "--layer-prop")?)?);
            }
            "--object-layer" => {
                let name = next_val(args, &mut i, "--object-layer")?.to_string();
                layers.push(LayerSpec::Object { name });
            }
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map create'")),
            a => {
                if out.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'map create'"));
                }
                out = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }

    let out = out.ok_or_else(|| "missing required <out.tmj> argument for 'map create'".to_string())?;
    let width = width.ok_or_else(|| "missing required --width W for 'map create'".to_string())?;
    let height = height.ok_or_else(|| "missing required --height H for 'map create'".to_string())?;
    let tile_w = tile_w.ok_or_else(|| "missing required --tile-w TW for 'map create'".to_string())?;
    let tile_h = tile_h.ok_or_else(|| "missing required --tile-h TH for 'map create'".to_string())?;

    Ok(MapCommand::Create(CreateMapOpts {
        out,
        width,
        height,
        tile_w,
        tile_h,
        tilesets,
        layers,
        layer_props,
    }))
}

fn parse_world_map_spec(spec: &str) -> Result<WorldMapSpec, String> {
    let (left, last) = spec
        .rsplit_once(':')
        .ok_or_else(|| format!("invalid --map '{spec}': expected FILE:X,Y[:W,H]"))?;

    // Try FILE:X,Y:W,H first when left also contains ':' and both tails parse cleanly.
    if let Some((file_part, xy_part)) = left.rsplit_once(':')
        && let Ok(size) = parse_pair_u32(last, "--map size")
        && let Ok(pos) = parse_pair_f32(xy_part, "--map position")
    {
        return Ok(WorldMapSpec {
            file_name: file_part.to_string(),
            pos,
            size: Some(size),
        });
    }

    let pos = parse_pair_f32(last, "--map position")?;
    Ok(WorldMapSpec {
        file_name: left.to_string(),
        pos,
        size: None,
    })
}

fn parse_world(args: &[String]) -> Result<MapCommand, String> {
    let mut out = None;
    let mut maps = Vec::new();
    let mut only_adjacent = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--map" => maps.push(parse_world_map_spec(next_val(args, &mut i, "--map")?)?),
            "--only-adjacent" => only_adjacent = true,
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map world'")),
            a => {
                if out.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'map world'"));
                }
                out = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }

    let out = out.ok_or_else(|| "missing required <out.world> argument for 'map world'".to_string())?;
    if maps.is_empty() {
        return Err("missing required --map FILE:X,Y[:W,H] for 'map world'".into());
    }
    Ok(MapCommand::World { out, maps, only_adjacent })
}

fn parse_fill(args: &[String]) -> Result<MapCommand, String> {
    let mut map = None;
    let mut layer = None;
    let mut gid = None;
    let mut rects = Vec::new();
    let mut cells = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--layer" => layer = Some(next_val(args, &mut i, "--layer")?.to_string()),
            "--gid" => gid = Some(parse_u32(next_val(args, &mut i, "--gid")?, "--gid")?),
            "--rect" => rects.push(parse_rect_u32(next_val(args, &mut i, "--rect")?, "--rect")?),
            "--cell" => cells.push(parse_pair_u32(next_val(args, &mut i, "--cell")?, "--cell")?),
            a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map fill'")),
            a => {
                if map.is_some() {
                    return Err(format!("unexpected extra argument '{a}' for 'map fill'"));
                }
                map = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }

    let map = map.ok_or_else(|| "missing required <map.tmj> argument for 'map fill'".to_string())?;
    let layer = layer.ok_or_else(|| "missing required --layer NAME for 'map fill'".to_string())?;
    let gid = gid.ok_or_else(|| "missing required --gid N for 'map fill'".to_string())?;
    Ok(MapCommand::Fill(FillMapOpts { map, layer, gid, rects, cells }))
}

fn parse_layer_prop(args: &[String]) -> Result<MapCommand, String> {
    let mut map = None;
    let mut layer = None;
    let mut name = None;
    let mut value = None;
    let mut ty = PropTypeHint::Auto;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--layer" => layer = Some(next_val(args, &mut i, "--layer")?.to_string()),
            "--key" | "--name" => name = Some(next_val(args, &mut i, "--key")?.to_string()),
            "--value" => value = Some(next_val(args, &mut i, "--value")?.to_string()),
            "--type" => ty = PropTypeHint::parse(next_val(args, &mut i, "--type")?)?,
            a if a.starts_with('-') && !(map.is_some() && name.is_some() && value.is_none() && looks_like_negative_number(a)) => {
                return Err(format!("unknown option '{a}' for 'map layer-prop'"));
            }
            a => {
                if map.is_none() {
                    map = Some(PathBuf::from(a));
                } else if name.is_none() {
                    name = Some(a.to_string());
                } else if value.is_none() {
                    value = Some(a.to_string());
                } else {
                    return Err(format!("unexpected extra argument '{a}' for 'map layer-prop'"));
                }
            }
        }
        i += 1;
    }

    let map = map.ok_or_else(|| "missing required <map.tmj> argument for 'map layer-prop'".to_string())?;
    let layer = layer.ok_or_else(|| "missing required --layer NAME for 'map layer-prop'".to_string())?;
    let name = name.ok_or_else(|| "missing property <key> for 'map layer-prop'".to_string())?;
    let value = value.ok_or_else(|| "missing property <value> for 'map layer-prop'".to_string())?;
    Ok(MapCommand::LayerProp(LayerPropOpts { map, layer, name, value, ty }))
}

fn parse_object(args: &[String]) -> Result<MapCommand, String> {
    if args.len() < 2 {
        return Err("usage: voidlith map object <map.tmj> <add|rename|move|resize|delete|set-prop> ...".into());
    }
    let map = PathBuf::from(&args[0]);
    let op_name = args[1].as_str();
    let tail = &args[2..];

    let op = match op_name {
        "add" => {
            let mut class = None;
            let mut x = None;
            let mut y = None;
            let mut name = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--class" => class = Some(next_val(tail, &mut i, "--class")?.to_string()),
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--x" => x = Some(parse_f32(next_val(tail, &mut i, "--x")?, "--x")?),
                    "--y" => y = Some(parse_f32(next_val(tail, &mut i, "--y")?, "--y")?),
                    "--at" => {
                        let p = parse_pair_f32(next_val(tail, &mut i, "--at")?, "--at")?;
                        x = Some(p.x);
                        y = Some(p.y);
                    }
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map object add'")),
                    a => {
                        if class.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'map object add'"));
                        }
                        class = Some(a.to_string());
                    }
                }
                i += 1;
            }
            let class = class.ok_or_else(|| "missing <class> for 'map object add'".to_string())?;
            let x = x.ok_or_else(|| "missing required --x X for 'map object add'".to_string())?;
            let y = y.ok_or_else(|| "missing required --y Y for 'map object add'".to_string())?;
            ObjectOp::Add { class, at: Vec2::new(x, y), name }
        }
        "rename" => {
            let mut id = None;
            let mut name = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--id" => id = Some(parse_u32(next_val(tail, &mut i, "--id")?, "--id")?),
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map object rename'")),
                    a => {
                        if id.is_none() {
                            id = Some(parse_u32(a, "object id")?);
                        } else if name.is_none() {
                            name = Some(a.to_string());
                        } else {
                            return Err(format!("unexpected extra argument '{a}' for 'map object rename'"));
                        }
                    }
                }
                i += 1;
            }
            let id = id.ok_or_else(|| "missing object <id> for 'map object rename'".to_string())?;
            let name = name.ok_or_else(|| "missing object <name> for 'map object rename'".to_string())?;
            ObjectOp::Rename { id, name }
        }
        "move" => {
            let mut id = None;
            let mut x = None;
            let mut y = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--id" => id = Some(parse_u32(next_val(tail, &mut i, "--id")?, "--id")?),
                    "--x" => x = Some(parse_f32(next_val(tail, &mut i, "--x")?, "--x")?),
                    "--y" => y = Some(parse_f32(next_val(tail, &mut i, "--y")?, "--y")?),
                    "--to" => {
                        let p = parse_pair_f32(next_val(tail, &mut i, "--to")?, "--to")?;
                        x = Some(p.x);
                        y = Some(p.y);
                    }
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map object move'")),
                    a => {
                        if id.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'map object move'"));
                        }
                        id = Some(parse_u32(a, "object id")?);
                    }
                }
                i += 1;
            }
            let id = id.ok_or_else(|| "missing object <id> for 'map object move'".to_string())?;
            let x = x.ok_or_else(|| "missing required --x X for 'map object move'".to_string())?;
            let y = y.ok_or_else(|| "missing required --y Y for 'map object move'".to_string())?;
            ObjectOp::Move { id, to: Vec2::new(x, y) }
        }
        "resize" => {
            let mut id = None;
            let mut x = None;
            let mut y = None;
            let mut w = None;
            let mut h = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--id" => id = Some(parse_u32(next_val(tail, &mut i, "--id")?, "--id")?),
                    "--x" => x = Some(parse_f32(next_val(tail, &mut i, "--x")?, "--x")?),
                    "--y" => y = Some(parse_f32(next_val(tail, &mut i, "--y")?, "--y")?),
                    "--min" => {
                        let p = parse_pair_f32(next_val(tail, &mut i, "--min")?, "--min")?;
                        x = Some(p.x);
                        y = Some(p.y);
                    }
                    "--w" | "--width" => w = Some(parse_f32(next_val(tail, &mut i, "--w")?, "--w")?),
                    "--h" | "--height" => h = Some(parse_f32(next_val(tail, &mut i, "--h")?, "--h")?),
                    "--size" => {
                        let s = parse_pair_f32(next_val(tail, &mut i, "--size")?, "--size")?;
                        w = Some(s.x);
                        h = Some(s.y);
                    }
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map object resize'")),
                    a => {
                        if id.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'map object resize'"));
                        }
                        id = Some(parse_u32(a, "object id")?);
                    }
                }
                i += 1;
            }
            let id = id.ok_or_else(|| "missing object <id> for 'map object resize'".to_string())?;
            let w = w.ok_or_else(|| "missing required --w W for 'map object resize'".to_string())?;
            let h = h.ok_or_else(|| "missing required --h H for 'map object resize'".to_string())?;
            let min = match (x, y) {
                (Some(mx), Some(my)) => Some(Vec2::new(mx, my)),
                (None, None) => None,
                _ => return Err("both --x and --y must be given together for 'map object resize'".into()),
            };
            ObjectOp::Resize { id, min, size: Vec2::new(w, h) }
        }
        "delete" => {
            let mut id = None;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--id" => id = Some(parse_u32(next_val(tail, &mut i, "--id")?, "--id")?),
                    a if a.starts_with('-') => return Err(format!("unknown option '{a}' for 'map object delete'")),
                    a => {
                        if id.is_some() {
                            return Err(format!("unexpected extra argument '{a}' for 'map object delete'"));
                        }
                        id = Some(parse_u32(a, "object id")?);
                    }
                }
                i += 1;
            }
            let id = id.ok_or_else(|| "missing object <id> for 'map object delete'".to_string())?;
            ObjectOp::Delete { id }
        }
        "set-prop" => {
            let mut id = None;
            let mut name = None;
            let mut value = None;
            let mut ty = PropTypeHint::Auto;
            let mut i = 0;
            while i < tail.len() {
                match tail[i].as_str() {
                    "--id" => id = Some(parse_u32(next_val(tail, &mut i, "--id")?, "--id")?),
                    "--name" => name = Some(next_val(tail, &mut i, "--name")?.to_string()),
                    "--value" => value = Some(next_val(tail, &mut i, "--value")?.to_string()),
                    "--type" => ty = PropTypeHint::parse(next_val(tail, &mut i, "--type")?)?,
                    a if a.starts_with('-') && !(id.is_some() && name.is_some() && value.is_none() && looks_like_negative_number(a)) => {
                        return Err(format!("unknown option '{a}' for 'map object set-prop'"));
                    }
                    a => {
                        if id.is_none() {
                            id = Some(parse_u32(a, "object id")?);
                        } else if name.is_none() {
                            name = Some(a.to_string());
                        } else if value.is_none() {
                            value = Some(a.to_string());
                        } else {
                            return Err(format!("unexpected extra argument '{a}' for 'map object set-prop'"));
                        }
                    }
                }
                i += 1;
            }
            let id = id.ok_or_else(|| "missing object <id> for 'map object set-prop'".to_string())?;
            let name = name.ok_or_else(|| "missing property <name> for 'map object set-prop'".to_string())?;
            let value = value.ok_or_else(|| "missing property <value> for 'map object set-prop'".to_string())?;
            ObjectOp::SetProp { id, name, value, ty }
        }
        other => return Err(format!("unknown object action '{other}': expected add, rename, move, resize, delete, or set-prop")),
    };
    Ok(MapCommand::Object { map, op })
}

// ================================================================================================
// Execution & Output Schemas
// ================================================================================================

#[derive(Serialize)]
struct TiledInspectOutput<'a> {
    ok: bool,
    command: &'static str,
    #[serde(flatten)]
    inspection: &'a TiledInspection,
}

#[derive(Serialize)]
struct TilesetCreateOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    name: &'a str,
    image: &'a str,
    tile_size: [u32; 2],
    columns: u32,
    tile_count: u32,
}

#[derive(Serialize)]
struct MapTilesetSpecJson<'a> {
    first_gid: u32,
    source: &'a str,
}

#[derive(Serialize)]
struct MapCreateOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    size: [u32; 2],
    tile_size: [u32; 2],
    tilesets: Vec<MapTilesetSpecJson<'a>>,
    tile_layers: Vec<&'a str>,
    object_layers: Vec<&'a str>,
}

#[derive(Serialize)]
struct WorldMapOutJson<'a> {
    file_name: &'a str,
    pos: [f32; 2],
    size: Option<[u32; 2]>,
}

#[derive(Serialize)]
struct WorldCreateOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    maps: Vec<WorldMapOutJson<'a>>,
    only_show_adjacent_maps: bool,
}

#[derive(Serialize)]
struct MapFillOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    layer: &'a str,
    gid: u32,
    cells_written: usize,
}

#[derive(Serialize)]
struct MapLayerPropOutput<'a> {
    ok: bool,
    command: &'static str,
    path: String,
    layer: &'a str,
    name: &'a str,
    changed: bool,
}

#[derive(Serialize)]
struct MapObjectOutput<'a> {
    ok: bool,
    command: &'static str,
    action: &'static str,
    path: String,
    id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    changed: bool,
}

pub fn run(cmd: &MapCommand, mode: OutputMode) -> i32 {
    match cmd {
        MapCommand::Inspect { path } => run_inspect(path, mode),
        MapCommand::Tileset(opts) => run_tileset(opts, mode),
        MapCommand::Create(opts) => run_create(opts, mode),
        MapCommand::World { out, maps, only_adjacent } => run_world(out, maps, *only_adjacent, mode),
        MapCommand::Fill(opts) => run_fill(opts, mode),
        MapCommand::LayerProp(opts) => run_layer_prop(opts, mode),
        MapCommand::Object { map, op } => run_object(map, op, mode),
    }
}

fn run_inspect(path: &Path, mode: OutputMode) -> i32 {
    let inspection = match inspect_tiled(path) {
        Ok(i) => i,
        Err(err) => {
            output::print_error(mode, "map inspect", &err);
            return 1;
        }
    };

    match mode {
        OutputMode::Json => output::print_json(&TiledInspectOutput {
            ok: true,
            command: "map inspect",
            inspection: &inspection,
        }),
        OutputMode::Human => match &inspection {
            TiledInspection::Map(out) => {
                println!("File:          {}", out.path);
                println!("Kind:          Tiled map");
                println!(
                    "Size:          {}x{} tiles ({}x{} px, tile {}x{})",
                    out.size[0], out.size[1], out.pixel_size[0], out.pixel_size[1], out.tile_size[0], out.tile_size[1]
                );
                println!("Tilesets ({}):", out.tilesets.len());
                for ts in &out.tilesets {
                    let src = ts.source.as_deref().or(ts.image.as_deref()).unwrap_or("(embedded)");
                    println!("  firstgid={} {} ({} tiles)", ts.first_gid, src, ts.tile_count);
                }
                println!("Tile layers ({}):", out.tile_layers.len());
                for l in &out.tile_layers {
                    println!("  {} (visible={}, non_empty={})", l.name, l.visible, l.non_empty_cells);
                }
                println!("Object layers ({}):", out.object_layers.len());
                for ol in &out.object_layers {
                    println!("  {} ({} objects)", ol.name, ol.object_count);
                }
                println!("Objects ({}):", out.objects.len());
                for o in &out.objects {
                    let name_part = if o.name.is_empty() { String::new() } else { format!(" name={:?}", o.name) };
                    println!(
                        "  #{} [{}] layer={}{} pos={},{} size={}x{}",
                        o.id, o.class, o.layer, name_part, o.pos[0], o.pos[1], o.size[0], o.size[1]
                    );
                }
            }
            TiledInspection::Tileset(out) => {
                println!("File:          {}", out.path);
                println!("Kind:          Tiled tileset");
                println!("Image:         {}", out.image.as_deref().unwrap_or("(collection)"));
                if let Some([tw, th]) = out.tile_size {
                    println!("Tiles:         {} ({}x{} px)", out.tile_count, tw, th);
                } else {
                    println!("Tiles:         {}", out.tile_count);
                }
                if !out.tiles.is_empty() {
                    println!("Annotated tiles ({}):", out.tiles.len());
                    for t in &out.tiles {
                        println!("  tile {}: {} props, {} anim frames, {} collision boxes", t.id, t.properties.len(), t.animation_frames, t.collision_boxes);
                    }
                }
            }
            TiledInspection::World(out) => {
                println!("File:          {}", out.path);
                println!("Kind:          Tiled world");
                println!("Maps ({}):", out.maps.len());
                for m in &out.maps {
                    println!("  {} at ({}, {})", m.path, m.pos[0], m.pos[1]);
                }
            }
        },
    }
    0
}

fn run_tileset(opts: &TilesetOpts, mode: OutputMode) -> i32 {
    let mut b = TilesetBuilder::from_image(opts.name.as_str(), opts.image.as_str(), opts.tile_w, opts.tile_h, opts.columns, opts.count)
        .margin(opts.margin)
        .spacing(opts.spacing);
    if let Some((w, h)) = opts.image_size {
        b = b.image_size(w, h);
    }
    if let Some(s) = opts.solid_all {
        b = b.solid(s);
    }
    for &id in &opts.solid_tiles {
        b = b.tile_solid(id, true);
    }
    if let Some(mat) = opts.material_all.as_deref() {
        b = b.material(mat);
    }
    for (id, mat) in &opts.tile_materials {
        b = b.tile_material(*id, mat.as_str());
    }
    if let Some(e) = opts.emissive {
        b = b.emissive(e);
    }
    if let Some(n) = opts.normals.as_deref() {
        b = b.normals(n);
    }
    if let Some(a) = opts.aseprite.as_deref() {
        b = b.aseprite(a);
    }

    if let Err(err) = b.write(&opts.out) {
        output::print_error(mode, "map tileset", &err);
        return 1;
    }

    let out = TilesetCreateOutput {
        ok: true,
        command: "map tileset",
        path: opts.out.display().to_string(),
        name: opts.name.as_str(),
        image: opts.image.as_str(),
        tile_size: [opts.tile_w, opts.tile_h],
        columns: opts.columns,
        tile_count: opts.count,
    };
    match mode {
        OutputMode::Json => output::print_json(&out),
        OutputMode::Human => println!(
            "wrote {} ({} tiles, {}x{}, image {})",
            out.path, opts.count, opts.tile_w, opts.tile_h, opts.image
        ),
    }
    0
}

fn run_create(opts: &CreateMapOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<MapCreateOutput<'_>, String> {
        let tile_layer_names: Vec<&str> = opts
            .layers
            .iter()
            .filter_map(|l| match l {
                LayerSpec::Tile { name, .. } => Some(name.as_str()),
                LayerSpec::Object { .. } => None,
            })
            .collect();
        for lp in &opts.layer_props {
            if !tile_layer_names.contains(&lp.layer.as_str()) {
                return Err(format!("--layer-prop '{}': no tile layer named '{}' in this map", lp.name, lp.layer));
            }
        }

        let dir = opts.out.parent().unwrap_or(Path::new(""));
        let schema = TiledSchema::for_dir(dir)?;
        let mut b = TiledMapBuilder::new(opts.width, opts.height, opts.tile_w, opts.tile_h);
        for (fg, src) in &opts.tilesets {
            b = b.external_tileset(*fg, src.as_str());
        }
        let mut tile_layers = Vec::new();
        let mut object_layers = Vec::new();
        for layer in &opts.layers {
            match layer {
                LayerSpec::Tile { name, solid, terrain } => {
                    let mut tl = TileLayerBuilder::new(name.as_str(), opts.width, opts.height);
                    if *solid {
                        tl = tl.solid(true);
                    }
                    if *terrain {
                        tl = tl.terrain(true);
                    }
                    for lp in opts.layer_props.iter().filter(|p| p.layer == *name) {
                        let prop = schema.parse_prop(Some("tile_layer"), &lp.name, None, &lp.value, PropTypeHint::Auto)?;
                        tl = tl.property(lp.name.as_str(), prop);
                    }
                    b = b.tile_layer(tl);
                    tile_layers.push(name.as_str());
                }
                LayerSpec::Object { name } => {
                    b = b.object_layer(ObjectLayerBuilder::new(name.as_str()));
                    object_layers.push(name.as_str());
                }
            }
        }

        b.write(&opts.out)?;
        Ok(MapCreateOutput {
            ok: true,
            command: "map create",
            path: opts.out.display().to_string(),
            size: [opts.width, opts.height],
            tile_size: [opts.tile_w, opts.tile_h],
            tilesets: opts.tilesets.iter().map(|(fg, s)| MapTilesetSpecJson { first_gid: *fg, source: s.as_str() }).collect(),
            tile_layers,
            object_layers,
        })
    })();

    match res {
        Ok(out) => {
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!(
                    "wrote {} ({}x{} tiles, tile {}x{}, {} tile layers, {} object layers)",
                    out.path,
                    opts.width,
                    opts.height,
                    opts.tile_w,
                    opts.tile_h,
                    out.tile_layers.len(),
                    out.object_layers.len()
                ),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "map create", &err);
            1
        }
    }
}

fn run_world(out_path: &Path, maps: &[WorldMapSpec], only_adjacent: bool, mode: OutputMode) -> i32 {
    let mut b = TiledWorldBuilder::new().only_show_adjacent_maps(only_adjacent);
    for m in maps {
        b = match m.size {
            Some(sz) => b.map_sized(m.file_name.as_str(), m.pos, sz),
            None => b.map(m.file_name.as_str(), m.pos),
        };
    }

    if let Err(err) = b.write(out_path) {
        output::print_error(mode, "map world", &err);
        return 1;
    }

    let out = WorldCreateOutput {
        ok: true,
        command: "map world",
        path: out_path.display().to_string(),
        maps: maps
            .iter()
            .map(|m| WorldMapOutJson {
                file_name: m.file_name.as_str(),
                pos: [m.pos.x, m.pos.y],
                size: m.size.map(|(w, h)| [w, h]),
            })
            .collect(),
        only_show_adjacent_maps: only_adjacent,
    };
    match mode {
        OutputMode::Json => output::print_json(&out),
        OutputMode::Human => println!("wrote {} ({} maps)", out.path, out.maps.len()),
    }
    0
}

fn run_fill(opts: &FillMapOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<usize, String> {
        let text = std::fs::read_to_string(&opts.map).map_err(|e| format!("{}: {e}", opts.map.display()))?;
        let filled = fill_map_layer(&opts.map, &text, &opts.layer, opts.gid, &opts.rects, &opts.cells)?;
        std::fs::write(&opts.map, filled.text).map_err(|e| format!("{}: {e}", opts.map.display()))?;
        Ok(filled.cells_written)
    })();

    match res {
        Ok(cells_written) => {
            let out = MapFillOutput {
                ok: true,
                command: "map fill",
                path: opts.map.display().to_string(),
                layer: opts.layer.as_str(),
                gid: opts.gid,
                cells_written,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("updated {} (layer '{}', gid={}, {cells_written} cells)", out.path, opts.layer, opts.gid),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "map fill", &err);
            1
        }
    }
}

fn run_layer_prop(opts: &LayerPropOpts, mode: OutputMode) -> i32 {
    let res = (|| -> Result<bool, String> {
        let text = std::fs::read_to_string(&opts.map).map_err(|e| format!("{}: {e}", opts.map.display()))?;
        let outcome = set_map_layer_property_text(&opts.map, &text, &opts.layer, &opts.name, &opts.value, opts.ty)?;
        if outcome.changed {
            std::fs::write(&opts.map, &outcome.text).map_err(|e| format!("{}: {e}", opts.map.display()))?;
        }
        Ok(outcome.changed)
    })();

    match res {
        Ok(changed) => {
            let out = MapLayerPropOutput {
                ok: true,
                command: "map layer-prop",
                path: opts.map.display().to_string(),
                layer: opts.layer.as_str(),
                name: opts.name.as_str(),
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!(
                    "{} {} (layer '{}' prop '{}')",
                    if changed { "updated" } else { "unchanged" },
                    out.path,
                    opts.layer,
                    opts.name
                ),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "map layer-prop", &err);
            1
        }
    }
}

fn run_object(map_path: &Path, op: &ObjectOp, mode: OutputMode) -> i32 {
    let res = (|| -> Result<(&'static str, u32, Option<&str>, bool), String> {
        let text = std::fs::read_to_string(map_path).map_err(|e| format!("{}: {e}", map_path.display()))?;
        let (action, obj_name, outcome) = match op {
            ObjectOp::Add { class, at, name } => {
                let edit = MapEdit::Add { class: class.clone(), at: *at, name: name.clone() };
                ("add", name.as_deref(), edit_map_outcome(map_path, &text, &edit)?)
            }
            ObjectOp::Rename { id, name } => {
                let edit = MapEdit::Rename { id: *id, name: name.clone() };
                ("rename", Some(name.as_str()), edit_map_outcome(map_path, &text, &edit)?)
            }
            ObjectOp::Move { id, to } => {
                let edit = MapEdit::Move { id: *id, to: *to };
                ("move", None, edit_map_outcome(map_path, &text, &edit)?)
            }
            ObjectOp::Resize { id, min, size } => {
                let edit = MapEdit::Resize { id: *id, min: *min, size: *size };
                ("resize", None, edit_map_outcome(map_path, &text, &edit)?)
            }
            ObjectOp::Delete { id } => {
                let edit = MapEdit::Delete { id: *id };
                ("delete", None, edit_map_outcome(map_path, &text, &edit)?)
            }
            ObjectOp::SetProp { id, name, value, ty } => (
                "set-prop",
                None,
                set_map_object_property_text(map_path, &text, *id, name, value, *ty)?,
            ),
        };

        TiledMap::parse(map_path, &outcome.text)?;
        if outcome.changed {
            std::fs::write(map_path, &outcome.text).map_err(|e| format!("{}: {e}", map_path.display()))?;
        }
        Ok((action, outcome.object_id.unwrap_or(0), obj_name, outcome.changed))
    })();

    match res {
        Ok((action, id, name, changed)) => {
            let out = MapObjectOutput {
                ok: true,
                command: "map object",
                action,
                path: map_path.display().to_string(),
                id,
                name,
                changed,
            };
            match mode {
                OutputMode::Json => output::print_json(&out),
                OutputMode::Human => println!("{} {} (object {action} #{id})", if changed { "updated" } else { "unchanged" }, out.path),
            }
            0
        }
        Err(err) => {
            output::print_error(mode, "map object", &err);
            1
        }
    }
}
