//! Pure-CPU level data types, save DTOs, and file planning (SPEC 8.8, 15.2).
//!
//! Orchestration (`Ctx::enter_level`, `enter_pending`, `respawn_reloaded`) lives in the
//! top-level `voidlith` facade crate.

#[cfg(feature = "tiled")]
pub mod stream;

#[cfg(all(feature = "tiled", feature = "sim-actors"))]
use crate::actors::ActorId;
#[cfg(feature = "tiled")]
use crate::solids::SolidId;
#[cfg(feature = "tiled")]
use crate::tiled::terrain::{self, Source, TerrainImage};
#[cfg(feature = "tiled")]
use crate::tiled::{Parsed, TiledWorld};
#[cfg(feature = "tiled")]
use crate::types::Sprite;
#[cfg(feature = "tiled")]
use crate::world::tilemap::Tilemap;
#[cfg(feature = "tiled")]
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "tiled")]
use std::path::{Path, PathBuf};
#[cfg(feature = "tiled")]
use stream::{STREAM_MARGIN, Stream, StreamId};

/// The level of a save (SPEC 8.8, 15.2): what `Engine::enter_level` is given to enter it again.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelSave {
    /// The map or `.world` file, as the game named it.
    pub path: String,
    /// The entry point it was entered at; empty when none.
    pub entry: String,
    /// Where a streamed level was looking; `None` for a level that loads whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamSave>,
    /// What each loaded map of a streamed level spawned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<LevelMapSave>,
}

/// The focus and the current map of a streamed level (SPEC 15.2). Which maps were loaded is in
/// the save's tile maps: map `i` is in slot `i`.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamSave {
    pub focus: [f32; 2],
    pub current: Option<u16>,
}

/// The actors and Moving Solids a loaded map of a streamed level spawned, each with the id of
/// the map object and the handle (index and generation).
#[cfg(feature = "save")]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelMapSave {
    pub slot: usize,
    #[serde(default)]
    pub spawned: Vec<(u32, [u32; 2])>,
    #[serde(default)]
    pub solids: Vec<(u32, [u32; 2])>,
}

#[cfg(feature = "save")]
impl LevelSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<LevelSave>()
            + self.path.len()
            + self.entry.len()
            + self.maps.len() * std::mem::size_of::<LevelMapSave>()
            + self
                .maps
                .iter()
                .map(|m| (m.spawned.len() + m.solids.len()) * std::mem::size_of::<(u32, [u32; 2])>())
                .sum::<usize>()
    }

    /// Validates a saved level's metadata without mutating any live state (rule R10).
    pub fn check_save(&self) -> Result<(), String> {
        if let Some(stream) = &self.stream
            && (!stream.focus[0].is_finite() || !stream.focus[1].is_finite())
        {
            return Err(format!("level save has non-finite stream focus {:?}", stream.focus));
        }
        Ok(())
    }
}

/// The engine layer of the first tile or object layer of a level's maps; each layer after it
/// takes the next, unless its integer property `layer` sets one (SPEC 8.8).
#[cfg(feature = "tiled")]
pub const BASE_LAYER: u8 = 10;

/// The class of an entry point in the engine's Tiled project: an object whose name a game
/// gives to `Ctx::enter_level`.
#[cfg(feature = "tiled")]
pub const ENTRY_CLASS: &str = "entry";

/// The class of an object that spawns a Moving Solid in the engine's Tiled project (SPEC 8.8).
#[cfg(feature = "tiled")]
pub const SOLID_CLASS: &str = "solid";

/// An actor that `Ctx::spawn_from_map` spawned, and the map object it came from.
#[cfg(all(feature = "tiled", feature = "sim-actors"))]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MapSpawn {
    /// Tiled's id of the object (`MapObject::id`, `Tilemap::object`).
    pub object: u32,
    pub actor: ActorId,
}

/// A Moving Solid that `Ctx::spawn_solids_from_map` spawned, and the map object it came from.
#[cfg(feature = "tiled")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MapSolid {
    /// Tiled's id of the object (`MapObject::id`, `Tilemap::object`).
    pub object: u32,
    pub solid: SolidId,
}

