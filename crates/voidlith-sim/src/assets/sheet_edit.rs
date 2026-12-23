//! Editing a PNG sheet through its Aseprite JSON sidecar, for the Sheet Editor (SPEC.md 18.8,
//! ADR 0010): an edit reads the sidecar the engine wrote, or the bare PNG and its grid, changes
//! it and gives the whole new sidecar, in Aseprite's array layout and a fixed key order. A
//! sidecar another app wrote is never written.

use super::anim::{AnimDirection, Rect, Tag};
use super::decode::{LoadOpts, decode_png};
use super::grid::{FRAME_MS, Grid, cut};
use super::pack::PackedSheet;
use super::sheet::{SourceFrame, SourceKey, SourceSlice, decode_with_sidecar};
use super::sidecar;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// What a sidecar the engine writes says in `meta.app`: the only sidecars it edits.
pub const SIDECAR_APP: &str = "voidlith";

/// One keyframe of a named slice in an Aseprite JSON sidecar (coordinates on the untrimmed frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarSliceKey {
    /// First frame index this key applies to (holds on subsequent frames until the next key).
    pub frame: usize,
    /// Bounding rectangle on the untrimmed frame (`w > 0`, `h > 0`).
    pub bounds: Rect,
    /// Optional 9-slice center rectangle, relative to `bounds` top-left.
    pub center: Option<Rect>,
    /// Optional pivot point, relative to `bounds` top-left.
    pub pivot: Option<(i32, i32)>,
}

impl SidecarSliceKey {
    /// A key on `frame` with `bounds` on the untrimmed frame and no 9-slice center or pivot.
    pub fn new(frame: usize, bounds: Rect) -> Self {
        Self { frame, bounds, center: None, pivot: None }
    }

    /// Sets the 9-slice center rectangle (relative to `bounds` top-left).
    pub fn with_center(mut self, center: Rect) -> Self {
        self.center = Some(center);
        self
    }

    /// Sets the slice pivot point (relative to `bounds` top-left).
    pub fn with_pivot(mut self, x: i32, y: i32) -> Self {
        self.pivot = Some((x, y));
        self
    }
}

/// A named slice definition for an Aseprite JSON sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarSlice {
    pub name: String,
    pub data: Option<String>,
    pub keys: Vec<SidecarSliceKey>,
}

impl SidecarSlice {
    /// A slice named `name` with one key starting on frame 0.
    pub fn new(name: impl Into<String>, bounds: Rect) -> Self {
        Self { name: name.into(), data: None, keys: vec![SidecarSliceKey::new(0, bounds)] }
    }

    /// A 9-slice panel named `name` on frame 0 with `bounds` and `center` (relative to `bounds`).
    pub fn nine_slice(name: impl Into<String>, bounds: Rect, center: Rect) -> Self {
        Self { name: name.into(), data: None, keys: vec![SidecarSliceKey::new(0, bounds).with_center(center)] }
    }

    /// A slice named `name` with explicit per-frame keys.
    pub fn keyed(name: impl Into<String>, keys: Vec<SidecarSliceKey>) -> Self {
        Self { name: name.into(), data: None, keys }
    }

    /// Attaches optional user data text to the slice.
    pub fn with_data(mut self, data: impl Into<String>) -> Self {
        self.data = Some(data.into());
        self
    }
}

/// One edit of a sheet, by the Sheet Editor or a tool. Tags are named, not numbered, so an
/// edit means the same tag after any reload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetEdit {
    /// Cuts the PNG again by `Grid`: its cells are the frames, fully clear cells dropped. The
    /// grid's own tags (`row<n>`) are made again for the new cells, a row still there keeping
    /// its direction, repeat count and data, a new row forward and looping; other tags are
    /// kept, cut to the frames there are, and dropped when they start past the last.
    Grid(Grid),
    /// A new tag from frame `from` to frame `to`, forward, looping, after the others.
    AddTag {
        name: String,
        from: usize,
        to: usize,
    },
    RenameTag {
        name: String,
        to: String,
    },
    DeleteTag {
        name: String,
    },
    /// The tag's frames, `from` to `to`, both included.
    TagRange {
        name: String,
        from: usize,
        to: usize,
    },
    TagDirection {
        name: String,
        direction: AnimDirection,
    },
    /// How many passes the tag plays before it stops; 0 plays it forever.
    TagRepeat {
        name: String,
        repeat: u16,
    },
    /// How long frame `frame` shows, in milliseconds, 1 to `MOST_MS`.
    FrameDuration {
        frame: usize,
        ms: u32,
    },
    /// How long each frame of the tag shows, in milliseconds, 1 to `MOST_MS`.
    TagDuration {
        name: String,
        ms: u32,
    },
    /// The point of every frame that lands on the draw position, from the untrimmed frame's
    /// top-left (0 to its width and height, both included): the `pivot` slice, one key on
    /// frame 0 whose bounds are the whole frame and whose pivot is `at`. A `pivot` slice the
    /// sheet has keeps its name and data; its keys are replaced.
    Pivot {
        at: (i32, i32),
    },
    /// Sets or clears a tag's `data` (userData event text, fired at the start of each pass).
    TagEvent {
        name: String,
        event: Option<String>,
    },
    /// Adds a named slice, or replaces the first existing slice with the same name.
    SetSlice(SidecarSlice),
    /// Appends a new named slice (allowing multiple slices with the same name, as in Aseprite).
    AddSlice(SidecarSlice),
    /// Removes all slices with the exact name `name`; errors if none exist.
    RemoveSlice {
        name: String,
    },
    /// Sets (or clears, when `None` or blank) the frame's cel `userData` event on `frame`.
    SetFrameEvent {
        frame: usize,
        event: Option<String>,
    },
    /// Appends an additional cel `userData` event on `frame`.
    AddFrameEvent {
        frame: usize,
        event: String,
    },
}

/// The longest a frame shows, in milliseconds: what Aseprite keeps (16 bits).
pub const MOST_MS: u32 = 65535;

