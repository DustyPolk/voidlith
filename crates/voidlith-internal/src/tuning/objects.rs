//! The Object Editor's tab of the tuning panel (SPEC 18.7): every object of the entered level's
//! maps drawn on the debug layer as its box and class, a press in the world that picks one, a
//! drag that moves it or, by a handle at a corner of its box, resizes it, written once on
//! release through `Ctx::move_object` or `Ctx::resize_object`, a press that adds an object of
//! the class chosen in the `add` row (`Ctx::add_object`), Delete, which deletes the picked
//! one (`Ctx::delete_object`), Ctrl+Z, which undoes the last edit (`Ctx::undo_edit`), and the
//! picked object's properties, a change written once when its gesture ends through
//! `Ctx::set_property`. The tab keeps what is picked, the drag, the
//! choice and the property being changed; the edits are the API's (`crates/voidlith-internal/src/object_editor.rs`).

use super::panel::{Domain, LABEL_TEXT, MESSAGE, SHOWN, TITLE, Ui, rgb, widget_id};
use crate::color::Color;
use crate::world::tilemap::Prop;
use super::visit::Visitor;
use crate::engine::{Engine, Game};
use crate::gfx::MAX_DEBUG_BOXES;
use crate::gfx::font::FontId;
use crate::gfx::frame::Frame;
use crate::input::{Glance, Key, MouseButton};
use crate::world::World;
use crate::world::tilemap::MapObject;
use glam::{BVec2, Vec2};
use voidlith_sim::tiled::{TiledSchema, editable, object_classes};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// The keys the tab uses, withheld from the game and the recorded input while it is shown:
/// Shift drags by whole pixels, Delete deletes the picked object, Ctrl+Z undoes the last edit
/// (Ctrl also gives a slider fine steps, read through the glance). A key the tab starts to use
/// goes here.
pub(super) const KEYS: [Key; 4] = [Key::Shift, Key::Delete, Key::Ctrl, Key::Z];

/// The side of the box picking and drawing give an object with no width or height, a point
/// such as a light or a sound, in world pixels, centred on it.
const POINT: f32 = 4.0;
/// How near a press must be to the last one, in window pixels, to be at the same place, so
/// that it picks the next object under it; and how far the mouse must go from the press for a
/// drag to move the object, so that a click does not snap it to the grid.
const SAME_PLACE: f32 = 2.0;
/// Colours of the boxes: an object that can be moved, one of a map that cannot (`.tmx`).
const MOVABLE: [u8; 3] = [120, 200, 255];
const READ_ONLY: [u8; 3] = [150, 150, 160];
/// The side of a resize handle, in world pixels, centred on a corner of the picked box.
const HANDLE: f32 = 3.0;

/// An object of a level's map: the map's index in `World::tilemaps`, its serial there (so that
/// a map the game replaced is not taken for it), and the object's Tiled id.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct Pick {
    pub map: usize,
    serial: u64,
    pub id: u32,
}

/// What a drag holds the picked object by: its box, which then moves whole, or the handle at
/// one corner, true along an axis where that corner is on the far side, which resizes it with
/// the opposite corner kept.
#[derive(Copy, Clone, PartialEq)]
enum Grip {
    Box,
    Corner(BVec2),
}

/// A drag of the picked object: what it holds, where the press was in the window and in the
/// world, the object's box (top-left corner and size) then, and the box shown now, snapped
/// once the mouse has moved.
#[derive(Copy, Clone)]
struct Drag {
    pick: Pick,
    grip: Grip,
    pressed: Vec2,
    grab: Vec2,
    from: (Vec2, Vec2),
    to: (Vec2, Vec2),
    moved: bool,
}

impl Drag {
    /// A drag of the object `o`, picked as `pick`, by `grip`, pressed at `pressed` in the
    /// window and `grab` in the world.
    fn new(pick: Pick, grip: Grip, pressed: Vec2, grab: Vec2, o: &MapObject) -> Drag {
        let from = (o.pos, o.size);
        Drag { pick, grip, pressed, grab, from, to: from, moved: false }
    }
}

