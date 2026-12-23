//! Snapshottable simulation state (`SimState`) and its snapshot (`SimSnapshot`).
//!
//! Groups all snapshottable CPU simulation subsystems—including `World` (terrain, tile maps,
//! Moving Solids, Fragments, sky line, walk map, pathfinding, and Level state) and
//! deterministic `wind`—behind one authoritative `save`, `restore` (and gameplay
//! `restore_rewind`), and `hash_into`/`state_hash` implementation so forward play, snapshots,
//! debug scrubbing, and gameplay rewind share one contract with zero dependency on `Renderer`
//! or GPU.

#[cfg(feature = "sim-actors")]
use crate::actors::Actors;
#[cfg(all(feature = "save", feature = "sim-actors"))]
use crate::actors::ActorsSave;
#[cfg(all(feature = "rewind", feature = "sim-actors"))]
use crate::actors::ActorsSnapshot;
#[cfg(feature = "save")]
use crate::assets::SheetId;
use crate::fx::FxPool;
#[cfg(feature = "save")]
use crate::fx::{FxSave, SpriteRefSave};
#[cfg(feature = "save")]
use crate::level::LevelSave;
use crate::lights::Lights;
#[cfg(feature = "save")]
use crate::lights::LightsSave;
use crate::sim::StateHash;
use crate::time::{Rng, Time};
#[cfg(feature = "save")]
use crate::time::TimeSave;
#[cfg(feature = "rewind")]
use crate::time::TimeSnapshot;
use crate::types::Sprite;
use crate::view::View;
#[cfg(feature = "sim-weather")]
use crate::weather::WeatherSim;
#[cfg(all(feature = "save", feature = "sim-weather"))]
use crate::weather::WeatherSave;
#[cfg(feature = "sim-world")]
use crate::world::World;
#[cfg(all(feature = "save", feature = "sim-world"))]
use crate::world::WorldStateSave;
#[cfg(all(feature = "rewind", feature = "sim-world"))]
use crate::world::WorldSnapshot;
use glam::Vec2;

/// Engine-managed `World` subsystem slot (`World` when `sim-world` is enabled; zero-sized
/// no-op adapter when disabled).
#[cfg(feature = "sim-world")]
pub type WorldSlot = World;

/// Zero-sized no-op adapter standing in for `World` when the `sim-world` feature is disabled.
#[cfg(not(feature = "sim-world"))]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WorldSlot;

#[cfg(not(feature = "sim-world"))]
const _: () = assert!(std::mem::size_of::<WorldSlot>() == 0);

#[cfg(not(feature = "sim-world"))]
impl WorldSlot {
    pub fn new() -> Self {
        WorldSlot
    }
}

/// Engine-managed `Actors` subsystem slot (`Actors` when `sim-actors` is enabled; zero-sized
/// no-op adapter allocating zero actor slots when disabled).
#[cfg(feature = "sim-actors")]
pub type ActorsSlot = Actors;

/// Zero-sized no-op adapter standing in for `Actors` when the `sim-actors` feature is disabled.
#[cfg(not(feature = "sim-actors"))]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ActorsSlot;

#[cfg(not(feature = "sim-actors"))]
const _: () = assert!(std::mem::size_of::<ActorsSlot>() == 0);

#[cfg(not(feature = "sim-actors"))]
impl ActorsSlot {
    pub fn new(_max_actors: usize) -> Self {
        ActorsSlot
    }
}

/// Engine-managed `WeatherSim` subsystem slot (`WeatherSim` when `sim-weather` is enabled;
/// zero-sized no-op adapter when disabled).
#[cfg(feature = "sim-weather")]
pub type WeatherSlot = WeatherSim;

/// Zero-sized no-op adapter standing in for `WeatherSim` when the `sim-weather` feature is disabled.
#[cfg(not(feature = "sim-weather"))]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WeatherSlot;

