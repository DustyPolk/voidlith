//! Pure-CPU Tiled map and tileset parsing (`.tmj`, `.tmx`, `.tsj`, `.tsx`, `.world`) and
//! terrain-layer image composition. Touches no GPU or `Renderer` state.

mod build;
mod inspect;
mod pattern;
mod read;
mod schema;
#[doc(hidden)]
pub mod terrain;
mod world;
mod write;
mod xml;

pub use build::{ObjectLayerBuilder, TileLayerBuilder, TiledMapBuilder, TiledObjectBuilder, TiledWorldBuilder, TilesetBuilder};
pub use inspect::{
    MapInspection, ObjectLayerSummary, ObjectSummary, PropSummary, TileLayerSummary, TileMetaSummary, TiledInspection, TilesetInspection, TilesetRefSummary, WorldInspection, WorldMapSummary,
    inspect_tiled, summarize_map, summarize_tileset, summarize_world,
};
pub use read::{Chunk, Frame, Gid, ImageLayer, ImageRect, Look, ObjectLayer, Tile, TileLayer, TileShape, TiledMap, TiledObject, Tileset, parse_color, property};
pub use schema::{EncodedProp, PropTypeHint, TiledSchema, class_member, class_member_in, enum_values, format_tiled_color, object_classes, object_classes_in, parse_tiled_color};
pub use world::{TiledWorld, WorldMap};
pub use write::{
    LayerFillResult, MapEdit, MapEditOutcome, edit_map, edit_map_outcome, edit_map_with_schema, editable, fill_map_layer, next_object_id, set_map_layer_property, set_map_layer_property_text,
    set_map_object_property_text, set_map_object_property_text_with_schema,
};

use crate::assets::decode::{Normals, RawAuxLayers, decode_png};
use crate::world::tile_mask::RawMask;
use crate::world::tilemap::{FLIP_D, FLIP_H, FLIP_V, MapObject, ObjectPicture, Prop};
use glam::Vec2;
use std::path::{Path, PathBuf};

/// One tile's picture, RGBA.
#[doc(hidden)]
#[derive(Clone)]
pub struct TileImage {
    pub size: (u32, u32),
    pub pixels: Vec<u8>,
    /// Per-pixel lighting data from the image's side files or the tileset's Aseprite file.
    pub aux: Option<Vec<u8>>,
}

/// A tileset's tiles decoded: every tile cut out of its image, nothing uploaded yet.
#[doc(hidden)]
#[derive(Clone)]
pub struct TilesetArt {
    /// The file the tileset is in or shows, for a message that names a tile.
    pub label: String,
    pub first_gid: u32,
    /// One past the largest tile id: the gids from `first_gid` to `first_gid + count` are
    /// this tileset's.
    pub count: u32,
    /// Each tile's picture, by id: all of them for a tileset made from one image; in an image
    /// collection, `None` for an id it has no tile for (one deleted in Tiled).
    pub images: Vec<Option<TileImage>>,
    pub solid: Vec<bool>,
    /// Per tile, the name its `material` property gives, or its tileset's: what a terrain
    /// layer makes the tile's pixels of.
    pub materials: Vec<Option<String>>,
    /// Glow strength per tile, 0 to 1, from the `emissive` property.
    pub emissive: Vec<f32>,
    /// Tiled's tile animations: a tile, and its frames as (tile, duration in ms), all by
    /// their ids in this tileset.
    pub animations: Vec<(u32, Vec<(u32, u32)>)>,
    /// Per tile, its collision shapes from Tiled's collision editor; empty for a tile with
    /// none. A tile object collides by their boxes (`TileShape::bounds`).
    pub shapes: Vec<Vec<TileShape>>,
    /// Per tile, the pixels its shapes cover, for a still tile whose shapes have an area;
    /// `None` for a tile that collides by its cell (SPEC 8.8).
    pub masks: Vec<Option<RawMask>>,
    /// Per tile, whether the tile or its tileset has the property `passable`: it never
    /// collides, whatever `solid` says.
    pub passable: Vec<bool>,
}

