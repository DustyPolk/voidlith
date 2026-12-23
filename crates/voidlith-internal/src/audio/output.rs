//! The game's side of sound: `Audio`, which is `ctx.audio` (SPEC.md section 16.2).
//!
//! `Audio` turns calls into `Command` values and pushes them into a lock-free queue. At
//! the other end of the queue an `AudioOutput` owns the mixer and is asked for samples: by
//! a test offline, or — when the `audio` feature is enabled and `open_device` succeeds — by
//! the OS sound device's thread. With nothing connected the calls do nothing.

use super::device::Device;
#[cfg(feature = "sim-world")]
use super::material_sound::{MaterialAudio, MaterialSounds};
use super::mixer::Retired;
use super::song::{Clock, Playing};
use super::spatial::{Heard, Hearing, SpatialAudio};
use super::stream::Feed;
#[cfg(feature = "sim-weather")]
use super::weather_sound::{WeatherAudio, WeatherSounds};
use super::{Bus, Command, Fade, Mixer, Play, Sound, VoiceId};
#[cfg(feature = "sim-actors")]
use crate::actors::Splash;
use crate::bubbles::Bubbles;
use crate::sim_state::{SimState, WorldSlot};
#[cfg(feature = "sim-weather")]
use crate::weather::{Readings, WeatherEvent};
#[cfg(feature = "sim-world")]
use crate::world::events::MaterialEvents;
use glam::Vec2;
use std::path::Path;

/// How many commands can wait for the audio thread. A game sends a handful a tick, and
/// the thread takes them every few milliseconds.
const COMMANDS: usize = 1024;
/// How many ended sounds can wait to be handed back to the game thread.
const RETURNS: usize = 256;

struct Link {
    commands: rtrb::Producer<Command>,
    returned: rtrb::Consumer<Retired>,
    rate: u32,
    feed: Feed,
}

/// Pure-CPU lock-free command transport and voice-ID allocator shared by `Audio` and its
/// game-thread controllers (`SpatialAudio`, `MaterialAudio`, `WeatherAudio`).
#[derive(Default)]
pub(super) struct AudioTransport {
    next_id: u64,
    link: Option<Link>,
    dropped: u64,
}

impl AudioTransport {
    pub(super) fn alloc_id(&mut self) -> VoiceId {
        self.next_id += 1;
        VoiceId(self.next_id)
    }

    pub(super) fn connected(&self) -> bool {
        self.link.is_some()
    }

    pub(super) fn rate(&self) -> Option<u32> {
        self.link.as_ref().map(|l| l.rate)
    }

    pub(super) fn dropped_commands(&self) -> u64 {
        self.dropped
    }

    pub(super) fn streams(&self) -> usize {
        self.link.as_ref().map_or(0, |l| l.feed.streams())
    }

    pub(super) fn send(&mut self, command: Command) {
        if let Some(link) = &mut self.link {
            if link.commands.is_full() {
                self.dropped += 1;
            } else {
                let _ = link.commands.push(command);
            }
        }
    }

    pub(super) fn send_play(&mut self, id: VoiceId, play: Play) {
        if let Some(link) = &mut self.link {
            if link.commands.is_full() {
                self.dropped += 1;
            } else {
                let cmd = link.feed.play(id, play);
                let _ = link.commands.push(cmd);
            }
        }
    }

    pub(super) fn play(&mut self, play: Play) -> VoiceId {
        let id = self.alloc_id();
        self.send_play(id, play);
        id
    }

    fn make_link(rate: u32, threaded: bool) -> (Link, AudioOutput) {
        let (commands, command_end) = rtrb::RingBuffer::new(COMMANDS);
        let (return_end, returned) = rtrb::RingBuffer::new(RETURNS);
        let link = Link { commands, returned, rate, feed: Feed::new(threaded) };
        (link, AudioOutput { mixer: Mixer::new(rate), commands: command_end, returned: return_end })
    }

    fn install(&mut self, link: Link) {
        self.link = Some(link);
    }

    fn pop_retired(&mut self) -> Option<VoiceId> {
        self.link.as_mut().and_then(|link| link.returned.pop().ok().map(|retired| retired.id))
    }

    fn update_streams(&mut self) {
        if let Some(link) = &mut self.link {
            link.feed.update();
        }
    }
}