/// An edit the tab finished this frame, for `EngineHost::apply_panel` to write: a drag let go, an
/// add, a delete or an undo.
#[derive(Copy, Clone)]
pub(super) enum Finished {
    /// A finished drag: the object's new top-left corner.
    Move(Pick, Vec2),
    /// A finished drag of a corner: the object's new top-left corner and size.
    Resize(Pick, Vec2, Vec2),
    /// A new object of `object_classes()[class]`, its top-left corner at `at`, in the level's map `map`.
    Add { map: usize, class: usize, at: Vec2 },
    Delete(Pick),
    /// Ctrl+Z: take back the last edit.
    Undo,
}

/// A change of a property of a picked object: the object, the property's name and its value.
pub(super) struct Change {
    pick: Pick,
    name: String,
    value: Prop,
}

/// The pointer in the world this frame, by the last frame's view: the mouse, and the press
/// in the world the panel took since the last frame, in window pixels and in the world.
#[derive(Copy, Clone, Default)]
pub(crate) struct Pointer {
    pub mouse: Option<Vec2>,
    pub press: Option<(Vec2, Vec2)>,
}

/// What the tab holds between frames. Picking, dragging and drawing allocate nothing (rule R4):
/// only a refusal's message and the name of a property being changed do, once each.
#[derive(Default)]
pub(crate) struct Objects {
    picked: Option<Pick>,
    /// A press in the world, in window pixels, that the panel took and the tab has not looked at.
    pub(super) press: Option<Vec2>,
    /// Where the last press in the world was, in window pixels.
    last_press: Option<Vec2>,
    drag: Option<Drag>,
    /// The edit to write, for `EngineHost::apply_panel`.
    finished: Option<Finished>,
    /// The `add` row's choice, by its place in `object_classes()`. While a class is chosen,
    /// the next press in the world adds one.
    adding: Option<usize>,
    /// The property the rows are changing, while its gesture lasts, with the value the rows show.
    editing: Option<Change>,
    /// A finished change of a property, for `EngineHost::apply_panel` to write.
    set: Option<Change>,
    /// How many objects' boxes the debug layer had no room for in the last frame drawn.
    not_drawn: usize,
    /// The latest refusal, shown in the tab's message row; emptied by an edit that is written.
    pub(super) message: String,
    /// Cached merged Tiled schema for the picked map's folder so steady-state frames allocate
    /// nothing and never re-walk ancestor directories.
    schema: Option<(PathBuf, TiledSchema)>,
}

/// Every object of the level's maps that are loaded, with its map, and whether its map can be
/// edited in the game (a `.tmj` map).
fn level_objects(world: &World) -> impl Iterator<Item = (Pick, bool, &MapObject)> {
    world.level_maps().flat_map(|(m, t)| {
        let movable = editable(&m.path);
        let pick = |o: &MapObject| Pick { map: m.index, serial: m.serial(), id: o.id };
        t.objects.iter().map(move |o| (pick(o), movable, o))
    })
}

fn find(world: &World, pick: Pick) -> Option<(bool, &MapObject)> {
    level_objects(world).find(|(p, ..)| *p == pick).map(|(_, movable, o)| (movable, o))
}

/// The box picking and drawing use for an object at `pos` of the size `size`: its own, or
/// `POINT` wide along a side it lacks.
fn bounds(pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
    let (mut min, mut max) = (pos, pos + size);
    for a in 0..2 {
        if max[a] - min[a] < 1.0 {
            let c = (min[a] + max[a]) * 0.5;
            (min[a], max[a]) = (c - POINT * 0.5, c + POINT * 0.5);
        }
    }
    (min, max)
}

