//! Deterministic CPU world state: destructible terrain, tile maps, sky line,
//! walk map, pathfinding, and spatial/raycast/glow queries (SPEC.md sections 13, 15.6).
//!
//! `World` has zero `wgpu` or graphics-device dependencies. `SimState` owns it directly
//! (reached as `ctx.world`, `engine.world`, or `sim.world`), and `Renderer` lazily
//! synchronizes its GPU mirrors (`TerrainGpu`, `SolidsGpu`, `TilemapGpus`) from `&World`
//! during rendering. The two operations that also touch the atlas or the particles live on
//! `Renderer` under their own names: `Renderer::unload_tilemap` (frees the map's tile
//! sprites) and `Renderer::show_material_effects` (sparks, arcs and blast fluid).
//! The world also records the level it holds (`World::level`); entering one is the engine's
//! work (`Ctx::enter_level`, `crates/voidlith-internal/src/level.rs`).

pub mod contact;
pub mod current;
pub mod events;
pub mod fields;
pub mod glow;
pub mod growth;
/// Data-driven Tiled levels, level transitions, and level save DTOs.
#[cfg(any(feature = "tiled", feature = "save"))]
pub mod level {
    pub use crate::level::*;
}
pub mod materials;
pub mod paths;
#[doc(hidden)]
pub mod pixel_grid;
pub mod sky;
/// Deterministic whole-pixel Moving Solids (platforms, lifts, crushers).
pub mod solids {
    pub use crate::solids::*;
}
mod state;
pub mod terrain;
pub mod thrown;
pub mod tile_mask;
pub mod tilemap;
pub mod walk;
pub mod waves;

#[cfg(feature = "tiled")]
pub use crate::level::{Level, LevelMap, MapSolid, SOLID_CLASS};
#[cfg(all(feature = "tiled", feature = "sim-actors"))]
pub use crate::level::MapSpawn;
pub use crate::solids::{MovingSolid, SolidId};
pub use crate::world_step::{WorldParts, WorldTick, step_world};
#[cfg(feature = "save")]
pub use state::WorldStateSave;
#[cfg(feature = "rewind")]
pub use state::WorldSnapshot;
pub use terrain::Terrain;
pub use tilemap::{Tilemap, tile_clock_ms};
pub use waves::{WaveField, WaveImpulse};

use std::cell::{Cell, Ref, RefCell};

#[cfg(feature = "sim-actors")]
use crate::actors::{Actors, SplashKind};
use crate::bubbles::Bubbles;
use crate::color::Color;
#[cfg(feature = "tiled")]
use crate::level::stream::{Stream, StreamId, StreamMap};
#[cfg(feature = "tiled")]
use crate::level::{BASE_LAYER, ClearedLevelSpawns, ENTRY_CLASS, LevelSlot, MountedMap, UnmountedStreamMap};
#[cfg(all(feature = "tiled", feature = "save"))]
use crate::level::LevelSave;
#[cfg(feature = "tiled")]
use crate::tiled::terrain::TerrainImage;
use crate::sim_state::ActorsSlot;
use crate::solids::{MAX_MOVING_SOLIDS, MovingSolids, ONE, SolidPixel};
use crate::types::{Light, Sprite};
use crate::view::View;
use crate::world::thrown::{Blast, MAX_BLASTS};
use crate::world::waves::{DEFAULT_WAVE_SPEED, DEFAULT_WAVE_WAVELENGTH};
use glam::{IVec2, UVec2, Vec2};
use glow::Glow;
use paths::{PathStore, Paths};
use sky::{Eave, SkyLine};
use tilemap::{LayerDesc, MapObject, TileAnimation};
use walk::{WalkKind, WalkMap};

thread_local! {
    static PROBES: Cell<u64> = const { Cell::new(0) };
}

#[doc(hidden)]
pub fn probes() -> u64 {
    PROBES.with(Cell::get)
}

fn probed(points: u32) {
    PROBES.with(|p| p.set(p.get() + u64::from(points)));
}

/// `x.floor()` as a whole number, without the library call `f32::floor` is on the baseline
/// x86-64 target. The same for every `f32`: one past the range of `i32` saturates, as `as`
/// does, and NaN is 0.
#[doc(hidden)]
pub fn floor(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x { i.saturating_sub(1) } else { i }
}

/// Deterministic CPU world geometry and spatial caches.
#[derive(Default, Clone)]
pub struct World {
    /// Destructible terrain, if created. Setting it to `None` removes it, and taking it out
    /// and putting it back later works too.
    pub terrain: Option<Terrain>,
    /// Tile maps. Unloaded slots remain in the list as empty maps (`!is_loaded()`) so that
    /// every other map keeps its index; the next `add_tilemap` reuses the first free slot.
    pub tilemaps: Vec<Tilemap>,
    /// The Moving Solids (SPEC 15.3): platforms, lifts and crushers. Empty by default, and
    /// then it holds no memory and costs a query or a tick one test.
    pub solids: MovingSolids,
    /// Reactive Wave Field layered over Terrain Liquids (ADR-0007).
    pub waves: WaveField,
    /// The last `Tilemap::serial` handed out.
    map_serial: u64,
    /// The sky line, once kept (`enable_sky_line`).
    sky: Option<SkyLine>,
    /// The walk map, once enabled (`enable_walk_map`).
    walk: Option<RefCell<WalkMap>>,
    /// The memory of paths and flow fields over the walk map (`paths`).
    paths: PathStore,
    /// How many terrain and tile edits are kept for undoing (`keep_edits`).
    edit_log: usize,
    /// Which world this is (`epoch`). In no snapshot, save or hash: it says nothing of what
    /// the world holds.
    epoch: u64,
    /// The level the world holds, and the one asked for (`Ctx::enter_level`, SPEC 8.8).
    #[cfg(feature = "tiled")]
    level: LevelSlot,
    /// How the world is looked at (`World::in_view`). Nothing sets it afterwards. In no
    /// snapshot or hash: it is a setting of the game, as its tick rate is.
    view: View,
    #[cfg(feature = "tiled")]
    stream_view: f32,
}

/// The world without its Moving Solids: terrain and tile maps. What a Moving Solid is
/// blocked by besides other solids, borrowed apart from `World::solids` so that the solids'
/// step reads the one while it writes the other.
#[doc(hidden)]
pub struct Ground<'a> {
    pub terrain: Option<&'a Terrain>,
    pub tilemaps: &'a [Tilemap],
    pub view: View,
}

impl Ground<'_> {
    pub fn solid_box(&self, min: Vec2, max: Vec2) -> bool {
        self.terrain.is_some_and(|t| t.overlaps(min, max)) || self.tilemaps.iter().any(|m| m.overlaps(min, max))
    }

    /// Does the ground in this box stand in the way of something that walks? In a side
    /// view, whatever is solid (`solid_box`). Seen from above, the same but for what lies
    /// on the floor (lying snow), which a walker goes through.
    pub fn blocks_walker(&self, min: Vec2, max: Vec2) -> bool {
        match self.view {
            View::Side => self.solid_box(min, max),
            View::TopDown => self.terrain.is_some_and(|t| t.blocks_from_above(min, max)) || self.tilemaps.iter().any(|m| m.overlaps(min, max)),
        }
    }

    #[inline]
    pub fn solid_point(&self, p: Vec2) -> bool {
        self.terrain.is_some_and(|t| t.solid(p)) || self.tilemaps.iter().any(|m| m.solid(p))
    }

    /// Does the ground stop a falling Fragment from taking the whole world pixels of this
    /// box? What stops any Moving Solid does, and so does the end of the terrain: a Fragment
    /// never leaves the terrain it broke from, so that all of it can go back in. With no
    /// terrain everything stops it. Liquid does not: a Fragment sinks through it
    /// (`fragment_drag`), so that what it comes to rest on is always something that holds.
    ///
    /// The terrain is asked about the pixels `Terrain::stamp` would write the box to. Where
    /// the terrain's origin is not whole those are not all the pixels the box overlaps, and
    /// a Fragment stopped by the others would land a pixel short of what it fell on.
    pub fn stops_fragment(&self, min: Vec2, max: Vec2) -> bool {
        let Some(terrain) = self.terrain else { return true };
        let (lo, hi) = terrain.stamped_box(min, max);
        !terrain.contains_box(min, max) || terrain.overlaps(lo, hi) || self.tilemaps.iter().any(|m| m.overlaps(min, max))
    }

    /// What each step adds to the downward speed of a falling Fragment, in 1/65536 pixel:
    /// `FragmentSettings::gravity` of the terrain, or its default with no terrain or with
    /// Fragment detection off.
    pub fn fragment_gravity(&self) -> i32 {
        let settings = self.terrain.and_then(Terrain::fragments).unwrap_or_default();
        (settings.gravity * ONE as f32).round() as i32
    }

    /// The share of its speed a Fragment loses in a step to the liquid it is in, in
    /// 1/65536: `Terrain::fragment_drag` of its pixels, `cells` in its box at `pos`.
    pub fn fragment_drag(&self, pos: IVec2, cells: impl Iterator<Item = (u32, u32)>) -> i32 {
        self.terrain.map_or(0, |terrain| terrain.fragment_drag(pos, cells))
    }
}

