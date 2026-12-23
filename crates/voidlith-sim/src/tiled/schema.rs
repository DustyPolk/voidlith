//! Consolidated Tiled project schema (`TiledSchema`): combines the built-in engine project
//! (`assets/tiled/voidlith.tiled-project`) with an optional game `.tiled-project` discovered
//! through `crate::files`, and owns class/member lookup, enum validation, default filling,
//! unified `Prop` JSON encoding, and schema-aware string-to-`Prop` parsing (SPEC 8.8, 18.7).

use crate::world::tilemap::Prop;
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

/// Parses a 6-digit `RRGGBB` or 8-digit `AARRGGBB` hex string (without leading `#`) into
/// `[r, g, b, a]` bytes.
pub(super) fn parse_hex_color(hex: &str) -> Option<[u8; 4]> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]),
        8 => Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, (v >> 24) as u8]),
        _ => None,
    }
}

/// Parses Tiled's `#RRGGBB` or `#AARRGGBB` colour string into `[r, g, b, a]` bytes.
pub fn parse_tiled_color(s: &str) -> Result<[u8; 4], String> {
    let err = || format!("invalid color '{s}': expected #RRGGBB or #AARRGGBB");
    let hex = s.strip_prefix('#').ok_or_else(err)?;
    parse_hex_color(hex).ok_or_else(err)
}

/// Formats `[r, g, b, a]` bytes as Tiled's `#AARRGGBB` colour string.
pub fn format_tiled_color([r, g, b, a]: [u8; 4]) -> String {
    format!("#{a:02x}{r:02x}{g:02x}{b:02x}")
}

/// Serializes a finite number for Tiled JSON: exact integers without `.0`, values that fit an
/// `f32` without widening noise as the shortest `f32` decimal, else full finite `f64`.
pub(super) fn json_number(v: f64) -> Result<Value, String> {
    if !v.is_finite() {
        return Err(format!("expected a finite number, got {v}"));
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return Ok(Value::from(v as i64));
    }
    let f = v as f32;
    if (f as f64) == v {
        serde_json::from_str(&f.to_string()).map_err(|_| format!("expected a finite number, got {v}"))
    } else {
        serde_json::Number::from_f64(v).map(Value::Number).ok_or_else(|| format!("expected a finite number, got {v}"))
    }
}

/// Explicit or automatic type hint when parsing a string into a Tiled [`Prop`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PropTypeHint {
    Auto,
    String,
    Int,
    Float,
    Bool,
    Color,
    File,
}

impl PropTypeHint {
    /// Parses a CLI or user-facing type hint (`auto`, `string`, `int`, `float`, `bool`, `color`, `file`).
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "string" | "str" | "text" => Ok(Self::String),
            "int" | "integer" => Ok(Self::Int),
            "float" | "number" => Ok(Self::Float),
            "bool" | "boolean" => Ok(Self::Bool),
            "color" | "colour" => Ok(Self::Color),
            "file" | "path" => Ok(Self::File),
            _ => Err(format!("invalid --type '{s}': expected auto, string, int, float, bool, color, or file")),
        }
    }
}

/// A validated Tiled JSON custom property entry (`{name, [propertytype], type, value}`).
#[derive(Clone, Debug, PartialEq)]
pub struct EncodedProp {
    pub name: String,
    pub kind: String,
    pub property_type: Option<String>,
    pub value: Value,
}

impl EncodedProp {
    /// Renders this encoded property as a Tiled JSON object in Tiled's canonical key order.
    pub fn to_json_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::from(self.name.as_str()));
        if let Some(pt) = &self.property_type {
            map.insert("propertytype".into(), Value::from(pt.as_str()));
        }
        map.insert("type".into(), Value::from(self.kind.as_str()));
        map.insert("value".into(), self.value.clone());
        Value::Object(map)
    }

    /// Returns the ordered `(key, value)` pairs for in-place `.tmj` patching.
    pub(super) fn to_entry_members(&self) -> Vec<(&'static str, Value)> {
        let mut members = Vec::with_capacity(4);
        members.push(("name", Value::from(self.name.as_str())));
        if let Some(pt) = &self.property_type {
            members.push(("propertytype", Value::from(pt.as_str())));
        }
        members.push(("type", Value::from(self.kind.as_str())));
        members.push(("value", self.value.clone()));
        members
    }
}

/// One member of a Tiled custom class.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SchemaMember {
    pub name: String,
    pub kind: String,
    pub property_type: Option<String>,
    pub default: Value,
}

#[derive(Clone, Debug, PartialEq)]
struct SchemaClass {
    name: String,
    is_object: bool,
    members: Vec<SchemaMember>,
}

/// Merged Tiled project schema: the engine's built-in `assets/tiled/voidlith.tiled-project`
/// optionally overlaid with a game's `.tiled-project`.
///
/// Game definitions deterministically override or extend built-in classes and enums of the same
/// name, while preserving built-in order first followed by newly declared game types.
#[derive(Clone, Debug, PartialEq)]
pub struct TiledSchema {
    classes: Vec<SchemaClass>,
    enums: Vec<(String, Vec<String>)>,
}

