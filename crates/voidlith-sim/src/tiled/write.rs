//! The Tiled writer of the Object Editor (SPEC 18.7, ADR 0009): applies one edit of an object
//! to the text of a `.tmj` map. The map is not written out again from its values: the edited
//! values are put in place of the old ones in the text, so that every other byte, Tiled's
//! layout and the order of every key stay as they were. A key the object did not have is
//! added in the layout of the object's other keys.
//!
//! An edit kind is a variant of `MapEdit`. Its arm in `edit_map` finds its object with
//! `Doc::object`, reads what it needs from the object and its template (`Found::get`), and
//! asks `Patch::set` for each value it writes; the rest is shared.

use super::read::{Gid, TiledMap, read_doc};
use super::schema::{PropTypeHint, TiledSchema, json_number};
use crate::world::tilemap::Prop;
use glam::Vec2;
use serde_json::Value;
use std::ops::Range;
use std::path::Path;

/// One edit of an object of a map, by the object's Tiled id.
#[derive(Clone, Debug, PartialEq)]
pub enum MapEdit {
    /// Puts the object's top-left corner at `to`, in the map's pixels from its cell (0, 0),
    /// where `TiledObject::pos` gives it: the offsets of its layer and groups taken off, and
    /// for a tile object its bottom-left corner written, as Tiled stores it. An object from a
    /// template gets the position on itself only.
    Move { id: u32, to: Vec2 },
    /// Sets the object's custom property `name` to `value`: in place of the object's own
    /// value, or as a new entry of its `properties` with the type of the class member of the
    /// engine's Tiled project or of the game's own (`propertytype` too for an enum), else the
    /// type of the template's entry, else the value's. An object from a template gets it as an
    /// override, on itself. A number is written as short as an `f32` shows it, an `int` member's
    /// rounded; a file as the path it is given, which Tiled reads from the map's folder.
    /// Refused for an object or class value, which are edited in Tiled, for a value of another
    /// type than the property's, and for an enum's value that is not one of the enum's.
    SetProperty { id: u32, name: String, value: Prop },
    /// Gives the object the box with its top-left corner at `min` (or keeping its existing
    /// top-left corner when `min` is `None`) and the size `size`, in the map's pixels as `Move`
    /// takes them; a tile object is written by the new box's bottom-left corner. An object from
    /// a template gets the corner on itself when moved, and the size only where it differs from
    /// the template's, as an override. Refused for a point and for a side shorter than one pixel.
    Resize { id: u32, min: Option<Vec2>, size: Vec2 },
    /// Adds an object of `class`, one of the object classes of the engine's Tiled project
    /// (`object_classes`) or of the game's own, declared in the `.tiled-project` file in the
    /// map's folder or above it (`object_classes_in`), its top-left corner at `at` in the map's
    /// pixels and an optional initial `name`: a point for a `light` or a `sound`, else one tile
    /// of the map in size. It goes last into the map's first object layer, also one inside a
    /// group, takes the map's `nextobjectid`, which is raised by one, and has no properties of
    /// its own: the class gives it its defaults, as Tiled saves only the members a person
    /// changed.
    Add { class: String, at: Vec2, name: Option<String> },
    /// Takes the object out of its layer. The map's `nextobjectid` stays as it is, as in Tiled.
    Delete { id: u32 },
    /// Sets the top-level `"name"` of the object with the id `id` (used e.g. for named `entry`
    /// points read by `World::entry_point`).
    Rename { id: u32, name: String },
    /// Sets custom property `name` to `value` on the tile layer named `layer`, in place or as a
    /// new entry in the layer's `properties` array, consulting the engine's `tile_layer` project
    /// class for known members (`layer`, `solid`, `terrain`, `material`).
    SetLayerProperty { layer: String, name: String, value: Prop },
}

/// Result of applying a [`MapEdit`] to a `.tmj` map's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEditOutcome {
    /// Updated `.tmj` JSON text (equal to the input text when `changed` is `false`).
    pub text: String,
    /// The Tiled object id affected by the edit (`Some(assigned_id)` for [`MapEdit::Add`],
    /// `Some(id)` for other object edits, `None` for layer edits).
    pub object_id: Option<u32>,
    /// Whether the edit changed the map text.
    pub changed: bool,
}

/// Result of filling cells in a `.tmj` tile layer via [`fill_map_layer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerFillResult {
    /// Updated `.tmj` JSON text (validated through [`TiledMap::parse`]).
    pub text: String,
    /// Number of cells written.
    pub cells_written: usize,
}

/// Whether the map file at `path` can be edited in the game: a Tiled JSON map, `.tmj` or
/// `.json`. A `.tmx` map is read-only there.
pub fn editable(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tmj") || e.eq_ignore_ascii_case("json"))
}

/// The id the next object added to the map with the text `text` gets: its `nextobjectid`.
pub fn next_object_id(text: &str) -> Option<u32> {
    serde_json::from_str::<Value>(text).ok()?.get("nextobjectid")?.as_u64().map(|n| n as u32)
}

/// The text `text` of the map file at `path` with `edit` applied: the same text when the edit
/// changes nothing. Refused, with why, for a map that is not `editable`, text that is not
/// JSON, and an id that no object of the map has; an add also for a class that is not one of
/// the project's object classes and a map with no object layer or no `nextobjectid`.
pub fn edit_map(path: &Path, text: &str, edit: &MapEdit) -> Result<String, String> {
    edit_map_outcome(path, text, edit).map(|o| o.text)
}

/// Like [`edit_map`], also returning the affected object id and whether the text changed.
pub fn edit_map_outcome(path: &Path, text: &str, edit: &MapEdit) -> Result<MapEditOutcome, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let schema = TiledSchema::for_dir(dir)?;
    edit_map_with_schema(path, text, edit, &schema)
}

/// Applies `edit` to `text` using an explicit [`TiledSchema`] without searching the filesystem
/// for a `.tiled-project` file.
pub fn edit_map_with_schema(path: &Path, text: &str, edit: &MapEdit, schema: &TiledSchema) -> Result<MapEditOutcome, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    let doc = scan_editable_doc(path, text)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    apply_edit_with_schema(path, text, &doc, dir, edit, schema).map_err(err)
}

/// Parses `raw` into a typed [`Prop`] using the object's class in the map's merged
/// [`TiledSchema`] (or its existing/template property type, or automatic literal inference) and
/// applies [`MapEdit::SetProperty`] in a single JSON scan without parsing tilesets or layers.
pub fn set_map_object_property_text(path: &Path, text: &str, id: u32, name: &str, raw: &str, hint: PropTypeHint) -> Result<MapEditOutcome, String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let schema = TiledSchema::for_dir(dir)?;
    set_map_object_property_text_with_schema(path, text, id, name, raw, hint, &schema)
}