impl World {
    /// Creates an empty world with no terrain, no tile maps, and all optional caches off.
    pub fn new() -> World {
        World::default()
    }

    /// An empty world looked at this way: `World::new` is `World::in_view(View::Side)`. The
    /// only way to choose a view, since nothing changes it later. A game chooses with
    /// `Config::view` and the engine makes its world with this.
    pub fn in_view(view: View) -> World {
        World { view, ..World::default() }
    }

    /// How this world is looked at.
    pub fn view(&self) -> View {
        self.view
    }

    /// Creates a destructible terrain of `w` by `h` pixels whose top-left sits at `origin`,
    /// drawn on engine layer `layer`, replacing any previous terrain.
    pub fn create_terrain(&mut self, w: u32, h: u32, origin: Vec2, layer: u8) -> &mut Terrain {
        let mut terrain = Terrain::new(w, h, origin, layer);
        terrain.keep_edits(self.edit_log);
        terrain.set_view(self.view);
        self.terrain.insert(terrain)
    }

    /// Makes this world the same as `from` in everything that decides how a world moves on
    /// and what it shows, in the memory this world already has: a world that was a copy of
    /// `from` before allocates nothing for the next (rule R4). Foresight's film is run on
    /// such a copy, in the view of `from`. Two things are left out. The history of edits (`keep_edits`): this world
    /// keeps the history it has, none in a new world, so that copying a world with rewind
    /// on does not copy its logs, and moving the copy fills none. And the epoch
    /// (`World::epoch`): the copy is a world of its own.
    #[cfg(feature = "foresight")]
    #[doc(hidden)]
    pub fn copy_from(&mut self, from: &World) {
        let World {
            terrain,
            tilemaps,
            solids,
            waves,
            map_serial,
            sky,
            walk,
            paths,
            edit_log: _,
            epoch: _,
            #[cfg(feature = "tiled")]
            level,
            view,
            #[cfg(feature = "tiled")]
            stream_view,
        } = from;
        match (&mut self.terrain, terrain) {
            (Some(to), Some(from)) => to.copy_from(from),
            (to, Some(from)) => {
                // Made as a new terrain is, so that its lists have the room the live one's have.
                let (w, h) = from.size();
                let mut terrain = Terrain::new(w, h, from.origin, from.layer);
                terrain.copy_from(from);
                *to = Some(terrain);
            }
            (to, None) => *to = None,
        }
        self.tilemaps.truncate(tilemaps.len());
        for (index, from) in tilemaps.iter().enumerate() {
            if index == self.tilemaps.len() {
                self.tilemaps.push(Tilemap::unloaded(from.origin, from.tile));
            }
            self.tilemaps[index].copy_from(from);
        }
        self.solids.copy_from(solids);
        self.waves = *waves;
        self.map_serial = *map_serial;
        self.sky.clone_from(sky);
        self.walk.clone_from(walk);
        self.paths.clone_from(paths);
        #[cfg(feature = "tiled")]
        self.level.clone_from(level);
        self.view = *view;
        #[cfg(feature = "tiled")]
        {
            self.stream_view = *stream_view;
        }
    }

    /// Makes edits to the destructible terrain and to tile maps undoable, which a rewind
    /// needs (`Engine::restore`): the last `entries` changed terrain pixels and the last
    /// `entries` changed tiles of each map are remembered. Applies to existing terrain and
    /// tile maps as well as those created later. It also covers pixel-shaped Moving Solids: the
    /// adding and the removal of one is kept, at 12 bytes of shape for each entry. 0, the default,
    /// keeps nothing and costs nothing. Turning it on forgets what was remembered before.
    pub fn keep_edits(&mut self, entries: usize) {
        self.edit_log = entries;
        self.solids.keep_edits(entries);
        if let Some(terrain) = &mut self.terrain {
            terrain.keep_edits(entries);
        }
        for map in &mut self.tilemaps {
            map.keep_edits(entries);
        }
    }

    /// Adds a tile map built from layers of `encode_cell` values. Returns its index in
    /// `tilemaps`: the first index a map was unloaded from, or a new one at the end.
    pub fn add_tilemap(&mut self, origin: Vec2, size: (u32, u32), tile: (u32, u32), layers: Vec<LayerDesc>, objects: Vec<MapObject>) -> usize {
        self.place_tilemap(None, Tilemap::new(origin, size, tile, layers, objects))
    }

    /// Inserts a pre-built standalone [`Tilemap`] into the first free non-streamed slot.
    #[doc(hidden)]
    pub fn insert_tilemap(&mut self, map: Tilemap) -> usize {
        self.place_tilemap(None, map)
    }

    fn place_tilemap(&mut self, slot: Option<usize>, mut map: Tilemap) -> usize {
        map.keep_edits(self.edit_log);
        self.map_serial += 1;
        map.serial = self.map_serial;
        #[cfg(feature = "tiled")]
        let held = self.level.stream_slots;
        #[cfg(not(feature = "tiled"))]
        let held = 0;
        let free = match slot {
            Some(slot) => Some(slot).filter(|&s| self.tilemaps.get(s).is_some_and(|m| !m.is_loaded())),
            None => self.tilemaps.iter().skip(held).position(|m| !m.is_loaded()).map(|p| p + held),
        };
        match free {
            Some(index) => {
                // A rewind mark from before cannot take the new map back to the old one.
                map.inherit_log(&mut self.tilemaps[index]);
                map.keep_edits(self.edit_log);
                self.tilemaps[index] = map;
                index
            }
            None => {
                self.tilemaps.push(map);
                self.tilemaps.len() - 1
            }
        }
    }

    /// The level the engine is in (SPEC 8.8): the last one entered with `Ctx::enter_level`.
    /// `None` before any, and after one whose tiles did not fit in the atlas.
    #[cfg(feature = "tiled")]
    pub fn level(&self) -> Option<&Level> {
        self.level.current.as_ref()
    }

    /// The level's maps that are loaded, each with its tilemap: those whose index in
    /// `tilemaps` still holds the map the level loaded there (`LevelMap::serial`).
    #[cfg(feature = "tiled")]
    #[doc(hidden)]
    pub fn level_maps(&self) -> impl Iterator<Item = (&crate::level::LevelMap, &Tilemap)> {
        let maps = self.level().into_iter().flat_map(|l| l.maps.iter());
        maps.filter_map(|m| self.tilemaps.get(m.index).filter(|t| t.serial() == m.serial()).map(|t| (m, t)))
    }

