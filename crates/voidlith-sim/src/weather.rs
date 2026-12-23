//! The weather's simulation, `WeatherSim` (SPEC.md section 15.5): seven
//! smoothed readings that change by themselves, by a climate, and that everything else
//! reads, and what the weather does to the world. No rendering: what it looks like is
//! `crate::world::weather_look`, which reads it once a tick.
//!
//! A climate is a table of four states, `Clear`, `Cloudy`, `Rain` and `Storm`. Each state
//! is a set of targets for the readings and a range for how long it lasts; when its time
//! is up the next is drawn by the table's weights. The readings move toward the targets
//! of the state they are in, each at its own pace, with a slow wobble, so that rain builds
//! up and dies away. Rain is capped by cloud cover and storm by rain, so the sky darkens
//! before rain starts and rain stops before the sky clears.
//!
//! The climate also has a temperature, colder at night. The air's temperature
//! follows it slowly, and gives the seventh reading, `cold`, and the ambient heat the
//! engine gives the terrain's materials. Where it is cold enough, rain falls as snow.
//!
//! What it does to the world it does to a `World`, deterministically, from the readings,
//! the focus and the tick: rain probes cast down the way the rain falls, and
//! where they land the rain puts out fire, soaks the ground, adds water and snow within a
//! budget and boils to steam on hot ground (47); clear weather evaporates
//! that water, wind drifts lying snow, and ground strikes land on the highest open ground.
//! The engine runs it with `before_update` and `after_update`.
//! The whole state, the climate table included, is plain data (`Core`), copied
//! into engine snapshots and added to the state hash. It is off by default and then costs
//! one test a tick.

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::time::Rng;
pub use crate::wind::{GUST_LENGTH, GUST_SPEED, gust_tick, unit, wind_at};
#[cfg(feature = "sim-world")]
use crate::world::World;
#[cfg(feature = "sim-world")]
use crate::world::fields::Field;
#[cfg(feature = "sim-world")]
use crate::world::floor;
#[cfg(feature = "sim-world")]
use crate::world::materials::Material;
#[cfg(feature = "sim-world")]
use crate::world::waves::WaveImpulse;

/// The most rain probes cast in a tick, at a downpour.
pub const MAX_PROBES: usize = 32;
/// The heat at or above which rain on terrain turns to steam: the heat water boils at.
pub const STEAM_HEAT: u8 = 18;
/// Middle-depth fall speeds (pixels a tick in still air) used to slant deterministic rain
/// and snow probes, matching `RainLook::default().fall[1]` and `RainLook::snow().fall[1]`.
pub const RAIN_FALL_SPEED: f32 = 3.0;
pub const SNOW_FALL_SPEED: f32 = 0.6;

/// Deterministic storm `FxPool` defaults emitted by `step_sim` for `WeatherEvent::Thunder`
/// and ground `WeatherEvent::Lightning` (SPEC.md section 15.5).
pub const THUNDER_RING: f32 = 2.0;
pub const THUNDER_TICKS: u32 = 50;
pub const THUNDER_SHAKE: f32 = 1.5;
pub const STORM_FLASH_COLOUR: Color = Color::linear(0.8, 0.85, 1.0);
pub const STORM_FLASH_RADIUS: f32 = 200.0;
pub const STORM_FLASH_INTENSITY: f32 = 1.8;
pub const STORM_FLASH_TICKS: u32 = 12;

/// Configuration for deterministic storm `FxPool` impulses emitted on `WeatherEvent::Thunder`
/// and ground `WeatherEvent::Lightning` (SPEC.md section 15.5).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StormFx {
    pub thunder_ring: f32,
    pub thunder_ticks: u32,
    pub thunder_shake: f32,
    pub flash_colour: Color,
    pub flash_intensity: f32,
}

impl Default for StormFx {
    fn default() -> Self {
        Self {
            thunder_ring: THUNDER_RING,
            thunder_ticks: THUNDER_TICKS,
            thunder_shake: THUNDER_SHAKE,
            flash_colour: STORM_FLASH_COLOUR,
            flash_intensity: STORM_FLASH_INTENSITY,
        }
    }
}

/// Emits deterministic thunder shockwaves, thunder screen shake, and ground-strike point
/// flashes into `fx` for `weather.events()`, using deterministic view geometry (`centre`, `half`)
/// and [`StormFx::default`].
pub fn emit_storm_fx(weather: &WeatherSim, centre: Vec2, half: Vec2, fx: &mut crate::fx::FxPool) {
    emit_storm_fx_with(weather, centre, half, StormFx::default(), fx);
}

/// Emits thunder shockwaves, thunder screen shake, and ground-strike point flashes into `fx`
/// for `weather.events()` with caller-specified [`StormFx`] strengths and view bounds.
pub fn emit_storm_fx_with(weather: &WeatherSim, centre: Vec2, half: Vec2, storm: StormFx, fx: &mut crate::fx::FxPool) {
    for event in weather.events() {
        if let WeatherEvent::Thunder { loudness, pos, .. } = *event {
            let side = if pos.x < centre.x { -1.0 } else { 1.0 };
            let from = Vec2::new(centre.x + side * (half.x + 24.0), centre.y);
            let across = half.x * 2.0 + 48.0 + half.y;
            fx.shockwave(from, across, storm.thunder_ring * loudness, storm.thunder_ticks);
            fx.shake(storm.thunder_shake * loudness, storm.thunder_ticks / 2);
        }
        if let WeatherEvent::Lightning { pos, ground: true } = *event {
            fx.flash(pos, STORM_FLASH_RADIUS, storm.flash_colour, storm.flash_intensity, STORM_FLASH_TICKS);
        }
    }
}

/// Where a probe of rain stopped.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RainHit {
    /// The world position where it stopped: the first solid pixel or water on its way.
    pub pos: Vec2,
    /// Whether it fell into water.
    pub water: bool,
}

/// What the rain does to the world. `WeatherSim::rainfall`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rainfall {
    /// The most water pixels the rain may have added at once; past it, rain adds none. 0
    /// adds none at all.
    pub max_rain_cells: u32,
    /// The chance that a probe hit adds a pixel of water, at `rain` 1; less in less rain.
    pub water_chance: f32,
    /// The moisture a probe hit adds to each pixel round it, within a pixel and a half,
    /// that soaks up water. 0 wets nothing.
    pub soak: u8,
    /// Does rain put out the burning pixels it lands on?
    pub puts_out_fire: bool,
    /// How fast water evaporates in clear weather: the share of `MAX_PROBES` cast each tick
    /// to look for exposed water, times (1 - `rain`) times (1 - `cover`).
    pub evaporation: f32,
    /// The chance that a probe hit adds a pixel of snow, at `rain` 1 all falling as snow;
    /// less in less snow. Snow counts against `max_rain_cells` as water does. 0 adds none.
    pub snow_chance: f32,
    /// How often the wind blows lying snow along: the share of `MAX_PROBES` cast each tick
    /// to look for snow open to the sky, at a wind of a pixel a tick, and in proportion to
    /// the wind up to twice that. 0 blows none.
    pub drift: f32,
}

/// How far upwind, in pixels, something higher shelters lying snow from the wind: a wall
/// shelters the snow behind it out to twice its height, up to this far.
pub const SHELTER: i32 = 12;

impl Default for Rainfall {
    fn default() -> Rainfall {
        Rainfall { max_rain_cells: 20_000, water_chance: 0.25, soak: 48, puts_out_fire: true, evaporation: 0.125, snow_chance: 0.08, drift: 0.5 }
    }
}

/// What a ground strike does to the world. `WeatherSim::strikes`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Strikes {
    /// How far to each side of where a strike falls it looks for the highest open ground,
    /// in pixels, so towers and treetops draw it. 48.
    pub reach: f32,
    /// The strength of its discharge into the terrain, 0 to 255 (`Terrain::discharge`). 255.
    pub strength: u8,
    /// The heat it leaves round the point struck (`Terrain::heat_circle`), and how far. 100
    /// within 2 pixels.
    pub heat: u8,
    pub heat_radius: f32,
    /// How far it scorches the ground round the point struck (`Terrain::scorch_circle`), at
    /// half strength. 3.
    pub scorch: f32,
}

impl Default for Strikes {
    fn default() -> Self {
        Strikes { reach: 48.0, strength: 255, heat: 100, heat_radius: 2.0, scorch: 3.0 }
    }
}