impl TiledSchema {
    /// The built-in engine schema, parsed once from `assets/tiled/voidlith.tiled-project`.
    pub fn engine() -> &'static TiledSchema {
        static ENGINE: OnceLock<TiledSchema> = OnceLock::new();
        ENGINE.get_or_init(|| {
            let doc: Value = serde_json::from_str(include_str!("../../../../assets/tiled/voidlith.tiled-project"))
                .expect("the engine's Tiled project is JSON");
            Self::from_doc(&doc)
        })
    }

    /// Constructs a merged schema purely in memory from the built-in engine project and an
    /// optional game `.tiled-project` JSON string. Touches no filesystem.
    pub fn from_project_json(game_project_json: Option<&str>) -> Result<TiledSchema, String> {
        let mut schema = Self::engine().clone();
        if let Some(text) = game_project_json {
            let doc: Value = serde_json::from_str(text).map_err(|e| format!("tiled project is not JSON: {e}"))?;
            schema.merge_doc(&doc);
        }
        Ok(schema)
    }

    /// Discovers any `.tiled-project` in `dir` or its ancestor directories through
    /// `crate::files` (supporting both loose directories and mounted [`crate::files::Pack`]s)
    /// and merges it onto the built-in engine schema.
    pub fn for_dir(dir: impl AsRef<Path>) -> Result<TiledSchema, String> {
        Self::load_for_dir(dir.as_ref()).map(|(schema, _)| schema)
    }

    /// Like [`for_dir`](Self::for_dir), also returning the discovered `.tiled-project` file path
    /// when one was found so callers such as `TiledMap::read` can record it in `files`.
    pub(super) fn load_for_dir(dir: &Path) -> Result<(TiledSchema, Option<PathBuf>), String> {
        let mut schema = Self::engine().clone();
        let Some(file) = discover_project_file(dir) else {
            return Ok((schema, None));
        };
        let text = crate::files::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let doc: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{}: is not JSON: {e}; save the project again in Tiled", file.display()))?;
        schema.merge_doc(&doc);
        Ok((schema, Some(file)))
    }

    fn from_doc(doc: &Value) -> TiledSchema {
        let mut schema = TiledSchema { classes: Vec::new(), enums: Vec::new() };
        schema.merge_doc(doc);
        schema
    }

    /// Merges `propertyTypes` from `doc` onto `self` with game-overrides-engine precedence:
    /// - A class with an existing name merges members (overriding same-named members, appending
    ///   new members) and retains `is_object` if either definition marks it for objects.
    /// - A new class is appended.
    /// - An enum with an existing name replaces its allowed values; a new enum is appended.
    fn merge_doc(&mut self, doc: &Value) {
        let Some(types) = doc.get("propertyTypes").and_then(Value::as_array) else { return };
        for t in types {
            let Some(kind) = t.get("type").and_then(Value::as_str) else { continue };
            let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            match kind {
                "enum" => {
                    let values: Vec<String> = t
                        .get("values")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| Some(v.as_str()?.to_string()))
                        .collect();
                    if let Some(existing) = self.enums.iter_mut().find(|(n, _)| *n == name) {
                        existing.1 = values;
                    } else {
                        self.enums.push((name, values));
                    }
                }
                "class" => {
                    let is_object = t.get("useAs").and_then(Value::as_array).is_some_and(|u| u.iter().any(|x| x == "object"));
                    let members: Vec<SchemaMember> = t
                        .get("members")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(SchemaMember::from_value)
                        .collect();
                    if let Some(existing) = self.classes.iter_mut().find(|c| c.name == name) {
                        existing.is_object |= is_object;
                        for gm in members {
                            if let Some(em) = existing.members.iter_mut().find(|m| m.name == gm.name) {
                                *em = gm;
                            } else {
                                existing.members.push(gm);
                            }
                        }
                    } else {
                        self.classes.push(SchemaClass { name, is_object, members });
                    }
                }
                _ => {}
            }
        }
    }

    /// Names of all object classes (`useAs` includes `"object"`), engine classes first followed by
    /// game-added classes in declaration order.
    pub fn object_classes(&self) -> Vec<&str> {
        self.classes.iter().filter(|c| c.is_object).map(|c| c.name.as_str()).collect()
    }

    /// Whether `class` is a declared object class in this schema.
    pub fn has_object_class(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c.is_object && c.name == class)
    }

    /// The Tiled type and optional `propertyType` (enum or class name) of member `name` on `class`.
    pub fn class_member(&self, class: &str, name: &str) -> Option<(&str, Option<&str>)> {
        let m = self.member(class, name)?;
        Some((m.kind.as_str(), m.property_type.as_deref()))
    }

    /// Allowed string values of enum `name`, in declaration order.
    pub fn enum_values(&self, name: &str) -> Option<&[String]> {
        self.enums.iter().find(|(n, _)| n == name).map(|(_, vals)| vals.as_slice())
    }

    pub(super) fn member(&self, class: &str, name: &str) -> Option<&SchemaMember> {
        self.class_members(class)?.iter().find(|m| m.name == name)
    }

    pub(super) fn object_member(&self, class: &str, name: &str) -> Option<&SchemaMember> {
        self.classes
            .iter()
            .find(|c| c.is_object && c.name == class)
            .and_then(|c| c.members.iter().find(|m| m.name == name))
    }

    fn class_members(&self, class: &str) -> Option<&[SchemaMember]> {
        self.classes.iter().find(|c| c.name == class).map(|c| c.members.as_slice())
    }

    /// Adds to `props` every default member of object class `class` that `props` does not already
    /// set: Tiled saves only the members a person changed, so both reading and writing consult
    /// this same merged schema.
    pub fn fill_defaults(&self, class: &str, props: &mut Vec<(String, Prop)>, dir: &Path) {
        if let Some(c) = self.classes.iter().find(|c| c.is_object && c.name == class) {
            self.fill_members(&c.members, props, dir);
        }
    }

    fn fill_members(&self, members: &[SchemaMember], props: &mut Vec<(String, Prop)>, dir: &Path) {
        for m in members {
            if props.iter().any(|(k, _)| k == &m.name) {
                continue;
            }
            if let Some(p) = self.decode_prop(Some(&m.kind), m.property_type.as_deref(), &m.default, dir) {
                props.push((m.name.clone(), p));
            }
        }
    }

    /// Decodes a Tiled JSON property value using its Tiled `kind` (`"color"`, `"file"`,
    /// `"object"`, `"class"`, etc.) and optional custom `property_type` (for nested classes).
    pub(super) fn decode_prop(&self, kind: Option<&str>, property_type: Option<&str>, value: &Value, dir: &Path) -> Option<Prop> {
        Some(match (kind, value) {
            (Some("color"), Value::String(s)) => Prop::Color(parse_tiled_color(s).ok()?),
            (Some("file"), Value::String(s)) => Prop::File(if s.is_empty() || s == "." { PathBuf::new() } else { dir.join(s) }),
            (Some("object"), v) => Prop::Object(v.as_u64()? as u32),
            (_, Value::Object(set)) => {
                let members = property_type.and_then(|c| self.class_members(c)).unwrap_or(&[]);
                let mut out: Vec<_> = set
                    .iter()
                    .filter_map(|(k, v)| {
                        let m = members.iter().find(|m| m.name == *k);
                        let k_ty = m.map(|m| m.kind.as_str());
                        let k_pt = m.and_then(|m| m.property_type.as_deref());
                        Some((k.clone(), self.decode_prop(k_ty, k_pt, v, dir)?))
                    })
                    .collect();
                self.fill_members(members, &mut out, dir);
                Prop::Class(out)
            }
            (_, Value::Bool(b)) => Prop::Bool(*b),
            (_, Value::Number(n)) => Prop::Number(n.as_f64()?),
            (_, Value::String(s)) => Prop::Text(s.clone()),
            _ => return None,
        })
    }

    /// Decodes a Tiled JSON `"properties"` array on a map, tileset, tile, layer, or object.
    pub(super) fn decode_props(&self, v: &Value, dir: &Path) -> Vec<(String, Prop)> {
        let Some(list) = v.get("properties").and_then(Value::as_array) else { return Vec::new() };
        list.iter()
            .filter_map(|p| {
                let name = p.get("name")?.as_str()?.to_string();
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("string");
                let prop_type = p.get("propertytype").and_then(Value::as_str);
                let prop = self.decode_prop(Some(kind), prop_type, p.get("value")?, dir)?;
                Some((name, prop))
            })
            .collect()
    }

    /// Validates and encodes a single `(name, value)` property for an optional class `class`,
    /// enforcing member types, finite numbers, and built-in/game enum choices.
    pub fn encode_prop(&self, class: Option<&str>, name: &str, value: &Prop) -> Result<EncodedProp, String> {
        self.encode_prop_with_fallback(class, false, name, value, None, None)
    }

    /// Encodes a list of `(name, Prop)` properties into Tiled JSON entries for `class`.
    pub(super) fn encode_props(&self, class: Option<&str>, props: &[(String, Prop)]) -> Result<Vec<Value>, String> {
        let mut out = Vec::with_capacity(props.len());
        for (name, value) in props {
            out.push(self.encode_prop(class, name, value)?.to_json_value());
        }
        Ok(out)
    }

    /// Single unified property encoder used by object edits, layer edits, and map/tileset
    /// builders. Resolves `(kind, property_type)` from schema member -> `fallback_*` -> inferred
    /// from `value`, validates finite numbers and enum membership against `self`, and emits a
    /// canonical [`EncodedProp`].
    pub(super) fn encode_prop_with_fallback(
        &self,
        class: Option<&str>,
        object_only: bool,
        name: &str,
        value: &Prop,
        fallback_kind: Option<&str>,
        fallback_property_type: Option<&str>,
    ) -> Result<EncodedProp, String> {
        if name.is_empty() {
            return Err("property name must not be empty".into());
        }
        let member = class.and_then(|c| if object_only { self.object_member(c, name) } else { self.member(c, name) });
        let (kind, property_type) = match member {
            Some(m) => (m.kind.as_str(), m.property_type.as_deref()),
            None => match fallback_kind {
                Some(k) => (k, fallback_property_type),
                None => (inferred_kind(value), fallback_property_type),
            },
        };
        let encoded_value = match (kind, value) {
            ("int", Prop::Number(v)) => {
                if !v.is_finite() {
                    return Err(format!("property '{name}' must be a finite number"));
                }
                Value::from(v.round() as i64)
            }
            ("float", Prop::Number(v)) => json_number(*v).map_err(|e| format!("property '{name}': {e}"))?,
            ("bool", Prop::Bool(b)) => Value::from(*b),
            ("color", Prop::Color(c)) => Value::from(format_tiled_color(*c)),
            ("file", Prop::File(p)) => Value::from(p.to_string_lossy().as_ref()),
            ("file", Prop::Text(t)) => Value::from(t.as_str()),
            ("string", Prop::Text(t)) => {
                if let Some(values) = property_type.and_then(|e| self.enum_values(e))
                    && !values.contains(t)
                {
                    return Err(format!("{name} is one of {}; {t:?} is not", values.join(", ")));
                }
                Value::from(t.as_str())
            }
            ("object", Prop::Object(id)) => Value::from(*id),
            ("class", Prop::Class(fields)) => self.encode_class_object(property_type, fields)?,
            (expected, other) => return Err(format!("{name} is a {expected} property; {other:?} is not one")),
        };
        Ok(EncodedProp {
            name: name.to_string(),
            kind: kind.to_string(),
            property_type: property_type.map(str::to_string),
            value: encoded_value,
        })
    }

    fn encode_class_object(&self, class_name: Option<&str>, fields: &[(String, Prop)]) -> Result<Value, String> {
        let mut obj = Map::new();
        for (k, v) in fields {
            let encoded = self.encode_prop(class_name, k, v)?;
            obj.insert(k.clone(), encoded.value);
        }
        Ok(Value::Object(obj))
    }

    /// Parses a raw string `raw` into a typed [`Prop`] using an explicit [`PropTypeHint`], else
    /// the schema member type for `(class, name)`, else `existing`'s type, else automatic literal
    /// inference (`true`/`false`, `#RRGGBB`/`#AARRGGBB`, finite number, or string).
    pub fn parse_prop(&self, class: Option<&str>, name: &str, existing: Option<&Prop>, raw: &str, hint: PropTypeHint) -> Result<Prop, String> {
        let existing_kind = existing.map(prop_kind_name);
        self.parse_prop_with_kind(class, false, name, existing_kind, raw, hint)
    }

    pub(super) fn parse_prop_with_kind(
        &self,
        class: Option<&str>,
        object_only: bool,
        name: &str,
        existing_kind: Option<&str>,
        raw: &str,
        hint: PropTypeHint,
    ) -> Result<Prop, String> {
        match hint {
            PropTypeHint::String => return Ok(Prop::Text(raw.to_string())),
            PropTypeHint::Bool => return parse_prop_for_kind(raw, "bool"),
            PropTypeHint::Int => return parse_prop_for_kind(raw, "int"),
            PropTypeHint::Float => return parse_prop_for_kind(raw, "float"),
            PropTypeHint::Color => return parse_prop_for_kind(raw, "color"),
            PropTypeHint::File => return parse_prop_for_kind(raw, "file"),
            PropTypeHint::Auto => {}
        }
        if let Some(member) = class.and_then(|c| if object_only { self.object_member(c, name) } else { self.member(c, name) }) {
            return parse_prop_for_kind(raw, &member.kind);
        }
        if let Some(kind) = existing_kind {
            return parse_prop_for_kind(raw, kind);
        }
        Ok(auto_parse_prop(raw))
    }
}