/// Where an object comes in the order picking goes through the objects under the cursor: the
/// smallest box first, then by map and id, so that equal boxes keep one order.
#[derive(Copy, Clone)]
struct Rank {
    area: f32,
    pick: Pick,
}

impl Rank {
    fn of(o: &MapObject, pick: Pick) -> Rank {
        let (min, max) = bounds(o.pos, o.size);
        let size = max - min;
        Rank { area: size.x * size.y, pick }
    }

    fn before(self, other: Rank) -> bool {
        self.area.total_cmp(&other.area).then(self.pick.map.cmp(&other.pick.map)).then(self.pick.id.cmp(&other.pick.id)).is_lt()
    }
}

/// The corners of the box at `pos` of the size `size` that have resize handles, each with
/// where it is: none for a point, which has no size to change.
fn handles(pos: Vec2, size: Vec2) -> impl Iterator<Item = (BVec2, Vec2)> {
    let corners = [BVec2::new(false, false), BVec2::new(true, false), BVec2::new(false, true), BVec2::new(true, true)];
    let sized = size.min_element() >= 1.0;
    corners.into_iter().filter(move |_| sized).map(move |c| (c, pos + Vec2::select(c, size, Vec2::ZERO)))
}

/// The box a resize gives when the corner `corner` of the box `from` is taken to `to`, the
/// opposite corner kept and each side at least one pixel.
fn resized(from: (Vec2, Vec2), corner: BVec2, to: Vec2) -> (Vec2, Vec2) {
    let (min, max) = (from.0, from.0 + from.1);
    let new_max = Vec2::select(corner, to.max(min + 1.0), max);
    let new_min = Vec2::select(corner, min, to.min(max - 1.0));
    (new_min, new_max - new_min)
}

/// The level's map whose tiles lie under `at` in the world, with its cell (0, 0) and its
/// tile size: the last such, as maps drawn later are seen over earlier ones.
fn map_at(world: &World, at: Vec2) -> Option<(usize, Vec2, Vec2)> {
    world
        .level_maps()
        .filter(|(_, t)| {
            let tile = Vec2::new(t.tile.0 as f32, t.tile.1 as f32);
            let size = Vec2::new(t.size.0 as f32, t.size.1 as f32) * tile;
            at.cmpge(t.origin).all() && at.cmplt(t.origin + size).all()
        })
        .map(|(m, t)| (m.index, m.origin, Vec2::new(t.tile.0 as f32, t.tile.1 as f32)))
        .last()
}

/// The `add` row's names: `none`, then the project's object classes. Made once.
fn add_names() -> &'static [&'static str] {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| std::iter::once("none").chain(object_classes().iter().copied()).collect())
}

/// Where a drag puts the corner that was at `raw` without snapping: on the map's tile grid from
/// its cell (0, 0) at `origin`, or with `pixel` on whole pixels.
fn snap(raw: Vec2, origin: Vec2, tile: Vec2, pixel: bool) -> Vec2 {
    if pixel || tile.min_element() < 1.0 {
        raw.round()
    } else {
        origin + ((raw - origin) / tile).round() * tile
    }
}

impl Objects {
    /// The object the tab shows picked.
    pub(super) fn picked(&self) -> Option<Pick> {
        self.picked
    }

    /// Ends a drag without writing it: the panel closed under it.
    pub(super) fn cancel(&mut self) {
        (self.press, self.drag, self.finished, self.editing, self.set) = (None, None, None, None, None);
    }

