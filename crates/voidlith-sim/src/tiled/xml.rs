//! Tiled's XML formats, `.tmx` maps and `.tsx` tilesets, read into the shape of its JSON
//! formats (`.tmj`, `.tsj`), so that one reader serves both. Each
//! element becomes the object Tiled's JSON writer makes of it: attributes become members,
//! numbers and flags typed as the JSON has them, and child elements become the JSON's
//! `properties`, `tilesets`, `layers`, `objects`, `tiles`, `animation` and `data`. Object
//! templates (`.tx`) become the JSON of a `.tj`.

use roxmltree::Node;
use serde_json::{Map, Value};

/// Attributes that are numbers in Tiled's JSON. Any other attribute stays text, so that a
/// name such as `12` is not taken for a number.
const NUMBERS: &[&str] = &[
    "width", "height", "tilewidth", "tileheight", "firstgid", "tilecount", "columns", "margin", "spacing", "id", "tileid", "duration", "x", "y", "offsetx",
    "offsety", "parallaxx", "parallaxy", "parallaxoriginx", "parallaxoriginy", "opacity", "gid", "rotation", "nextlayerid", "nextobjectid",
    "compressionlevel", "hexsidelength", "probability",
];

/// Attributes that are `0` or `1` in the XML and `false` or `true` in the JSON.
const FLAGS: &[&str] = &["visible", "infinite", "locked", "repeatx", "repeaty"];

/// Reads the text of a `.tmx`, `.tsx` or `.tx` file into the JSON Tiled would have written
/// for it.
pub(super) fn to_json(text: &str) -> Result<Value, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    match root.tag_name().name() {
        "map" => Ok(map(root)),
        "tileset" => Ok(tileset(root)),
        "template" => Ok(template(root)),
        other => Err(format!("the XML file's root is <{other}>, not a Tiled <map>, <tileset> or <template>")),
    }
}

/// An object template: its object, and the tileset its tile object's `gid` counts in.
fn template(node: Node) -> Value {
    let mut out = Map::new();
    out.insert("type".into(), "template".into());
    if let Some(t) = child(node, "tileset") {
        out.insert("tileset".into(), tileset(t));
    }
    if let Some(o) = child(node, "object") {
        out.insert("object".into(), object(o));
    }
    Value::Object(out)
}

/// An `<object>`: its attributes, its properties and its shape as the JSON gives it:
/// `ellipse` or `point` set to true, or `polygon` or `polyline` as a list of `{x, y}`.
/// `<text>` is not read.
fn object(node: Node) -> Value {
    let mut out = with_properties(node, attributes(node));
    for n in elements(node) {
        let name = n.tag_name().name();
        match name {
            "ellipse" | "point" => {
                out.insert(name.into(), true.into());
            }
            "polygon" | "polyline" => {
                let points = n.attribute("points").unwrap_or("").split_whitespace().filter_map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some(serde_json::json!({ "x": number(x)?, "y": number(y)? }))
                });
                out.insert(name.into(), Value::Array(points.collect()));
            }
            _ => {}
        }
    }
    Value::Object(out)
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    elements(node).find(|n| n.has_tag_name(name))
}

/// A number as Tiled's JSON writes it: an integer where it is one, so that it reads back as
/// one.
fn number(text: &str) -> Option<Value> {
    let t = text.trim();
    if let Ok(i) = t.parse::<i64>() {
        return Some(i.into());
    }
    t.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number)
}

/// The element's attributes as members of a JSON object.
fn attributes(node: Node) -> Map<String, Value> {
    let mut out = Map::new();
    for a in node.attributes() {
        let (k, v) = (a.name(), a.value());
        let value = if NUMBERS.contains(&k) {
            number(v).unwrap_or_else(|| v.into())
        } else if FLAGS.contains(&k) {
            Value::Bool(v.trim() != "0")
        } else {
            v.into()
        };
        out.insert(k.to_string(), value);
    }
    out
}

/// `<properties>` as the JSON's list of `{name, type, value}`, each value typed by its
/// `type`: a string when there is none, as in Tiled. A long text is the element's content
/// instead of its `value`. A `class` property's members are an object, as in the JSON.
fn properties(node: Node) -> Option<Value> {
    let list = child(node, "properties")?;
    let props = elements(list)
        .filter(|p| p.has_tag_name("property"))
        .map(|p| {
            let mut out = attributes(p);
            let kind = p.attribute("type").unwrap_or("string");
            let text = p.attribute("value").map(str::to_string).unwrap_or_else(|| p.text().unwrap_or("").to_string());
            let value = match kind {
                "bool" => Value::Bool(text.trim() == "true"),
                "int" | "float" | "object" => number(&text).unwrap_or(Value::Null),
                "class" => Value::Object(
                    properties(p)
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|m| Some((m.get("name")?.as_str()?.to_string(), m.get("value")?.clone())))
                        .collect(),
                ),
                _ => Value::String(text),
            };
            out.insert("type".into(), kind.into());
            out.insert("value".into(), value);
            Value::Object(out)
        })
        .collect();
    Some(Value::Array(props))
}

fn with_properties(node: Node, mut out: Map<String, Value>) -> Map<String, Value> {
    if let Some(p) = properties(node) {
        out.insert("properties".into(), p);
    }
    out
}

fn map(node: Node) -> Value {
    let mut out = with_properties(node, attributes(node));
    out.insert("type".into(), "map".into());
    let tilesets = elements(node).filter(|n| n.has_tag_name("tileset")).map(tileset).collect();
    out.insert("tilesets".into(), Value::Array(tilesets));
    out.insert("layers".into(), Value::Array(layers(node)));
    Value::Object(out)
}