/// Applies `edit` to the sheet of the PNG at `png`, loaded with `opts`, whose sidecar
/// (`sidecar_path`) holds `sidecar`, or does not exist when it is `None`. Gives the new
/// sidecar's whole text, or `None` when the edit changes nothing, so that nothing is written.
/// The sheet is read from the sidecar when there is one, else from the PNG cut by
/// `opts.grid`, or as one frame.
///
/// Refused, with why and nothing to write, for a sidecar that `meta.app` says another app
/// wrote (its next export would overwrite the edit), a file there that is not this PNG's
/// sidecar (JSON or not), a sidecar that does not load, an edit the sheet cannot take (a tag
/// that is not there, a name that is empty or taken, a range outside the frames, a grid with
/// no cells), and a new sidecar the sheet would not load from (the reader and the builder
/// are run on it, side files included).
pub fn edit_sidecar(png: &Path, opts: LoadOpts, sidecar: Option<&str>, edit: &SheetEdit) -> Result<Option<String>, String> {
    let name = png.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: the image has no file name", png.display()))?;
    let (iw, ih, rgba) = decode_png(png)?;
    let now = match sidecar {
        Some(text) => match sidecar::parse(text, name) {
            Ok(Some(s)) if s.app == SIDECAR_APP => Sheet {
                size: s.size,
                frames: s.frames,
                tags: s.tags,
                slices: s.slices,
                events: s.events,
            },
            Ok(Some(s)) => {
                let app = if s.app.is_empty() { "another app" } else { s.app.as_str() };
                return Err(format!(
                    "the sidecar was exported by {app}, and its next export would overwrite an edit made here: edit the sheet in {app}, or delete the sidecar to cut the PNG by a grid and tag it here"
                ));
            }
            Ok(None) => {
                return Err(format!(
                    "the file beside {name} is not its sidecar (not JSON, or no `frames` and `meta.image` naming it), so it is not overwritten"
                ));
            }
            Err(e) => return Err(format!("the sidecar does not load, so it is not overwritten: {e}")),
        },
        None => match opts.grid {
            Some(grid) => {
                let (frames, tags) = cut(grid, (iw, ih), &rgba)?;
                Sheet {
                    size: grid.frame,
                    frames,
                    tags,
                    slices: Vec::new(),
                    events: Vec::new(),
                }
            }
            None => Sheet {
                size: (iw, ih),
                frames: vec![SourceFrame {
                    rect: Rect {
                        x: 0,
                        y: 0,
                        w: iw as i32,
                        h: ih as i32,
                    },
                    offset: (0, 0),
                    duration_ms: FRAME_MS,
                }],
                tags: Vec::new(),
                slices: Vec::new(),
                events: Vec::new(),
            },
        },
    };
    let mut edited = now.clone();
    edited.apply(edit, (iw, ih), &rgba)?;
    if edited == now {
        return Ok(None);
    }
    let text = edited.write(name, (iw, ih));
    // The sheet must load from the new text, side files and all, before it is written.
    match decode_with_sidecar(png, &text, opts, &mut Vec::new()) {
        Ok(Some(_)) => Ok(Some(text)),
        Ok(None) => Err("not written, as the sheet would not load from it: it does not read back as the PNG's sidecar".to_string()),
        Err(e) => Err(format!("not written, as the sheet would not load from it: {e}")),
    }
}

/// A sheet as its sidecar holds it: slices in the sheet's order (`sidecar::parse` gives).
#[derive(Clone, PartialEq)]
struct Sheet {
    size: (u32, u32),
    frames: Vec<SourceFrame>,
    tags: Vec<Tag>,
    slices: Vec<SourceSlice>,
    events: Vec<(usize, String)>,
}