    /// This frame's picking and dragging. A press on a handle of the picked object starts a
    /// resize. Any other press picks the smallest object under it, also inside the picked one,
    /// or the one after the picked one when it is at the place of the last press; a press on no
    /// object picks none. A press on an object of a `.tmx` map picks it and says why it cannot
    /// be moved. Otherwise the press starts a drag of the object it picked, which ends when the
    /// left button is up.
    ///
    /// While a class is chosen in the `add` row, a press adds one instead, in the map under it,
    /// its corner on the corner of the tile under it, or with Shift at the pixel; the choice
    /// goes back to none. Delete deletes the picked object and Ctrl+Z undoes the last edit,
    /// except while a number is typed (`typing`), when the keys are the typing's, or a drag
    /// lasts.
    pub(super) fn step(&mut self, world: &World, pointer: Pointer, glance: &Glance, typing: bool) {
        if let Some(((_, at), class)) = pointer.press.zip(self.adding) {
            self.adding = None;
            match map_at(world, at) {
                Some((map, origin, tile)) => {
                    let at = if glance.down(Key::Shift) || tile.min_element() < 1.0 { at.floor() } else { origin + ((at - origin) / tile).floor() * tile };
                    self.finished = Some(Finished::Add { map, class, at });
                }
                None => self.message = "no map of the level is under the cursor: a new object goes into the map under it".to_string(),
            }
            return;
        }
        if glance.down(Key::Ctrl) && glance.pressed(Key::Z) && self.drag.is_none() && !typing {
            self.finished = Some(Finished::Undo);
        }
        if glance.pressed(Key::Delete) && self.drag.is_none() && !typing {
            match self.picked.and_then(|p| Some((p, find(world, p)?))) {
                Some((pick, (true, _))) => self.finished = Some(Finished::Delete(pick)),
                Some((pick, (false, _))) => self.message = read_only(world, pick),
                None => {}
            }
        }
        if let Some((window, at)) = pointer.press.filter(|&(window, at)| !self.grip_handle(world, window, at)) {
            let again = self.last_press.is_some_and(|l| l.distance(window) <= SAME_PLACE);
            self.last_press = Some(window);
            self.pick_at(world, at, again);
            self.drag = None;
            if let Some((pick, (movable, o))) = self.picked.and_then(|p| Some((p, find(world, p)?))) {
                if movable {
                    self.drag = Some(Drag::new(pick, Grip::Box, window, at, o));
                } else {
                    self.message = read_only(world, pick);
                }
            }
        }
        let Some(drag) = &mut self.drag else { return };
        let Some((level_map, map)) = world.level_maps().find(|(m, _)| m.index == drag.pick.map) else {
            self.drag = None;
            return;
        };
        drag.moved |= glance.mouse.is_some_and(|m| m.distance(drag.pressed) > SAME_PLACE);
        if let Some(mouse) = pointer.mouse.filter(|_| drag.moved) {
            let tile = Vec2::new(map.tile.0 as f32, map.tile.1 as f32);
            let (pos, size) = drag.from;
            let held = match drag.grip {
                Grip::Box => pos,
                Grip::Corner(c) => pos + Vec2::select(c, size, Vec2::ZERO),
            };
            let to = snap(held + mouse - drag.grab, level_map.origin, tile, glance.down(Key::Shift));
            drag.to = match drag.grip {
                Grip::Box => (to, size),
                Grip::Corner(c) => resized(drag.from, c, to),
            };
        }
        if !glance.down(MouseButton::Left) {
            if drag.to != drag.from {
                self.finished = Some(match drag.grip {
                    Grip::Box => Finished::Move(drag.pick, drag.to.0),
                    Grip::Corner(_) => Finished::Resize(drag.pick, drag.to.0, drag.to.1),
                });
            }
            self.drag = None;
        }
    }

    /// Starts a resize when the press at `window` in the window, `at` in the world, is on a
    /// handle of the picked object; the picked object stays picked.
    fn grip_handle(&mut self, world: &World, window: Vec2, at: Vec2) -> bool {
        let Some((pick, (true, o))) = self.picked.and_then(|p| Some((p, find(world, p)?))) else { return false };
        let Some((corner, _)) = handles(o.pos, o.size).find(|(_, h)| (at - *h).abs().max_element() <= HANDLE * 0.5) else { return false };
        self.last_press = Some(window);
        self.drag = Some(Drag::new(pick, Grip::Corner(corner), window, at, o));
        true
    }