/// A map ready to be mounted into [`crate::world::World`] when entering a level.
#[cfg(feature = "tiled")]
pub struct MountedMap {
    pub path: PathBuf,
    pub origin: Vec2,
    pub slot: Option<usize>,
    pub tilemap: Tilemap,
}

/// Resources detached when unmounting a streamed map from [`crate::world::World`].
#[cfg(feature = "tiled")]
#[derive(Default)]
pub struct UnmountedStreamMap {
    /// Atlas sprites owned by the unloaded tilemap (must be freed on `Renderer`).
    pub sprites: Vec<Sprite>,
    /// Actors spawned from the map's `spawn` objects (host despawns non-survivors).
    #[cfg(feature = "sim-actors")]
    pub spawned: Vec<MapSpawn>,
}

/// Actors detached when clearing a level map's spawns prior to reload.
#[cfg(feature = "tiled")]
#[derive(Default)]
pub struct ClearedLevelSpawns {
    #[cfg(feature = "sim-actors")]
    pub spawned: Vec<MapSpawn>,
}

/// The level the engine is in (`World::level`): what was entered, and where its maps are.
#[cfg(feature = "tiled")]
#[derive(Debug)]
pub struct Level {
    /// The file that was entered, as the game named it: a map, or a `.world`.
    pub path: PathBuf,
    /// The name of the entry point it was entered at; empty when none was asked for.
    pub entry: String,
    /// Its maps, in the `.world` file's order; one for a map file. A streamed level holds
    /// only the maps that are loaded, in the order of their slots.
    pub maps: Vec<LevelMap>,
    /// The ledger of a level that streams its maps (`onlyShowAdjacentMaps`); `None` for one
    /// that loads whole.
    pub stream: Option<Stream>,
}

#[cfg(feature = "tiled")]
clone_in_place!(Level { path, entry, maps, stream });

/// One map of a level.
#[cfg(feature = "tiled")]
#[derive(Debug)]
pub struct LevelMap {
    pub path: PathBuf,
    /// Its index in `World::tilemaps`, which a reload keeps.
    pub index: usize,
    /// Where its cell (0, 0) lies in the world: the `.world` file's position for it, or
    /// (0, 0) for a level of one map.
    pub origin: Vec2,
    /// The actors the engine spawned from its `spawn` objects, each with its object's id.
    #[cfg(feature = "sim-actors")]
    pub spawned: Vec<MapSpawn>,
    /// The Moving Solids the engine spawned from its `solid` objects, each with its object's id.
    pub solids: Vec<MapSolid>,
    /// The map's `Tilemap::serial`: once the game unloads the map by hand, its index is
    /// empty or holds another map, which is not the level's.
    pub(crate) serial: u64,
}