/// Whether `name` is one of the tags a grid makes: `row` and a number.
fn is_row_tag(name: &str) -> bool {
    name.strip_prefix("row").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Sheet {
    fn apply(&mut self, edit: &SheetEdit, image: (u32, u32), rgba: &[u8]) -> Result<(), String> {
        match edit {
            SheetEdit::Grid(grid) => {
                let (mut frames, mut rows) = cut(*grid, image, rgba)?;
                for (new, old) in frames.iter_mut().zip(&self.frames) {
                    new.duration_ms = old.duration_ms;
                }
                // A row that is still there keeps how it plays; only its frames are new.
                for row in &mut rows {
                    if let Some(old) = self.tags.iter().find(|t| t.name == row.name) {
                        (row.direction, row.repeat, row.event) = (old.direction, old.repeat, old.event.clone());
                    }
                }
                let last = frames.len() - 1;
                let kept: Vec<Tag> = std::mem::take(&mut self.tags)
                    .into_iter()
                    .filter(|t| !is_row_tag(&t.name) && t.from <= last)
                    .map(|t| Tag { to: t.to.min(last), ..t })
                    .collect();
                self.tags = rows.into_iter().chain(kept).collect();
                for s in &mut self.slices {
                    s.keys.retain(|k| k.from <= last);
                }
                self.slices.retain(|s| !s.keys.is_empty());
                self.events.retain(|(f, _)| *f <= last);
                (self.size, self.frames) = (grid.frame, frames);
            }
            SheetEdit::AddTag { name, from, to } => {
                self.free_name(name)?;
                self.range(*from, *to)?;
                self.tags.push(Tag {
                    name: name.clone(),
                    from: *from,
                    to: *to,
                    direction: AnimDirection::Forward,
                    repeat: 0,
                    event: None,
                });
            }
            SheetEdit::RenameTag { name, to } => {
                if name != to {
                    self.free_name(to)?;
                    self.tag(name)?.name = to.clone();
                }
            }
            SheetEdit::DeleteTag { name } => {
                let i = self.tags.iter().position(|t| t.name == *name).ok_or_else(|| no_tag(name))?;
                self.tags.remove(i);
            }
            SheetEdit::TagRange { name, from, to } => {
                self.range(*from, *to)?;
                let tag = self.tag(name)?;
                (tag.from, tag.to) = (*from, *to);
            }
            SheetEdit::TagDirection { name, direction } => self.tag(name)?.direction = *direction,
            SheetEdit::TagRepeat { name, repeat } => self.tag(name)?.repeat = *repeat,
            SheetEdit::FrameDuration { frame, ms } => {
                let n = self.frames.len();
                let f = self.frames.get_mut(*frame).ok_or_else(|| format!("the sheet has no frame {frame}: its frames are 0 to {}", n - 1))?;
                f.duration_ms = duration(*ms)?;
            }
            SheetEdit::TagDuration { name, ms } => {
                let ms = duration(*ms)?;
                let (from, to) = self.tag(name).map(|t| (t.from, t.to))?;
                for f in &mut self.frames[from..=to] {
                    f.duration_ms = ms;
                }
            }
            SheetEdit::Pivot { at: (x, y) } => {
                let (w, h) = (self.size.0 as i32, self.size.1 as i32);
                if !(0..=w).contains(x) || !(0..=h).contains(y) {
                    return Err(format!("({x}, {y}) is not on the {w}x{h} frame: a pivot is 0 to {w} across and 0 to {h} down"));
                }
                let key = SourceKey {
                    from: 0,
                    rect: Rect { x: 0, y: 0, w, h },
                    center: None,
                    pivot: Some((*x, *y)),
                };
                match self.slices.iter_mut().find(|s| s.name.trim().eq_ignore_ascii_case("pivot")) {
                    Some(s) => s.keys = vec![key],
                    None => self.slices.push(SourceSlice {
                        name: "pivot".to_string(),
                        data: None,
                        keys: vec![key],
                    }),
                }
            }
            SheetEdit::TagEvent { name, event } => {
                let cleaned = event.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                self.tag(name)?.event = cleaned;
            }
            SheetEdit::SetSlice(slice) => {
                let src = validate_slice(slice, self.frames.len())?;
                match self.slices.iter_mut().find(|s| s.name == src.name) {
                    Some(existing) => *existing = src,
                    None => self.slices.push(src),
                }
            }
            SheetEdit::AddSlice(slice) => {
                let src = validate_slice(slice, self.frames.len())?;
                self.slices.push(src);
            }
            SheetEdit::RemoveSlice { name } => {
                let before = self.slices.len();
                self.slices.retain(|s| s.name != *name);
                if self.slices.len() == before {
                    return Err(format!("the sheet has no slice `{name}`"));
                }
            }
            SheetEdit::SetFrameEvent { frame, event } => {
                self.check_frame(*frame)?;
                self.events.retain(|(f, _)| *f != *frame);
                if let Some(text) = event.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    self.events.push((*frame, text.to_string()));
                    self.events.sort_by_key(|(f, _)| *f);
                }
            }
            SheetEdit::AddFrameEvent { frame, event } => {
                self.check_frame(*frame)?;
                let text = event.trim();
                if text.is_empty() {
                    return Err("a frame event must be non-empty text".into());
                }
                self.events.push((*frame, text.to_string()));
                self.events.sort_by_key(|(f, _)| *f);
            }
        }
        Ok(())
    }

    fn tag(&mut self, name: &str) -> Result<&mut Tag, String> {
        self.tags.iter_mut().find(|t| t.name == name).ok_or_else(|| no_tag(name))
    }

    fn free_name(&self, name: &str) -> Result<(), String> {
        if name.trim().is_empty() || name.trim() != name {
            return Err(format!("{name:?} is not a tag name: a name has a letter or more and no spaces round it"));
        }
        if self.tags.iter().any(|t| t.name == name) {
            return Err(format!("the sheet has a tag `{name}` already"));
        }
        Ok(())
    }

    fn range(&self, from: usize, to: usize) -> Result<(), String> {
        let n = self.frames.len();
        if from > to || to >= n {
            return Err(format!("frames {from} to {to} are not a range of the sheet's frames, 0 to {}", n - 1));
        }
        Ok(())
    }

    fn check_frame(&self, frame: usize) -> Result<(), String> {
        let n = self.frames.len();
        if frame >= n {
            return Err(format!("the sheet has no frame {frame}: its frames are 0 to {}", n - 1));
        }
        Ok(())
    }

    /// The whole sidecar of the PNG `image` of `size`, as Aseprite lays out an array export:
    /// one frame a line, keys in Aseprite's order, so that its changes read well in version
    /// control.
    fn write(&self, image: &str, (iw, ih): (u32, u32)) -> String {
        let stem = image.rsplit_once('.').map_or(image, |(s, _)| s);
        let (w, h) = self.size;
        let mut out = String::from("{ \"frames\": [\n");
        for (i, f) in self.frames.iter().enumerate() {
            let trimmed = f.offset != (0, 0) || (f.rect.w, f.rect.h) != (w as i32, h as i32);
            let _ = write!(
                out,
                "   {{\n    \"filename\": {},\n    \"frame\": {},\n    \"rotated\": false,\n    \"trimmed\": {trimmed},\n    \"spriteSourceSize\": {},\n    \"sourceSize\": {{ \"w\": {w}, \"h\": {h} }},\n    \"duration\": {}\n   }}{}\n",
                quote(&format!("{stem} {i}.png")),
                rect(f.rect),
                rect(Rect {
                    x: f.offset.0,
                    y: f.offset.1,
                    ..f.rect
                }),
                f.duration_ms,
                if i + 1 < self.frames.len() { "," } else { "" },
            );
        }
        let _ = write!(
            out,
            " ],\n \"meta\": {{\n  \"app\": {},\n  \"version\": \"1\",\n  \"image\": {},\n  \"format\": \"RGBA8888\",\n  \"size\": {{ \"w\": {iw}, \"h\": {ih} }},\n  \"scale\": \"1\",\n  \"frameTags\": [",
            quote(SIDECAR_APP),
            quote(image),
        );
        for (i, t) in self.tags.iter().enumerate() {
            let _ = write!(
                out,
                "{}\n   {{ \"name\": {}, \"from\": {}, \"to\": {}, \"direction\": \"{}\"",
                if i > 0 { "," } else { "" },
                quote(&t.name),
                t.from,
                t.to,
                sidecar::direction_name(t.direction)
            );
            if t.repeat > 0 {
                let _ = write!(out, ", \"repeat\": \"{}\"", t.repeat);
            }
            let _ = write!(out, ", \"color\": \"#000000ff\"");
            if let Some(data) = &t.event {
                let _ = write!(out, ", \"data\": {}", quote(data));
            }
            out.push_str(" }");
        }
        out.push_str(if self.tags.is_empty() { "],\n" } else { "\n  ],\n" });
        if !self.events.is_empty() {
            // Partition events into layers so each layer has at most one cel per frame (matching Aseprite).
            let mut layers: Vec<Vec<(usize, &str)>> = Vec::new();
            for (frame, data) in &self.events {
                if let Some(layer) = layers.iter_mut().find(|l| l.last().is_none_or(|(f, _)| *f != *frame)) {
                    layer.push((*frame, data.as_str()));
                } else {
                    layers.push(vec![(*frame, data.as_str())]);
                }
            }
            out.push_str("  \"layers\": [");
            for (i, cels) in layers.iter().enumerate() {
                let layer_name = if i == 0 { "events".to_string() } else { format!("events {}", i + 1) };
                let _ = write!(
                    out,
                    "{}\n   {{ \"name\": {}, \"opacity\": 255, \"blendMode\": \"normal\", \"cels\": [",
                    if i > 0 { "," } else { "" },
                    quote(&layer_name),
                );
                for (j, (frame, data)) in cels.iter().enumerate() {
                    let _ = write!(
                        out,
                        "{}{{ \"frame\": {}, \"data\": {} }}",
                        if j > 0 { ", " } else { " " },
                        frame,
                        quote(data),
                    );
                }
                out.push_str(" ] }");
            }
            out.push_str("\n  ],\n");
        }
        out.push_str("  \"slices\": [");
        // Aseprite lists slices in the reverse of the sheet's order (`sidecar::parse`).
        for (i, s) in self.slices.iter().rev().enumerate() {
            let _ = write!(out, "{}\n   {{ \"name\": {}, \"color\": \"#0000ffff\"", if i > 0 { "," } else { "" }, quote(&s.name));
            if let Some(data) = &s.data {
                let _ = write!(out, ", \"data\": {}", quote(data));
            }
            out.push_str(", \"keys\": [");
            for (j, k) in s.keys.iter().enumerate() {
                let _ = write!(out, "{}{}", if j > 0 { ", " } else { " " }, key(k));
            }
            out.push_str(" ] }");
        }
        out.push_str(if self.slices.is_empty() { "]\n }\n}\n" } else { "\n  ]\n }\n}\n" });
        out
    }
}