impl SchemaMember {
    fn from_value(v: &Value) -> Option<SchemaMember> {
        let name = v.get("name")?.as_str()?.to_string();
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("string").to_string();
        let property_type = v.get("propertyType").and_then(Value::as_str).map(str::to_string);
        let default = v.get("value").cloned().unwrap_or(Value::Null);
        Some(SchemaMember { name, kind, property_type, default })
    }
}

fn inferred_kind(value: &Prop) -> &'static str {
    match value {
        Prop::Number(_) => "float",
        Prop::Bool(_) => "bool",
        Prop::Color(_) => "color",
        Prop::File(_) => "file",
        Prop::Object(_) => "object",
        Prop::Class(_) => "class",
        Prop::Text(_) => "string",
    }
}

fn prop_kind_name(prop: &Prop) -> &'static str {
    match prop {
        Prop::Bool(_) => "bool",
        Prop::Number(_) => "float",
        Prop::Color(_) => "color",
        Prop::File(_) => "file",
        Prop::Text(_) | Prop::Object(_) | Prop::Class(_) => "string",
    }
}

fn parse_prop_for_kind(raw: &str, kind: &str) -> Result<Prop, String> {
    match kind {
        "string" => Ok(Prop::Text(raw.to_string())),
        "file" => Ok(Prop::File(PathBuf::from(raw))),
        "bool" => match raw.to_ascii_lowercase().as_str() {
            "true" => Ok(Prop::Bool(true)),
            "false" => Ok(Prop::Bool(false)),
            _ => Err(format!("invalid bool value '{raw}': expected true or false")),
        },
        "int" => {
            let n = raw.parse::<i64>().map_err(|_| format!("invalid int value '{raw}'"))?;
            Ok(Prop::Number(n as f64))
        }
        "float" => {
            let n = raw.parse::<f64>().map_err(|_| format!("invalid float value '{raw}'"))?;
            if !n.is_finite() {
                return Err(format!("invalid float value '{raw}': must be finite"));
            }
            Ok(Prop::Number(n))
        }
        "color" => Ok(Prop::Color(parse_tiled_color(raw)?)),
        _ => Ok(Prop::Text(raw.to_string())),
    }
}