/// The seven readings.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Readings {
    /// Cloud cover, 0 to 1.
    pub cover: f32,
    /// Rain rate, 0 to 1: 0.2 is drizzle, 1 a downpour. Never more than cover allows.
    pub rain: f32,
    /// Mean air speed, in pixels a tick: 0.3 a breeze, 1.2 strong, 2.5 a storm.
    pub wind: Vec2,
    /// How much the wind varies round its mean, 0 to 1.
    pub gust: f32,
    /// Electrical activity, 0 to 1: how often lightning strikes. Never more than rain allows.
    pub storm: f32,
    /// How wet exposed surfaces are, 0 to 1: rises with rain, falls when dry, faster in wind.
    pub wetness: f32,
    /// How cold the air is, 0 to 1: 0 at 16 °C or warmer, 0.5 at 0 °C, where water
    /// freezes, and 1 at -16 °C or colder (`cold_of`). From 0.45 (1.6 °C) some of the rain
    /// falls as snow, and from 0.5 all of it (`snow_share`).
    pub cold: f32,
}

/// The temperature at which `cold` is 0, and how many degrees colder it is 1, in °C.
pub const COLD_ZERO: f32 = 16.0;
pub const COLD_SPAN: f32 = 32.0;
/// `cold` from which some rain falls as snow, and from which all of it does.
pub const SNOW_FROM: f32 = 0.45;
pub const SNOW_ALL: f32 = 0.5;

/// The reading `cold` for a temperature in °C.
pub fn cold_of(celsius: f32) -> f32 {
    ((COLD_ZERO - celsius) / COLD_SPAN).clamp(0.0, 1.0)
}

/// The temperature in °C a reading of `cold` stands for; 16 °C for 0, however warm it was.
pub fn celsius_of(cold: f32) -> f32 {
    COLD_ZERO - cold.clamp(0.0, 1.0) * COLD_SPAN
}

/// The share of the rain that falls as snow at `cold`: 0 up to `SNOW_FROM`, 1 from
/// `SNOW_ALL`, and in between a straight line, sleet.
pub fn snow_share(cold: f32) -> f32 {
    ((cold - SNOW_FROM) / (SNOW_ALL - SNOW_FROM)).clamp(0.0, 1.0)
}

/// The heat of the materials' scale (SPEC 13.3: steps of 8 °C from -40 °C) for a
/// temperature in °C, not rounded: 16 °C is 7, 0 °C is 5.
pub fn heat_of(celsius: f32) -> f32 {
    ((celsius + 40.0) / 8.0).clamp(0.0, 255.0)
}

/// A state of the weather: a set of targets in the climate table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum WeatherState {
    Clear = 0,
    Cloudy = 1,
    Rain = 2,
    Storm = 3,
}

impl WeatherState {
    pub const ALL: [WeatherState; 4] = [WeatherState::Clear, WeatherState::Cloudy, WeatherState::Rain, WeatherState::Storm];

    fn from_index(i: u32) -> WeatherState {
        WeatherState::ALL[(i as usize).min(3)]
    }
}

/// What a state aims for and how long it lasts.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct StateRow {
    pub cover: f32,
    pub rain: f32,
    /// The wind it aims for, to the right (below 0 to the left), in pixels a tick.
    pub wind: f32,
    pub gust: f32,
    pub storm: f32,
    /// The shortest and longest it lasts, in ticks.
    pub min_ticks: u32,
    pub max_ticks: u32,
    /// The weight of each state that may follow it, in the order of `WeatherState::ALL`.
    pub next: [f32; 4],
}

/// A climate: a row for each state, in the order of `WeatherState::ALL`, and its
/// temperature. Plain data of a fixed size, so it is part of every snapshot.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Climate {
    pub states: [StateRow; 4],
    /// The air's mean temperature over a day, in °C.
    pub temperature: f32,
    /// How much warmer than the mean it is at noon, and colder at midnight, under a clear
    /// sky, in °C, while the day clock runs; full cloud halves it.
    pub day_swing: f32,
}

/// Seconds at 60 ticks a second, in ticks.
const fn secs(s: u32) -> u32 {
    s * 60
}

impl Climate {
    /// Mostly clear or cloudy, with rain now and then and a storm now and again.
    pub fn temperate() -> Climate {
        Climate {
            states: [
                StateRow { cover: 0.1, rain: 0.0, wind: 0.3, gust: 0.2, storm: 0.0, min_ticks: secs(60), max_ticks: secs(180), next: [0.0, 1.0, 0.0, 0.0] },
                StateRow { cover: 0.65, rain: 0.0, wind: 0.5, gust: 0.3, storm: 0.0, min_ticks: secs(40), max_ticks: secs(120), next: [0.45, 0.0, 0.5, 0.05] },
                StateRow { cover: 0.9, rain: 0.6, wind: 0.8, gust: 0.5, storm: 0.1, min_ticks: secs(40), max_ticks: secs(150), next: [0.0, 0.7, 0.0, 0.3] },
                StateRow { cover: 1.0, rain: 1.0, wind: 1.8, gust: 0.8, storm: 1.0, min_ticks: secs(30), max_ticks: secs(90), next: [0.0, 0.2, 0.8, 0.0] },
            ],
            temperature: 16.0,
            day_swing: 4.0,
        }
    }

    /// The temperate table in winter: -8 °C on average, -2 °C at noon and -14 °C at
    /// midnight under a clear sky. Rain falls as snow, and still water freezes at night.
    pub fn wintry() -> Climate {
        Climate { temperature: -8.0, day_swing: 6.0, ..Climate::temperate() }
    }

    /// Storms come often and last.
    pub fn stormy() -> Climate {
        let mut c = Climate::temperate();
        c.states[1].next = [0.1, 0.0, 0.4, 0.5];
        c.states[2].next = [0.0, 0.3, 0.0, 0.7];
        c.states[3].min_ticks = secs(60);
        c.states[3].max_ticks = secs(180);
        c.states[3].next = [0.0, 0.3, 0.7, 0.0];
        c
    }

    /// Clear skies and wind; clouds pass, and rain is rare.
    pub fn dry() -> Climate {
        let mut c = Climate::temperate();
        c.states[0].wind = 0.6;
        c.states[0].gust = 0.4;
        c.states[1].next = [0.9, 0.0, 0.1, 0.0];
        c.states[2].next = [0.0, 1.0, 0.0, 0.0];
        c
    }
}

/// Something the weather did this tick.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum WeatherEvent {
    StateChanged { from: WeatherState, to: WeatherState },
    RainStarted,
    RainStopped,
    /// A lightning strike. A ground strike (`ground` true) landed at `pos`, the top of the
    /// pixel it struck, on the highest open ground near where it fell (the engine decides
    /// this from the sky line, before `update` or, for strikes called during it, after it; `WeatherSim::ground_strike`). A sky flash
    /// (`ground` false) has no bolt; `pos` is only where it was over.
    Lightning { pos: Vec2, ground: bool },
    /// The thunder of an earlier strike arrives, from `pos`, where that strike fell, having
    /// come `distance` pixels: from the focus to a ground strike, or a distance drawn for a
    /// sky flash. It took `distance / SOUND_SPEED` ticks, and is the quieter the further it
    /// came, from 1 near to 0.5 at `SKY_FLASH_DISTANCE`'s far end.
    Thunder { loudness: f32, pos: Vec2, distance: f32 },
}

/// The most events kept in one tick; more are dropped and counted.
pub const MAX_WEATHER_EVENTS: usize = 8;
/// The most strikes whose thunder can be on its way at once.
const MAX_THUNDER: usize = 8;
/// The share of strikes that seek the ground; the rest are sky flashes.
pub const GROUND_SHARE: f32 = 0.7;
/// How far thunder travels in a tick, in pixels: 240 pixels a second at 60 ticks.
pub const SOUND_SPEED: f32 = 4.0;
/// How far away a sky flash's thunder comes from, nearest and furthest, in pixels: a
/// distance drawn between the two, so that some is near and sharp and some far and rolling.
pub const SKY_FLASH_DISTANCE: (f32, f32) = (120.0, 1200.0);

/// Thunder that has come `distance` pixels: how many ticks it took, and how loud it is.
pub fn thunder_by_distance(distance: f32) -> (u64, f32) {
    let delay = (distance.max(0.0) / SOUND_SPEED).round() as u64;
    (delay.max(1), 1.0 - 0.5 * (distance / SKY_FLASH_DISTANCE.1).clamp(0.0, 1.0))
}

