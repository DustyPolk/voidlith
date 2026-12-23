//! The mixer: voices, buses, and rendering into a buffer. Runs on the audio thread, so
//! nothing here allocates, frees or locks.

use super::chip::{Envelope, Gate, Osc, Phase, Tone};
use super::reverb::Reverb;
use super::song::{self, Sung};
use super::stream::StreamEnd;
use super::{Bus, DecodedSound, Fade, Play, Sound, SoundInner, Span, StreamedSound};
use std::sync::Arc;

/// How many sounds can play at once. One more takes the place of the oldest.
pub const MAX_VOICES: usize = 64;

/// How long a change of volume or pan takes, and how long a stopped voice takes to fade:
/// an instant change makes a click.
pub(super) const RAMP_SECONDS: f32 = 0.005;

/// A handle to one playing sound, to stop it or change it while it plays. Using one whose
/// sound has ended does nothing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct VoiceId(pub u64);

/// A type-safe audio source for a mixer voice: either samples in memory (never carrying a
/// stream) or a streamed Ogg sound paired with its reading end (always carrying a stream).
#[derive(Debug)]
pub(super) enum VoiceSource {
    Decoded(Arc<DecodedSound>),
    #[cfg_attr(not(feature = "ogg"), allow(dead_code))]
    Streamed {
        sound: Arc<StreamedSound>,
        stream: StreamEnd,
    },
    Chip(Tone),
    Song(Arc<song::Score>),
}

impl VoiceSource {
    fn rate(&self) -> u32 {
        match self {
            VoiceSource::Decoded(d) => d.rate,
            VoiceSource::Streamed { sound, .. } => sound.rate,
            VoiceSource::Chip(_) => 0,
            VoiceSource::Song(score) => score.rate(),
        }
    }

    fn is_streamed(&self) -> bool {
        matches!(self, VoiceSource::Streamed { .. })
    }

    fn into_sound(self) -> Sound {
        match self {
            VoiceSource::Decoded(d) => Sound { inner: SoundInner::Decoded(d) },
            VoiceSource::Streamed { sound, .. } => Sound { inner: SoundInner::Streamed(sound) },
            VoiceSource::Chip(tone) => Sound { inner: SoundInner::Chip(tone) },
            VoiceSource::Song(score) => Sound { inner: SoundInner::Song(score) },
        }
    }
}

/// A sound and its playback settings, ready for the mixer: either samples in memory, or a
/// streamed sound paired with its [`StreamEnd`].
///
/// Made by [`Command::play`] for decoded sounds or [`Feeder::play`](super::Feeder::play)
/// for any sound, so a streamed sound never reaches the mixer without its stream and a
/// decoded sound never carries one.
#[derive(Debug)]
pub struct ReadyPlay {
    pub(super) source: VoiceSource,
    pub(super) volume: f32,
    pub(super) pan: f32,
    pub(super) pitch: f32,
    pub(super) span: Span,
    pub(super) fade_in: f32,
    pub(super) fade_curve: Fade,
    pub(super) lowpass: f32,
    pub(super) reverb: f32,
    pub(super) bus: Bus,
    pub(super) gated: Option<(Envelope, Option<f32>)>,
}

impl ReadyPlay {
    pub(super) fn from_parts(play: &Play, source: VoiceSource) -> ReadyPlay {
        ReadyPlay {
            source,
            volume: play.volume,
            pan: play.pan,
            pitch: play.pitch,
            span: play.span(),
            fade_in: play.fade_in,
            fade_curve: play.fade_curve,
            lowpass: play.lowpass,
            reverb: play.reverb,
            bus: play.bus,
            gated: play.gated(),
        }
    }

    /// Is this play backed by a live stream?
    pub fn is_streamed(&self) -> bool {
        self.source.is_streamed()
    }
}

