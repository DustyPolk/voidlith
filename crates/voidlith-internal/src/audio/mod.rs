//! Sound (SPEC.md section 16.2): sounds and the mixer that plays them.
//!
//! - `Sound`: samples in memory, made from a WAV or Ogg Vorbis file or from numbers, or
//!   an Ogg Vorbis file that is decoded while it plays (`Sound::load_stream`), or a chip
//!   voice that is made while it plays (`Sound::tone`).
//! - `Song`: a tracker song read from a `tune 1` file, which plays as one voice
//!   (`Audio::play_song`) and keeps in time with the game's tick.
//! - `Mixer`: up to 64 voices, three buses and a master volume, rendered into a buffer of
//!   stereo samples. It needs no sound device, so tests render it offline.
//! - `Command`: what a game asks of the mixer, as a plain value. The mixer runs on the
//!   audio thread; commands are how the game thread reaches it.
//! - `Audio`: what a game calls, `ctx.audio`. It sends commands through a lock-free queue
//!   to an `AudioOutput`, which either a test renders offline or, with the `audio` feature,
//!   the sound device's thread asks for samples.
//!
//! Applying a command and rendering never allocate, free or lock.

mod chip;
mod device;
#[cfg(feature = "sim-world")]
mod material_sound;
mod mixer;
mod output;
mod reverb;
mod song;
mod spatial;
mod stream;
#[cfg(feature = "sim-weather")]
mod weather_sound;

pub use chip::{Envelope, Tone, Wave};
#[cfg(feature = "sim-world")]
pub use material_sound::{LOOPS_A_KIND, MATERIAL_VOICES, MaterialSound, MaterialSounds, Of, SplashSound};
pub use mixer::{Command, MAX_VOICES, Mixer, ReadyPlay, VoiceId};
pub use output::{Audio, AudioOutput};
pub use song::Song;
pub use spatial::{Heard, Hearing, ROOM_RAYS};
pub use stream::{Feeder, StreamEnd};
#[cfg(feature = "sim-weather")]
pub use weather_sound::{SHELTER_REACH, WIND_FULL, WeatherSounds};

/// A small, fast generator of noise from -1 to 1, shared by procedural weather and material sounds.
#[cfg(any(feature = "sim-world", feature = "sim-weather"))]
pub(self) struct Noise(pub(self) u32);

#[cfg(any(feature = "sim-world", feature = "sim-weather"))]
impl Noise {
    pub(self) fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 8_388_608.0 - 1.0
    }
}

/// `frames` samples of a loop made by `make`, which is given the noise and returns one
/// sample at a time. The last tenth is blended into the first, so that it loops without a
/// click.
#[cfg(any(feature = "sim-world", feature = "sim-weather"))]
pub(self) fn looped(frames: usize, seed: u32, mut make: impl FnMut(&mut Noise) -> f32) -> Vec<f32> {
    let blend = frames / 10;
    let mut noise = Noise(seed);
    let mut samples: Vec<f32> = (0..frames + blend).map(|_| make(&mut noise)).collect();
    for i in 0..blend {
        let k = i as f32 / blend as f32;
        samples[i] = samples[i] * k + samples[frames + i] * (1.0 - k);
    }
    samples.truncate(frames);
    samples
}

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Which volume control a voice is under.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Bus {
    Music,
    #[default]
    Effects,
    Interface,
}

/// A sound, ready to play any number of times at once: samples in memory, an Ogg Vorbis
/// file that is decoded while it plays, or a tone that is made while it plays. Cloning one
/// is cheap; what it holds is shared.
#[derive(Clone, Debug)]
pub struct Sound {
    pub(crate) inner: SoundInner,
}

#[derive(Clone)]
pub(crate) enum SoundInner {
    Decoded(Arc<DecodedSound>),
    #[cfg_attr(not(feature = "ogg"), allow(dead_code))]
    Streamed(Arc<StreamedSound>),
    Chip(Tone),
    /// A tracker song, rendered by the mixer from its table.
    Song(Arc<song::Score>),
}

#[derive(Debug)]
pub(crate) struct DecodedSound {
    /// Frames per second.
    pub rate: u32,
    /// 1 or 2.
    pub channels: usize,
    pub frames: usize,
    /// Interleaved when stereo. From -1 to 1.
    pub samples: Box<[f32]>,
}

pub(crate) struct StreamedSound {
    /// Frames per second.
    pub rate: u32,
    /// 1 or 2.
    pub channels: usize,
    pub frames: usize,
    pub track: Arc<stream::Track>,
    #[cfg_attr(not(feature = "ogg"), allow(dead_code))]
    pub damage_reported: AtomicBool,
}