/// Plays sounds. This is `ctx.audio`.
///
/// Every call returns at once: it only puts a command in a queue. With nothing connected
/// (a silent `Audio` or no sound device), the calls do nothing and the game runs the same.
pub struct Audio {
    pub(super) transport: AudioTransport,
    /// Optional `cpal` hardware stream, isolated outside pure-CPU transport.
    device: Device,
    /// The music that was started last, for the next piece to fade it out.
    pub(super) music: Option<VoiceId>,
    /// How sounds with a place in the world are heard: distances, and what walls do.
    pub hearing: Hearing,
    spatial: SpatialAudio,
    /// What the weather sounds like (SPEC.md 16.4). No sounds by default: then the weather
    /// is silent and costs nothing here.
    #[cfg(feature = "sim-weather")]
    pub weather: WeatherSounds,
    #[cfg(feature = "sim-weather")]
    weather_audio: WeatherAudio,
    /// What the materials sound like (SPEC.md 16.5). No sounds by default: then the
    /// materials are silent and cost nothing here.
    #[cfg(feature = "sim-world")]
    pub materials: MaterialSounds,
    #[cfg(feature = "sim-world")]
    material_audio: MaterialAudio,
    /// Sounds by name, for scripts: `audio.play("jump")`.
    sounds: Vec<(String, Sound)>,
    /// Which buses are paused, and whether everything is, as last asked.
    bus_paused: [bool; 3],
    all_paused: bool,
    /// Last master and per-bus volumes asked for (`1.0` by default).
    master_volume: f32,
    bus_volumes: [f32; 3],
    /// The game's ticks a second, the clock `keep_time` saw last, and whether the engine
    /// moved the clock since.
    pub(super) tick_rate: u32,
    pub(super) clock: Option<Clock>,
    pub(super) landed: bool,
    /// The songs playing, which `keep_time` keeps in time with the tick.
    pub(super) songs: Vec<Playing>,
}

impl Default for Audio {
    fn default() -> Self {
        Audio::silent()
    }
}

impl Audio {
    /// An `Audio` connected to nothing. Sounds can be loaded and played; nothing is heard.
    pub fn silent() -> Audio {
        Audio {
            transport: AudioTransport::default(),
            device: Device::default(),
            music: None,
            hearing: Hearing::default(),
            spatial: SpatialAudio::default(),
            #[cfg(feature = "sim-weather")]
            weather: WeatherSounds::default(),
            #[cfg(feature = "sim-weather")]
            weather_audio: WeatherAudio::default(),
            #[cfg(feature = "sim-world")]
            materials: MaterialSounds::default(),
            #[cfg(feature = "sim-world")]
            material_audio: MaterialAudio::default(),
            sounds: Vec::new(),
            bus_paused: [false; 3],
            all_paused: false,
            master_volume: 1.0,
            bus_volumes: [1.0; 3],
            tick_rate: 60,
            clock: None,
            landed: false,
            songs: Vec::new(),
        }
    }

    fn sync_volumes_to_transport(&mut self) {
        if self.master_volume != 1.0 {
            self.transport.send(Command::MasterVolume { volume: self.master_volume });
        }
        for bus in [Bus::Music, Bus::Effects, Bus::Interface] {
            let v = self.bus_volumes[bus as usize];
            if v != 1.0 {
                self.transport.send(Command::BusVolume { bus, volume: v });
            }
        }
    }

    /// Connects this `Audio` to a mixer that the caller renders, and returns that end.
    /// For tests and tools: commands go through the same queue as with a device, and
    /// `output.render(..)` stands in for the sound device asking for samples. Sounds
    /// added by name are kept.
    pub fn connect_offline(&mut self, rate: u32) -> AudioOutput {
        self.device.close();
        let (link, output) = AudioTransport::make_link(rate, false);
        self.transport.install(link);
        self.sync_volumes_to_transport();
        output
    }

    /// A new `Audio` already connected to an offline output.
    pub fn offline(rate: u32) -> (Audio, AudioOutput) {
        let mut audio = Audio::silent();
        let output = audio.connect_offline(rate);
        (audio, output)
    }

    /// Opens the system's default sound device and plays through it from now on. The
    /// device calls for samples on a thread of its own. On an error (no device, or a
    /// sample format the engine does not write) nothing changes and the game stays silent.
    #[cfg(feature = "audio")]
    pub fn open_device(&mut self) -> Result<(), String> {
        let link = self.device.open(|rate| AudioTransport::make_link(rate, true))?;
        self.transport.install(link);
        self.sync_volumes_to_transport();
        Ok(())
    }