/// What can be asked of a mixer. A plain value, so that it can cross to the audio thread
/// through a queue. It is moved and not copied: a streamed [`Command::Play`] carries the
/// one reading end of a ring.
#[derive(Debug)]
pub enum Command {
    /// Start a sound. `id` is the caller's choice and names the voice from then on.
    /// Construct with [`Command::play`] for decoded/chip/song sounds or
    /// [`Feeder::play`](super::Feeder::play) for any sound (including streamed).
    Play { id: VoiceId, play: ReadyPlay },
    /// Stop one voice, with a fade of a few milliseconds. A voice with an envelope is let
    /// go instead: it falls over its release.
    Stop { id: VoiceId },
    /// Fade one voice to silence over `seconds`, from the level it has now, and then stop
    /// it, along `curve`.
    FadeOut { id: VoiceId, seconds: f32, curve: Fade },
    SetVolume { id: VoiceId, volume: f32 },
    SetPan { id: VoiceId, pan: f32 },
    SetPitch { id: VoiceId, pitch: f32 },
    /// Muffle one voice: turn down what lies above `cutoff` hertz. 20,000 and above, or
    /// infinity, takes the muffling away.
    SetLowpass { id: VoiceId, cutoff: f32 },
    /// The reverb send of one voice, from -1 to 1, on top of its bus's. The change takes
    /// a few milliseconds.
    SetReverbSend { id: VoiceId, send: f32 },
    /// The volume of everything on one bus.
    BusVolume { bus: Bus, volume: f32 },
    /// The volume of everything.
    MasterVolume { volume: f32 },
    /// The reverb: how much of it is heard, from 0 to 1, and the seconds a sound takes to
    /// die away in it. An amount of 0 turns it off.
    Reverb { amount: f32, seconds: f32 },
    /// How much of one bus goes into the reverb, from 0 to 1.
    BusReverb { bus: Bus, send: f32 },
    /// Stop every voice on one bus, as `Stop` does each.
    StopBus { bus: Bus },
    /// Stop every voice, as `Stop` does each.
    StopAll,
    /// Pause one voice (`on`) or let it go on. A paused voice fades out over a few
    /// milliseconds and then holds its place; going on, it fades in from where it held.
    Pause { id: VoiceId, on: bool },
    /// Pause every voice on one bus, those started on it while it is paused included.
    PauseBus { bus: Bus, on: bool },
    /// Pause everything.
    PauseAll { on: bool },
    /// Move a playing song to frame `frame` of its first time through, or the frame a
    /// looped song is at that many frames from its start. A song that is heard fades from
    /// where it was to where it is moved over 5 ms, so the jump does not click; a silent
    /// one jumps. A song moved past its end, with no loop, is over. Any other sound is left
    /// as it is.
    Seek { id: VoiceId, frame: u64 },
}

impl Command {
    /// Builds a [`Command::Play`] for a sound already decoded in memory. Returns `Err(play)`
    /// for a streamed sound, which must be prepared with [`Feeder::play`](super::Feeder::play)
    /// so it travels with its [`StreamEnd`].
    pub fn play(id: VoiceId, play: Play) -> Result<Command, Play> {
        let source = match &play.sound.inner {
            SoundInner::Decoded(decoded) => VoiceSource::Decoded(decoded.clone()),
            SoundInner::Chip(tone) => VoiceSource::Chip(*tone),
            SoundInner::Song(score) => VoiceSource::Song(score.clone()),
            SoundInner::Streamed(_) => return Err(play),
        };
        Ok(Command::Play { id, play: ReadyPlay::from_parts(&play, source) })
    }
}

#[derive(Debug)]
enum RetiredBody {
    Played(VoiceSource),
    Unstarted(Sound),
}

#[derive(Debug)]
pub(super) struct Retired {
    pub(super) id: VoiceId,
    body: RetiredBody,
}

impl Retired {
    fn played(id: VoiceId, source: VoiceSource) -> Retired {
        Retired { id, body: RetiredBody::Played(source) }
    }

    fn unstarted(id: VoiceId, sound: Sound) -> Retired {
        Retired { id, body: RetiredBody::Unstarted(sound) }
    }

    fn into_sound(self) -> Sound {
        match self.body {
            RetiredBody::Played(source) => source.into_sound(),
            RetiredBody::Unstarted(sound) => sound,
        }
    }
}

struct Voice {
    id: u64,
    /// `None` while the voice is free.
    source: Option<VoiceSource>,
    /// Where in the sound the next output frame is read, in frames.
    pos: f64,
    /// How far `pos` moves per output frame: the pitch times the two sample rates' ratio.
    step: f64,
    pitch: f32,
    volume: f32,
    pan: f32,
    looped: bool,
    /// The frames that repeat while looping: on reaching `loop_end`, back to `loop_start`.
    loop_start: usize,
    loop_end: usize,
    bus: Bus,
    reverb: f32,
    send: f32,
    fade: Fading,
    /// The gain of the left and right side as it is now. It follows the target a little at a time.
    gain: [f32; 2],
    /// Does the voice go through its low-pass filter? Once it does, it does to its end,
    /// so that taking the muffling away is not a jump.
    filtered: bool,
    /// How far the filter moves towards each new sample: 1 lets everything through.
    lowpass: f32,
    /// The filter's last output on each side. Not a number until the first sample has come.
    low: [f32; 2],
    /// Fading out; the voice is freed when the gain reaches zero.
    stopping: bool,
    /// Paused by itself (`Command::Pause`). Its bus or the whole mixer may pause it too.
    paused: bool,
    /// The count of plays when this one started, to find the oldest.
    started: u64,
    /// Where a tone's oscillator is.
    phase: Phase,
    /// The envelope of the note.
    gate: Option<Gate>,
    /// A song moved while it was heard, fading from where it was.
    crossing: Option<Crossing>,
}

/// A song fading from the place it was moved from to the place it was moved to.
#[derive(Clone, Copy, Debug)]
struct Crossing {
    /// The frame it was at when it was moved.
    from: u64,
    /// The frames of the fade mixed so far, and all of them.
    done: usize,
    frames: usize,
}