/// `ms` when a frame may show that long.
fn duration(ms: u32) -> Result<u32, String> {
    if (1..=MOST_MS).contains(&ms) {
        Ok(ms)
    } else {
        Err(format!("{ms} ms is not a frame's duration: a frame shows 1 ms to {MOST_MS} ms"))
    }
}

fn no_tag(name: &str) -> String {
    format!("the sheet has no tag `{name}`")
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).expect("a string is JSON")
}

fn rect(r: Rect) -> String {
    format!("{{ \"x\": {}, \"y\": {}, \"w\": {}, \"h\": {} }}", r.x, r.y, r.w, r.h)
}

fn key(k: &SourceKey) -> String {
    let mut out = format!("{{ \"frame\": {}, \"bounds\": {}", k.from, rect(k.rect));
    if let Some(c) = k.center {
        let _ = write!(out, ", \"center\": {}", rect(c));
    }
    if let Some((x, y)) = k.pivot {
        let _ = write!(out, ", \"pivot\": {{ \"x\": {x}, \"y\": {y} }}");
    }
    out.push_str(" }");
    out
}

/// Pure-CPU builder for standard Aseprite JSON sidecars (`meta.app = "voidlith"`, array layout).
/// Validates every frame, tag, duration, pivot, slice, 9-slice center, and frame/tag event
/// before producing JSON or touching disk.
#[derive(Clone, Debug)]
pub struct SidecarBuilder {
    image_name: String,
    image_size: (u32, u32),
    frame_size: (u32, u32),
    frames: Vec<SourceFrame>,
    default_duration_ms: u32,
    frame_duration_overrides: Vec<(usize, u32)>,
    explicit_durations: Option<Vec<u32>>,
    tags: Vec<Tag>,
    pivot: Option<(i32, i32)>,
    slices: Vec<SidecarSlice>,
    events: Vec<(usize, String)>,
}

fn validate_slice(slice: &SidecarSlice, frame_count: usize) -> Result<SourceSlice, String> {
    let name = slice.name.as_str();
    if name.trim().is_empty() || name.trim() != name {
        return Err(format!("{name:?} is not a slice name: a name has a character or more and no spaces round it"));
    }
    if slice.keys.is_empty() {
        return Err(format!("slice `{name}` has no keys"));
    }
    let last = frame_count.saturating_sub(1);
    let mut keys = Vec::with_capacity(slice.keys.len());
    for k in &slice.keys {
        if k.frame >= frame_count {
            return Err(format!("slice `{name}` key is on frame {}, but the sheet has frames 0 to {last}", k.frame));
        }
        if k.bounds.w <= 0 || k.bounds.h <= 0 {
            return Err(format!("slice `{name}` key on frame {} must have positive bounds width and height", k.frame));
        }
        if let Some(c) = k.center
            && (c.x < 0 || c.y < 0 || c.w <= 0 || c.h <= 0 || c.x + c.w > k.bounds.w || c.y + c.h > k.bounds.h)
        {
            return Err(format!(
                "slice `{name}` key on frame {} has 9-slice center ({}, {}, {}x{}) outside bounds {}x{}",
                k.frame, c.x, c.y, c.w, c.h, k.bounds.w, k.bounds.h
            ));
        }
        keys.push(SourceKey {
            from: k.frame,
            rect: k.bounds,
            center: k.center,
            pivot: k.pivot,
        });
    }
    keys.sort_by_key(|k| k.from);
    for pair in keys.windows(2) {
        if pair[0].from == pair[1].from {
            return Err(format!("slice `{name}` has duplicate keys on frame {}", pair[0].from));
        }
    }
    let data = slice.data.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    Ok(SourceSlice {
        name: name.to_string(),
        data,
        keys,
    })
}

fn validate_image_name(image_name: &str) -> Result<String, String> {
    let trimmed = image_name.trim();
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    if base.is_empty() {
        return Err(format!("{image_name:?} is not a valid image file name"));
    }
    Ok(trimmed.to_string())
}

impl SidecarBuilder {
    /// Builds a sidecar from image metadata and a uniform [`Grid`] (every cell that fits
    /// `image_size` becomes a frame, 100 ms default duration).
    pub fn from_grid(image_name: impl Into<String>, image_size: (u32, u32), grid: Grid) -> Result<Self, String> {
        let (fw, fh) = grid.frame;
        if fw == 0 || fh == 0 {
            return Err(format!("grid {fw}x{fh} has no cells: a frame needs a non-zero size"));
        }
        let rects: Vec<Rect> = grid.cells(image_size).map(|(_, r)| r).collect();
        if rects.is_empty() {
            return Err(format!("grid {fw}x{fh} (margin {}, spacing {}) does not fit the {}x{} image", grid.margin, grid.spacing, image_size.0, image_size.1));
        }
        Self::from_frames(image_name, image_size, grid.frame, rects)
    }