    /// Picks the smallest object under `at` in the world, also when the press is inside the
    /// picked one; with `again`, a press at the place of the last one, the next larger one
    /// after the picked one there, round to the smallest. None when no object is under it.
    fn pick_at(&mut self, world: &World, at: Vec2, again: bool) {
        let under = |o: &MapObject| {
            let (min, max) = bounds(o.pos, o.size);
            at.cmpge(min).all() && at.cmplt(max).all()
        };
        let current = self.picked.filter(|_| again).and_then(|p| find(world, p).filter(|(_, o)| under(o)).map(|(_, o)| Rank::of(o, p)));
        let (mut first, mut next): (Option<Rank>, Option<Rank>) = (None, None);
        for (pick, _, o) in level_objects(world).filter(|(_, _, o)| under(o)) {
            let rank = Rank::of(o, pick);
            if first.is_none_or(|f| rank.before(f)) {
                first = Some(rank);
            }
            if current.is_some_and(|c| c.before(rank)) && next.is_none_or(|n| rank.before(n)) {
                next = Some(rank);
            }
        }
        self.picked = next.or(first).map(|r| r.pick);
    }

    /// The finished change of a property to write, once.
    pub(super) fn take_set(&mut self) -> Option<Change> {
        self.set.take()
    }

    /// The finished edit to write, once.
    pub(super) fn take_finished(&mut self) -> Option<Finished> {
        self.finished.take()
    }

    /// Draws every object of the level as its box and class on the debug layer, the dragged
    /// one where the drag has it, the picked one in the title's colour with a handle at each
    /// corner when it can be resized.
    ///
    /// The debug layer holds `MAX_DEBUG_BOXES` boxes: the objects past that are not drawn,
    /// and the tab's message row says how many.
    pub(super) fn draw(&mut self, frame: &mut Frame, font: FontId, world: &World) {
        self.not_drawn = 0;
        let s = frame.debug_scale() as f32;
        let label = Vec2::new(0.0, -(crate::gfx::font::SMALL_CELL.1 as f32 + 2.0) * s);
        for (pick, movable, o) in level_objects(world) {
            let (pos, size) = self.shown(pick, o);
            let (min, max) = bounds(pos, size);
            let colour = if self.picked == Some(pick) {
                TITLE
            } else if movable {
                MOVABLE
            } else {
                READ_ONLY
            };
            if !frame.debug_box(min, max, rgb(colour)) {
                self.not_drawn += 1;
                continue;
            }
            if self.picked == Some(pick) && movable {
                for (_, h) in handles(pos, size) {
                    frame.debug_box(h - HANDLE * 0.5, h + HANDLE * 0.5, rgb(colour));
                }
            }
            let text = if o.class.is_empty() { o.name.as_str() } else { o.class.as_str() };
            frame.debug_label(font, min, label, text, rgb(colour));
        }
    }

    /// The box the object `o` is shown with, its top-left corner and size: where a drag has
    /// it, else its own.
    fn shown(&self, pick: Pick, o: &MapObject) -> (Vec2, Vec2) {
        self.drag.filter(|d| d.pick == pick).map_or((o.pos, o.size), |d| d.to)
    }

    /// Ensures the cached schema matches `dir` (only resolving once when `dir` changes).
    fn ensure_schema(&mut self, dir: &Path) {
        if self.schema.as_ref().is_some_and(|(cached, _)| cached == dir) {
            return;
        }
        let resolved = TiledSchema::for_dir(dir).unwrap_or_else(|_| TiledSchema::engine().clone());
        self.schema = Some((dir.to_path_buf(), resolved));
    }
}

/// The directory of the level's map at `index`.
fn map_dir(world: &World, index: usize) -> &Path {
    world.level_maps().find(|(m, _)| m.index == index).and_then(|(m, _)| m.path.parent()).unwrap_or(Path::new(""))
}