impl Voice {
    fn free() -> Voice {
        Voice {
            id: 0,
            source: None,
            pos: 0.0,
            step: 1.0,
            pitch: 1.0,
            volume: 1.0,
            pan: 0.0,
            looped: false,
            loop_start: 0,
            loop_end: 0,
            bus: Bus::Effects,
            reverb: 0.0,
            send: 0.0,
            fade: Fading::none(1.0),
            gain: [0.0; 2],
            filtered: false,
            lowpass: 1.0,
            low: [f32::NAN; 2],
            stopping: false,
            paused: false,
            started: 0,
            phase: Phase::START,
            gate: None,
            crossing: None,
        }
    }

    /// How far the fade has come: 1 is the voice's full volume, 0 is silence.
    fn level(&self) -> f32 {
        self.fade.level()
    }

    /// A voice is held when it, its bus or the whole mixer is paused.
    fn held(&self, bus_paused: [bool; 3], all_paused: bool) -> bool {
        self.paused || bus_paused[self.bus as usize] || all_paused
    }

    /// One with an envelope falls over its release; any other, or one that is held,
    /// fades over a few milliseconds.
    fn let_go(&mut self, bus_paused: [bool; 3], all_paused: bool) {
        let held = self.held(bus_paused, all_paused);
        match &mut self.gate {
            Some(gate) if !held => gate.let_go(),
            _ => self.stopping = true,
        }
    }
}

struct Fading {
    from: f32,
    to: f32,
    at: u32,
    len: u32,
    curve: Fade,
    turn: [f64; 2],
    per_frame: [f64; 2],
}

impl Fading {
    fn none(level: f32) -> Fading {
        Fading { from: level, to: level, at: 0, len: 0, curve: Fade::Linear, turn: [0.0, 1.0], per_frame: [0.0, 1.0] }
    }

    fn new(from: f32, to: f32, len: u32, curve: Fade) -> Fading {
        let angle = std::f64::consts::FRAC_PI_2 / len.max(1) as f64;
        Fading { from, to, at: 0, len, curve, turn: [0.0, 1.0], per_frame: [angle.sin(), angle.cos()] }
    }

    fn level(&self) -> f32 {
        match self.curve {
            Fade::Linear => self.level_on::<false>(),
            Fade::EqualPower => self.level_on::<true>(),
        }
    }

    fn level_on<const EQUAL_POWER: bool>(&self) -> f32 {
        if self.len == 0 {
            return self.to;
        }
        let along = if !EQUAL_POWER {
            self.at as f32 / self.len as f32
        } else if self.to >= self.from {
            self.turn[0] as f32
        } else {
            1.0 - self.turn[1] as f32
        };
        self.from + (self.to - self.from) * along
    }

    fn step_on<const EQUAL_POWER: bool>(&mut self) -> bool {
        self.at += 1;
        if EQUAL_POWER {
            let [sin, cos] = self.per_frame;
            let [s, c] = self.turn;
            self.turn = [s * cos + c * sin, c * cos - s * sin];
        }
        let over = self.at >= self.len;
        if over {
            (self.at, self.len) = (0, 0);
        }
        over
    }
}

pub(super) fn clean(value: f32, lo: f32, hi: f32, otherwise: f32) -> f32 {
    if value.is_finite() { value.clamp(lo, hi) } else { otherwise }
}

/// A length of time in output frames at `rate`. Not a number, or below zero, is no time.
pub(super) fn frames_in(seconds: f32, rate: u32) -> u32 {
    (clean(seconds, 0.0, 3600.0, 0.0) * rate as f32).round() as u32
}

/// Mixes playing sounds into stereo samples at one sample rate. It talks to no device:
/// whoever owns it asks for samples with `render`.
pub struct Mixer {
    rate: u32,
    voices: Box<[Voice]>,
    bus: [f32; 3],
    master: f32,
    /// Sounds whose voices ended, kept so that the audio thread never frees one. Emptied
    /// by `take_retired`, on another thread.
    retired: Vec<Retired>,
    underruns: u64,
    plays: u64,
    /// For `play`, which names voices itself.
    next_id: u64,
    reverb: Reverb,
    /// How much of each bus goes into the reverb.
    bus_reverb: [f32; 3],
    /// What the voices send to the reverb, one sample per frame of the block being mixed.
    feed: Box<[f32]>,
    apart: Apart,
    /// The block of a song being mixed, the block of where a moved song was, and room for
    /// their envelopes' levels.
    sung: Box<[f32]>,
    sung_was: Box<[f32]>,
    sung_levels: Box<[[f32; 2]]>,
    /// Paused buses, and the whole mixer.
    bus_paused: [bool; 3],
    all_paused: bool,
}

/// Frames mixed in one go. A longer buffer is mixed in several goes.
const BLOCK: usize = 1024;

