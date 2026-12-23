//! What the weather looks like (SPEC.md section 15.5, 41 and 43): the
//! sky and the ambient light darken with `cover` (`effective_sky`), rain falls in three
//! depths, and where it is cold enough snow falls in its place, slowly,
//! fluttering, carried by the wind; eaves drip, gusts lift debris, and lightning draws its
//! bolt and flashes the sky, with impact frames.
//!
//! This is the pure-CPU look state, sky-tinting math, and particle-emission presentation
//! for the weather (`WeatherLook`). The simulation half, `voidlith_sim::weather::WeatherSim`,
//! changes the world and is in snapshots; everything here is only seen. `WeatherLook` drives
//! lightning bolts, flashes, impact frames, rain/snow/drip/debris emission, and `effective_sky`
//! purely on CPU through `ParticleSink`, with `Renderer` forwarding its weather methods here.
//! Nothing here takes from the game's random numbers, is in a snapshot or changes `Settings`.
//!
//! Rain is particles, three kinds on three layers: far rain behind the terrain, the rain
//! proper on the actors' layer, which collides, and a few near drops in front of
//! everything. Drops are emitted on a line just above the view of the last drawn frame, only
//! in columns whose sky line is below that line, so nothing is emitted under a roof or in a
//! cave, and more under a gust than between gusts. Far and near drops do not collide, so
//! their life is set when they are spawned, to end above the highest sky line of every
//! column the wind could carry them to.

use glam::Vec2;

use crate::Settings;
use voidlith_sim::color::Color;
use voidlith_sim::sim_state::WorldSlot;
use voidlith_sim::types::{ParticleKind, ParticleSink, Spawn};
use voidlith_sim::weather::{Readings, WeatherEvent, WeatherSim, gust_tick, snow_share, unit, wind_at};
#[cfg(feature = "sim-world")]
use voidlith_sim::world::floor;
#[cfg(feature = "sim-world")]
use voidlith_sim::world::sky::{Eave, MAX_EAVES};

#[cfg(not(feature = "sim-world"))]
#[inline]
fn floor(x: f32) -> i32 {
    x.floor() as i32
}

/// Pure-CPU view geometry passed to [`WeatherLook`] presentation methods.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WeatherView {
    /// Top-left world pixel of the rendered view, guard band included (rain/bolt top line).
    pub origin: Vec2,
    /// World-space centre of the visible view (without guard band).
    pub centre: Vec2,
    /// Half-extents of the visible view in world pixels (without guard band).
    pub half: Vec2,
    /// Internal render dimensions in pixels (virtual size + 2 * guard).
    pub internal: (u32, u32),
    /// Simulation tick rate in Hz (used for the 1-second rolling lightning pulse window).
    pub tick_rate: f32,
}

impl WeatherView {
    /// Builds view geometry for a camera centred at `centre` with `virtual_size`, `guard`,
    /// and `tick_rate` Hz (matching `Renderer::last_view` / `last_origin` at zoom 1).
    pub fn from_camera(centre: Vec2, virtual_size: (u32, u32), guard: u32, tick_rate: f32) -> Self {
        let virt = Vec2::new(virtual_size.0 as f32, virtual_size.1 as f32);
        let half = virt * 0.5;
        let origin = (centre - half).floor() - Vec2::splat(guard as f32);
        WeatherView {
            origin,
            centre,
            half,
            internal: (virtual_size.0 + 2 * guard, virtual_size.1 + 2 * guard),
            tick_rate,
        }
    }
}

impl Default for WeatherView {
    fn default() -> Self {
        WeatherView::from_camera(Vec2::ZERO, (320, 180), 8, 60.0)
    }
}

/// The most effects that start in a tick, at `detail` 1: drips, steam and debris together.
pub const MAX_EFFECTS: u32 = 32;
/// A wind above this, in pixels a tick, lifts debris: a breeze.
pub const BREEZE: f32 = 0.3;

/// Bolts drawn at once; a strike past this many while they last draws its flash only.
pub(crate) const MAX_BOLTS: usize = 4;
/// Flashes running at once.
pub(crate) const MAX_FLASHES: usize = 4;
/// Pulses remembered, for the limit of three in any second.
const MAX_PULSES: usize = 8;
/// A flash pulse counts for the limit if its brightness rises through this share of a full
/// flash; a fainter rise and fall is below the threshold and does not count.
pub const PULSE_LEVEL: f32 = 0.25;
/// The most pulses in any rolling second, across every strike and sky flash.
pub const MAX_PULSES_A_SECOND: usize = 3;
/// The most particles one stroke of a bolt uses; a strike draws at most two strokes at once.
pub const MAX_BOLT_PIXELS: usize = 512;
/// Points of a bolt's path, and of a branch, after midpoint displacement.
pub(crate) const PATH_POINTS: usize = 129;
pub(crate) const BRANCH_POINTS: usize = 33;
/// How long a flash lasts, and when its second pulse and the return stroke come.
pub(crate) const FLASH_TICKS: u64 = 13;
pub(crate) const SECOND_PULSE: u64 = 4;
/// The most columns rain reads the sky line of in a tick.
pub(crate) const MAX_COLUMNS: usize = 16_384;

/// The shape of one flash.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Pattern {
    /// Full, dark, 70%, then a decay: two pulses.
    Full,
    /// One soft rise and fall to this peak: one pulse (or none, below `PULSE_LEVEL`).
    Soft(f32),
}

impl Pattern {
    /// Its brightness `age` ticks after it began, 0 to 1.
    pub(crate) fn level(self, age: u64) -> f32 {
        match self {
            Pattern::Full => match age {
                0 | 1 => 1.0,
                2 | 3 => 0.0,
                4 | 5 => 0.7,
                6..FLASH_TICKS => 0.7 * (1.0 - (age - 5) as f32 / (FLASH_TICKS - 5) as f32),
                _ => 0.0,
            },
            Pattern::Soft(peak) => match age {
                0..3 => peak * (age + 1) as f32 / 3.0,
                3..FLASH_TICKS => peak * (1.0 - (age - 2) as f32 / (FLASH_TICKS - 2) as f32),
                _ => 0.0,
            },
        }
    }

    /// The ages at which its pulses start: where its brightness rises through
    /// `PULSE_LEVEL`. At most two, and how many.
    pub(crate) fn pulses(self) -> ([u64; 2], usize) {
        let (mut at, mut n) = ([0; 2], 0);
        for age in 0..FLASH_TICKS {
            let (now, before) = (self.level(age), if age == 0 { 0.0 } else { self.level(age - 1) });
            if now >= PULSE_LEVEL && before < PULSE_LEVEL && n < 2 {
                at[n] = age;
                n += 1;
            }
        }
        (at, n)
    }
}

#[derive(Copy, Clone, Debug)]
pub(crate) struct Bolt {
    pub(crate) start: u64,
    pub(crate) from: Vec2,
    pub(crate) to: Vec2,
    pub(crate) seed: u32,
    /// Whether it strikes again on the flash's second pulse.
    pub(crate) returns: bool,
}

#[derive(Copy, Clone, Debug)]
pub(crate) struct FlashRun {
    pub(crate) start: u64,
    pub(crate) pattern: Pattern,
    /// A sky flash is dimmer than a ground strike.
    pub(crate) scale: f32,
}

/// The strikes being drawn, and the pulses of the last second. Owned by `WeatherLook`.
#[derive(Clone, Debug)]
pub(crate) struct LightningState {
    pub(crate) bolts: [Option<Bolt>; MAX_BOLTS],
    pub(crate) flashes: [Option<FlashRun>; MAX_FLASHES],
    pulses: [u64; MAX_PULSES],
    next_pulse: usize,
    /// Whether this tick's frames are impact frames: set by `apply_weather`.
    pub(crate) impact: bool,
}

impl Default for LightningState {
    fn default() -> Self {
        LightningState { bolts: [None; MAX_BOLTS], flashes: [None; MAX_FLASHES], pulses: [u64::MAX; MAX_PULSES], next_pulse: 0, impact: false }
    }
}

impl LightningState {
    /// Whether these new pulses keep every window of `window` ticks to the limit.
    pub(crate) fn allows(&self, new: &[u64], window: u64) -> bool {
        if new.is_empty() {
            return true;
        }
        let (first, last) = (new[0], new[new.len() - 1]);
        let known = |t: u64| t != u64::MAX;
        (first.saturating_sub(window - 1)..=last).all(|w| {
            let inside = |t: u64| t >= w && t < w + window;
            self.pulses.iter().filter(|&&t| known(t) && inside(t)).count() + new.iter().filter(|&&t| inside(t)).count() <= MAX_PULSES_A_SECOND
        })
    }