#[cfg(not(feature = "sim-weather"))]
const _: () = assert!(std::mem::size_of::<WeatherSlot>() == 0);

#[cfg(not(feature = "sim-weather"))]
impl WeatherSlot {
    pub fn new(_seed: u64) -> Self {
        WeatherSlot
    }

    pub fn is_on(&self) -> bool {
        false
    }
}

/// All snapshottable CPU simulation subsystems owned by an `Engine`.
///
/// Owns `World`, `Actors`, and `WeatherSim` (each collapsing to a zero-sized no-op adapter when
/// its Cargo feature `sim-world`, `sim-actors`, or `sim-weather` is disabled) plus `time`, `rng`,
/// `wind`, `lights`, and `fx` directly (with zero `Renderer`, GPU, or Lua dependency).
pub struct SimState {
    pub time: Time,
    pub rng: Rng,
    pub weather: WeatherSlot,
    /// Deterministic wind vector (`Settings::wind` mirrors this when rendering; with the weather
    /// off, a game may set either `sim.wind` or `ctx.gfx.settings.wind`).
    pub wind: Vec2,
    pub actors: ActorsSlot,
    /// Lights placed in the world (`SimState::lights`, reached as `ctx.lights`).
    pub lights: Lights,
    pub fx: FxPool,
    /// Destructible terrain, tile maps, Moving Solids, sky line, walk map, pathfinding, and
    /// Level state (`SimState::world`, reached as `ctx.world`).
    pub world: WorldSlot,
}

/// Snapshot of the engine-managed CPU simulation state at one moment (excluding the game's
/// own `G` and Lua `Scripts`).
#[cfg(feature = "rewind")]
pub struct SimSnapshot {
    time: TimeSnapshot,
    rng: Rng,
    /// The weather, climate table included: one copy.
    #[cfg(feature = "sim-weather")]
    weather: crate::weather::Core,
    /// `SimState::wind` (synced with `Settings::wind`): with the weather off it is the game's,
    /// and the terrain feels it.
    wind: Vec2,
    #[cfg(feature = "sim-actors")]
    actors: ActorsSnapshot,
    /// The placed lights: the slots ever used, at most 256.
    lights: Lights,
    fx: FxPool,
    /// Self-contained world snapshot (`World::save_snapshot` / `World::restore_snapshot`).
    #[cfg(feature = "sim-world")]
    world: WorldSnapshot,
}

#[cfg(feature = "rewind")]
impl Clone for SimSnapshot {
    fn clone(&self) -> Self {
        SimSnapshot {
            time: self.time,
            rng: self.rng,
            #[cfg(feature = "sim-weather")]
            weather: self.weather,
            wind: self.wind,
            #[cfg(feature = "sim-actors")]
            actors: self.actors.clone(),
            lights: self.lights.clone(),
            fx: self.fx.clone(),
            #[cfg(feature = "sim-world")]
            world: self.world.clone(),
        }
    }

    /// Overwrites this snapshot in-place from `from`, reusing warm allocations.
    fn clone_from(&mut self, from: &Self) {
        self.time = from.time;
        self.rng = from.rng;
        #[cfg(feature = "sim-weather")]
        {
            self.weather = from.weather;
        }
        self.wind = from.wind;
        #[cfg(feature = "sim-actors")]
        self.actors.clone_from(&from.actors);
        self.lights.clone_from(&from.lights);
        from.fx.save(&mut self.fx);
        #[cfg(feature = "sim-world")]
        self.world.clone_from(&from.world);
    }
}

#[cfg(feature = "rewind")]
impl SimSnapshot {
    /// The game tick at the moment this snapshot was taken.
    pub fn tick(&self) -> u64 {
        self.time.tick()
    }

    /// The ticks played at the moment this snapshot was taken.
    pub fn played(&self) -> u64 {
        self.time.played()
    }

    /// The saved clock and bubble state.
    pub fn time(&self) -> &TimeSnapshot {
        &self.time
    }