impl Mixer {
    /// A mixer that renders at `rate` frames a second. All its memory is taken here.
    pub fn new(rate: u32) -> Mixer {
        Mixer {
            rate: rate.max(1),
            voices: (0..MAX_VOICES).map(|_| Voice::free()).collect(),
            bus: [1.0; 3],
            master: 1.0,
            retired: Vec::with_capacity(MAX_VOICES * 2),
            underruns: 0,
            plays: 0,
            next_id: 1 << 62,
            reverb: Reverb::new(rate.max(1)),
            // The effects are in the room; music and the interface are not.
            bus_reverb: [0.0, 1.0, 0.0],
            feed: vec![0.0; BLOCK].into_boxed_slice(),
            apart: Apart { out: vec![0.0; BLOCK * 2].into_boxed_slice(), feed: vec![0.0; BLOCK].into_boxed_slice(), levels: vec![[0.0; 2]; BLOCK].into_boxed_slice() },
            sung: vec![0.0; BLOCK].into_boxed_slice(),
            sung_was: vec![0.0; BLOCK].into_boxed_slice(),
            sung_levels: vec![[0.0; 2]; BLOCK].into_boxed_slice(),
            bus_paused: [false; 3],
            all_paused: false,
        }
    }

    /// Is the reverb working: is it on, and is a sound or its tail in it?
    pub fn reverb_running(&self) -> bool {
        self.reverb.on() && self.reverb.running()
    }

    /// Frames per second of what `render` writes.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// How many voices are sounding, fading ones included.
    pub fn active(&self) -> usize {
        self.voices.iter().filter(|v| v.source.is_some()).count()
    }

    /// Is this voice still sounding? A paused voice is: it holds its place.
    pub fn is_playing(&self, id: VoiceId) -> bool {
        self.voices.iter().any(|v| v.source.is_some() && v.id == id.0)
    }

    /// Where in its sound this voice will read next, in frames of the sound, or `None` if it
    /// has ended. It stands still while the voice is paused and silent. A tone has no
    /// frames, so its voice is always at 0.
    pub fn position(&self, id: VoiceId) -> Option<f64> {
        self.voices.iter().find(|v| v.source.is_some() && v.id == id.0).map(|v| v.pos)
    }

    /// How many output frames streamed voices have spent silent because their rings had
    /// run dry, since this mixer was made. A voice that runs dry keeps its place and goes
    /// on from it when frames come.
    pub fn underruns(&self) -> u64 {
        self.underruns
    }

    /// Is this voice paused, by itself, its bus or the whole mixer?
    pub fn is_paused(&self, id: VoiceId) -> bool {
        self.voices.iter().any(|v| v.source.is_some() && v.id == id.0 && v.held(self.bus_paused, self.all_paused))
    }

    /// Starts a decoded sound and returns its handle. For a mixer used directly; through a
    /// queue, send `Command::play(id, play)` or `feeder.play(id, play)`. A streamed sound
    /// passed here has no feeder, so no voice starts and the sound is handed back as ended.
    pub fn play(&mut self, play: Play) -> VoiceId {
        self.next_id += 1;
        let id = VoiceId(self.next_id);
        match Command::play(id, play) {
            Ok(command) => self.apply(command),
            Err(play) => Self::hand_back(&mut self.retired, Retired::unstarted(id, play.sound)),
        }
        id
    }

