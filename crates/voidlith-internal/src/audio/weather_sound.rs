//! Weather sound (SPEC.md section 16.4): rain and wind loops that follow
//! the weather, thunder that arrives as long after a strike as its distance takes, and all
//! of it muffled under cover.
//!
//! It runs on the game thread, once a tick, after the weather has stepped: it reads the
//! readings and the tick's `Thunder` events and sends the mixer ordinary commands. Until a
//! game gives it sounds (`ctx.audio.weather = WeatherSounds::made()`) it does nothing.

use super::output::AudioTransport;
use super::spatial::Hearing;
use super::{Bus, Command, Noise, Play, Sound, VoiceId, looped};
use crate::sim_state::WorldSlot;
use crate::weather::{Readings, SKY_FLASH_DISTANCE, WeatherEvent};
use glam::Vec2;

/// What the weather sounds like: `ctx.audio.weather`. Every sound is `None` by default, and
/// then nothing is played and no ray is cast.
#[derive(Clone, Debug)]
pub struct WeatherSounds {
    /// Light rain, looped. Heard alone in a drizzle.
    pub rain_light: Option<Sound>,
    /// Heavy rain, looped. Cross-fades in as `rain` rises past 0.25, alone from 0.75.
    pub rain_heavy: Option<Sound>,
    /// Wind, looped. Its volume follows the wind at the listener, gusts and all.
    pub wind: Option<Sound>,
    /// One clap of thunder, played for every `Thunder` event.
    pub thunder: Option<Sound>,
    /// The rain's volume at `rain` 1.
    pub rain_volume: f32,
    /// The wind's volume at `WIND_FULL` pixels a tick and above.
    pub wind_volume: f32,
    /// Thunder's volume at loudness 1.
    pub thunder_volume: f32,
    /// The volume left of the rain, the wind and thunder under full cover, from 0 to 1.
    pub shelter_volume: f32,
    /// Their low-pass cutoff under full cover, in hertz.
    pub shelter_cutoff: f32,
    /// The low-pass cutoff of thunder from `SKY_FLASH_DISTANCE`'s far end, in hertz: far
    /// thunder rolls, near thunder cracks.
    pub far_thunder_cutoff: f32,
}

impl Default for WeatherSounds {
    fn default() -> WeatherSounds {
        WeatherSounds {
            rain_light: None,
            rain_heavy: None,
            wind: None,
            thunder: None,
            rain_volume: 0.6,
            wind_volume: 0.5,
            thunder_volume: 1.0,
            shelter_volume: 0.3,
            shelter_cutoff: 600.0,
            far_thunder_cutoff: 350.0,
        }
    }
}

/// The wind at which the wind loop is at its full volume, in pixels a tick: a storm's.
pub const WIND_FULL: f32 = 2.5;
/// How far up the shelter rays look for cover, in pixels.
pub const SHELTER_REACH: f32 = 160.0;
/// The shelter rays: straight up, and 45 degrees to each side.
const SHELTER_RAYS: [Vec2; 3] = [Vec2::new(0.0, -1.0), Vec2::new(-std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2), Vec2::new(std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2)];
/// How far the muffling may move in a tick: walking under a roof is heard over a sixth of a
/// second.
const SHELTER_STEP: f32 = 0.1;
/// The cutoff at which a low-pass filter no longer takes anything away.
const OPEN: f32 = 20_000.0;

impl WeatherSounds {
    /// Weather sounds made by the engine from noise, so that a game has some without
    /// files: two rain loops, a wind loop and a clap of thunder, the same every time. About
    /// 1 MB of samples, made in a few milliseconds.
    pub fn made() -> WeatherSounds {
        const RATE: u32 = 22_050;
        let sound = |samples: Vec<f32>| Some(Sound::from_samples(RATE, 1, samples).expect("made sound"));
        WeatherSounds {
            rain_light: sound(looped(RATE as usize * 2, 0x9e37_79b9, rain(0.10, 1.0 / 900.0))),
            rain_heavy: sound(looped(RATE as usize * 2, 0x85eb_ca6b, rain(0.28, 1.0 / 160.0))),
            wind: sound(looped(RATE as usize * 4, 0x2545_f491, wind(RATE as usize * 2))),
            thunder: sound(thunder(RATE as usize * 3, 0xc2b2_ae35)),
            ..WeatherSounds::default()
        }
    }