    /// Reads `png` on disk and cuts its non-empty cells with `grid`.
    pub fn from_png(png: &Path, grid: Grid) -> Result<Self, String> {
        let name = png.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: the image has no file name", png.display()))?;
        let (iw, ih, rgba) = decode_png(png)?;
        let (frames, _) = cut(grid, (iw, ih), &rgba)?;
        Ok(Self {
            image_name: name.to_string(),
            image_size: (iw, ih),
            frame_size: grid.frame,
            frames,
            default_duration_ms: FRAME_MS,
            frame_duration_overrides: Vec::new(),
            explicit_durations: None,
            tags: Vec::new(),
            pivot: None,
            slices: Vec::new(),
            events: Vec::new(),
        })
    }

    /// Builds a sidecar matching a [`PackedSheet`] produced by [`crate::assets::pack_sheet`] or [`crate::assets::pack_png_strip`].
    pub fn from_packed(image_name: impl Into<String>, packed: &PackedSheet) -> Result<Self, String> {
        Self::from_frames(image_name, (packed.width, packed.height), packed.frame_size, packed.frames.clone())
    }

    /// Builds a sidecar from explicit frame rectangles in an image of `image_size`.
    pub fn from_frames(image_name: impl Into<String>, image_size: (u32, u32), frame_size: (u32, u32), rects: Vec<Rect>) -> Result<Self, String> {
        let image_name = validate_image_name(&image_name.into())?;
        let (iw, ih) = image_size;
        let (fw, fh) = frame_size;
        if iw == 0 || ih == 0 {
            return Err(format!("image size {iw}x{ih} must be non-zero"));
        }
        if fw == 0 || fh == 0 {
            return Err(format!("frame size {fw}x{fh} must be non-zero"));
        }
        if rects.is_empty() {
            return Err("a sidecar must have at least one frame".into());
        }
        let mut frames = Vec::with_capacity(rects.len());
        for (i, r) in rects.into_iter().enumerate() {
            if r.w <= 0 || r.h <= 0 {
                return Err(format!("frame {i} has non-positive size {}x{}", r.w, r.h));
            }
            if r.x < 0 || r.y < 0 || r.x + r.w > iw as i32 || r.y + r.h > ih as i32 {
                return Err(format!("frame {i} ({}, {}, {}x{}) extends outside the {iw}x{ih} image", r.x, r.y, r.w, r.h));
            }
            frames.push(SourceFrame {
                rect: r,
                offset: (0, 0),
                duration_ms: FRAME_MS,
            });
        }
        Ok(Self {
            image_name,
            image_size,
            frame_size,
            frames,
            default_duration_ms: FRAME_MS,
            frame_duration_overrides: Vec::new(),
            explicit_durations: None,
            tags: Vec::new(),
            pivot: None,
            slices: Vec::new(),
            events: Vec::new(),
        })
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame_size(&self) -> (u32, u32) {
        self.frame_size
    }

    pub fn image_size(&self) -> (u32, u32) {
        self.image_size
    }

    /// Sets the default duration in milliseconds for all frames (1 to `MOST_MS`).
    pub fn default_duration_ms(mut self, ms: u32) -> Self {
        self.default_duration_ms = ms;
        self
    }

    /// Overrides the duration in milliseconds of one frame (validated on [`SidecarBuilder::build`]).
    pub fn frame_duration(mut self, frame: usize, ms: u32) -> Self {
        self.frame_duration_overrides.push((frame, ms));
        self
    }

    /// Sets per-frame durations for every frame (length must equal `frame_count()`).
    pub fn frame_durations(mut self, durations_ms: impl IntoIterator<Item = u32>) -> Self {
        self.explicit_durations = Some(durations_ms.into_iter().collect());
        self
    }

    /// Adds a forward, looping tag over frames `from..=to`.
    pub fn tag(self, name: impl Into<String>, from: usize, to: usize) -> Self {
        self.tag_with(name, from, to, AnimDirection::Forward, 0, None)
    }

    /// Adds a tag with explicit direction, repeat count, and optional tag `data` event.
    pub fn tag_with(mut self, name: impl Into<String>, from: usize, to: usize, direction: AnimDirection, repeat: u16, event: Option<String>) -> Self {
        self.tags.push(Tag { name: name.into(), from, to, direction, repeat, event });
        self
    }

    /// Adds a fully constructed [`Tag`].
    pub fn add_tag(mut self, tag: Tag) -> Self {
        self.tags.push(tag);
        self
    }

    /// Sets the sheet's `pivot` slice point on the untrimmed frame (`0..=frame_w`, `0..=frame_h`).
    pub fn pivot(mut self, x: i32, y: i32) -> Self {
        self.pivot = Some((x, y));
        self
    }

    /// Adds a named slice (bounds, optional 9-slice `center`, optional pivot, per-frame keys).
    pub fn slice(mut self, slice: SidecarSlice) -> Self {
        self.slices.push(slice);
        self
    }

    /// Convenience helper adding a 9-slice panel on frame 0.
    pub fn nine_slice(mut self, name: impl Into<String>, bounds: Rect, center: Rect) -> Self {
        self.slices.push(SidecarSlice::nine_slice(name, bounds, center));
        self
    }

    /// Adds a frame cel `userData` event on `frame`.
    pub fn frame_event(mut self, frame: usize, event: impl Into<String>) -> Self {
        self.events.push((frame, event.into()));
        self
    }

    /// Validates all configuration and serializes the standard Aseprite JSON sidecar.
    pub fn build(&self) -> Result<String, String> {
        let n = self.frames.len();
        if n == 0 {
            return Err("a sidecar must have at least one frame".into());
        }
        let default_ms = duration(self.default_duration_ms)?;
        let mut frames = self.frames.clone();
        for f in &mut frames {
            f.duration_ms = default_ms;
        }
        if let Some(durs) = &self.explicit_durations {
            if durs.len() != n {
                return Err(format!("expected {n} frame durations, got {}", durs.len()));
            }
            for (f, &ms) in frames.iter_mut().zip(durs) {
                f.duration_ms = duration(ms)?;
            }
        }
        for &(idx, ms) in &self.frame_duration_overrides {
            let f = frames.get_mut(idx).ok_or_else(|| format!("the sheet has no frame {idx}: its frames are 0 to {}", n - 1))?;
            f.duration_ms = duration(ms)?;
        }

        let mut tags = Vec::with_capacity(self.tags.len());
        for t in &self.tags {
            if t.name.trim().is_empty() || t.name.trim() != t.name {
                return Err(format!("{:?} is not a tag name: a name has a letter or more and no spaces round it", t.name));
            }
            if tags.iter().any(|existing: &Tag| existing.name == t.name) {
                return Err(format!("the sheet has a tag `{}` already", t.name));
            }
            if t.from > t.to || t.to >= n {
                return Err(format!("tag `{}` frames {} to {} are not a range of the sheet's frames, 0 to {}", t.name, t.from, t.to, n - 1));
            }
            tags.push(Tag {
                name: t.name.clone(),
                from: t.from,
                to: t.to,
                direction: t.direction,
                repeat: t.repeat,
                event: t.event.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            });
        }

        let mut slices = Vec::with_capacity(self.slices.len() + usize::from(self.pivot.is_some()));
        for sl in &self.slices {
            slices.push(validate_slice(sl, n)?);
        }
        if let Some((px, py)) = self.pivot {
            let (w, h) = (self.frame_size.0 as i32, self.frame_size.1 as i32);
            if !(0..=w).contains(&px) || !(0..=h).contains(&py) {
                return Err(format!("({px}, {py}) is not on the {w}x{h} frame: a pivot is 0 to {w} across and 0 to {h} down"));
            }
            let key = SourceKey {
                from: 0,
                rect: Rect { x: 0, y: 0, w, h },
                center: None,
                pivot: Some((px, py)),
            };
            match slices.iter_mut().find(|s| s.name.trim().eq_ignore_ascii_case("pivot")) {
                Some(s) => s.keys = vec![key],
                None => slices.push(SourceSlice {
                    name: "pivot".to_string(),
                    data: None,
                    keys: vec![key],
                }),
            }
        }

        let mut events = Vec::with_capacity(self.events.len());
        for (frame, text) in &self.events {
            if *frame >= n {
                return Err(format!("frame event is on frame {frame}, but the sheet has frames 0 to {}", n - 1));
            }
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(format!("frame event on frame {frame} must be non-empty text"));
            }
            events.push((*frame, trimmed.to_string()));
        }
        events.sort_by_key(|(f, _)| *f);

        let sheet = Sheet {
            size: self.frame_size,
            frames,
            tags,
            slices,
            events,
        };
        let text = sheet.write(&self.image_name, self.image_size);
        let basename = self.image_name.rsplit(['/', '\\']).next().unwrap_or(&self.image_name);
        match sidecar::parse(&text, basename) {
            Ok(Some(_)) => Ok(text),
            Ok(None) => Err("built sidecar failed self-check: did not match image name".into()),
            Err(e) => Err(format!("built sidecar failed self-check: {e}")),
        }
    }

