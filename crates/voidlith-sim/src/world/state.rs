//! Self-contained state seam for [`World`]: in-session [`WorldSnapshot`] capture/restore/barriers,
//! persistent [`WorldStateSave`] capture/two-phase validation/restore, and deterministic [`World::hash_into`].
//!
//! Every transition destructures `World` exhaustively alongside `World::copy_from` so adding a new
//! field to `World` is a compile error until its snapshot, save, restore, and hashing behavior is
//! decided in one place.

use super::World;
#[cfg(feature = "save")]
use crate::level::LevelSave;
use crate::sim::StateHash;
#[cfg(feature = "save")]
use crate::solids::{MovingSolids, SolidsSave};
#[cfg(feature = "rewind")]
use crate::solids::SolidsSnapshot;
#[cfg(feature = "save")]
use crate::view::View;
#[cfg(feature = "rewind")]
use crate::world::fields::FieldsSnapshot;
#[cfg(feature = "rewind")]
use crate::world::terrain::FragmentsSnapshot;
#[cfg(feature = "save")]
use crate::world::terrain::{Terrain, TerrainSave};
#[cfg(feature = "rewind")]
use crate::world::thrown::ThrownSnapshot;
#[cfg(feature = "save")]
use crate::world::tilemap::{Tilemap, TilemapSave};
#[cfg(any(feature = "save", feature = "rewind"))]
use crate::world::waves::WaveField;
#[cfg(feature = "save")]
use crate::world::waves::WaveFieldSave;

/// In-session snapshot of a [`World`]: edit-log marks for terrain and tilemaps, copied dynamic
/// terrain state (fields, thrown pixels, fragments), Moving Solids snapshot, Wave Field, and
/// Level rewind barriers/stream mark.
#[cfg(feature = "rewind")]
#[derive(Default)]
pub struct WorldSnapshot {
    terrain: Option<u64>,
    /// The terrain's heat, moisture and charge: copied, since they change every tick.
    fields: FieldsSnapshot,
    /// The terrain's pixels in the air, thrown by blasts.
    thrown: ThrownSnapshot,
    /// What Fragment detection keeps from tick to tick: marks, cursor and blasts.
    fragments: FragmentsSnapshot,
    tilemaps: Vec<u64>,
    /// `LevelSlot::entries`: the level the world was in.
    #[cfg(feature = "tiled")]
    level_entries: u64,
    #[cfg(feature = "tiled")]
    level_streams: u64,
    #[cfg(feature = "tiled")]
    level_stream: crate::level::stream::StreamMark,
    /// The Moving Solids: records, and the mark of their pixel pools.
    solids: SolidsSnapshot,
    /// The reactive Terrain Liquid Wave Field: plain `Copy` fixed-capacity table.
    waves: WaveField,
}

#[cfg(feature = "rewind")]
clone_in_place!(WorldSnapshot {
    terrain,
    fields,
    thrown,
    fragments,
    tilemaps,
    #[cfg(feature = "tiled")]
    level_entries,
    #[cfg(feature = "tiled")]
    level_streams,
    #[cfg(feature = "tiled")]
    level_stream,
    solids,
    waves,
});

/// Self-contained persistent CPU save of a [`World`] (terrain, tilemaps, Moving Solids, Wave
/// Field, active Level metadata, and `View`).
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq)]
pub struct WorldStateSave {
    pub terrain: Option<TerrainSave>,
    pub tilemaps: Vec<TilemapSave>,
    /// `None` while the world never had a Moving Solid.
    pub solids: Option<SolidsSave>,
    /// Active Terrain Liquid Wave Field impulses.
    pub waves: WaveFieldSave,
    /// The level the world was in (`World::level`), or `None` when none was entered.
    pub level: Option<LevelSave>,
    /// The view of the world it was taken from. A save loads only into a world of the same
    /// view (`World::check_save_core`).
    pub view: View,
}

#[cfg(feature = "save")]
impl WorldStateSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<WorldStateSave>()
            + self.terrain.as_ref().map_or(0, TerrainSave::approx_bytes)
            + self.tilemaps.iter().map(TilemapSave::approx_bytes).sum::<usize>()
            + self.solids.as_ref().map_or(0, SolidsSave::approx_bytes)
            + self.waves.approx_bytes()
            + self.level.as_ref().map_or(0, LevelSave::approx_bytes)
    }
}

impl World {
    /// Allocates an in-session [`WorldSnapshot`] of this world.
    #[cfg(feature = "rewind")]
    pub fn snapshot(&self) -> WorldSnapshot {
        let mut snap = WorldSnapshot::default();
        self.save_snapshot(&mut snap);
        snap
    }