    fn voice(&mut self, id: VoiceId) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.source.is_some() && v.id == id.0)
    }

    /// Lets go of a voice's sound without freeing it here.
    fn retire(retired: &mut Vec<Retired>, voice: &mut Voice) {
        let Some(source) = voice.source.take() else { return };
        Self::hand_back(retired, Retired::played(VoiceId(voice.id), source));
    }

    fn hand_back(retired: &mut Vec<Retired>, ended: Retired) {
        if retired.len() < retired.capacity() {
            retired.push(ended);
        }
        // With the list full the sound is dropped here after all. That takes `MAX_VOICES * 2`
        // sounds ending between two calls of `take_retired`, and the game holds the sound too.
    }

    /// The sounds of voices that ended since the last call. The audio thread hands them
    /// over like this, and the caller drops them, so that memory is never freed while mixing.
    pub fn take_retired(&mut self) -> impl Iterator<Item = Sound> + '_ {
        self.retired.drain(..).map(Retired::into_sound)
    }

    /// One ended voice, if any are waiting: `take_retired` one at a time, for a caller
    /// that may have to stop half way.
    pub fn pop_retired(&mut self) -> Option<(VoiceId, Sound)> {
        self.pop_ended().map(|ended| (ended.id, ended.into_sound()))
    }

    pub(super) fn pop_ended(&mut self) -> Option<Retired> {
        self.retired.pop()
    }

    fn frames_of(&self, seconds: f32) -> u32 {
        frames_in(seconds, self.rate)
    }

    /// How far a one-pole low-pass filter moves towards each new sample for a cutoff in
    /// hertz. 1 is no filter: for 20,000 hertz and above, for half the mixer's rate and
    /// above, and for what is not a number.
    fn lowpass_of(&self, cutoff: f32) -> f32 {
        if cutoff < 20_000.0 && cutoff < self.rate as f32 * 0.5 {
            1.0 - (-std::f32::consts::TAU * cutoff.max(20.0) / self.rate as f32).exp()
        } else {
            1.0
        }
    }

    /// How far a voice moves through its sound per output frame. A song keeps its own
    /// speed: it moves one frame a frame, whatever the pitch.
    fn step_of(source: &VoiceSource, pitch: f32, rate: u32) -> f64 {
        match source {
            VoiceSource::Song(_) => 1.0,
            _ => pitch as f64 * source.rate() as f64 / rate as f64,
        }
    }

    fn start(&mut self, id: VoiceId, play: ReadyPlay) {
        if let VoiceSource::Song(score) = &play.source
            && score.rate() != self.rate
        {
            return Self::hand_back(&mut self.retired, Retired::played(id, play.source));
        }
        self.plays += 1;
        // A free voice, or else the oldest: one that does not loop, if there is one.
        let slot = self.voices.iter().position(|v| v.source.is_none()).unwrap_or_else(|| {
            let oldest = |looped: bool| self.voices.iter().enumerate().filter(|(_, v)| v.looped == looped).min_by_key(|(_, v)| v.started).map(|(i, _)| i);
            oldest(false).or_else(|| oldest(true)).unwrap_or(0)
        });
        let pitch = clean(play.pitch, 0.01, 16.0, 1.0);
        let step = Self::step_of(&play.source, pitch, self.rate);
        let fade_len = self.frames_of(play.fade_in);
        let lowpass = self.lowpass_of(play.lowpass);
        let span = play.span;
        let gate = play.gated.map(|(envelope, hold)| Gate::open(envelope.shape(self.rate), hold.map(|seconds| self.frames_of(seconds))));
        let voice = &mut self.voices[slot];
        Self::retire(&mut self.retired, voice);
        *voice = Voice {
            id: id.0,
            pos: 0.0,
            step,
            pitch,
            volume: clean(play.volume, 0.0, 16.0, 1.0),
            pan: clean(play.pan, -1.0, 1.0, 0.0),
            looped: span.looped,
            loop_start: span.start,
            loop_end: span.end,
            bus: play.bus,
            reverb: clean(play.reverb, -1.0, 1.0, 0.0),
            send: 0.0,
            fade: Fading::new(0.0, 1.0, fade_len, play.fade_curve),
            filtered: lowpass < 1.0,
            lowpass,
            low: [f32::NAN; 2],
            gain: [0.0; 2],
            stopping: false,
            paused: false,
            started: self.plays,
            phase: Phase::START,
            gate,
            crossing: None,
            source: Some(play.source),
        };
        // A sound starts at its full volume, or at silence if it fades in: only
        // changes are smoothed. On a paused bus it starts silent and waits.
        voice.send = Self::send_of(voice, &self.bus_reverb);
        let level = voice.level();
        let held = self.bus_paused[voice.bus as usize] || self.all_paused;
        voice.gain = if held { [0.0; 2] } else { Self::target(voice, &self.bus, self.master).map(|gain| gain * level) };
    }

    /// Does what a command asks. A command for a voice that has ended does nothing.
    pub fn apply(&mut self, command: Command) {
        match command {
            Command::Play { id, play } => self.start(id, play),
            Command::FadeOut { id, seconds, curve } => {
                let len = self.frames_of(seconds);
                if let Some(v) = self.voice(id) {
                    if len == 0 {
                        v.stopping = true;
                    } else {
                        v.fade = Fading::new(v.level(), 0.0, len, curve);
                    }
                }
            }
            Command::Stop { id } => {
                let (bus_paused, all_paused) = (self.bus_paused, self.all_paused);
                if let Some(v) = self.voice(id) {
                    v.let_go(bus_paused, all_paused);
                }
            }
            Command::SetVolume { id, volume } => {
                if let Some(v) = self.voice(id) {
                    v.volume = clean(volume, 0.0, 16.0, v.volume);
                }
            }
            Command::SetPan { id, pan } => {
                if let Some(v) = self.voice(id) {
                    v.pan = clean(pan, -1.0, 1.0, v.pan);
                }
            }
            Command::SetPitch { id, pitch } => {
                let rate = self.rate;
                if let Some(v) = self.voice(id) {
                    v.pitch = clean(pitch, 0.01, 16.0, v.pitch);
                    v.step = v.source.as_ref().map_or(1.0, |source| Self::step_of(source, v.pitch, rate));
                }
            }
            Command::SetLowpass { id, cutoff } => {
                let lowpass = self.lowpass_of(cutoff);
                if let Some(v) = self.voice(id) {
                    v.lowpass = lowpass;
                    // A voice that was never muffled stays as it is when told to be clear.
                    v.filtered |= lowpass < 1.0;
                }
            }
            Command::SetReverbSend { id, send } => {
                if let Some(v) = self.voice(id) {
                    v.reverb = clean(send, -1.0, 1.0, v.reverb);
                }
            }
            Command::BusVolume { bus, volume } => self.bus[bus as usize] = clean(volume, 0.0, 16.0, self.bus[bus as usize]),
            Command::MasterVolume { volume } => self.master = clean(volume, 0.0, 16.0, self.master),
            Command::Reverb { amount, seconds } => self.reverb.set(amount, seconds),
            Command::BusReverb { bus, send } => self.bus_reverb[bus as usize] = clean(send, 0.0, 1.0, self.bus_reverb[bus as usize]),
            Command::StopBus { bus } => {
                let (bus_paused, all_paused) = (self.bus_paused, self.all_paused);
                self.voices.iter_mut().filter(|v| v.bus == bus).for_each(|v| v.let_go(bus_paused, all_paused));
            }
            Command::StopAll => {
                let (bus_paused, all_paused) = (self.bus_paused, self.all_paused);
                self.voices.iter_mut().for_each(|v| v.let_go(bus_paused, all_paused));
            }
            Command::Pause { id, on } => {
                if let Some(v) = self.voice(id) {
                    v.paused = on;
                }
            }
            Command::PauseBus { bus, on } => self.bus_paused[bus as usize] = on,
            Command::PauseAll { on } => self.all_paused = on,
            Command::Seek { id, frame } => {
                let rate = self.rate;
                if let Some(v) = self.voice(id)
                    && let Some(VoiceSource::Song(score)) = v.source.as_ref()
                {
                    match score.wrap(frame) {
                        Some(frame) => {
                            let heard = v.gain != [0.0; 2];
                            v.crossing = heard.then(|| Crossing { from: v.pos as u64, done: 0, frames: (rate as f32 * 0.005) as usize });
                            v.pos = frame as f64;
                        }
                        None => v.stopping = true,
                    }
                }
            }
        }
    }

    fn send_of(voice: &Voice, bus_reverb: &[f32; 3]) -> f32 {
        (bus_reverb[voice.bus as usize] + voice.reverb).clamp(0.0, 1.0) * 0.5
    }

    /// The gain a voice is heading for on each side: its volume, its bus and the master,
    /// with the far side turned down by the pan.
    fn target(voice: &Voice, bus: &[f32; 3], master: f32) -> [f32; 2] {
        if voice.stopping {
            return [0.0; 2];
        }
        let gain = voice.volume * bus[voice.bus as usize] * master;
        [gain * (1.0 - voice.pan).min(1.0), gain * (1.0 + voice.pan).min(1.0)]
    }

    /// Writes the next `out.len() / 2` frames, left and right in turn, replacing what
    /// `out` held. Sounds are added together and the sum kept between -1 and 1.
    pub fn render(&mut self, out: &mut [f32]) {
        for block in out.chunks_mut(BLOCK * 2) {
            self.render_block(block);
        }
    }

    fn render_block(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        // The most a gain may change from one frame to the next.
        let ramp = 1.0 / (self.rate as f32 * RAMP_SECONDS);
        let (rate, bus, master, bus_paused, all_paused) = (self.rate, self.bus, self.master, self.bus_paused, self.all_paused);
        // With the reverb off nothing is sent to it and nothing is worked out for it.
        let reverb = self.reverb.on();
        let feed = &mut self.feed[..out.len() / 2];
        if reverb {
            feed.fill(0.0);
        }
        let apart = &mut self.apart;
        let mut sung = Scratch { out: &mut self.sung, was: &mut self.sung_was, levels: &mut self.sung_levels };
        let mut block = Block { out: &mut *out, feed: &mut *feed, ramp, underruns: &mut self.underruns, mixed: 0 };
        for voice in self.voices.iter_mut() {
            if voice.source.is_none() {
                continue;
            }
            let held = voice.held(bus_paused, all_paused);
            if held && voice.gain == [0.0; 2] {
                // Paused and faded out: it holds its place, its fades and its filter as they
                // are, and costs nothing. One stopped meanwhile is done.
                if voice.stopping {
                    Self::retire(&mut self.retired, voice);
                }
                continue;
            }
            let target = if held { [0.0; 2] } else { Self::target(voice, &bus, master) };
            let send = Self::send_of(voice, &self.bus_reverb);
            // With the reverb off the send is where it is going at once, so that turning
            // the reverb on does not start from a stale one.
            let heard = if !reverb {
                voice.send = send;
                Heard { target, send: 0.0, ramp_send: false, held }
            } else {
                Heard { target, send, ramp_send: voice.send != send, held }
            };
            let Some(mut source) = voice.source.take() else { continue };
            let ended = match voice.gate.take() {
                None => voice.mix_from(&mut source, rate, &mut sung, &mut block, heard),
                Some(mut gate) => {
                    let ended = voice.mix_under(&mut gate, apart, &mut source, rate, &mut sung, &mut block, heard);
                    voice.gate = Some(gate);
                    ended
                }
            };
            voice.source = Some(source);
            if ended {
                Self::retire(&mut self.retired, voice);
            }
        }
        self.reverb.process(feed, out, ramp);
        for sample in out.iter_mut() {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }
}

