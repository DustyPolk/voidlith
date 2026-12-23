//! Levels (SPEC 8.8): engine orchestration for entering, leaving, streaming, spawning, and
//! reloading Tiled levels.
//!
//! Pure-CPU level data, planning, and atomic CPU transitions (`Level`, `LevelMap`, `LevelSave`,
//! `Plan`, `plan`, `BASE_LAYER`, `ENTRY_CLASS`, `SOLID_CLASS`, `MapSpawn`, `MapSolid`,
//! `World::begin_level`, `World::mount_stream_map`, `World::wall_in_stream_slot`,
//! `World::unmount_stream_map`, `World::finish_stream_tick`, `World::resume_level_spawns`) live
//! in `voidlith-sim`.

pub use voidlith_sim::level::BASE_LAYER;
pub(crate) use voidlith_sim::level::plan_with;

#[cfg(feature = "sim-actors")]
use crate::actors::{Actor, ActorId};
use crate::bubbles::MAX_SPEED;
use crate::engine::{Ctx, GameDyn};
use crate::solids::{ONE, PathMode, SolidError, SolidId, SolidPath};
use crate::world::tilemap::{MapObject, Prop};
use glam::{IVec2, UVec2};
use voidlith_sim::level::stream::{StreamId, StreamMap};
#[cfg(feature = "sim-actors")]
use voidlith_sim::level::MapSpawn;
use voidlith_sim::level::{MapSolid, MountedMap, Plan, PlannedMap, SOLID_CLASS};
use voidlith_sim::tiled::Parsed;
use voidlith_sim::tiled::terrain::Unnamed;
use std::path::{Path, PathBuf};

/// Host-side runtime state for level transitions and background map prefetching.
#[derive(Default)]
pub(crate) struct LevelRuntime {
    /// Boxed, so that a runtime with no pending level holds one pointer.
    pending: Option<Box<Plan>>,
    pub(crate) prefetch: Prefetch,
}

impl LevelRuntime {
    pub(crate) fn set_pending(&mut self, plan: Plan) {
        self.pending = Some(Box::new(plan));
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn take_pending(&mut self) -> Option<Plan> {
        self.pending.take().map(|p| *p)
    }

    #[cfg(feature = "save")]
    pub(crate) fn clear_pending(&mut self) {
        self.pending = None;
    }
}

impl Ctx<'_> {
    /// Asks to enter the level at `path`, a Tiled map or a Tiled `.world` file that places
    /// several maps, at its entry point named `entry`: an object of the class `entry` of the
    /// engine's Tiled project. With an empty `entry` the level is entered at no entry point.
    ///
    /// The level's files are read and checked now. A file that does not load, or a level
    /// that has no entry point of that name or more than one, is refused: the error is
    /// returned, and kept for `Assets::take_errors`, and nothing changes.
    ///
    /// Otherwise the change happens at the end of this tick; for a call in the boot closure,
    /// when that closure returns; for a call in `Game::level_entered`, at the end of the next
    /// tick. The last call in a tick wins. The engine removes what the level before owned:
    /// every tile map, the terrain, every actor not marked `Actor::survives_level`, the
    /// placed lights, the particles, the fluid, the paint and the timed effects, whoever
    /// made them. Settings, the palette, the weather, music, loaded art, scripts and a
    /// screen transition are left as they are. It loads the level's maps where the `.world`
    /// file places them (a single map at (0, 0)) with their layers stacked from
    /// `level::BASE_LAYER`, makes the terrain of their tile layers with the property
    /// `terrain` (SPEC 8.8; none if they have no tile), puts the feet of the surviving actors
    /// at the entry point, spawns an actor for each `spawn` object as `Ctx::spawn_from_map`
    /// does, and calls `Game::level_entered`. Entering the level the game is in builds it
    /// again from its files.
    pub fn enter_level(&mut self, path: impl AsRef<Path>, entry: &str) -> Result<(), String> {
        match plan_with(path.as_ref(), entry, None, self.world.stream_margin()) {
            Ok(plan) => {
                self.level.set_pending(plan);
                Ok(())
            }
            Err(e) => {
                self.assets.report(e.clone());
                Err(e)
            }
        }
    }
}