    /// Overwrites `into` with this world's in-session snapshot in-place, reusing warm allocations
    /// (rule R4).
    #[cfg(feature = "rewind")]
    pub fn save_snapshot(&self, into: &mut WorldSnapshot) {
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view: _,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        match terrain.as_ref() {
            Some(terrain) => {
                into.terrain = Some(terrain.edit_mark());
                terrain.save_fields(&mut into.fields);
                terrain.save_thrown(&mut into.thrown);
                terrain.save_fragments(&mut into.fragments);
            }
            None => {
                into.terrain = None;
                into.fields = FieldsSnapshot::default();
                into.thrown = ThrownSnapshot::default();
                into.fragments.clear();
            }
        }
        #[cfg(feature = "tiled")]
        {
            into.level_entries = level.entries;
            into.level_streams = level.streams;
            into.level_stream = level.current.as_ref().and_then(|l| l.stream.as_ref()).map_or_default(|s| s.mark());
        }
        into.tilemaps.clear();
        into.tilemaps.extend(tilemaps.iter().map(|m| m.edit_mark()));
        solids.save(&mut into.solids);
        into.waves = *waves;
    }

    /// Why this world cannot be taken back to `from`, or `None` when it can. Allocates nothing
    /// (rule R4).
    #[cfg(feature = "rewind")]
    pub fn restore_blocker(&self, from: &WorldSnapshot) -> Option<&'static str> {
        let World {
            terrain,
            tilemaps,
            solids,
            waves: _,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view: _,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        #[cfg(feature = "tiled")]
        if level.entries != from.level_entries {
            return Some("a level was entered since: its tile maps, terrain, actors and the rest of what it removed cannot be brought back");
        }
        #[cfg(feature = "tiled")]
        if level.streams != from.level_streams {
            return Some("a neighbouring map was streamed in or out since: its tiles, actors and Moving Solids cannot be brought back");
        }
        let terrain_ok = match (terrain, from.terrain) {
            (Some(terrain), Some(mark)) => terrain.can_undo_edits(mark),
            (None, None) => true,
            _ => false,
        };
        if !terrain_ok {
            return Some("the terrain cannot be taken back that far: it was created or regenerated since, or more of it changed than World::keep_edits keeps");
        }
        if tilemaps.len() != from.tilemaps.len() || tilemaps.iter().zip(&from.tilemaps).any(|(map, &mark)| !map.can_undo_edits(mark)) {
            return Some("a tile map cannot be taken back that far: it was added or reloaded since, or more of it changed than World::keep_edits keeps");
        }
        if !solids.can_restore(&from.solids) {
            return Some("the Moving Solids cannot be taken back that far: a pixel shape was added or removed since, and World::keep_edits keeps less than that, or they were loaded from a World Save since");
        }
        None
    }

    /// Whether this world can still be taken back to `from` without allocating (rule R4).
    #[cfg(feature = "rewind")]
    pub fn can_restore_snapshot(&self, from: &WorldSnapshot) -> bool {
        self.restore_blocker(from).is_none()
    }

    /// Validates rewind barriers and edit logs first so that on error nothing is mutated, then
    /// restores world state in-place from `from` and performs post-restore maintenance
    /// (`set_tile_clock`, `update_sky_line`, `begin_epoch`).
    #[cfg(feature = "rewind")]
    pub fn restore_snapshot(&mut self, from: &WorldSnapshot, tile_clock_ms: u64) -> Result<(), String> {
        if let Some(why) = self.restore_blocker(from) {
            return Err(why.into());
        }
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view: _,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        if let (Some(terrain), Some(mark)) = (terrain, from.terrain) {
            terrain.undo_edits(mark);
            terrain.restore_fields(&from.fields);
            terrain.restore_thrown(&from.thrown);
            terrain.restore_fragments(&from.fragments);
        }
        for (map, &mark) in tilemaps.iter_mut().zip(&from.tilemaps) {
            map.undo_edits(mark);
        }
        solids.restore(&from.solids);
        waves.restore(&from.waves);
        #[cfg(feature = "tiled")]
        if let Some(stream) = level.current.as_mut().and_then(|l| l.stream.as_mut()) {
            stream.restore(from.level_stream);
        }

        // Animated tiles are at the clock they were at when the snapshot was taken.
        self.set_tile_clock(tile_clock_ms);
        // The kept sky line is not in the snapshot: it follows the edits just undone.
        self.update_sky_line();
        self.begin_epoch();
        Ok(())
    }

