//! The Sheet Editor's tab of the tuning panel (SPEC 18.8): the sheets the game loaded, listed
//! by name; the chosen one drawn on the debug layer at the top left of the view, each frame at
//! its place in the image it was cut from, with its frame grid over it; the chosen tag played
//! by the tab's own animation as a world sprite at the centre of the view, so it is lit, given
//! global illumination and put on the palette as the game's sprites are. The tab edits the
//! sheet's grid and tags through the Sheet Editor's calls (`Ctx::set_sheet_grid`,
//! `Ctx::add_tag`...), one write per finished gesture; a sheet it may not write, a sidecar
//! another app exported or an `.aseprite` file, is marked read-only with the reason. The tab
//! takes every press in the world (the panel's input mask): a press on a frame is kept for the
//! tab as the frame it landed on, and sets what the `click sets` row says: the chosen tag's
//! range, the frame the `frame ms` row times, or the pivot, at the pixel clicked.

use super::panel::{Domain, LABEL_TEXT, MESSAGE, SHOWN, Ui, WidgetRect, rgb};
use super::visit::Visitor;
use crate::assets::{Anim, AnimDirection, Assets, Grid, Rect, SheetEdit, SheetId, SheetLayout, SheetOrigin, SpriteSheet};
use crate::engine::{Engine, Game};
use crate::gfx::frame::{Frame, StackStr};
use crate::input::{Glance, Key};
use glam::Vec2;
use std::fmt::{self, Write};

/// The keys the tab withholds from the game and the recorded input while it is shown, as the
/// Object Editor's `KEYS`: Ctrl+Z, which undoes the last edit of either editor
/// (`Ctx::undo_edit`). A key the tab starts to use goes here.
pub(super) const KEYS: [Key; 2] = [Key::Ctrl, Key::Z];

/// The colour of the frame grid drawn over the sheet.
#[doc(hidden)]
pub const SHEET_GRID: [u8; 3] = [96, 220, 255];
/// The outline of the frame under the cursor, drawn over the grid.
const UNDER_CURSOR: [u8; 3] = [255, 214, 120];
/// What the sheet is drawn on, so that its clear pixels read as clear.
const BACKDROP: [u8; 3] = [10, 10, 14];
/// Window pixels between the sheet and the edges of the view, at debug scale 1.
const EDGE: f32 = 8.0;
/// How much of the window's height the sheet may take, from the top, so that the centre of
/// the view, where the tag plays, stays free.
const SHEET_HEIGHT: f32 = 0.4;
/// The most grid cells outlined a frame; the rest are counted in the message row.
const MAX_OUTLINES: usize = 128;
/// The largest margin, spacing and repeat count the rows offer.
const MOST: u32 = 16;
/// The longest frame duration the `frame ms` and `tag ms` sliders reach; a longer one is typed.
const SLIDER_MS: u32 = 1000;
/// The longest frame duration that can be typed: the most a sidecar frame's duration holds.
const TYPED_MS: u32 = u16::MAX as u32;
/// The mark at each frame's pivot, drawn over the grid.
const PIVOT: [u8; 3] = [255, 80, 200];
/// What a click on a frame sets, as the `click sets` row names it.
const CLICKS: [(Clicks, &str); 3] = [(Clicks::Range, "range"), (Clicks::Frame, "frame"), (Clicks::Pivot, "pivot")];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum Clicks {
    /// The chosen tag's range: the first click its first frame, the next its last.
    #[default]
    Range,
    /// The frame the `frame ms` row times.
    Frame,
    /// The pivot of every frame, at the pixel clicked.
    Pivot,
}

/// The directions a tag plays in, as the `direction` row names them.
const DIRECTIONS: [(AnimDirection, &str); 4] = [
    (AnimDirection::Forward, "forward"),
    (AnimDirection::Reverse, "reverse"),
    (AnimDirection::PingPong, "pingpong"),
    (AnimDirection::PingPongReverse, "pingpong_reverse"),
];

/// Where the tab drew the chosen sheet in the last frame: the window position of its image's
/// top-left corner, and window pixels per pixel of the image, a whole number.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Placed {
    pub origin: Vec2,
    pub scale: f32,
}

impl Placed {
    /// The point of the image under the window point `at`.
    pub(super) fn to_image(self, at: Vec2) -> Vec2 {
        (at - self.origin) / self.scale
    }