/// The pace at which each reading moves toward its target, in seconds (a time constant).
const COVER_SECS: f32 = 20.0;
const RAIN_SECS: f32 = 8.0;
const WIND_SECS: f32 = 10.0;
const GUST_SECS: f32 = 10.0;
const STORM_SECS: f32 = 15.0;
/// The pace at which the air's temperature moves toward the climate's, in seconds.
const TEMPERATURE_SECS: f32 = 20.0;
/// How much colder the air is in a downpour, in °C, and less in less rain.
const RAIN_COOLING: f32 = 2.0;
/// How far past half way to the next step of heat the air must be before the ambient heat
/// moves to it, in steps (1 °C), so that it does not flap between two.
const HEAT_HYSTERESIS: f32 = 0.125;
/// How far each reading wobbles round its target, and how often the wobble picks a new aim.
const WOBBLE: [f32; 5] = [0.05, 0.08, 0.15, 0.1, 0.05];
const WOBBLE_EVERY: u64 = 120;
/// Rain above this starts the rain; below the lower one it has stopped.
const RAIN_ON: f32 = 0.05;
const RAIN_OFF: f32 = 0.02;

/// The whole state of the weather: plain data, so a snapshot is one copy.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Core {
    pub readings: Readings,
    /// The readings before the caps and the wobble: what the smoothing moves.
    smooth: [f32; 5],
    /// The wobble now, and what it is moving toward.
    wobble: [f32; 5],
    wobble_aim: [f32; 5],
    climate: Climate,
    /// 1 while the weather runs.
    on: u32,
    /// 1 while state changes are held; 2 while the readings are fixed by `set`.
    held: u32,
    state: u32,
    /// Ticks left in this state.
    left: u32,
    /// Ticks left of a forced blend, and its length.
    blend_left: u32,
    raining: u32,
    /// The air's temperature in °C, which `cold` is read from.
    temperature: f32,
    /// Ticks the weather has run.
    ticks: u64,
    /// The generator for the simulation, and one for looks (not used by the driver).
    sim: u64,
    looks: u64,
    /// Thunder on its way: the tick it arrives and how loud, `loudness` 0 for none.
    thunder_at: [u64; MAX_THUNDER],
    thunder_loudness: [f32; MAX_THUNDER],
    /// Where each strike fell, for the side its thunder comes from.
    thunder_pos: [Vec2; MAX_THUNDER],
    /// How far each thunder comes, in pixels.
    thunder_distance: [f32; MAX_THUNDER],
    /// Where strikes fall round: set by the game, the middle of what it shows.
    pub focus: Vec2,
    /// Water pixels the rain has added that still count against `Rainfall::max_rain_cells`.
    rain_water: u32,
    /// The day clock: the time of day, 0 to 1 (0 midnight, 0.25 sunrise, 0.5
    /// noon, 0.75 sunset), the ticks a whole day takes (0 for a clock that stands still),
    /// and 1 while the clock runs.
    day_time: f32,
    day_ticks: u32,
    day_on: u32,
    /// The ambient heat the weather gives the terrain while it runs, from the
    /// temperature, moved a step only past `HEAT_HYSTERESIS`.
    heat: u32,
    /// The ambient heat the terrain had before the weather first set it, plus 1; 0 for
    /// none. Kept by `off`, so that the engine can put it back.
    heat_before: u32,
}

/// World Save DTO for [`Readings`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadingsSave {
    pub cover: f32,
    pub rain: f32,
    pub wind: [f32; 2],
    pub gust: f32,
    pub storm: f32,
    pub wetness: f32,
    pub cold: f32,
}

/// World Save DTO for [`StateRow`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateRowSave {
    pub cover: f32,
    pub rain: f32,
    pub wind: f32,
    pub gust: f32,
    pub storm: f32,
    pub min_ticks: u32,
    pub max_ticks: u32,
    pub next: [f32; 4],
}

/// World Save DTO for [`Climate`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClimateSave {
    pub states: [StateRowSave; 4],
    pub temperature: f32,
    pub day_swing: f32,
}

/// World Save DTO for the deterministic core state of [`WeatherSim`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherCoreSave {
    pub readings: ReadingsSave,
    pub smooth: [f32; 5],
    pub wobble: [f32; 5],
    pub wobble_aim: [f32; 5],
    pub climate: ClimateSave,
    pub on: u32,
    pub held: u32,
    pub state: u32,
    pub left: u32,
    pub blend_left: u32,
    pub raining: u32,
    pub temperature: f32,
    pub ticks: u64,
    pub sim: u64,
    pub looks: u64,
    pub thunder_at: [u64; 8],
    pub thunder_loudness: [f32; 8],
    pub thunder_pos: [[f32; 2]; 8],
    pub thunder_distance: [f32; 8],
    pub focus: [f32; 2],
    pub rain_water: u32,
    pub day_time: f32,
    pub day_ticks: u32,
    pub day_on: u32,
    pub heat: u32,
    pub heat_before: u32,
}

/// World Save DTO for [`Rainfall`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RainfallSave {
    pub max_rain_cells: u32,
    pub water_chance: f32,
    pub soak: u8,
    pub puts_out_fire: bool,
    pub evaporation: f32,
    pub snow_chance: f32,
    pub drift: f32,
}

/// World Save DTO for [`Strikes`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrikesSave {
    pub reach: f32,
    pub strength: u8,
    pub heat: u8,
    pub heat_radius: f32,
    pub scorch: f32,
}

/// World Save DTO for [`WeatherSim`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WeatherSave {
    pub core: WeatherCoreSave,
    pub rainfall: RainfallSave,
    pub strikes: StrikesSave,
}

impl Core {
    /// The temperature the air moves toward now: the climate's, warmer by day and colder by
    /// night while the day clock runs (less under cloud), and colder in rain.
    fn temperature_target(&self) -> f32 {
        let (c, r) = (&self.climate, &self.readings);
        let day = if self.day_on != 0 { c.day_swing * (1.0 - 0.5 * r.cover.clamp(0.0, 1.0)) * sun_height(self.day_time) } else { 0.0 };
        c.temperature + day - RAIN_COOLING * r.rain.clamp(0.0, 1.0)
    }
}

// What an engine snapshot copies of the weather (SPEC 15.2); SPEC names it.
const _: () = assert!(std::mem::size_of::<Core>() == 552);

/// A light of the sky: the way its rays travel, its colour, and its strength, 0 while it
/// is below the horizon.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SkyLight {
    pub dir: Vec2,
    pub color: Color,
    pub strength: f32,
}

/// What the day clock gives at the time it shows (SPEC 15.5): the sun and the moon as
/// directional lights, and the tint the sky and the ambient light take.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DayLook {
    pub time: f32,
    pub sun: SkyLight,
    pub moon: SkyLight,
    pub sky: Color,
}

/// How high the sun is at a time of day: 1 at noon, 0 at sunrise and sunset, -1 at midnight.
pub fn sun_height(time: f32) -> f32 {
    (std::f32::consts::TAU * (time - 0.25)).sin()
}