    /// Captures a complete, self-contained pure-CPU [`WorldStateSave`].
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> WorldStateSave {
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        #[cfg(feature = "tiled")]
        let level = level.to_save(tilemaps);
        #[cfg(not(feature = "tiled"))]
        let level = None;

        WorldStateSave {
            terrain: terrain.as_ref().map(Terrain::to_save),
            tilemaps: Tilemap::save_all(tilemaps),
            solids: solids.to_save(),
            waves: waves.to_save(),
            level,
            view: *view,
        }
    }

    /// Phase 1 validation: validates all non-tilemap world save data (view, level metadata,
    /// terrain, Moving Solids, Wave Field) without mutating any live state (rule R10).
    ///
    /// Runs before a saved Level is entered so malformed saves are rejected before leaving the
    /// current level.
    #[cfg(feature = "save")]
    pub fn check_save_core(&self, save: &WorldStateSave) -> Result<(), String> {
        let World {
            terrain: _,
            tilemaps: _,
            solids: _,
            waves: _,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level: _,
            view,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        if save.view != *view {
            return Err(format!("the save was taken in a world of view {:?}, and this world's view is {:?}", save.view, view));
        }
        #[cfg(not(feature = "tiled"))]
        if save.level.is_some() {
            return Err("world save names a Tiled level, but this build was compiled without the 'tiled' feature".into());
        }
        #[cfg(feature = "tiled")]
        if let Some(level) = &save.level {
            level.check_save()?;
        }
        if let Some(terrain) = &save.terrain {
            Terrain::check_save(terrain)?;
        }
        if let Some(solids) = &save.solids {
            MovingSolids::check_save(solids)?;
        }
        WaveField::check_save(&save.waves)?;
        Ok(())
    }

    /// Phase 2 validation: validates saved tilemaps against the currently loaded tilemap slots
    /// without mutating any live state (rule R10).
    ///
    /// For saves with a Level, run after the Level is entered so its maps are mounted.
    #[cfg(feature = "save")]
    pub fn check_tilemaps(&self, save: &WorldStateSave) -> Result<(), String> {
        Tilemap::check_all(&self.tilemaps, &save.tilemaps)
    }

    /// Full two-phase validation (`check_save_core` then `check_tilemaps`) without mutating live
    /// state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(&self, save: &WorldStateSave) -> Result<(), String> {
        self.check_save_core(save)?;
        self.check_tilemaps(save)
    }

    /// Validates `save` first (`check_save`) and then atomically restores world state and rebuilds
    /// spatial caches/rewind barriers in place (rule R10). On error, live state is untouched.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &WorldStateSave, tile_clock_ms: u64) -> Result<(), String> {
        self.check_save(save)?;
        self.load_save_validated(save, tile_clock_ms);
        Ok(())
    }

    /// Applies a [`WorldStateSave`] that has already passed both [`World::check_save_core`] and
    /// [`World::check_tilemaps`], performing all required post-restore maintenance
    /// (`invalidate_spatial_caches`, `begin_epoch`, level spawn resumption, rewind barrier).
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn load_save_validated(&mut self, save: &WorldStateSave, tile_clock_ms: u64) {
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view: _,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        *terrain = save.terrain.as_ref().map(|t| Terrain::from_save(t, *edit_log));
        Tilemap::load_all(tilemaps, &save.tilemaps, tile_clock_ms);
        solids.load_save(save.solids.as_ref());
        waves.load_save(&save.waves);
        #[cfg(feature = "tiled")]
        {
            if let Some(saved_level) = &save.level {
                level.resume_save(tilemaps, saved_level);
            }
            if save.level.is_some() || level.current.is_some() {
                level.entries += 1;
            }
        }
        self.invalidate_spatial_caches();
    }

    /// Adds all deterministic world state (terrain, tilemaps including streamed-slot position
    /// hashing, streamed level focus/current, Moving Solids, and Wave Field) to `hash`.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial: _,
            sky: _,
            walk: _,
            paths: _,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view: _,
            #[cfg(feature = "tiled")]
            stream_view: _,
        } = self;

        if let Some(terrain) = terrain {
            terrain.hash_into(hash);
        }
        #[cfg(feature = "tiled")]
        let streamed = level.stream_slots;
        #[cfg(not(feature = "tiled"))]
        let streamed = 0;
        for (i, map) in tilemaps.iter().enumerate() {
            if i < streamed {
                map.hash_by_tile_place_into(hash);
            } else {
                map.hash_into(hash);
            }
        }
        #[cfg(feature = "tiled")]
        if let Some(stream) = level.current.as_ref().and_then(|l| l.stream.as_ref()) {
            hash.write_pod(&stream.focus().to_array());
            hash.write_pod(&[stream.current().map_or(u32::MAX, |c| c.slot() as u32)]);
        }
        solids.hash_into(hash);
        waves.hash_into(hash);
    }
}