    /// Starts the open device again. A browser keeps a page's sound suspended until the
    /// person presses something, so the window loop calls this on the first key or button
    /// press there. With no open device it does nothing.
    #[cfg(feature = "audio")]
    pub fn resume_device(&mut self) {
        self.device.resume();
    }

    /// Is anything taking the commands: a sound device, or an offline output?
    pub fn connected(&self) -> bool {
        self.transport.connected()
    }

    /// Frames per second of the output, when connected.
    pub fn rate(&self) -> Option<u32> {
        self.transport.rate()
    }

    /// How many commands were thrown away because the queue was full. It stays at zero
    /// unless nothing has taken commands for a long while.
    pub fn dropped_commands(&self) -> u64 {
        self.transport.dropped_commands()
    }

    /// Notifies every controller that a voice has permanently ended (either reported
    /// `Retired` by the mixer, or discarded while still buffered before reaching the mixer).
    fn notify_retired(&mut self, id: VoiceId) {
        self.spatial.on_retired(id);
        self.forget_song(id);
        if self.music == Some(id) {
            self.music = None;
        }
        #[cfg(feature = "sim-weather")]
        self.weather_audio.on_retired(id);
        #[cfg(feature = "sim-world")]
        self.material_audio.on_retired(id);
    }

    /// Notifies every controller that a live voice in the mixer was asked to stop or fade out.
    fn notify_stopped(&mut self, id: VoiceId) {
        self.forget_song(id);
        if self.music == Some(id) {
            self.music = None;
        }
        #[cfg(feature = "sim-weather")]
        self.weather_audio.on_stopped(id);
        #[cfg(feature = "sim-world")]
        self.material_audio.on_stopped(id);
    }

    /// Starts a sound and returns a handle to it at once. Pass a `&Sound` for the plain
    /// case, or a `Play` to set volume, pan, pitch, looping and bus:
    /// `ctx.audio.play(Play::new(&sound).volume(0.5).pitch(1.2))`.
    pub fn play(&mut self, play: impl Into<Play>) -> VoiceId {
        self.transport.play(play.into())
    }

    /// Stops a sound, with a fade of a few milliseconds. A sound with an envelope is let go
    /// instead and falls over its release. Nothing happens if it has ended.
    pub fn stop(&mut self, id: VoiceId) {
        if self.spatial.forget_unsent(id) {
            self.notify_retired(id);
        } else {
            self.notify_stopped(id);
            self.transport.send(Command::Stop { id });
        }
    }

    /// Fades a sound to silence over `seconds` and then stops it.
    pub fn fade_out(&mut self, id: VoiceId, seconds: f32) {
        self.fade_out_along(id, seconds, Fade::Linear);
    }

    fn fade_out_along(&mut self, id: VoiceId, seconds: f32, curve: Fade) {
        if self.spatial.forget_unsent(id) {
            self.notify_retired(id);
        } else {
            self.notify_stopped(id);
            self.transport.send(Command::FadeOut { id, seconds, curve });
        }
    }

    /// Starts a piece of music and fades the one that was playing out, both over `fade`
    /// seconds: a cross-fade. With 0 the old piece stops and the new one starts at once.
    /// Music is on the music bus and loops, the whole sound or the part named with
    /// `Play::loop_from` or `Play::loop_between`:
    /// `ctx.audio.play_music(Play::new(&theme).loop_from(88_200), 2.0)`.
    pub fn play_music(&mut self, play: impl Into<Play>, fade: f32) -> VoiceId {
        self.change_music(play.into(), fade, Fade::Linear)
    }

    /// `play_music` with both fades on the equal-power curve: the old piece falls as a
    /// cosine and the new one rises as a sine, so two unlike pieces keep their loudness
    /// through the change. Two copies of one sound playing in step swell by 3 dB instead;
    /// for those, `play_music` stays level.
    pub fn cross_fade(&mut self, play: impl Into<Play>, seconds: f32) -> VoiceId {
        self.change_music(play.into(), seconds, Fade::EqualPower)
    }

    pub(super) fn change_music(&mut self, mut play: Play, fade: f32, curve: Fade) -> VoiceId {
        if let Some(old) = self.music.take() {
            self.fade_out_along(old, fade, curve);
        }
        (play.looped, play.bus, play.fade_in, play.fade_curve) = (true, Bus::Music, fade, curve);
        let id = self.play(play);
        self.music = Some(id);
        id
    }