    /// Where the rectangle `r` of the image is in the window.
    pub(super) fn to_window(self, r: Rect) -> WidgetRect {
        WidgetRect {
            min: self.origin + Vec2::new(r.x as f32, r.y as f32) * self.scale,
            size: Vec2::new(r.w as f32, r.h as f32) * self.scale,
        }
    }
}

/// What the tab plays: the tab's own animation of the tag `tag` of the sheet `sheet`, or of
/// every frame when `tag` is `None`.
#[derive(Copy, Clone)]
struct Playing {
    sheet: SheetId,
    tag: Option<usize>,
    anim: Anim,
}

/// What the tab holds between frames: the chosen sheet and tag, what plays, where the sheet
/// was drawn and the frame under the cursor. Choosing, playing and drawing allocate nothing
/// (rule R4).
#[derive(Default)]
pub(crate) struct Sheets {
    /// The chosen sheet; the first loaded one when it is gone or none was chosen.
    chosen: Option<SheetId>,
    /// The chosen tag, by its place in the chosen sheet's tags; `None` when it has none.
    /// Found again by `tag_name` each frame, so a reload that adds, removes or moves tags
    /// keeps it.
    tag: Option<usize>,
    /// The chosen tag's name: what `tag` is found again by. Its buffer is kept, so choosing
    /// allocates only for a name longer than any before.
    tag_name: String,
    playing: Option<Playing>,
    /// Real milliseconds that passed since the tab last ticked its animation.
    pub(super) wait_ms: f32,
    /// A press in the world, in window pixels, that the panel took and the tab has not looked at.
    pub(super) press: Option<Vec2>,
    /// Where the chosen sheet was drawn in the last frame; `None` when it was not.
    placed: Option<Placed>,
    /// The frame of the chosen sheet under the cursor, by the last frame's drawing.
    under_cursor: Option<usize>,
    /// The frame this frame's press in the world landed on: the hook for edits made by
    /// clicking frames (a tag's range, a pivot). Set by `step`, kept until the next one.
    pub(super) pressed: Option<usize>,
    /// Grid cells the last frame had no room to outline.
    not_drawn: usize,
    /// The latest refusal, shown in the tab's message row; emptied by an edit that is written.
    pub(super) message: String,
    /// The chosen tag's name being typed in the `tag name` row, and whether it is still the
    /// name it started from, which the first key typed replaces.
    naming: Option<(StackStr<32>, bool)>,
    /// The first frame clicked for the chosen tag's range, until the last is.
    range_from: Option<usize>,
    /// The grid the rows show while one of them is held or typed into.
    grid: Option<Grid>,
    /// The chosen tag's repeat count while its row is held or typed into.
    repeat: Option<u32>,
    /// What a click on a frame sets.
    clicks: Clicks,
    /// The frame the `frame ms` row times, chosen by a click; the chosen tag's first otherwise.
    timed: Option<usize>,
    /// The timed frame's duration while its row is held or typed into.
    frame_ms: Option<u32>,
    /// The chosen tag's frames' duration while its row is held or typed into.
    tag_ms: Option<u32>,
    /// The edit the tab finished this frame, for `EngineHost::apply_sheets` to write.
    finished: Option<(SheetId, SheetEdit)>,
    /// Whether Ctrl+Z was pressed this frame, for `EngineHost::apply_sheets` to undo the last edit.
    undo: bool,
}

/// The sheets a game loaded or added, by id, in slot order.
fn listed(assets: &Assets) -> impl Iterator<Item = SheetId> + '_ {
    (0..assets.sheets().len()).map(|i| SheetId(i as u16)).filter(|&id| assets.name_of(id).is_some())
}

/// The grid the sheet `id` is cut by: a grid sheet's own; for a sidecar, the one its frames
/// lie on (the first frame's size, the smallest gap to the edges and between neighbours); for
/// one frame, the whole image.
fn grid_of(assets: &Assets, id: SheetId) -> Option<Grid> {
    let layout = assets.sheet_layout(id)?;
    let first = *layout.cells.first()?;
    Some(match assets.sheet_origin(id)? {
        SheetOrigin::Grid(g) => *g,
        _ => {
            let margin = layout.cells.iter().map(|c| c.x.min(c.y)).min().unwrap_or(0).max(0) as u32;
            let gap = |a: &Rect, b: &Rect| if a.y == b.y { b.x - a.x - a.w } else { -1 };
            let spacing = layout.cells.windows(2).map(|w| gap(&w[0], &w[1])).filter(|&g| g >= 0).min().unwrap_or(0) as u32;
            Grid::new(first.w as u32, first.h as u32).margin(margin).spacing(spacing)
        }
    })
}