/// The file name of the level's map at `index`, borrowed when it is UTF-8.
fn map_file(world: &World, index: usize) -> Cow<'_, str> {
    let path = world.level_maps().find(|(m, _)| m.index == index).map(|(m, _)| m.path.as_path());
    path.and_then(|p| p.file_name()).map_or(Cow::Borrowed("?"), |n| n.to_string_lossy())
}

/// Why the object `pick` of a `.tmx` map cannot be edited, for the message row.
fn read_only(world: &World, pick: Pick) -> String {
    format!("{}: a .tmx map is shown but not edited in the game; save it as .tmj in Tiled to edit it here", map_file(world, pick.map))
}

impl Ui<'_, '_> {
    /// The tab's rows: the picked object, how to use the tab, and the latest message, in a row
    /// of its own.
    pub(super) fn objects_tab(&mut self, world: &World, objects: &mut Objects) {
        let salt = self.salt;
        if world.level().is_none() {
            self.wrapped(
                "no level entered: the Object Editor edits the objects of the level the game entered (Ctx::enter_level)".split(' '),
                LABEL_TEXT,
            );
            return;
        }
        self.show("objects", format_args!("{}", level_objects(world).count()));
        let mut add = objects.adding.map_or(0, |class| class + 1);
        if self.choose("add", &mut add, add_names()) {
            objects.adding = add.checked_sub(1);
        }
        self.salt = widget_id("object.");
        match objects.picked().and_then(|p| Some((p, find(world, p)?))) {
            Some((pick, (movable, o))) => {
                let (at, size) = objects.shown(pick, o);
                self.show("class", format_args!("{}", o.class));
                self.show("name", format_args!("{}", o.name));
                self.show("id", format_args!("{}", o.id));
                self.show("x", format_args!("{}", at.x));
                self.show("y", format_args!("{}", at.y));
                self.show("size", format_args!("{} x {}", size.x, size.y));
                self.show("map", format_args!("{}{}", map_file(world, pick.map), if movable { "" } else { " (read-only)" }));
                objects.ensure_schema(map_dir(world, pick.map));
                self.properties(pick, o, movable, objects);
            }
            None => self.show("picked", format_args!("none")),
        }
        self.salt = salt;
        self.wrapped(
            "click an object to pick it; click again to pick the next under it; drag to move it on the tile grid, with shift by pixels; drag a corner of the picked object to resize it; delete deletes it; ctrl+z undoes the last edit. choose a class to add and click where it goes; a property is written when you let go of its bar or enter a number".split(' '),
            SHOWN,
        );
        if !objects.message.is_empty() || objects.not_drawn > 0 {
            self.title("message");
        }
        if !objects.message.is_empty() {
            self.wrapped(objects.message.split(' '), MESSAGE);
        }
        if objects.not_drawn > 0 {
            self.show("not drawn", format_args!("{} boxes, past the debug layer's {MAX_DEBUG_BOXES}", objects.not_drawn));
        }
    }
}