pub(super) trait Frames {
    fn pair(&mut self, at: usize, next: usize) -> Option<[[f32; 2]; 2]>;
    fn looped(&mut self, loop_frames: usize);
    fn stopped_at(&mut self, at: usize);
}

struct InMemory<'a> {
    samples: &'a [f32],
    channels: usize,
}

impl Frames for InMemory<'_> {
    #[inline(always)]
    fn pair(&mut self, at: usize, next: usize) -> Option<[[f32; 2]; 2]> {
        let (samples, a, b) = (self.samples, at * self.channels, next * self.channels);
        Some(if self.channels == 2 { [[samples[a], samples[a + 1]], [samples[b], samples[b + 1]]] } else { [[samples[a]; 2], [samples[b]; 2]] })
    }

    #[inline(always)]
    fn looped(&mut self, _loop_frames: usize) {}

    #[inline(always)]
    fn stopped_at(&mut self, _at: usize) {}
}

struct Block<'a> {
    out: &'a mut [f32],
    feed: &'a mut [f32],
    ramp: f32,
    underruns: &'a mut u64,
    /// How many frames of the block the voice mixed last went through: all of them,
    /// unless it ended or came to rest in a pause.
    mixed: usize,
}

/// Where a voice with an envelope is mixed by itself, a block at a time: its samples,
/// what it sends to the reverb, and the envelope's level on each frame, once for each side.
struct Apart {
    out: Box<[f32]>,
    feed: Box<[f32]>,
    levels: Box<[[f32; 2]]>,
}