/// A tileset: in a map, a `firstgid` and the `source` of a `.tsx`, or the whole tileset
/// embedded; or the root of a `.tsx`.
fn tileset(node: Node) -> Value {
    let mut out = with_properties(node, attributes(node));
    if node.attribute("source").is_some() {
        return Value::Object(out);
    }
    out.insert("type".into(), "tileset".into());
    if let Some(img) = child(node, "image") {
        image(img, &mut out);
    }
    if let Some(o) = child(node, "tileoffset") {
        out.insert("tileoffset".into(), Value::Object(attributes(o)));
    }
    let tiles: Vec<Value> = elements(node).filter(|n| n.has_tag_name("tile")).map(tile).collect();
    if !tiles.is_empty() {
        out.insert("tiles".into(), Value::Array(tiles));
    }
    Value::Object(out)
}

/// `<image source width height trans>` as the JSON's `image`, `imagewidth`, `imageheight`
/// and `transparentcolor`.
fn image(node: Node, out: &mut Map<String, Value>) {
    if let Some(src) = node.attribute("source") {
        out.insert("image".into(), src.into());
    }
    for (from, to) in [("width", "imagewidth"), ("height", "imageheight")] {
        if let Some(n) = node.attribute(from).and_then(number) {
            out.insert(to.into(), n);
        }
    }
    if let Some(trans) = node.attribute("trans") {
        out.insert("transparentcolor".into(), format!("#{trans}").into());
    }
}

/// One `<tile>` of a tileset: its properties, its animation, its collision shapes from
/// Tiled's collision editor (an `<objectgroup>`, as the JSON's `objectgroup`) and, in an
/// image-collection tileset, its image.
fn tile(node: Node) -> Value {
    let mut out = with_properties(node, attributes(node));
    if let Some(group) = child(node, "objectgroup") {
        let mut g = attributes(group);
        g.insert("objects".into(), Value::Array(elements(group).filter(|o| o.has_tag_name("object")).map(object).collect()));
        out.insert("objectgroup".into(), Value::Object(g));
    }
    if let Some(img) = child(node, "image") {
        image(img, &mut out);
    }
    if let Some(anim) = child(node, "animation") {
        let frames = elements(anim).filter(|f| f.has_tag_name("frame")).map(|f| Value::Object(attributes(f))).collect();
        out.insert("animation".into(), Value::Array(frames));
    }
    Value::Object(out)
}

/// The layers among an element's children, in file order: those of a map or of a group.
fn layers(node: Node) -> Vec<Value> {
    elements(node)
        .filter_map(|n| {
            let kind = match n.tag_name().name() {
                "layer" => "tilelayer",
                "objectgroup" => "objectgroup",
                "imagelayer" => "imagelayer",
                "group" => "group",
                _ => return None,
            };
            let mut out = with_properties(n, attributes(n));
            out.insert("type".into(), kind.into());
            match kind {
                "tilelayer" => {
                    if let Some(d) = child(n, "data") {
                        data(d, &mut out);
                    }
                }
                "objectgroup" => {
                    let objects = elements(n).filter(|o| o.has_tag_name("object")).map(object).collect();
                    out.insert("objects".into(), Value::Array(objects));
                }
                "imagelayer" => {
                    if let Some(img) = child(n, "image") {
                        image(img, &mut out);
                    }
                }
                _ => {
                    out.insert("layers".into(), Value::Array(layers(n)));
                }
            }
            Some(Value::Object(out))
        })
        .collect()
}

/// A tile layer's `<data>`: CSV and Tiled's old `<tile gid>` elements become the JSON's
/// array of gids; base64, compressed or not, stays the text it is, with its `encoding` and
/// `compression`, as the JSON keeps it. An infinite map's layer holds `<chunk>` elements
/// instead, which become the JSON's `chunks`, each with its place, size and data.
fn data(node: Node, out: &mut Map<String, Value>) {
    let encoding = node.attribute("encoding");
    match encoding {
        Some("base64") => {
            out.insert("encoding".into(), "base64".into());
            out.insert("compression".into(), node.attribute("compression").unwrap_or("").into());
        }
        Some("csv") | None => {}
        Some(other) => {
            out.insert("encoding".into(), other.into());
            return;
        }
    }
    let chunks: Vec<Value> = elements(node)
        .filter(|c| c.has_tag_name("chunk"))
        .map(|c| {
            let mut chunk = attributes(c);
            chunk.insert("data".into(), gids(c, encoding));
            Value::Object(chunk)
        })
        .collect();
    if chunks.is_empty() {
        out.insert("data".into(), gids(node, encoding));
    } else {
        out.insert("chunks".into(), Value::Array(chunks));
    }
}

/// The gids of a `<data>` or a `<chunk>`, as the JSON has them: base64 text as it is, CSV
/// and `<tile>` elements as an array.
fn gids(node: Node, encoding: Option<&str>) -> Value {
    let text = node.text().unwrap_or("").trim();
    match encoding {
        Some("csv") => Value::Array(text.split(',').map(|g| g.trim().parse::<u64>().unwrap_or(0).into()).collect()),
        Some(_) => text.into(),
        None => Value::Array(elements(node).filter(|t| t.has_tag_name("tile")).map(|t| t.attribute("gid").and_then(|g| g.parse::<u64>().ok()).unwrap_or(0).into()).collect()),
    }
}