impl Ui<'_, '_> {
    /// The picked object's properties, with the project's members it leaves out: numbers,
    /// switches and colours on the panel's widgets, `kind` and `shadow` a choice of their
    /// enum's values, the rest shown only (no text field: strings and files are edited in
    /// Tiled), and all of them shown only on a map that cannot be edited. A change is kept in
    /// `Objects::editing` while its slider is held or its number typed, and handed to
    /// `Objects::set` once the gesture is over.
    fn properties(&mut self, pick: Pick, o: &MapObject, editable: bool, objects: &mut Objects) {
        if o.props.is_empty() {
            return;
        }
        self.title("properties");
        let (salt, domain) = (self.salt, self.domain);
        (self.salt, self.domain) = (widget_id("property."), Domain::Object);
        let schema: &TiledSchema = objects.schema.as_ref().map_or_else(|| TiledSchema::engine(), |(_, s)| s);
        let mut new_edit: Option<(&str, Prop)> = None;
        for (name, stored) in &o.props {
            let shown = match &objects.editing {
                Some(c) if c.pick == pick && c.name == *name => &c.value,
                _ => stored,
            };
            let changed = if editable { self.property(schema, &o.class, name, stored, shown) } else { None };
            if changed.is_none() && !editable {
                self.read_only(name, shown);
            }
            if let Some(value) = changed {
                new_edit = Some((name.as_str(), value));
            }
        }
        if let Some((name, value)) = new_edit {
            match &mut objects.editing {
                Some(c) if c.pick == pick && c.name == name => c.value = value,
                editing => *editing = Some(Change { pick, name: name.to_string(), value }),
            }
        }
        (self.salt, self.domain) = (salt, domain);
        if self.idle() && objects.editing.is_some() {
            objects.set = objects.editing.take();
        }
    }

    /// The row of a property that can be changed, which draws it: the new value when the row
    /// changed it this frame. `stored` is the object's value, `shown` the one the rows hold.
    fn property(&mut self, schema: &TiledSchema, class: &str, name: &str, stored: &Prop, shown: &Prop) -> Option<Prop> {
        let member = schema.class_member(class, name);
        match shown {
            Prop::Number(v) => {
                // A step a pixel by the stored value's size, so that it stays the same for the gesture.
                let step = match (member, stored) {
                    (Some(("int", _)), _) => 1.0,
                    (_, Prop::Number(s)) => 10f32.powf((s.abs() as f32).max(1.0).log10().floor()) * 0.1,
                    _ => 0.1,
                };
                let mut f = *v as f32;
                self.free(name, &mut f, step);
                let per = (1.0 / step).round().max(1.0);
                let f = (f * per).round() / per;
                (f != *v as f32).then_some(Prop::Number(f as f64))
            }
            Prop::Bool(b) => {
                let mut on = *b;
                self.switch(name, &mut on);
                (on != *b).then_some(Prop::Bool(on))
            }
            Prop::Color([r, g, b, a]) => {
                let mut c = Color::rgb8(*r, *g, *b);
                self.color(name, &mut c);
                let [nr, ng, nb] = c.to_rgb8();
                ([nr, ng, nb] != [*r, *g, *b]).then_some(Prop::Color([nr, ng, nb, *a]))
            }
            Prop::Text(t) => match member.and_then(|m| m.1).and_then(|e| schema.enum_values(e)) {
                Some(values) => {
                    let mut at = values.iter().position(|v| v == t).unwrap_or(0);
                    self.choose(name, &mut at, values).then(|| Prop::Text(values[at].clone()))
                }
                None => {
                    self.read_only(name, shown);
                    None
                }
            },
            _ => {
                self.read_only(name, shown);
                None
            }
        }
    }

    /// A property shown, not edited.
    fn read_only(&mut self, name: &str, value: &Prop) {
        match value {
            Prop::Bool(b) => self.show(name, format_args!("{b}")),
            Prop::Number(v) => self.show(name, format_args!("{v}")),
            Prop::Text(t) => self.show(name, format_args!("{t}")),
            Prop::Color([r, g, b, a]) => self.show(name, format_args!("#{a:02x}{r:02x}{g:02x}{b:02x}")),
            Prop::File(f) => self.show(name, format_args!("{}", f.file_name().map_or(Cow::Borrowed(""), |n| n.to_string_lossy()))),
            Prop::Object(id) => self.show(name, format_args!("object {id}")),
            Prop::Class(_) => self.show(name, format_args!("(class)")),
        }
    }
}