/// Where a song's block is rendered before the voice mixes it, with room for where a
/// moved song was.
struct Scratch<'a> {
    out: &'a mut [f32],
    was: &'a mut [f32],
    levels: &'a mut [[f32; 2]],
}

#[derive(Copy, Clone)]
struct Heard {
    target: [f32; 2],
    send: f32,
    ramp_send: bool,
    held: bool,
}

/// How a voice's send goes through a block: `Fixed` at the value it has, or `Ramping` to a
/// new one. A type and not a flag, because a flag left the loop of a fixed send two
/// instructions a frame longer for a branch it never takes.
trait Sending {
    /// The send for the next frame. `at` is the voice's send as it is now.
    fn next(at: &mut f32, send: f32, ramp: f32) -> f32;
}

struct Fixed;
struct Ramping;

impl Sending for Fixed {
    #[inline(always)]
    fn next(_at: &mut f32, send: f32, _ramp: f32) -> f32 {
        send
    }
}

impl Sending for Ramping {
    #[inline(always)]
    fn next(at: &mut f32, send: f32, ramp: f32) -> f32 {
        *at += (send - *at).clamp(-ramp * 0.5, ramp * 0.5);
        *at
    }
}

impl Voice {
    /// Mixes the block from whatever the voice's sound is made of.
    #[inline(always)]
    fn mix_from(&mut self, source: &mut VoiceSource, rate: u32, sung: &mut Scratch<'_>, block: &mut Block<'_>, heard: Heard) -> bool {
        match source {
            VoiceSource::Decoded(decoded) => self.mix_along(&mut InMemory { samples: &decoded.samples, channels: decoded.channels }, block, heard),
            VoiceSource::Streamed { stream, .. } => stream.block(self.pos as usize, |ring| self.mix_along(ring, block, heard)) || stream.orphaned(),
            VoiceSource::Chip(tone) => {
                let mut osc = Osc::new(tone, self.pitch, rate, self.phase);
                let ended = self.mix_along(&mut osc, block, heard);
                self.phase = osc.phase();
                ended
            }
            VoiceSource::Song(score) => {
                let frames = block.feed.len();
                let out = &mut sung.out[..frames];
                score.render(self.pos as u64, out, &mut sung.levels[..frames]);
                let crossing = self.crossing.map(|crossing| {
                    let fading = (crossing.frames - crossing.done).min(frames);
                    let was = &mut sung.was[..fading];
                    score.render(crossing.from + crossing.done as u64, was, &mut sung.levels[..fading]);
                    for (i, (out, was)) in out.iter_mut().zip(was.iter()).enumerate() {
                        let weight = (crossing.done + i + 1) as f32 / crossing.frames as f32;
                        *out = was + (*out - was) * weight;
                    }
                    crossing
                });
                let ended = self.mix_along(&mut Sung { samples: out, next: 0 }, block, heard);
                self.crossing = crossing
                    .map(|crossing| Crossing { done: crossing.done + block.mixed, ..crossing })
                    .filter(|crossing| crossing.done < crossing.frames);
                ended
            }
        }
    }