    /// Checks whether `json_path` can be written under ADR-0010 ownership rules: allowed when
    /// the file does not exist yet or is a valid `meta.app == "voidlith"` sidecar for this
    /// builder's image. Any sidecar written by another app (Aseprite, pixl, TexturePacker),
    /// unrelated file, or malformed sidecar is refused without touching disk.
    pub fn check_writable(&self, json_path: &Path) -> Result<(), String> {
        let text = match std::fs::read_to_string(json_path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", json_path.display())),
        };
        let basename = self.image_name.rsplit(['/', '\\']).next().unwrap_or(&self.image_name);
        match sidecar::parse(&text, basename) {
            Ok(Some(s)) if s.app == SIDECAR_APP => Ok(()),
            Ok(Some(s)) => {
                let app = if s.app.is_empty() { "another app" } else { s.app.as_str() };
                Err(format!(
                    "{}: the sidecar was exported by {app}, and its next export would overwrite an edit made here: edit the sheet in {app}, or delete the sidecar to author one here",
                    json_path.display()
                ))
            }
            Ok(None) => Err(format!(
                "{}: the file beside {basename} is not its sidecar (not JSON, or no `frames` and `meta.image` naming it), so it is not overwritten",
                json_path.display()
            )),
            Err(e) => Err(format!("{}: the sidecar does not load, so it is not overwritten: {e}", json_path.display())),
        }
    }

    /// Validates and writes the sidecar JSON to `json_path`. Refuses to overwrite an existing
    /// file that is not a valid `meta.app == "voidlith"` sidecar for this image (ADR-0010).
    /// Refusals touch nothing on disk.
    pub fn write(&self, json_path: &Path) -> Result<(), String> {
        let text = self.build()?;
        self.check_writable(json_path)?;
        if let Some(dir) = json_path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(json_path, text).map_err(|e| format!("{}: {e}", json_path.display()))
    }

    /// Validates against the PNG (and any side files) at `png_path` via the engine's decoder
    /// before writing `<stem>.json` beside it. Refuses to overwrite an existing sidecar that
    /// was not written by `voidlith` (ADR-0010). Refusals touch nothing on disk.
    pub fn write_for_png(&self, png_path: &Path) -> Result<PathBuf, String> {
        let png_name = png_path.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("{}: the image has no file name", png_path.display()))?;
        let expected = self.image_name.rsplit(['/', '\\']).next().unwrap_or(&self.image_name);
        if png_name != expected {
            return Err(format!("sidecar image name `{expected}` does not match PNG file `{png_name}`"));
        }
        let text = self.build()?;
        let out = super::sheet::sidecar_path(png_path);
        self.check_writable(&out)?;
        let (iw, ih, _) = decode_png(png_path)?;
        if (iw, ih) != self.image_size {
            return Err(format!(
                "{}: PNG is {iw}x{ih}, but the sidecar was built for {}x{}",
                png_path.display(),
                self.image_size.0,
                self.image_size.1
            ));
        }
        match decode_with_sidecar(png_path, &text, LoadOpts::default(), &mut Vec::new()) {
            Ok(Some(_)) => {}
            Ok(None) => return Err("not written, as the sheet would not load from it: it does not read back as the PNG's sidecar".into()),
            Err(e) => return Err(format!("not written, as the sheet would not load from it: {e}")),
        }
        std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::anim::{Pivot, SliceKey};
    use crate::assets::pack::{PackFrame, PackOpts, pack_sheet, write_png};
    use crate::assets::sheet::{SheetOrigin, decode_sheet_with, sidecar_path};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("voidlith_sidecar_builder_tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_four_frame_png(path: &Path) {
        let colors = [[220, 40, 40, 255], [40, 220, 40, 255], [40, 40, 220, 255], [220, 220, 40, 255]];
        let frames: Vec<PackFrame> = colors.iter().map(|&c| PackFrame::new(16, 16, c.repeat(16 * 16)).unwrap()).collect();
        let packed = pack_sheet(&frames, PackOpts::strip()).unwrap();
        packed.write_png(path).unwrap();
    }