    #[doc(hidden)]
    pub fn set_wind(&mut self, wind: Vec2) {
        self.wind = wind;
    }
}

/// Complete, self-contained pure-CPU save of a [`SimState`], composing every enabled deterministic
/// simulation and world subsystem with zero `Renderer` or GPU dependency.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq)]
pub struct SimSave {
    pub time: TimeSave,
    pub rng_state: u64,
    #[cfg(feature = "sim-actors")]
    pub actors: ActorsSave,
    pub fx: FxSave,
    pub lights: LightsSave,
    #[cfg(feature = "sim-weather")]
    pub weather: WeatherSave,
    /// Authoritative simulation wind vector.
    pub wind: [f32; 2],
    /// Self-contained world save (`World::to_save`).
    #[cfg(feature = "sim-world")]
    pub world: WorldStateSave,
    #[cfg(not(feature = "sim-world"))]
    pub level: Option<LevelSave>,
    #[cfg(not(feature = "sim-world"))]
    pub view: View,
}

#[cfg(feature = "save")]
impl SimSave {
    /// Saved Level metadata, if the save was taken inside a Level.
    pub fn level(&self) -> Option<&LevelSave> {
        #[cfg(feature = "sim-world")]
        {
            self.world.level.as_ref()
        }
        #[cfg(not(feature = "sim-world"))]
        {
            self.level.as_ref()
        }
    }

    /// The [`View`] of the world this save was taken from.
    pub fn view(&self) -> View {
        #[cfg(feature = "sim-world")]
        {
            self.world.view
        }
        #[cfg(not(feature = "sim-world"))]
        {
            self.view
        }
    }

    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        #[allow(unused_mut)]
        let mut total = std::mem::size_of::<SimSave>() + self.fx.approx_bytes() + self.lights.approx_bytes();
        #[cfg(feature = "sim-actors")]
        {
            total += self.actors.approx_bytes();
        }
        #[cfg(feature = "sim-world")]
        {
            total += self.world.approx_bytes();
        }
        #[cfg(not(feature = "sim-world"))]
        {
            total += self.level.as_ref().map_or(0, LevelSave::approx_bytes);
        }
        total
    }
}

impl SimState {
    /// Builds a fresh CPU simulation state with no GPU or `Renderer`.
    pub fn new(tick_rate: u32, seed: u64, max_actors: usize) -> SimState {
        SimState {
            time: Time::new(tick_rate),
            rng: Rng::new(seed),
            weather: WeatherSlot::new(seed),
            wind: Vec2::ZERO,
            actors: ActorsSlot::new(max_actors),
            lights: Lights::default(),
            fx: FxPool::new(),
            world: WorldSlot::new(),
        }
    }

    /// The same new state with its empty world looked at this way (`World::in_view`). The
    /// engine calls it once, with `Config::view`, before the game's boot closure makes
    /// anything. Without the `sim-world` feature there is no world and it changes nothing.
    pub fn in_view(self, view: View) -> SimState {
        #[cfg(feature = "sim-world")]
        return SimState { world: World::in_view(view), ..self };
        #[cfg(not(feature = "sim-world"))]
        {
            let _ = view;
            self
        }
    }

    /// How the world is looked at: `World::view`, or the side view without `sim-world`.
    pub fn view(&self) -> View {
        #[cfg(feature = "sim-world")]
        {
            self.world.view()
        }
        #[cfg(not(feature = "sim-world"))]
        View::Side
    }

    /// Refuses a save taken in the other view. The save cannot win, as a saved tick rate
    /// does: the level, the actors and the scripts of the running game were made for its view.
    #[cfg(feature = "save")]
    pub fn check_view(&self, saved: View) -> Result<(), String> {
        if saved == self.view() {
            return Ok(());
        }
        Err(format!("the save was taken in a world of view {saved:?}, and this world's view is {:?}", self.view()))
    }

