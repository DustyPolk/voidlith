//! Reading an Aseprite JSON sidecar: the `<stem>.json` that Aseprite, pixl or TexturePacker
//! export beside a PNG sprite sheet, in Aseprite's array or hash layout (SPEC.md 17.1).

use super::anim::{AnimDirection, Rect, Tag};
use super::sheet::{SourceFrame, SourceKey, SourceSlice};
use serde_json::{Map, Value};

/// Aseprite's names of the directions a tag plays in, as `meta.frameTags` holds them: what the
/// reader reads and the writer (`sheet_edit`) writes.
pub(crate) const DIRECTIONS: [(AnimDirection, &str); 4] = [
    (AnimDirection::Forward, "forward"),
    (AnimDirection::Reverse, "reverse"),
    (AnimDirection::PingPong, "pingpong"),
    (AnimDirection::PingPongReverse, "pingpong_reverse"),
];

/// Aseprite's name of the direction `d`.
pub(crate) fn direction_name(d: AnimDirection) -> &'static str {
    DIRECTIONS.iter().find(|(k, _)| *k == d).map(|(_, name)| *name).expect("every direction is named")
}

/// What a sidecar says about its PNG.
pub(crate) struct Sidecar {
    /// `meta.app`: who wrote it (`http://www.aseprite.org/`, `Pixl`, `voidlith`...); empty when absent.
    pub app: String,
    /// Every frame's untrimmed size (`sourceSize`).
    pub size: (u32, u32),
    pub frames: Vec<SourceFrame>,
    pub tags: Vec<Tag>,
    pub slices: Vec<SourceSlice>,
    /// Frame events from `meta.layers[*].cels[*].data`, in frame order.
    pub events: Vec<(usize, String)>,
}