/// A tag name of `sheet` no tag has: `tag1`, `tag2`...
fn free_name(sheet: &SpriteSheet) -> String {
    (1..).map(|n| format!("tag{n}")).find(|name| !sheet.tags.iter().any(|t| t.name == *name)).expect("a free name")
}

/// Why the tab does not write a sheet that came from `origin`; `None` when it may.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ReadOnly<'a> {
    /// A sidecar exported by the app named.
    Exported(&'a str),
    Aseprite,
    /// Given by the game (`Assets::add_sheet`): no file.
    Added,
}

impl ReadOnly<'_> {
    fn of(origin: Option<&SheetOrigin>) -> Option<ReadOnly<'_>> {
        match origin? {
            SheetOrigin::Sidecar { app } if app == "voidlith" => None,
            SheetOrigin::Sidecar { app } => Some(ReadOnly::Exported(app)),
            SheetOrigin::Aseprite => Some(ReadOnly::Aseprite),
            SheetOrigin::Grid(_) | SheetOrigin::Image => None,
        }
    }

    fn of_sheet(assets: &Assets, id: SheetId) -> Option<ReadOnly<'_>> {
        match assets.sheet_origin(id) {
            None => Some(ReadOnly::Added),
            origin => ReadOnly::of(origin),
        }
    }
}

impl fmt::Display for ReadOnly<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ReadOnly::Exported(app) => {
                let app = if app.is_empty() { "another app" } else { app };
                write!(
                    f,
                    "its sidecar was exported by {app}, and the next export would overwrite an edit made here: edit the sheet in {app}, or delete the sidecar to cut the PNG by a grid and tag it here"
                )
            }
            ReadOnly::Aseprite => write!(f, "an .aseprite file is edited in Aseprite; the Sheet Editor writes only sidecars beside PNGs"),
            ReadOnly::Added => write!(f, "the game made it (Assets::add_sheet), so it has no file to write"),
        }
    }
}

/// A line `t` window pixels thick just outside the window rectangle `w`, unless `w` starts
/// past `end`, the bottom-right corner of the part of the window the sheet is drawn in.
fn outline(frame: &mut Frame, w: WidgetRect, end: Vec2, t: f32, colour: [u8; 3]) {
    if w.min.cmpge(end).any() {
        return;
    }
    let (lo, hi, c) = (w.min, w.min + w.size, rgb(colour));
    frame.debug_rect(Vec2::new(lo.x - t, lo.y - t), Vec2::new(w.size.x + 2.0 * t, t), c);
    frame.debug_rect(Vec2::new(lo.x - t, hi.y), Vec2::new(w.size.x + 2.0 * t, t), c);
    frame.debug_rect(Vec2::new(lo.x - t, lo.y), Vec2::new(t, w.size.y), c);
    frame.debug_rect(Vec2::new(hi.x, lo.y), Vec2::new(t, w.size.y), c);
}

/// The animation of the tag `tag` of `sheet`, or of all its frames.
fn anim_of(sheet: &SpriteSheet, tag: Option<usize>) -> Anim {
    match tag {
        Some(t) => {
            let mut a = Anim::range(0, 0);
            a.tag = t as u16;
            a.tick(sheet, 0.0);
            a
        }
        None => sheet.all(),
    }
}

impl Sheets {
    /// Forgets the press the tab has not looked at: the panel closed.
    pub(super) fn cancel(&mut self) {
        (self.press, self.pressed, self.wait_ms) = (None, None, 0.0);
        (self.naming, self.range_from, self.grid, self.repeat) = (None, None, None, None);
        (self.frame_ms, self.tag_ms) = (None, None);
    }

    /// The frame the `frame ms` row times: the one clicked, else the chosen tag's first.
    fn timed(&self, sheet: &SpriteSheet) -> usize {
        let first = self.tag.and_then(|t| sheet.tags.get(t)).map_or(0, |t| t.from);
        self.timed.filter(|&f| f < sheet.frames.len()).unwrap_or(first)
    }