    pub(crate) fn remember(&mut self, at: u64) {
        self.pulses[self.next_pulse] = at;
        self.next_pulse = (self.next_pulse + 1) % MAX_PULSES;
    }

    pub(crate) fn flash_level(&self, tick: u64) -> f32 {
        self.flashes.iter().flatten().filter(|f| tick >= f.start).map(|f| f.pattern.level(tick - f.start) * f.scale).fold(0.0, f32::max)
    }

    pub(crate) fn impact_at(&self, tick: u64) -> bool {
        self.flashes.iter().flatten().any(|f| f.pattern == Pattern::Full && tick >= f.start && tick < f.start + 2)
    }
}

/// A jagged path from `a` to `b` by midpoint displacement: each midpoint pushed sideways by
/// up to `rough` of its segment's length, into `out`, whose length is a power of two plus one.
pub(crate) fn displace(out: &mut [Vec2], a: Vec2, b: Vec2, rough: f32, seed: u32) {
    let n = out.len() - 1;
    out[0] = a;
    out[n] = b;
    let mut step = n;
    let mut k = 0;
    while step > 1 {
        let half = step / 2;
        for i in (half..n).step_by(step) {
            let (p, q) = (out[i - half], out[i + half]);
            let along = q - p;
            let side = Vec2::new(-along.y, along.x);
            k += 1;
            out[i] = (p + q) * 0.5 + side * (unit(seed, k) * 2.0 - 1.0) * rough;
        }
        step = half;
    }
}

/// How rain looks and how much of it falls, or snow (`RainLook::snow`). Each array is far,
/// middle and near; the defaults named are the rain's.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RainLook {
    /// Drops a tick are `rain × density × detail × width / 100`, `width` in pixels. 6.
    pub density: f32,
    /// A quality setting: 1, or less to thin the rain on a slow machine.
    pub detail: f32,
    /// The most drops spawned in a tick. 256.
    pub max_spawns: u32,
    /// The particle kinds rain uses, set up by the weather: 26, 27 and 28.
    pub kinds: [u8; 3],
    /// Their layers: behind the terrain, the actors' layer, in front of everything.
    pub layers: [u8; 3],
    /// The share of drops at each depth: 35%, 60% and 5%.
    pub shares: [f32; 3],
    /// How fast drops fall at each depth, pixels a tick, in still air: 2, 3 and 6.
    pub fall: [f32; 3],
    /// How long a drop's streak is, pixels: 2, 4 and 8.
    pub streaks: [f32; 3],
    /// sRGB colour of each depth's drops.
    pub colours: [[u8; 3]; 3],
    /// How much the wind carries drops (the kinds' `wind`). 0.1.
    pub wind: f32,
    /// A trace of glow, so that rain does not vanish wholly in the dark. 0.05.
    pub emissive: f32,
    /// How far each depth sways to the sides as it falls, in pixels (the kinds' `flutter`):
    /// 0 for rain.
    pub flutter: [f32; 3],
    /// How many ticks a middle drop lasts once it lands, dithering away over the last half
    /// of them when more than 3: 3 for rain, which hops once and is gone.
    pub landed: f32,
}

impl Default for RainLook {
    fn default() -> Self {
        RainLook {
            density: 6.0,
            detail: 1.0,
            max_spawns: 256,
            kinds: [26, 27, 28],
            layers: [4, 128, 250],
            shares: [0.35, 0.60, 0.05],
            fall: [2.0, 3.0, 6.0],
            streaks: [2.0, 4.0, 8.0],
            colours: [[96, 108, 128], [150, 165, 190], [200, 212, 232]],
            wind: 0.1,
            emissive: 0.05,
            flutter: [0.0; 3],
            landed: 3.0,
        }
    }
}

impl RainLook {
    /// Snow: kinds 32, 33 and 34 on the rain's layers, falling 0.35, 0.6 and 1 pixel a tick
    /// in still air, with no streak, carried by the wind by a share of 0.25 so that the
    /// gusts push it about, and fluttering 0.6, 1 and 1.5 pixels to the sides. Its density
    /// is 3, half the rain's, since a flake stays in view five times as long as a drop, and
    /// it glows by 0.12, more than rain, since snow is white. A middle flake lasts 40 ticks
    /// once it lands.
    pub fn snow() -> RainLook {
        RainLook {
            density: 3.0,
            detail: 1.0,
            max_spawns: 256,
            kinds: [32, 33, 34],
            layers: [4, 128, 250],
            shares: [0.4, 0.55, 0.05],
            fall: [0.35, 0.6, 1.0],
            streaks: [0.0; 3],
            colours: [[150, 158, 176], [222, 228, 240], [250, 252, 255]],
            wind: 0.25,
            emissive: 0.12,
            flutter: [0.6, 1.0, 1.5],
            landed: 40.0,
        }
    }
}

/// The look of the weather, and what it keeps from tick to tick. `Renderer::weather_look`.
#[derive(Clone, Debug)]
pub struct WeatherLook {
    /// Multiplied onto the base `ambient`, `sky_top` and `sky_bottom` by `effective_sky` (the
    /// `Settings` stay untinted) at full `cover`, and by a share of it at less.
    pub cover_tint: Color,
    /// Multiplied on as well at full `storm`.
    pub storm_tint: Color,
    pub rain: RainLook,
    /// How snow looks: what falls where the weather's `cold` is past `SNOW_FROM`, in place of rain or, in sleet, with it. `RainLook::snow()`.
    pub snow: RainLook,
    /// What a lightning flash adds to the ambient light and the sky at its brightest, and
    /// how much: linear 0.8, 0.85, 1.0, times 1.
    pub flash_colour: Color,
    pub flash_strength: f32,
    /// The particle kind a bolt is drawn with, 29, set up by the weather; its colour, glow
    /// (1.5) and layer (100).
    pub bolt_kind: u8,
    pub bolt_colour: [u8; 3],
    pub bolt_emissive: f32,
    pub bolt_layer: u8,
    /// Impact frames: for the first two ticks of a full flash the quantizer draws the whole
    /// picture in four flash colours, with no dither (needs a palette). `impact_colours` names
    /// them, each snapped to its nearest palette colour; `None`, the default, takes the
    /// palette's darkest and lightest colours and the two nearest a cold blue.
    pub impact_frames: bool,
    pub impact_colours: Option<[Color; 4]>,
    /// Visible thunder: when a strike's thunder arrives, a weak ring as wide as the screen
    /// crosses it from the strike's side, `thunder_ring` pixels strong at full loudness over
    /// `thunder_ticks` ticks, and the camera trembles by `thunder_shake` pixels. 2, 50, 1.5.
    pub thunder_ring: f32,
    pub thunder_ticks: u32,
    pub thunder_shake: f32,
    /// Wet ground: solid ground within `soak` pixels (4) below the sky line darkens by up to
    /// `wet_darkening` (0.3) at full `wetness`.
    pub soak: f32,
    pub wet_darkening: f32,
    /// Run-off and debris: the particle kinds drips (30) and debris (31) are drawn
    /// with, set up by the weather; the drips' colour, and the two colours debris takes, a
    /// leaf and a fleck of dust, which the game gives.
    pub drip_kind: u8,
    pub drip_colour: [u8; 3],
    pub debris_kind: u8,
    pub debris_colours: [[u8; 3]; 2],
    /// The weather's wetness this tick, 0 while it is off: the darkening runs only above 0.
    pub(crate) wetness: f32,
    /// Drips, steam and debris started in the tick `effects_tick`, against the budget.
    pub(crate) effects: u32,
    pub(crate) effects_tick: u64,
    /// The day clock's tint of the sky and the ambient light, multiplied on with the
    /// cover's and the storm's; `None` while no clock runs (SPEC 15.5).
    pub day_tint: Option<Color>,
    /// The readings from the last `apply_weather` call (`None` while the weather is off).
    pub(crate) last_readings: Option<Readings>,
    /// The lightning flash brightness at the last `apply_weather` call (0 to 1).
    pub(crate) last_flash: f32,
    /// Active lightning bolts, flash pulses, and impact-frame state.
    pub(crate) lightning: LightningState,
    /// The fraction of a drop, and of a flake, carried to the next tick.
    pub(crate) carry: [f32; 2],
    /// Drops and flakes emitted so far: each takes its numbers from this.
    pub(crate) count: u32,
    /// Drops, and flakes, spawned in the last tick.
    pub(crate) spawned: u32,
    pub(crate) flakes: u32,
    /// The sky line of every column rain can reach this tick, read once a tick; kept, so
    /// that it is allocated once.
    pub(crate) columns: Vec<f32>,
}