fn auto_parse_prop(raw: &str) -> Prop {
    if raw == "true" {
        Prop::Bool(true)
    } else if raw == "false" {
        Prop::Bool(false)
    } else if let Ok(c) = parse_tiled_color(raw) {
        Prop::Color(c)
    } else if let Ok(n) = raw.parse::<f64>()
        && n.is_finite()
    {
        Prop::Number(n)
    } else {
        Prop::Text(raw.to_string())
    }
}

/// Normalizes `.` and `..` components without turning a relative path into an absolute one, so
/// mounted `Pack` prefixes match before falling back to disk ancestor walks.
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normals = 0usize;
    let mut rooted = false;
    for c in path.components() {
        match c {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => {
                rooted = true;
                out.push(c.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normals > 0 {
                    out.pop();
                    normals -= 1;
                } else if !rooted {
                    out.push("..");
                }
            }
            Component::Normal(p) => {
                out.push(p);
                normals += 1;
            }
        }
    }
    out
}

fn find_project_in_dir(folder: &Path) -> Option<PathBuf> {
    let name = crate::files::list_dir(folder)
        .into_iter()
        .find(|n| Path::new(n).extension().is_some_and(|e| e == "tiled-project"))?;
    Some(if folder.as_os_str().is_empty() { PathBuf::from(name) } else { folder.join(name) })
}