/// Like [`set_map_object_property_text`], using an explicit [`TiledSchema`].
pub fn set_map_object_property_text_with_schema(
    path: &Path,
    text: &str,
    id: u32,
    name: &str,
    raw: &str,
    hint: PropTypeHint,
    schema: &TiledSchema,
) -> Result<MapEditOutcome, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    let doc = scan_editable_doc(path, text)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let found = doc.object(id, dir).map_err(&err)?;
    let class_val = found.get("class").filter(|c| c.as_str().is_some_and(|c| !c.is_empty())).or_else(|| found.get("type"));
    let class = class_val.as_ref().and_then(Value::as_str);
    let own_list = found.node.member("properties").map(|m| &m.value);
    let own = own_list.and_then(|l| entry(l, found.text, name));
    let own_kind = own.and_then(|e| e.member("type")).and_then(|m| value_at(found.text, &m.value)).and_then(|v| v.as_str().map(str::to_string));
    let template_kind = found
        .template
        .as_ref()
        .and_then(|t| t.get("properties")?.as_array()?.iter().find(|e| e.get("name").is_some_and(|n| n == name)))
        .and_then(|e| e.get("type")?.as_str().map(str::to_string));
    let existing_kind = own_kind.or(template_kind);
    let value = schema.parse_prop_with_kind(class, true, name, existing_kind.as_deref(), raw, hint)?;
    let mut patch = Patch { text, splices: Vec::new() };
    set_property(&found, &mut patch, name, &value, dir, schema).map_err(&err)?;
    let changed = !patch.splices.is_empty();
    Ok(MapEditOutcome {
        text: patch.apply(),
        object_id: Some(id),
        changed,
    })
}

/// Parses `raw` into a typed [`Prop`] using `tile_layer`'s schema member (or the layer's existing
/// property type, or automatic literal inference), applies [`MapEdit::SetLayerProperty`] in a
/// single JSON scan, and validates the updated map through [`TiledMap::parse_with_schema`].
pub fn set_map_layer_property_text(path: &Path, text: &str, layer_name: &str, prop_name: &str, raw: &str, hint: PropTypeHint) -> Result<MapEditOutcome, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    let doc = scan_editable_doc(path, text)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let schema = TiledSchema::for_dir(dir)?;
    let layer_node = doc.tile_layer(layer_name).map_err(&err)?;
    let own_list = layer_node.member("properties").map(|m| &m.value);
    let own = own_list.and_then(|l| entry(l, text, prop_name));
    let existing_kind = own.and_then(|e| e.member("type")).and_then(|m| value_at(text, &m.value)).and_then(|v| v.as_str().map(str::to_string));
    let value = schema.parse_prop_with_kind(Some("tile_layer"), false, prop_name, existing_kind.as_deref(), raw, hint)?;
    let mut patch = Patch { text, splices: Vec::new() };
    set_layer_property(layer_node, text, &mut patch, prop_name, &value, dir, &schema).map_err(&err)?;
    let changed = !patch.splices.is_empty();
    let updated = patch.apply();
    TiledMap::parse_with_schema(path, &updated, &schema)?;
    Ok(MapEditOutcome {
        text: updated,
        object_id: None,
        changed,
    })
}

fn scan_editable_doc<'t>(path: &Path, text: &'t str) -> Result<Doc<'t>, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    if !editable(path) {
        return Err(err("only a .tmj map can be edited in the game; this one is read-only, edit it in Tiled or save it there as .tmj".into()));
    }
    serde_json::from_str::<Value>(text).map_err(|e| err(format!("is not JSON: {e}")))?;
    Ok(Doc {
        text,
        root: Scan { text: text.as_bytes(), at: 0 }.value().map_err(err)?,
    })
}

fn apply_edit_with_schema(path: &Path, text: &str, doc: &Doc, dir: &Path, edit: &MapEdit, schema: &TiledSchema) -> Result<MapEditOutcome, String> {
    let mut patch = Patch { text, splices: Vec::new() };
    let object_id = match *edit {
        MapEdit::Move { id, to } => {
            let found = doc.object(id, dir)?;
            let tile = found.get("gid").and_then(|v| v.as_u64()).is_some_and(|g| g & 0x0fff_ffff != 0);
            // A tile object's position is its bottom-left corner.
            let up = if tile { shown_height(&found, path, text, id, schema) } else { 0.0 };
            let at = to - found.offset + Vec2::new(0.0, up);
            patch.set(found.node, "x", json_number(at.x as f64)?);
            patch.set(found.node, "y", json_number(at.y as f64)?);
            Some(id)
        }
        MapEdit::SetProperty { id, ref name, ref value } => {
            let found = doc.object(id, dir)?;
            set_property(&found, &mut patch, name, value, dir, schema)?;
            Some(id)
        }
        MapEdit::Resize { id, min, size } => {
            let found = doc.object(id, dir)?;
            if found.get("point").and_then(|v| v.as_bool()) == Some(true) {
                return Err(format!("object {id} is a point; it has no size to change"));
            }
            if size.min_element() < 1.0 {
                return Err(format!("object {id}: a size of {} by {} is refused; each side is at least one pixel", size.x, size.y));
            }
            let tile = found.get("gid").and_then(|v| v.as_u64()).is_some_and(|g| g & 0x0fff_ffff != 0);
            match min {
                Some(min) => {
                    let at = min - found.offset + Vec2::new(0.0, if tile { size.y } else { 0.0 });
                    patch.set(found.node, "x", json_number(at.x as f64)?);
                    patch.set(found.node, "y", json_number(at.y as f64)?);
                }
                None if tile => {
                    // Keep the tile object's existing top-left corner while adjusting its bottom-left `y`.
                    let old_y = found.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    let old_h = shown_height(&found, path, text, id, schema);
                    let new_y = old_y - old_h + size.y;
                    if new_y != old_y {
                        patch.set(found.node, "y", json_number(new_y as f64)?);
                    }
                }
                None => {}
            }
            for (key, v) in [("width", size.x), ("height", size.y)] {
                // Only a change: a template instance keeps the template's side when it is the same.
                if found.get(key).and_then(|old| old.as_f64()) != Some(v as f64) {
                    patch.set(found.node, key, json_number(v as f64)?);
                }
            }
            Some(id)
        }
        MapEdit::Add { ref class, at, ref name } => Some(add(doc, &mut patch, class, at, name.as_deref(), schema)?),
        MapEdit::Delete { id } => {
            let (array, i) = doc.place(id).ok_or_else(|| format!("no object has the id {id}; it may have been deleted in Tiled"))?;
            let items = array.items();
            // The object and one separator next to it, so that the others keep their layout.
            let range = match i {
                0 if items.len() == 1 => array.span.clone(),
                0 => items[0].span.start..items[1].span.start,
                _ => items[i - 1].span.end..items[i].span.end,
            };
            let with = if items.len() == 1 { "[]" } else { "" };
            patch.splices.push((range, with.to_string()));
            Some(id)
        }
        MapEdit::Rename { id, ref name } => {
            let found = doc.object(id, dir)?;
            if found.get("name").as_ref().and_then(Value::as_str) != Some(name.as_str()) {
                patch.set(found.node, "name", Value::from(name.as_str()));
            }
            Some(id)
        }
        MapEdit::SetLayerProperty { ref layer, ref name, ref value } => {
            let layer_node = doc.tile_layer(layer)?;
            set_layer_property(layer_node, text, &mut patch, name, value, dir, schema)?;
            None
        }
    };
    let changed = !patch.splices.is_empty();
    Ok(MapEditOutcome {
        text: patch.apply(),
        object_id,
        changed,
    })
}