    fn any(&self) -> bool {
        self.rain_light.is_some() || self.rain_heavy.is_some() || self.wind.is_some() || self.thunder.is_some()
    }
}

/// Rain: hiss with the high notes forward, `level` loud, and drops that tick on it, one
/// every `1 / drops` samples on average.
fn rain(level: f32, drops: f32) -> impl FnMut(&mut Noise) -> f32 {
    let (mut last, mut drop) = (0.0f32, 0.0f32);
    move |n| {
        let white = n.next();
        let hiss = (white - 0.6 * last) * level;
        last = white;
        // A drop starts at a random sample and dies away over a few milliseconds.
        drop = if (n.next() + 1.0) * 0.5 < drops { 0.5 * n.next().signum() } else { drop * 0.93 };
        hiss + drop * level * 2.0
    }
}

/// Wind: low noise that swells and falls, once in each `period` samples.
fn wind(period: usize) -> impl FnMut(&mut Noise) -> f32 {
    let (mut low, mut i) = (0.0f32, 0usize);
    move |n| {
        low += 0.04 * (n.next() - low);
        i += 1;
        let swell = 0.65 + 0.35 * (std::f32::consts::TAU * i as f32 / period as f32).sin();
        low * 2.4 * swell
    }
}

/// A clap of thunder: a crack, then a rumble that rolls and dies away over the seconds.
fn thunder(frames: usize, seed: u32) -> Vec<f32> {
    let mut n = Noise(seed);
    let rate = frames as f32 / 3.0;
    let (mut brown, mut out) = (0.0f32, Vec::with_capacity(frames));
    for i in 0..frames {
        let t = i as f32 / rate;
        brown = (brown + 0.08 * n.next()) * 0.995;
        let crack = n.next() * (-t / 0.06).exp() * 0.6;
        let rumble = brown * 2.5 * (1.0 - (-t / 0.05).exp()) * (-t / 0.9).exp() * (1.0 + 0.5 * (t * 10.7).sin());
        out.push((crack + rumble).clamp(-1.0, 1.0) * 0.9);
    }
    out
}

/// Encapsulated controller for weather ambience loops, thunder claps, and shelter muffling.
#[derive(Default)]
pub(super) struct WeatherAudio {
    /// The light rain, heavy rain and wind loops while they play, and the volume and
    /// cutoff each was last told.
    loops: [Option<(VoiceId, f32, f32)>; 3],
    /// Whether each shelter ray found cover, as last looked.
    covered: [bool; 3],
    /// The ray to look along next, one a tick in turn; `None` until all three have looked.
    next: Option<usize>,
    /// How muffled the weather is now, from 0 (open sky) to 1 (full cover).
    muffle: f32,
}

impl WeatherAudio {
    pub(super) fn on_retired(&mut self, id: VoiceId) {
        self.clear_voice(id);
    }

    pub(super) fn on_stopped(&mut self, id: VoiceId) {
        self.clear_voice(id);
    }

    pub(super) fn on_stop_bus(&mut self, bus: Bus) {
        if bus == Bus::Effects {
            self.loops = [None; 3];
        }
    }

    pub(super) fn on_stop_all(&mut self) {
        self.loops = [None; 3];
    }