/// Walks `dir` and its ancestors via `crate::files::list_dir` for the first `*.tiled-project`
/// file (sorted by file name within each folder).
fn discover_project_file(dir: &Path) -> Option<PathBuf> {
    let clean = normalize_path(dir);
    if clean.is_absolute() {
        let start = crate::files::canonical(&clean);
        for folder in start.ancestors() {
            if let Some(found) = find_project_in_dir(folder) {
                return Some(found);
            }
        }
        return None;
    }

    // Relative path: search logical ancestors first so mounted `Pack` keys match even when a
    // folder of the same name exists on disk.
    for folder in clean.ancestors() {
        if let Some(found) = find_project_in_dir(folder) {
            return Some(found);
        }
    }

    // Fall back to canonical desktop ancestors (to find a `.tiled-project` above CWD).
    let probe = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let canon = crate::files::canonical(probe);
    let canon = if canon.is_absolute() { canon } else { crate::files::canonical(Path::new(".")) };
    if canon.is_absolute() {
        for folder in canon.ancestors() {
            if let Some(found) = find_project_in_dir(folder) {
                return Some(found);
            }
        }
    }
    None
}

/// The classes of the engine's Tiled project that are for objects, in the project's order:
/// `player`, `spawn`, `light`, `sound`, `door`, `bubble`, `entry`, `solid`.
pub fn object_classes() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| TiledSchema::engine().object_classes())
}

/// The names of the object classes a map in `dir` may use: the engine's, then those its game's
/// Tiled project adds.
pub fn object_classes_in(dir: &Path) -> Result<Vec<String>, String> {
    Ok(TiledSchema::for_dir(dir)?.object_classes().into_iter().map(str::to_string).collect())
}

/// The Tiled type of the member `name` of the engine project's class `class` (`float`, `int`,
/// `bool`, `color`, `string`, `file`), and the name of the enum its values come from, if any
/// (`kind` of a `light` is a `string` from `light_kind`).
pub fn class_member(class: &str, name: &str) -> Option<(&'static str, Option<&'static str>)> {
    TiledSchema::engine().class_member(class, name)
}

/// `class_member` for a map in `dir`, which also knows the object classes of the game's own
/// Tiled project.
pub fn class_member_in(dir: &Path, class: &str, name: &str) -> Option<(String, Option<String>)> {
    let schema = TiledSchema::for_dir(dir).ok()?;
    let (kind, pt) = schema.class_member(class, name)?;
    Some((kind.to_string(), pt.map(str::to_string)))
}