#[cfg(feature = "sim-actors")]
impl Ctx<'_> {
    /// Spawns an actor from a map object of the class `spawn` or `player` of the engine's
    /// Tiled project (SPEC 15.4), or any object with the same members: its feet at the
    /// middle of the object's bottom edge (a point object's position), on its object
    /// layer's engine layer, showing every frame of the sheet named by `sheet` from the
    /// asset store, with the tags named by `tags` (separated by commas or spaces), and,
    /// with Lua, running the behaviour named by `behaviour`, whose `spawn` hook runs now.
    /// An empty member is left out. A sheet not in the store, or a tag past the 32nd, is
    /// reported in `Assets::take_errors` and left out; a behaviour not loaded is reported
    /// in `Scripts::take_errors`. Returns `None` when the actor pool is full.
    pub fn spawn_object(&mut self, object: &MapObject) -> Option<ActorId> {
        let mut actor = Actor { layer: object.layer, ..Actor::at(object.feet()) };
        let what = |member: &str| object.text(member).filter(|v| !v.is_empty());
        if let Some(name) = what("sheet") {
            match self.assets.find(name) {
                Some(sheet) => (actor.sheet, actor.anim) = (Some(sheet), self.assets.sheet(sheet).all()),
                None => self.assets.report(format!("map object {} ('{}'): no sheet named '{name}' is loaded", object.id, object.name)),
            }
        }
        for tag in what("tags").unwrap_or("").split([',', ' ']).filter(|t| !t.is_empty()) {
            match self.sim.actors.try_tag(tag) {
                Some(bit) => actor.tags |= bit,
                None => self.assets.report(format!("map object {} ('{}'): tag '{tag}' left out, 32 tags are in use", object.id, object.name)),
            }
        }
        if let Some(behaviour) = what("behaviour") {
            return self.spawn_scripted(behaviour, actor);
        }
        self.sim.actors.spawn(actor)
    }

    /// Spawns an actor for every object of the class `spawn` in map `map`
    /// (`World::tilemaps`), in file order, as `spawn_object` does, and says which
    /// object each came from. Objects of the class `player` are left for the game, which
    /// spawns them with `spawn_object` and keeps their actor. Stops when the actor pool is
    /// full; a map that is not there spawns nothing.
    pub fn spawn_from_map(&mut self, map: usize) -> Vec<MapSpawn> {
        let objects: Vec<MapObject> = match self.sim.world.tilemaps.get(map) {
            Some(m) => m.objects_of_class("spawn").cloned().collect(),
            None => Vec::new(),
        };
        let mut spawned = Vec::with_capacity(objects.len());
        for o in &objects {
            let Some(actor) = self.spawn_object(o) else { break };
            spawned.push(MapSpawn { object: o.id, actor });
        }
        spawned
    }
}