    /// True while a tag's name is typed, so that every key is the panel's.
    pub(super) fn typing(&self) -> bool {
        self.naming.is_some()
    }

    /// The tag name typed this frame: the keys typed into it, Backspace taking one back;
    /// Enter finishes it as a rename of the chosen tag, Escape drops it.
    fn type_name(&mut self, id: SheetId, sheet: &SpriteSheet, glance: &Glance) {
        let Some((text, untouched)) = &mut self.naming else { return };
        let mut typed = glance.typed.as_str().chars().filter(|c| c.is_ascii_graphic() || *c == ' ').peekable();
        if *untouched && (typed.peek().is_some() || glance.pressed(Key::Backspace)) {
            (*text, *untouched) = (StackStr::new(), false);
        }
        for c in typed {
            text.push(c);
        }
        if glance.pressed(Key::Backspace) {
            text.pop();
        }
        if glance.pressed(Key::Escape) {
            self.naming = None;
        } else if glance.pressed(Key::Enter) {
            let tag = self.tag.and_then(|t| sheet.tags.get(t));
            if let (Some(tag), false) = (tag, *untouched) {
                self.finished = Some((id, SheetEdit::RenameTag { name: tag.name.clone(), to: text.as_str().to_string() }));
            }
            self.naming = None;
        }
    }

    /// Chooses the tag at `tag` of `sheet`, or its first when there is none there, and keeps
    /// its name to find it again by.
    fn choose_tag(&mut self, sheet: &SpriteSheet, tag: Option<usize>) {
        self.tag = tag.filter(|&t| t < sheet.tags.len()).or((!sheet.tags.is_empty()).then_some(0));
        self.tag_name.clear();
        if let Some(t) = self.tag {
            self.tag_name.push_str(&sheet.tags[t].name);
        }
    }

    /// The chosen sheet, when it is still loaded.
    fn sheet(&self, assets: &Assets) -> Option<SheetId> {
        self.chosen.filter(|&id| assets.name_of(id).is_some())
    }

    /// This frame's choosing and playing: the first loaded sheet when the chosen one is gone,
    /// its first tag when the chosen tag is gone, the frame under the cursor and the one this
    /// frame's press landed on, and the animation of the chosen tag, started again when the
    /// choice changed and ticked by the real time that passed. `free` is the window's part
    /// beside the panel: the sheet under the panel is not seen. Ctrl+Z, while no name or
    /// number (`typing`) is typed, asks for the last edit of either editor to be undone, read-only
    /// sheet chosen or not.
    pub(super) fn step(&mut self, assets: &Assets, glance: &Glance, free: WidgetRect, typing: bool) {
        self.undo = glance.down(Key::Ctrl) && glance.pressed(Key::Z) && !typing && self.naming.is_none();
        if self.sheet(assets).is_none() {
            (self.chosen, self.tag) = (listed(assets).next(), Some(0));
            self.tag_name.clear();
        }
        let press = self.press.take();
        self.pressed = None;
        let Some(id) = self.chosen else {
            (self.playing, self.placed, self.under_cursor) = (None, None, None);
            return;
        };
        let sheet = assets.sheet(id);
        // By name first: a tag renamed (not found by name) stays chosen by its place.
        let by_name = sheet.tags.iter().position(|t| t.name == self.tag_name);
        self.choose_tag(sheet, by_name.or(self.tag));
        let layout = assets.sheet_layout(id);
        let frame_at = |at: Vec2| {
            let placed = self.placed.filter(|_| free.contains(at))?;
            let p = placed.to_image(at);
            layout?.frame_at((p.x, p.y))
        };
        self.under_cursor = glance.mouse.and_then(frame_at);
        self.pressed = press.and_then(frame_at);
        let tag = self.tag;
        if !self.playing.is_some_and(|p| p.sheet == id && p.tag == tag) {
            (self.naming, self.range_from) = (None, None);
            self.playing = Some(Playing {
                sheet: id,
                tag,
                anim: anim_of(sheet, tag),
            });
        }
        if let Some(p) = &mut self.playing {
            p.anim.tick(sheet, std::mem::take(&mut self.wait_ms));
        }
        if ReadOnly::of_sheet(assets, id).is_some() {
            return;
        }
        self.type_name(id, sheet, glance);
        let Some(f) = self.pressed else { return };
        match self.clicks {
            // A click on a frame starts the chosen tag's range, the next one ends it.
            Clicks::Range => {
                if let Some(t) = self.tag.and_then(|t| sheet.tags.get(t)) {
                    match self.range_from.take() {
                        None => self.range_from = Some(f),
                        Some(from) => self.finished = Some((id, SheetEdit::TagRange { name: t.name.clone(), from: from.min(f), to: from.max(f) })),
                    }
                }
            }
            Clicks::Frame => self.timed = Some(f),
            // The pixel clicked, from the untrimmed frame's top-left.
            Clicks::Pivot => {
                if let (Some(at), Some(placed), Some(&(x, y))) = (press, self.placed, layout.and_then(|l| l.untrimmed.get(f))) {
                    let p = placed.to_image(at).floor();
                    self.finished = Some((id, SheetEdit::Pivot { at: (p.x as i32 - x, p.y as i32 - y) }));
                }
            }
        }
    }