/// The values of the engine project's enum `name`, in the project's order (`light_shadow`:
/// none, hard, soft).
pub fn enum_values(name: &str) -> Option<&'static [String]> {
    TiledSchema::engine().enum_values(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiled::{MapEdit, ObjectLayerBuilder, TileLayerBuilder, TiledMap, TiledMapBuilder, TiledObjectBuilder, edit_map_with_schema};
    use glam::Vec2;

    const GAME_PROJECT: &str = r##"{
        "propertyTypes": [
            {
                "id": 100,
                "name": "coin_rarity",
                "type": "enum",
                "storageType": "string",
                "values": ["copper", "silver", "gold"],
                "valuesAsFlags": false
            },
            {
                "id": 101,
                "name": "biome_kind",
                "type": "enum",
                "storageType": "string",
                "values": ["cave", "forest", "ruins"],
                "valuesAsFlags": false
            },
            {
                "id": 102,
                "name": "coin",
                "type": "class",
                "useAs": ["object"],
                "members": [
                    {"name": "value", "type": "int", "value": 10},
                    {"name": "spin", "type": "float", "value": 1.5},
                    {"name": "shiny", "type": "bool", "value": true},
                    {"name": "tint", "type": "color", "value": "#ffffcc00"},
                    {"name": "chime", "type": "file", "value": "sfx/coin.wav"},
                    {"name": "label", "type": "string", "value": "gold"},
                    {"name": "rarity", "type": "string", "propertyType": "coin_rarity", "value": "copper"}
                ]
            },
            {
                "id": 103,
                "name": "tile_layer",
                "type": "class",
                "useAs": ["layer"],
                "members": [
                    {"name": "biome", "type": "string", "propertyType": "biome_kind", "value": "cave"}
                ]
            },
            {
                "id": 104,
                "name": "light",
                "type": "class",
                "useAs": ["object"],
                "members": [
                    {"name": "radius", "type": "float", "value": 96},
                    {"name": "flicker", "type": "bool", "value": true}
                ]
            }
        ]
    }"##;

    fn base_map_json() -> String {
        TiledMapBuilder::new(2, 2, 16, 16)
            .tile_layer(TileLayerBuilder::new("ground", 2, 2))
            .object_layer(
                ObjectLayerBuilder::new("things")
                    .object(TiledObjectBuilder::rect("c1", "coin", Vec2::new(8.0, 8.0), Vec2::new(16.0, 16.0)))
                    .object(TiledObjectBuilder::light("l1", Vec2::new(16.0, 16.0))),
            )
            .to_json()
            .unwrap()
    }

    #[test]
    fn game_class_defaults_fill_on_read_and_survive_default_elision_round_trip() {
        let schema = TiledSchema::from_project_json(Some(GAME_PROJECT)).unwrap();
        let path = Path::new("maps/room.tmj");
        let map_text = base_map_json();

        // 1. Fresh object with no explicit properties gets every game-defined default on read.
        let parsed = TiledMap::parse_with_schema(path, &map_text, &schema).unwrap();
        let coin = parsed.objects_named("c1").next().unwrap();
        assert_eq!(coin.prop("value"), Some(&Prop::Number(10.0)));
        assert_eq!(coin.prop("spin"), Some(&Prop::Number(1.5)));
        assert_eq!(coin.prop("shiny"), Some(&Prop::Bool(true)));
        assert_eq!(coin.prop("tint"), Some(&Prop::Color([0xff, 0xcc, 0x00, 0xff])));
        assert_eq!(coin.prop("chime"), Some(&Prop::File(PathBuf::from("maps/sfx/coin.wav"))));
        assert_eq!(coin.prop("label"), Some(&Prop::Text("gold".into())));
        assert_eq!(coin.prop("rarity"), Some(&Prop::Text("copper".into())));

        // 2. Setting a game class property to its default is elided as a no-op write, AND
        //    reloading still yields that default (regression for the active default-elision bug).
        let noop = edit_map_with_schema(path, &map_text, &MapEdit::SetProperty { id: 1, name: "value".into(), value: Prop::Number(10.0) }, &schema).unwrap();
        assert!(!noop.changed);
        assert_eq!(noop.text, map_text, "setting a game class member to its default writes nothing");
        let reloaded = TiledMap::parse_with_schema(path, &noop.text, &schema).unwrap();
        assert_eq!(reloaded.objects_named("c1").next().unwrap().prop("value"), Some(&Prop::Number(10.0)));

        // 3. Changing away from default then back to default round-trips cleanly.
        let edited = edit_map_with_schema(path, &map_text, &MapEdit::SetProperty { id: 1, name: "value".into(), value: Prop::Number(25.0) }, &schema).unwrap();
        assert!(edited.changed);
        let back = edit_map_with_schema(path, &edited.text, &MapEdit::SetProperty { id: 1, name: "value".into(), value: Prop::Number(10.0) }, &schema).unwrap();
        let reloaded = TiledMap::parse_with_schema(path, &back.text, &schema).unwrap();
        assert_eq!(reloaded.objects_named("c1").next().unwrap().prop("value"), Some(&Prop::Number(10.0)));

        // 4. Deterministic merge precedence: game overrides built-in `light.radius` (64 -> 96)
        //    and extends `light` with `flicker: true`, while keeping other built-in members.
        let light = parsed.objects_named("l1").next().unwrap();
        assert_eq!(light.prop("radius"), Some(&Prop::Number(96.0)), "game default overrides built-in");
        assert_eq!(light.prop("flicker"), Some(&Prop::Bool(true)), "game extends built-in class");
        assert_eq!(light.prop("shadow"), Some(&Prop::Text("soft".into())), "untouched built-in member preserved");
        assert_eq!(
            edit_map_with_schema(path, &map_text, &MapEdit::SetProperty { id: 2, name: "radius".into(), value: Prop::Number(96.0) }, &schema).unwrap().text,
            map_text,
            "writer elides against merged game default"
        );
    }

    #[test]
    fn game_defined_enums_validate_across_object_edits_layer_edits_and_builder() {
        let schema = TiledSchema::from_project_json(Some(GAME_PROJECT)).unwrap();
        let path = Path::new("maps/room.tmj");
        let map_text = base_map_json();

        // Object SetProperty: valid game enum accepted, invalid rejected naming choices.
        let ok_obj = edit_map_with_schema(path, &map_text, &MapEdit::SetProperty { id: 1, name: "rarity".into(), value: Prop::Text("gold".into()) }, &schema).unwrap();
        let ok_obj_doc: Value = serde_json::from_str(&ok_obj.text).unwrap();
        assert_eq!(ok_obj_doc["layers"][1]["objects"][0]["properties"][0]["propertytype"], "coin_rarity");
        assert_eq!(ok_obj_doc["layers"][1]["objects"][0]["properties"][0]["value"], "gold");
        let bad_obj = edit_map_with_schema(path, &map_text, &MapEdit::SetProperty { id: 1, name: "rarity".into(), value: Prop::Text("mithril".into()) }, &schema).unwrap_err();
        assert!(bad_obj.contains("copper, silver, gold") && bad_obj.contains("mithril"), "{bad_obj}");

        // Layer SetLayerProperty: valid game enum on extended tile_layer accepted, invalid rejected.
        let ok_layer = edit_map_with_schema(
            path,
            &map_text,
            &MapEdit::SetLayerProperty { layer: "ground".into(), name: "biome".into(), value: Prop::Text("ruins".into()) },
            &schema,
        )
        .unwrap();
        let ok_layer_doc: Value = serde_json::from_str(&ok_layer.text).unwrap();
        assert_eq!(ok_layer_doc["layers"][0]["properties"][0]["propertytype"], "biome_kind");
        assert_eq!(ok_layer_doc["layers"][0]["properties"][0]["value"], "ruins");
        let bad_layer = edit_map_with_schema(
            path,
            &map_text,
            &MapEdit::SetLayerProperty { layer: "ground".into(), name: "biome".into(), value: Prop::Text("desert".into()) },
            &schema,
        )
        .unwrap_err();
        assert!(bad_layer.contains("cave, forest, ruins") && bad_layer.contains("desert"), "{bad_layer}");

        // TiledMapBuilder: valid game enums accepted on objects & tile layers; invalid rejected.
        let built_ok = TiledMapBuilder::new(2, 2, 16, 16)
            .tile_layer(TileLayerBuilder::new("ground", 2, 2).property("biome", Prop::Text("forest".into())))
            .object_layer(
                ObjectLayerBuilder::new("things")
                    .object(TiledObjectBuilder::rect("c1", "coin", Vec2::ZERO, Vec2::splat(16.0)).property("rarity", Prop::Text("silver".into()))),
            )
            .to_json_with_schema(&schema)
            .unwrap();
        let built_map = TiledMap::parse_with_schema(path, &built_ok, &schema).unwrap();
        assert_eq!(built_map.layer("ground").unwrap().prop("biome"), Some(&Prop::Text("forest".into())));
        assert_eq!(built_map.objects_named("c1").next().unwrap().prop("rarity"), Some(&Prop::Text("silver".into())));

        let built_bad_obj = TiledMapBuilder::new(2, 2, 16, 16)
            .object_layer(
                ObjectLayerBuilder::new("things")
                    .object(TiledObjectBuilder::rect("c1", "coin", Vec2::ZERO, Vec2::splat(16.0)).property("rarity", Prop::Text("wood".into()))),
            )
            .to_json_with_schema(&schema)
            .unwrap_err();
        assert!(built_bad_obj.contains("copper, silver, gold"), "{built_bad_obj}");

        let built_bad_layer = TiledMapBuilder::new(2, 2, 16, 16)
            .tile_layer(TileLayerBuilder::new("ground", 2, 2).property("biome", Prop::Text("lava".into())))
            .to_json_with_schema(&schema)
            .unwrap_err();
        assert!(built_bad_layer.contains("cave, forest, ruins"), "{built_bad_layer}");
    }

    #[test]
    fn unified_prop_encoding_has_parity_across_builder_object_edit_and_layer_edit() {
        let schema = TiledSchema::from_project_json(Some(GAME_PROJECT)).unwrap();
        let path = Path::new("maps/room.tmj");

        // All non-default values across every primitive type (int, float, bool, color, file, string, enum).
        let cases: &[(&str, Prop)] = &[
            ("value", Prop::Number(42.0)),
            ("spin", Prop::Number(1.1f32 as f64)),
            ("shiny", Prop::Bool(false)),
            ("tint", Prop::Color([0x12, 0x34, 0x56, 0x80])),
            ("chime", Prop::File(PathBuf::from("sfx/big.wav"))),
            ("label", Prop::Text("big coin".into())),
            ("rarity", Prop::Text("silver".into())),
        ];

        // Build via TiledMapBuilder.
        let mut obj_builder = TiledObjectBuilder::rect("c1", "coin", Vec2::ZERO, Vec2::splat(16.0));
        for (k, v) in cases {
            obj_builder = obj_builder.property(*k, v.clone());
        }
        let built_json = TiledMapBuilder::new(2, 2, 16, 16)
            .tile_layer(
                TileLayerBuilder::new("ground", 2, 2)
                    .property("layer", Prop::Number(5.0))
                    .property("solid", Prop::Bool(true))
                    .property("material", Prop::File(PathBuf::from("mat.wgsl")))
                    .property("biome", Prop::Text("forest".into()))
                    .property("tint", Prop::Color([0x12, 0x34, 0x56, 0x80]))
                    .property("scale", Prop::Number(1.1f32 as f64)),
            )
            .object_layer(ObjectLayerBuilder::new("things").object(obj_builder))
            .to_json_with_schema(&schema)
            .unwrap();
        let built_doc: Value = serde_json::from_str(&built_json).unwrap();

        // Apply the exact same properties via MapEdit::SetProperty & SetLayerProperty.
        let mut edited = base_map_json();
        for (k, v) in cases {
            edited = edit_map_with_schema(path, &edited, &MapEdit::SetProperty { id: 1, name: (*k).into(), value: v.clone() }, &schema).unwrap().text;
        }
        for (k, v) in [
            ("layer", Prop::Number(5.0)),
            ("solid", Prop::Bool(true)),
            ("material", Prop::File(PathBuf::from("mat.wgsl"))),
            ("biome", Prop::Text("forest".into())),
            ("tint", Prop::Color([0x12, 0x34, 0x56, 0x80])),
            ("scale", Prop::Number(1.1f32 as f64)),
        ] {
            edited = edit_map_with_schema(path, &edited, &MapEdit::SetLayerProperty { layer: "ground".into(), name: k.into(), value: v }, &schema).unwrap().text;
        }
        let edited_doc: Value = serde_json::from_str(&edited).unwrap();

        assert_eq!(edited_doc["layers"][1]["objects"][0]["properties"], built_doc["layers"][1]["objects"][0]["properties"], "object properties match identically");
        assert_eq!(edited_doc["layers"][0]["properties"], built_doc["layers"][0]["properties"], "layer properties match identically");

        // Non-finite numbers are rejected identically across all three paths.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                TiledMapBuilder::new(2, 2, 16, 16)
                    .object_layer(ObjectLayerBuilder::new("things").object(TiledObjectBuilder::rect("c1", "coin", Vec2::ZERO, Vec2::splat(16.0)).property("spin", Prop::Number(bad))))
                    .to_json_with_schema(&schema)
                    .is_err()
            );
            assert!(
                edit_map_with_schema(path, &edited, &MapEdit::SetProperty { id: 1, name: "spin".into(), value: Prop::Number(bad) }, &schema).is_err()
            );
            assert!(
                edit_map_with_schema(path, &edited, &MapEdit::SetProperty { id: 1, name: "value".into(), value: Prop::Number(bad) }, &schema).is_err()
            );
            assert!(
                edit_map_with_schema(path, &edited, &MapEdit::SetLayerProperty { layer: "ground".into(), name: "scale".into(), value: Prop::Number(bad) }, &schema).is_err()
            );
        }
    }

    #[test]
    fn shared_color_and_schema_aware_string_prop_parsing() {
        let schema = TiledSchema::from_project_json(Some(GAME_PROJECT)).unwrap();
        assert_eq!(parse_tiled_color("#ff8844").unwrap(), [0xff, 0x88, 0x44, 0xff]);
        assert_eq!(parse_tiled_color("#80112233").unwrap(), [0x11, 0x22, 0x33, 0x80]);
        assert!(parse_tiled_color("ff8844").is_err());
        assert!(parse_tiled_color("#+12345").is_err());
        assert_eq!(format_tiled_color([0x11, 0x22, 0x33, 0x80]), "#80112233");

        assert_eq!(schema.parse_prop(Some("coin"), "value", None, "42", PropTypeHint::Auto).unwrap(), Prop::Number(42.0));
        assert!(schema.parse_prop(Some("coin"), "value", None, "3.5", PropTypeHint::Auto).is_err(), "int member rejects float string");
        assert_eq!(schema.parse_prop(Some("coin"), "chime", None, "a.wav", PropTypeHint::Auto).unwrap(), Prop::File(PathBuf::from("a.wav")));
        assert_eq!(schema.parse_prop(Some("coin"), "tint", None, "#112233", PropTypeHint::Auto).unwrap(), Prop::Color([0x11, 0x22, 0x33, 0xff]));
        assert_eq!(schema.parse_prop(Some("coin"), "custom", None, "42", PropTypeHint::String).unwrap(), Prop::Text("42".into()));
        assert_eq!(schema.parse_prop(None, "flag", Some(&Prop::Bool(false)), "true", PropTypeHint::Auto).unwrap(), Prop::Bool(true));
        assert_eq!(schema.parse_prop(None, "unknown", None, "-5.5", PropTypeHint::Auto).unwrap(), Prop::Number(-5.5));
    }
}