impl Ctx<'_> {
    /// Spawns a Moving Solid from a map object of the class `solid` of the engine's Tiled
    /// project (SPEC 8.8, 15.3), or any object with the same members. Its shape is the
    /// object's rectangle, or, for a tile object, the opaque pixels of its tile's picture as
    /// Tiled shows it (mirrored, stretched to the object's size, not turned). The object's
    /// top-left corner is the solid's. It is drawn on the engine layer of the object's layer
    /// in the colour of the member `color`, and with Lua runs the behaviour named by
    /// `behaviour`, whose `spawn` hook runs now (`Scripts::attach_solid`). A refused solid is
    /// reported in `Assets::take_errors`, and its reason returned.
    ///
    /// A `path` property, the id of a polyline or polygon object of the same map, makes the
    /// solid follow it (SPEC 15.3): by each point's offset from the path's first point, at
    /// `speed` pixels a second (60 when unset), in `mode` (`back_and_forth`, `loop` or
    /// `once`; a polygon's default is `loop`), waiting `wait` milliseconds at each point
    /// (none when unset). A path that cannot be followed is reported, naming the object, and
    /// the solid is made without one; a speed over 16 pixels a tick is reported and held to it.
    pub fn spawn_solid_object(&mut self, object: &MapObject) -> Result<SolidId, SolidError> {
        let map = self.sim.world.tilemaps.iter().position(|m| m.object(object.id).is_some_and(|o| o.pos == object.pos && o.class == object.class));
        self.spawn_solid(map, object)
    }

    fn spawn_solid(&mut self, map: Option<usize>, object: &MapObject) -> Result<SolidId, SolidError> {
        let pos = IVec2::new(object.pos.x.round() as i32, object.pos.y.round() as i32);
        let size = UVec2::new(object.size.x.round().max(0.0) as u32, object.size.y.round().max(0.0) as u32);
        let solids = &mut self.sim.world.solids;
        let made = match &object.picture {
            Some(pic) => solids.add_pixels(pos, pic.width, pic.height, &pic.rgba),
            None => solids.add_box(pos, size),
        };
        let id = made.inspect_err(|e| self.assets.report(format!("map object {} ('{}'): no Moving Solid: {e}", object.id, object.name)))?;
        solids.set_layer(id, object.layer);
        if let Some(Prop::Color([r, g, b, _])) = object.prop("color") {
            solids.set_color(id, [*r, *g, *b]);
        }
        self.follow_path(map, id, pos, object);
        #[cfg(feature = "lua")]
        if let Some(behaviour) = object.text("behaviour").filter(|v| !v.is_empty()) {
            self.attach_solid(id, behaviour, &object.props);
        }
        Ok(id)
    }

    fn follow_path(&mut self, map: Option<usize>, solid: SolidId, at: IVec2, object: &MapObject) {
        let Some(Prop::Object(path_id)) = object.prop("path").filter(|p| !matches!(p, Prop::Object(0))) else { return };
        let who = format!("map object {} ('{}')", object.id, object.name);
        let Some(line) = map.and_then(|m| self.sim.world.tilemaps.get(m)).and_then(|m| m.object(*path_id)) else {
            self.assets.report(format!("{who}: its path, object {path_id}, is not in the map; the solid stands still"));
            return;
        };
        let points: Vec<IVec2> = line.points.iter().map(|p| IVec2::new(p.x.round() as i32, p.y.round() as i32)).collect();
        let Some(first) = points.first().copied() else {
            self.assets.report(format!("{who}: its path, object {path_id}, is not a polyline or a polygon; the solid stands still"));
            return;
        };
        let mode = match object.text("mode").map(str::trim).filter(|m| !m.is_empty()) {
            None if line.closed => PathMode::Loop,
            None | Some("back_and_forth") => PathMode::BackAndForth,
            Some("loop") => PathMode::Loop,
            Some("once") => PathMode::Once,
            Some(other) => {
                self.assets.report(format!("{who}: the mode '{other}' of its path, object {path_id}, is not back_and_forth, loop or once; the solid stands still"));
                return;
            }
        };
        let rate = f64::from(self.sim.time.tick_rate.max(1));
        let per_second = object.number("speed", 60.0);
        let per_tick = per_second / rate;
        let limit = f64::from(MAX_SPEED);
        if per_tick > limit {
            self.assets.report(format!("{who}: its speed of {per_second} pixels a second is {per_tick:.1} pixels a tick, held to {limit}"));
        }
        let speed = (per_tick.min(limit) * f64::from(ONE)).round() as i32;
        let wait = (object.number("wait", 0.0).max(0.0) * rate / 1000.0).round().min(f64::from(u16::MAX)) as u16;
        let offsets: Vec<IVec2> = points.iter().map(|&p| at + (p - first)).collect();
        match SolidPath::new(&offsets, speed, mode, wait) {
            Ok(path) => {
                self.sim.world.solids.set_path(solid, path);
            }
            Err(e) => self.assets.report(format!("{who}: its path, object {path_id}: {e}; the solid stands still")),
        }
    }

    /// Spawns a Moving Solid for every object of the class `solid` in map `map`
    /// (`World::tilemaps`), in file order, as `spawn_solid_object` does, and says which
    /// object each came from. An object that is refused is reported and left out; it stops
    /// when the store is full. A map that is not there spawns nothing.
    pub fn spawn_solids_from_map(&mut self, map: usize) -> Vec<MapSolid> {
        let objects: Vec<MapObject> = match self.sim.world.tilemaps.get(map) {
            Some(m) => m.objects_of_class(SOLID_CLASS).cloned().collect(),
            None => Vec::new(),
        };
        let mut spawned = Vec::new();
        for o in &objects {
            match self.spawn_solid(Some(map), o) {
                Ok(solid) => spawned.push(MapSolid { object: o.id, solid }),
                Err(SolidError::Full) => break,
                Err(_) => {}
            }
        }
        spawned
    }
}