fn smooth(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The day's look at `time` under `cover`: the sun crosses the sky from the left at sunrise
/// to the right at sunset, the moon the other half of the day; low, both shine at a slant
/// of at least 1 down for 5 across, so their shadows stay on screen. Cloud cover dims both.
pub fn day_look(time: f32, cover: f32) -> DayLook {
    let h = sun_height(time);
    let angle = std::f32::consts::TAU * (time - 0.25);
    let ray = |a: f32| Vec2::new(a.cos(), a.sin().max(0.2)).normalize();
    let clouds = 1.0 - 0.75 * cover.clamp(0.0, 1.0);
    let low = Color::linear(1.0, 0.5, 0.25);
    let high = Color::linear(1.0, 0.95, 0.85);
    let sun = SkyLight { dir: ray(angle), color: low.lerp(high, smooth(0.0, 0.4, h)), strength: smooth(-0.05, 0.2, h) * clouds };
    let moon = SkyLight { dir: ray(angle + std::f32::consts::PI), color: Color::linear(0.55, 0.65, 1.0), strength: 0.3 * smooth(-0.05, 0.2, -h) * clouds };
    let (night, dawn, day) = (Color::linear(0.12, 0.14, 0.28), Color::linear(1.0, 0.62, 0.45), Color::WHITE);
    let sky = if h >= 0.0 { dawn.lerp(day, smooth(0.0, 0.35, h)) } else { dawn.lerp(night, smooth(0.0, 0.25, -h)) };
    DayLook { time, sun, moon, sky }
}

/// Deterministic weather simulation (`ctx.weather`): weather clock, climate state machine,
/// rain probes, rainfall/snowfall accumulation and drift, steam triggers, and ground strikes.
/// Off until a climate is set.
#[derive(Clone)]
pub struct WeatherSim {
    pub(crate) state: Core,
    /// What the rain and snow do to the world (`rain_on_world`).
    pub rainfall: Rainfall,
    /// What a ground strike does to the world (`ground_strike`).
    pub strikes: Strikes,
    events: [WeatherEvent; MAX_WEATHER_EVENTS],
    count: usize,
    /// How many of this tick's events `land_strikes` has seen.
    landed: usize,
    /// For each of this tick's events, the thunder slot its strike queued, or `NO_THUNDER`:
    /// where a ground strike lands sets how far its thunder comes.
    thunder_of: [u8; MAX_WEATHER_EVENTS],
    dropped: u64,
    /// This tick's rain probe hits (non-snapshotted per-tick transient).
    rain_hits: Vec<RainHit>,
    /// How many steam pixels `rain_probes` placed on hot ground this tick.
    steam_spawned: u32,
}

const NO_THUNDER: u8 = u8::MAX;

impl WeatherSim {
    /// Weather that is off, with its generators seeded from `seed` (the game's
    /// `Config::seed`), apart from the game's own.
    pub fn new(seed: u64) -> WeatherSim {
        let state = Core { sim: Rng::new(seed ^ 0x5745_4154_4845_5231).state(), looks: Rng::new(seed ^ 0x4c4f_4f4b_5357_4541).state(), ..Zeroable::zeroed() };
        WeatherSim {
            state,
            rainfall: Rainfall::default(),
            strikes: Strikes::default(),
            events: [WeatherEvent::RainStarted; MAX_WEATHER_EVENTS],
            count: 0,
            landed: 0,
            thunder_of: [NO_THUNDER; MAX_WEATHER_EVENTS],
            dropped: 0,
            rain_hits: Vec::with_capacity(MAX_PROBES),
            steam_spawned: 0,
        }
    }

    /// Where strikes and rain probes fall round, as the game last set it with `set_focus`.
    pub fn focus(&self) -> Vec2 {
        self.state.focus
    }

    /// Sets where lightning falls round: the middle of what the game shows. The game sets
    /// it from its camera in `update`; the driver never reads the drawn view, which changes
    /// with the frame rate.
    pub fn set_focus(&mut self, pos: Vec2) {
        self.state.focus = pos;
    }

    /// The wind at world x in tick `tick`, from the readings, with gusts in bands of
    /// `GUST_LENGTH` pixels travelling at `GUST_SPEED`: what wind-driven particles feel.
    pub fn wind_at(&self, x: f32, tick: u64) -> Vec2 {
        let r = self.state.readings;
        wind_at(x, gust_tick(tick), r.wind, r.gust, GUST_LENGTH, GUST_SPEED)
    }

    /// Starts the day clock at `time` (0 to 1: 0 midnight, 0.25 sunrise, 0.5 noon, 0.75
    /// sunset), a whole day taking `day_ticks` ticks (0 holds the time still). It belongs to
    /// the weather, which it turns on with the temperate climate if it is off.
    pub fn set_day(&mut self, time: f32, day_ticks: u32) {
        self.ensure_on();
        let s = &mut self.state;
        (s.day_time, s.day_ticks, s.day_on) = (time.rem_euclid(1.0), day_ticks, 1);
    }

    /// Stops the day clock: no sun, no moon, no tint.
    pub fn day_off(&mut self) {
        let s = &mut self.state;
        (s.day_time, s.day_ticks, s.day_on) = (0.0, 0, 0);
    }

    /// The time of day, 0 to 1, while the clock runs.
    pub fn time_of_day(&self) -> Option<f32> {
        (self.state.on != 0 && self.state.day_on != 0).then_some(self.state.day_time)
    }

    /// How many ticks a whole day takes while the clock runs; 0 holds the time still.
    #[cfg(feature = "debug-overlay")]
    #[doc(hidden)]
    pub fn day_length(&self) -> u32 {
        self.state.day_ticks
    }

    /// The sun, the moon and the sky's tint at the time of day, under the cloud cover now.
    pub fn day_look(&self) -> Option<DayLook> {
        self.time_of_day().map(|t| day_look(t, self.state.readings.cover))
    }

    /// Whether the weather runs.
    pub fn is_on(&self) -> bool {
        self.state.on != 0
    }

    /// The readings, all zero while off.
    pub fn readings(&self) -> Readings {
        self.state.readings
    }

    /// The air's temperature in °C, which `cold` is read from; 0 while off.
    pub fn temperature(&self) -> f32 {
        self.state.temperature
    }

    /// The ambient heat the weather gives the terrain's materials while it runs (SPEC 13.3):
    /// the temperature on the materials' scale, rounded, moving a step only once the air is
    /// 1 °C past half way to it. `None` while off.
    pub fn ambient_heat(&self) -> Option<u8> {
        (self.state.on != 0).then_some(self.state.heat.min(255) as u8)
    }

    /// The ambient heat the engine is to give the terrain this tick, whose ambient heat is
    /// `now`: the weather's while it runs, noting `now` the first time as the game's own;
    /// and once it is off, the game's own again, once. `None` changes nothing.
    #[doc(hidden)]
    pub fn take_ambient_heat(&mut self, now: u8) -> Option<u8> {
        let s = &mut self.state;
        if s.on != 0 {
            if s.heat_before == 0 {
                s.heat_before = now as u32 + 1;
            }
            Some(s.heat.min(255) as u8)
        } else if s.heat_before != 0 {
            let before = s.heat_before - 1;
            s.heat_before = 0;
            Some(before as u8)
        } else {
            None
        }
    }


    /// How many water pixels the rain has added that still count against
    /// `Rainfall::max_rain_cells` (SPEC 15.5): it rises as rain adds water and falls as it
    /// evaporates. Kept in snapshots with the rest of the weather.
    pub fn rain_water(&self) -> u32 {
        self.state.rain_water
    }

    /// The state the weather is in.
    pub fn state(&self) -> WeatherState {
        WeatherState::from_index(self.state.state)
    }

    /// The climate table.
    pub fn climate(&self) -> &Climate {
        &self.state.climate
    }

    /// What the weather did in this tick, oldest first: at most `MAX_WEATHER_EVENTS`.
    pub fn events(&self) -> &[WeatherEvent] {
        &self.events[..self.count]
    }

    /// How many events were dropped because a tick had more than `MAX_WEATHER_EVENTS`.
    pub fn dropped_events(&self) -> u64 {
        self.dropped
    }

    /// Sets the climate and turns the weather on. Readings blend to the new targets; the
    /// state it is in carries on until its time is up.
    pub fn set_climate(&mut self, climate: Climate) {
        self.state.climate = climate;
        if self.state.on == 0 {
            self.state.on = 1;
            self.state.state = WeatherState::Clear as u32;
            self.state.left = self.draw_duration(WeatherState::Clear);
            // The air starts at the climate's temperature, not at 0 °C.
            let t = self.state.temperature_target();
            self.state.temperature = t;
            self.state.readings.cold = cold_of(t);
            self.state.heat = heat_of(t).round() as u32;
        }
        if self.state.held == 2 {
            self.state.held = 0;
        }
    }

    /// Goes to `state` now, blending the readings to its targets over `blend_ticks`. Turns
    /// the weather on, with the temperate climate if none was set.
    pub fn force(&mut self, state: WeatherState, blend_ticks: u32) {
        self.ensure_on();
        let from = self.state();
        self.state.state = state as u32;
        self.state.left = self.draw_duration(state);
        self.state.blend_left = blend_ticks;
        if self.state.held == 2 {
            self.state.held = 1;
        }
        if from != state {
            self.push(WeatherEvent::StateChanged { from, to: state });
        }
    }

    /// Stops state changes while `on`; the readings keep their smoothing and wobble, or stay
    /// as `set` fixed them.
    pub fn hold(&mut self, on: bool) {
        self.state.held = if on { self.state.held.max(1) } else { 0 };
    }

    /// Sets the readings directly and holds them as they are, until `force`, `hold(false)`
    /// or `set_climate`. Turns the weather on.
    pub fn set(&mut self, readings: Readings) {
        self.ensure_on();
        let r = readings;
        self.state.readings = r;
        self.state.temperature = celsius_of(r.cold);
        self.state.smooth = [r.cover, r.rain, r.wind.x, r.gust, r.storm];
        self.state.wobble = [0.0; 5];
        self.state.held = 2;
    }

    /// A ground strike near a world position, whatever the state; its thunder follows, as
    /// long after as its distance from the focus takes. The engine lands it on the highest
    /// open ground within reach of `pos.x`, in this tick.
    pub fn strike(&mut self, pos: Vec2) {
        let event = self.push(WeatherEvent::Lightning { pos, ground: true });
        let distance = pos.distance(self.state.focus);
        self.queue_thunder(distance, pos, event);
    }

    /// Lands this tick's ground strikes that have not been landed yet: `land` is given where
    /// each fell and returns where it struck, or `None` for no ground in reach, which makes
    /// it a sky flash. `WeatherSim::before_update` and `after_update` land them the same way,
    /// through `land_strikes_on`, so the game reads strikes that have landed.
    /// Where a ground strike lands sets how far its thunder comes, and so when it arrives.
    pub fn land_strikes(&mut self, mut land: impl FnMut(Vec2) -> Option<Vec2>) {
        for i in self.landed..self.count {
            let e = &mut self.events[i];
            if let WeatherEvent::Lightning { pos, ground: true } = e {
                match land(*pos) {
                    Some(at) => {
                        *pos = at;
                        let slot = self.thunder_of[i];
                        if slot != NO_THUNDER {
                            let s = &mut self.state;
                            let distance = at.distance(s.focus);
                            let (delay, loudness) = thunder_by_distance(distance);
                            let k = slot as usize;
                            (s.thunder_at[k], s.thunder_loudness[k], s.thunder_pos[k], s.thunder_distance[k]) = (s.ticks + delay, loudness, at, distance);
                        }
                    }
                    None => *e = WeatherEvent::Lightning { pos: *pos, ground: false },
                }
            }
        }
        self.landed = self.count;
    }

    /// Runs the driver alone for `ticks` ticks, for "time passes" moments and fast forward.
    /// The events of those ticks are not kept; the events this tick had before the call
    /// are, so a game may call it from `update` and still see, draw and hear them. A kept
    /// ground strike not landed yet keeps the thunder distance it fell with.
    pub fn advance(&mut self, ticks: u32, tick_rate: u32) {
        let (events, count, landed) = (self.events, self.count, self.landed);
        for _ in 0..ticks {
            self.step(tick_rate);
        }
        (self.events, self.count, self.landed) = (events, count, landed);
        // The thunder slots may have been used again by the skipped ticks' strikes.
        self.thunder_of = [NO_THUNDER; MAX_WEATHER_EVENTS];
    }

    /// Everything to zero; no further cost.
    pub fn off(&mut self) {
        let (sim, looks, focus, heat_before) = (self.state.sim, self.state.looks, self.state.focus, self.state.heat_before);
        self.state = Core { sim, looks, focus, heat_before, ..Zeroable::zeroed() };
        (self.count, self.landed) = (0, 0);
    }

    /// Captures all deterministic weather state, rainfall rules, and lightning strike settings
    /// for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> WeatherSave {
        let c = &self.state;
        WeatherSave {
            core: WeatherCoreSave {
                readings: ReadingsSave {
                    cover: c.readings.cover,
                    rain: c.readings.rain,
                    wind: c.readings.wind.into(),
                    gust: c.readings.gust,
                    storm: c.readings.storm,
                    wetness: c.readings.wetness,
                    cold: c.readings.cold,
                },
                smooth: c.smooth,
                wobble: c.wobble,
                wobble_aim: c.wobble_aim,
                climate: ClimateSave {
                    states: c.climate.states.map(|r| StateRowSave {
                        cover: r.cover,
                        rain: r.rain,
                        wind: r.wind,
                        gust: r.gust,
                        storm: r.storm,
                        min_ticks: r.min_ticks,
                        max_ticks: r.max_ticks,
                        next: r.next,
                    }),
                    temperature: c.climate.temperature,
                    day_swing: c.climate.day_swing,
                },
                on: c.on,
                held: c.held,
                state: c.state,
                left: c.left,
                blend_left: c.blend_left,
                raining: c.raining,
                temperature: c.temperature,
                ticks: c.ticks,
                sim: c.sim,
                looks: c.looks,
                thunder_at: c.thunder_at,
                thunder_loudness: c.thunder_loudness,
                thunder_pos: c.thunder_pos.map(Into::into),
                thunder_distance: c.thunder_distance,
                focus: c.focus.into(),
                rain_water: c.rain_water,
                day_time: c.day_time,
                day_ticks: c.day_ticks,
                day_on: c.day_on,
                heat: c.heat,
                heat_before: c.heat_before,
            },
            rainfall: RainfallSave {
                max_rain_cells: self.rainfall.max_rain_cells,
                water_chance: self.rainfall.water_chance,
                soak: self.rainfall.soak,
                puts_out_fire: self.rainfall.puts_out_fire,
                evaporation: self.rainfall.evaporation,
                snow_chance: self.rainfall.snow_chance,
                drift: self.rainfall.drift,
            },
            strikes: StrikesSave {
                reach: self.strikes.reach,
                strength: self.strikes.strength,
                heat: self.strikes.heat,
                heat_radius: self.strikes.heat_radius,
                scorch: self.strikes.scorch,
            },
        }
    }

    /// Validates a [`WeatherSave`] without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &WeatherSave) -> Result<(), String> {
        if save.core.state as usize >= WeatherState::ALL.len() {
            return Err(format!(
                "world save weather state {} is out of range (max {})",
                save.core.state,
                WeatherState::ALL.len() - 1
            ));
        }
        for (idx, row) in save.core.climate.states.iter().enumerate() {
            if row.min_ticks > row.max_ticks {
                return Err(format!(
                    "world save weather state {idx} has min_ticks {} > max_ticks {}",
                    row.min_ticks, row.max_ticks
                ));
            }
        }
        Ok(())
    }

    /// Atomically restores a validated [`WeatherSave`], clearing per-tick transient buffers.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &WeatherSave) {
        let wc = &save.core;
        self.state = Core {
            readings: Readings {
                cover: wc.readings.cover,
                rain: wc.readings.rain,
                wind: wc.readings.wind.into(),
                gust: wc.readings.gust,
                storm: wc.readings.storm,
                wetness: wc.readings.wetness,
                cold: wc.readings.cold,
            },
            smooth: wc.smooth,
            wobble: wc.wobble,
            wobble_aim: wc.wobble_aim,
            climate: Climate {
                states: std::array::from_fn(|i| {
                    let r = &wc.climate.states[i];
                    StateRow {
                        cover: r.cover,
                        rain: r.rain,
                        wind: r.wind,
                        gust: r.gust,
                        storm: r.storm,
                        min_ticks: r.min_ticks,
                        max_ticks: r.max_ticks,
                        next: r.next,
                    }
                }),
                temperature: wc.climate.temperature,
                day_swing: wc.climate.day_swing,
            },
            on: wc.on,
            held: wc.held,
            state: wc.state,
            left: wc.left,
            blend_left: wc.blend_left,
            raining: wc.raining,
            temperature: wc.temperature,
            ticks: wc.ticks,
            sim: wc.sim,
            looks: wc.looks,
            thunder_at: wc.thunder_at,
            thunder_loudness: wc.thunder_loudness,
            thunder_pos: wc.thunder_pos.map(Vec2::from),
            thunder_distance: wc.thunder_distance,
            focus: wc.focus.into(),
            rain_water: wc.rain_water,
            day_time: wc.day_time,
            day_ticks: wc.day_ticks,
            day_on: wc.day_on,
            heat: wc.heat,
            heat_before: wc.heat_before,
        };
        self.rainfall = Rainfall {
            max_rain_cells: save.rainfall.max_rain_cells,
            water_chance: save.rainfall.water_chance,
            soak: save.rainfall.soak,
            puts_out_fire: save.rainfall.puts_out_fire,
            evaporation: save.rainfall.evaporation,
            snow_chance: save.rainfall.snow_chance,
            drift: save.rainfall.drift,
        };
        self.strikes = Strikes {
            reach: save.strikes.reach,
            strength: save.strikes.strength,
            heat: save.strikes.heat,
            heat_radius: save.strikes.heat_radius,
            scorch: save.strikes.scorch,
        };
        self.reset_transient();
    }

    /// Clears per-tick transient buffers after restoring `state`, `rainfall`, and `strikes`
    /// from a `WorldSave`.
    #[cfg(feature = "save")]
    fn reset_transient(&mut self) {
        self.count = 0;
        self.landed = 0;
        self.thunder_of = [NO_THUNDER; MAX_WEATHER_EVENTS];
        self.rain_hits.clear();
        self.steam_spawned = 0;
    }

    fn ensure_on(&mut self) {
        if self.state.on == 0 {
            self.set_climate(Climate::temperate());
        }
    }

    /// Adds an event to this tick's and returns where it went, or `None` if it was dropped.
    fn push(&mut self, event: WeatherEvent) -> Option<usize> {
        if self.count < MAX_WEATHER_EVENTS {
            self.events[self.count] = event;
            self.thunder_of[self.count] = NO_THUNDER;
            self.count += 1;
            Some(self.count - 1)
        } else {
            self.dropped += 1;
            None
        }
    }

    /// Queues the thunder of a strike at `pos`, `distance` pixels away, whose event is
    /// `event` in this tick's list (if it was kept), so that landing it can move it.
    fn queue_thunder(&mut self, distance: f32, pos: Vec2, event: Option<usize>) {
        let (delay, loudness) = thunder_by_distance(distance);
        let s = &mut self.state;
        if let Some(i) = s.thunder_loudness.iter().position(|&l| l == 0.0) {
            (s.thunder_at[i], s.thunder_loudness[i], s.thunder_pos[i], s.thunder_distance[i]) = (s.ticks + delay, loudness, pos, distance);
            if let Some(e) = event {
                self.thunder_of[e] = i as u8;
            }
        }
    }

    fn draw_duration(&mut self, state: WeatherState) -> u32 {
        let row = self.state.climate.states[state as usize];
        let mut rng = Rng::from_state(self.state.sim);
        let span = row.max_ticks.saturating_sub(row.min_ticks);
        let extra = if span == u32::MAX {
            rng.next_u32()
        } else if span > 0 {
            rng.below(span + 1)
        } else {
            0
        };
        let ticks = row.min_ticks.saturating_add(extra);
        self.state.sim = rng.state();
        ticks.max(1)
    }

    /// One tick of weather, at `tick_rate` ticks a second. The engine calls it before
    /// `Game::update`. While off it does nothing.
    pub fn step(&mut self, tick_rate: u32) {
        (self.count, self.landed) = (0, 0);
        if self.state.on == 0 {
            return;
        }
        let rate = tick_rate.max(1) as f32;
        let mut rng = Rng::from_state(self.state.sim);
        let s = &mut self.state;
        s.ticks += 1;
        if s.day_on != 0 && s.day_ticks > 0 {
            s.day_time = (s.day_time + 1.0 / s.day_ticks as f32).rem_euclid(1.0);
        }
        // The state's time is up: the next is drawn by the weights.
        let mut changed = None;
        if s.held == 0 {
            s.left = s.left.saturating_sub(1);
            if s.left == 0 {
                let from = WeatherState::from_index(s.state);
                let weights = s.climate.states[from as usize].next;
                let total: f32 = weights.iter().sum();
                let mut pick = rng.f32() * total;
                let mut to = from;
                for (i, &w) in weights.iter().enumerate() {
                    if w > 0.0 && pick < w {
                        to = WeatherState::ALL[i];
                        break;
                    }
                    pick -= w;
                }
                s.state = to as u32;
                changed = Some((from, to));
            }
        }
        // Toward the targets: smoothly, or straight over a forced blend.
        if s.held != 2 {
            let row = s.climate.states[s.state as usize];
            let target = [row.cover, row.rain, row.wind, row.gust, row.storm];
            let secs = [COVER_SECS, RAIN_SECS, WIND_SECS, GUST_SECS, STORM_SECS];
            for i in 0..5 {
                if s.blend_left > 0 {
                    s.smooth[i] += (target[i] - s.smooth[i]) / s.blend_left as f32;
                } else {
                    s.smooth[i] += (target[i] - s.smooth[i]) / (secs[i] * rate);
                }
            }
            s.blend_left = s.blend_left.saturating_sub(1);
            // A slow wobble, so that a long state is not flat.
            if s.ticks.is_multiple_of(WOBBLE_EVERY) {
                for i in 0..5 {
                    s.wobble_aim[i] = rng.range(-WOBBLE[i], WOBBLE[i]);
                }
            }
            for i in 0..5 {
                s.wobble[i] += (s.wobble_aim[i] - s.wobble[i]) / (WOBBLE_EVERY as f32);
            }
            let r = &mut s.readings;
            r.cover = (s.smooth[0] + s.wobble[0]).clamp(0.0, 1.0);
            // No rain below half cover, full rain allowed from 0.8; storm the same by rain.
            r.rain = (s.smooth[1] + s.wobble[1]).clamp(0.0, 1.0).min(((r.cover - 0.5) / 0.3).clamp(0.0, 1.0));
            r.wind = Vec2::new(s.smooth[2] + s.wobble[2] * s.smooth[2].signum(), 0.0);
            r.gust = (s.smooth[3] + s.wobble[3]).clamp(0.0, 1.0);
            r.storm = (s.smooth[4] + s.wobble[4]).clamp(0.0, 1.0).min(((r.rain - 0.5) / 0.3).clamp(0.0, 1.0));
        }
        // The air's temperature moves toward the climate's, and `cold` is read from it;
        // `set` fixed `cold`, and the temperature with it. The ambient heat follows.
        if s.held != 2 {
            s.temperature += (s.temperature_target() - s.temperature) / (TEMPERATURE_SECS * rate);
            s.readings.cold = cold_of(s.temperature);
        }
        let exact = heat_of(s.temperature);
        if (exact - s.heat as f32).abs() > 0.5 + HEAT_HYSTERESIS {
            s.heat = exact.round() as u32;
        }
        // Wetness: rises with rain, falls when dry, faster in wind. Held too by `set`.
        let r = &mut s.readings;
        let fixed = s.held == 2;
        // Snow wets nothing until it melts.
        let wet = r.rain * (1.0 - snow_share(r.cold));
        r.wetness = if fixed { r.wetness } else if wet > 0.0 { r.wetness + wet / (20.0 * rate) } else { r.wetness - (1.0 + r.wind.length()) / (60.0 * rate) }.clamp(0.0, 1.0);
        let rain = r.rain;
        // Lightning: more often the stormier, round the focus.
        let strike = s.readings.storm > 0.0 && rng.chance(s.readings.storm * s.readings.storm * 0.6 / rate);
        let at = s.focus + Vec2::new(rng.range(-160.0, 160.0), 0.0);
        let ground = rng.chance(GROUND_SHARE);
        // A ground strike's thunder comes from where it lands (`land_strikes`); a sky flash's
        // from a distance drawn here.
        let distance = if ground { (at - s.focus).length() } else { rng.range(SKY_FLASH_DISTANCE.0, SKY_FLASH_DISTANCE.1) };
        // Thunder that has arrived.
        let mut thunder = [(0.0f32, Vec2::ZERO, 0.0f32); MAX_THUNDER];
        for i in 0..MAX_THUNDER {
            if s.thunder_loudness[i] > 0.0 && s.thunder_at[i] <= s.ticks {
                thunder[i] = (s.thunder_loudness[i], s.thunder_pos[i], s.thunder_distance[i]);
                s.thunder_loudness[i] = 0.0;
            }
        }
        let was_raining = s.raining != 0;
        let raining = if was_raining { rain > RAIN_OFF } else { rain > RAIN_ON };
        s.raining = raining as u32;
        s.sim = rng.state();
        if let Some((from, to)) = changed {
            if from != to {
                self.push(WeatherEvent::StateChanged { from, to });
            }
            self.state.left = self.draw_duration(to);
        }
        if raining != was_raining {
            self.push(if raining { WeatherEvent::RainStarted } else { WeatherEvent::RainStopped });
        }
        if strike {
            let event = self.push(WeatherEvent::Lightning { pos: at, ground });
            self.queue_thunder(distance, at, event);
        }
        for (loudness, pos, distance) in thunder.into_iter().filter(|&(l, _, _)| l > 0.0) {
            self.push(WeatherEvent::Thunder { loudness, pos, distance });
        }
    }

    /// Adds the weather to a state hash; nothing while it is off.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut crate::sim::StateHash) {
        if self.state.on != 0 {
            hash.write(bytemuck::bytes_of(&self.state));
        }
    }

    /// The hits of this tick's rain probes: where the rain that counts landed.
    pub fn rain_hits(&self) -> &[RainHit] {
        &self.rain_hits
    }

    /// How many steam pixels the last tick's rain probes placed on hot ground.
    pub fn steam_spawned(&self) -> u32 {
        self.steam_spawned
    }

    /// Steps the weather clock without a `World` (when `sim-world` is disabled).
    #[cfg(not(feature = "sim-world"))]
    pub fn before_update_no_world(&mut self, tick_rate: u32) -> Option<(Vec2, f32)> {
        self.step(tick_rate);
        self.rain_hits.clear();
        self.steam_spawned = 0;
        if self.is_on() {
            let readings = self.readings();
            Some((readings.wind, readings.gust))
        } else {
            None
        }
    }
}