impl std::fmt::Debug for StreamedSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamedSound")
            .field("rate", &self.rate)
            .field("channels", &self.channels)
            .field("frames", &self.frames)
            .field("bytes", &self.track.bytes())
            .finish()
    }
}

impl std::fmt::Debug for SoundInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SoundInner::Decoded(d) => write!(f, "Decoded({} samples, {} Hz, {} ch)", d.samples.len(), d.rate, d.channels),
            SoundInner::Streamed(s) => write!(f, "Streamed({} bytes, {} Hz, {} ch)", s.track.bytes(), s.rate, s.channels),
            SoundInner::Chip(tone) => write!(f, "Chip({tone:?})"),
            SoundInner::Song(score) => write!(f, "Song({} frames)", score.span().1),
        }
    }
}

impl Sound {
    /// A sound from samples between -1 and 1: `rate` frames a second, `channels` 1 (mono)
    /// or 2 (stereo, left and right in turn). Any other channel count is an error, as is a
    /// rate of zero.
    pub fn from_samples(rate: u32, channels: usize, samples: Vec<f32>) -> Result<Sound, String> {
        if rate == 0 {
            return Err("a sound needs a sample rate above zero".into());
        }
        if channels != 1 && channels != 2 {
            return Err(format!("a sound is mono or stereo, not {channels} channels"));
        }
        if !samples.len().is_multiple_of(channels) {
            return Err("a stereo sound needs an even number of samples".into());
        }
        let frames = samples.len() / channels;
        Ok(Sound { inner: SoundInner::Decoded(Arc::new(DecodedSound { rate, channels, frames, samples: samples.into_boxed_slice() })) })
    }

    /// A chip voice as a sound: `Sound::tone(Tone::pulse(0.25))`. It plays like any other
    /// sound and holds no samples. It has no length of its own, so it reports no frames, a
    /// rate of 0 and 0 seconds: it sounds for as long as its note is held (`Play::hold`),
    /// or until it is stopped when looped.
    pub fn tone(tone: Tone) -> Sound {
        Sound { inner: SoundInner::Chip(tone.cleaned()) }
    }

    /// A sound from the bytes of a WAV file: 8, 16, 24 or 32-bit whole numbers or 32-bit
    /// floats, uncompressed. Of more than two channels the first two are kept.
    pub fn from_wav(bytes: &[u8]) -> Result<Sound, String> {
        let (rate, channels, samples) = voidlith_sound::wav::decode(bytes)?;
        Sound::from_samples(rate, channels, samples)
    }

    /// Loads a WAV file.
    pub fn load_wav(path: impl AsRef<Path>) -> Result<Sound, String> {
        Sound::load_with(path.as_ref(), Sound::from_wav)
    }

    /// A sound from the bytes of an Ogg Vorbis file, decoded whole, here and now. Of more
    /// than two channels the first two are kept. Without the `ogg` feature this is an
    /// error that says so.
    pub fn from_ogg(bytes: &[u8]) -> Result<Sound, String> {
        #[cfg(feature = "ogg")]
        {
            let (rate, channels, samples) = voidlith_sound::ogg::decode(bytes)?;
            Sound::from_samples(rate, channels, samples)
        }
        #[cfg(not(feature = "ogg"))]
        {
            let _ = bytes;
            Err("Ogg Vorbis files cannot be read: the engine was built without its `ogg` feature".into())
        }
    }

    /// Loads an Ogg Vorbis file.
    pub fn load_ogg(path: impl AsRef<Path>) -> Result<Sound, String> {
        Sound::load_with(path.as_ref(), Sound::from_ogg)
    }

    /// A sound from the bytes of an Ogg Vorbis file that is decoded while it plays, for
    /// music and other long sounds. It holds the file's packets and the decoder's tables,
    /// not its samples, and it plays exactly the samples `from_ogg` gives. Reading a
    /// file of three minutes takes a few milliseconds, since next to nothing is decoded.
    ///
    /// A file that `from_ogg` refuses for its start, for a page that is cut short or
    /// damaged, or for being chained is refused here in the same words. A build without
    /// the `ogg` feature cannot stream, and there this is `from_ogg`.
    pub fn stream_ogg(bytes: &[u8]) -> Result<Sound, String> {
        stream::load(bytes)
    }

    /// Loads an Ogg Vorbis file to be decoded while it plays.
    pub fn load_stream(path: impl AsRef<Path>) -> Result<Sound, String> {
        Sound::load_with(path.as_ref(), Sound::stream_ogg)
    }

    /// A sound from the bytes of a WAV or an Ogg Vorbis file. Which it is is read from the
    /// first four bytes, not from a file name.
    pub fn from_bytes(bytes: &[u8]) -> Result<Sound, String> {
        let (rate, channels, samples) = voidlith_sound::decode(bytes)?;
        Sound::from_samples(rate, channels, samples)
    }