impl Default for WeatherLook {
    fn default() -> Self {
        WeatherLook {
            cover_tint: Color::linear(0.42, 0.45, 0.52),
            storm_tint: Color::linear(0.6, 0.6, 0.7),
            rain: RainLook::default(),
            snow: RainLook::snow(),
            flash_colour: Color::linear(0.8, 0.85, 1.0),
            flash_strength: 1.0,
            bolt_kind: 29,
            bolt_colour: [230, 236, 255],
            bolt_emissive: 1.5,
            bolt_layer: 100,
            impact_frames: true,
            impact_colours: None,
            thunder_ring: 2.0,
            thunder_ticks: 50,
            thunder_shake: 1.5,
            soak: 4.0,
            wet_darkening: 0.3,
            drip_kind: 30,
            drip_colour: [150, 165, 190],
            debris_kind: 31,
            debris_colours: [[140, 110, 60], [180, 170, 150]],
            wetness: 0.0,
            effects: 0,
            effects_tick: u64::MAX,
            day_tint: None,
            last_readings: None,
            last_flash: 0.0,
            lightning: LightningState::default(),
            carry: [0.0; 2],
            count: 0,
            spawned: 0,
            flakes: 0,
            columns: Vec::new(),
        }
    }
}

/// The settings drips and debris read, copied out so the renderer can be borrowed meanwhile.
#[cfg(feature = "sim-world")]
pub(crate) struct EffectSettings {
    pub(crate) drip_kind: u8,
    pub(crate) drip_colour: [u8; 3],
    pub(crate) debris_kind: u8,
    pub(crate) debris_colours: [[u8; 3]; 2],
}

pub(crate) fn tinted(c: Color, t: Color) -> Color {
    Color::linear(c.r * t.r, c.g * t.g, c.b * t.b)
}

fn tinted_lit(base: [Color; 3], tint: Color, add: Color) -> [Color; 3] {
    base.map(|c| {
        let c = tinted(c, tint);
        Color::linear(c.r + add.r, c.g + add.g, c.b + add.b)
    })
}

impl WeatherLook {
    #[cfg(feature = "sim-world")]
    pub(crate) fn clone_effect_settings(&self) -> EffectSettings {
        EffectSettings { drip_kind: self.drip_kind, drip_colour: self.drip_colour, debris_kind: self.debris_kind, debris_colours: self.debris_colours }
    }

    /// Drops spawned in the last tick.
    pub fn spawned(&self) -> u32 {
        self.spawned
    }

    /// Snowflakes spawned in the last tick.
    pub fn flakes_spawned(&self) -> u32 {
        self.flakes
    }

    /// How many drips, steam and debris started in the last tick.
    pub fn effects_spawned(&self) -> u32 {
        self.effects
    }

    /// How bright the flash of lightning is at `tick`: 0 none, 1 a full ground strike.
    pub fn flash_level(&self, tick: u64) -> f32 {
        self.lightning.flash_level(tick)
    }

    /// Whether the current tick is marked as a lightning impact frame (before palette check).
    pub fn is_impact(&self) -> bool {
        self.lightning.impact
    }

    /// The ambient light, top sky and bottom sky after the last weather update's cover,
    /// storm, day clock and lightning flash (SPEC 9.4, 15.5), derived from `settings`
    /// without mutating it.
    pub fn effective_sky(&self, settings: &Settings) -> [Color; 3] {
        effective_sky(settings, self, self.last_readings.as_ref(), self.day_tint, self.last_flash)
    }

    /// The ambient light after the last weather update's cover, storm, day clock and
    /// lightning flash, derived from `settings` without mutating it.
    pub fn effective_ambient(&self, settings: &Settings) -> Color {
        self.effective_sky(settings)[0]
    }

    /// Shows a lightning strike that happened at `tick`: the flash of the ambient light and
    /// the sky, and for a ground strike the bolt from the top of `view` down to `pos`, drawn
    /// again on the flash's second pulse.
    /// The flash's pulses are kept to at most three in any second, across every strike: a
    /// strike that would break that is drawn with one soft pulse, or with a flash too faint
    /// to count. With `Settings::reduce_flashes` every flash is one soft rise and fall at
    /// 35% of the brightness.
    pub fn lightning(&mut self, pos: Vec2, ground: bool, tick: u64, view: WeatherView, settings: &Settings, particles: &mut dyn ParticleSink) {
        self.lightning_with_reduce(pos, ground, tick, view, settings.reduce_flashes, particles);
    }

    /// Shows a lightning strike using an explicit effective `reduce_flashes` flag
    /// (`author_settings.reduce_flashes || player_prefs.reduce_flashes`, ADR-0015).
    pub fn lightning_with_reduce(&mut self, pos: Vec2, ground: bool, tick: u64, view: WeatherView, reduce_flashes: bool, particles: &mut dyn ParticleSink) {
        let window = view.tick_rate.max(1.0).round() as u64;
        let state = &mut self.lightning;
        let choices: &[Pattern] = if reduce_flashes {
            &[Pattern::Soft(0.35), Pattern::Soft(0.2)]
        } else {
            &[Pattern::Full, Pattern::Soft(1.0), Pattern::Soft(0.2)]
        };
        let mut pick = Pattern::Soft(0.2);
        for &p in choices {
            let (ages, n) = p.pulses();
            let new = [tick + ages[0], tick + ages[1]];
            if state.allows(&new[..n], window) {
                pick = p;
                break;
            }
        }
        let (ages, n) = pick.pulses();
        for &age in &ages[..n] {
            state.remember(tick + age);
        }
        let scale = if ground { 1.0 } else { 0.6 };
        // A free slot; or, for a flash whose pulses count, the oldest, so that a flash allowed
        // its pulses always shows them. A faint one only takes a free slot.
        let counts = n > 0;
        let free = state.flashes.iter().position(|f| f.is_none_or(|f| tick >= f.start + FLASH_TICKS));
        let oldest = (0..MAX_FLASHES).min_by_key(|&i| state.flashes[i].map_or(0, |f| f.start));
        if let Some(i) = free.or(if counts { oldest } else { None }) {
            state.flashes[i] = Some(FlashRun { start: tick, pattern: pick, scale });
        }
        let mut draw_bolt = None;
        if ground && let Some(slot) = state.bolts.iter_mut().find(|b| b.is_none_or(|b| tick >= b.start + FLASH_TICKS)) {
            let seed = (pos.x.to_bits() ^ pos.y.to_bits().rotate_left(13)) ^ (tick as u32).wrapping_mul(0x2545_f491);
            let top = view.origin.y;
            let from = Vec2::new(pos.x + (unit(seed, 900) * 2.0 - 1.0) * 24.0, top);
            let bolt = Bolt { start: tick, from, to: pos, seed, returns: pick == Pattern::Full };
            *slot = Some(bolt);
            draw_bolt = Some(bolt);
        }
        if let Some(bolt) = draw_bolt {
            self.stroke(bolt, 0, particles);
        }
    }

    /// Shows one tick of visual weather presentation for `weather`: bolts and flashes for
    /// lightning events, sky tint inputs, wetness, impact frames, and rain/snow/drip/debris
    /// particle emission through `particles`, with the steam the rain made counted against
    /// this tick's effect budget. Purely visual — deterministic storm `FxPool` impulses are
    /// emitted in `step_sim`.
    pub fn present(&mut self, world: &mut WorldSlot, weather: &WeatherSim, tick: u64, view: WeatherView, settings: &Settings, particles: &mut dyn ParticleSink) {
        self.present_with_reduce(world, weather, tick, view, settings, settings.reduce_flashes, particles);
    }

    /// Visual weather presentation with an explicit effective `reduce_flashes` override
    /// (`author || player`, ADR-0015).
    #[allow(clippy::too_many_arguments)]
    pub fn present_with_reduce(
        &mut self,
        world: &mut WorldSlot,
        weather: &WeatherSim,
        tick: u64,
        view: WeatherView,
        settings: &Settings,
        reduce_flashes: bool,
        particles: &mut dyn ParticleSink,
    ) {
        for event in weather.events() {
            if let WeatherEvent::Lightning { pos, ground } = *event {
                self.lightning_with_reduce(pos, ground, tick, view, reduce_flashes, particles);
            }
        }
        self.day_tint = weather.day_look().map(|d| d.sky);
        let readings = weather.is_on().then(|| weather.readings());
        self.apply_inner(world, readings.as_ref(), tick, weather.steam_spawned(), view, settings, reduce_flashes, particles);
    }