#[cfg(feature = "sim-world")]
impl WeatherSim {
    /// Casts this tick's deterministic rain probes against `world`, records their hits in
    /// `rain_hits()`, and places steam gas where probes hit hot terrain (`>= STEAM_HEAT`).
    /// Casts up to `MAX_PROBES` rays in proportion to `r.rain` across the active region of
    /// `3 * view_width` pixels centred on `focus.x`. Turns the sky line on.
    pub fn rain_probes(&mut self, world: &mut World, r: &Readings, focus: Vec2, view_width: f32, tick: u64) {
        self.rain_hits.clear();
        self.steam_spawned = 0;
        let n = ((r.rain.clamp(0.0, 1.0) * MAX_PROBES as f32).round() as usize).min(MAX_PROBES);
        if n == 0 {
            return;
        }
        world.enable_sky_line();
        let (left, right) = (focus.x - view_width * 1.5, focus.x + view_width * 1.5);
        // From above the highest ground in the region, read from the kept sky line; no ground
        // at all, nothing to hit.
        let top = world.sky_min(floor(left), right.ceil() as i32);
        if !top.is_finite() {
            return;
        }
        // Snow falls more slowly than rain, so the wind slants it more.
        let snow = snow_share(r.cold);
        let fall = (RAIN_FALL_SPEED * (1.0 - snow) + SNOW_FALL_SPEED * snow).max(0.1);
        let dir = Vec2::new(r.wind.x, fall + r.wind.y).normalize_or(Vec2::Y);
        let bottom = world.world_bottom();
        let reach = (bottom - top + 2.0) / dir.y.max(0.05);
        for i in 0..n {
            let seed = (tick as u32).wrapping_mul(0x2545_f491) ^ i as u32;
            let start = Vec2::new(left + unit(seed, 1) * (right - left), top - 2.0);
            // Water can stand higher than the ground round it, as a lake wider than the region
            // does: a probe that starts in it goes back up the ray to the water's surface.
            if world.probe_at(start) == Some(true) {
                let mut back = 1.0;
                while back < 512.0 && world.probe_at(start - dir * back) == Some(true) {
                    back += 1.0;
                }
                self.rain_hits.push(RainHit { pos: start - dir * (back - 1.0), water: true });
                continue;
            }
            let mut d = 0.0;
            while d <= reach {
                let p = start + dir * d;
                if let Some(water) = world.probe_at(p) {
                    self.rain_hits.push(RainHit { pos: p, water });
                    break;
                }
                d += 2.0;
            }
        }
        self.steam_from_hits(world);
    }