/// Enters the level that was asked for, if one was, and tells the game. A level whose tiles
/// do not fit in the atlas is not entered: the world is left with no level, the reason is
/// reported and returned, and the game is not told.
pub(crate) fn enter_pending(game: &mut dyn GameDyn, ctx: &mut Ctx) -> Result<(), String> {
    // Taken first, so that a level the hook asks for waits for the end of the next tick.
    let Some(plan) = ctx.level.take_pending() else { return Ok(()) };
    match enter(ctx, plan) {
        Ok(made) => {
            game.level_entered(ctx);
            name_materials(ctx, made);
            // What the hook and the names changed in the terrain is in the kept sky line before the first weather of the level reads it. The walk map and the paths read the world's changes when they are asked.
            ctx.world.update_sky_line();
            Ok(())
        }
        Err(e) => {
            ctx.assets.report(e.clone());
            Err(e)
        }
    }
}

fn enter(ctx: &mut Ctx, mut plan: Plan) -> Result<MadeTerrain, String> {
    // The Object Editor's edits were of the level that is left (SPEC 18.7).
    ctx.edits.clear();
    leave(ctx);
    let broken = std::mem::take(&mut plan.broken);
    if let Some(stream) = &plan.stream {
        ctx.level.prefetch.reset(stream.maps().iter().map(|m| m.path.clone()).collect());
    }
    let mut prepared = Vec::with_capacity(plan.maps.len());
    let mut mounted = Vec::with_capacity(plan.maps.len());
    for PlannedMap { path, origin, parsed, slot } in plan.maps {
        match crate::tiled::prepare_parsed(ctx.gfx, &path, parsed, origin, BASE_LAYER) {
            Ok(mut map) => {
                let tilemap = map.take_tilemap();
                mounted.push(MountedMap { path, origin, slot, tilemap });
                prepared.push(map);
            }
            Err(e) => {
                for map in prepared.into_iter().rev() {
                    map.free_sprites(ctx.gfx);
                }
                return Err(format!("{e}; no level is entered"));
            }
        }
    }
    let broken_slots: Vec<StreamId> = broken.iter().map(|&(slot, _)| StreamId::new(slot)).collect();
    let mut made = MadeTerrain { level: plan.path.clone(), id: 0, names: Vec::new() };
    let indices = ctx.sim.world.begin_level(plan.path, plan.entry, plan.stream, plan.terrain.as_ref(), &broken_slots, mounted);
    if let Some(mut image) = plan.terrain {
        made.id = ctx.sim.world.terrain.as_ref().map_or(0, |t| t.id());
        made.names = std::mem::take(&mut image.names);
    }
    for (prep, &index) in prepared.into_iter().zip(&indices) {
        let serial = ctx.sim.world.tilemaps[index].serial();
        let (source, files, notes) = prep.finish_mount(ctx.gfx, index, serial);
        ctx.assets.watch_map(source, files, notes);
    }
    for (_, why) in broken {
        if !why.is_empty() {
            ctx.assets.report(why);
        }
    }
    #[cfg(feature = "sim-actors")]
    {
        // The survivors arrive before the `spawn` objects, whose behaviours' `spawn` hooks may look for them.
        let arrive = ctx.sim.world.level().filter(|l| !l.entry.is_empty()).and_then(|l| ctx.sim.world.entry_point(&l.entry));
        if let Some(at) = arrive {
            ctx.sim.actors.place_survivors(at);
        }
    }
    let mut spawn_indices = indices;
    spawn_indices.sort_unstable();
    for index in spawn_indices {
        spawn_map(ctx, index);
    }
    Ok(made)
}