    /// Loads a WAV or an Ogg Vorbis file.
    pub fn load(path: impl AsRef<Path>) -> Result<Sound, String> {
        Sound::load_with(path.as_ref(), Sound::from_bytes)
    }

    /// Reads a file and decodes it; an error names the file.
    fn load_with(path: &Path, decode: fn(&[u8]) -> Result<Sound, String>) -> Result<Sound, String> {
        let bytes = voidlith_sim::files::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        decode(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Frames per second. 0 for a tone.
    pub fn rate(&self) -> u32 {
        match &self.inner {
            SoundInner::Decoded(d) => d.rate,
            SoundInner::Streamed(s) => s.rate,
            SoundInner::Chip(_) => 0,
            SoundInner::Song(score) => score.rate(),
        }
    }

    /// 1 for mono, 2 for stereo.
    pub fn channels(&self) -> usize {
        match &self.inner {
            SoundInner::Decoded(d) => d.channels,
            SoundInner::Streamed(s) => s.channels,
            SoundInner::Chip(_) | SoundInner::Song(_) => 1,
        }
    }

    /// How many frames long: samples per channel. 0 for a tone.
    pub fn frames(&self) -> usize {
        match &self.inner {
            SoundInner::Decoded(d) => d.frames,
            SoundInner::Streamed(s) => s.frames,
            SoundInner::Chip(_) => 0,
            SoundInner::Song(score) => score.frames(),
        }
    }

    /// Is this sound decoded while it plays (`stream_ogg`, `load_stream`)?
    pub fn streamed(&self) -> bool {
        matches!(self.inner, SoundInner::Streamed(_))
    }

    /// The bytes this sound holds: its samples, or a streamed sound's packets and their
    /// index. A streamed sound that is playing holds a ring of half a second of samples
    /// on top, for each voice that plays it. A tone holds none.
    pub fn memory(&self) -> usize {
        match &self.inner {
            SoundInner::Decoded(d) => std::mem::size_of_val(&*d.samples),
            SoundInner::Streamed(s) => s.track.bytes(),
            SoundInner::Chip(_) => 0,
            SoundInner::Song(score) => score.memory(),
        }
    }

    /// Length in seconds at normal pitch. 0 for a tone.
    pub fn seconds(&self) -> f32 {
        match &self.inner {
            SoundInner::Chip(_) => 0.0,
            _ => self.frames() as f32 / self.rate() as f32,
        }
    }
}

/// The shape of a fade. `Linear` moves the level in a straight line, so two copies of one
/// sound in step fading across each other stay level. `EqualPower` rises as the sine of a
/// quarter turn and falls as its cosine, so two different pieces keep the same loudness
/// all the way through: their powers add up to 1, where a linear cross-fade dips 3 dB.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Fade {
    #[default]
    Linear,
    EqualPower,
}

/// How to play a sound: `Play::new(&sound).volume(0.5).pan(-1.0)`. All of it can be left
/// out: full volume, in the middle, at its own pitch, once, on the effects bus.
#[derive(Clone, Debug)]
pub struct Play {
    pub sound: Sound,
    /// 1 is the sound as recorded. Not below 0.
    pub volume: f32,
    /// -1 is left only, 0 both sides alike, 1 right only.
    pub pan: f32,
    /// 1 is the sound's own speed and pitch, 2 an octave up and half as long.
    pub pitch: f32,
    /// Start again when the end is reached, until stopped.
    pub looped: bool,
    /// The part that repeats while looping, in frames of the sound: on reaching `loop_end`
    /// the voice goes back to `loop_start`. What lies before `loop_start` is played once,
    /// as an introduction. An end past the sound's last frame means its last frame.
    pub loop_start: usize,
    pub loop_end: usize,
    /// Seconds over which the sound rises from silence to its volume. 0 starts it at full volume.
    pub fade_in: f32,
    /// The shape of that rise.
    pub fade_curve: Fade,
    /// A low-pass filter: what lies above this many hertz is turned down, as a wall does
    /// to a sound behind it. Infinity, or 20,000 and above, is no filter.
    pub lowpass: f32,
    /// How much more of the sound goes into the reverb than its bus sends, from -1 to 1.
    /// Below 0 it takes from the bus's send, so the sound is drier than the rest of its bus.
    pub reverb: f32,
    pub bus: Bus,
    /// How the voice's loudness moves over its note. With one, a stop lets the note go
    /// over the envelope's release. `None`: a recorded sound has no envelope, and a tone
    /// has `Envelope::default()`.
    pub envelope: Option<Envelope>,
    /// Seconds the note stays at its envelope's sustain level before it is let go by
    /// itself. `None`: a recorded sound plays to its end, a looped voice until it is
    /// stopped, and an unlooped tone for a quarter of a second.
    pub hold: Option<f32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
    pub looped: bool,
}

impl Play {
    pub(crate) fn span(&self) -> Span {
        match &self.sound.inner {
            SoundInner::Chip(_) => return Span { start: 0, end: usize::MAX, looped: self.looped },
            SoundInner::Song(score) => {
                let (start, end, looped) = score.span();
                return Span { start, end, looped };
            }
            _ => {}
        }
        let frames = self.sound.frames();
        match (self.loop_start, self.loop_end.min(frames)) {
            (start, end) if self.looped && start < end => Span { start, end, looped: true },
            _ => Span { start: 0, end: frames, looped: self.looped },
        }
    }