/// Fills an entire tile layer, rectangles `(x, y, w, h)`, or individual cells `(x, y)` in a
/// `.tmj` map's JSON `text` with `gid`, validating the updated map through [`TiledMap::parse`]
/// before returning.
///
/// Refuses non-`.tmj` paths, infinite maps, non-array/compressed layer data, missing or
/// non-tile layers, zero-sized or out-of-bounds rectangles, and out-of-bounds cells.
pub fn fill_map_layer(
    path: &Path,
    text: &str,
    layer_name: &str,
    gid: u32,
    rects: &[(u32, u32, u32, u32)],
    cells: &[(u32, u32)],
) -> Result<LayerFillResult, String> {
    let err = |m: String| format!("{}: {m}", path.display());
    if !editable(path) {
        return Err(err("only a .tmj map can be edited; save it as .tmj first".into()));
    }
    let mut doc: Value = serde_json::from_str(text).map_err(|e| err(format!("invalid JSON: {e}")))?;
    if doc.get("infinite").and_then(Value::as_bool) == Some(true) {
        return Err(err("tile-layer fill does not support infinite maps".into()));
    }
    let map_w = doc.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
    let map_h = doc.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;

    let layers = doc.get_mut("layers").and_then(Value::as_array_mut).ok_or_else(|| err("map has no 'layers' array".into()))?;
    let names = tile_layer_names(layers);
    let has = if names.is_empty() { "none".to_string() } else { names.join(", ") };
    let layer = find_tile_layer_mut(layers, layer_name)?.ok_or_else(|| err(format!("map has no tile layer '{layer_name}'; its tile layers: {has}")))?;

    let lw = layer.get("width").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(map_w);
    let lh = layer.get("height").and_then(Value::as_u64).map(|v| v as u32).unwrap_or(map_h);
    let expected = (lw as usize).checked_mul(lh as usize).ok_or_else(|| "layer dimensions overflow".to_string())?;

    let data = layer
        .get_mut("data")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| err(format!("layer '{layer_name}' must use an uncompressed JSON 'data' array")))?;
    if data.len() != expected {
        return Err(err(format!("layer '{layer_name}' has {} cells, expected {expected} ({lw}x{lh})", data.len())));
    }

    for &(x, y, w, h) in rects {
        if w == 0 || h == 0 {
            return Err(format!("layer '{layer_name}': rect ({x}, {y}, {w}x{h}) must have non-zero width and height"));
        }
        if (x as u64) + (w as u64) > lw as u64 || (y as u64) + (h as u64) > lh as u64 {
            return Err(format!("layer '{layer_name}': rect ({x}, {y}, {w}x{h}) is out of bounds for {lw}x{lh}"));
        }
    }
    for &(x, y) in cells {
        if x >= lw || y >= lh {
            return Err(format!("layer '{layer_name}': cell ({x}, {y}) is out of bounds for {lw}x{lh}"));
        }
    }

    let mut written = 0usize;
    if rects.is_empty() && cells.is_empty() {
        for slot in data.iter_mut() {
            *slot = Value::from(gid);
        }
        written = data.len();
    } else {
        for &(x, y, w, h) in rects {
            for row in y..y + h {
                let start = (row as usize) * (lw as usize) + (x as usize);
                for slot in &mut data[start..start + w as usize] {
                    *slot = Value::from(gid);
                    written += 1;
                }
            }
        }
        for &(x, y) in cells {
            let idx = (y as usize) * (lw as usize) + (x as usize);
            data[idx] = Value::from(gid);
            written += 1;
        }
    }

    let new_text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    let map = TiledMap::parse(path, &new_text)?;
    if gid != 0 && map.tile(Gid(gid)).is_none() {
        return Err(err(format!("gid {gid} is not a tile of any of the map's tilesets (tile gids: {}; 0 clears)", map.tile_gids())));
    }
    Ok(LayerFillResult {
        text: new_text,
        cells_written: written,
    })
}

/// Sets custom property `prop_name` to `value` on tile layer `layer_name` in the `.tmj` map
/// `text` (at `path`), validating the updated map through [`TiledMap::parse`] before returning.
pub fn set_map_layer_property(path: &Path, text: &str, layer_name: &str, prop_name: &str, value: Prop) -> Result<String, String> {
    let updated = edit_map(
        path,
        text,
        &MapEdit::SetLayerProperty {
            layer: layer_name.to_string(),
            name: prop_name.to_string(),
            value,
        },
    )?;
    TiledMap::parse(path, &updated)?;
    Ok(updated)
}

fn tile_layer_names(layers: &[Value]) -> Vec<String> {
    let mut names = Vec::new();
    for layer in layers {
        match layer.get("type").and_then(Value::as_str) {
            Some("group") => names.extend(layer.get("layers").and_then(Value::as_array).map(|l| tile_layer_names(l)).unwrap_or_default()),
            Some("tilelayer") => names.extend(layer.get("name").and_then(Value::as_str).map(|n| format!("'{n}'"))),
            _ => {}
        }
    }
    names
}

fn find_tile_layer_mut<'a>(layers: &'a mut [Value], target: &str) -> Result<Option<&'a mut serde_json::Map<String, Value>>, String> {
    for layer in layers {
        let Some(obj) = layer.as_object_mut() else { continue };
        let ty = obj.get("type").and_then(Value::as_str).unwrap_or("");
        let name = obj.get("name").and_then(Value::as_str).unwrap_or("");
        if ty == "group" {
            if let Some(children) = obj.get_mut("layers").and_then(Value::as_array_mut)
                && let Some(found) = find_tile_layer_mut(children, target)?
            {
                return Ok(Some(found));
            }
        } else if name == target {
            if ty != "tilelayer" {
                return Err(format!("layer '{target}' has type '{ty}', not 'tilelayer'"));
            }
            return Ok(Some(obj));
        }
    }
    Ok(None)
}

/// Adds an object of `class` at `at` with optional `name` to the map's first object layer (`MapEdit::Add`).
fn add(doc: &Doc, patch: &mut Patch, class: &str, at: Vec2, name: Option<&str>, schema: &TiledSchema) -> Result<u32, String> {
    if !schema.has_object_class(class) {
        let classes = schema.object_classes();
        return Err(format!(
            "'{class}' is not an object class of the engine's Tiled project or of this game's; it has {}. To add a class of your own, declare it as a custom class used as an object in the game's .tiled-project",
            classes.join(", ")
        ));
    }
    let Some((layer, offset)) = doc.object_layers().into_iter().next() else {
        return Err("has no object layer to add an object to; add one in Tiled".into());
    };
    let root = |key: &str| doc.root.member(key).and_then(|m| doc.read(&m.value)).and_then(|v| v.as_u64());
    let id = root("nextobjectid").ok_or("has no nextobjectid, which a new object's id comes from; save the map in Tiled")?;
    let point = matches!(class, "light" | "sound");
    let size = if point { Vec2::ZERO } else { Vec2::new(root("tilewidth").unwrap_or(0) as f32, root("tileheight").unwrap_or(0) as f32) };
    let pos = at - offset;
    let objects = layer.member("objects").map(|m| &m.value);
    let items = objects.map_or(&[][..], Node::items);
    // The key the layer's objects give their class by, `type` as Tiled writes it, or `class`.
    let class_key = if items.iter().any(|o| o.member("class").is_some()) { "class" } else { "type" };
    let mut members = vec![
        (class_key, Value::from(class)),
        ("height", json_number(size.y as f64)?),
        ("id", Value::from(id)),
        ("name", Value::from(name.unwrap_or(""))),
        ("rotation", Value::from(0)),
        ("visible", Value::from(true)),
        ("width", json_number(size.x as f64)?),
        ("x", json_number(pos.x as f64)?),
        ("y", json_number(pos.y as f64)?),
    ];
    if point {
        members.push(("point", Value::from(true)));
    }
    members.sort_by_key(|(k, _)| *k);
    let text = doc.text;
    let (open, colon, between, close, separator) = match items.last().and_then(|last| Some((last, Layout::of(text, last)?))) {
        // Laid out as the layer's last object is.
        Some((last, layout)) => {
            let separator = match items.len() {
                1 => format!(",{}", &text[objects.unwrap().span.start + 1..items[0].span.start]),
                n => text[items[n - 2].span.end..items[n - 1].span.start].to_string(),
            };
            let close = &text[last.members().last().unwrap().value.span.end..last.span.end - 1];
            (layout.lead.to_string(), layout.colon.to_string(), layout.between, close.to_string(), separator)
        }
        // The first object of its layer: in Tiled's layout, indented from the layer's keys.
        None => {
            let indent = layer.members().first().map_or("", |m| &text[layer.span.start + 1..m.key_span.start]);
            let (brace, keys) = match indent.strip_prefix('\n') {
                Some(spaces) => (format!("\n{spaces}       "), format!("\n{spaces}        ")),
                None => (String::new(), String::new()),
            };
            (keys.clone(), ":".into(), format!(",{keys}"), brace.clone(), brace)
        }
    };
    let body: Vec<String> = members.iter().map(|(k, v)| format!("{}{colon}{v}", Value::from(*k))).collect();
    let object = format!("{{{open}{}{close}}}", body.join(&between));
    match (objects, items.last()) {
        (_, Some(last)) => patch.splices.push((last.span.end..last.span.end, format!("{separator}{object}"))),
        (Some(array), None) => patch.splices.push((array.span.clone(), format!("[{separator}{object}]"))),
        (None, None) => patch.insert(layer, "objects", format!("[{separator}{object}]")),
    }
    patch.set(&doc.root, "nextobjectid", Value::from(id + 1));
    Ok(id as u32)
}