    /// Draws the chosen sheet on the debug layer in `free`, the window's part the panel leaves,
    /// at its top left, as large as a whole scale lets it be within `SHEET_HEIGHT` of the
    /// window, on a dark backdrop: each frame's sprite where it was in the image, the grid's
    /// cells outlined (a grid sheet's every cell, clear ones too, else each frame's), the frame
    /// under the cursor outlined over them; then the playing frame as a world sprite at the
    /// centre of the view.
    pub(super) fn draw(&mut self, frame: &mut Frame, assets: &Assets, free: WidgetRect) {
        (self.placed, self.not_drawn) = (None, 0);
        let Some(id) = self.chosen else { return };
        let sheet = assets.sheet(id);
        if let Some(p) = &self.playing {
            let centre = frame.camera_center();
            frame.sprite(sheet.sprite(&p.anim), centre);
        }
        let Some(layout) = assets.sheet_layout(id) else { return };
        let t = frame.debug_scale() as f32;
        let (iw, ih) = (layout.image.0.max(1) as f32, layout.image.1.max(1) as f32);
        let room = Vec2::new(free.size.x - 2.0 * EDGE * t, frame.window_size().y as f32 * SHEET_HEIGHT - EDGE * t);
        let scale = (room.x / iw).min(room.y / ih).floor().clamp(1.0, 255.0);
        let placed = Placed {
            origin: free.min + Vec2::splat(EDGE * t),
            scale,
        };
        self.placed = Some(placed);
        let end = free.min + free.size;
        let size = (Vec2::new(iw, ih) * scale).min(end - placed.origin);
        frame.debug_rect(placed.origin - t, size + 2.0 * t, rgb(BACKDROP));
        for (&sprite, &(x, y)) in sheet.frames.iter().zip(&layout.trimmed) {
            let at = placed.origin + Vec2::new(x as f32, y as f32) * scale;
            if at.cmplt(end).all() {
                frame.debug_sprite(sprite, at, scale as u32, crate::color::Color::WHITE);
            }
        }
        let grid = match (self.grid, assets.sheet_origin(id)) {
            (Some(g), _) | (None, Some(&SheetOrigin::Grid(g))) => Some(g),
            _ => None,
        };
        let cells: &mut dyn Iterator<Item = Rect> = match grid {
            Some(g) => &mut g.cells(layout.image).map(|(_, r)| r),
            None => &mut layout.cells.iter().copied(),
        };
        for (i, r) in cells.enumerate() {
            if i < MAX_OUTLINES {
                outline(frame, placed.to_window(r), end, t, SHEET_GRID);
            } else {
                self.not_drawn += 1;
            }
        }
        if let Some(&r) = self.under_cursor.and_then(|i| layout.cells.get(i)) {
            outline(frame, placed.to_window(r), end, t, UNDER_CURSOR);
        }
        // Each frame's pivot: its pixel, filled.
        for &(x, y) in layout.pivots.iter().take(MAX_OUTLINES) {
            let at = placed.origin + Vec2::new(x as f32, y as f32) * scale;
            if at.cmplt(end).all() {
                frame.debug_rect(at, Vec2::splat(scale.max(t)), rgb(PIVOT));
            }
        }
    }