#[doc(hidden)]
#[derive(Clone)]
pub struct RawLayer {
    pub name: String,
    pub depth: Option<u8>,
    /// Its place among the map's tile and object layers, in file order, which sets its
    /// depth when it has no `layer` property.
    pub slot: usize,
    pub solid: bool,
    /// Whether the layer has the property `passable`: no cell of it collides, whatever `solid`
    /// says.
    pub passable: bool,
    /// One for a fixed-size map, covering it; any number for an infinite map.
    pub chunks: Vec<Chunk>,
    /// Tiled's `parallaxx`/`parallaxy` (1 when left out), `offsetx`/`offsety` (0), `opacity`
    /// and `visible`, each combined with those of the groups the layer is in.
    pub look: Look,
    /// The WGSL file of the layer's custom material, from its `material` property (a file or
    /// text property, relative to the map's folder).
    pub material: Option<PathBuf>,
}

/// An image layer with its picture decoded, nothing uploaded yet.
#[doc(hidden)]
#[derive(Clone)]
pub struct RawImage {
    pub name: String,
    pub depth: Option<u8>,
    /// As `RawLayer::slot`.
    pub slot: usize,
    pub look: Look,
    /// Repeated along x, and along y.
    pub repeat: (bool, bool),
    pub size: (u32, u32),
    /// RGBA, with the layer's `transparentcolor` made clear.
    pub pixels: Vec<u8>,
}

/// An object layer: its depth, from its `layer` property or its place, whether it is
/// y-sorted (`ysort`), and whether Tiled sorts its objects by their bottom edge to draw them
/// (`draworder` `topdown`, the default) rather than in file order (`index`).
#[doc(hidden)]
#[derive(Clone)]
pub struct ObjectLayerDraw {
    pub depth: Option<u8>,
    pub slot: usize,
    pub ysort: bool,
    pub topdown: bool,
}

/// A whole map read into memory and decoded.
#[doc(hidden)]
#[derive(Clone)]
pub struct Parsed {
    /// The map coordinates of its top-left cell: (0, 0), or for an infinite map the corner of
    /// its chunks, which can be negative.
    pub start: (i32, i32),
    pub size: (u32, u32),
    pub tile: (u32, u32),
    pub tilesets: Vec<TilesetArt>,
    pub layers: Vec<RawLayer>,
    /// The layers with the property `terrain`, left out of `layers` so that they are not
    /// drawn as tiles. A level makes its terrain of them (`terrain`).
    pub terrain_layers: Vec<RawLayer>,
    /// The map's image layers with their pictures decoded, in file order.
    pub images: Vec<RawImage>,
    /// Messages for what the loader left out while it read the map, such as an image layer whose
    /// picture could not be read. The caller reports them.
    pub notes: Vec<String>,
    /// Positions are relative to the map's cell (0, 0). Each with its raw gid, 0 for an
    /// object that is not a tile, and its object layer.
    pub objects: Vec<(MapObject, u32, usize)>,
    pub object_layers: Vec<ObjectLayerDraw>,
    /// Every file the map was read from: the map, external tilesets, tileset images and the
    /// side files of their lighting data.
    pub files: Vec<PathBuf>,
}

impl Parsed {
    /// The map's objects of a class, in file order, placed relative to the map's cell (0, 0).
    #[doc(hidden)]
    pub fn objects_of_class<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a MapObject> {
        self.objects.iter().map(|(o, ..)| o).filter(move |o| o.class == class)
    }
}

fn flag(props: &[(String, Prop)], name: &str) -> bool {
    matches!(property(props, name), Some(Prop::Bool(true)))
}