    #[test]
    fn sidecar_builder_round_trips_tags_durations_pivot_slices_nine_slice_and_frame_events() {
        let dir = scratch("builder_round_trip");
        let png = dir.join("hero.png");
        make_four_frame_png(&png);

        let hitbox = SidecarSlice::keyed(
            "hitbox",
            vec![
                SidecarSliceKey::new(0, Rect { x: 2, y: 2, w: 12, h: 12 }),
                SidecarSliceKey::new(2, Rect { x: 4, y: 4, w: 10, h: 8 }).with_pivot(5, 4),
            ],
        )
        .with_data("attack");

        let json_path = SidecarBuilder::from_png(&png, Grid::new(16, 16))
            .unwrap()
            .default_duration_ms(120)
            .frame_duration(2, 250)
            .tag("idle", 0, 1)
            .tag_with("strike", 2, 3, AnimDirection::PingPong, 2, Some("swing".into()))
            .pivot(8, 16)
            .slice(hitbox)
            .nine_slice("panel", Rect { x: 0, y: 0, w: 12, h: 12 }, Rect { x: 4, y: 4, w: 4, h: 4 })
            .frame_event(1, "step")
            .frame_event(2, "hit")
            .frame_event(2, "spark")
            .write_for_png(&png)
            .unwrap();

        assert_eq!(json_path, sidecar_path(&png));
        let text = std::fs::read_to_string(&json_path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["meta"]["app"], SIDECAR_APP);
        assert_eq!(doc["meta"]["image"], "hero.png");
        assert!(doc["frames"].is_array());

        // Round-trip through the pure-CPU engine decoder!
        let decoded = decode_sheet_with(&png, LoadOpts::new(Pivot::TopLeft)).unwrap();
        assert_eq!(decoded.origin, SheetOrigin::Sidecar { app: SIDECAR_APP.into() });
        let d = decoded.decoded;
        assert_eq!(d.frame_count, 4);
        assert_eq!(d.size, (16, 16));
        assert_eq!(d.durations_ms, vec![120, 120, 250, 120]);
        assert_eq!(d.tags.len(), 2);
        assert_eq!(d.tags[0], Tag { name: "idle".into(), from: 0, to: 1, direction: AnimDirection::Forward, repeat: 0, event: None });
        assert_eq!(d.tags[1], Tag { name: "strike".into(), from: 2, to: 3, direction: AnimDirection::PingPong, repeat: 2, event: Some("swing".into()) });
        assert_eq!(d.events, vec![(1, "step".into()), (2, "hit".into()), (2, "spark".into())]);

        // Pivot (8, 16) overrides LoadOpts::pivot(TopLeft): hitbox rects are relative to (8, 16).
        let hb = d.slices.iter().find(|s| s.name == "hitbox").expect("hitbox slice");
        assert_eq!(hb.data.as_deref(), Some("attack"));
        assert_eq!(hb.on(0), Some(&SliceKey { rect: Rect { x: -6, y: -14, w: 12, h: 12 }, center: None, pivot: None }));
        assert_eq!(hb.on(1), Some(&SliceKey { rect: Rect { x: -6, y: -14, w: 12, h: 12 }, center: None, pivot: None }));
        assert_eq!(hb.on(2), Some(&SliceKey { rect: Rect { x: -4, y: -12, w: 10, h: 8 }, center: None, pivot: Some((5, 4)) }));
        assert_eq!(hb.on(3), Some(&SliceKey { rect: Rect { x: -4, y: -12, w: 10, h: 8 }, center: None, pivot: Some((5, 4)) }));

        // Nine-slice panel cut cleanly!
        assert_eq!(d.panels, vec![("panel".to_string(), [4, 4, 4], [4, 4, 4])]);
        let panel_slice = d.slices.iter().find(|s| s.name == "panel").unwrap();
        assert_eq!(panel_slice.on(0).unwrap().center, Some(Rect { x: 4, y: 4, w: 4, h: 4 }));
    }