    /// The top-left and bottom-right corners of the rectangle that holds every map of the
    /// level the engine is in: what a camera stays inside. `None` with no level. A streamed
    /// level's is the whole world's, whichever of its maps are loaded.
    #[cfg(feature = "tiled")]
    pub fn level_bounds(&self) -> Option<(Vec2, Vec2)> {
        if let Some(bounds) = self.level_stream().and_then(|s| s.bounds()) {
            return Some((bounds.min, bounds.max));
        }
        let corners = |m: &Tilemap| (m.origin, m.origin + Vec2::new((m.size.0 * m.tile.0) as f32, (m.size.1 * m.tile.1) as f32));
        self.level_tilemaps().map(corners).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Where the entry point named `name` of the level the engine is in puts an actor's
    /// feet (`MapObject::feet`): the first object of the class `entry` with that name, over
    /// the level's maps in order.
    #[cfg(feature = "tiled")]
    pub fn entry_point(&self, name: &str) -> Option<Vec2> {
        let loaded = self.level_tilemaps().flat_map(|m| m.objects_of_class(ENTRY_CLASS)).find(|o| o.name == name).map(MapObject::feet);
        loaded.or_else(|| self.level_stream()?.entry(name).map(|e| e.feet))
    }

    #[cfg(feature = "tiled")]
    #[doc(hidden)]
    pub fn stream_margin(&self) -> f32 {
        self.stream_view.max(crate::level::stream::STREAM_MARGIN)
    }

    #[cfg(feature = "tiled")]
    #[doc(hidden)]
    pub fn set_stream_view(&mut self, half_diagonal: f32) {
        self.stream_view = half_diagonal;
    }

    /// The ledger of the level the engine is in, if its maps are streamed.
    #[cfg(feature = "tiled")]
    pub fn level_stream(&self) -> Option<&crate::level::stream::Stream> {
        self.level.current.as_ref()?.stream.as_ref()
    }

    /// Where a streamed level loads its maps around (SPEC 8.8): call it each tick from
    /// `Game::update` with the hero's position, and the maps that touch the one that holds
    /// it, and those within a screen of it, are loaded at the end of the tick. A level that loads whole ignores it. The focus
    /// starts at the level's entry point.
    #[cfg(feature = "tiled")]
    pub fn set_level_focus(&mut self, pos: Vec2) {
        if let Some(stream) = self.level.current.as_mut().and_then(|l| l.stream.as_mut()) {
            stream.set_focus(pos);
        }
    }

    #[cfg(feature = "tiled")]
    pub fn stream_decision(&mut self) -> Option<crate::level::stream::Decision<'_>> {
        let World { level, tilemaps, .. } = self;
        let crate::level::Level { maps, stream, .. } = level.current.as_mut()?;
        let loaded = maps.iter().filter(|m| tilemaps.get(m.index).is_some_and(|t| t.serial() == m.serial())).map(|m| StreamId::new(m.index));
        Some(stream.as_mut()?.wanted(loaded))
    }

    /// Atomically enters a level on the CPU side: advances the entry rewind barrier, reserves
    /// stream slots when `stream` is `Some`, mounts `maps` into `tilemaps` and sorted
    /// `Level::maps` with matching `serial`s, creates `terrain` if present, walls in any
    /// initially `broken_slots` without adding a separate stream barrier, and rebuilds spatial
    /// caches (`SkyLine`, `WalkMap`, `PathStore`, `epoch`).
    ///
    /// Returns the tilemap slot index for each map in `maps`, in input order.
    #[cfg(feature = "tiled")]
    pub fn begin_level(
        &mut self,
        path: std::path::PathBuf,
        entry: String,
        stream: Option<Stream>,
        terrain: Option<&TerrainImage>,
        broken_slots: &[StreamId],
        maps: Vec<MountedMap>,
    ) -> Vec<usize> {
        self.level.entries += 1;
        let stream_slots = stream.as_ref().map_or(0, |s| s.maps().len());
        if stream_slots > 0 {
            while self.tilemaps.len() < stream_slots {
                self.tilemaps.push(Tilemap::unloaded(Vec2::ZERO, (1, 1)));
            }
        }
        self.level.stream_slots = stream_slots;

        let mut mounted_indices = Vec::with_capacity(maps.len());
        let mut level_maps = Vec::with_capacity(stream_slots.max(maps.len()));
        for MountedMap { path, origin, slot, tilemap } in maps {
            let index = self.place_tilemap(slot, tilemap);
            let serial = self.tilemaps[index].serial();
            mounted_indices.push(index);
            level_maps.push(LevelMap::new(path, index, origin, serial));
        }
        level_maps.sort_by_key(|m| m.index);
        if stream_slots > 0 {
            level_maps.reserve_exact(stream_slots.saturating_sub(level_maps.len()));
        }

        if let Some(image) = terrain {
            self.create_terrain(image.size.0, image.size.1, image.origin, image.layer).generate_materials(|x, y| image.pixel(x, y));
        }

        self.level.current = Some(Level { path, entry, maps: level_maps, stream });
        for &slot in broken_slots {
            self.wall_in_slot_inner(slot, false);
        }
        self.invalidate_spatial_caches();
        mounted_indices
    }

    /// Atomically mounts a streamed map into its reserved slot `id`, keeps `Level::maps` sorted
    /// by slot without duplicates, and advances the stream rewind barrier.
    #[cfg(feature = "tiled")]
    pub fn mount_stream_map(&mut self, id: StreamId, tilemap: Tilemap) -> Option<(usize, u64)> {
        let StreamMap { path, origin, .. } = self.level_stream()?.maps().get(id.slot())?.clone();
        let index = self.place_tilemap(Some(id.slot()), tilemap);
        let serial = self.tilemaps[index].serial();
        self.upsert_level_map(LevelMap::new(path, index, origin, serial));
        self.level.streams += 1;
        Some((index, serial))
    }

    /// Atomically mounts an invisible solid wall tilemap covering stream slot `id`'s rectangle
    /// when a streamed map fails to load, updates `Level::maps` in sorted order, and advances
    /// the stream rewind barrier.
    #[cfg(feature = "tiled")]
    pub fn wall_in_stream_slot(&mut self, id: StreamId) -> Option<usize> {
        self.wall_in_slot_inner(id, true)
    }

    #[cfg(feature = "tiled")]
    fn wall_in_slot_inner(&mut self, id: StreamId, record_event: bool) -> Option<usize> {
        let StreamMap { path, origin, rect } = self.level_stream()?.maps().get(id.slot())?.clone();
        let layer = LayerDesc {
            name: "wall".into(),
            layer: BASE_LAYER,
            cells: vec![tilemap::encode_cell(Some(Sprite(0)), 0, true)],
            visible: false,
            ..Default::default()
        };
        let size = rect.size();
        let tilemap = Tilemap::new(rect.min, (1, 1), (size.x.max(1.0) as u32, size.y.max(1.0) as u32), vec![layer], Vec::new());
        let index = self.place_tilemap(Some(id.slot()), tilemap);
        let serial = self.tilemaps[index].serial();
        self.upsert_level_map(LevelMap::new(path, index, origin, serial));
        if record_event {
            self.level.streams += 1;
        }
        Some(index)
    }

    /// Atomically unmounts stream slot `id`: removes its spawned Moving Solids from `solids`,
    /// removes its `LevelMap` entry, unloads its tilemap slot, and advances the stream rewind
    /// barrier. Returns the detached atlas sprites and spawned actor records.
    #[cfg(feature = "tiled")]
    #[must_use = "the returned sprites must be freed on Renderer and non-surviving actors despawned"]
    pub fn unmount_stream_map(&mut self, id: StreamId) -> UnmountedStreamMap {
        let slot = id.slot();
        let mut out = UnmountedStreamMap::default();
        if let Some(level) = self.level.current.as_mut()
            && let Some(at) = level.maps.iter().position(|m| m.index == slot)
        {
            let map = level.maps.remove(at);
            if self.tilemaps.get(slot).is_some_and(|t| t.serial() == map.serial) {
                for made in map.solids {
                    self.solids.remove(made.solid);
                }
                #[cfg(feature = "sim-actors")]
                {
                    out.spawned = map.spawned;
                }
            }
        }
        out.sprites = self.unload_tilemap(slot).unwrap_or_default();
        self.level.streams += 1;
        out
    }

    /// Rebuilds spatial caches (`SkyLine`, `WalkMap`, `PathStore`) and advances the world epoch
    /// after a batch of stream mounts, wall-ins, or unmounts.
    #[cfg(feature = "tiled")]
    pub fn finish_stream_tick(&mut self) {
        self.invalidate_spatial_caches();
    }

    /// Records the actors and Moving Solids spawned for live level map `index`. Returns `false`
    /// if `index` is no longer a live map of the entered level (for example, manually unloaded).
    #[cfg(feature = "tiled")]
    pub fn set_level_map_spawns(
        &mut self,
        index: usize,
        #[cfg(feature = "sim-actors")] spawned: Vec<MapSpawn>,
        solids: Vec<MapSolid>,
    ) -> bool {
        let Some(serial) = self.tilemaps.get(index).map(Tilemap::serial) else { return false };
        let Some(map) = self.level.current.as_mut().and_then(|l| l.maps.iter_mut().find(|m| m.index == index && m.serial == serial)) else {
            return false;
        };
        #[cfg(feature = "sim-actors")]
        {
            map.spawned = spawned;
        }
        map.solids = solids;
        true
    }