    /// Removes everything a level owns in deterministic CPU state (GLOSSARY "Level"):
    /// - `world`: clears `level`, unloads every tile map, removes `terrain`, clears `solids`,
    ///   clears `waves`, and invalidates spatial caches (`World::leave_level`),
    /// - `actors`: removes every actor not marked `Actor::survives_level` (`Actors::leave_level`),
    /// - `lights`: clears placed lights (`Lights::clear`),
    /// - `fx`: clears timed effects while keeping any running screen transition (`FxPool::clear_effects`).
    ///
    /// Leaves game-owned state untouched: clocks, RNG, time bubbles, weather, wind, surviving
    /// actors, and running screen transitions. Returns the unloaded tile maps' `(index, sprites)`
    /// so a `Renderer` can drop their GPU slots and free their atlas sprites (`Renderer::leave_level`).
    pub fn leave_level(&mut self) -> Vec<(usize, Vec<Sprite>)> {
        #[cfg(feature = "sim-world")]
        let unloaded = self.world.leave_level();
        #[cfg(not(feature = "sim-world"))]
        let unloaded = Vec::new();
        #[cfg(feature = "sim-actors")]
        self.actors.leave_level();
        self.lights.clear();
        self.fx.clear_effects();
        unloaded
    }

    /// Allocates a snapshot of all deterministic CPU simulation and world state.
    #[cfg(feature = "rewind")]
    pub fn snapshot(&self) -> SimSnapshot {
        let mut snapshot = SimSnapshot {
            time: TimeSnapshot::default(),
            rng: self.rng,
            #[cfg(feature = "sim-weather")]
            weather: self.weather.state,
            wind: self.wind,
            #[cfg(feature = "sim-actors")]
            actors: ActorsSnapshot::default(),
            lights: Lights::default(),
            fx: FxPool::new(),
            #[cfg(feature = "sim-world")]
            world: WorldSnapshot::default(),
        };
        self.save(&mut snapshot);
        snapshot
    }

    /// Overwrites `into` with all snapshotted simulation and world state in-place, reusing
    /// warm allocations (Rule R4).
    #[cfg(feature = "rewind")]
    pub fn save(&self, into: &mut SimSnapshot) {
        into.time = self.time.save();
        into.rng = self.rng;
        #[cfg(feature = "sim-weather")]
        {
            into.weather = self.weather.state;
        }
        into.wind = self.wind;
        #[cfg(feature = "sim-actors")]
        self.actors.save(&mut into.actors);
        into.lights.clone_from(&self.lights);
        self.fx.save(&mut into.fx);
        #[cfg(feature = "sim-world")]
        self.world.save_snapshot(&mut into.world);
    }

    /// Whether the world's terrain, tile maps, Moving Solids, and Level state can still be
    /// taken back to how they were in `from`: their edit logs reach that far, and none was
    /// created, reloaded, or replaced by a level entry since. Allocates nothing, for the
    /// checks a rewind ring makes every tick (rule R4).
    #[cfg(feature = "rewind")]
    pub fn can_restore(&self, from: &SimSnapshot) -> bool {
        #[cfg(feature = "sim-world")]
        {
            self.world.can_restore_snapshot(&from.world)
        }
        #[cfg(not(feature = "sim-world"))]
        {
            let _ = from;
            true
        }
    }

    /// Validates world edit logs first so that on error nothing is mutated, then restores
    /// world and CPU simulation state in-place from `from`.
    #[cfg(feature = "rewind")]
    pub fn restore(&mut self, from: &SimSnapshot) -> Result<(), String> {
        self.restore_inner(from, false)
    }

    /// Validates world edit logs first so that on error nothing is mutated, then restores
    /// world and CPU simulation state for a gameplay rewind, preserving `time.played()`,
    /// `time.is_rewinding()`, and `time.rewind_speed()`.
    #[cfg(feature = "rewind")]
    pub fn restore_rewind(&mut self, from: &SimSnapshot) -> Result<(), String> {
        self.restore_inner(from, true)
    }