    /// Where frame `i` of the chosen sheet was drawn in the last frame, in the window.
    fn cell(&self, layout: &SheetLayout, i: usize) -> Option<WidgetRect> {
        Some(self.placed?.to_window(*layout.cells.get(i)?))
    }
}

impl Ui<'_, '_> {
    /// The tab's rows: the chosen sheet and what it came from, why it is read-only, the chosen
    /// tag, the frame under the cursor, how to use the tab, and the latest message.
    pub(super) fn sheets_tab(&mut self, assets: &Assets, sheets: &mut Sheets) {
        let Some(id) = sheets.chosen else {
            self.wrapped("no sheet loaded: the Sheet Editor shows the sheets the game loaded (Assets::load_sheet)".split(' '), LABEL_TEXT);
            return;
        };
        let n = listed(assets).count();
        let mut at = listed(assets).position(|s| s == id).unwrap_or(0);
        let chose_sheet = self.choose_by("sheet", &mut at, n, |i| listed(assets).nth(i).and_then(|s| assets.name_of(s)).unwrap_or(""));
        if chose_sheet {
            sheets.chosen = listed(assets).nth(at);
        }
        let id = sheets.chosen.unwrap_or(id);
        let sheet = assets.sheet(id);
        if chose_sheet {
            sheets.choose_tag(sheet, Some(0));
        }
        match assets.sheet_origin(id) {
            Some(SheetOrigin::Aseprite) => self.show("from", format_args!("aseprite file")),
            Some(SheetOrigin::Sidecar { .. }) => self.show("from", format_args!("sidecar")),
            Some(SheetOrigin::Grid(g)) => {
                self.show("from", format_args!("grid {} x {}", g.frame.0, g.frame.1));
                self.show("margin, spacing", format_args!("{}, {}", g.margin, g.spacing));
            }
            Some(SheetOrigin::Image) => self.show("from", format_args!("image, one frame")),
            None => self.show("from", format_args!("the game")),
        }
        if let Some(why) = ReadOnly::of_sheet(assets, id) {
            self.title("read-only");
            let mut text = StackStr::<320>::new();
            let _ = write!(text, "{why}");
            self.wrapped(text.as_str().split(' '), MESSAGE);
        }
        let mut tag = sheets.tag.unwrap_or(0);
        if sheet.tags.is_empty() {
            self.show("tag", format_args!("none: every frame plays"));
        } else if self.choose_by("tag", &mut tag, sheet.tags.len(), |i| sheet.tags[i].name.as_str()) {
            sheets.choose_tag(sheet, Some(tag));
        }
        if ReadOnly::of_sheet(assets, id).is_none() {
            self.edit_rows(assets, id, sheets);
        }
        self.show("frames", format_args!("{}, {} x {}", sheet.frames.len(), sheet.size.0, sheet.size.1));
        match sheets.under_cursor.and_then(|i| Some((i, sheet.durations_ms.get(i)?))) {
            Some((i, ms)) => self.show("frame", format_args!("{i}, {ms} ms")),
            None => self.show("frame", format_args!("-")),
        }
        self.wrapped(
            "the sheet is drawn at the top left of the view with its frame grid over it, and its tag plays as a sprite at the centre of the view; choose the sheet and the tag above. click a tag's first frame, then its last, to set its range, or choose in click sets that a click chooses the frame frame ms times or sets the pivot, the point of every frame that lands where it is drawn; click a tag's name to type a new one, enter to keep it. each change is written to the sheet's sidecar when you let go; ctrl+z undoes the last one".split(' '),
            SHOWN,
        );
        if !sheets.message.is_empty() || sheets.not_drawn > 0 {
            self.title("message");
        }
        if !sheets.message.is_empty() {
            self.wrapped(sheets.message.split(' '), MESSAGE);
        }
        if sheets.not_drawn > 0 {
            self.show("not drawn", format_args!("{} cells past the {MAX_OUTLINES} the tab outlines", sheets.not_drawn));
        }
    }
}