    /// Steam where this tick's rain probes hit terrain at least `STEAM_HEAT` hot: a pixel of
    /// steam gas in the first empty pixel over what was hit.
    fn steam_from_hits(&mut self, world: &mut World) {
        let Some(t) = world.terrain.as_mut() else { return };
        for i in 0..self.rain_hits.len() {
            let hit = self.rain_hits[i];
            let (x, mut y) = (floor(hit.pos.x - t.origin.x), floor(hit.pos.y - t.origin.y));
            if t.fields.get(Field::Heat, x, y) < STEAM_HEAT {
                continue;
            }
            // Up out of what it hit, to the first empty pixel.
            while y > 0 && t.material_at(x, y).is_some() {
                y -= 1;
            }
            if t.material_at(x, y).is_some() {
                continue;
            }
            let [r, g, b] = t.material_def(Material::Steam).colour;
            let at = t.origin + Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            t.paint_material(at, 0.5, [r, g, b, 1], Material::Steam);
            self.steam_spawned += 1;
        }
    }

    /// Applies this tick's rain probe hits to `world` (putting out exposed fire, melting snow
    /// in rain, soaking absorbent ground, adding water or snow up to `rainfall.max_rain_cells`),
    /// drifts lying snow in wind, and evaporates rain-added water in clear weather. Updates
    /// `self.rain_water()` in-place.
    pub fn rain_on_world(&mut self, world: &mut World, r: &Readings, focus: Vec2, view_width: f32, tick: u64) {
        let Some(t) = &world.terrain else { return };
        let (origin, rule) = (t.origin, self.rainfall);
        let water_rgba = {
            let [r, g, b] = t.material_def(Material::Water).colour;
            [r, g, b, 1]
        };
        let snow_rgba = {
            let [r, g, b] = t.material_def(Material::Snow).colour;
            [r, g, b, 255]
        };
        // Snow soaks nothing and adds snow, not water: water is the rain's share.
        let as_snow = snow_share(r.cold);
        let as_rain = 1.0 - as_snow;
        let soak = (rule.soak as f32 * as_rain).round() as u8;
        let mut rain_water = self.state.rain_water;
        let mut rain_waves = 0u32;
        const MAX_RAIN_WAVES_PER_TICK: u32 = 2;
        let hits = self.rain_hits.len();
        for i in 0..hits {
            let hit = self.rain_hits[i];
            let World { terrain, waves, .. } = world;
            let t = terrain.as_mut().unwrap();
            let (x, y) = (floor(hit.pos.x - origin.x), floor(hit.pos.y - origin.y));
            let made_of = t.material_at(x, y);
            let centre = |x: i32, y: i32| origin + Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            // Open-sky rain hitting an exposed Terrain Liquid surface emits subtle transient
            // raindrop Wave Impulses that decay quickly and yield to stronger Wave Impulses under eviction.
            if hit.water && as_rain > 0.0 && rain_waves < MAX_RAIN_WAVES_PER_TICK {
                let seed = (tick as u32).wrapping_mul(0x9e37_79b9) ^ i as u32;
                if unit(seed, 12) < 0.45 * as_rain {
                    let (pos, mat) = t.liquid_column_surface(x, y);
                    waves.push(WaveImpulse {
                        pos,
                        amplitude: 0.4 + 0.3 * unit(seed, 13),
                        speed: 1.05,
                        wavelength: 8.0,
                        radius: 10.0 + 4.0 * unit(seed, 14),
                        age: 0.0,
                        decay_ticks: 18.0,
                        material: mat.id(),
                    });
                    rain_waves += 1;
                }
            }
            // Burning ground goes out, leaving char, as water does to it.
            if rule.puts_out_fire && made_of == Some(Material::Fire) {
                let char = t.fire.char;
                t.for_circle(centre(x, y), 0.5, |p, m, _, _, _| {
                    p.copy_from_slice(&[char[0], char[1], char[2], 255]);
                    *m = Material::Rock.id();
                });
                continue;
            }
            // Rain that lands on snow melts it: rain falls only where it is not cold
            // enough for snow, so it is warmer than the snow.
            if made_of == Some(Material::Snow) && unit((tick as u32).wrapping_mul(0x9e37_79b9) ^ i as u32, 9) < as_rain {
                t.for_circle(centre(x, y), 0.5, |p, m, _, _, _| {
                    p.copy_from_slice(&water_rgba);
                    *m = Material::Water.id();
                });
                continue;
            }
            // What soaks up water round where it landed gets wetter.
            if soak > 0 {
                t.soak_around(x, y, soak);
            }
            // Now and then a pixel of water, on top of what it landed on.
            if rain_water < rule.max_rain_cells && unit((tick as u32).wrapping_mul(0x9e37_79b9) ^ i as u32, 7) < r.rain.clamp(0.0, 1.0) * as_rain * rule.water_chance {
                let mut up = y;
                while up > 0 && t.material_at(x, up).is_some() {
                    up -= 1;
                }
                if t.material_at(x, up).is_none() {
                    t.paint_material(centre(x, up), 0.5, water_rgba, Material::Water);
                    rain_water += 1;
                }
            }
            // And now and then a pixel of snow, on open ground: snow falling into water
            // melts in it.
            if as_snow > 0.0 && !hit.water && rain_water < rule.max_rain_cells && unit((tick as u32).wrapping_mul(0x9e37_79b9) ^ i as u32, 10) < r.rain.clamp(0.0, 1.0) * as_snow * rule.snow_chance {
                let mut up = y;
                while up > 0 && t.material_at(x, up).is_some() {
                    up -= 1;
                }
                if t.material_at(x, up).is_none() {
                    t.paint_material(centre(x, up), 0.5, snow_rgba, Material::Snow);
                    rain_water += 1;
                }
            }
        }
        self.drift_snow(world, r, focus, view_width, tick);

        // Evaporation: in clear weather, a few looks a tick for exposed water, from above.
        let rate = rule.evaporation.clamp(0.0, 1.0) * (1.0 - r.rain.clamp(0.0, 1.0)) * (1.0 - r.cover.clamp(0.0, 1.0));
        let looks = ((rate * MAX_PROBES as f32).round() as u32).min(rain_water);
        if looks == 0 {
            self.state.rain_water = rain_water;
            return;
        }
        world.enable_sky_line();
        let (left, right) = (focus.x - view_width * 1.5, focus.x + view_width * 1.5);
        let top = world.sky_min(floor(left), floor(right) + 1);
        if !top.is_finite() {
            self.state.rain_water = rain_water;
            return;
        }
        let bottom = world.world_bottom();
        for i in 0..looks {
            let seed = (tick as u32).wrapping_mul(0x2545_f491) ^ (i + 1000);
            let mut at = Vec2::new(left + unit(seed, 8) * (right - left), top - 2.0);
            // Down to the first solid pixel or water. Water standing higher than all the
            // ground is not looked for: it is a lake the game made.
            while at.y <= bottom {
                match world.probe_at(at) {
                    Some(true) => {
                        rain_water = rain_water.saturating_sub(1);
                        let t = world.terrain.as_mut().unwrap();
                        let (x, y) = (floor(at.x - t.origin.x), floor(at.y - t.origin.y));
                        // The surface: up through the water to its top pixel.
                        let mut surface = y;
                        while surface > 0 && t.material_at(x, surface - 1) == Some(Material::Water) {
                            surface -= 1;
                        }
                        let centre = t.origin + Vec2::new(x as f32 + 0.5, surface as f32 + 0.5);
                        t.for_circle(centre, 0.5, |p, m, _, _, _| {
                            if *m == Material::Water.id() {
                                p.copy_from_slice(&[0; 4]);
                                *m = 0;
                            }
                        });
                        break;
                    }
                    Some(false) => {
                        // Ground that soaks up water: the water it drank evaporates too.
                        let t = world.terrain.as_ref().unwrap();
                        let (x, y) = (floor(at.x - t.origin.x), floor(at.y - t.origin.y));
                        if t.material_at(x, y).is_some_and(|m| t.material_def(m).absorbs > 0) {
                            rain_water = rain_water.saturating_sub(1);
                        }
                        break;
                    }
                    // A pixel at a time: water a pixel deep is not stepped over.
                    None => at.y += 1.0,
                }
            }
        }
        self.state.rain_water = rain_water;
    }