    #[cfg(feature = "rewind")]
    fn restore_inner(&mut self, from: &SimSnapshot, keep_play_clock: bool) -> Result<(), String> {
        #[cfg(feature = "sim-world")]
        {
            let tile_clock = self.time.tile_clock_ms_for(&from.time);
            self.world.restore_snapshot(&from.world, tile_clock)?;
        }
        self.wind = from.wind;
        if keep_play_clock {
            self.time.restore_rewind(&from.time);
        } else {
            self.time.restore(&from.time);
        }
        self.rng = from.rng;
        #[cfg(feature = "sim-weather")]
        {
            self.weather.state = from.weather;
        }
        #[cfg(feature = "sim-actors")]
        self.actors.restore(&from.actors);
        self.lights.clone_from(&from.lights);
        from.fx.save(&mut self.fx);
        Ok(())
    }

    /// Captures a complete pure-CPU [`SimSave`] of every enabled deterministic simulation and world
    /// subsystem without requiring a `Renderer` or GPU.
    #[cfg(feature = "save")]
    pub fn to_save<'a>(&self, sheet_name: impl Fn(SheetId) -> Option<&'a str>) -> Result<SimSave, String> {
        self.to_save_with_wind(self.wind, sheet_name, |_| None)
    }

    /// Like [`SimState::to_save`], substituting `wind` and a sprite-to-sheet lookup (used by
    /// `Engine::save_world_cpu`).
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn to_save_with_wind<'a>(
        &self,
        wind: Vec2,
        sheet_name: impl Fn(SheetId) -> Option<&'a str>,
        sprite_frame: impl Fn(Sprite) -> Option<(&'a str, u16)>,
    ) -> Result<SimSave, String> {
        #[cfg(not(feature = "sim-actors"))]
        let _ = sheet_name;
        let time = self.time.to_save();
        #[cfg(feature = "sim-actors")]
        let actors = self.actors.to_save(sheet_name)?;
        let fx = self.fx.to_save(sprite_frame);
        let lights = self.lights.to_save();
        #[cfg(feature = "sim-weather")]
        let weather = self.weather.to_save();
        #[cfg(feature = "sim-world")]
        let world = self.world.to_save();
        Ok(SimSave {
            time,
            rng_state: self.rng.state(),
            #[cfg(feature = "sim-actors")]
            actors,
            fx,
            lights,
            #[cfg(feature = "sim-weather")]
            weather,
            wind: wind.to_array(),
            #[cfg(feature = "sim-world")]
            world,
            #[cfg(not(feature = "sim-world"))]
            level: None,
            #[cfg(not(feature = "sim-world"))]
            view: self.view(),
        })
    }

    /// Phase 1 validation: validates all non-tilemap simulation and world state without mutating
    /// any live state (rule R10). Runs before entering a saved Level.
    #[cfg(feature = "save")]
    pub fn check_save_core(&self, save: &SimSave, find_sheet: impl Fn(&str) -> Option<SheetId>) -> Result<(), String> {
        self.check_save_core_with_sprites(save, find_sheet, SpriteRefSave::by_id)
    }

    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn check_save_core_with_sprites(
        &self,
        save: &SimSave,
        find_sheet: impl Fn(&str) -> Option<SheetId>,
        find_sprite: impl Fn(&SpriteRefSave) -> Option<Sprite>,
    ) -> Result<(), String> {
        #[cfg(not(feature = "sim-actors"))]
        let _ = find_sheet;
        Time::check_save(&save.time)?;
        if !save.wind[0].is_finite() || !save.wind[1].is_finite() {
            return Err(format!("sim save has non-finite wind {:?}", save.wind));
        }
        #[cfg(feature = "sim-actors")]
        self.actors.check_save(&save.actors, find_sheet)?;
        FxPool::check_save(&save.fx, find_sprite)?;
        Lights::check_save(&save.lights)?;
        #[cfg(feature = "sim-weather")]
        WeatherSim::check_save(&save.weather)?;
        #[cfg(feature = "sim-world")]
        self.world.check_save_core(&save.world)?;
        #[cfg(not(feature = "sim-world"))]
        {
            self.check_view(save.view)?;
            if save.level.is_some() {
                return Err("world save names a Tiled level, but this build was compiled without the 'tiled' feature".into());
            }
        }
        Ok(())
    }

    /// Phase 2 validation: validates saved tilemap payloads against the currently loaded tilemaps
    /// without mutating any live state (rule R10). For saves with a Level, run after entering it.
    #[cfg(feature = "save")]
    pub fn check_tilemaps(&self, save: &SimSave) -> Result<(), String> {
        #[cfg(feature = "sim-world")]
        {
            self.world.check_tilemaps(&save.world)
        }
        #[cfg(not(feature = "sim-world"))]
        {
            let _ = save;
            Ok(())
        }
    }

    /// Full two-phase validation (`check_save_core` then `check_tilemaps`) without mutating any
    /// live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(&self, save: &SimSave, find_sheet: impl Fn(&str) -> Option<SheetId>) -> Result<(), String> {
        self.check_save_core(save, find_sheet)?;
        self.check_tilemaps(save)
    }

    /// Validates a [`SimSave`] first and then atomically restores every deterministic CPU
    /// simulation and world subsystem in place (rule R10). On error, live state is untouched.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &SimSave, find_sheet: impl Fn(&str) -> Option<SheetId>) -> Result<(), String> {
        self.check_save(save, &find_sheet)?;
        self.load_save_validated(save, find_sheet);
        Ok(())
    }

    /// Restores a [`SimSave`] that has already passed both [`SimState::check_save_core`] and
    /// [`SimState::check_tilemaps`].
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn load_save_validated(&mut self, save: &SimSave, find_sheet: impl Fn(&str) -> Option<SheetId>) {
        self.load_save_validated_with_sprites(save, find_sheet, SpriteRefSave::by_id);
    }

    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn load_save_validated_with_sprites(
        &mut self,
        save: &SimSave,
        find_sheet: impl Fn(&str) -> Option<SheetId>,
        find_sprite: impl Fn(&SpriteRefSave) -> Option<Sprite>,
    ) {
        #[cfg(not(feature = "sim-actors"))]
        let _ = find_sheet;
        self.time.load_save(&save.time);
        self.rng = Rng::from_state(save.rng_state);
        #[cfg(feature = "sim-actors")]
        self.actors.load_save(&save.actors, find_sheet);
        self.fx.load_save(&save.fx, find_sprite);
        self.lights.load_save(&save.lights);
        #[cfg(feature = "sim-weather")]
        self.weather.load_save(&save.weather);
        self.wind = Vec2::from_array(save.wind);
        #[cfg(feature = "sim-world")]
        self.world.load_save_validated(&save.world, self.time.tile_clock_ms());
    }

    /// Adds all snapshotted CPU simulation and world state to `hash`.
    pub fn hash_into(&self, hash: &mut StateHash) {
        self.hash_into_with_wind(self.wind, hash);
    }

    /// Like `hash_into`, substituting `wind` (used by `Engine::state_hash` when a caller edited
    /// `renderer.settings.wind` between ticks).
    #[doc(hidden)]
    pub fn hash_into_with_wind(&self, wind: Vec2, hash: &mut StateHash) {
        self.time.hash_into(hash);
        self.rng.hash_into(hash);
        hash.write_pod(&wind.to_array());
        #[cfg(feature = "sim-actors")]
        self.actors.hash_into(hash);
        self.lights.hash_into(hash);
        self.fx.hash_into(hash);
        #[cfg(feature = "sim-weather")]
        self.weather.hash_into(hash);
        #[cfg(feature = "sim-world")]
        self.world.hash_into(hash);
    }

    /// One 64-bit hash of all deterministic CPU simulation and world state.
    pub fn state_hash(&self) -> u64 {
        let mut hash = StateHash::new();
        self.hash_into(&mut hash);
        hash.finish()
    }
}