    /// Fades the music out over `fade` seconds and stops it.
    pub fn stop_music(&mut self, fade: f32) {
        if let Some(id) = self.music.take() {
            self.fade_out(id, fade);
        }
    }

    /// The music started last, if it has not been stopped or retired.
    pub fn music(&self) -> Option<VoiceId> {
        self.music
    }

    /// The volume of one sound. For a sound with a place this is its volume at the
    /// listener's side; what is heard is less with distance and walls.
    pub fn set_volume(&mut self, id: VoiceId, volume: f32) {
        if !self.spatial.set_volume(id, volume) {
            self.transport.send(Command::SetVolume { id, volume });
        }
    }

    /// Where between left and right one sound is. A sound with a place is put where it
    /// belongs every tick, so this does not last on one.
    pub fn set_pan(&mut self, id: VoiceId, pan: f32) {
        self.transport.send(Command::SetPan { id, pan });
    }

    /// Muffles one sound: turns down what lies above `hertz`. Infinity takes it away. A
    /// sound with a place is muffled by the walls every tick, so this does not last on one.
    pub fn set_lowpass(&mut self, id: VoiceId, hertz: f32) {
        self.transport.send(Command::SetLowpass { id, cutoff: hertz });
    }

    /// How much more of one sound goes into the reverb than its bus sends, from -1 to 1.
    /// Below 0 it is drier than the rest of its bus. The change takes a few milliseconds.
    pub fn set_reverb_send(&mut self, id: VoiceId, send: f32) {
        if !self.spatial.set_unsent_reverb(id, send) {
            self.transport.send(Command::SetReverbSend { id, send });
        }
    }

    /// The pitch of one sound: 1 its own, 2 an octave up. For a sound with a place this is
    /// its own pitch, which a time bubble scales; it reaches the mixer at the tick's end.
    pub fn set_pitch(&mut self, id: VoiceId, pitch: f32) {
        if !self.spatial.set_pitch(id, pitch) {
            self.transport.send(Command::SetPitch { id, pitch });
        }
    }