impl Ui<'_, '_> {
    /// The rows that edit a sheet the tab may write: its grid, then the chosen tag's name,
    /// range, direction and repeat count, and rows to delete it and to add one. A held or
    /// typed number is kept in `Sheets` and handed to `Sheets::finished` once its gesture is
    /// over; a click on a choice or a button finishes at once.
    fn edit_rows(&mut self, assets: &Assets, id: SheetId, sheets: &mut Sheets) {
        let sheet = assets.sheet(id);
        let (Some(layout), Some(now)) = (assets.sheet_layout(id), grid_of(assets, id)) else { return };
        let domain = std::mem::replace(&mut self.domain, Domain::Sheet);
        let mut c = CLICKS.iter().position(|(c, _)| *c == sheets.clicks).unwrap_or(0);
        if self.choose_by("click sets", &mut c, CLICKS.len(), |i| CLICKS[i].1) {
            (sheets.clicks, sheets.range_from) = (CLICKS[c].0, None);
        }
        self.title("grid");
        let mut g = sheets.grid.unwrap_or(now);
        self.whole("frame w", &mut g.frame.0, 1..=layout.image.0.max(1));
        self.whole("frame h", &mut g.frame.1, 1..=layout.image.1.max(1));
        self.whole("margin", &mut g.margin, 0..=MOST);
        self.whole("spacing", &mut g.spacing, 0..=MOST);
        if g != now || sheets.grid.is_some() {
            sheets.grid = Some(g);
        }
        let tag = sheets.tag.and_then(|t| sheet.tags.get(t));
        if let Some(t) = tag {
            self.title("tag");
            let typing = sheets.naming.is_some();
            let shown = sheets.naming.as_ref().map_or(t.name.as_str(), |(text, _)| text.as_str());
            if self.text_field("tag name", shown, typing) && !typing {
                let mut text = StackStr::new();
                let _ = write!(text, "{}", t.name);
                sheets.naming = Some((text, true));
            }
            match sheets.range_from {
                Some(from) => self.show("range", format_args!("{from} to ? (click the last frame)")),
                None => self.show("range", format_args!("{} to {}", t.from, t.to)),
            }
            let mut d = DIRECTIONS.iter().position(|(d, _)| *d == t.direction).unwrap_or(0);
            if self.choose_by("direction", &mut d, DIRECTIONS.len(), |i| DIRECTIONS[i].1) {
                sheets.finished = Some((id, SheetEdit::TagDirection { name: t.name.clone(), direction: DIRECTIONS[d].0 }));
            }
            let mut r = sheets.repeat.unwrap_or(t.repeat as u32);
            self.whole("repeat", &mut r, 0..=MOST);
            if r != t.repeat as u32 || sheets.repeat.is_some() {
                sheets.repeat = Some(r);
            }
            if self.button("delete tag", "delete") {
                sheets.finished = Some((id, SheetEdit::DeleteTag { name: t.name.clone() }));
            }
        }
        self.title("timing");
        let timed = sheets.timed(sheet);
        self.show("timed frame", format_args!("{timed}"));
        let now_ms = sheet.durations_ms.get(timed).copied().unwrap_or(0);
        let mut ms = sheets.frame_ms.unwrap_or(now_ms);
        self.whole_typed("frame ms", &mut ms, 1..=SLIDER_MS.max(now_ms), TYPED_MS);
        if ms != now_ms || sheets.frame_ms.is_some() {
            sheets.frame_ms = Some(ms);
        }
        let tag_now = tag.and_then(|t| sheet.durations_ms.get(t.from).copied());
        if let Some(tag_now) = tag_now {
            let mut ms = sheets.tag_ms.unwrap_or(tag_now);
            self.whole_typed("tag ms", &mut ms, 1..=SLIDER_MS.max(tag_now), TYPED_MS);
            if ms != tag_now || sheets.tag_ms.is_some() {
                sheets.tag_ms = Some(ms);
            }
        }
        if let (Some(p), Some(u)) = (layout.pivots.get(timed), layout.untrimmed.get(timed)) {
            self.show("pivot", format_args!("{}, {}", p.0 - u.0, p.1 - u.1));
        }
        if self.button("add tag", "add") {
            let last = sheet.frames.len().saturating_sub(1);
            sheets.finished = Some((id, SheetEdit::AddTag { name: free_name(sheet), from: 0, to: last }));
        }
        self.domain = domain;
        if self.idle() {
            if let Some(g) = sheets.grid.take().filter(|&g| g != now) {
                sheets.finished = Some((id, SheetEdit::Grid(g)));
            }
            if let (Some(r), Some(t)) = (sheets.repeat.take(), tag)
                && r != t.repeat as u32
            {
                sheets.finished = Some((id, SheetEdit::TagRepeat { name: t.name.clone(), repeat: r as u16 }));
            }
            if let Some(ms) = sheets.frame_ms.take().filter(|&ms| ms != now_ms) {
                sheets.finished = Some((id, SheetEdit::FrameDuration { frame: timed, ms }));
            }
            if let (Some(ms), Some(t), Some(was)) = (sheets.tag_ms.take(), tag, tag_now)
                && ms != was
            {
                sheets.finished = Some((id, SheetEdit::TagDuration { name: t.name.clone(), ms }));
            }
        }
    }
}