/// The height the game gives the tile object `found` with the id `id`: its own, or for one
/// saved with no width or height, as old files have it, its tile's picture's, as the game
/// takes it when it loads the map.
fn shown_height(found: &Found, path: &Path, text: &str, id: u32, schema: &TiledSchema) -> f32 {
    let side = |key: &str| found.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let height = side("height");
    if side("width") > 0.0 && height > 0.0 {
        return height;
    }
    let map = TiledMap::parse_with_schema(path, text, schema).ok();
    let picture = map.as_ref().and_then(|m| Some(m.tile(m.objects.iter().find(|o| o.id == id)?.gid)?.1.image.h as f32));
    picture.unwrap_or(height)
}

/// The JSON value at `node` of `text`.
fn value_at(text: &str, node: &Node) -> Option<Value> {
    serde_json::from_str(&text[node.span.clone()]).ok()
}

/// How an object of the text lays out its keys, so that a key or an object added next to it
/// looks the same: what lies before its first key, between a key and its value, and between
/// two keys (for an object of one key, a comma and what lies before its key).
struct Layout<'t> {
    lead: &'t str,
    colon: &'t str,
    between: String,
}

impl<'t> Layout<'t> {
    fn of(text: &'t str, object: &Node) -> Option<Layout<'t>> {
        let members = object.members();
        let first = members.first()?;
        let lead = &text[object.span.start + 1..first.key_span.start];
        let between = match members.get(1) {
            Some(second) => text[first.value.span.end..second.key_span.start].to_string(),
            None => format!(",{lead}"),
        };
        Some(Layout { lead, colon: &text[first.key_span.end..first.value.span.start], between })
    }
}

/// The entry called `name` of a list of Tiled properties.
fn entry<'n>(list: &'n Node, text: &str, name: &str) -> Option<&'n Node> {
    list.items().iter().find(|e| e.member("name").is_some_and(|m| value_at(text, &m.value).is_some_and(|v| v == name)))
}

fn set_property(found: &Found, patch: &mut Patch, name: &str, value: &Prop, dir: &Path, schema: &TiledSchema) -> Result<(), String> {
    if matches!(value, Prop::Object(_) | Prop::Class(_)) {
        return Err(format!("{name} is an object or class value; edit it in Tiled"));
    }
    let class_val = found.get("class").filter(|c| c.as_str().is_some_and(|c| !c.is_empty())).or_else(|| found.get("type"));
    let class = class_val.as_ref().and_then(Value::as_str);
    let member = class.and_then(|c| schema.object_member(c, name));
    let own_list = found.node.member("properties").map(|m| &m.value);
    let own = own_list.and_then(|l| entry(l, found.text, name));
    let own_value = |key: &str| own.and_then(|e| e.member(key)).and_then(|m| value_at(found.text, &m.value));
    let template = found.template.as_ref().and_then(|t| t.get("properties")?.as_array()?.iter().find(|e| e.get("name").is_some_and(|n| n == name)).cloned());
    let field = |key: &str| own_value(key).or_else(|| template.as_ref().and_then(|t| t.get(key).cloned()));
    let fallback_kind = field("type").and_then(|v| v.as_str().map(str::to_string));
    let fallback_pt = field("propertytype").and_then(|v| v.as_str().map(str::to_string));
    let encoded = schema.encode_prop_with_fallback(class, true, name, value, fallback_kind.as_deref(), fallback_pt.as_deref())?;
    // What the object has now: its own value, its template's, or the merged schema's default.
    let current = field("value").or_else(|| member.map(|m| m.default.clone()));
    let as_prop = |v: &Value| schema.decode_prop(Some(&encoded.kind), encoded.property_type.as_deref(), v, dir);
    if current.is_some_and(|c| as_prop(&c) == as_prop(&encoded.value)) {
        return Ok(());
    }
    if let Some(e) = own {
        patch.set(e, "value", encoded.value);
        return Ok(());
    }
    let members = encoded.to_entry_members();
    patch.add_entry(found.node, own_list, &members);
    Ok(())
}

fn set_layer_property(layer: &Node, src: &str, patch: &mut Patch, name: &str, value: &Prop, dir: &Path, schema: &TiledSchema) -> Result<(), String> {
    if matches!(value, Prop::Object(_) | Prop::Class(_)) {
        return Err(format!("{name} is an object or class value; edit it in Tiled"));
    }
    let own_list = layer.member("properties").map(|m| &m.value);
    let own = own_list.and_then(|l| entry(l, src, name));
    let own_value = |key: &str| own.and_then(|e| e.member(key)).and_then(|m| value_at(src, &m.value));
    let fallback_kind = own_value("type").and_then(|v| v.as_str().map(str::to_string));
    let fallback_pt = own_value("propertytype").and_then(|v| v.as_str().map(str::to_string));
    let encoded = schema.encode_prop_with_fallback(Some("tile_layer"), false, name, value, fallback_kind.as_deref(), fallback_pt.as_deref())?;
    let as_prop = |v: &Value| schema.decode_prop(Some(&encoded.kind), encoded.property_type.as_deref(), v, dir);
    if own_value("value").is_some_and(|c| as_prop(&c) == as_prop(&encoded.value)) {
        return Ok(());
    }
    if let Some(e) = own {
        patch.set(e, "value", encoded.value);
        return Ok(());
    }
    let members = encoded.to_entry_members();
    patch.add_entry(layer, own_list, &members);
    Ok(())
}

/// A JSON value of the text, by where it lies in it.
struct Node {
    span: Range<usize>,
    kind: Kind,
}

enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Other,
}

struct Member {
    key: String,
    key_span: Range<usize>,
    value: Node,
}

impl Node {
    fn member(&self, key: &str) -> Option<&Member> {
        match &self.kind {
            Kind::Object(members) => members.iter().find(|m| m.key == key),
            _ => None,
        }
    }

    fn items(&self) -> &[Node] {
        match &self.kind {
            Kind::Array(items) => items,
            _ => &[],
        }
    }

