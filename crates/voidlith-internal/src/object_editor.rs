//! The Object Editor's operations (SPEC 18.7, ADR 0009): edits of the objects of the entered
//! level's maps, each written to the map's Tiled file and applied by loading the map again at
//! once. The text is edited by `voidlith_sim::tiled::edit_map`; every edit kind delegates its
//! write-through transaction and undo protocol to `Edits` (`crates/voidlith-internal/src/edits.rs`).

use crate::edits::{Target, UndoCheck};
use crate::engine::Ctx;
use crate::world::World;
use crate::world::tilemap::Prop;
use glam::Vec2;
use voidlith_sim::tiled::{MapEdit, TiledMap, edit_map, next_object_id};
use std::path::{Path, PathBuf};

impl Ctx<'_> {
    /// Moves the object with the Tiled id `id` of the level's map in `World::tilemaps` index
    /// `map` so that its top-left corner is at `to` in the world, where `MapObject::pos` has
    /// it. The map's file is read from disk, the object's position in it changed, and nothing
    /// else, and the map is loaded again at once, as a save from Tiled is, also with hot reload
    /// off: its tiles and objects change now, and in the next tick that runs `update` the
    /// actors and Moving Solids the level spawned from it are replaced and `Game::map_reloaded`
    /// is called. The player is not moved. A move to where the object already is writes
    /// nothing.
    ///
    /// Refused, with why, and with nothing changed, for a map that is not one of the level's,
    /// a map that is not a `.tmj` or `.json` file (`tiled::editable`), an id that is not in the
    /// file, and an edited text that would not load as a map; the reason is also
    /// kept for `Assets::take_errors` (rule R10).
    pub fn move_object(&mut self, map: usize, id: u32, to: Vec2) -> Result<(), String> {
        self.write_edit(map, |origin, _| MapEdit::Move { id, to: to - origin })
    }

    /// Sets the custom property `name` of the object with the Tiled id `id` of the level's map
    /// `map` to `value`, written to the map's file and loaded again at once, as `move_object`
    /// is. The type written is the one of the class member of the engine's Tiled project, of
    /// the object's own entry or of its template's; an object from a template gets the value as
    /// an override, on itself. A value equal to the one the object has, from the file, its
    /// template or the project, writes nothing.
    ///
    /// Refused, with why, and with nothing changed, as a move is, and also for an object
    /// or class value (edited in Tiled), a value of another type than the property's, and a
    /// value of `kind` or `shadow` that is not one of its enum's (`class_member`, `enum_values`).
    pub fn set_property(&mut self, map: usize, id: u32, name: &str, value: Prop) -> Result<(), String> {
        self.write_edit(map, |_, _| MapEdit::SetProperty { id, name: name.into(), value })
    }

    /// Gives the object with the Tiled id `id` of the level's map `map` the box with its
    /// top-left corner at `min` in the world and the size `size`, in pixels, written to the
    /// map's file and loaded again as `move_object` does. A tile object is stored by the new
    /// box's bottom-left corner, as Tiled stores it; an object from a template gets the
    /// size as an override where it differs from the template's. The same box writes nothing.
    ///
    /// Refused, with why and nothing changed, as `move_object` is, and for a point (a `light`
    /// or `sound` with no size) and a side shorter than one pixel.
    pub fn resize_object(&mut self, map: usize, id: u32, min: Vec2, size: Vec2) -> Result<(), String> {
        self.write_edit(map, |origin, _| MapEdit::Resize { id, min: Some(min - origin), size })
    }

    /// Adds an object of `class`, one of the object classes of the engine's Tiled project
    /// (`voidlith::tiled::object_classes`), to the level's map `map`, its top-left corner at
    /// `at` in the world: a point for a `light` or a `sound`, else one tile of the map in size,
    /// with the class's default properties. It goes into the map's first object layer, takes
    /// the map's next object id, which is raised, and is written and loaded at once, as a move
    /// is; a `spawn` or `solid` spawns its actor or Moving Solid in the next tick that runs
    /// `update`. Returns the new object's id.
    ///
    /// Refused, with why, as a move is, and also for a class that is not one of the project's
    /// and a map with no object layer.
    pub fn add_object(&mut self, map: usize, class: &str, at: Vec2) -> Result<u32, String> {
        let mut added = None;
        self.write_edit(map, |origin, before| {
            added = next_object_id(before);
            MapEdit::Add { class: class.to_string(), at: at - origin, name: None }
        })?;
        Ok(added.expect("an add changes the map and its file has a next object id"))
    }

    /// Deletes the object with the Tiled id `id` from the level's map `map`, written and loaded
    /// at once, as a move is; an actor or Moving Solid the level spawned from it goes in the
    /// next tick that runs `update`. The map's next object id stays. Refused, with why, as a
    /// move is.
    pub fn delete_object(&mut self, map: usize, id: u32) -> Result<(), String> {
        self.write_edit(map, |_, _| MapEdit::Delete { id })
    }

    fn write_edit(&mut self, map: usize, edit: impl FnOnce(Vec2, &str) -> MapEdit) -> Result<(), String> {
        self.try_write_edit(map, edit).map_err(|e| self.refuse(e))
    }

    fn try_write_edit(&mut self, map: usize, edit: impl FnOnce(Vec2, &str) -> MapEdit) -> Result<(), String> {
        let Some((path, origin)) = level_map(&self.sim.world, map) else {
            return Err(format!("map {map} is not one of the level's maps; the Object Editor edits only those"));
        };
        let edits = &mut *self.edits;
        let assets = &mut *self.assets;
        let gfx = &mut *self.gfx;
        let world = &mut self.sim.world;
        edits
            .commit_edit(
                Target::Map(map),
                path.clone(),
                true,
                |before| {
                    let before = before.expect("must_exist guarantees file text");
                    edit_map(&path, before, &edit(origin, before)).map(Some)
                },
                validate_map_text,
                || assets.reload_map(gfx, world, map),
            )
            .map(drop)
    }
}

/// Checks whether `map` is still one of the entered level's maps at `path` before undoing.
pub(crate) fn check_undo_target(world: &World, map: usize, path: &Path) -> UndoCheck {
    if level_map(world, map).map(|(p, _)| p).as_deref() != Some(path) {
        UndoCheck::Refuse(format!("{}: its map is no longer one of the level's maps; nothing is undone", path.display()))
    } else {
        UndoCheck::Ok
    }
}

/// Checks that `text` loads as a Tiled map at `path` before writing it to disk.
pub(crate) fn validate_map_text(path: &Path, text: &str) -> Result<(), String> {
    TiledMap::parse(path, text).map_err(|e| format!("{}: not written, as the map would not load: {e}", path.display()))?;
    Ok(())
}

/// The file and the origin in the world of the level's map at `map` in `World::tilemaps`,
/// while it is the one the level loaded there.
fn level_map(world: &World, map: usize) -> Option<(PathBuf, Vec2)> {
    let found = world.level_maps().find(|(m, _)| m.index == map)?.0;
    Some((found.path.clone(), found.origin))
}