    /// Removes the Moving Solids spawned by live level map `index`, clears its spawn records,
    /// and returns its spawned actors for non-survivor despawn. Returns `None` if `index` is not
    /// a live map of the entered level.
    #[cfg(feature = "tiled")]
    pub fn take_level_map_spawns(&mut self, index: usize) -> Option<ClearedLevelSpawns> {
        let serial = self.tilemaps.get(index)?.serial();
        let map = self.level.current.as_mut()?.maps.iter_mut().find(|m| m.index == index && m.serial == serial)?;
        let solids = std::mem::take(&mut map.solids);
        #[cfg(feature = "sim-actors")]
        let spawned = std::mem::take(&mut map.spawned);
        for made in solids {
            self.solids.remove(made.solid);
        }
        Some(ClearedLevelSpawns {
            #[cfg(feature = "sim-actors")]
            spawned,
        })
    }

    /// Resumes saved streamed focus/current and per-map spawned actor/solid records onto the
    /// currently mounted level maps whose serials match.
    #[cfg(all(feature = "tiled", feature = "save"))]
    pub fn resume_level_spawns(&mut self, save: &LevelSave) {
        self.level.resume_save(&self.tilemaps, save);
    }

    #[cfg(feature = "tiled")]
    fn upsert_level_map(&mut self, map: LevelMap) {
        if let Some(level) = self.level.current.as_mut() {
            let at = level.maps.partition_point(|m| m.index < map.index);
            if level.maps.get(at).is_some_and(|m| m.index == map.index) {
                level.maps[at] = map;
            } else {
                level.maps.insert(at, map);
            }
        }
    }

    /// The tile maps of the level the engine is in, in its order, but for those the game
    /// has unloaded by hand since.
    #[cfg(feature = "tiled")]
    fn level_tilemaps(&self) -> impl Iterator<Item = &Tilemap> {
        let maps = self.level().into_iter().flat_map(|l| &l.maps);
        maps.filter_map(|m| self.tilemaps.get(m.index).filter(|t| t.serial == m.serial))
    }

    /// Takes tile map `index` away: its layers stop colliding, and its index stays in
    /// `tilemaps` as an empty map whose `is_loaded` is false so every other map keeps its
    /// index; the next `add_tilemap` reuses it. Returns the atlas sprites the Tiled loader
    /// made for the map's tiles and pictures (empty for a map built by hand), which only the
    /// atlas can free: a game with a `Renderer` calls `Renderer::unload_tilemap`, which frees them.
    /// Returns `None`, changing nothing, for an index that holds no map.
    #[must_use = "the returned tile sprites stay in the atlas until freed; with a Renderer, call Renderer::unload_tilemap"]
    pub fn unload_tilemap(&mut self, index: usize) -> Option<Vec<Sprite>> {
        let old = self.tilemaps.get_mut(index).filter(|m| m.is_loaded())?;
        let mut tiles = std::mem::take(&mut old.tiles);
        tiles.append(&mut old.pictures);
        let mut empty = Tilemap::unloaded(old.origin, old.tile);
        empty.inherit_log(old);
        self.tilemaps[index] = empty;
        Some(tiles)
    }

    /// Replaces a tile map in place, keeping its index. A layer that keeps its name keeps
    /// its `visible` flag if the game changed it; otherwise it takes the new description's.
    pub fn replace_tilemap(&mut self, index: usize, origin: Vec2, size: (u32, u32), tile: (u32, u32), layers: Vec<LayerDesc>, objects: Vec<MapObject>) {
        let mut map = Tilemap::new(origin, size, tile, layers, objects);
        for l in &mut map.layers {
            if let Some(old) = self.tilemaps[index].layers.iter().find(|o| o.name == l.name && o.visible != o.desc_visible) {
                l.visible = old.visible;
            }
        }
        map.inherit_log(&mut self.tilemaps[index]);
        map.serial = self.tilemaps[index].serial;
        if map.serial == 0 {
            self.map_serial += 1;
            map.serial = self.map_serial;
        }
        map.set_tiles(std::mem::take(&mut self.tilemaps[index].tiles));
        map.pictures = std::mem::take(&mut self.tilemaps[index].pictures);
        self.tilemaps[index] = map;
    }

    /// Gives tile map `index` its animated tiles (SPEC 8.8), replacing any it had.
    pub fn animate_tiles(&mut self, index: usize, anims: &[TileAnimation]) {
        self.tilemaps[index].set_animations(anims);
    }

    /// Sets the time, in ms, that collision with animated tiles sees.
    pub fn set_tile_clock(&mut self, ms: u64) {
        for m in &mut self.tilemaps {
            m.set_anim_clock(ms);
        }
    }

    /// The time, in ms, that the world's animated tiles are solid by: the one `set_tile_clock`
    /// gave every tile map. `None` with no tile map.
    pub fn tile_clock(&self) -> Option<u64> {
        self.tilemaps.first().map(Tilemap::anim_clock)
    }

    /// Sets the clock collision with animated tiles sees from a tick of the world's clock
    /// (`Time::world_ticks`, through `tile_clock_ms`). The engine calls it in every tick that
    /// moves the world; the renderer shows their frames by the same clock between ticks
    /// (`Time::tile_clock_ms`).
    pub fn set_tile_clock_ticks(&mut self, world_tick: u64, tick_rate: u32) {
        self.set_tile_clock(tile_clock_ms(world_tick, tick_rate));
    }