    fn members(&self) -> &[Member] {
        match &self.kind {
            Kind::Object(members) => members,
            _ => &[],
        }
    }
}

/// Finds where every value of a JSON text lies. The text was checked to be JSON first.
struct Scan<'t> {
    text: &'t [u8],
    at: usize,
}

impl Scan<'_> {
    fn skip_space(&mut self) {
        while self.text.get(self.at).is_some_and(|c| c.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn eat(&mut self, c: u8) -> Result<(), String> {
        self.skip_space();
        if self.text.get(self.at) != Some(&c) {
            return Err(format!("expected '{}' at byte {}", c as char, self.at));
        }
        self.at += 1;
        Ok(())
    }

    fn string(&mut self) -> Result<Range<usize>, String> {
        let start = self.at;
        self.eat(b'"')?;
        loop {
            match self.text.get(self.at) {
                Some(b'"') => break,
                Some(b'\\') => self.at += 2,
                Some(_) => self.at += 1,
                None => return Err("a string has no end".into()),
            }
        }
        self.at += 1;
        Ok(start..self.at)
    }

    fn value(&mut self) -> Result<Node, String> {
        self.skip_space();
        let start = self.at;
        let kind = match self.text.get(self.at) {
            Some(b'{') => {
                self.at += 1;
                let mut members = Vec::new();
                self.skip_space();
                if self.text.get(self.at) == Some(&b'}') {
                    self.at += 1;
                } else {
                    loop {
                        self.skip_space();
                        let key_span = self.string()?;
                        let key = serde_json::from_slice(&self.text[key_span.clone()]).map_err(|e| e.to_string())?;
                        self.eat(b':')?;
                        members.push(Member { key, key_span, value: self.value()? });
                        self.skip_space();
                        self.at += 1;
                        if self.text[self.at - 1] == b'}' {
                            break;
                        }
                    }
                }
                Kind::Object(members)
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.skip_space();
                if self.text.get(self.at) == Some(&b']') {
                    self.at += 1;
                } else {
                    loop {
                        items.push(self.value()?);
                        self.skip_space();
                        self.at += 1;
                        if self.text[self.at - 1] == b']' {
                            break;
                        }
                    }
                }
                Kind::Array(items)
            }
            Some(b'"') => {
                self.string()?;
                Kind::Other
            }
            Some(_) => {
                while self.text.get(self.at).is_some_and(|c| !c.is_ascii_whitespace() && !b",]}".contains(c)) {
                    self.at += 1;
                }
                Kind::Other
            }
            None => return Err("the text ends early".into()),
        };
        Ok(Node { span: start..self.at, kind })
    }
}

/// A map's text and where its values lie.
struct Doc<'t> {
    text: &'t str,
    root: Node,
}

/// An object of the map, found by its id.
struct Found<'d> {
    text: &'d str,
    node: &'d Node,
    /// What its layer and the groups round it shift it by.
    offset: Vec2,
    /// The `object` of its template, when it has one.
    template: Option<Value>,
}

impl Found<'_> {
    /// The object's own value of `key`, or else its template's.
    fn get(&self, key: &str) -> Option<Value> {
        match self.node.member(key) {
            Some(m) => value_at(self.text, &m.value),
            None => self.template.as_ref().and_then(|t| t.get(key)).cloned(),
        }
    }
}