    /// Shows weather `readings` alone at `tick`, with no `WeatherSim` behind them: records
    /// them and the lightning flash for `effective_sky`, sets wetness and impact frames, and
    /// emits rain, snow, drips and debris through `particles`. Never mutates `settings`.
    /// With `None` (the weather off) clears the readings and does nothing more.
    pub fn apply(&mut self, world: &mut WorldSlot, readings: Option<&Readings>, tick: u64, view: WeatherView, settings: &Settings, particles: &mut dyn ParticleSink) {
        self.apply_with_reduce(world, readings, tick, view, settings, settings.reduce_flashes, particles);
    }

    /// Bare weather readings presentation with an explicit effective `reduce_flashes` override
    /// (`author || player`, ADR-0015).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_with_reduce(
        &mut self,
        world: &mut WorldSlot,
        readings: Option<&Readings>,
        tick: u64,
        view: WeatherView,
        settings: &Settings,
        reduce_flashes: bool,
        particles: &mut dyn ParticleSink,
    ) {
        self.apply_inner(world, readings, tick, 0, view, settings, reduce_flashes, particles);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_inner(
        &mut self,
        world: &mut WorldSlot,
        readings: Option<&Readings>,
        tick: u64,
        steam_spawned: u32,
        view: WeatherView,
        settings: &Settings,
        reduce_flashes: bool,
        particles: &mut dyn ParticleSink,
    ) {
        let flash = self.flash_level(tick);
        let impact = readings.is_some() && !reduce_flashes && self.impact_frames && self.lightning.impact_at(tick);
        self.lightning.impact = impact;
        if readings.is_some() {
            self.lightning_tick(tick, particles);
        }
        (self.spawned, self.flakes) = (0, 0);
        self.begin_effects(tick, steam_spawned);
        self.wetness = readings.map_or(0.0, |r| r.wetness.clamp(0.0, 1.0));
        self.last_readings = readings.copied();
        let Some(r) = readings else {
            self.last_flash = 0.0;
            return;
        };
        self.last_flash = flash;
        // Wet ground reads the sky line.
        #[cfg(feature = "sim-world")]
        if r.wetness > 0.0 {
            world.enable_sky_line();
        }
        if r.rain > 0.0 {
            // Snow where it is cold enough, rain where it is not, and both in sleet.
            let snow = snow_share(r.cold);
            let (rain, flakes) = (self.rain, self.snow);
            if snow < 1.0 {
                self.spawned = self.emit_rain(world, rain, r.rain * (1.0 - snow), 0, r, tick, view, settings, particles);
            }
            if snow > 0.0 {
                self.flakes = self.emit_rain(world, flakes, r.rain * snow, 1, r, tick, view, settings, particles);
            }
        }
        #[cfg(feature = "sim-world")]
        self.drips_and_debris(world, r, tick, view, settings, particles);
    }

    /// Draws the return strokes that are due at `tick`.
    fn lightning_tick(&mut self, tick: u64, particles: &mut dyn ParticleSink) {
        for i in 0..MAX_BOLTS {
            if let Some(b) = self.lightning.bolts[i]
                && b.returns
                && tick == b.start + SECOND_PULSE
            {
                self.stroke(b, 1, particles);
            }
        }
    }

    /// One stroke of a bolt: its path, with one or two branches, as glowing particles, one a
    /// pixel, at most `MAX_BOLT_PIXELS`. The second stroke follows the same path, shifted by
    /// a pixel here and there.
    fn stroke(&self, b: Bolt, stroke: u32, particles: &mut dyn ParticleSink) {
        let (kind, colour, emissive) = (self.bolt_kind, self.bolt_colour, self.bolt_emissive);
        particles.set_kind(
            kind,
            ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 6.0, emissive, layer: self.bolt_layer, ..Default::default() },
        );
        let mut path = [Vec2::ZERO; PATH_POINTS];
        displace(&mut path, b.from, b.to, 0.22, b.seed);
        if stroke > 0 {
            for (i, p) in path.iter_mut().enumerate().skip(1).take(PATH_POINTS - 2) {
                let n = i as u32 + stroke * 1000;
                *p += Vec2::new((unit(b.seed, n) * 3.0).floor() - 1.0, 0.0);
            }
        }
        let mut branches = [[Vec2::ZERO; BRANCH_POINTS]; 2];
        let count = 1 + (unit(b.seed, 901) > 0.5) as usize;
        for (k, branch) in branches.iter_mut().enumerate().take(count) {
            let at = path[40 + (unit(b.seed, 902 + k as u32) * 48.0) as usize];
            let side = if unit(b.seed, 904 + k as u32) > 0.5 { 1.0 } else { -1.0 };
            let length = 20.0 + unit(b.seed, 906 + k as u32) * 30.0;
            displace(branch, at, at + Vec2::new(side * length * 0.7, length * 0.7), 0.3, b.seed ^ (k as u32 + 1));
        }
        let life = 10.0;
        let mut drawn = 0;
        let mut last;
        let plot = |p: Vec2, drawn: &mut usize, last: &mut (i32, i32), particles: &mut dyn ParticleSink| {
            let px = (floor(p.x), floor(p.y));
            if px != *last && *drawn < MAX_BOLT_PIXELS {
                *last = px;
                *drawn += 1;
                particles.spawn(Spawn { pos: Vec2::new(px.0 as f32 + 0.5, px.1 as f32 + 0.5), vel: Vec2::ZERO, rgb: colour, life, kind });
            }
        };
        let lines = std::iter::once(&path[..]).chain(branches.iter().take(count).map(|b| &b[..]));
        for line in lines {
            last = (i32::MIN, i32::MIN);
            for seg in line.windows(2) {
                let (a, z) = (seg[0], seg[1]);
                let steps = (z - a).abs().max_element().ceil().max(1.0) as u32;
                for s in 0..=steps {
                    plot(a + (z - a) * (s as f32 / steps as f32), &mut drawn, &mut last, particles);
                }
            }
        }
    }

    /// Sets up the kinds drips and debris are drawn with.
    #[cfg(feature = "sim-world")]
    fn effect_kinds(&self, particles: &mut dyn ParticleSink) {
        let (drip, debris, emissive) = (self.drip_kind, self.debris_kind, self.rain.emissive);
        particles.set_kind(
            drip,
            ParticleKind { gravity: 0.2, drag: 0.0, bounce: 0.3, friction: 0.5, emissive, fade_ticks: 0.0, collide: true, layer: 128, wind: 0.0, streak: 2.0, hit_life: 3.0, fluid: 0.0, flutter: 0.0, ..Default::default() },
        );
        particles.set_kind(
            debris,
            ParticleKind { gravity: 0.02, drag: 0.0, bounce: 0.2, friction: 0.6, emissive: 0.0, fade_ticks: 20.0, collide: true, layer: 128, wind: 1.0, streak: 0.0, hit_life: 0.0, fluid: 0.0, flutter: 0.0, ..Default::default() },
        );
    }

    /// Drips from the eaves in view while the ground is wet, and debris lifted from exposed
    /// ground in view under a gust while the wind is above a breeze.
    #[cfg(feature = "sim-world")]
    fn drips_and_debris(&mut self, world: &mut WorldSlot, r: &Readings, tick: u64, view: WeatherView, settings: &Settings, particles: &mut dyn ParticleSink) {
        let wet = r.wetness.clamp(0.0, 1.0);
        let wind = r.wind.x.abs();
        if wet <= 0.0 && wind <= BREEZE {
            return;
        }
        world.enable_sky_line();
        self.effect_kinds(particles);
        let (centre, half) = (view.centre, view.half);
        let (left, right) = (centre.x - half.x, centre.x + half.x);
        let look = self.clone_effect_settings();
        if wet > 0.0 {
            // A drip now and then when damp, a steady stream in a downpour.
            let mut found = [None::<Eave>; MAX_EAVES];
            for (slot, e) in found.iter_mut().zip(world.eaves(left, right).iter()) {
                *slot = Some(*e);
            }
            let chance = 0.02 + 0.3 * wet;
            for e in found.into_iter().flatten() {
                let seed = (e.pos.x.to_bits() ^ e.pos.y.to_bits().rotate_left(7)) ^ (tick as u32).wrapping_mul(0x2545_f491);
                if unit(seed, 1) < chance && self.take_effect(tick) {
                    let at = Vec2::new(e.pos.x + e.side as f32 * 0.5, e.pos.y + 0.5);
                    particles.spawn(Spawn { pos: at, vel: Vec2::new(0.0, 0.5), rgb: look.drip_colour, life: 120.0, kind: look.drip_kind });
                }
            }
        }
        if wind > BREEZE {
            // Up to four tries a tick, more the stronger the wind, each at a column in view
            // that lies under a gust crest and has open ground.
            let tries = (((wind - BREEZE) * 4.0).ceil() as u32).min(4);
            for i in 0..tries {
                let seed = (tick as u32).wrapping_mul(0x9e37_79b9) ^ (i + 77);
                let x = left + unit(seed, 2) * (right - left);
                let w = wind_at(x, gust_tick(tick), r.wind, r.gust, settings.gust_length, settings.gust_speed);
                if w.x.abs() <= r.wind.x.abs() || unit(seed, 3) > 0.5 {
                    continue;
                }
                // Ground in view, top to bottom, not a roof above it or a floor below it.
                let ground = world.sky_y(x);
                if !ground.is_finite() || (ground - centre.y).abs() > half.y || !self.take_effect(tick) {
                    continue;
                }
                let colour = look.debris_colours[(unit(seed, 4) * 2.0) as usize % 2];
                particles.spawn(Spawn { pos: Vec2::new(x, ground - 1.5), vel: Vec2::new(w.x * 0.5, -0.6), rgb: colour, life: 180.0, kind: look.debris_kind });
            }
        }
    }

    /// Sets up the kinds of a look, rain's or snow's. Cheap when nothing changed: `set_kind`
    /// uploads only a kind that differs.
    fn rain_kinds(l: RainLook, particles: &mut dyn ParticleSink) {
        let k = l.wind.clamp(0.01, 1.0);
        for d in 0..3 {
            // Falling at `fall` in still air: each tick v = (v + g)(1 − k), so g = fall × k / (1 − k).
            let gravity = l.fall[d] * k / (1.0 - k).max(0.01);
            let middle = d == 1;
            particles.set_kind(
                l.kinds[d],
                ParticleKind {
                    gravity,
                    drag: 0.0,
                    bounce: if middle { 0.2 } else { 0.0 },
                    friction: 0.5,
                    emissive: l.emissive,
                    fade_ticks: if middle && l.landed > 3.0 { l.landed * 0.5 } else { 0.0 },
                    collide: middle,
                    layer: l.layers[d],
                    wind: k,
                    streak: l.streaks[d],
                    hit_life: if middle { l.landed.max(0.0) } else { 0.0 },
                    fluid: 0.0,
                    flutter: l.flutter[d],
                    ..Default::default()
                },
            );
        }
    }

    /// Emits a tick's drops of the look `l` (rain's or snow's) at the rate `amount` (the
    /// share of `rain` that falls as it), carrying the fraction left over in `carry[slot]`.
    /// Returns how many it spawned.
    #[allow(clippy::too_many_arguments)]
    fn emit_rain(
        &mut self,
        world: &mut WorldSlot,
        l: RainLook,
        amount: f32,
        slot: usize,
        r: &Readings,
        tick: u64,
        view: WeatherView,
        settings: &Settings,
        particles: &mut dyn ParticleSink,
    ) -> u32 {
        #[cfg(feature = "sim-world")]
        world.enable_sky_line();
        #[cfg(not(feature = "sim-world"))]
        let _ = world;
        Self::rain_kinds(l, particles);
        let (wind, gust, len, speed) = (r.wind, r.gust.clamp(0.0, 1.0), settings.gust_length, settings.gust_speed);
        // The view of the last drawn frame, guard band included.
        let (origin, size) = (view.origin, Vec2::new(view.internal.0 as f32, view.internal.1 as f32));
        let top = origin.y - 1.0;
        let bottom = origin.y + size.y;
        // The slant: drops drift by the wind, at most `1 + gust` times its mean, on the way
        // down; the line is widened on the upwind side by as far as the slowest depth drifts
        // while crossing the view.
        let (wx_lo, wx_hi) = {
            let (a, b) = (wind.x * (1.0 - gust), wind.x * (1.0 + gust));
            (a.min(b), a.max(b))
        };
        let (wy_lo, wy_hi) = {
            let (a, b) = (wind.y * (1.0 - gust), wind.y * (1.0 + gust));
            (a.min(b), a.max(b))
        };
        let slowest = l.fall.iter().cloned().fold(f32::INFINITY, f32::min) + wy_lo;
        if slowest <= 0.1 {
            return 0;
        }
        // How far a flake can flutter to either side of where the wind takes it: twice its
        // flutter, since it sets off at any point of its sway.
        let sway = (2.0 * l.flutter.iter().cloned().fold(0.0f32, f32::max).max(0.0)).ceil() as i32;
        let crossing = (bottom - top) / slowest;
        let reach = (wx_hi.abs().max(wx_lo.abs()) * crossing).min(4096.0);
        let (left, width) = if wind.x > 0.0 {
            (origin.x - reach, size.x + reach)
        } else if wind.x < 0.0 {
            (origin.x, size.x + reach)
        } else {
            (origin.x, size.x)
        };
        // The sky line of every column a drop can start in or drift to, read once.
        let first = floor(left + (wx_lo * crossing).min(0.0)) - 2 - sway;
        let last = (floor(left + width + (wx_hi * crossing).max(0.0)) + 2 + sway).min(first + MAX_COLUMNS as i32 - 1);
        let mut columns = std::mem::take(&mut self.columns);
        columns.clear();
        #[cfg(feature = "sim-world")]
        columns.extend((first..=last).map(|cx| world.sky_y(cx as f32 + 0.5)));
        #[cfg(not(feature = "sim-world"))]
        columns.extend((first..=last).map(|_| f32::INFINITY));
        let sky_at = |cx: i32| columns.get((cx - first) as usize).copied().unwrap_or(f32::NEG_INFINITY);
        let want = amount.clamp(0.0, 1.0) * l.density * l.detail * width / 100.0 + self.carry[slot];
        let n = want.floor();
        self.carry[slot] = want - n;
        let n = (n as u32).min(l.max_spawns);
        let mut count = self.count;
        let mut spawned = 0;
        for _ in 0..n {
            count = count.wrapping_add(1);
            let id = count;
            // A column, weighted by the gust over it: thick under a gust, thin between.
            let mut x = None;
            for attempt in 0..8 {
                let cx = left + unit(id, attempt) * width;
                let w = wind_at(cx, gust_tick(tick), wind, gust, len, speed);
                let factor = if wind.x != 0.0 {
                    w.x / wind.x
                } else if wind.y != 0.0 {
                    w.y / wind.y
                } else {
                    1.0
                };
                if unit(id, 100 + attempt) * (1.0 + gust) <= factor {
                    x = Some((cx, w));
                    break;
                }
            }
            let Some((x, w)) = x else { continue };
            // Nothing under a roof: the column's sky must start below the line.
            if sky_at(floor(x)) <= top {
                continue;
            }
            let pick = unit(id, 200);
            let depth = if pick < l.shares[0] {
                0
            } else if pick < l.shares[0] + l.shares[1] {
                1
            } else {
                2
            };
            let (vy, vy_lo, vy_hi) = (l.fall[depth] + w.y, l.fall[depth] + wy_lo, l.fall[depth] + wy_hi);
            if vy_lo <= 0.1 {
                continue;
            }
            // Ticks until it leaves the bottom of the view, at the slowest it can fall.
            let ticks = (bottom - top) / vy_lo;
            let life = if depth == 1 {
                // The middle drops collide, and stop on what they hit.
                ticks + 8.0
            } else {
                // The highest sky line of every column it could reach on the way, flutter
                // included, and one more on each side for the shader's gusts, which differ
                // from Rust's by a hair.
                let fl = 2.0 * l.flutter[depth].max(0.0);
                let a = x + (wx_lo * ticks).min(0.0) - fl;
                let b = x + (wx_hi * ticks).max(0.0) + fl;
                let (from, to) = (floor(a) - 1, floor(b) + 1);
                if from < first || to > last {
                    continue; // past the columns read: not known to be safe
                }
                let sky = columns[(from - first) as usize..=(to - first) as usize].iter().fold(bottom, |m, &h| m.min(h));
                // While it lives, y = top + n × vy ≤ top + n × vy_hi stays above `sky`.
                ((sky - 0.25 - top) / vy_hi).ceil()
            };
            if life < 1.0 {
                continue;
            }
            let colour = l.colours[depth];
            particles.spawn(Spawn { pos: Vec2::new(x, top), vel: Vec2::new(w.x, vy), rgb: colour, life, kind: l.kinds[depth] });
            spawned += 1;
        }
        self.columns = columns;
        self.count = count;
        spawned
    }

    /// Starts the effect budget for `tick`, seeded with deterministic `steam_spawned` from
    /// `WeatherSim`.
    pub(crate) fn begin_effects(&mut self, tick: u64, steam_spawned: u32) {
        if self.effects_tick != tick {
            (self.effects_tick, self.effects) = (tick, steam_spawned);
        }
    }

    /// Takes one visual effect (drip or debris) from this tick's budget, respecting `detail`.
    #[cfg(feature = "sim-world")]
    pub(crate) fn take_effect(&mut self, tick: u64) -> bool {
        self.begin_effects(tick, 0);
        let cap = (MAX_EFFECTS as f32 * self.rain.detail.clamp(0.0, 1.0)).round() as u32;
        if self.effects < cap {
            self.effects += 1;
            true
        } else {
            false
        }
    }

    /// What the weather does to the ambient light and the sky: the colour it multiplies them
    /// by, from the cloud cover, the storm and the day clock's tint, and the light a
    /// lightning flash as bright as `flash` (0 to 1) adds on top.
    fn sky_tint(&self, r: &Readings, day: Option<Color>, flash: f32) -> (Color, Color) {
        let one = Color::WHITE;
        let mut tint = tinted(one.lerp(self.cover_tint, r.cover.clamp(0.0, 1.0)), one.lerp(self.storm_tint, r.storm.clamp(0.0, 1.0)));
        if let Some(day) = day {
            tint = tinted(tint, day);
        }
        (tint, self.flash_colour.scale(self.flash_strength * flash))
    }
}