    /// The volume of everything on one bus: music, effects or interface.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        if volume.is_finite() {
            self.bus_volumes[bus as usize] = volume.clamp(0.0, 16.0);
        }
        self.transport.send(Command::BusVolume { bus, volume });
    }

    /// The last volume set on `bus` (`1.0` by default).
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.bus_volumes[bus as usize]
    }

    /// The volume of everything.
    pub fn set_master_volume(&mut self, volume: f32) {
        if volume.is_finite() {
            self.master_volume = volume.clamp(0.0, 16.0);
        }
        self.transport.send(Command::MasterVolume { volume });
    }

    /// The last master volume set (`1.0` by default).
    pub fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// The reverb, the sound of a room: how much of it is heard, from 0 to 1, and how
    /// many seconds a sound takes to die away in it. 0 turns it off, and off it costs
    /// nothing. With `hearing.reverb` on, the engine sets this itself from the size of
    /// the space around the listener.
    pub fn set_reverb(&mut self, amount: f32, seconds: f32) {
        self.transport.send(Command::Reverb { amount, seconds });
    }

    /// How much of one bus goes into the reverb, from 0 to 1. The effects go in whole
    /// and music and the interface not at all, unless this says otherwise.
    pub fn set_bus_reverb(&mut self, bus: Bus, send: f32) {
        self.transport.send(Command::BusReverb { bus, send });
    }

    /// Stops every sound on one bus, discarding any buffered unsent `play_at` sounds on that
    /// bus and clearing matching tracked handles in every controller.
    pub fn stop_bus(&mut self, bus: Bus) {
        self.transport.send(Command::StopBus { bus });
        if bus == Bus::Music {
            self.songs.clear();
        }
        if bus == Bus::Music {
            self.music = None;
        }
        #[cfg(feature = "sim-weather")]
        self.weather_audio.on_stop_bus(bus);
        #[cfg(feature = "sim-world")]
        self.material_audio.on_stop_bus(bus);
        self.spatial.discard_unsent_bus(bus, |_id| {
            #[cfg(feature = "sim-world")]
            self.material_audio.on_retired(_id);
        });
    }

    /// Stops every sound on every bus, discarding buffered unsent `play_at` sounds and
    /// clearing tracked handles in every controller.
    pub fn stop_all(&mut self) {
        self.transport.send(Command::StopAll);
        self.songs.clear();
        self.music = None;
        #[cfg(feature = "sim-weather")]
        self.weather_audio.on_stop_all();
        #[cfg(feature = "sim-world")]
        self.material_audio.on_stop_all();
        self.spatial.discard_unsent_all(|_id| {
            #[cfg(feature = "sim-world")]
            self.material_audio.on_retired(_id);
        });
    }

    /// Pauses one sound. It fades out over a few milliseconds, so it does not click, and
    /// then holds its place; `resume` fades it back in from there.
    pub fn pause(&mut self, id: VoiceId) {
        if !self.spatial.pause(id, true, &mut self.transport) && !self.pause_song(id, true) {
            self.transport.send(Command::Pause { id, on: true });
        }
    }

    /// Lets a paused sound go on. A sound with a place that a frozen time bubble holds goes
    /// on when the bubble lets it go.
    pub fn resume(&mut self, id: VoiceId) {
        if !self.spatial.pause(id, false, &mut self.transport) && !self.pause_song(id, false) {
            self.transport.send(Command::Pause { id, on: false });
        }
    }

    /// Pauses everything on one bus, as `pause` does one sound: music keeps its place. A
    /// sound started on the bus while it is paused waits, silent, and starts on `resume_bus`.
    pub fn pause_bus(&mut self, bus: Bus) {
        self.bus_paused[bus as usize] = true;
        self.transport.send(Command::PauseBus { bus, on: true });
    }

    pub fn resume_bus(&mut self, bus: Bus) {
        self.bus_paused[bus as usize] = false;
        self.transport.send(Command::PauseBus { bus, on: false });
    }

    /// Pauses every sound, on every bus: for a pause menu, or a game that loses focus.
    pub fn pause_all(&mut self) {
        self.all_paused = true;
        self.transport.send(Command::PauseAll { on: true });
    }

    pub fn resume_all(&mut self) {
        self.all_paused = false;
        self.transport.send(Command::PauseAll { on: false });
    }

    /// Is this bus paused, by `pause_bus` or by `pause_all`?
    pub fn bus_paused(&self, bus: Bus) -> bool {
        self.bus_paused[bus as usize] || self.all_paused
    }

    /// Where the world is heard from: the hero, or the middle of the screen. Sounds with
    /// a place are heard from here. Until it is set, each is heard as if from its own place.
    pub fn set_listener(&mut self, pos: Vec2) {
        self.spatial.set_listener(pos);
    }

    /// Where the world is heard from, if it was set.
    pub fn listener(&self) -> Option<Vec2> {
        self.spatial.listener()
    }

    /// Starts a sound at a place in the world and returns a handle to it at once. It is
    /// quieter with distance, to the side it comes from, and muffled by solid terrain and
    /// tiles between it and the listener; `ctx.audio.hearing` says how much. The engine
    /// looks again every tick, so the sound changes as the listener moves and as walls
    /// come and go. The sound itself starts at the end of the tick it was asked for in.
    pub fn play_at(&mut self, play: impl Into<Play>, pos: Vec2) -> VoiceId {
        let id = self.transport.alloc_id();
        // With nothing listening there is nothing to look after.
        if self.transport.connected() {
            self.spatial.play_at(id, play.into(), pos);
        }
        id
    }

    /// Moves a sound that has a place.
    pub fn set_position(&mut self, id: VoiceId, pos: Vec2) {
        self.spatial.set_position(id, pos);
    }

    /// How many sounds with a place are being looked after.
    pub fn placed(&self) -> usize {
        self.spatial.placed()
    }

    /// What is heard of a sound with a place, as the mixer was last told at the end of a
    /// tick: its volume, with the sound's own, its pan and its cutoff (infinity with nothing
    /// in the way). `None` before its first tick's end, once it is no longer looked after,
    /// and with no sound output connected. For a game that shows or logs what is heard.
    pub fn heard_of(&self, id: VoiceId) -> Option<Heard> {
        self.spatial.heard_of(id)
    }

    /// How muffled a sound with a place is now, from 0 with nothing in the way to 1 behind
    /// `hearing.wall` pixels of solid ground or more. `None` as for `heard_of`.
    pub fn muffled(&self, id: VoiceId) -> Option<f32> {
        self.spatial.muffled(id)
    }

    /// The reverb the room round the listener was last given, while `hearing.reverb` is on:
    /// how much of it is heard and the seconds a sound takes to die away. 0 for the amount
    /// in the open, with it off, and with no sound output connected.
    pub fn room_reverb(&self) -> (f32, f32) {
        self.spatial.room_reverb()
    }

    /// Works out what is heard of every sound with a place, and tells the mixer what
    /// changed. The engine calls this at the end of every tick. With no such sound it
    /// does nothing. A sound inside a time bubble (`bubbles`) plays at its own pitch
    /// times the rate where it is, so at 0.5 an octave lower; in a frozen bubble it is held,
    /// silent and in its place, until the bubble goes or it leaves it.
    pub fn hear(&mut self, world: &WorldSlot, bubbles: &Bubbles) {
        self.spatial.hear(self.hearing, world, bubbles, &mut self.transport);
    }

    /// Plays the weather: the rain and wind loops at the levels the readings give, thunder
    /// for each `Thunder` event, all muffled by how covered `hearer` is. `readings` is
    /// `None` while the weather is off; `wind_here` is the wind's speed at the hearer. The
    /// engine calls it once a tick. With no sound connected, or none set, it does nothing.
    #[cfg(feature = "sim-weather")]
    pub fn hear_weather(&mut self, readings: Option<&Readings>, hearer: Vec2, wind_here: f32, events: &[WeatherEvent], world: &WorldSlot) {
        self.weather_audio.hear_weather(&self.weather, self.hearing, readings, hearer, wind_here, events, world, &mut self.transport);
    }

    /// Plays the materials: for each kind with a sound, loops at the groups of a lasting
    /// kind nearest the listener, and brief sounds where the others happened, and the splash
    /// sound where actors crossed a liquid surface. `events` is the terrain's table of the
    /// last step (`Terrain::events()`), or `None` with no terrain; `splashes` are the ones
    /// queued in this tick (`Actors::splashes()`). The engine calls it once a tick, after the
    /// materials step. With no sound connected, or none set, it does nothing.
    #[cfg(feature = "sim-world")]
    pub fn hear_materials(
        &mut self,
        events: Option<&MaterialEvents>,
        #[cfg(feature = "sim-actors")] splashes: &[Splash],
    ) {
        self.material_audio.hear_materials(
            &self.materials,
            self.hearing,
            events,
            #[cfg(feature = "sim-actors")]
            splashes,
            &mut self.spatial,
            &mut self.transport,
        );
    }

    /// How many voices the material sounds hold now, loops and brief sounds, counted until
    /// the mixer reports them ended: at most `MATERIAL_VOICES`.
    #[cfg(feature = "sim-world")]
    pub fn material_voices(&self) -> usize {
        self.material_audio.voices()
    }

    /// Plays once, at `at`, the sound that a group of `of.kind` mostly of `of.material` plays
    /// (the kind's when there is no material), at its volume times `volume`, never looped, a
    /// little higher or lower as the others are. It takes one of the `MATERIAL_VOICES` and
    /// leaves the gaps alone. `None` with no such sound, no voice free, or no sound connected.
    #[cfg(feature = "sim-world")]
    pub fn play_material(&mut self, of: impl Into<super::Of>, at: Vec2, volume: f32) -> Option<VoiceId> {
        let of = of.into();
        let sound = match of.material {
            Some(material) => self.materials.heard_as(of.kind, material),
            None => self.materials.get(of.kind),
        }?;
        let (sound, base) = (sound.sound.clone(), sound.volume);
        self.material_audio
            .play_material_once(&sound, base * volume, at, self.materials.pitch_spread, &mut self.spatial, &mut self.transport)
    }

    /// `play_material`, for the splash in `liquid`, or with `None` the splash for any liquid.
    #[cfg(feature = "sim-world")]
    pub fn play_splash(&mut self, liquid: Option<voidlith_sim::world::materials::Material>, at: Vec2, volume: f32) -> Option<VoiceId> {
        let sound = match liquid {
            Some(liquid) => self.materials.splash_heard_as(liquid),
            None => self.materials.splash(),
        }?;
        let (sound, base) = (sound.sound.clone(), sound.volume);
        self.material_audio
            .play_material_once(&sound, base * volume, at, self.materials.pitch_spread, &mut self.spatial, &mut self.transport)
    }

    /// Drives the world-driven audio controllers for one simulation tick: weather ambience
    /// and thunder, material loops and brief sounds, and spatial attenuation/reverb/time-
    /// bubble modulation for every placed sound.
    pub fn step_world(&mut self, sim: &SimState) {
        #[cfg(feature = "sim-weather")]
        {
            let hearer = self.listener().unwrap_or(sim.weather.focus());
            let readings = sim.weather.is_on().then(|| sim.weather.readings());
            let wind = if readings.is_some() {
                sim.weather.wind_at(hearer.x, sim.time.world_ticks()).length()
            } else {
                0.0
            };
            self.hear_weather(readings.as_ref(), hearer, wind, sim.weather.events(), &sim.world);
        }
        #[cfg(feature = "sim-world")]
        self.hear_materials(
            sim.world.terrain.as_ref().map(crate::world::terrain::Terrain::events),
            #[cfg(feature = "sim-actors")]
            sim.actors.splashes(),
        );
        self.hear(&sim.world, sim.time.bubbles());
    }

    /// Gives a sound a name, so that scripts can play it: `audio.play("jump")`. A name
    /// that is taken gets the new sound.
    pub fn add(&mut self, name: &str, sound: Sound) {
        match self.sounds.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = sound,
            None => self.sounds.push((name.to_string(), sound)),
        }
    }

    /// Loads a WAV file and gives it a name. Returns the sound too.
    pub fn load_wav(&mut self, name: &str, path: impl AsRef<Path>) -> Result<Sound, String> {
        let sound = Sound::load_wav(path)?;
        self.add(name, sound.clone());
        Ok(sound)
    }

    /// Loads a WAV or an Ogg Vorbis file and gives it a name. Returns the sound too.
    pub fn load(&mut self, name: &str, path: impl AsRef<Path>) -> Result<Sound, String> {
        let sound = Sound::load(path)?;
        self.add(name, sound.clone());
        Ok(sound)
    }

    /// Loads an Ogg Vorbis file to be decoded while it plays (`Sound::load_stream`), and
    /// gives it a name. Returns the sound too. For music and other long sounds:
    /// `ctx.audio.load_stream("theme", "music/theme.ogg")`.
    pub fn load_stream(&mut self, name: &str, path: impl AsRef<Path>) -> Result<Sound, String> {
        let sound = Sound::load_stream(path)?;
        self.add(name, sound.clone());
        Ok(sound)
    }

    /// How many streamed sounds are being decoded for: the plays of them that have not
    /// ended. 0 with nothing connected.
    pub fn streams(&self) -> usize {
        self.transport.streams()
    }

    /// The sound with that name.
    pub fn sound(&self, name: &str) -> Option<&Sound> {
        self.sounds.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }

    /// Lets go of the sounds that finished playing and, where no thread does it, decodes
    /// the next frames of the streamed ones. The engine calls this once per frame: the
    /// audio thread hands ended sounds back so that it never frees memory itself.
    pub fn update(&mut self) {
        while let Some(id) = self.transport.pop_retired() {
            self.notify_retired(id);
        }
        self.transport.update_streams();
    }
}

impl From<&Sound> for Play {
    fn from(sound: &Sound) -> Play {
        Play::new(sound)
    }
}

/// The audio thread's side: the mixer and the far ends of the queues. Whoever owns one
/// calls `render` whenever samples are wanted.
pub struct AudioOutput {
    mixer: Mixer,
    commands: rtrb::Consumer<Command>,
    returned: rtrb::Producer<Retired>,
}

impl AudioOutput {
    /// Does the commands that arrived, then writes the next `out.len() / 2` stereo frames.
    /// Like the mixer it wraps, it neither allocates nor frees.
    pub fn render(&mut self, out: &mut [f32]) {
        while let Ok(command) = self.commands.pop() {
            self.mixer.apply(command);
        }
        self.mixer.render(out);
        // Ended sounds go back to the game thread to be dropped there. What does not fit
        // in the queue now waits in the mixer for the next call.
        while self.returned.slots() > 0 {
            let Some(ended) = self.mixer.pop_ended() else { break };
            let _ = self.returned.push(ended);
        }
    }

    /// The mixer, to look at: how many voices are sounding, and at what rate it renders.
    pub fn mixer(&self) -> &Mixer {
        &self.mixer
    }
}