    /// Mixes the block by itself, at the voice's gain and through its filter, and adds it
    /// to the others at the levels of `gate`, which goes on by the frames mixed.
    #[allow(clippy::too_many_arguments)]
    fn mix_under(&mut self, gate: &mut Gate, apart: &mut Apart, source: &mut VoiceSource, rate: u32, sung: &mut Scratch<'_>, block: &mut Block<'_>, heard: Heard) -> bool {
        let frames = block.feed.len();
        apart.out[..frames * 2].fill(0.0);
        if heard.send != 0.0 || heard.ramp_send {
            apart.feed[..frames].fill(0.0);
        }
        let mut alone = Block { out: &mut apart.out[..frames * 2], feed: &mut apart.feed[..frames], ramp: block.ramp, underruns: &mut *block.underruns, mixed: 0 };
        let ended = self.mix_from(source, rate, sung, &mut alone, heard);
        let mixed = alone.mixed;
        let levels = gate.levels(&mut apart.levels[..mixed]);
        for ((frame, alone), level) in block.out.as_chunks_mut::<2>().0.iter_mut().zip(apart.out.as_chunks::<2>().0).zip(levels) {
            frame[0] += alone[0] * level[0];
            frame[1] += alone[1] * level[1];
        }
        if heard.send != 0.0 || heard.ramp_send {
            for ((feed, alone), level) in block.feed.iter_mut().zip(apart.feed.iter()).zip(levels) {
                *feed += alone * level[0];
            }
        }
        gate.advance(mixed);
        ended || gate.over()
    }

    /// Mixes the block along the voice's fade curve, with a send that is fixed or one that
    /// ramps, both chosen once here and not per frame.
    #[inline(always)]
    fn mix_along<F: Frames>(&mut self, frames: &mut F, block: &mut Block<'_>, heard: Heard) -> bool {
        match (self.fade.curve, heard.ramp_send) {
            (Fade::Linear, false) => self.mix::<false, Fixed, F>(frames, block, heard),
            (Fade::Linear, true) => self.mix::<false, Ramping, F>(frames, block, heard),
            (Fade::EqualPower, false) => self.mix::<true, Fixed, F>(frames, block, heard),
            (Fade::EqualPower, true) => self.mix::<true, Ramping, F>(frames, block, heard),
        }
    }

    /// Kept out of `render_block` so that each curve's loop gets registers of its own:
    /// inlined there, the two copies made a linear fade cost 4 to 7% more instructions than
    /// a loop with no curve to choose.
    #[inline(never)]
    fn mix<const EQUAL_POWER: bool, S: Sending, F: Frames>(&mut self, frames: &mut F, block: &mut Block<'_>, heard: Heard) -> bool {
        let Heard { target, send, held, .. } = heard;
        let ramp = block.ramp;
        let (start, end) = (self.loop_start, self.loop_end);
        let (mut ended, mut dry, mut mixed) = (end == 0, 0, 0);
        for (frame, feed) in block.out.as_chunks_mut::<2>().0.iter_mut().zip(block.feed.iter_mut()) {
            if ended {
                break;
            }
            mixed += 1;
            // A fade moves the target itself, one step per frame.
            let mut target = target;
            if self.fade.len != 0 {
                let level = self.fade.level_on::<EQUAL_POWER>();
                target = [target[0] * level, target[1] * level];
                if self.fade.step_on::<EQUAL_POWER>() {
                    // The fade is over. One that went down to nothing ends the voice.
                    self.stopping |= self.fade.to == 0.0;
                }
            } else if self.fade.to != 1.0 {
                target = [target[0] * self.fade.to, target[1] * self.fade.to];
            }
            for (gain, target) in self.gain.iter_mut().zip(target) {
                *gain += (target - *gain).clamp(-ramp, ramp);
            }
            // The sample at `pos`: between two frames, a blend of both. After the last
            // frame comes the start of the loop when looping, and the last once more when not.
            let at = self.pos as usize;
            let mix = (self.pos - at as f64) as f32;
            let next = if at + 1 < end { at + 1 } else if self.looped { start } else { at };
            if let Some([a, b]) = frames.pair(at, next) {
                let (mut left, mut right) = (a[0] + (b[0] - a[0]) * mix, a[1] + (b[1] - a[1]) * mix);
                if self.filtered {
                    // The filter starts from the first sample it is given, not from silence.
                    if self.low[0].is_nan() {
                        self.low = [left, right];
                    }
                    self.low[0] += self.lowpass * (left - self.low[0]);
                    self.low[1] += self.lowpass * (right - self.low[1]);
                    (left, right) = (self.low[0], self.low[1]);
                }
                let (left, right) = (left * self.gain[0], right * self.gain[1]);
                frame[0] += left;
                frame[1] += right;
                let send = S::next(&mut self.send, send, ramp);
                if send != 0.0 {
                    // The reverb hears the voice as the listener does, both sides as one.
                    *feed += (left + right) * send;
                }

                self.pos += self.step;
                if self.pos >= end as f64 {
                    if self.looped {
                        self.pos = start as f64 + (self.pos - end as f64) % (end - start) as f64;
                        frames.looped(end - start);
                    } else {
                        ended = true;
                    }
                }
            } else {
                dry += 1;
            }
            // A stopped voice is done once it has faded to nothing; a paused one stops
            // here and holds its place until it goes on.
            ended |= self.stopping && self.gain == [0.0; 2];
            if held && self.gain == [0.0; 2] && !ended {
                break;
            }
        }
        frames.stopped_at(self.pos as usize);
        *block.underruns += dry;
        block.mixed = mixed;
        ended
    }
}