/// The ambient light, top sky and bottom sky after the weather's cover, storm, day clock
/// and lightning flash (SPEC 9.4, 15.5). Pure: reads `settings` without modifying it.
/// With `readings` `None` (weather off), returns the game's unmodified base colours.
pub fn effective_sky(settings: &Settings, look: &WeatherLook, readings: Option<&Readings>, day: Option<Color>, flash: f32) -> [Color; 3] {
    let base = [settings.ambient, settings.sky_top, settings.sky_bottom];
    let Some(r) = readings else { return base };
    let (tint, add) = look.sky_tint(r, day, flash);
    tinted_lit(base, tint, add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    fn near(a: Color, b: Color) -> bool {
        (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs() < 1e-5
    }

    #[test]
    fn probe_fall_speeds_match_default_rain_and_snow_looks() {
        assert_eq!(voidlith_sim::weather::RAIN_FALL_SPEED, RainLook::default().fall[1]);
        assert_eq!(voidlith_sim::weather::SNOW_FALL_SPEED, RainLook::snow().fall[1]);
    }

    #[test]
    fn effective_sky_preserves_base_settings_and_tints_cover_and_storm() {
        let mut settings = Settings::default();
        let ambient = Color::linear(0.5, 0.6, 0.8);
        let sky_top = Color::linear(0.2, 0.4, 0.9);
        let sky_bottom = Color::linear(0.6, 0.7, 0.8);
        (settings.ambient, settings.sky_top, settings.sky_bottom) = (ambient, sky_top, sky_bottom);
        let look = WeatherLook {
            cover_tint: Color::linear(0.5, 0.5, 0.5),
            storm_tint: Color::linear(0.4, 0.5, 0.8),
            ..WeatherLook::default()
        };

        // Weather off: unmodified base colours, even if day/flash inputs are passed.
        let off = effective_sky(&settings, &look, None, Some(Color::linear(0.1, 0.2, 0.3)), 1.0);
        assert_eq!(off, [ambient, sky_top, sky_bottom]);

        // Clear weather (cover=0, storm=0): base colours unchanged.
        let clear = Readings::default();
        let at_clear = effective_sky(&settings, &look, Some(&clear), None, 0.0);
        assert!(near(at_clear[0], ambient));
        assert!(near(at_clear[1], sky_top));
        assert!(near(at_clear[2], sky_bottom));

        // Full cover: multiplied by cover_tint (0.5, 0.5, 0.5).
        let cloudy = Readings { cover: 1.0, ..Default::default() };
        let at_cloudy = effective_sky(&settings, &look, Some(&cloudy), None, 0.0);
        assert!(near(at_cloudy[0], Color::linear(0.25, 0.30, 0.40)), "{:?}", at_cloudy[0]);
        assert!(near(at_cloudy[1], Color::linear(0.10, 0.20, 0.45)), "{:?}", at_cloudy[1]);
        assert!(near(at_cloudy[2], Color::linear(0.30, 0.35, 0.40)), "{:?}", at_cloudy[2]);

        // Half cover + full storm: cover lerp = (0.75, 0.75, 0.75), storm = (0.4, 0.5, 0.8)
        // combined tint = (0.30, 0.375, 0.60).
        let stormy = Readings { cover: 0.5, storm: 1.0, ..Default::default() };
        let at_storm = effective_sky(&settings, &look, Some(&stormy), None, 0.0);
        assert!(near(at_storm[0], Color::linear(0.15, 0.225, 0.48)), "{:?}", at_storm[0]);
        assert!(near(at_storm[1], Color::linear(0.06, 0.15, 0.54)), "{:?}", at_storm[1]);
        assert!(near(at_storm[2], Color::linear(0.18, 0.2625, 0.48)), "{:?}", at_storm[2]);

        // Settings itself is untouched.
        assert_eq!((settings.ambient, settings.sky_top, settings.sky_bottom), (ambient, sky_top, sky_bottom));
    }

    #[test]
    fn effective_sky_applies_day_cycle_tint_and_lightning_flash() {
        let mut settings = Settings::default();
        settings.ambient = Color::linear(0.5, 0.5, 0.5);
        settings.sky_top = Color::hex(0x5f8fd0);
        settings.sky_bottom = Color::BLACK;
        let look = WeatherLook {
            cover_tint: Color::linear(0.5, 0.5, 0.5),
            flash_colour: Color::linear(0.8, 0.85, 1.0),
            flash_strength: 0.5,
            ..WeatherLook::default()
        };
        let clear = Readings::default();

        // Day-cycle tinting: dawn is warmer than noon; midnight is darker and cooler (b > r).
        let dawn = effective_sky(&settings, &look, Some(&clear), Some(voidlith_sim::weather::day_look(0.27, 0.0).sky), 0.0);
        let noon = effective_sky(&settings, &look, Some(&clear), Some(voidlith_sim::weather::day_look(0.5, 0.0).sky), 0.0);
        let night = effective_sky(&settings, &look, Some(&clear), Some(voidlith_sim::weather::day_look(0.0, 0.0).sky), 0.0);
        assert!(dawn[1].r / dawn[1].b > noon[1].r / noon[1].b * 1.5, "{:?} at dawn vs {:?} at noon", dawn[1], noon[1]);
        assert!(night[1].b > night[1].r && night[1].b < noon[1].b * 0.5, "{:?} at night vs {:?} at noon", night[1], noon[1]);

        // Combined cover + explicit day tint + lightning flash:
        // ambient 0.5 * cover 0.5 * day (0.4, 0.6, 0.8) = (0.10, 0.15, 0.20)
        // flash add = (0.8, 0.85, 1.0) * (0.5 * 0.5) = (0.20, 0.2125, 0.25)
        // sum = (0.30, 0.3625, 0.45); sky_bottom (BLACK) still receives pure flash add.
        let cloudy = Readings { cover: 1.0, ..Default::default() };
        let combined = effective_sky(&settings, &look, Some(&cloudy), Some(Color::linear(0.4, 0.6, 0.8)), 0.5);
        assert!(near(combined[0], Color::linear(0.30, 0.3625, 0.45)), "{:?}", combined[0]);
        assert!(near(combined[2], Color::linear(0.20, 0.2125, 0.25)), "{:?}", combined[2]);
    }

    #[derive(Default)]
    struct RecordingSink {
        kinds: Vec<(u8, ParticleKind)>,
        spawns: Vec<Spawn>,
    }

    impl ParticleSink for RecordingSink {
        fn set_kind(&mut self, id: u8, kind: ParticleKind) {
            self.kinds.push((id, kind));
        }
        fn spawn(&mut self, s: Spawn) {
            self.spawns.push(s);
        }
    }

    #[test]
    fn lightning_respects_three_pulses_per_second_seizure_limit() {
        let mut look = WeatherLook::default();
        let settings = Settings::default();
        let view = WeatherView::from_camera(Vec2::new(160.0, 60.0), (160, 90), 8, 60.0);
        let mut world = WorldSlot::new();
        let mut sink = RecordingSink::default();
        let storm = Readings { cover: 1.0, rain: 1.0, storm: 1.0, ..Default::default() };

        let mut levels = Vec::with_capacity(600);
        for tick in 0..600u64 {
            look.lightning(Vec2::new(40.0 + (tick % 7) as f32 * 37.0, 100.0), true, tick, view, &settings, &mut sink);
            look.apply(&mut world, Some(&storm), tick, view, &settings, &mut sink);
            levels.push(look.flash_level(tick));
        }

        let starts: Vec<usize> = (1..levels.len()).filter(|&i| levels[i] >= PULSE_LEVEL && levels[i - 1] < PULSE_LEVEL).collect();
        assert!(starts.len() >= 8, "expected at least 8 pulses in 10 seconds, got {}", starts.len());
        let worst = (0..levels.len()).map(|w| starts.iter().filter(|&&s| s >= w && s < w + 60).count()).max().unwrap();
        assert!(worst <= MAX_PULSES_A_SECOND, "exceeded pulse rate limit: {worst} pulses in 1 second");
        assert!(levels.iter().filter(|&&l| l > 0.0).count() > 500, "sky should keep flickering faintly between pulses");
    }

    #[test]
    fn reduce_flashes_scales_peak_and_suppresses_impact_frames_and_return_stroke() {
        let view = WeatherView::from_camera(Vec2::new(80.0, 45.0), (160, 90), 8, 60.0);
        let storm = Readings { cover: 0.0, storm: 1.0, ..Default::default() };

        // Full flash
        let mut full = WeatherLook::default();
        let full_settings = Settings::default();
        let mut world = WorldSlot::new();
        let mut full_sink = RecordingSink::default();
        full.lightning(Vec2::new(80.5, 80.0), true, 1, view, &full_settings, &mut full_sink);
        let first_stroke = full_sink.spawns.len();
        assert!(first_stroke > 0 && first_stroke <= MAX_BOLT_PIXELS, "first stroke: {first_stroke}");
        let mut full_peak = 0.0f32;
        let mut full_impacts = Vec::new();
        for tick in 1..=16 {
            full.apply(&mut world, Some(&storm), tick, view, &full_settings, &mut full_sink);
            full_peak = full_peak.max(full.flash_level(tick));
            if full.is_impact() {
                full_impacts.push(tick);
            }
        }
        assert_eq!(full_peak, 1.0);
        assert_eq!(full_impacts, vec![1, 2], "impact frames on ticks 1 and 2 of full peak");
        let total_bolt_spawns = full_sink.spawns.iter().filter(|s| s.kind == full.bolt_kind).count();
        assert!(
            total_bolt_spawns > first_stroke && total_bolt_spawns <= MAX_BOLT_PIXELS * 2,
            "second return stroke fires at tick + SECOND_PULSE: first={first_stroke}, total={total_bolt_spawns}"
        );

        // Reduced flashes
        let mut reduced = WeatherLook::default();
        let mut reduced_settings = Settings::default();
        reduced_settings.reduce_flashes = true;
        let mut reduced_sink = RecordingSink::default();
        reduced.lightning(Vec2::new(80.5, 80.0), true, 1, view, &reduced_settings, &mut reduced_sink);
        let reduced_first = reduced_sink.spawns.len();
        let mut reduced_peak = 0.0f32;
        for tick in 1..=16 {
            reduced.apply(&mut world, Some(&storm), tick, view, &reduced_settings, &mut reduced_sink);
            reduced_peak = reduced_peak.max(reduced.flash_level(tick));
            assert!(!reduced.is_impact(), "reduce_flashes must suppress impact frames at tick {tick}");
        }
        assert!(reduced_peak < 0.5 && reduced_peak > 0.3, "reduced flash peak should be 0.35: {reduced_peak}");
        let reduced_total = reduced_sink.spawns.iter().filter(|s| s.kind == reduced.bolt_kind).count();
        assert_eq!(reduced_total, reduced_first, "soft reduced flash must not fire a return stroke");

        // Sky flash (ground = false) emits no bolt particles at all.
        let mut sky_sink = RecordingSink::default();
        let mut sky_look = WeatherLook::default();
        sky_look.lightning(Vec2::new(80.0, 20.0), false, 1, view, &full_settings, &mut sky_sink);
        assert!(sky_sink.spawns.is_empty(), "sky flash must not emit bolt particles");
        assert!((sky_look.flash_level(1) - 0.6).abs() < 1e-5, "sky flash scales to 0.6");

        // Player override reduces flashes even when author Settings::reduce_flashes is false.
        let mut player_reduced = WeatherLook::default();
        let mut player_sink = RecordingSink::default();
        player_reduced.lightning_with_reduce(Vec2::new(80.5, 80.0), true, 1, view, true, &mut player_sink);
        let player_first = player_sink.spawns.len();
        let mut player_peak = 0.0f32;
        for tick in 1..=16 {
            player_reduced.apply_with_reduce(&mut world, Some(&storm), tick, view, &full_settings, true, &mut player_sink);
            player_peak = player_peak.max(player_reduced.flash_level(tick));
            assert!(!player_reduced.is_impact(), "player reduce_flashes must suppress impact frames at tick {tick}");
        }
        assert!(player_peak < 0.5 && player_peak > 0.3, "player reduced flash peak should be 0.35: {player_peak}");
        assert_eq!(player_sink.spawns.iter().filter(|s| s.kind == player_reduced.bolt_kind).count(), player_first);
    }

    #[test]
    fn paused_settings_edits_reflect_immediately_without_mutating_settings() {
        let mut look = WeatherLook::default();
        let mut settings = Settings::default();
        let mut world = WorldSlot::new();
        let view = WeatherView::from_camera(Vec2::new(32.0, 18.0), (64, 36), 8, 60.0);
        let mut sink = RecordingSink::default();

        let base = Color::linear(0.5, 0.6, 0.7);
        settings.ambient = base;
        let cloudy = Readings { cover: 1.0, ..Default::default() };
        look.apply(&mut world, Some(&cloudy), 0, view, &settings, &mut sink);
        assert_eq!(settings.ambient, base, "weather never overwrites Settings::ambient");
        assert!(near(look.effective_ambient(&settings), tinted(base, look.cover_tint)));
        assert_eq!(look.effective_sky(&settings)[0], look.effective_ambient(&settings));

        // Direct edit while paused reflects immediately on read without a tick.
        let edited = Color::linear(0.2, 0.3, 0.4);
        settings.ambient = edited;
        assert!(near(look.effective_ambient(&settings), tinted(edited, look.cover_tint)));

        look.apply(&mut world, Some(&cloudy), 1, view, &settings, &mut sink);
        assert_eq!(settings.ambient, edited);
        assert!(near(look.effective_ambient(&settings), tinted(edited, look.cover_tint)));

        look.apply(&mut world, None, 2, view, &settings, &mut sink);
        assert_eq!(settings.ambient, edited);
        assert_eq!(look.effective_ambient(&settings), edited);
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn rain_and_snow_respect_roof_occlusion_gusts_and_cold_split() {
        use voidlith_sim::weather::{GUST_LENGTH, GUST_SPEED, SNOW_ALL, SNOW_FROM};
        use voidlith_sim::world::materials::Material;

        const ROCK: [u8; 4] = [90, 80, 70, 255];
        let settings = Settings::default();

        // 1. Camera inside a sealed cave under a wide roof -> zero rain spawned.
        let mut cave_world = WorldSlot::new();
        cave_world
            .create_terrain(600, 300, Vec2::new(-220.0, 0.0), 10)
            .generate_materials(|_, y| (y < 40 || y >= 280).then_some((ROCK, Material::Rock)));
        let cave_view = WeatherView::from_camera(Vec2::new(80.0, 200.0), (160, 90), 8, 60.0);
        let rain = Readings { cover: 1.0, rain: 1.0, wind: Vec2::new(1.0, 0.0), gust: 0.5, ..Default::default() };
        let mut look = WeatherLook::default();
        let mut sink = RecordingSink::default();
        for tick in 0..30 {
            look.apply(&mut cave_world, Some(&rain), tick, cave_view, &settings, &mut sink);
            assert_eq!(look.spawned(), 0, "no rain should spawn under cave roof at tick {tick}");
        }
        let rain_kinds = look.rain.kinds;
        assert!(sink.spawns.iter().all(|s| !rain_kinds.contains(&s.kind)));

        // 2. Gust-weighted rain density: denser under gust crests than troughs.
        let mut open_world = WorldSlot::new();
        let mut gust_look = WeatherLook::default();
        gust_look.rain.density = 60.0;
        let gusty = Readings { cover: 1.0, rain: 1.0, wind: Vec2::new(1.0, 0.0), gust: 1.0, ..Default::default() };
        let open_view = WeatherView::from_camera(Vec2::new(160.0, 90.0), (320, 180), 8, 60.0);
        let mut gust_sink = RecordingSink::default();
        for _ in 0..40 {
            gust_look.apply(&mut open_world, Some(&gusty), 0, open_view, &settings, &mut gust_sink);
        }
        let xs: Vec<f32> = gust_sink.spawns.iter().filter(|s| rain_kinds.contains(&s.kind)).map(|s| s.pos.x).collect();
        assert!(xs.len() > 2000, "expected many drops: {}", xs.len());
        let crest = |x: f32| wind_at(x, 0.0, gusty.wind, gusty.gust, GUST_LENGTH, GUST_SPEED).x > gusty.wind.x;
        let (lo, hi) = (xs.iter().cloned().fold(f32::INFINITY, f32::min), xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max));
        let cols_crest = (lo as i32..hi as i32).filter(|&x| crest(x as f32 + 0.5)).count() as f32;
        let cols_trough = (hi - lo) - cols_crest;
        let under = xs.iter().filter(|&&x| crest(x)).count() as f32 / cols_crest;
        let between = xs.iter().filter(|&&x| !crest(x)).count() as f32 / cols_trough;
        assert!(under > between * 1.5, "under crests {under:.2} vs between {between:.2}");

        // 3. Cold split: snow vs sleet vs rain.
        let mut snow_look = WeatherLook::default();
        let mut snow_sink = RecordingSink::default();
        let cold = Readings { cover: 1.0, rain: 1.0, cold: 0.7, ..Default::default() };
        for tick in 0..30 {
            snow_look.apply(&mut open_world, Some(&cold), tick, open_view, &settings, &mut snow_sink);
        }
        assert!(snow_look.flakes_spawned() > 0 && snow_look.spawned() == 0);
        assert!(snow_sink.spawns.iter().all(|s| snow_look.snow.kinds.contains(&s.kind)));

        let mut sleet_look = WeatherLook::default();
        let mut sleet_sink = RecordingSink::default();
        let sleet = Readings { cover: 1.0, rain: 1.0, cold: (SNOW_FROM + SNOW_ALL) * 0.5, ..Default::default() };
        let (mut drops, mut flakes) = (0, 0);
        for tick in 0..30 {
            sleet_look.apply(&mut open_world, Some(&sleet), tick, open_view, &settings, &mut sleet_sink);
            drops += sleet_look.spawned();
            flakes += sleet_look.flakes_spawned();
        }
        assert!(drops > 0 && flakes > 0, "sleet should emit both drops ({drops}) and flakes ({flakes})");
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn eave_drips_and_ground_debris_respect_roofs_breeze_and_budget() {
        use voidlith_sim::world::materials::Material;

        const ROCK: [u8; 4] = [100, 92, 84, 255];
        let settings = Settings::default();
        let view = WeatherView::from_camera(Vec2::new(80.0, 45.0), (160, 90), 8, 60.0);

        // 1. Eave drips occur at roof edges when wet and never when dry.
        let mut roof_world = WorldSlot::new();
        roof_world
            .create_terrain(160, 90, Vec2::ZERO, 10)
            .generate_materials(|x, y| ((y >= 80) || ((50..110).contains(&x) && (40..46).contains(&y))).then_some((ROCK, Material::Rock)));
        let mut look = WeatherLook::default();
        let mut sink = RecordingSink::default();
        let wet = Readings { cover: 1.0, wetness: 1.0, ..Default::default() };
        for tick in 0..40 {
            look.apply(&mut roof_world, Some(&wet), tick, view, &settings, &mut sink);
        }
        let drips: Vec<Vec2> = sink.spawns.iter().filter(|s| s.kind == look.drip_kind).map(|s| s.pos).collect();
        assert!(!drips.is_empty(), "wet roof eaves should drip");
        for p in &drips {
            assert!((p.x - 49.5).abs() < 0.01 || (p.x - 110.5).abs() < 0.01, "drip beside roof edge: {p}");
            assert!((p.y - 40.5).abs() < 0.01, "drip at roof top: {p}");
        }
        let mut dry_sink = RecordingSink::default();
        let dry = Readings { cover: 1.0, wetness: 0.0, ..Default::default() };
        for tick in 40..80 {
            look.apply(&mut roof_world, Some(&dry), tick, view, &settings, &mut dry_sink);
            assert_eq!(look.effects_spawned(), 0);
        }
        assert!(dry_sink.spawns.is_empty());

        // 2. Ground debris lifts only from exposed ground and only above BREEZE.
        let mut sheltered_world = WorldSlot::new();
        sheltered_world
            .create_terrain(160, 90, Vec2::ZERO, 10)
            .generate_materials(|x, y| ((y >= 80) || (x >= 80 && (30..34).contains(&y))).then_some((ROCK, Material::Rock)));
        let windy = Readings { cover: 0.5, wind: Vec2::new(1.4, 0.0), gust: 0.8, ..Default::default() };
        let mut debris_sink = RecordingSink::default();
        for tick in 0..200 {
            look.apply(&mut sheltered_world, Some(&windy), tick, view, &settings, &mut debris_sink);
        }
        let debris: Vec<Vec2> = debris_sink.spawns.iter().filter(|s| s.kind == look.debris_kind).map(|s| s.pos).collect();
        assert!(debris.len() > 10, "wind above breeze lifts debris: {}", debris.len());
        for p in &debris {
            assert!(p.x < 80.0 || p.y < 30.0, "debris must never lift from beneath roof: {p}");
        }
        let calm = Readings { wind: Vec2::new(BREEZE, 0.0), gust: 0.8, ..Default::default() };
        let mut calm_sink = RecordingSink::default();
        for tick in 200..300 {
            look.apply(&mut sheltered_world, Some(&calm), tick, view, &settings, &mut calm_sink);
            assert_eq!(look.effects_spawned(), 0);
        }

        // 3. Budget cap: comb of roofs + steam from WeatherSim never exceeds MAX_EFFECTS, and respects detail = 0.5.
        let mut comb_world = WorldSlot::new();
        comb_world
            .create_terrain(320, 180, Vec2::new(-80.0, 0.0), 10)
            .generate_materials(|x, y| ((y >= 170) || (x % 8 < 4 && (100..104).contains(&y))).then_some((ROCK, Material::Rock)));
        let big_view = WeatherView::from_camera(Vec2::new(80.0, 90.0), (320, 180), 8, 60.0);
        let storm = Readings { cover: 1.0, rain: 1.0, wetness: 1.0, wind: Vec2::new(2.5, 0.0), gust: 1.0, ..Default::default() };
        let mut weather = WeatherSim::new(1);
        weather.set(storm);
        let mut budget_look = WeatherLook::default();
        let mut budget_sink = RecordingSink::default();
        let mut most = 0;
        for tick in 0..120 {
            let t = comb_world.terrain.as_mut().unwrap();
            for x in (0..320).step_by(4) {
                t.heat_circle(Vec2::new(x as f32 - 79.5, 171.0), 3.0, 150);
            }
            weather.rain_probes(&mut comb_world, &storm, Vec2::new(80.0, 90.0), 320.0, tick);
            budget_look.present(&mut comb_world, &weather, tick, big_view, &settings, &mut budget_sink);
            assert!(budget_look.effects_spawned() <= MAX_EFFECTS, "tick {tick}: {}", budget_look.effects_spawned());
            most = most.max(budget_look.effects_spawned());
        }
        assert_eq!(most, MAX_EFFECTS, "budget cap should be reached on comb of eaves + steam");

        budget_look.rain.detail = 0.5;
        budget_look.present(&mut comb_world, &weather, 100, big_view, &settings, &mut budget_sink);
        assert!(budget_look.effects_spawned() <= MAX_EFFECTS / 2, "half detail halves effect budget: {}", budget_look.effects_spawned());
    }
}