/// The terrain a level made, and the material names its tiles asked for that no built-in row has.
struct MadeTerrain {
    level: PathBuf,
    /// `Terrain::id` of the terrain the level made, which the pixel indices of `names` belong to.
    id: u64,
    names: Vec<Unnamed>,
}

/// Gives the terrain's pixels whose tiles name a material that is not built in the row of that
/// name, now that `Game::level_entered` has had its turn to define it, and tells the game of
/// each name no row has (those pixels stay rock). No tick of the materials runs between the
/// terrain's making and this, so no pixel has moved as rock. If the hook replaced the terrain
/// with its own, the indices mean nothing there: no pixel is touched and the names are
/// reported together.
fn name_materials(ctx: &mut Ctx, made: MadeTerrain) {
    if made.names.is_empty() {
        return;
    }
    if ctx.world.terrain.as_ref().map(|t| t.id()) != Some(made.id) {
        let names: Vec<String> = made.names.iter().map(|u| format!("'{}'", u.name)).collect();
        ctx.assets.report(format!(
            "{}: the terrain of the level was replaced in `Game::level_entered`, so the tiles that name the materials {} are not made of them; define those rows on the level's terrain instead",
            made.level.display(),
            names.join(", ")
        ));
        return;
    }
    for unnamed in made.names {
        match ctx.world.terrain.as_mut().and_then(|t| t.material_named(&unnamed.name).map(|m| (t, m))) {
            Some((terrain, material)) => terrain.remake_rock_as(&unnamed.pixels, material),
            None => ctx.assets.report(unnamed.note),
        }
    }
}

fn spawn_map(ctx: &mut Ctx, index: usize) {
    #[cfg(feature = "sim-actors")]
    let spawned = ctx.spawn_from_map(index);
    let solids = ctx.spawn_solids_from_map(index);
    ctx.world.set_level_map_spawns(
        index,
        #[cfg(feature = "sim-actors")]
        spawned,
        solids,
    );
}

#[cfg(feature = "sim-actors")]
fn despawn_non_survivors(actors: &mut crate::actors::Actors, spawned: Vec<MapSpawn>) {
    for spawn in spawned {
        if actors.get(spawn.actor).is_some_and(|a| !a.survives_level) {
            actors.despawn(spawn.actor);
        }
    }
}

/// Removes everything a level owns (GLOSSARY "Level"), whether or not a level was entered.
///
/// CPU state is cleared by `SimState::leave_level` (tile maps, terrain, Moving Solids,
/// non-surviving actors, placed lights, timed effects); map file watches are cleared on
/// `Assets`; GPU state (tile map mirrors/atlas sprites, particles, fluid, paint) is cleared
/// by `Renderer::leave_level`. What is not owned stays with the game: settings, the palette,
/// the weather, music, loaded art, scripts, the screen transition, time bubbles, static
/// batches and sounds.
fn leave(ctx: &mut Ctx) {
    let unloaded = ctx.sim.leave_level();
    ctx.assets.unwatch_all_maps();
    ctx.gfx.leave_level(unloaded);
}