/// Reads `json` as the sidecar of the PNG named `png` (its file name). `Ok(None)` when the
/// text is not that PNG's sidecar: not JSON at all (empty, or half saved), or JSON with no
/// `frames` or no `meta.image` naming the PNG (a Tiled map, or another tool's file). A
/// sidecar it cannot use is refused with why, frames packed rotated among them.
pub(crate) fn parse(json: &str, png: &str) -> Result<Option<Sidecar>, String> {
    let Ok(root) = serde_json::from_str::<Value>(json) else { return Ok(None) };
    let Some(meta) = root.get("meta").and_then(Value::as_object) else { return Ok(None) };
    let names_png = meta.get("image").and_then(Value::as_str).is_some_and(|image| image.rsplit(['/', '\\']).next() == Some(png));
    let frames: Vec<(String, &Value)> = match root.get("frames") {
        Some(Value::Array(a)) => a.iter().enumerate().map(|(i, f)| (format!("frames[{i}]"), f)).collect(),
        // The hash layout: frames keyed by name, in the file's order.
        Some(Value::Object(o)) => o.iter().map(|(k, f)| (format!("frames[{k:?}]"), f)).collect(),
        _ => return Ok(None),
    };
    if !names_png {
        return Ok(None);
    }
    if frames.is_empty() {
        return Err("the sidecar has no frames".to_string());
    }

    let mut size = None;
    let mut out = Vec::with_capacity(frames.len());
    for (i, (at, f)) in frames.iter().enumerate() {
        let f = object(f, at)?;
        if f.get("rotated").and_then(Value::as_bool) == Some(true) {
            return Err(format!("frame {i} ({at}) was packed rotated, which the engine cannot read: export the sheet without rotation"));
        }
        let rect = rect(f, "frame", at)?;
        let offset = match f.get("spriteSourceSize") {
            Some(s) => {
                let s = object(s, &format!("{at}.spriteSourceSize"))?;
                (int(s, "x", at)?, int(s, "y", at)?)
            }
            None => (0, 0),
        };
        let untrimmed = match f.get("sourceSize") {
            Some(s) => {
                let s = object(s, &format!("{at}.sourceSize"))?;
                (whole(s, "w", at)?, whole(s, "h", at)?)
            }
            None => (rect.w as u32, rect.h as u32),
        };
        match size {
            None => size = Some(untrimmed),
            Some(first) if first != untrimmed => {
                let ((w, h), (fw, fh)) = (untrimmed, first);
                return Err(format!("frame {i} is {w}x{h} untrimmed but frame 0 is {fw}x{fh}: every frame of a sheet has one size"));
            }
            Some(_) => {}
        }
        let duration_ms = match f.get("duration") {
            Some(_) => whole(f, "duration", at)?,
            None => 100,
        };
        out.push(SourceFrame { rect, offset, duration_ms });
    }
    let n = out.len();

    let mut tags = Vec::new();
    for (i, t) in list(meta, "frameTags")?.iter().enumerate() {
        let at = format!("meta.frameTags[{i}]");
        let t = object(t, &at)?;
        let name = t.get("name").and_then(Value::as_str).ok_or_else(|| format!("{at} has no name"))?.to_string();
        let (from, to) = (whole(t, "from", &at)? as usize, whole(t, "to", &at)? as usize);
        if from > to || to >= n {
            return Err(format!("tag `{name}` runs from frame {from} to {to}, but the sheet has frames 0 to {}", n - 1));
        }
        let named = t.get("direction").and_then(Value::as_str).unwrap_or("forward");
        let Some(&(direction, _)) = DIRECTIONS.iter().find(|(_, n)| *n == named) else {
            return Err(format!("tag `{name}` has direction {named:?}: expected forward, reverse, pingpong or pingpong_reverse"));
        };
        // Aseprite writes the count as a string ("2"); other tools may write a number.
        let repeat = match t.get("repeat") {
            None => 0,
            Some(Value::String(s)) => s.trim().parse::<u32>().map_err(|_| format!("tag `{name}` has repeat {s:?}: expected a whole number"))?,
            Some(v) => v.as_u64().ok_or_else(|| format!("tag `{name}` has repeat {v}: expected a whole number"))?.min(u32::MAX as u64) as u32,
        };
        tags.push(Tag {
            name,
            from,
            to,
            direction,
            repeat: repeat.min(u16::MAX as u32) as u16,
            event: text(t, "data"),
        });
    }

    let mut slices = Vec::new();
    for (i, s) in list(meta, "slices")?.iter().enumerate() {
        let at = format!("meta.slices[{i}]");
        let s = object(s, &at)?;
        let name = s.get("name").and_then(Value::as_str).ok_or_else(|| format!("{at} has no name"))?.to_string();
        let mut keys = Vec::new();
        for (j, k) in s.get("keys").and_then(Value::as_array).map_or(&[][..], Vec::as_slice).iter().enumerate() {
            let at = format!("{at}.keys[{j}]");
            let k = object(k, &at)?;
            let center = match k.get("center") {
                Some(_) => Some(rect(k, "center", &at)?),
                None => None,
            };
            let pivot = match k.get("pivot") {
                Some(p) => {
                    let p = object(p, &format!("{at}.pivot"))?;
                    Some((int(p, "x", &at)?, int(p, "y", &at)?))
                }
                None => None,
            };
            keys.push(SourceKey {
                from: whole(k, "frame", &at)? as usize,
                rect: rect(k, "bounds", &at)?,
                center,
                pivot,
            });
        }
        slices.push(SourceSlice { name, data: text(s, "data"), keys });
    }

    let mut events = Vec::new();
    for (i, l) in list(meta, "layers")?.iter().enumerate() {
        let at = format!("meta.layers[{i}]");
        let l = object(l, &at)?;
        let cels = match l.get("cels") {
            None | Some(Value::Null) => &[][..],
            Some(Value::Array(a)) => a.as_slice(),
            Some(_) => return Err(format!("{at}.cels is not a list")),
        };
        for (j, c) in cels.iter().enumerate() {
            let at = format!("{at}.cels[{j}]");
            let c = object(c, &at)?;
            let frame = whole(c, "frame", &at)? as usize;
            if frame >= n {
                return Err(format!("{at} is on frame {frame}, but the sheet has frames 0 to {}", n - 1));
            }
            if let Some(data) = text(c, "data") {
                events.push((frame, data));
            }
        }
    }
    events.sort_by_key(|(f, _)| *f);

    // Aseprite lists slices in its JSON in the reverse of the order its `.aseprite` file
    // holds them; the file's order is the sheet's, so the first `hitbox` is the same one.
    slices.reverse();

    Ok(Some(Sidecar {
        app: text(meta, "app").unwrap_or_default(),
        size: size.unwrap_or((0, 0)),
        frames: out,
        tags,
        slices,
        events,
    }))
}

fn object<'a>(v: &'a Value, at: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object().ok_or_else(|| format!("{at} is not an object"))
}

/// `key` of `o` as a list; absent is empty.
fn list<'a>(o: &'a Map<String, Value>, key: &str) -> Result<&'a [Value], String> {
    match o.get(key) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("meta.{key} is not a list")),
    }
}

/// `key` of `o` as trimmed text; absent or empty is `None`.
fn text(o: &Map<String, Value>, key: &str) -> Option<String> {
    o.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn int(o: &Map<String, Value>, key: &str, at: &str) -> Result<i32, String> {
    o.get(key)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| format!("{at} has no whole number `{key}`"))
}

fn whole(o: &Map<String, Value>, key: &str, at: &str) -> Result<u32, String> {
    o.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("{at} has no whole number `{key}` of 0 or more"))
}

/// `{ x, y, w, h }` under `key` of `o`.
fn rect(o: &Map<String, Value>, key: &str, at: &str) -> Result<Rect, String> {
    let at = format!("{at}.{key}");
    let r = object(o.get(key).ok_or_else(|| format!("{at} is missing"))?, &at)?;
    Ok(Rect {
        x: int(r, "x", &at)?,
        y: int(r, "y", &at)?,
        w: whole(r, "w", &at)? as i32,
        h: whole(r, "h", &at)? as i32,
    })
}