/// A number property clamped to 0..1, or 0 when it is absent.
fn unit(props: &[(String, Prop)], name: &str) -> f32 {
    match property(props, name) {
        Some(Prop::Number(n)) => (*n as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// A layer's depth from its integer property `layer`, if it has one that is not negative:
/// -1, the project's default, leaves the depth to the layer's place.
fn depth(props: &[(String, Prop)]) -> Option<u8> {
    match property(props, "layer") {
        Some(Prop::Number(n)) if *n >= 0.0 => Some(*n as u8),
        _ => None,
    }
}

/// Copies the `size` rectangle at `at` out of an RGBA image `width` pixels wide. The caller
/// has checked that it lies inside.
fn cut(px: &[u8], width: u32, at: (u32, u32), size: (u32, u32)) -> Vec<u8> {
    let row = (size.0 * 4) as usize;
    let mut out = vec![0u8; row * size.1 as usize];
    for y in 0..size.1 {
        let src = (((at.1 + y) * width + at.0) * 4) as usize;
        out[y as usize * row..][..row].copy_from_slice(&px[src..src + row]);
    }
    out
}

/// Parses a tileset or tile's optional `normals` string property.
fn normals_prop(props: &[(String, Prop)]) -> Result<Option<Normals>, String> {
    match property(props, "normals") {
        None => Ok(None),
        Some(Prop::Text(text)) => Ok(Some(Normals::parse(text)?)),
        Some(_) => Err("the property normals must be a string".into()),
    }
}

/// A tile or tileset's optional `material` string property: the name of a terrain material.
/// Empty text is no name.
fn material_name(props: &[(String, Prop)]) -> Result<Option<String>, String> {
    match property(props, "material") {
        None => Ok(None),
        Some(Prop::Text(name)) => Ok(Some(name.trim().to_string()).filter(|n| !n.is_empty())),
        Some(_) => Err("the property material of a tile or tileset must be a string".into()),
    }
}

/// A tileset's tiles cut out of their images, each with its part of the image's lighting
/// data: from the Aseprite file the tileset's property `aseprite` names, for a tileset made
/// from one image; otherwise from the image's side files, with per-tile automatic normal
/// generation (`normals`).
fn decode_tileset(ts: &Tileset, files: &mut Vec<PathBuf>) -> Result<TilesetArt, String> {
    let aseprite = match property(&ts.properties, "aseprite") {
        Some(Prop::File(p)) if !p.as_os_str().is_empty() => Some(p.clone()),
        Some(Prop::Text(t)) if !t.is_empty() => Some(ts.dir.join(t)),
        _ => None,
    };
    let default_normals = normals_prop(&ts.properties)?.unwrap_or(Normals::Flat);
    let mut tile_normals = vec![default_normals; ts.tiles.len()];
    for (id, tile) in ts.tiles.iter().enumerate() {
        if let Some(n) = tile.as_ref().map(|t| normals_prop(&t.properties)).transpose()?.flatten() {
            tile_normals[id] = n;
        }
    }
    let mut images: Vec<Option<TileImage>> = Vec::with_capacity(ts.tiles.len());
    let sheet = match &ts.image {
        Some(image) => {
            let (iw, ih, px) = decode_png(image)?;
            let layers = RawAuxLayers::load(image, (iw, ih), aseprite.as_deref(), files)?;
            Some((iw, px, layers))
        }
        None if aseprite.is_some() => return Err("the property aseprite lights a tileset made from one image; an image collection takes side files".into()),
        None => None,
    };
    for (id, tile) in ts.tiles.iter().enumerate() {
        let Some(r) = tile.as_ref().map(|t| &t.image) else {
            images.push(None);
            continue;
        };
        let (x, y, w, h) = (r.x, r.y, r.w, r.h);
        let own;
        let (iw, px, layers) = match &sheet {
            Some((iw, px, layers)) => (*iw, px, layers),
            None => {
                let (iw, ih, px) = decode_png(&r.path)?;
                let layers = RawAuxLayers::load(&r.path, (iw, ih), None, files)?;
                own = (px, layers);
                (iw, &own.0, &own.1)
            }
        };
        let pixels = cut(px, iw, (x, y), (w, h));
        let aux = layers.slice(Some(&pixels), (x, y, x + w, y + h), tile_normals[id]);
        images.push(Some(TileImage { size: (w, h), pixels, aux }));
    }
    let count = images.len();
    let mut materials = vec![material_name(&ts.properties)?; count];
    let mut solid = vec![flag(&ts.properties, "solid"); count];
    let mut emissive = vec![unit(&ts.properties, "emissive"); count];
    let mut animations = Vec::new();
    let mut shapes = vec![Vec::new(); count];
    let mut masks = vec![None; count];
    let mut passable = vec![flag(&ts.properties, "passable"); count];
    for (id, tile) in ts.tiles.iter().enumerate() {
        let Some(t) = tile else { continue };
        solid[id] |= flag(&t.properties, "solid");
        if let Some(own) = material_name(&t.properties)? {
            materials[id] = Some(own);
        }
        if t.prop("emissive").is_some() {
            emissive[id] = unit(&t.properties, "emissive");
        }
        if !t.animation.is_empty() {
            animations.push((id as u32, t.animation.iter().map(|f| (f.tile, f.ms)).collect()));
        }
        passable[id] |= flag(&t.properties, "passable");
        shapes[id] = t.collision.clone();
        if t.animation.is_empty() {
            masks[id] = images[id].as_ref().and_then(|image| rasterise(&t.collision, image.size));
        }
    }
    Ok(TilesetArt { label: ts.source.iter().chain(&ts.image).next().and_then(|p| p.file_name()).map_or_else(String::new, |n| n.to_string_lossy().into_owned()), first_gid: ts.first_gid, count: count as u32, images, solid, materials, emissive, animations, shapes, masks, passable })
}

/// The pixels of a tile picture `size` that its collision `shapes` cover: a pixel is solid
/// when its centre is inside a shape (by the even-odd rule for a polygon), and a pixel in two
/// shapes is solid. `None` when no shape has an area, so that the tile stays a whole cell.
fn rasterise(shapes: &[TileShape], size: (u32, u32)) -> Option<RawMask> {
    let areas: Vec<&TileShape> = shapes.iter().filter(|s| !matches!(s, TileShape::Line { .. })).collect();
    if areas.is_empty() {
        return None;
    }
    let mut mask = RawMask::empty(size);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let centre = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            if areas.iter().any(|shape| inside(shape, centre)) {
                mask.set(x, y);
            }
        }
    }
    Some(mask)
}

/// Whether `p` is inside `shape`: a rectangle holds its top and left edges and not its bottom
/// and right; a polygon is tested by the even-odd rule, counting the edges to the right of `p`.
fn inside(shape: &TileShape, p: Vec2) -> bool {
    match shape {
        TileShape::Rect { min, max } => p.x >= min.x && p.x < max.x && p.y >= min.y && p.y < max.y,
        TileShape::Polygon { points, .. } => {
            let mut odd = false;
            let mut before = *points.last().unwrap_or(&p);
            for &now in points {
                if (now.y > p.y) != (before.y > p.y) && p.x < before.x + (p.y - before.y) / (now.y - before.y) * (now.x - before.x) {
                    odd = !odd;
                }
                before = now;
            }
            odd
        }
        TileShape::Line { .. } => false,
    }
}

/// Reads a map and everything it refers to (`TiledMap::read`) and decodes its pictures.
/// Touches no GPU state, so a bad file changes nothing.
#[doc(hidden)]
pub fn parse(path: &Path) -> Result<Parsed, String> {
    let map = TiledMap::read(path)?;
    let err = |m: String| format!("{}: {m}", path.display());
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut files = map.files;
    let tilesets = map.tilesets.iter().map(|t| decode_tileset(t, &mut files)).collect::<Result<Vec<_>, _>>().map_err(err)?;
    let (terrain_layers, layers): (Vec<_>, Vec<_>) = map
        .layers
        .into_iter()
        .map(|l| {
            let material = match property(&l.properties, "material") {
                Some(Prop::Text(file)) if !file.is_empty() => Some(dir.join(file)),
                Some(Prop::File(file)) if !file.as_os_str().is_empty() => Some(file.clone()),
                _ => None,
            };
            (flag(&l.properties, "terrain"), RawLayer { depth: depth(&l.properties), solid: flag(&l.properties, "solid"), passable: flag(&l.properties, "passable"), name: l.name, slot: l.slot, chunks: l.chunks, look: l.look, material })
        })
        .partition(|(terrain, _)| *terrain);
    let strip = |v: Vec<(bool, RawLayer)>| v.into_iter().map(|(_, l)| l).collect::<Vec<_>>();
    let (terrain_layers, layers) = (strip(terrain_layers), strip(layers));
    let (mut images, mut notes) = (Vec::with_capacity(map.image_layers.len()), Vec::new());
    for l in map.image_layers {
        match decode_png(&l.image) {
            Ok((w, h, mut pixels)) => {
                if let Some(key) = l.transparent {
                    pixels.chunks_exact_mut(4).filter(|p| p[..3] == key).for_each(|p| p.copy_from_slice(&[0; 4]));
                }
                images.push(RawImage { depth: depth(&l.properties), name: l.name, slot: l.slot, look: l.look, repeat: l.repeat, size: (w, h), pixels });
            }
            Err(e) => notes.push(format!("image layer '{}' is not drawn: {e}", l.name)),
        }
    }
    let objects = map
        .objects
        .into_iter()
        .map(|o| {
            let layer = &map.object_layers[o.layer];
            let drawn = layer.look.visible && !matches!(layer.prop("draw"), Some(Prop::Bool(false))) && o.visible;
            let object = MapObject { id: o.id, name: o.name, class: o.class, pos: o.pos, size: o.size, props: o.properties, rotation: o.rotation, drawn, opacity: layer.look.opacity, tint: layer.look.tint, points: o.points, closed: o.closed, ..Default::default() };
            (object, o.gid.0, o.layer)
        })
        .collect();
    let object_layers = map.object_layers.iter().map(|l| ObjectLayerDraw { depth: depth(&l.properties), slot: l.slot, ysort: flag(&l.properties, "ysort"), topdown: l.topdown }).collect();
    Ok(Parsed { start: map.start, size: map.size, tile: map.tile, tilesets, layers, terrain_layers, images, notes, objects, object_layers, files })
}

/// Nearest-pixel stretch and mirror, so that a Moving Solid made of a tile object has the
/// picture Tiled shows.
#[doc(hidden)]
pub fn stretched(pixels: &[u8], (w, h): (u32, u32), size: Vec2, (flip_x, flip_y): (bool, bool)) -> ObjectPicture {
    let (sw, sh) = ((size.x.round() as u32).clamp(1, 4096), (size.y.round() as u32).clamp(1, 4096));
    let mut rgba = Vec::with_capacity((sw * sh * 4) as usize);
    for y in 0..sh {
        let sy = ((y * h + h / 2) / sh).min(h - 1);
        let sy = if flip_y { h - 1 - sy } else { sy };
        for x in 0..sw {
            let sx = ((x * w + w / 2) / sw).min(w - 1);
            let sx = if flip_x { w - 1 - sx } else { sx };
            let at = ((sy * w + sx) * 4) as usize;
            rgba.extend_from_slice(&pixels[at..at + 4]);
        }
    }
    ObjectPicture { width: sw, height: sh, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_path(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
    }

    fn summary(p: &Parsed) -> String {
        let mut out = format!("start {:?} size {:?} tile {:?} ts {}\n", p.start, p.size, p.tile, p.tilesets.len());
        for ts in &p.tilesets {
            out += &format!("ts first {} count {} anims {:?} shapes {}\n", ts.first_gid, ts.count, ts.animations, ts.shapes.iter().map(Vec::len).sum::<usize>());
        }
        for l in &p.layers {
            out += &format!(
                "layer {} depth {:?} solid {} vis {} op {} par {:?} off {:?} chunks {}\n",
                l.name,
                l.depth,
                l.solid,
                l.look.visible,
                l.look.opacity,
                l.look.parallax,
                l.look.offset,
                l.chunks.len()
            );
            for c in &l.chunks {
                out += &format!("  chunk {:?} {:?} {:?}\n", c.at, c.size, c.gids);
            }
        }
        for (o, gid, ol) in &p.objects {
            let mut props = o.props.clone();
            props.sort_by(|a, b| a.0.cmp(&b.0));
            out += &format!("obj {} class {} pos {} size {} gid {gid} ol {ol} props {props:?}\n", o.name, o.class, o.pos, o.size);
        }
        out
    }

    #[test]
    fn parse_all_eleven_tiled_formats_identically_without_gpu() {
        const FORMATS: &[&str] = &[
            "map_csv.tmj", "map_base64.tmj", "map_zlib.tmj", "map_gzip.tmj", "map_zstd.tmj",
            "map_csv.tmx", "map_base64.tmx", "map_zlib.tmx", "map_gzip.tmx", "map_zstd.tmx",
            "map_xml.tmx",
        ];
        let dir = workspace_path("tests/assets/tiled");
        let first = summary(&parse(&dir.join(FORMATS[0])).unwrap());
        for name in &FORMATS[1..] {
            let got = summary(&parse(&dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")));
            assert_eq!(got, first, "{name} parsed differently from {}", FORMATS[0]);
        }
    }

    #[test]
    fn parse_groups_templates_and_image_collections_without_gpu() {
        let dir = workspace_path("tests/assets/tiled/groups");
        let tmj = parse(&dir.join("groups.tmj")).unwrap();
        let tmx = parse(&dir.join("groups.tmx")).unwrap();
        assert_eq!(summary(&tmj), summary(&tmx));
        assert!(!tmj.objects.is_empty());
        assert!(tmj.files.len() > 2, "records external tileset, template, and image files");
    }

    #[test]
    fn parse_infinite_chunks_with_negative_coordinates_without_gpu() {
        let dir = workspace_path("tests/assets/tiled/infinite");
        let csv_tmj = parse(&dir.join("map_csv.tmj")).unwrap();
        let zstd_tmx = parse(&dir.join("map_zstd.tmx")).unwrap();
        assert_eq!(summary(&csv_tmj), summary(&zstd_tmx));
        assert!(csv_tmj.start.0 < 0 || csv_tmj.start.1 < 0, "expected negative chunk origin, got {:?}", csv_tmj.start);
        assert!(csv_tmj.size.0 > 0 && csv_tmj.size.1 > 0);
    }

    #[test]
    fn parse_project_class_defaults_and_tiled_lighting_aux_without_gpu() {
        let proj = workspace_path("tests/assets/tiled/project");
        let classes_tmj = parse(&proj.join("classes.tmj")).unwrap();
        let classes_tmx = parse(&proj.join("classes.tmx")).unwrap();
        let resolved = parse(&proj.join("classes_resolved.tmj")).unwrap();
        assert_eq!(summary(&classes_tmj), summary(&classes_tmx));
        assert_eq!(summary(&classes_tmj), summary(&resolved));

        let lit = workspace_path("tests/assets/tiled/lit");
        let side = parse(&lit.join("lit.tmj")).unwrap();
        let side_aux = side.tilesets[0].images[0].as_ref().unwrap().aux.as_ref().expect("side-file aux");
        #[cfg(feature = "aseprite")]
        {
            let ase = parse(&lit.join("lit_ase.tmj")).unwrap();
            let ase_aux = ase.tilesets[0].images[0].as_ref().unwrap().aux.as_ref().expect("aseprite data-layer aux");
            assert_eq!(side_aux, ase_aux);
        }
        #[cfg(not(feature = "aseprite"))]
        let _ = side_aux;
    }

    #[test]
    fn parse_rejects_non_orthogonal_and_zero_size_maps() {
        let dir = std::env::temp_dir().join("voidlith_tiled_parse_tests");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let iso = dir.join("iso.tmj");
        std::fs::write(&iso, r#"{"orientation":"isometric","width":2,"height":2,"tilewidth":16,"tileheight":16,"tilesets":[],"layers":[]}"#).unwrap();
        assert!(parse(&iso).err().expect("isometric should fail").contains("orthogonal"));

        let zero = dir.join("zero.tmj");
        std::fs::write(&zero, r#"{"orientation":"orthogonal","width":0,"height":2,"tilewidth":16,"tileheight":16,"tilesets":[],"layers":[]}"#).unwrap();
        assert!(parse(&zero).err().expect("zero size should fail").contains("zero size"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tile_object_stretches_and_mirrors_to_the_pixels_of_a_moving_solid() {
        let tile = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]].concat();
        let rgba = |p: &ObjectPicture| -> Vec<[u8; 4]> { p.rgba.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect() };
        let (r, g, b, w) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]);

        let plain = stretched(&tile, (2, 2), Vec2::new(2.0, 2.0), (false, false));
        assert_eq!((plain.width, plain.height, rgba(&plain)), (2, 2, vec![r, g, b, w]));
        let across = stretched(&tile, (2, 2), Vec2::new(2.0, 2.0), (true, false));
        assert_eq!(rgba(&across), vec![g, r, w, b], "mirrored left to right");
        let down = stretched(&tile, (2, 2), Vec2::new(2.0, 2.0), (false, true));
        assert_eq!(rgba(&down), vec![b, w, r, g], "mirrored top to bottom");
        let wide = stretched(&tile, (2, 2), Vec2::new(4.0, 2.0), (false, false));
        assert_eq!((wide.width, wide.height, rgba(&wide)), (4, 2, vec![r, r, g, g, b, b, w, w]), "each pixel is the nearest to its middle");
        let thin = stretched(&tile, (2, 2), Vec2::new(0.2, 1.4), (false, false));
        assert_eq!((thin.width, thin.height), (1, 1), "a side is at least one pixel");
    }

    /// The rows of `mask` as text, `#` for a solid pixel.
    fn drawn(mask: &RawMask) -> Vec<String> {
        (0..mask.size.1).map(|y| (0..mask.size.0).map(|x| if mask.get(x, y) { '#' } else { '.' }).collect()).collect()
    }

    fn shape(json: serde_json::Value) -> TileShape {
        read::tile_shape(&json).expect("a shape with an area")
    }

    #[test]
    fn a_rect_shape_rasterises_to_its_pixels() {
        let m = rasterise(&[shape(serde_json::json!({ "x": 2, "y": 1, "width": 3, "height": 2 }))], (6, 4)).unwrap();
        assert_eq!(drawn(&m), ["......", "..###.", "..###.", "......"]);
        let half = rasterise(&[shape(serde_json::json!({ "x": 0, "y": 0, "width": 4, "height": 2.4 }))], (4, 4)).unwrap();
        assert_eq!(drawn(&half), ["####", "####", "....", "...."], "a pixel is solid when its centre is in the shape");
    }

    #[test]
    fn a_triangle_rasterises_to_a_staircase() {
        let tri = serde_json::json!({ "x": 0, "y": 0, "width": 0, "height": 0, "polygon": [{ "x": 0, "y": 8 }, { "x": 8, "y": 0 }, { "x": 8, "y": 8 }] });
        let m = rasterise(&[shape(tri)], (8, 8)).unwrap();
        assert_eq!(drawn(&m), [".......#", "......##", ".....###", "....####", "...#####", "..######", ".#######", "########"], "a pixel whose centre is on the diagonal is solid");
    }

    #[test]
    fn an_ellipse_rasterises_inside_its_box() {
        let round = serde_json::json!({ "x": 1, "y": 1, "width": 14, "height": 14, "ellipse": true });
        let m = rasterise(&[shape(round)], (16, 16)).unwrap();
        assert_eq!(m.get(8, 8), true);
        assert!(!m.get(1, 1) && !m.get(14, 14) && !m.get(1, 14) && !m.get(14, 1), "the corners of the box are clear");
        assert!((0..16).all(|i| !m.get(0, i) && !m.get(15, i) && !m.get(i, 0) && !m.get(i, 15)), "nothing outside the box");
        let area = m.count() as f32;
        let circle = std::f32::consts::PI * 49.0;
        assert!((area - circle).abs() < circle * 0.1, "{area} pixels for a circle of {circle}");
    }

    #[test]
    fn a_turned_rect_rasterises_turned() {
        let turned = serde_json::json!({ "x": 4, "y": 0, "width": 4, "height": 2, "rotation": 90 });
        let m = rasterise(&[shape(turned)], (6, 6)).unwrap();
        assert_eq!(drawn(&m), ["..##..", "..##..", "..##..", "..##..", "......", "......"], "turned a quarter clockwise about its corner");
        let slanted = serde_json::json!({ "x": 0, "y": 0, "width": 8, "height": 2, "rotation": 45 });
        let (lo, hi) = shape(slanted).bounds();
        assert!(lo.x < 0.0 && hi.x > 5.0 && hi.y > 5.0, "a box round the turned rectangle: {lo} {hi}");
    }

    #[test]
    fn a_polyline_has_a_box_and_no_area_and_a_point_has_neither() {
        let line = serde_json::json!({ "x": 1, "y": 1, "width": 0, "height": 0, "polyline": [{ "x": 0, "y": 0 }, { "x": 4, "y": 3 }] });
        let line = shape(line);
        assert_eq!(line.bounds(), (Vec2::new(1.0, 1.0), Vec2::new(5.0, 4.0)));
        assert!(rasterise(&[line], (8, 8)).is_none(), "a tile with only a line collides by its cell");
        assert!(read::tile_shape(&serde_json::json!({ "x": 1, "y": 1, "point": true })).is_none());
    }
}