/// A map was saved while the game ran and has been rebuilt in its index (`Game::map_reloaded`
/// follows). If it is one of the level's, the actors and Moving Solids the engine spawned from
/// its old objects go, and its new `spawn` and `solid` objects spawn theirs. An actor marked
/// `Actor::survives_level` since it was spawned stays.
pub(crate) fn respawn_reloaded(ctx: &mut Ctx, index: usize) {
    let Some(cleared) = ctx.sim.world.take_level_map_spawns(index) else {
        return;
    };
    #[cfg(feature = "sim-actors")]
    despawn_non_survivors(&mut ctx.sim.actors, cleared.spawned);
    #[cfg(not(feature = "sim-actors"))]
    let _ = cleared;
    spawn_map(ctx, index);
}

#[derive(Default)]
pub(crate) struct Prefetch {
    fetches: Vec<Fetch>,
    #[cfg(not(target_arch = "wasm32"))]
    reader: Option<Reader>,
    #[cfg(not(target_arch = "wasm32"))]
    next_ticket: u32,
    pub(crate) waits: u64,
    pub(crate) reads: u64,
}

#[derive(Default)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum Fetch {
    #[default]
    Idle,
    Reading(u32),
    Read(Read),
    Failed {
        error: String,
        reported: bool,
    },
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Read {
    slot: usize,
    ticket: u32,
    stamp_before_read: Option<Stamp>,
    parsed: Result<Parsed, String>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Reader {
    ask: std::sync::mpsc::SyncSender<(usize, u32)>,
    reads: std::sync::mpsc::Receiver<Read>,
    tickets: std::sync::Arc<[std::sync::atomic::AtomicU32]>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Reader {
    fn start(paths: Vec<PathBuf>) -> Option<Reader> {
        use std::sync::atomic::{AtomicU32, Ordering};
        let (ask, asked) = std::sync::mpsc::sync_channel::<(usize, u32)>(paths.len().max(1));
        let (send, reads) = std::sync::mpsc::channel();
        let tickets: std::sync::Arc<[AtomicU32]> = paths.iter().map(|_| AtomicU32::new(NO_TICKET)).collect();
        let wanted = tickets.clone();
        std::thread::Builder::new()
            .name("voidlith-map-reader".into())
            .spawn(move || {
                for (slot, ticket) in asked {
                    if wanted[slot].load(Ordering::Relaxed) != ticket {
                        continue;
                    }
                    let stamp_before_read = stamp_of(&paths[slot]);
                    let parsed = voidlith_sim::tiled::parse(&paths[slot]);
                    if send.send(Read { slot, ticket, stamp_before_read, parsed }).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Reader { ask, reads, tickets })
    }
}

#[cfg(not(target_arch = "wasm32"))]
const NO_TICKET: u32 = 0;

type Stamp = (std::time::SystemTime, u64);

fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl Prefetch {
    pub(crate) fn reset(&mut self, paths: Vec<PathBuf>) {
        self.fetches.clear();
        self.fetches.resize_with(paths.len(), Fetch::default);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.reader = Reader::start(paths);
        }
    }

    fn start(&mut self, id: StreamId) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(reader) = &self.reader else { return };
            let fetch = &mut self.fetches[id.slot()];
            if !matches!(fetch, Fetch::Idle) {
                return;
            }
            self.next_ticket = self.next_ticket.wrapping_add(1).max(NO_TICKET + 1);
            let ticket = self.next_ticket;
            reader.tickets[id.slot()].store(ticket, std::sync::atomic::Ordering::Relaxed);
            if reader.ask.try_send((id.slot(), ticket)).is_ok() {
                *fetch = Fetch::Reading(ticket);
                self.reads += 1;
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = id;
    }

    fn collect_ready(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        while let Some(read) = self.reader.as_ref().and_then(|r| r.reads.try_recv().ok()) {
            self.file(read);
        }
    }

    fn wait_for(&mut self, slot: usize) {
        #[cfg(not(target_arch = "wasm32"))]
        while matches!(self.fetches[slot], Fetch::Reading(_)) {
            let Some(read) = self.reader.as_ref().and_then(|r| r.reads.recv().ok()) else { return };
            self.file(read);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = slot;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn file(&mut self, read: Read) {
        let fetch = &mut self.fetches[read.slot];
        if matches!(fetch, Fetch::Reading(t) if *t == read.ticket) {
            *fetch = Fetch::Read(read);
        }
    }

    fn take(&mut self, id: StreamId, path: &Path) -> Result<Parsed, Option<String>> {
        self.collect_ready();
        let waited = matches!(self.fetches[id.slot()], Fetch::Reading(_));
        if waited {
            self.wait_for(id.slot());
        }
        let fetch = &mut self.fetches[id.slot()];
        let result = match std::mem::take(fetch) {
            Fetch::Failed { error, reported } => {
                *fetch = Fetch::Failed { error: error.clone(), reported: true };
                return Err((!reported).then_some(error));
            }
            Fetch::Read(read) if stamp_of(path) == read.stamp_before_read => {
                self.waits += u64::from(waited);
                read.parsed
            }
            Fetch::Read(_) | Fetch::Reading(_) | Fetch::Idle => {
                self.waits += 1;
                voidlith_sim::tiled::parse(path)
            }
        };
        match result {
            Ok(parsed) => Ok(parsed),
            Err(error) => {
                *fetch = Fetch::Failed { error: error.clone(), reported: true };
                Err(Some(error))
            }
        }
    }

    fn evict_outside(&mut self, load: &[StreamId], ahead: &[StreamId]) {
        for (i, fetch) in self.fetches.iter_mut().enumerate() {
            if matches!(fetch, Fetch::Reading(_) | Fetch::Read(_)) && ![load, ahead].iter().any(|ids| ids.iter().any(|id| id.slot() == i)) {
                *fetch = Fetch::Idle;
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(reader) = &self.reader {
                    reader.tickets[i].store(NO_TICKET, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }
}

pub(crate) fn stream(ctx: &mut Ctx) {
    let Some(decision) = ctx.sim.world.stream_decision() else { return };
    for &id in decision.prefetch {
        ctx.level.prefetch.start(id);
    }
    if decision.moved {
        ctx.level.prefetch.evict_outside(decision.load, decision.prefetch);
    }
    if decision.is_empty() {
        return;
    }
    let (unload, load) = (decision.unload.to_vec(), decision.load.to_vec());
    for id in unload {
        stream_out(ctx, id);
    }
    for id in load {
        stream_in(ctx, id);
    }
    ctx.sim.world.finish_stream_tick();
}

fn stream_out(ctx: &mut Ctx, id: StreamId) {
    let unmounted = ctx.sim.world.unmount_stream_map(id);
    #[cfg(feature = "sim-actors")]
    despawn_non_survivors(&mut ctx.sim.actors, unmounted.spawned);
    ctx.assets.unwatch_map(id.slot());
    ctx.gfx.free_unloaded_tilemap(id.slot(), unmounted.sprites);
}

fn stream_in(ctx: &mut Ctx, id: StreamId) {
    let Some(StreamMap { path, origin, .. }) = ctx.sim.world.level_stream().map(|s| s.maps()[id.slot()].clone()) else { return };
    let prepared = match ctx.level.prefetch.take(id, &path) {
        Ok(parsed) => crate::tiled::prepare_parsed(ctx.gfx, &path, parsed, origin, BASE_LAYER),
        Err(why) => Err(why.unwrap_or_default()),
    };
    match prepared {
        Ok(mut prep) => {
            let tilemap = prep.take_tilemap();
            if let Some((index, serial)) = ctx.sim.world.mount_stream_map(id, tilemap) {
                let (source, files, notes) = prep.finish_mount(ctx.gfx, index, serial);
                ctx.assets.watch_map(source, files, notes);
                spawn_map(ctx, index);
            } else {
                prep.free_sprites(ctx.gfx);
            }
        }
        Err(why) => {
            if !why.is_empty() {
                ctx.assets.report(why);
            }
            ctx.sim.world.wall_in_stream_slot(id);
        }
    }
}