#[cfg(feature = "tiled")]
clone_in_place!(LevelMap { path, index, origin, #[cfg(feature = "sim-actors")] spawned, solids, serial });

#[cfg(feature = "tiled")]
impl LevelMap {
    pub(crate) fn new(path: PathBuf, index: usize, origin: Vec2, serial: u64) -> LevelMap {
        LevelMap {
            path,
            index,
            origin,
            #[cfg(feature = "sim-actors")]
            spawned: Vec::new(),
            solids: Vec::new(),
            serial,
        }
    }

    #[doc(hidden)]
    pub fn serial(&self) -> u64 {
        self.serial
    }
}

/// The level part of `World`: the entered level and its rewind barriers.
#[cfg(feature = "tiled")]
#[derive(Default)]
pub(crate) struct LevelSlot {
    pub(crate) current: Option<Level>,
    /// How many levels were entered or left, counting entries that failed. A snapshot keeps it,
    /// and the world cannot be taken back to one that has another: leaving removed what it holds.
    pub(crate) entries: u64,
    pub(crate) streams: u64,
    pub(crate) stream_slots: usize,
}

#[cfg(feature = "tiled")]
clone_in_place!(LevelSlot { current, entries, streams, stream_slots });

#[cfg(all(feature = "tiled", feature = "save"))]
impl LevelSlot {
    /// Captures the active level's persistence metadata (path, entry, stream state, and per-map
    /// spawned actor/solid records for loaded streamed maps).
    pub(crate) fn to_save(&self, tilemaps: &[Tilemap]) -> Option<LevelSave> {
        let level = self.current.as_ref()?;
        let mut save = LevelSave {
            path: level.path.to_string_lossy().into_owned(),
            entry: level.entry.clone(),
            stream: None,
            maps: Vec::new(),
        };
        if let Some(stream) = &level.stream {
            save.stream = Some(StreamSave {
                focus: stream.focus().to_array(),
                current: stream.current().map(|c| c.slot() as u16),
            });
            save.maps = level
                .maps
                .iter()
                .filter(|m| tilemaps.get(m.index).is_some_and(|t| t.serial() == m.serial()))
                .map(|m| LevelMapSave {
                    slot: m.index,
                    #[cfg(feature = "sim-actors")]
                    spawned: m.spawned.iter().map(|s| (s.object, [s.actor.index() as u32, s.actor.generation()])).collect(),
                    #[cfg(not(feature = "sim-actors"))]
                    spawned: Vec::new(),
                    solids: m.solids.iter().map(|s| (s.object, [s.solid.index() as u32, s.solid.generation()])).collect(),
                })
                .collect();
        }
        Some(save)
    }

    /// Resumes streamed focus/current and per-map spawned actor/solid handles onto the mounted
    /// level after a `WorldSave` restore.
    pub(crate) fn resume_save(&mut self, tilemaps: &[Tilemap], save: &LevelSave) {
        let Some(level) = self.current.as_mut() else { return };
        if let (Some(stream), Some(saved_stream)) = (level.stream.as_mut(), &save.stream) {
            stream.resume(Vec2::from(saved_stream.focus), saved_stream.current);
        }
        for saved in &save.maps {
            let Some(serial) = tilemaps.get(saved.slot).map(Tilemap::serial) else { continue };
            let Some(map) = level.maps.iter_mut().find(|m| m.index == saved.slot && m.serial == serial) else {
                continue;
            };
            #[cfg(feature = "sim-actors")]
            {
                map.spawned = saved
                    .spawned
                    .iter()
                    .map(|&(object, [index, generation])| MapSpawn { object, actor: ActorId::from_parts(index, generation) })
                    .collect();
            }
            map.solids = saved
                .solids
                .iter()
                .map(|&(object, [index, generation])| MapSolid { object, solid: SolidId::from_parts(index as u16, generation) })
                .collect();
        }
    }
}

/// A level read from its files and checked, with nothing in the world changed yet: what is
/// left to do can fail only for want of room in the atlas.
#[cfg(feature = "tiled")]
#[doc(hidden)]
#[derive(Clone)]
pub struct Plan {
    pub path: PathBuf,
    pub entry: String,
    pub maps: Vec<PlannedMap>,
    /// The terrain the maps' terrain layers make, if they have a tile.
    pub terrain: Option<TerrainImage>,
    pub stream: Option<Stream>,
    pub broken: Vec<(usize, String)>,
}

#[cfg(feature = "tiled")]
#[doc(hidden)]
#[derive(Clone)]
pub struct PlannedMap {
    pub path: PathBuf,
    pub origin: Vec2,
    pub parsed: Parsed,
    pub slot: Option<usize>,
}

#[cfg(feature = "tiled")]
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct Resume {
    pub focus: Vec2,
    pub current: Option<u16>,
    pub slots: Vec<usize>,
}

/// Reads the level at `path`, a map or a `.world`, with every map it places and their
/// pictures, and checks that it has the entry point named `entry` (an empty name asks for
/// none). Touches nothing but files. An error names the file at fault.
#[cfg(feature = "tiled")]
#[doc(hidden)]
pub fn plan(path: &Path, entry: &str) -> Result<Plan, String> {
    plan_with(path, entry, None, STREAM_MARGIN)
}

#[cfg(feature = "tiled")]
#[doc(hidden)]
pub fn plan_with(path: &Path, entry: &str, resume: Option<&Resume>, margin: f32) -> Result<Plan, String> {
    let placed = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("world")) {
        let world = TiledWorld::read(path)?;
        if world.adjacent_only {
            return plan_streamed(path, entry, &world, resume, margin);
        }
        world.maps.into_iter().map(|m| (m.path, m.pos)).collect()
    } else {
        vec![(path.to_path_buf(), Vec2::ZERO)]
    };
    let mut maps = Vec::with_capacity(placed.len());
    for (file, origin) in placed {
        let parsed = crate::tiled::parse(&file)?;
        maps.push(PlannedMap { path: file, origin, parsed, slot: None });
    }
    if !entry.is_empty() {
        check_entry(path, &maps, entry)?;
    }
    let sources: Vec<Source> = maps.iter().map(|m| Source { path: &m.path, parsed: &m.parsed, origin: m.origin }).collect();
    let terrain = terrain::build(path, &sources, BASE_LAYER)?;
    Ok(Plan { path: path.to_path_buf(), entry: entry.to_string(), maps, terrain, stream: None, broken: Vec::new() })
}

#[cfg(feature = "tiled")]
fn plan_streamed(path: &Path, entry: &str, world: &TiledWorld, resume: Option<&Resume>, margin: f32) -> Result<Plan, String> {
    let (table, entries) = stream::read_table(world).map_err(|e| format!("{e}; no level is entered"))?;
    if !entry.is_empty() {
        check_stream_entry(path, &table, &entries, entry)?;
    }
    let focus = match resume {
        Some(r) => r.focus,
        None => match entries.iter().find(|e| e.name == entry) {
            Some(point) => point.feet,
            None => table[0].rect.min,
        },
    };
    let mut stream = Stream::new(table, entries, focus, margin.max(STREAM_MARGIN));
    let to_load: Vec<StreamId> = match resume {
        Some(r) => {
            stream.resume(r.focus, r.current);
            r.slots.iter().filter(|&&s| s < stream.maps().len()).map(|&s| StreamId::new(s)).collect()
        }
        None => stream.wanted(std::iter::empty()).load.to_vec(),
    };
    let mut maps = Vec::with_capacity(to_load.len());
    let mut broken = Vec::new();
    for id in to_load {
        let map = &stream.maps()[id.slot()];
        match crate::tiled::parse(&map.path) {
            Ok(parsed) => maps.push(PlannedMap { path: map.path.clone(), origin: map.origin, parsed, slot: Some(id.slot()) }),
            Err(e) if resume.is_some() || stream.current() != Some(id) => broken.push((id.slot(), e)),
            Err(e) => return Err(e),
        }
    }
    Ok(Plan { path: path.to_path_buf(), entry: entry.to_string(), maps, terrain: None, stream: Some(stream), broken })
}

#[cfg(feature = "tiled")]
fn check_stream_entry(level: &Path, table: &[stream::StreamMap], entries: &[stream::EntryPoint], entry: &str) -> Result<(), String> {
    let mut named = entries.iter().filter(|e| e.name == entry);
    match (named.next(), named.next()) {
        (Some(_), None) => Ok(()),
        (Some(first), Some(second)) => Err(format!(
            "{}: more than one entry point is named '{entry}' (in {} and {})",
            level.display(),
            table[first.map.slot()].path.display(),
            table[second.map.slot()].path.display()
        )),
        (None, _) => {
            let names: Vec<String> = entries.iter().map(|e| format!("'{}'", e.name)).collect();
            let has = if names.is_empty() { "it has none".to_string() } else { format!("it has {}", names.join(", ")) };
            Err(format!("{}: no entry point named '{entry}' ({has})", level.display()))
        }
    }
}

/// A level has an entry point's name once. With none of that name the error lists the
/// names it has; with more than one it names two of the maps they are in.
#[cfg(feature = "tiled")]
fn check_entry(level: &Path, maps: &[PlannedMap], entry: &str) -> Result<(), String> {
    let points = || maps.iter().flat_map(|m| m.parsed.objects_of_class(ENTRY_CLASS).map(move |o| (m, o)));
    let mut named = points().filter(|(_, o)| o.name == entry);
    match (named.next(), named.next()) {
        (Some(_), None) => Ok(()),
        (Some((first, _)), Some((second, _))) => {
            Err(format!("{}: more than one entry point is named '{entry}' (in {} and {})", level.display(), first.path.display(), second.path.display()))
        }
        (None, _) => {
            let names: Vec<String> = points().map(|(_, o)| format!("'{}'", o.name)).collect();
            let has = if names.is_empty() { "it has none".to_string() } else { format!("it has {}", names.join(", ")) };
            Err(format!("{}: no entry point named '{entry}' ({has})", level.display()))
        }
    }
}