    /// The envelope the voice plays under and its hold in seconds, for a voice that has
    /// an envelope: a tone, and any sound played with `envelope` or `hold`.
    pub(crate) fn gated(&self) -> Option<(Envelope, Option<f32>)> {
        let tone = matches!(self.sound.inner, SoundInner::Chip(_));
        if !tone && self.envelope.is_none() && self.hold.is_none() {
            return None;
        }
        let hold = self.hold.or((tone && !self.looped).then_some(chip::NOTE_SECONDS));
        Some((self.envelope.unwrap_or_default(), hold))
    }

    pub fn new(sound: &Sound) -> Play {
        Play {
            sound: sound.clone(),
            volume: 1.0,
            pan: 0.0,
            pitch: 1.0,
            looped: false,
            loop_start: 0,
            loop_end: usize::MAX,
            fade_in: 0.0,
            fade_curve: Fade::Linear,
            lowpass: f32::INFINITY,
            reverb: 0.0,
            bus: Bus::Effects,
            envelope: None,
            hold: None,
        }
    }
    pub fn volume(mut self, volume: f32) -> Play {
        self.volume = volume;
        self
    }
    pub fn pan(mut self, pan: f32) -> Play {
        self.pan = pan;
        self
    }
    pub fn pitch(mut self, pitch: f32) -> Play {
        self.pitch = pitch;
        self
    }
    /// Plays the sound `note - 60` semitones above its own pitch, so that a tone made at
    /// middle C, or a recording of middle C, is heard at `note`: 72 is an octave up, at
    /// twice the speed. It sets the pitch, so the later of `note` and `pitch` counts.
    pub fn note(self, note: f32) -> Play {
        self.pitch(chip::octaves(note - 60.0))
    }
    pub fn looped(mut self, looped: bool) -> Play {
        self.looped = looped;
        self
    }
    /// Loops, going back to frame `start` each time the end of the sound is reached. The
    /// frames before `start` are an introduction that is played once.
    pub fn loop_from(self, start: usize) -> Play {
        self.loop_between(start, usize::MAX)
    }
    /// Loops the frames from `start` up to, and not including, `end`. What comes before
    /// `start` is played once; what comes after `end` is never played. Positions are in
    /// frames of the sound: seconds times its sample rate, or what an audio editor calls
    /// samples.
    pub fn loop_between(mut self, start: usize, end: usize) -> Play {
        (self.looped, self.loop_start, self.loop_end) = (true, start, end);
        self
    }
    /// Starts silent and rises to the volume over `seconds`.
    pub fn fade_in(mut self, seconds: f32) -> Play {
        self.fade_in = seconds;
        self
    }
    /// The shape of the fade in: `Fade::EqualPower` for a cross-fade between unlike pieces.
    pub fn fade_curve(mut self, curve: Fade) -> Play {
        self.fade_curve = curve;
        self
    }
    /// Muffles the sound: turns down what lies above `hertz`.
    pub fn lowpass(mut self, hertz: f32) -> Play {
        self.lowpass = hertz;
        self
    }
    /// Sends more of the sound to the reverb than its bus does, up to 1, or less with a
    /// negative number, down to -1. The sound's send is added to its bus's and the sum
    /// is kept from 0 to 1.
    pub fn reverb(mut self, send: f32) -> Play {
        self.reverb = send;
        self
    }
    pub fn bus(mut self, bus: Bus) -> Play {
        self.bus = bus;
        self
    }
    /// Shapes the voice's loudness over its note. On a recorded sound this is the sample
    /// channel of a tracker.
    pub fn envelope(mut self, envelope: Envelope) -> Play {
        self.envelope = Some(envelope);
        self
    }
    /// Lets the note go by itself once it has been at its sustain level for `seconds`,
    /// looped or not.
    pub fn hold(mut self, seconds: f32) -> Play {
        self.hold = Some(seconds);
        self
    }
}