    /// Blows lying snow downwind where it lies open to the sky and not in the lee of
    /// something higher within `SHELTER` pixels upwind.
    fn drift_snow(&self, world: &mut World, r: &Readings, focus: Vec2, view_width: f32, tick: u64) {
        let Some(t) = &world.terrain else { return };
        if !t.has_seen(Material::Snow) {
            return;
        }
        let wind = r.wind.x;
        let looks = (self.rainfall.drift.max(0.0) * wind.abs().min(2.0) * MAX_PROBES as f32).round() as u32;
        if looks == 0 {
            return;
        }
        let dir: i32 = if wind > 0.0 { 1 } else { -1 };
        world.enable_sky_line();
        let (left, right) = (focus.x - view_width * 1.5, focus.x + view_width * 1.5);
        for i in 0..looks {
            let seed = (tick as u32).wrapping_mul(0x632b_e5ab) ^ (i + 2000);
            let wx = left + unit(seed, 11) * (right - left);
            let top = world.sky_y(wx);
            if !top.is_finite() {
                continue;
            }
            let t = world.terrain.as_ref().unwrap();
            let (ox, oy) = (floor(t.origin.x), floor(t.origin.y));
            let (x, y) = (floor(wx) - ox, floor(top) - oy);
            if t.material_at(x, y) != Some(Material::Snow) {
                continue;
            }
            // In the lee of something higher upwind, the wind passes over it.
            let solid = |dx: i32, dy: i32| world.probe_at(Vec2::new((ox + x + dx) as f32 + 0.5, (oy + y + dy) as f32 + 0.5)) == Some(false);
            if (1..=SHELTER).any(|d| solid(-dir * d, -1 - d / 2)) {
                continue;
            }
            // Along the surface if it can, or up over the next pixel of a pile.
            let empty = |dx: i32, dy: i32| t.pixel(x + dx, y + dy).is_some_and(|p| p[3] == 0);
            let to = if empty(dir, 0) {
                (x + dir, y)
            } else if empty(0, -1) && empty(dir, -1) {
                (x + dir, y - 1)
            } else {
                continue;
            };
            world.terrain.as_mut().unwrap().move_pixel((x, y), to);
        }
    }