impl crate::engine::EngineHost<'_> {
    /// Writes the tab's finished edit, once, through the Sheet Editor's write path
    /// (`Ctx::set_sheet_grid`, `Ctx::add_tag`...): the sheet is loaded again at once, so the
    /// next frame shows the edit. A new tag is chosen; a refusal goes to the message row.
    /// Ctrl+Z first takes back the last edit of either editor (`Ctx::undo_edit`).
    pub(crate) fn apply_sheets(&mut self) {
        if std::mem::take(&mut self.panel.sheets.undo) {
            match self.ctx().undo_edit() {
                Ok(()) => self.panel.sheets.message.clear(),
                Err(e) => self.panel.sheets.message = e,
            }
        }
        let Some((id, edit)) = self.panel.sheets.finished.take() else { return };
        let added = matches!(edit, SheetEdit::AddTag { .. });
        let written = self.ctx().write_sheet_edit(id, edit);
        match written {
            Ok(()) => {
                self.panel.sheets.message.clear();
                if added {
                    let sheet = self.assets.sheet(id);
                    self.panel.sheets.choose_tag(sheet, sheet.tags.len().checked_sub(1));
                }
            }
            Err(e) => self.panel.sheets.message = e,
        }
    }
}

impl<G: Game> Engine<G> {
    fn tab_sheets(&self) -> Option<SheetId> {
        self.panel.sheets.sheet(&self.assets)
    }

    /// The sheet the Sheet Editor's tab has chosen (SPEC 18.8): the first one loaded until
    /// another is chosen in its `sheet` row. `None` before the tab was first shown, or when
    /// no sheet is loaded.
    pub fn tune_sheet(&self) -> Option<SheetId> {
        self.tab_sheets()
    }

    /// The name of the tag the tab plays; `None` when the chosen sheet has no tags (every
    /// frame plays).
    pub fn tune_sheet_tag(&self) -> Option<&str> {
        let id = self.tab_sheets()?;
        Some(self.assets.sheet(id).tags.get(self.panel.sheets.tag?)?.name.as_str())
    }

    /// The frame of the chosen sheet the tab's animation shows.
    pub fn tune_sheet_playing(&self) -> Option<usize> {
        self.panel.sheets.playing.filter(|p| Some(p.sheet) == self.tab_sheets()).map(|p| p.anim.frame as usize)
    }

    /// The frame of the chosen sheet under the cursor, as the tab drew it in the last frame.
    pub fn tune_sheet_frame(&self) -> Option<usize> {
        self.panel.sheets.under_cursor
    }

    /// Where the tab drew frame `frame` of the chosen sheet in the last frame, its cell in the
    /// image (`SheetLayout::cells`) in window pixels: for tests and tools that click frames.
    pub fn tune_sheet_cell(&self, frame: usize) -> Option<WidgetRect> {
        let id = self.tab_sheets()?;
        self.panel.sheets.cell(self.assets.sheet_layout(id)?, frame)
    }

    /// Why the tab will not write the chosen sheet, as it says in its `read-only` row: a
    /// sidecar exported by another app, an `.aseprite` file, or a sheet the game made. `None`
    /// when it may: a sidecar it wrote (`meta.app` is `voidlith`), or a bare PNG.
    pub fn tune_sheet_read_only(&self) -> Option<String> {
        ReadOnly::of_sheet(&self.assets, self.tab_sheets()?).map(|r| r.to_string())
    }

    /// The tab's latest message; empty when there is none.
    pub fn tune_sheet_message(&self) -> &str {
        &self.panel.sheets.message
    }
}