impl Doc<'_> {
    fn read(&self, node: &Node) -> Option<Value> {
        value_at(self.text, node)
    }

    /// The object with the id `id`, in any object layer, also inside groups. `dir` is the
    /// map's folder, which its templates' paths start from.
    fn object(&self, id: u32, dir: &Path) -> Result<Found<'_>, String> {
        let (node, offset) = self
            .object_layers()
            .into_iter()
            .find_map(|(layer, offset)| Some((self.in_layer(layer, id)?.0, offset)))
            .ok_or_else(|| format!("no object has the id {id}; it may have been deleted in Tiled"))?;
        let template = match node.member("template").and_then(|m| self.read(&m.value)) {
            Some(Value::String(file)) => Some(read_doc(&dir.join(file))?.get("object").cloned().unwrap_or(Value::Null)),
            _ => None,
        };
        Ok(Found {
            text: self.text,
            node,
            offset,
            template,
        })
    }

    /// The `objects` array that holds the object with the id `id`, and where in it the object is.
    fn place(&self, id: u32) -> Option<(&Node, usize)> {
        self.object_layers().into_iter().find_map(|(layer, _)| {
            let (_, i) = self.in_layer(layer, id)?;
            Some((&layer.member("objects")?.value, i))
        })
    }

    /// The object with the id `id` of the object layer `layer`, and its place in the layer's objects.
    fn in_layer<'d>(&self, layer: &'d Node, id: u32) -> Option<(&'d Node, usize)> {
        let objects = layer.member("objects")?.value.items();
        let i = objects.iter().position(|o| o.member("id").and_then(|m| self.read(&m.value)).and_then(|v| v.as_u64()) == Some(id as u64))?;
        Some((&objects[i], i))
    }

    /// Finds the tile layer named `target`, walking through layer groups.
    fn tile_layer(&self, target: &str) -> Result<&Node, String> {
        let Some(layers) = self.root.member("layers") else {
            return Err(format!("map has no tile layer '{target}'"));
        };
        self.find_tile_layer(&layers.value, target)?
            .ok_or_else(|| format!("map has no tile layer '{target}'"))
    }

    fn find_tile_layer<'d>(&'d self, layers: &'d Node, target: &str) -> Result<Option<&'d Node>, String> {
        for layer in layers.items() {
            let ty = layer
                .member("type")
                .and_then(|m| self.read(&m.value))
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let name = layer
                .member("name")
                .and_then(|m| self.read(&m.value))
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            if ty == "group" {
                if let Some(inner) = layer.member("layers")
                    && let Some(found) = self.find_tile_layer(&inner.value, target)?
                {
                    return Ok(Some(found));
                }
            } else if name == target {
                if ty != "tilelayer" {
                    return Err(format!("layer '{target}' has type '{ty}', not 'tilelayer'"));
                }
                return Ok(Some(layer));
            }
        }
        Ok(None)
    }

    /// The map's object layers in the order of its layers, also those inside groups, each with
    /// what its layer and the groups round it shift its objects by.
    fn object_layers(&self) -> Vec<(&Node, Vec2)> {
        let mut out = Vec::new();
        if let Some(layers) = self.root.member("layers") {
            self.collect(&layers.value, Vec2::ZERO, &mut out);
        }
        out
    }

    fn collect<'d>(&'d self, layers: &'d Node, up: Vec2, out: &mut Vec<(&'d Node, Vec2)>) {
        for layer in layers.items() {
            let f = |key: &str| layer.member(key).and_then(|m| self.read(&m.value)).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            let offset = up + Vec2::new(f("offsetx"), f("offsety"));
            match layer.member("type").and_then(|m| self.read(&m.value)).as_ref().and_then(Value::as_str) {
                Some("objectgroup") => out.push((layer, offset)),
                Some("group") => {
                    if let Some(inner) = layer.member("layers") {
                        self.collect(&inner.value, offset, out);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The changes to a map's text, made in one go at the end.
struct Patch<'t> {
    text: &'t str,
    /// What goes in place of each range of the text; no two overlap.
    splices: Vec<(Range<usize>, String)>,
}

impl Patch<'_> {
    /// Sets `object`'s `key` to `value`: in place of its old value, or as a new key. A value
    /// equal to the old one changes nothing, also when it is written another way (`8` for `8.0`).
    fn set(&mut self, object: &Node, key: &str, value: Value) {
        let Kind::Object(members) = &object.kind else { return };
        if let Some(m) = members.iter().find(|m| m.key == key) {
            let old = value_at(self.text, &m.value);
            let same = match (&old, &value) {
                (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
                (Some(a), b) => a == b,
                (None, _) => false,
            };
            if !same {
                self.splices.push((m.value.span.clone(), value.to_string()));
            }
            return;
        }
        self.insert(object, key, value.to_string());
    }

    /// Adds the key `key` with the JSON text `json` to `object`, which does not have it, in the
    /// layout of its other keys, in alphabetical place when they are in that order.
    fn insert(&mut self, object: &Node, key: &str, json: String) {
        let Kind::Object(members) = &object.kind else { return };
        let key_json = Value::from(key).to_string();
        let Some(Layout { colon, between, .. }) = Layout::of(self.text, object) else {
            let at = object.span.start + 1;
            self.splices.push((at..at, format!("{key_json}:{json}")));
            return;
        };
        let member = format!("{key_json}{colon}{json}");
        // Tiled writes keys in alphabetical order; a key joins in its place there, or else at the end.
        let sorted = members.windows(2).all(|w| w[0].key <= w[1].key);
        match members.iter().find(|m| sorted && m.key.as_str() > key) {
            Some(next) => self.splices.push((next.key_span.start..next.key_span.start, format!("{member}{between}"))),
            None => {
                let end = members.last().expect("an object with a layout has keys").value.span.end;
                self.splices.push((end..end, format!("{between}{member}")));
            }
        }
    }

    /// Adds an entry of `members` to the object's list of properties `list`, or a list holding
    /// it when it has none, in the layout of the list's entries, or else as Tiled lays one out
    /// round the object's keys.
    fn add_entry(&mut self, object: &Node, list: Option<&Node>, members: &[(&str, Value)]) {
        let text = self.text;
        let Some(Layout { lead, colon, .. }) = Layout::of(text, object) else { return };
        // What lies before an entry's `{` and before each of its keys.
        let (item_lead, key_lead) = match list.and_then(|l| l.items().first()) {
            Some(item) => {
                let key = item.member("name").map_or(item.span.start + 1, |m| m.key_span.start);
                (text[list.unwrap().span.start + 1..item.span.start].to_string(), text[item.span.start + 1..key].to_string())
            }
            None => {
                match lead.rfind('\n') {
                    None => (String::new(), String::new()),
                    // Tiled's own layout: an entry's brace 7 columns in from its object's keys.
                    Some(_) if colon == ":" => (format!("{lead}       "), format!("{lead}        ")),
                    Some(nl) => {
                        let line = text[..object.span.start].rfind('\n').map_or(0, |n| n + 1);
                        let step = " ".repeat((lead.len() - nl - 1).saturating_sub(object.span.start - line).max(1));
                        (format!("{lead}{step}"), format!("{lead}{step}{step}"))
                    }
                }
            }
        };
        let mut entry = String::from("{");
        for (i, (key, value)) in members.iter().enumerate() {
            entry += &format!("{}{key_lead}{}{colon}{value}", if i == 0 { "" } else { "," }, Value::from(*key));
        }
        entry += &format!("{item_lead}}}");
        match list {
            Some(list) => match list.items().last() {
                Some(last) => {
                    let between = match list.items() {
                        [.., a, b] => text[a.span.end..b.span.start].to_string(),
                        _ if colon == ":" && item_lead.contains('\n') => format!(", {item_lead}"),
                        _ => format!(",{item_lead}"),
                    };
                    let at = last.span.end;
                    self.splices.push((at..at, format!("{between}{entry}")));
                }
                None => {
                    let at = list.span.start + 1;
                    self.splices.push((at..at, format!("{item_lead}{entry}")));
                }
            },
            None => self.insert(object, "properties", format!("[{item_lead}{entry}]")),
        }
    }

    fn apply(mut self) -> String {
        let mut out = self.text.to_string();
        // From the end back, so that each range is still where it was; two at one place go in the order they were made.
        let mut splices: Vec<_> = self.splices.drain(..).enumerate().collect();
        splices.sort_by_key(|(i, (r, _))| std::cmp::Reverse((r.start, *i)));
        for (_, (range, with)) in splices {
            out.replace_range(range, &with);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(text: &str, id: u32, to: Vec2) -> Result<String, String> {
        edit_map(Path::new("map.tmj"), text, &MapEdit::Move { id, to })
    }

    const MAP: &str = r#"{ "layers":[
        {
         "objects":[
                {
                 "id":1,
                 "x":8,
                 "y":8
                }],
         "offsetx":2,
         "type":"objectgroup"
        }]
}"#;

    #[test]
    fn a_move_replaces_the_numbers_and_nothing_else() {
        assert_eq!(moved(MAP, 1, Vec2::new(12.0, 4.5)).unwrap(), MAP.replace("\"x\":8", "\"x\":10").replace("\"y\":8", "\"y\":4.5"));
    }

    #[test]
    fn a_missing_key_is_added_in_the_objects_layout_and_order() {
        let text = MAP.replace("\"x\":8,\n                 ", "");
        let out = moved(&text, 1, Vec2::new(12.0, 8.0)).unwrap();
        assert_eq!(out, MAP.replace("\"x\":8", "\"x\":10"));
    }

    fn edited(text: &str, edit: MapEdit) -> String {
        edit_map(Path::new("map.tmj"), text, &edit).unwrap()
    }

    fn add(class: &str, at: Vec2) -> MapEdit {
        MapEdit::Add { class: class.into(), at, name: None }
    }

    /// Two layers as Tiled lays them out: one with two objects, shifted by (2, 0), and an empty one.
    const TWO: &str = r#"{ "layers":[
        {
         "objects":[
                {
                 "id":1,
                 "type":"spawn",
                 "x":8
                }, 
                {
                 "id":2,
                 "x":16
                }],
         "offsetx":2,
         "type":"objectgroup"
        }, 
        {
         "objects":[],
         "type":"objectgroup"
        }],
 "nextobjectid":3,
 "tileheight":16,
 "tilewidth":8
}"#;

    #[test]
    fn an_add_goes_last_into_the_first_object_layer_in_its_layout_and_raises_the_next_id() {
        let new = r#", 
                {
                 "height":16,
                 "id":3,
                 "name":"",
                 "rotation":0,
                 "type":"spawn",
                 "visible":true,
                 "width":8,
                 "x":38,
                 "y":4
                }"#;
        let expected = TWO.replacen("\"x\":16\n                }", &format!("\"x\":16\n                }}{new}"), 1).replace("\"nextobjectid\":3", "\"nextobjectid\":4");
        assert_eq!(edited(TWO, add("spawn", Vec2::new(40.0, 4.0))), expected, "one tile, the layer's offset taken off");
        let point = edited(TWO, add("light", Vec2::new(40.0, 4.0)));
        assert!(point.contains("\"height\":0,\n                 \"id\":3,\n                 \"name\":\"\",\n                 \"point\":true,"), "{point}");
    }

    #[test]
    fn the_first_object_of_a_layer_is_laid_out_as_tiled_does() {
        let text = TWO.replacen("\"objectgroup\"", "\"tilelayer\"", 1);
        let out = edited(&text, add("entry", Vec2::new(8.0, 16.0)));
        let new = "\"objects\":[\n                {\n                 \"height\":16,\n                 \"id\":3,";
        assert!(out.contains(new) && out.contains("\"y\":16\n                }],\n         \"type\":\"objectgroup\""), "{out}");
        serde_json::from_str::<Value>(&out).unwrap();
    }

    #[test]
    fn a_delete_takes_the_object_and_one_separator_and_keeps_the_next_id() {
        let first = TWO.replacen("\n                {\n                 \"id\":1,\n                 \"type\":\"spawn\",\n                 \"x\":8\n                }, ", "", 1);
        assert_eq!(edited(TWO, MapEdit::Delete { id: 1 }), first);
        let last = TWO.replacen(", \n                {\n                 \"id\":2,\n                 \"x\":16\n                }", "", 1);
        assert_eq!(edited(TWO, MapEdit::Delete { id: 2 }), last);
        let both = edited(&last, MapEdit::Delete { id: 1 });
        assert!(both.starts_with("{ \"layers\":[\n        {\n         \"objects\":[],\n         \"offsetx\":2,"), "{both}");
        assert!(both.contains("\"nextobjectid\":3"));
    }

    fn set(text: &str, id: u32, name: &str, value: Prop) -> Result<String, String> {
        edit_map(Path::new("map.tmj"), text, &MapEdit::SetProperty { id, name: name.into(), value })
    }

    /// A light with no properties, as Tiled saves one whose members all have the project's values.
    const LIGHT: &str = r#"{ "layers":[
        {
         "objects":[
                {
                 "id":1,
                 "type":"light",
                 "x":8
                }],
         "type":"objectgroup"
        }]
}"#;

    #[test]
    fn a_property_the_object_lacks_is_added_as_tiled_writes_it() {
        let out = set(LIGHT, 1, "radius", Prop::Number(24.0)).unwrap();
        let entry = "\"properties\":[\n                        {\n                         \"name\":\"radius\",\n                         \"type\":\"float\",\n                         \"value\":24\n                        }],\n                 ";
        assert_eq!(out, LIGHT.replace("\"type\":\"light\"", &format!("{entry}\"type\":\"light\"")));
        // A second one joins the list, after the first.
        let out = set(&out, 1, "color", Prop::Color([255, 32, 16, 255])).unwrap();
        let color = "}, \n                        {\n                         \"name\":\"color\",\n                         \"type\":\"color\",\n                         \"value\":\"#ffff2010\"\n                        }]";
        assert!(out.contains(&format!("\"value\":24\n                        {color}")), "{out}");
        // An enum's value carries its type's name.
        let out = set(&out, 1, "kind", Prop::Text("spot".into())).unwrap();
        assert!(out.contains("\"name\":\"kind\",\n                         \"propertytype\":\"light_kind\",\n                         \"type\":\"string\",\n                         \"value\":\"spot\""), "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["layers"][0]["objects"][0]["properties"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_property_the_object_has_gets_its_new_value_in_place() {
        let text = set(LIGHT, 1, "radius", Prop::Number(24.0)).unwrap();
        assert_eq!(set(&text, 1, "radius", Prop::Number(40.5)).unwrap(), text.replace("\"value\":24", "\"value\":40.5"));
        // A number from the panel is written as short as an f32 shows it.
        assert!(set(&text, 1, "radius", Prop::Number(1.1f32 as f64)).unwrap().contains("\"value\":1.1\n"));
    }

    #[test]
    fn setting_the_value_a_property_already_has_writes_nothing() {
        // 64 is the project's radius of a light; soft its shadow.
        assert_eq!(set(LIGHT, 1, "radius", Prop::Number(64.0)).unwrap(), LIGHT);
        assert_eq!(set(LIGHT, 1, "shadow", Prop::Text("soft".into())).unwrap(), LIGHT);
        let text = set(LIGHT, 1, "radius", Prop::Number(24.0)).unwrap();
        assert_eq!(set(&text, 1, "radius", Prop::Number(24.0)).unwrap(), text);
    }

    #[test]
    fn a_position_is_written_as_the_shortest_number_that_reads_back_the_same() {
        let out = moved(LIGHT, 1, Vec2::new(0.1, 0.3)).unwrap();
        assert!(out.contains("\"x\":0.1,") && out.contains("\"y\":0.3\n"), "{out}");
        let out = moved(LIGHT, 1, Vec2::new(16.0, 1e-3)).unwrap();
        assert!(out.contains("\"x\":16,") && out.contains("\"y\":0.001\n"), "{out}");
    }

    #[test]
    fn a_property_is_refused_a_value_its_type_does_not_take() {
        assert!(set(LIGHT, 1, "kind", Prop::Text("flood".into())).unwrap_err().contains("point, spot"));
        assert!(set(LIGHT, 1, "radius", Prop::Bool(true)).unwrap_err().contains("radius"));
        assert!(set(LIGHT, 1, "map", Prop::Object(2)).unwrap_err().contains("in Tiled"));
    }

    #[test]
    fn a_file_property_is_written_as_the_path_given() {
        let text = set(LIGHT, 1, "map", Prop::File("../audio/blip.wav".into())).unwrap();
        assert!(text.contains("\"type\":\"file\"") && text.contains("\"value\":\"../audio/blip.wav\""), "{text}");
    }

    #[test]
    fn a_tmx_map_and_an_unknown_id_are_refused() {
        assert!(edit_map(Path::new("map.tmx"), MAP, &MapEdit::Move { id: 1, to: Vec2::ZERO }).unwrap_err().contains("only a .tmj map"));
        assert!(moved(MAP, 7, Vec2::ZERO).unwrap_err().contains("no object has the id 7"));
    }

    fn resized(text: &str, id: u32, min: Vec2, size: Vec2) -> Result<String, String> {
        edit_map(Path::new("map.tmj"), text, &MapEdit::Resize { id, min: Some(min), size })
    }

    const BOX: &str = r#"{ "layers":[
        {
         "objects":[
                {
                 "height":8,
                 "id":1,
                 "width":16,
                 "x":8,
                 "y":8
                },
                {
                 "gid":3,
                 "height":16,
                 "id":2,
                 "width":8,
                 "x":40,
                 "y":24
                },
                {
                 "height":0,
                 "id":3,
                 "point":true,
                 "width":0,
                 "x":4,
                 "y":4
                }],
         "offsetx":2,
         "type":"objectgroup"
        }]
}"#;

    #[test]
    fn a_resize_replaces_the_corner_and_the_size() {
        let out = resized(BOX, 1, Vec2::new(2.0, 8.0), Vec2::new(24.0, 16.0)).unwrap();
        let expected = BOX.replacen("\"height\":8,", "\"height\":16,", 1).replacen("\"width\":16,", "\"width\":24,", 1).replacen("\"x\":8,", "\"x\":0,", 1);
        assert_eq!(out, expected);
        assert_eq!(resized(BOX, 1, Vec2::new(10.0, 8.0), Vec2::new(16.0, 8.0)).unwrap(), BOX, "the same box: the same text");
    }

    #[test]
    fn a_resized_tile_object_is_written_by_its_new_bottom_left_corner() {
        // Top-left (42, 8) in the map, 8 by 16: stored at (40, 24). Made 16 by 24 from the same top-left: stored at (40, 32).
        let out = resized(BOX, 2, Vec2::new(42.0, 8.0), Vec2::new(16.0, 24.0)).unwrap();
        let expected = BOX.replacen("\"height\":16,", "\"height\":24,", 1).replacen("\"width\":8,", "\"width\":16,", 1).replacen("\"y\":24", "\"y\":32", 1);
        assert_eq!(out, expected);
    }

    #[test]
    fn a_point_and_a_size_under_a_pixel_are_refused() {
        assert!(resized(BOX, 3, Vec2::ZERO, Vec2::new(8.0, 8.0)).unwrap_err().contains("is a point"));
        assert!(resized(BOX, 1, Vec2::ZERO, Vec2::new(0.0, 8.0)).unwrap_err().contains("at least one pixel"));
    }

    #[test]
    fn add_with_name_and_resize_preserving_position_return_outcome_in_one_pass() {
        let outcome = edit_map_outcome(
            Path::new("map.tmj"),
            TWO,
            &MapEdit::Add { class: "entry".into(), at: Vec2::new(16.0, 32.0), name: Some("start".into()) },
        )
        .unwrap();
        assert_eq!(outcome.object_id, Some(3));
        assert!(outcome.changed);
        assert!(outcome.text.contains("\"name\":\"start\""), "{}", outcome.text);
        assert!(outcome.text.contains("\"nextobjectid\":4"), "{}", outcome.text);

        // Resizing a normal box with `min: None` preserves its existing (x, y).
        let box_out = edit_map_outcome(
            Path::new("map.tmj"),
            BOX,
            &MapEdit::Resize { id: 1, min: None, size: Vec2::new(24.0, 16.0) },
        )
        .unwrap();
        assert_eq!(box_out.object_id, Some(1));
        assert!(box_out.changed);
        assert_eq!(box_out.text, BOX.replacen("\"height\":8,", "\"height\":16,", 1).replacen("\"width\":16,", "\"width\":24,", 1));
        let box_noop = edit_map_outcome(
            Path::new("map.tmj"),
            BOX,
            &MapEdit::Resize { id: 1, min: None, size: Vec2::new(16.0, 8.0) },
        )
        .unwrap();
        assert!(!box_noop.changed);
        assert_eq!(box_noop.text, BOX);

        // Resizing a tile object with `min: None` preserves its top-left corner by shifting bottom-left `y`.
        let tile_out = edit_map_outcome(
            Path::new("map.tmj"),
            BOX,
            &MapEdit::Resize { id: 2, min: None, size: Vec2::new(16.0, 24.0) },
        )
        .unwrap();
        assert_eq!(tile_out.object_id, Some(2));
        assert!(tile_out.changed);
        let expected_tile = BOX.replacen("\"height\":16,", "\"height\":24,", 1).replacen("\"width\":8,", "\"width\":16,", 1).replacen("\"y\":24", "\"y\":32", 1);
        assert_eq!(tile_out.text, expected_tile);
    }

    #[test]
    fn rename_updates_top_level_object_name_in_place() {
        let added = edited(TWO, add("entry", Vec2::new(16.0, 32.0)));
        let renamed = edited(&added, MapEdit::Rename { id: 3, name: "start".into() });
        assert_eq!(renamed, added.replacen("\"name\":\"\"", "\"name\":\"start\"", 1));
        assert_eq!(edited(&renamed, MapEdit::Rename { id: 3, name: "start".into() }), renamed, "same name writes nothing");
    }

    #[test]
    fn fill_map_layer_and_set_map_layer_property_validate_and_round_trip() {
        let map_json = r#"{
  "compressionlevel": -1,
  "height": 3,
  "infinite": false,
  "layers": [
    {
      "data": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
      "height": 3,
      "id": 1,
      "name": "ground",
      "opacity": 1,
      "type": "tilelayer",
      "visible": true,
      "width": 4,
      "x": 0,
      "y": 0
    },
    {
      "draworder": "topdown",
      "id": 2,
      "name": "entities",
      "objects": [],
      "opacity": 1,
      "type": "objectgroup",
      "visible": true,
      "x": 0,
      "y": 0
    }
  ],
  "nextlayerid": 3,
  "nextobjectid": 1,
  "orientation": "orthogonal",
  "renderorder": "right-down",
  "tiledversion": "1.12.2",
  "tileheight": 16,
  "tilesets": [{"columns": 4, "firstgid": 1, "image": "tiles.png", "imageheight": 4, "imagewidth": 16, "margin": 0, "name": "t", "spacing": 0, "tilecount": 4, "tileheight": 4, "tilewidth": 4}],
  "tilewidth": 16,
  "type": "map",
  "version": "1.10",
  "width": 4
}"#;
        let room = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/assets/tiled/room.tmj");
        let path = room.as_path();

        // Fill rect + cell on tile layer.
        let filled = fill_map_layer(path, map_json, "ground", 2, &[(0, 2, 4, 1)], &[(1, 0)]).unwrap();
        assert_eq!(filled.cells_written, 5);
        let parsed = TiledMap::parse(path, &filled.text).unwrap();
        let layer = parsed.layer("ground").unwrap();
        assert_eq!(layer.cell(1, 0).0, 2);
        assert_eq!(layer.cell(3, 2).0, 2);
        assert_eq!(layer.cell(0, 0).0, 0);

        // Set known tile_layer properties (`layer`, `solid`, `material`) and custom property.
        let with_depth = set_map_layer_property(path, &filled.text, "ground", "layer", Prop::Number(12.0)).unwrap();
        let with_solid = set_map_layer_property(path, &with_depth, "ground", "solid", Prop::Bool(true)).unwrap();
        let with_mat = set_map_layer_property(path, &with_solid, "ground", "material", Prop::File("shaders/stone.wgsl".into())).unwrap();
        let with_zone = set_map_layer_property(path, &with_mat, "ground", "zone", Prop::Text("crypt".into())).unwrap();
        // Updating existing property in place and no-op check.
        let updated_zone = set_map_layer_property(path, &with_zone, "ground", "zone", Prop::Text("vault".into())).unwrap();
        assert_eq!(set_map_layer_property(path, &updated_zone, "ground", "zone", Prop::Text("vault".into())).unwrap(), updated_zone);

        let parsed = TiledMap::parse(path, &updated_zone).unwrap();
        let layer = parsed.layer("ground").unwrap();
        assert_eq!(layer.prop("layer"), Some(&Prop::Number(12.0)));
        assert_eq!(layer.prop("solid"), Some(&Prop::Bool(true)));
        assert_eq!(layer.prop("zone"), Some(&Prop::Text("vault".into())));
        assert!(matches!(layer.prop("material"), Some(Prop::File(p)) if p.ends_with("shaders/stone.wgsl")));

        // Refusals: object layer, missing layer, out-of-bounds rect/cell, .tmx path.
        assert!(fill_map_layer(path, map_json, "entities", 1, &[], &[]).is_err());
        assert!(fill_map_layer(path, map_json, "missing", 1, &[], &[]).unwrap_err().ends_with("map has no tile layer 'missing'; its tile layers: 'ground'"));
        let stray = fill_map_layer(path, map_json, "ground", 5, &[], &[(0, 0)]).unwrap_err();
        assert!(stray.ends_with("gid 5 is not a tile of any of the map's tilesets (tile gids: 1..=4; 0 clears)"), "{stray}");
        assert_eq!(fill_map_layer(path, map_json, "ground", 0, &[], &[(0, 0)]).unwrap().cells_written, 1);
        assert!(fill_map_layer(path, map_json, "ground", 1, &[(2, 2, 4, 1)], &[]).is_err());
        assert!(fill_map_layer(Path::new("room.tmx"), map_json, "ground", 1, &[], &[]).is_err());
        assert!(set_map_layer_property(path, map_json, "entities", "solid", Prop::Bool(true)).is_err());
        assert!(set_map_layer_property(path, map_json, "missing", "solid", Prop::Bool(true)).is_err());
    }
}