    fn ground(&self) -> Ground<'_> {
        Ground { terrain: self.terrain.as_ref(), tilemaps: &self.tilemaps, view: self.view }
    }

    /// Does this box stand in the way of something that walks: an actor, or an actor a
    /// Moving Solid pushes? In a side view it is `solid_box`. In a world seen from above,
    /// lying snow does not: a walker crosses it as it crosses a liquid. The walk map leaves
    /// lying snow out in the same way (`Terrain::walk_box_flags`). Light, sound, particles
    /// and the Moving Solids themselves still ask `solid_box`.
    pub fn blocks_walker(&self, min: Vec2, max: Vec2) -> bool {
        self.ground().blocks_walker(min, max) || self.solids.overlaps(min, max)
    }

    /// Does a world-space box overlap solid terrain, a solid tile, a tile object's box or a
    /// Moving Solid?
    pub fn solid_box(&self, min: Vec2, max: Vec2) -> bool {
        self.ground().solid_box(min, max) || self.solids.overlaps(min, max)
    }

    /// Is the world position inside solid terrain, a solid tile, a tile object's box or a
    /// Moving Solid? The line queries below look at this, so they see Moving Solids too.
    #[inline]
    pub fn solid_point(&self, p: Vec2) -> bool {
        self.ground().solid_point(p) || self.solids.solid(p)
    }

    /// Moves the Moving Solids one tick (SPEC 15.3): each takes its velocity a whole pixel at
    /// a time, carries the actors standing on it, pushes those in its way, and reports a
    /// Crush for one it cannot push. The engine calls this after the materials and before
    /// `Actors::step`; code that drives a world itself calls it there too. With no Moving
    /// Solids, and no Fragment detection on the terrain, it does nothing.
    ///
    /// It is also the tick of the Fragments (`Terrain::set_fragments`). First the terrain
    /// looks for pieces that nothing holds any more: each becomes a Moving Solid on the
    /// terrain's layer, or sand if it is too small or the store has no room for it. Then
    /// the solids move, a new Fragment with them, more slowly through liquid. Last, each
    /// Fragment that touched the ground in this tick is written back into the terrain where
    /// it is, in slot order, and is a Moving Solid no longer. What lay in its pixels,
    /// liquid above all, is moved out of them and not written over (`Terrain::stamp`). A
    /// Fragment in a world whose terrain was taken away is removed.
    pub fn step_solids(&mut self, actors: &mut ActorsSlot) {
        #[derive(Copy, Clone, Default)]
        struct SolidWavePrev {
            alive: bool,
            pos: IVec2,
            in_liquid: bool,
        }
        const SWEEP_STRIDE: i32 = 5;

        let World { solids, terrain, tilemaps, waves, view, .. } = self;
        // Seen from above nothing falls, so no piece breaks off: Fragments are off (SPEC 13.3).
        if let Some(terrain) = terrain.as_mut().filter(|_| *view == View::Side) {
            let in_a_tile = |p: Vec2| tilemaps.iter().any(|m| m.solid(p));
            let tile_solid: Option<&dyn Fn(Vec2) -> bool> = if tilemaps.is_empty() { None } else { Some(&in_a_tile) };
            terrain.break_off(tile_solid, |piece| {
                let mut pixels = piece.pixels().peekable();
                let pixel = |x, y| pixels.next_if(|(at, ..)| *at == UVec2::new(x, y)).map(|(_, rgba, material)| SolidPixel { rgba, material });
                solids.add_fragment(piece.pos, piece.size, piece.vel, piece.layer, pixel).is_ok()
            });
        }
        if solids.idle() {
            return;
        }
        let check_waves = terrain.as_ref().is_some_and(Terrain::has_liquid_seen) && !solids.is_empty();
        let mut prev = [SolidWavePrev::default(); MAX_MOVING_SOLIDS];
        if check_waves {
            let t = terrain.as_ref().unwrap();
            for (id, s) in solids.iter() {
                let idx = id.index() as usize;
                if idx < MAX_MOVING_SOLIDS {
                    let (min, max) = s.bounds();
                    prev[idx] = SolidWavePrev {
                        alive: true,
                        pos: s.pos,
                        in_liquid: t.liquid_surface_in_box(min, max).is_some(),
                    };
                }
            }
        }
        solids.step(&Ground { terrain: terrain.as_ref(), tilemaps, view: *view }, actors);
        let mut emitted = [false; MAX_MOVING_SOLIDS];
        if check_waves {
            let t = terrain.as_ref().unwrap();
            for (id, s) in solids.iter() {
                let idx = id.index() as usize;
                if idx >= MAX_MOVING_SOLIDS || !prev[idx].alive {
                    continue;
                }
                let p = prev[idx];
                let delta = s.pos - p.pos;
                if delta == IVec2::ZERO {
                    continue;
                }
                let (min, max) = s.bounds();
                let now_liquid = t.liquid_surface_in_box(min, max);
                let speed = s.vel.length().max(delta.as_vec2().length());
                match (p.in_liquid, now_liquid) {
                    (false, Some((surface_pos, mat))) => {
                        let (amplitude, radius, decay) = if s.fragment {
                            let size_scale = ((s.pixels.max(1) as f32).sqrt() / 12.0).clamp(0.4, 2.2);
                            let amp = (0.7 + speed * 0.45 * size_scale).clamp(0.8, 3.5);
                            let rad = (14.0 + s.size.x as f32 * 0.75 + speed * 3.0).clamp(16.0, 64.0);
                            (amp, rad, (38.0 + amp * 6.0).clamp(38.0, 60.0))
                        } else {
                            let width_scale = (s.size.x as f32 / 16.0).clamp(0.5, 2.0);
                            let amp = (0.7 + speed * 0.45 * width_scale).clamp(0.8, 3.2);
                            let rad = (16.0 + s.size.x as f32 * 0.7 + speed * 3.0).clamp(16.0, 64.0);
                            (amp, rad, (36.0 + amp * 5.0).clamp(36.0, 56.0))
                        };
                        waves.push(WaveImpulse {
                            pos: surface_pos,
                            amplitude,
                            speed: DEFAULT_WAVE_SPEED,
                            wavelength: DEFAULT_WAVE_WAVELENGTH,
                            radius,
                            age: 0.0,
                            decay_ticks: decay,
                            material: mat.id(),
                        });
                        emitted[idx] = true;
                    }
                    (true, None) => {
                        let prev_min = p.pos.as_vec2();
                        let prev_max = (p.pos + s.size.as_ivec2()).as_vec2();
                        if let Some((surface_pos, mat)) = t.liquid_surface_in_box(prev_min, prev_max) {
                            let width_scale = (s.size.x as f32 / 16.0).clamp(0.5, 2.0);
                            let amp = (0.55 + speed * 0.35 * width_scale).clamp(0.65, 2.6);
                            let rad = (14.0 + s.size.x as f32 * 0.6 + speed * 2.5).clamp(16.0, 56.0);
                            waves.push(WaveImpulse {
                                pos: surface_pos,
                                amplitude: amp,
                                speed: DEFAULT_WAVE_SPEED,
                                wavelength: DEFAULT_WAVE_WAVELENGTH,
                                radius: rad,
                                age: 0.0,
                                decay_ticks: (34.0 + amp * 5.0).clamp(34.0, 52.0),
                                material: mat.id(),
                            });
                            emitted[idx] = true;
                        }
                    }
                    (true, Some((surface_pos, mat))) => {
                        let near_surface = (s.pos.y as f32) <= surface_pos.y + s.size.y as f32 + 12.0;
                        let crossed = p.pos.x.div_euclid(SWEEP_STRIDE) != s.pos.x.div_euclid(SWEEP_STRIDE)
                            || p.pos.y.div_euclid(SWEEP_STRIDE) != s.pos.y.div_euclid(SWEEP_STRIDE);
                        if near_surface && crossed {
                            let lead_x = if delta.x > 0 {
                                (s.pos.x + s.size.x as i32) as f32
                            } else if delta.x < 0 {
                                s.pos.x as f32
                            } else {
                                surface_pos.x
                            };
                            let amp = (0.45 + speed * 0.28).clamp(0.55, 1.8);
                            let rad = (14.0 + s.size.x as f32 * 0.5).clamp(14.0, 44.0);
                            waves.push(WaveImpulse {
                                pos: Vec2::new(lead_x, surface_pos.y),
                                amplitude: amp,
                                speed: 1.1,
                                wavelength: 10.0,
                                radius: rad,
                                age: 0.0,
                                decay_ticks: 32.0,
                                material: mat.id(),
                            });
                            emitted[idx] = true;
                        }
                    }
                    (false, None) => {}
                }
            }
        }
        solids.settle(|solids, id| {
            if let (Some(terrain), Some(solid)) = (terrain.as_mut(), solids.get(id)) {
                let idx = id.index() as usize;
                if check_waves && idx < MAX_MOVING_SOLIDS && !emitted[idx] {
                    let (min, max) = solid.bounds();
                    let pad = Vec2::new(0.0, 1.0);
                    if let Some((surface_pos, mat)) = terrain.liquid_surface_in_box(min - pad, max + pad) {
                        let speed = solid.vel.length().max(0.5);
                        let size_scale = ((solid.pixels.max(1) as f32).sqrt() / 12.0).clamp(0.4, 2.2);
                        let depth = (solid.pos.y as f32 - surface_pos.y).max(0.0);
                        let depth_atten = (1.0 / (1.0 + depth * 0.015)).clamp(0.35, 1.0);
                        let amplitude = (0.65 + speed * 0.45 * size_scale * depth_atten).clamp(0.6, 3.2);
                        let radius = (14.0 + solid.size.x as f32 * 0.75 + speed * 2.5).clamp(16.0, 64.0);
                        waves.push(WaveImpulse {
                            pos: surface_pos,
                            amplitude,
                            speed: DEFAULT_WAVE_SPEED,
                            wavelength: DEFAULT_WAVE_WAVELENGTH,
                            radius,
                            age: 0.0,
                            decay_ticks: (36.0 + amplitude * 6.0).clamp(36.0, 58.0),
                            material: mat.id(),
                        });
                    }
                }
                terrain.stamp(solid.pos, solids.pixels(id).map(|(at, px)| (at, px.rgba, px.material)));
            }
        });
    }

    /// How much solid terrain and solid tile lies on the straight line between two world
    /// positions, in pixels. The line is looked at every two pixels, on the CPU, in the
    /// same solidity that actors collide with and that blocks light.
    pub fn solid_between(&self, from: Vec2, to: Vec2) -> f32 {
        let line = to - from;
        let steps = (line.length() / 2.0).ceil() as u32;
        if steps == 0 {
            return 0.0;
        }
        let step = line / steps as f32;
        let solid = (0..steps).filter(|&i| self.solid_point(from + step * (i as f32 + 0.5))).count();
        solid as f32 * step.length()
    }

    /// How much solid terrain and solid tile lies on the straight line between two world
    /// positions, in pixels, stopping early once `limit` pixels of solid have been found.
    /// Looked at every two pixels, as `solid_between` does; returns at most `limit.max(0.0)`.
    /// Useful for sound and noise wall-thickness checks where anything past `limit` already
    /// reaches maximum muffling.
    pub fn solid_between_capped(&self, from: Vec2, to: Vec2, limit: f32) -> f32 {
        if limit <= 0.0 {
            return 0.0;
        }
        let line = to - from;
        let steps = (line.length() / 2.0).ceil() as u32;
        if steps == 0 {
            return 0.0;
        }
        let step = line / steps as f32;
        let length = step.length();
        let mut solid = 0.0;
        for i in 0..steps {
            if self.solid_point(from + step * (i as f32 + 0.5)) {
                solid += length;
                if solid >= limit {
                    return limit;
                }
            }
        }
        solid
    }

    /// Whether the straight line between two world positions crosses no solid terrain and no
    /// solid tile: `solid_between` is 0, looked at at the same points, stopping at the first
    /// solid one.
    #[inline]
    pub fn clear_between(&self, from: Vec2, to: Vec2) -> bool {
        let line = to - from;
        let steps = (line.length() / 2.0).ceil() as u32;
        probed(steps);
        let step = line / steps.max(1) as f32;
        (0..steps).all(|i| !self.solid_point(from + step * (i as f32 + 0.5)))
    }

    /// The share of each channel of light, red, green and blue, that survives the straight
    /// line between two world positions: zeros if it crosses solid terrain or a solid tile
    /// (`clear_between` is false), otherwise the product, over the liquid it crosses, of
    /// `1 - light_absorb` for each pixel (`MaterialDef::light_absorb`). The line is looked at
    /// every two pixels, at the same points as `clear_between`, each point standing for the
    /// pixels of its step. Where no liquid takes light away it is `clear_between` as ones or
    /// zeros.
    pub fn transmittance_between(&self, from: Vec2, to: Vec2) -> [f32; 3] {
        let Some(terrain) = self.terrain.as_ref().filter(|t| t.dims_light()) else {
            return if self.clear_between(from, to) { [1.0; 3] } else { [0.0; 3] };
        };
        let line = to - from;
        let steps = (line.length() / 2.0).ceil() as u32;
        let step = line / steps.max(1) as f32;
        let mut tau = [0.0f32; 3];
        for i in 0..steps {
            let p = from + step * (i as f32 + 0.5);
            let Some(t) = self.light_meets(terrain, p) else { return [0.0; 3] };
            (tau[0], tau[1], tau[2]) = (tau[0] + t[0], tau[1] + t[1], tau[2] + t[2]);
        }
        let length = step.length();
        tau.map(|t| (-t * length).exp())
    }

    #[inline]
    fn light_meets(&self, terrain: &Terrain, p: Vec2) -> Option<[f32; 3]> {
        let t = terrain.light_meets(p)?;
        (!self.tilemaps.iter().any(|m| m.solid(p)) && !self.solids.solid(p)).then_some(t)
    }

    /// As `transmittance_between` for light from the sky: the line from `from` a distance
    /// `reach` along the unit vector `toward`, looked at every two pixels as `solid_ahead`
    /// does. Zeros if it meets solid ground.
    pub fn transmittance_ahead(&self, from: Vec2, toward: Vec2, reach: f32) -> [f32; 3] {
        let Some(terrain) = self.terrain.as_ref().filter(|t| t.dims_light()) else {
            return if self.solid_ahead(from, toward, reach).is_none() { [1.0; 3] } else { [0.0; 3] };
        };
        let steps = (reach / 2.0).ceil() as u32;
        let mut tau = [0.0f32; 3];
        for i in 0..steps {
            let Some(t) = self.light_meets(terrain, from + toward * (i as f32 * 2.0 + 1.0)) else { return [0.0; 3] };
            (tau[0], tau[1], tau[2]) = (tau[0] + t[0], tau[1] + t[1], tau[2] + t[2]);
        }
        tau.map(|t| (-t * 2.0).exp())
    }

    /// How far from `from` the first solid terrain or solid tile lies in a direction, if
    /// there is any within `reach` pixels. `direction` is a unit vector. Like
    /// `solid_between`, this looks every two pixels, on the CPU.
    pub fn solid_ahead(&self, from: Vec2, direction: Vec2, reach: f32) -> Option<f32> {
        let steps = (reach / 2.0).ceil() as u32;
        probed(steps);
        (0..steps).map(|i| i as f32 * 2.0 + 1.0).find(|&distance| self.solid_point(from + direction * distance))
    }

    /// The light of every drawn `light` object across all loaded tile maps (SPEC 8.8).
    pub fn each_map_light(&self, mut f: impl FnMut(Light)) {
        for map in &self.tilemaps {
            map.each_light(&mut f);
        }
    }

    /// The glow of the terrain at a world point (SPEC 9.4), scaled by `gi_strength` and
    /// `emissive_scale`, shaded all-or-nothing by solid terrain and tiles and dimmed by
    /// liquid on the way (`transmittance_between`).
    pub fn terrain_glow_at(&self, at: Vec2, gi_strength: f32, emissive_scale: f32) -> Color {
        self.glow_at_with(at, gi_strength, emissive_scale, 0, |_| None)
    }

    /// The glow of terrain and tiles at a world point, using `tile_glow` (and its cache
    /// `glow_generation`) to look up glowing tile sprites without coupling `World` to the
    /// GPU `Atlas`.
    #[doc(hidden)]
    pub fn glow_at_with(
        &self,
        at: Vec2,
        gi_strength: f32,
        emissive_scale: f32,
        glow_generation: u64,
        tile_glow: impl Fn(u32) -> Option<(Glow, Vec2)>,
    ) -> Color {
        let transmittance = |a: Vec2, b: Vec2| self.transmittance_between(a, b);
        let mut sum = [0.0; 3];
        if let Some(t) = &self.terrain {
            t.read_glow(at, &transmittance, &mut sum);
        }
        for map in &self.tilemaps {
            map.read_glow(glow_generation, &tile_glow, at, &transmittance, &mut sum);
        }
        let k = emissive_scale * gi_strength;
        Color::linear(sum[0] * k, sum[1] * k, sum[2] * k)
    }

    /// Moves the terrain's materials on by one tick (`Terrain::simulate_in`) under horizontal
    /// wind `wind_x` and time `bubbles`, emits Wave Impulses into `World::waves` for any
    /// blasts near a Terrain Liquid surface, and updates the kept sky line. Returns how many
    /// pixels changed (0 if there is no terrain or nothing is awake). This is the whole
    /// deterministic step; the sparks, arcs and blasts it lists (`Terrain::sparks`,
    /// `Terrain::arcs`) are shown by `Renderer::show_material_effects`, which the engine's
    /// tick calls after this step (`step_world`) and which turns them into particles and
    /// fluid.
    pub fn simulate_materials(&mut self, tick: u64, wind_x: f32, bubbles: &Bubbles) -> u32 {
        let moved = {
            let World { terrain, waves, view, .. } = self;
            if let Some(terrain) = terrain {
                (terrain.wind, terrain.thrown.wind) = (wind_x, wind_x);
                terrain.set_view(*view);
                let moved = terrain.simulate_in(tick, bubbles);
                if terrain.has_wave_blasts() {
                    let mut blasts = [Blast { pos: Vec2::ZERO, radius: 0.0 }; MAX_BLASTS];
                    let mut count = 0usize;
                    terrain.drain_wave_explosions(|b| {
                        if count < MAX_BLASTS {
                            blasts[count] = b;
                            count += 1;
                        }
                    });
                    for &b in terrain.blasts() {
                        if count < MAX_BLASTS {
                            blasts[count] = b;
                            count += 1;
                        }
                    }
                    if terrain.has_liquid_seen() {
                        for &b in &blasts[..count] {
                            emit_nearest_liquid_wave(
                                terrain,
                                waves,
                                NearWave {
                                    origin: b.pos,
                                    reach: (b.radius * 3.0).clamp(16.0, 72.0),
                                    base_amp: 2.0 + b.radius * 0.15,
                                    amp_bounds: (2.0, 4.0),
                                    speed: 1.55,
                                    wavelength: 14.0,
                                    radius: (24.0 + b.radius * 2.5).clamp(28.0, 96.0),
                                    decay_base: 48.0,
                                    decay_scale: 6.0,
                                    decay_max: 72.0,
                                },
                            );
                        }
                    }
                }
                moved
            } else {
                0
            }
        };
        self.update_sky_line();
        moved
    }

    /// Starts keeping the sky line, so that `exposed`, `sky_y` and `eaves` read it rather
    /// than scan. It is made whole now and kept up to date by `update_sky_line`, which the
    /// engine calls at the start of every tick and `simulate_materials` after the terrain moves.
    pub fn enable_sky_line(&mut self) {
        if self.sky.is_none() {
            self.sky = Some(SkyLine::new());
            self.update_sky_line();
        }
    }

    /// Brings the kept sky line up to date with what changed since the last call. Does
    /// nothing unless the line is kept.
    pub fn update_sky_line(&mut self) {
        if let Some(sky) = &mut self.sky {
            sky.update(self.terrain.as_mut(), &mut self.tilemaps);
        }
    }

    /// How many columns the last update of the kept sky line scanned: 0 in a tick with no
    /// edits.
    pub fn sky_scanned(&self) -> usize {
        self.sky.as_ref().map_or(0, SkyLine::scanned)
    }

    /// The world y where the sky ends in the column of world x `x`: the top of the first
    /// solid pixel, terrain or tile. Infinity for a column with nothing solid in it, or
    /// outside the world.
    pub fn sky_y(&self, x: f32) -> f32 {
        SkyLine::sky_y(self.sky.as_ref(), self.terrain.as_ref(), &self.tilemaps, x)
    }

    /// The highest point of the sky line (the least world y) over world columns `x0` to `x1`,
    /// read straight from the kept line; infinity where no column has ground, and when the
    /// line is not kept.
    #[doc(hidden)]
    pub fn sky_min(&self, x0: i32, x1: i32) -> f32 {
        self.sky.as_ref().map_or(f32::INFINITY, |s| s.min_between(x0, x1))
    }

    /// Whether a world position is open to the sky: above the first solid pixel of its
    /// column. A position outside the world is.
    pub fn exposed(&self, pos: Vec2) -> bool {
        pos.y < self.sky_y(pos.x)
    }

    /// The eaves between world x `from` and `to`: columns whose sky line stands at least
    /// `EAVE_DROP` pixels above a neighbour's, a roof edge or a ledge with air beside it.
    /// At most `MAX_EAVES`, from the left. Needs the sky line kept (`enable_sky_line`);
    /// without it, none.
    pub fn eaves(&mut self, from: f32, to: f32) -> &[Eave] {
        match &mut self.sky {
            Some(sky) => sky.eaves(from, to),
            None => &[],
        }
    }

    /// What a rain/weather probe meets at world position `p`: `Some(false)` solid terrain or
    /// solid tile, `Some(true)` liquid terrain, `None` neither.
    #[doc(hidden)]
    pub fn probe_at(&self, p: Vec2) -> Option<bool> {
        if let Some(hit) = self.terrain.as_ref().and_then(|t| t.probe_at(p)) {
            return Some(hit);
        }
        self.tilemaps.iter().any(|m| m.solid(p)).then_some(false)
    }

    /// The lowest world y of the terrain and every loaded tile map (`f32::NEG_INFINITY` if
    /// the world is empty).
    pub fn world_bottom(&self) -> f32 {
        let terrain = self.terrain.as_ref().map_or(f32::NEG_INFINITY, |t| t.origin.y + t.size().1 as f32);
        self.tilemaps.iter().filter(|m| m.is_loaded()).map(|m| m.origin.y + (m.size.1 * m.tile.1) as f32).fold(terrain, f32::max)
    }

    /// Turns the walk map on for these kinds of actor (at most `MAX_WALK_KINDS`; more are
    /// left out), and makes it whole now. A kind is named by its place in `kinds`. Called
    /// again, it starts over with the new kinds; with none, it turns the map off and frees
    /// it. Off, which is the default, it costs nothing.
    pub fn enable_walk_map(&mut self, kinds: &[WalkKind]) {
        // Flow fields belong to the map they were made from.
        self.paths = Default::default();
        if kinds.is_empty() {
            self.walk = None;
            if let Some(t) = &mut self.terrain {
                t.clear_walk_stale();
            }
            return;
        }
        let mut map = WalkMap::new(kinds);
        map.refresh(&self.ground());
        self.walk = Some(RefCell::new(map));
    }

    /// The walk map, brought up to date with the world first: the regions under what
    /// changed since the last reading are worked out again. `None` until `enable_walk_map`.
    pub fn walk_map(&self) -> Option<Ref<'_, WalkMap>> {
        let cell = self.walk.as_ref()?;
        // While a reading is held, nothing in the world can change.
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.refresh(&self.ground());
        }
        Some(cell.borrow())
    }

    /// The paths over the walk map (SPEC 15.6): `find` a path, or a flow field `toward` a
    /// target. `None` while the walk map is off. The map is brought up to date first, and
    /// is held, so the world cannot change, while this is kept.
    pub fn paths(&self) -> Option<Paths<'_>> {
        Some(Paths::new(self.walk_map()?, &self.paths))
    }

    #[doc(hidden)]
    pub fn edit_log_capacity(&self) -> usize {
        self.edit_log
    }

    /// Emits a reactive [`WaveImpulse`] into `World::waves` at world position `pos` with
    /// initial displacement `strength` (in virtual pixels) and horizontal reach `radius`.
    pub fn wave(&mut self, pos: Vec2, strength: f32, radius: f32) {
        self.waves.wave(pos, strength, radius);
    }

    /// Emits a reactive [`WaveImpulse`] when `WorldCtx::carve` disturbs terrain near a Terrain
    /// Liquid surface. Zero heap allocations.
    #[doc(hidden)]
    pub fn emit_carve_wave(&mut self, center: Vec2, radius: f32) {
        if !radius.is_finite() || radius <= 0.0 {
            return;
        }
        let World { terrain, waves, .. } = self;
        let Some(terrain) = terrain.as_ref() else { return };
        emit_nearest_liquid_wave(
            terrain,
            waves,
            NearWave {
                origin: center,
                reach: (radius * 2.5).clamp(12.0, 56.0),
                base_amp: 1.0 + radius * 0.14,
                amp_bounds: (1.0, 3.6),
                speed: 1.35,
                wavelength: DEFAULT_WAVE_WAVELENGTH,
                radius: (18.0 + radius * 2.2).clamp(20.0, 76.0),
                decay_base: 40.0,
                decay_scale: 5.0,
                decay_max: 60.0,
            },
        );
    }

    /// Emits a reactive [`WaveImpulse`] when `WorldCtx::impact` lands near a Terrain Liquid
    /// surface. Zero heap allocations.
    #[doc(hidden)]
    pub fn emit_impact_wave(&mut self, pos: Vec2, radius: f32, strength: f32) {
        if !radius.is_finite() || !strength.is_finite() || radius <= 0.0 || strength <= 0.0 {
            return;
        }
        let World { terrain, waves, .. } = self;
        let Some(terrain) = terrain.as_ref() else { return };
        emit_nearest_liquid_wave(
            terrain,
            waves,
            NearWave {
                origin: pos,
                reach: (radius * 1.5).clamp(16.0, 72.0),
                base_amp: 0.9 + strength * 0.35 + radius * 0.015,
                amp_bounds: (1.0, 4.0),
                speed: 1.45,
                wavelength: 13.0,
                radius: (18.0 + radius * 1.1 + strength * 2.0).clamp(22.0, 96.0),
                decay_base: 44.0,
                decay_scale: 6.0,
                decay_max: 68.0,
            },
        );
    }

    /// Emits automatic reactive [`WaveImpulse`]s into `World::waves` from this tick's actor
    /// splashes (`Actors::splashes`) and from living actors wading horizontally across a
    /// Terrain Liquid surface.
    ///
    /// Keeps `Actors::sense(&World)` read-only on `&World` and allocates zero heap memory.
    /// The engine calls this once per tick right after `Actors::step`; pure-CPU simulations
    /// driving `World` and `Actors` directly call it there too.
    #[cfg(feature = "sim-actors")]
    pub fn emit_actor_waves(&mut self, actors: &Actors, tick: u64) {
        const WADE_MIN_DX: f32 = 0.15;
        const WADE_INTERVAL: u64 = 6;
        let World { terrain, waves, .. } = self;
        let Some(terrain) = terrain.as_ref() else { return };
        if !terrain.has_liquid_seen() {
            return;
        }
        let splashes = actors.splashes();
        for s in splashes {
            let actor = actors.get(s.actor);
            let half_width = actor.map_or(4.0, |a| a.half_width.max(1.0));
            let speed = s.vel.y.abs() + s.vel.x.abs() * 0.25;
            let (amplitude, radius) = match s.kind {
                SplashKind::Entered => (
                    (0.9 + speed * 0.52).clamp(1.0, 3.5),
                    (14.0 + half_width * 2.0 + speed * 4.0).clamp(16.0, 56.0),
                ),
                SplashKind::Left => (
                    (0.75 + speed * 0.42).clamp(0.85, 3.0),
                    (12.0 + half_width * 1.8 + speed * 3.5).clamp(14.0, 52.0),
                ),
            };
            let pos = match s.kind {
                SplashKind::Entered => {
                    if let Some(a) = actor
                        && a.contact.depth > 0
                    {
                        Vec2::new(s.pos.x, s.pos.y - a.contact.depth as f32)
                    } else {
                        terrain.nearest_liquid_surface(s.pos, half_width + 8.0).map_or(s.pos, |(p, _, _)| p)
                    }
                }
                SplashKind::Left => terrain.nearest_liquid_surface(s.pos, half_width + 10.0).map_or(s.pos, |(p, _, _)| p),
            };
            waves.push(WaveImpulse {
                pos,
                amplitude,
                speed: DEFAULT_WAVE_SPEED,
                wavelength: DEFAULT_WAVE_WAVELENGTH,
                radius,
                age: 0.0,
                decay_ticks: (36.0 + amplitude * 6.0).clamp(36.0, 60.0),
                material: s.liquid.id(),
            });
        }
        for (id, a) in actors.iter() {
            if a.ignores_liquid || a.time.steps == 0 || a.contact.liquid <= 0.0 {
                continue;
            }
            let at_surface = a.contact.liquid < 1.0 || (a.contact.depth > 0 && (a.contact.depth as f32) <= a.height + 4.0);
            if !at_surface {
                continue;
            }
            let dx = (a.pos.x - a.prev.x).abs();
            if dx <= WADE_MIN_DX {
                continue;
            }
            if (tick.wrapping_add(id.index() as u64)) % WADE_INTERVAL != 0 {
                continue;
            }
            if splashes.iter().any(|s| s.actor == id) {
                continue;
            }
            let surface_y = if a.contact.depth > 0 { a.pos.y - a.contact.depth as f32 } else { a.pos.y - a.height * a.contact.liquid };
            let amplitude = (0.45 + dx * 0.25).clamp(0.5, 1.2);
            let radius = (12.0 + a.half_width.max(1.0) * 1.5 + dx * 2.0).clamp(14.0, 32.0);
            waves.push(WaveImpulse {
                pos: Vec2::new(a.pos.x, surface_y),
                amplitude,
                speed: 1.0,
                wavelength: 10.0,
                radius,
                age: 0.0,
                decay_ticks: 30.0,
                material: a.contact.liquid_material.map_or(0, materials::Material::id),
            });
        }
    }

    /// Removes everything a level owns in the world: clears `level`, unloads every loaded
    /// tile map (keeping slot indices intact and returning each unloaded map's `(index, sprites)`
    /// for GPU/atlas cleanup), clears `terrain`, clears `solids`, clears `waves`, and invalidates
    /// spatial caches.
    #[must_use = "the returned tile sprites stay in the atlas until freed; with a Renderer, pass them to Renderer::leave_level"]
    pub fn leave_level(&mut self) -> Vec<(usize, Vec<Sprite>)> {
        #[cfg(feature = "tiled")]
        {
            self.level.entries += 1;
            self.level.current = None;
            self.level.stream_slots = 0;
        }
        let mut unloaded = Vec::new();
        for index in 0..self.tilemaps.len() {
            if let Some(tiles) = self.unload_tilemap(index) {
                unloaded.push((index, tiles));
            }
        }
        self.terrain = None;
        self.solids.clear();
        self.waves.clear();
        self.invalidate_spatial_caches();
        unloaded
    }

    /// A number that is another once this world has become another world all at once, and
    /// not by its own steps or a game's edits: a snapshot was restored (a rewind too), a
    /// World Save was loaded, or a level was entered. A terrain that was made anew, replaced
    /// or removed shows in `Terrain::id`. Foresight's film reads both to know that the world
    /// it looked ahead from is gone.
    #[doc(hidden)]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Says that this world has just become another (`epoch`).
    #[doc(hidden)]
    pub fn begin_epoch(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Rebuilds/invalidates spatial caches (`SkyLine`, `WalkMap`, `PathStore`) after a bulk
    /// world load (`Engine::load_world`) or a level's entry, and begins the world's next
    /// `epoch`.
    #[doc(hidden)]
    pub fn invalidate_spatial_caches(&mut self) {
        self.begin_epoch();
        if self.sky.is_some() {
            self.sky = Some(SkyLine::new());
            self.update_sky_line();
        }
        self.paths = Default::default();
        if let Some(cell) = &mut self.walk {
            let map = cell.get_mut();
            map.invalidate();
            map.refresh(&Ground { terrain: self.terrain.as_ref(), tilemaps: &self.tilemaps, view: self.view });
        }
    }
}