    fn clear_voice(&mut self, id: VoiceId) {
        for slot in &mut self.loops {
            if slot.is_some_and(|(voice, _, _)| voice == id) {
                *slot = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn hear_weather(
        &mut self,
        sounds: &WeatherSounds,
        hearing: Hearing,
        readings: Option<&Readings>,
        hearer: Vec2,
        wind_here: f32,
        events: &[WeatherEvent],
        world: &WorldSlot,
        transport: &mut AudioTransport,
    ) {
        #[cfg(not(feature = "sim-world"))]
        let _ = world;
        if !transport.connected() || !sounds.any() {
            if self.loops.iter().any(Option::is_some) {
                for k in 0..3 {
                    self.update_loop(k, None, 0.0, OPEN, transport);
                }
            }
            return;
        }
        // How covered the hearer is: three rays up, one a tick, the first time all three.
        #[cfg(feature = "sim-world")]
        let look = |ray: usize| world.solid_ahead(hearer, SHELTER_RAYS[ray], SHELTER_REACH).is_some();
        #[cfg(not(feature = "sim-world"))]
        let look = |_ray: usize| false;
        let first = self.next.is_none();
        match self.next {
            Some(ray) => {
                self.covered[ray] = look(ray);
                self.next = Some((ray + 1) % 3);
            }
            None => {
                self.covered = std::array::from_fn(look);
                self.next = Some(0);
            }
        }
        let target = self.covered.iter().filter(|&&c| c).count() as f32 / 3.0;
        self.muffle = if first { target } else { self.muffle + (target - self.muffle).clamp(-SHELTER_STEP, SHELTER_STEP) };
        let muffle = self.muffle;
        let gain = 1.0 - muffle * (1.0 - sounds.shelter_volume.clamp(0.0, 1.0));
        let cutoff = if muffle <= 0.0 { f32::INFINITY } else { OPEN * (sounds.shelter_cutoff.clamp(20.0, OPEN) / OPEN).powf(muffle) };

        // The loops: light rain alone in a drizzle, heavy rain alone in a downpour, the
        // wind by its speed here.
        // Snow falls without a sound: only the share that falls as rain is heard.
        let rain = readings.map_or(0.0, |r| r.rain.clamp(0.0, 1.0) * (1.0 - crate::weather::snow_share(r.cold)));
        let heavy = ((rain - 0.25) / 0.5).clamp(0.0, 1.0);
        let heavy = heavy * heavy * (3.0 - 2.0 * heavy);
        let wind = if readings.is_some() { (wind_here / WIND_FULL).clamp(0.0, 1.0) } else { 0.0 };
        let levels = [sounds.rain_volume * rain * (1.0 - heavy), sounds.rain_volume * rain * heavy, sounds.wind_volume * wind];
        let loop_sounds = [&sounds.rain_light, &sounds.rain_heavy, &sounds.wind];
        for (k, sound) in loop_sounds.into_iter().enumerate() {
            self.update_loop(k, sound.as_ref(), levels[k] * gain, cutoff, transport);
        }

        // Thunder: from its side, quieter and duller the further it came, and muffled.
        if let Some(clap) = &sounds.thunder {
            for e in events {
                if let WeatherEvent::Thunder { loudness, pos, distance } = *e {
                    let far = (distance / SKY_FLASH_DISTANCE.1).clamp(0.0, 1.0);
                    let rolled = OPEN * (sounds.far_thunder_cutoff.clamp(20.0, OPEN) / OPEN).powf(far);
                    let pan = ((pos.x - hearer.x) / hearing.pan_width.max(1.0)).clamp(-1.0, 1.0);
                    let play = Play::new(clap).volume(sounds.thunder_volume * loudness * gain).pan(pan).lowpass(rolled.min(cutoff)).pitch(1.0 - 0.3 * far).bus(Bus::Effects);
                    transport.play(play);
                }
            }
        }
    }

    /// Starts, changes or stops weather loop `k`: playing `sound` at `volume`, low-passed
    /// at `cutoff`, and stopped at no volume.
    fn update_loop(&mut self, k: usize, sound: Option<&Sound>, volume: f32, cutoff: f32, transport: &mut AudioTransport) {
        let audible = volume > 0.0005 && sound.is_some();
        match (self.loops[k], audible) {
            (None, true) => {
                let id = transport.play(Play::new(sound.unwrap()).looped(true).volume(volume).lowpass(cutoff).bus(Bus::Effects));
                self.loops[k] = Some((id, volume, cutoff));
            }
            (Some((id, _, _)), false) => {
                transport.send(Command::Stop { id });
                self.loops[k] = None;
            }
            (Some((id, told_volume, told_cutoff)), true) => {
                if (volume - told_volume).abs() > 0.001 {
                    transport.send(Command::SetVolume { id, volume });
                }
                if cutoff != told_cutoff {
                    transport.send(Command::SetLowpass { id, cutoff });
                }
                self.loops[k] = Some((id, volume, cutoff));
            }
            (None, false) => {}
        }
    }
}