#[cfg(all(test, feature = "save", feature = "sim-world", feature = "sim-actors", feature = "sim-weather"))]
mod tests {
    use super::*;
    use crate::actors::Actor;
    use crate::assets::Anim;
    use crate::bubbles::BubbleShape;
    use crate::color::Color;
    use crate::types::{Light, Sprite};
    use crate::weather::{Climate, WeatherState};
    use crate::world::fields::Field;
    use crate::world::materials::Material;
    use crate::world::terrain::FragmentSettings;
    use crate::world::tilemap::{LayerDesc, encode_cell};
    use glam::{IVec2, UVec2};
    #[cfg(feature = "tiled")]
    use std::path::PathBuf;

    #[test]
    fn sim_state_pure_cpu_save_validate_and_load_round_trips_all_subsystems() {
        let hero_sheet = SheetId(0);
        let sheet_name = |sid: SheetId| (sid == hero_sheet).then_some("hero");
        let find_sheet = |name: &str| (name == "hero").then_some(hero_sheet);

        let mut src = SimState::new(60, 42, 32);
        src.time.tick = 123;
        src.time.set_scale(0.5);
        src.time.hitstop(2);
        src.time.pause_world(true);
        src.time.bubble(1, BubbleShape::circle(Vec2::new(8.0, 12.0), 16.0), 0.25);
        let _ = src.rng.next_u32();
        src.weather.set_climate(Climate::stormy());
        src.weather.force(WeatherState::Storm, 10);
        src.weather.step(60);
        src.wind = Vec2::new(1.75, -0.5);

        let mut hero = Actor::at(Vec2::new(14.0, 22.0));
        hero.sheet = Some(hero_sheet);
        hero.anim = Anim::range(0, 3);
        let hero_id = src.actors.spawn(hero).unwrap();
        let torch_id = src.lights.place(Light::point(Vec2::new(10.0, 10.0), 28.0)).unwrap();
        src.fx.shockwave(Vec2::new(16.0, 16.0), 24.0, 3.0, 12);
        src.fx.flash(Vec2::ZERO, 20.0, Color::WHITE, 1.5, 8);

        let terrain = src.world.create_terrain(48, 32, Vec2::ZERO, 10);
        terrain.generate_materials(|x, y| match (x, y) {
            (_, 24..) => Some(([90, 80, 70, 255], Material::Rock)),
            (18..22, 8..12) => Some(([210, 185, 110, 255], Material::Sand)),
            _ => None,
        });
        terrain.set_fragments(Some(FragmentSettings::default()));
        terrain.fields.set(Field::Heat, 20, 10, 90);

        let mut cells = vec![0u32; 4 * 4];
        cells[5] = encode_cell(Some(Sprite::WHITE), 0, true);
        #[cfg(feature = "tiled")]
        let map_idx = {
            use crate::level::MountedMap;
            use crate::world::tilemap::Tilemap;
            let map = Tilemap::new(
                Vec2::ZERO,
                (4, 4),
                (8, 8),
                vec![LayerDesc { name: "walls".into(), layer: 12, cells: cells.clone(), ..Default::default() }],
                Vec::new(),
            );
            src.world.begin_level(
                PathBuf::from("levels/cave.tmj"),
                "west".into(),
                None,
                None,
                &[],
                vec![MountedMap { path: PathBuf::from("levels/cave.tmj"), origin: Vec2::ZERO, slot: None, tilemap: map }],
            )[0]
        };
        #[cfg(not(feature = "tiled"))]
        let map_idx = src.world.add_tilemap(
            Vec2::ZERO,
            (4, 4),
            (8, 8),
            vec![LayerDesc { name: "walls".into(), layer: 12, cells: cells.clone(), ..Default::default() }],
            Vec::new(),
        );
        let solid_id = src.world.solids.add_box(IVec2::new(28, 12), UVec2::new(6, 6)).unwrap();
        src.world.solids.set_velocity(solid_id, Vec2::new(0.5, 0.0));
        src.world.wave(Vec2::new(16.0, 24.0), 2.5, 28.0);
        src.world.waves.tick(src.time.bubbles());

        let expected_hash = src.state_hash();
        let save = src.to_save(sheet_name).expect("pure-CPU SimState::to_save should succeed");
        assert!(save.approx_bytes() > std::mem::size_of::<SimSave>());
        assert_eq!(save.wind, [1.75, -0.5]);
        #[cfg(feature = "tiled")]
        assert_eq!(save.world.level, Some(LevelSave { path: "levels/cave.tmj".into(), entry: "west".into(), stream: None, maps: Vec::new() }));
        #[cfg(not(feature = "tiled"))]
        assert_eq!(save.world.level, None);

        // Fresh destination SimState with a matching tilemap slot (as after entering the level)
        // and different live state across every subsystem.
        let mut dst = SimState::new(60, 999, 32);
        dst.time.tick = 5;
        dst.wind = Vec2::new(-3.0, 2.0);
        dst.world.add_tilemap(
            Vec2::ZERO,
            (4, 4),
            (8, 8),
            vec![LayerDesc { name: "walls".into(), layer: 12, cells: vec![0u32; 16], ..Default::default() }],
            Vec::new(),
        );
        assert_ne!(dst.state_hash(), expected_hash);

        // Atomic validation failures leave destination state completely untouched.
        let before_invalid = dst.state_hash();
        assert!(dst.load_save(&save, |_| None).is_err(), "missing sheet name must fail");
        assert_eq!(dst.state_hash(), before_invalid);

        let mut bad_wind = save.clone();
        bad_wind.wind = [f32::NAN, 0.0];
        assert!(dst.load_save(&bad_wind, find_sheet).is_err(), "non-finite wind must fail");
        assert_eq!(dst.state_hash(), before_invalid);

        let mut bad_time = save.clone();
        bad_time.time.tick_rate = 0;
        assert!(dst.load_save(&bad_time, find_sheet).is_err(), "invalid time must fail");
        assert_eq!(dst.state_hash(), before_invalid);

        let mut bad_waves = save.clone();
        bad_waves.world.waves.impulses[0].radius = -1.0;
        assert!(dst.load_save(&bad_waves, find_sheet).is_err(), "invalid wave impulse must fail");
        assert_eq!(dst.state_hash(), before_invalid);

        // Valid load restores every deterministic subsystem bit-for-bit.
        dst.check_save(&save, find_sheet).expect("valid SimSave passes check_save");
        dst.load_save(&save, find_sheet).expect("valid SimSave loads cleanly");
        assert_eq!(dst.state_hash(), expected_hash);
        assert_eq!(dst.time.tick, 123);
        assert_eq!(dst.time.scale(), 0.5);
        assert!(dst.time.world_paused());
        assert_eq!(dst.time.rate_at(Vec2::new(8.0, 12.0)), 0.25);
        assert_eq!(dst.wind, Vec2::new(1.75, -0.5));
        assert!(dst.actors.alive(hero_id));
        assert!(dst.lights.get(torch_id).is_some());
        assert_eq!(dst.fx.active(), 2);
        assert_eq!(dst.world.tilemaps[map_idx].cell(0, 1, 1), cells[5]);
        assert_eq!(dst.world.solids.get(solid_id).unwrap().pos, IVec2::new(28, 12));
        assert_eq!(dst.world.waves, src.world.waves);
        assert_eq!(dst.world.terrain.as_ref().unwrap().fields.get(Field::Heat, 20, 10), 90);
    }
}