    /// Lands a ground strike that fell at `at` against `world`: on the highest open ground
    /// within `self.strikes.reach` pixels of `at.x`, the nearest column first where heights
    /// tie; on the surface of water lying there, which is open to the sky, else on the first
    /// solid pixel. The terrain there is scorched, heated and discharged into. Returns the
    /// top of the pixel struck, or `None` when no column in reach has ground (making it a sky
    /// flash). Turns the sky line on.
    pub fn ground_strike(&self, world: &mut World, at: Vec2) -> Option<Vec2> {
        ground_strike_with(world, self.strikes, at)
    }

    /// Where a strike in world column `x` would land: the top of the first solid pixel (the
    /// sky line), or of water lying above it, which is open to the sky too; and whether it is
    /// water. `None` for a column with nothing in it.
    fn strike_top(world: &World, x: i32) -> Option<(f32, bool)> {
        let sky = world.sky_y(x as f32 + 0.5);
        if let Some(t) = &world.terrain {
            let (lx, oy) = (x - floor(t.origin.x), floor(t.origin.y));
            let bottom = if sky.is_finite() { floor(sky) - oy } else { t.size().1 as i32 };
            if let Some(ly) = t.surface_water_above(lx, bottom) {
                return Some(((oy + ly) as f32, true));
            }
        }
        sky.is_finite().then_some((sky, false))
    }

    /// Lands all unlanded ground strikes from this tick against `world` using `self.strikes`.
    fn land_strikes_on(&mut self, world: &mut World) {
        let strikes = self.strikes;
        self.land_strikes(|at| {
            // Reuses `ground_strike`'s exact strike landing against `world` without borrowing `self`.
            ground_strike_with(world, strikes, at)
        });
    }

    /// Runs the deterministic pre-update weather hook: steps the weather clock, lands any
    /// generated ground strikes on `world`, syncs terrain ambient heat with air temperature,
    /// casts rain probes (including steam on hot terrain), and applies rainfall/snowfall/
    /// drift/evaporation. Returns `Some((wind, gust))` while the weather is on.
    pub fn before_update(&mut self, world: &mut World, tick: u64, tick_rate: u32, view_width: f32) -> Option<(Vec2, f32)> {
        self.step(tick_rate);
        self.land_strikes_on(world);
        if let Some(t) = world.terrain.as_mut()
            && let Some(heat) = self.take_ambient_heat(t.fields.ambient_heat())
            && heat != t.fields.ambient_heat()
        {
            t.set_ambient_heat(heat);
        }
        if self.is_on() {
            let (readings, focus) = (self.readings(), self.focus());
            self.rain_probes(world, &readings, focus, view_width, tick);
            self.rain_on_world(world, &readings, focus, view_width, tick);
            Some((readings.wind, readings.gust))
        } else {
            self.rain_hits.clear();
            self.steam_spawned = 0;
            None
        }
    }

    /// Runs the deterministic post-update weather hook: lands any ground strikes requested by
    /// the game during `Game::update` (`strike(...)`).
    pub fn after_update(&mut self, world: &mut World) {
        self.land_strikes_on(world);
    }
}

#[cfg(feature = "sim-world")]
fn ground_strike_with(world: &mut World, s: Strikes, at: Vec2) -> Option<Vec2> {
    world.enable_sky_line();
    let reach = s.reach.max(0.0) as i32;
    let centre = floor(at.x);
    let mut best: Option<(f32, bool, i32)> = None;
    for d in 0..=reach {
        for x in if d == 0 { [centre, centre] } else { [centre - d, centre + d] } {
            if let Some((y, water)) = WeatherSim::strike_top(world, x)
                && best.is_none_or(|(b, _, _)| y < b)
            {
                best = Some((y, water, x));
            }
        }
    }
    let (top, water, x) = best?;
    let hit = Vec2::new(x as f32 + 0.5, top);
    if let Some(t) = &mut world.terrain
        && t.material_at(x - floor(t.origin.x), floor(top) - floor(t.origin.y)).is_some()
    {
        let centre = Vec2::new(hit.x, hit.y + 0.5);
        t.scorch_circle(centre, s.scorch, 0.5);
        if !water {
            t.heat_circle(centre, s.heat_radius, s.heat);
        }
        t.discharge(centre, s.strength);
    }
    Some(hit)
}