impl crate::engine::EngineHost<'_> {
    /// Writes the tab's edit, once: a finished drag through `Ctx::move_object` or
    /// `Ctx::resize_object`, an add through `Ctx::add_object`, which picks the new object, a
    /// delete through `Ctx::delete_object`, Ctrl+Z through `Ctx::undo_edit`, or a finished
    /// change of a property through `Ctx::set_property`. The map is loaded again at once, so the next frame shows the edit.
    pub(crate) fn apply_objects(&mut self) {
        let written = if let Some(finished) = self.panel.objects.take_finished() {
            match finished {
                Finished::Move(pick, to) => self.ctx().move_object(pick.map, pick.id, to),
                Finished::Resize(pick, min, size) => self.ctx().resize_object(pick.map, pick.id, min, size),
                Finished::Add { map, class, at } => self.ctx().add_object(map, object_classes()[class], at).map(|id| {
                    let pick = level_objects(&self.sim.world).find(|(p, ..)| p.map == map && p.id == id);
                    self.panel.objects.picked = pick.map(|(p, ..)| p);
                }),
                Finished::Delete(pick) => self.ctx().delete_object(pick.map, pick.id).map(|()| self.panel.objects.picked = None),
                Finished::Undo => self.ctx().undo_edit(),
            }
        } else if let Some(Change { pick, name, value }) = self.panel.objects.take_set() {
            self.ctx().set_property(pick.map, pick.id, &name, value)
        } else {
            return;
        };
        match written {
            Ok(()) => self.panel.objects.message.clear(),
            Err(e) => self.panel.objects.message = e,
        }
    }
}

impl<G: Game> Engine<G> {
    /// The object the Object Editor's tab has picked (SPEC 18.7): its map's index in
    /// `World::tilemaps` and its Tiled id. `None` when none is, or its map is gone.
    pub fn tune_object(&self) -> Option<(usize, u32)> {
        self.panel.objects.picked().filter(|p| find(&self.sim.world, *p).is_some()).map(|p| (p.map, p.id))
    }

    /// The Object Editor tab's latest message: why the last edit was refused, or why the
    /// picked object cannot be moved. Empty when there is none.
    pub fn tune_object_message(&self) -> &str {
        &self.panel.objects.message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_snaps_to_the_grid_from_the_maps_corner_or_to_whole_pixels_with_shift() {
        let (origin, tile) = (Vec2::new(128.0, 32.0), Vec2::new(8.0, 16.0));
        assert_eq!(
            snap(Vec2::new(141.0, 55.0), origin, tile, false),
            Vec2::new(144.0, 48.0),
            "13 of 8 rounds to two cells, 23 of 16 to one"
        );
        assert_eq!(snap(Vec2::new(139.0, 39.9), origin, tile, false), Vec2::new(136.0, 32.0));
        assert_eq!(snap(Vec2::new(141.4, 55.6), origin, tile, true), Vec2::new(141.0, 56.0), "with shift: the nearest pixel");
    }

    #[test]
    fn a_resize_keeps_the_opposite_corner_and_a_side_of_at_least_one_pixel() {
        let from = (Vec2::new(8.0, 8.0), Vec2::new(16.0, 8.0));
        assert_eq!(resized(from, BVec2::new(true, true), Vec2::new(32.0, 24.0)), (Vec2::new(8.0, 8.0), Vec2::new(24.0, 16.0)));
        assert_eq!(resized(from, BVec2::new(false, true), Vec2::new(0.0, 4.0)), (Vec2::new(0.0, 8.0), Vec2::new(24.0, 1.0)), "past the top: one pixel high");
        assert_eq!(handles(Vec2::ZERO, Vec2::new(0.0, 0.0)).count(), 0, "a point has no handles");
        assert_eq!(handles(Vec2::ZERO, Vec2::new(8.0, 0.0)).count(), 0);
        assert_eq!(handles(Vec2::ZERO, Vec2::new(8.0, 4.0)).map(|(_, at)| at).collect::<Vec<_>>(), [Vec2::ZERO, Vec2::new(8.0, 0.0), Vec2::new(0.0, 4.0), Vec2::new(8.0, 4.0)]);
    }
}