    #[test]
    fn sidecar_builder_refuses_invalid_configs_and_touches_nothing_on_disk() {
        let dir = scratch("builder_invalid");
        let png = dir.join("hero.png");
        make_four_frame_png(&png);
        let json = sidecar_path(&png);

        // Bad tag range
        let err = SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16))
            .unwrap()
            .tag("bad", 2, 5)
            .write_for_png(&png)
            .unwrap_err();
        assert!(err.contains("0 to 3"), "{err}");
        assert!(!json.exists());

        // Duplicate tag name
        assert!(
            SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16))
                .unwrap()
                .tag("idle", 0, 1)
                .tag("idle", 2, 3)
                .build()
                .is_err()
        );

        // Invalid 9-slice center extending outside bounds
        assert!(
            SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16))
                .unwrap()
                .nine_slice("bad_panel", Rect { x: 0, y: 0, w: 8, h: 8 }, Rect { x: 4, y: 4, w: 6, h: 4 })
                .build()
                .is_err()
        );

        // Invalid frame event index and blank event text
        assert!(SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16)).unwrap().frame_event(4, "hit").build().is_err());
        assert!(SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16)).unwrap().frame_event(0, "   ").build().is_err());

        // Invalid pivot out of frame bounds
        assert!(SidecarBuilder::from_grid("hero.png", (64, 16), Grid::new(16, 16)).unwrap().pivot(17, 8).build().is_err());

        // Mismatched PNG dimensions on write_for_png
        let wrong_png = dir.join("wrong.png");
        write_png(&wrong_png, 8, 8, &[255; 8 * 8 * 4]).unwrap();
        let err = SidecarBuilder::from_grid("wrong.png", (64, 16), Grid::new(16, 16))
            .unwrap()
            .write_for_png(&wrong_png)
            .unwrap_err();
        assert!(err.contains("8x8") || err.contains("64x16"), "{err}");
        assert!(!sidecar_path(&wrong_png).exists());
    }

    #[test]
    fn edit_sidecar_supports_slices_nine_slices_and_frame_tag_events() {
        let dir = scratch("edit_extended");
        let png = dir.join("hero.png");
        make_four_frame_png(&png);
        let opts = LoadOpts::new(Pivot::TopLeft).grid(Grid::new(16, 16));

        // 1. Add slice on bare PNG -> creates sidecar
        let hb = SidecarSlice::keyed(
            "hitbox",
            vec![
                SidecarSliceKey::new(0, Rect { x: 1, y: 1, w: 6, h: 6 }),
                SidecarSliceKey::new(2, Rect { x: 3, y: 2, w: 8, h: 6 }),
            ],
        )
        .with_data("sharp");
        let text = edit_sidecar(&png, opts, None, &SheetEdit::SetSlice(hb.clone())).unwrap().expect("wrote sidecar");
        // Identical SetSlice returns Ok(None) (no-op)
        assert_eq!(edit_sidecar(&png, opts, Some(&text), &SheetEdit::SetSlice(hb)).unwrap(), None);

        // 2. Add 9-slice panel, tag event, and multiple frame events
        let panel = SidecarSlice::nine_slice("ui_box", Rect { x: 0, y: 0, w: 12, h: 12 }, Rect { x: 3, y: 3, w: 6, h: 6 });
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::SetSlice(panel)).unwrap().unwrap();
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::TagEvent { name: "row0".into(), event: Some("start".into()) }).unwrap().unwrap();
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::SetFrameEvent { frame: 1, event: Some("step".into()) }).unwrap().unwrap();
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::AddFrameEvent { frame: 1, event: "dust".into() }).unwrap().unwrap();

        std::fs::write(sidecar_path(&png), &text).unwrap();
        let d = decode_sheet_with(&png, opts).unwrap().decoded;
        assert_eq!(d.tags[0].event.as_deref(), Some("start"));
        assert_eq!(d.events, vec![(1, "step".into()), (1, "dust".into())]);
        assert_eq!(d.panels, vec![("ui_box".into(), [3, 6, 3], [3, 6, 3])]);
        assert_eq!(d.slices.iter().find(|s| s.name == "hitbox").unwrap().on(2).unwrap().rect, Rect { x: 3, y: 2, w: 8, h: 6 });

        // 3. Remove slice and clear frame/tag events
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::RemoveSlice { name: "hitbox".into() }).unwrap().unwrap();
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::SetFrameEvent { frame: 1, event: None }).unwrap().unwrap();
        let text = edit_sidecar(&png, opts, Some(&text), &SheetEdit::TagEvent { name: "row0".into(), event: None }).unwrap().unwrap();
        std::fs::write(sidecar_path(&png), &text).unwrap();
        let d = decode_sheet_with(&png, opts).unwrap().decoded;
        assert!(d.slices.iter().all(|s| s.name != "hitbox"));
        assert!(d.events.is_empty());
        assert_eq!(d.tags[0].event, None);

        // 4. Refusing invalid edits (missing slice, bad frame)
        assert!(edit_sidecar(&png, opts, Some(&text), &SheetEdit::RemoveSlice { name: "missing".into() }).is_err());
        assert!(edit_sidecar(&png, opts, Some(&text), &SheetEdit::SetFrameEvent { frame: 9, event: Some("x".into()) }).is_err());
    }

    #[test]
    fn sidecar_builder_refuses_external_app_and_unrelated_json_without_touching_disk() {
        let dir = scratch("builder_external_ownership");
        let png = dir.join("hero.png");
        make_four_frame_png(&png);
        let json = sidecar_path(&png);

        let builder = SidecarBuilder::from_png(&png, Grid::new(16, 16)).unwrap().tag("idle", 0, 3);

        // 1. Aseprite-exported sidecar is refused by both write_for_png and write.
        let aseprite_json = r#"{ "frames": [{ "frame": { "x": 0, "y": 0, "w": 16, "h": 16 }, "sourceSize": { "w": 16, "h": 16 }, "duration": 100 }], "meta": { "app": "http://www.aseprite.org/", "image": "hero.png", "size": { "w": 64, "h": 16 } } }"#;
        std::fs::write(&json, aseprite_json).unwrap();
        let err = builder.write_for_png(&png).unwrap_err();
        assert!(err.contains("aseprite"), "{err}");
        assert_eq!(std::fs::read_to_string(&json).unwrap(), aseprite_json);
        let err = builder.write(&json).unwrap_err();
        assert!(err.contains("aseprite"), "{err}");
        assert_eq!(std::fs::read_to_string(&json).unwrap(), aseprite_json);

        // 2. Pixl-exported sidecar is refused and untouched.
        let pixl_json = aseprite_json.replace("http://www.aseprite.org/", "Pixl");
        std::fs::write(&json, &pixl_json).unwrap();
        let err = builder.write_for_png(&png).unwrap_err();
        assert!(err.contains("Pixl"), "{err}");
        assert_eq!(std::fs::read_to_string(&json).unwrap(), pixl_json);

        // 3. Unrelated JSON and corrupted sidecar are refused and untouched.
        let unrelated = r#"{ "seed": 42, "prompt": "knight" }"#;
        std::fs::write(&json, unrelated).unwrap();
        assert!(builder.write_for_png(&png).is_err());
        assert_eq!(std::fs::read_to_string(&json).unwrap(), unrelated);

        let malformed = r#"{ "frames": [], "meta": { "app": "voidlith", "image": "hero.png" } }"#;
        std::fs::write(&json, malformed).unwrap();
        assert!(builder.write_for_png(&png).is_err());
        assert_eq!(std::fs::read_to_string(&json).unwrap(), malformed);

        // 4. Valid `meta.app == "voidlith"` sidecar IS allowed to be overwritten.
        std::fs::remove_file(&json).unwrap();
        builder.write_for_png(&png).unwrap();
        let updated = SidecarBuilder::from_png(&png, Grid::new(16, 16)).unwrap().tag("run", 0, 3);
        updated.write_for_png(&png).unwrap();
        let decoded = decode_sheet_with(&png, LoadOpts::default()).unwrap().decoded;
        assert_eq!(decoded.tags[0].name, "run");
    }
}