struct NearWave {
    origin: Vec2,
    reach: f32,
    base_amp: f32,
    amp_bounds: (f32, f32),
    speed: f32,
    wavelength: f32,
    radius: f32,
    decay_base: f32,
    decay_scale: f32,
    decay_max: f32,
}

fn emit_nearest_liquid_wave(terrain: &Terrain, waves: &mut WaveField, spec: NearWave) {
    let Some((surface_pos, mat, dist)) = terrain.nearest_liquid_surface(spec.origin, spec.reach) else { return };
    let falloff = (1.0 - (dist / spec.reach).clamp(0.0, 1.0) * 0.5).clamp(0.5, 1.0);
    let amplitude = (spec.base_amp * falloff).clamp(spec.amp_bounds.0, spec.amp_bounds.1);
    waves.push(WaveImpulse {
        pos: surface_pos,
        amplitude,
        speed: spec.speed,
        wavelength: spec.wavelength,
        radius: spec.radius,
        age: 0.0,
        decay_ticks: (spec.decay_base + amplitude * spec.decay_scale).clamp(spec.decay_base, spec.decay_max),
        material: mat.id(),
    });
}

#[cfg(test)]
#[path = "world/top_down_tests.rs"]
mod top_down_tests;

#[cfg(test)]
mod transmittance_tests {
    use super::*;
    use crate::world::materials::{Material, MaterialDef, Phase};

    fn room(water: Material) -> World {
        let mut world = World::new();
        let t = world.create_terrain(64, 32, Vec2::ZERO, 10);
        t.generate_materials(|x, y| match (x, y) {
            (_, 28..) => Some(([120, 110, 100, 255], Material::Rock)),
            (40..42, _) => Some(([120, 110, 100, 255], Material::Rock)),
            (20..30, 8..28) => Some(([40, 110, 220, 1], water)),
            _ => None,
        });
        world
    }

    #[test]
    fn transmittance_is_one_in_air_and_zero_at_a_solid() {
        let world = room(Material::Water);
        assert_eq!(world.transmittance_between(Vec2::new(2.5, 4.5), Vec2::new(18.5, 4.5)), [1.0; 3]);
        assert_eq!(world.transmittance_between(Vec2::new(32.5, 4.5), Vec2::new(50.5, 4.5)), [0.0; 3], "a wall at x 40 to 41");
        assert_eq!(world.transmittance_ahead(Vec2::new(2.5, 4.5), Vec2::X, 30.0), [1.0; 3]);
        assert_eq!(world.transmittance_ahead(Vec2::new(32.5, 4.5), Vec2::X, 30.0), [0.0; 3]);
    }

    #[test]
    fn transmittance_through_water_follows_light_absorb_per_pixel() {
        let world = room(Material::Water);
        let t = world.transmittance_between(Vec2::new(18.5, 16.5), Vec2::new(32.5, 16.5));
        let [r, g, b] = [0.06f32, 0.03, 0.012].map(|a| (1.0 - a).powf(10.0));
        for (got, want) in t.iter().zip([r, g, b]) {
            assert!((got - want).abs() < 0.02, "{t:?} against {r} {g} {b}");
        }
        assert!(t[0] < t[1] && t[1] < t[2], "water takes red first");
    }

    #[test]
    fn a_liquid_that_is_not_a_liquid_row_dims_nothing() {
        let mut world = World::new();
        let t = world.create_terrain(64, 32, Vec2::ZERO, 10);
        let dusk = MaterialDef { light_absorb: [0.5; 3], ..MaterialDef::new("Dusk", Phase::Gas, 10) };
        let dusk = t.define_material(dusk).unwrap();
        t.generate_materials(|x, _| (10..20).contains(&x).then_some(([9, 9, 9, 1], dusk)));
        assert_eq!(world.transmittance_between(Vec2::new(2.5, 4.5), Vec2::new(30.5, 4.5)), [1.0; 3]);
    }
}
