//! Tracker songs (SPEC.md section 16.2): patterns of notes on the chip voices, read from a
//! `tune 1` text file and played as one voice of the mixer.
//!
//! A song is worked out once, when it is read, into a table: for each row and each
//! channel, what the channel is doing at the row's first frame. Any frame of the song is
//! then that row of the table and the frames since it began, so the mixer renders a block
//! from wherever the voice is with one lookup, and a seek is the same lookup. Walking to a
//! frame and jumping to it give the same samples, because both are worked out the same way.

use super::chip::{self, Envelope, Gate, Osc, Phase, Shape, Tone, Wave};
use super::mixer::Frames;
use super::{Audio, Command, Fade, Play, Sound, SoundInner, VoiceId};
use voidlith_sim::time::Time;
use std::path::Path;
use std::sync::Arc;

/// A song read from a `tune` file. Cheap to clone. `Audio::play_song` plays it on the music
/// bus in time with the game's tick; `Play::new(song.sound())` plays it on a bare `Mixer`.
#[derive(Clone, Debug)]
pub struct Song {
    sound: Sound,
}

/// How a song sounds at one output: the rows it was read into, and the table.
#[derive(Debug)]
pub(crate) struct Score {
    tune: Arc<Tune>,
    rate: u32,
    tick_rate: u32,
    /// The song's length in output frames, its last loop included once.
    frames: u64,
    /// The frame the song goes back to at its end, or `None` when it ends there.
    loop_frame: Option<u64>,
    /// What each channel is doing at each row's first frame, a row at a time.
    table: Box<[At]>,
}

/// A song as written: its voices and its rows, the patterns laid end to end in the order's
/// order.
#[derive(Debug)]
struct Tune {
    speed: u32,
    voices: Vec<Voice>,
    /// `rows * voices.len()` cells, a row at a time.
    cells: Vec<Cell>,
    /// The row the song goes back to at its end.
    loop_row: Option<usize>,
}

#[derive(Debug)]
struct Voice {
    name: String,
    source: Source,
    shape: Envelope,
    volume: f32,
}

#[derive(Debug)]
enum Source {
    Tone(Wave),
    /// A recording of middle C, note 60.
    Sample(Sound),
}

#[derive(Copy, Clone, Debug, PartialEq)]
enum Note {
    Rest,
    On(u8),
    Release,
    Cut,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct Cell {
    note: Note,
    voice: Option<u16>,
    effect: Option<Effect>,
}

/// What a cell does to its channel over its row.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Effect {
    /// The channel's volume from 0 to 15, from this row on.
    Volume(u8),
    /// On ticks 0, 1 and 2 of each three, the note, the note and `x` semitones, and the
    /// note and `y` semitones.
    Arpeggio(u8, u8),
    /// Hundredths of a semitone the pitch moves each tick, up when above 0. The pitch it
    /// reaches stays until the next note.
    Slide(i32),
    /// The pitch swings `depth` sixteenths of a semitone either way, `speed` 64ths of a
    /// swing each tick.
    Vibrato(u8, u8),
}

/// The frame a note is let go at when nobody has let it go.
const NEVER: u64 = u64::MAX;

/// One channel at one row's first frame.
#[derive(Copy, Clone, Debug, PartialEq)]
struct At {
    /// A note is on and has not been cut. One let go is still on until its release ends.
    sounding: bool,
    voice: u16,
    note: u8,
    /// Hundredths of a semitone the slides have moved the note.
    bend: i32,
    volume: u8,
    /// The song frame the note began on, and the one it was let go on.
    began: u64,
    off: u64,
    /// Where the oscillator is, in 2^-32 of a period, or where in its recording a sample
    /// is, in 2^-32 of a frame.
    phase: u64,
    /// Ticks of vibrato in the rows just before this one.
    wobble: u32,
    effect: Option<Effect>,
}

impl At {
    /// Every channel as a song begins, and as the row it loops to begins each time: no
    /// note, full volume, and its own voice next.
    fn start(channels: usize) -> (Vec<At>, Vec<u16>) {
        let quiet = |channel: u16| At { sounding: false, voice: channel, note: 60, bend: 0, volume: 15, began: 0, off: NEVER, phase: 0, wobble: 0, effect: None };
        ((0..channels as u16).map(quiet).collect(), (0..channels as u16).collect())
    }
}

/// Noise is clocked at this many times the note's frequency.
const NOISE_CLOCKS: f64 = 16.0;
/// How far slides carry a note, in hundredths of a semitone: 128 semitones either way, past
/// every note there is.
const MAX_BEND: i32 = 12_800;
/// The most channels a song has.
const MAX_CHANNELS: usize = 16;
/// The most frames a song lasts: a voice counts them in a `usize`, which is 32 bits on the web.
const MAX_FRAMES: u64 = u32::MAX as u64;

impl Song {
    /// Reads a song from the text of a `tune 1` file. `audio` gives the output's rate and the
    /// game's tick rate, which the table is worked out for, and the sounds that `sample`
    /// voices name. An error names the line and the column and says what was expected.
    pub fn parse(text: &str, audio: &Audio) -> Result<Song, String> {
        let tune = Arc::new(read(text, audio)?);
        Ok(Song::of(Score::new(tune, audio.rate().unwrap_or(48_000), audio.tick_rate())?))
    }

    /// Reads a `tune 1` file. An error names the file.
    pub fn load(path: impl AsRef<Path>, audio: &Audio) -> Result<Song, String> {
        let path = path.as_ref();
        let text = voidlith_sim::files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Song::parse(&text, audio).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn of(score: Score) -> Song {
        Song { sound: Sound { inner: SoundInner::Song(Arc::new(score)) } }
    }

    fn score(&self) -> &Score {
        match &self.sound.inner {
            SoundInner::Song(score) => score,
            _ => unreachable!("a song's sound is a song"),
        }
    }

    /// The song as a sound, to play on a bare `Mixer`: `mixer.play(Play::new(song.sound()))`.
    /// It ignores the `Play`'s pitch and loop points: a song keeps its own speed and loop.
    pub fn sound(&self) -> &Sound {
        &self.sound
    }

    /// The same song worked out for another output rate or tick rate.
    pub fn at(&self, rate: u32, tick_rate: u32) -> Result<Song, String> {
        let score = self.score();
        if (score.rate, score.tick_rate) == (rate, tick_rate) {
            return Ok(self.clone());
        }
        Ok(Song::of(Score::new(score.tune.clone(), rate, tick_rate)?))
    }

    /// The output rate the song was worked out for.
    pub fn rate(&self) -> u32 {
        self.score().rate
    }

    /// The tick rate the song was worked out for.
    pub fn tick_rate(&self) -> u32 {
        self.score().tick_rate
    }

    /// Ticks a row.
    pub fn speed(&self) -> u32 {
        self.score().tune.speed
    }

    /// Rows from the start to the end, with the order's patterns laid end to end.
    pub fn rows(&self) -> usize {
        self.score().rows()
    }

    /// The song's length in output frames, once through.
    pub fn frames(&self) -> u64 {
        self.score().frames
    }

    /// The frame the song goes back to at its end, or `None` when it stops there.
    pub fn loop_frame(&self) -> Option<u64> {
        self.score().loop_frame
    }

    /// The first output frame of a row.
    pub fn row_frame(&self, row: usize) -> u64 {
        self.score().frame_of(row as u64 * self.speed() as u64)
    }
}

impl Score {
    fn new(tune: Arc<Tune>, rate: u32, tick_rate: u32) -> Result<Score, String> {
        if tick_rate == 0 || rate < tick_rate {
            return Err(format!("a song needs at least one output frame a tick: {rate} frames a second at {tick_rate} ticks a second"));
        }
        let mut score = Score { tune, rate, tick_rate, frames: 0, loop_frame: None, table: Box::new([]) };
        score.frames = score.frame_of(score.rows() as u64 * score.tune.speed as u64);
        if score.frames > MAX_FRAMES {
            return Err(format!("the song lasts {} frames, and a song lasts at most {MAX_FRAMES}", score.frames));
        }
        score.loop_frame = score.tune.loop_row.map(|row| score.frame_of(row as u64 * score.tune.speed as u64));
        score.table = score.work_out();
        Ok(score)
    }

    fn rows(&self) -> usize {
        self.tune.cells.len() / self.tune.voices.len()
    }

    fn channels(&self) -> usize {
        self.tune.voices.len()
    }

    /// The first frame of a tick counted from the song's start.
    pub(crate) fn frame_of(&self, tick: u64) -> u64 {
        (tick as u128 * self.rate as u128 / self.tick_rate as u128) as u64
    }

    /// The frame a song is at after `place` of its ticks, counted in `WHOLE`s of a tick.
    pub(crate) fn frame_of_place(&self, place: u64) -> u64 {
        (place as u128 * self.rate as u128 / (self.tick_rate as u128 * WHOLE as u128)) as u64
    }

    /// The tick a frame of the song lies in.
    fn tick_at(&self, frame: u64) -> u64 {
        let mut tick = (frame as u128 * self.tick_rate as u128 / self.rate as u128) as u64;
        while self.frame_of(tick + 1) <= frame {
            tick += 1;
        }
        while self.frame_of(tick) > frame {
            tick -= 1;
        }
        tick
    }

    /// Frames in a tick counted from the song's start.
    fn frames_in(&self, tick: u64) -> u64 {
        self.frame_of(tick + 1) - self.frame_of(tick)
    }

    /// Where the frames from `from` on lie in the song, as the voice reads them: on past the
    /// end to the loop, or nowhere once an unlooped song is over.
    pub(crate) fn wrap(&self, from: u64) -> Option<u64> {
        if from < self.frames {
            return Some(from);
        }
        let start = self.loop_frame?;
        Some(start + (from - self.frames) % (self.frames - start))
    }

    /// The span of frames the voice plays and loops.
    pub(crate) fn span(&self) -> (usize, usize, bool) {
        match self.loop_frame {
            Some(start) => (start as usize, self.frames as usize, true),
            None => (0, self.frames as usize, false),
        }
    }

    pub(crate) fn rate(&self) -> u32 {
        self.rate
    }

    pub(crate) fn frames(&self) -> usize {
        self.frames as usize
    }

    pub(crate) fn memory(&self) -> usize {
        std::mem::size_of_val(&*self.table) + std::mem::size_of_val(&*self.tune.cells)
    }

    /// Plays the song from its start to its end once, a row at a time, and writes down
    /// each channel at each row's first frame.
    fn work_out(&self) -> Box<[At]> {
        let (speed, channels) = (self.tune.speed as u64, self.channels());
        let mut table = Vec::with_capacity(self.tune.cells.len());
        let (mut now, mut next_voice) = At::start(channels);
        for (row, cells) in self.tune.cells.chunks_exact(channels).enumerate() {
            let first = self.frame_of(row as u64 * speed);
            if Some(row) == self.tune.loop_row {
                (now, next_voice) = At::start(channels);
            }
            for ((at, cell), next_voice) in now.iter_mut().zip(cells).zip(&mut next_voice) {
                if let Some(voice) = cell.voice {
                    *next_voice = voice;
                }
                match cell.note {
                    Note::Rest => {}
                    Note::On(note) => (at.sounding, at.voice, at.note, at.bend, at.began, at.off, at.phase) = (true, *next_voice, note, 0, first, NEVER, 0),
                    Note::Release => {
                        if at.sounding && at.off == NEVER {
                            at.off = first;
                        }
                    }
                    Note::Cut => at.sounding = false,
                }
                if let Some(Effect::Volume(volume)) = cell.effect {
                    at.volume = volume;
                }
                at.effect = cell.effect;
                table.push(*at);
                self.to_next_row(at, row as u64 * speed);
            }
        }
        table.into_boxed_slice()
    }

    /// Moves a channel from the first frame of the row that begins on tick `ticks` to the
    /// next row's: its phase on through the row's ticks, its slide, its vibrato's count.
    fn to_next_row(&self, at: &mut At, ticks: u64) {
        let speed = self.tune.speed as u64;
        if at.sounding {
            let voice = &self.tune.voices[at.voice as usize];
            for k in 0..speed {
                at.phase = voice.source.moved(at.phase, self.frames_in(ticks + k), self.step(at, voice, k));
            }
        }
        if let Some(Effect::Slide(hundredths)) = at.effect {
            at.bend = (at.bend + hundredths * speed as i32).clamp(-MAX_BEND, MAX_BEND);
        }
        at.wobble = if let Some(Effect::Vibrato(..)) = at.effect { at.wobble + speed as u32 } else { 0 };
    }

    /// The pitch of a channel on tick `k` of its row, in semitones: the note, the slides so
    /// far, and the row's effect.
    fn pitch(at: &At, k: u64) -> f64 {
        let moved = match at.effect {
            Some(Effect::Slide(hundredths)) => (at.bend as f64 + hundredths as f64 * k as f64) / 100.0,
            _ => at.bend as f64 / 100.0,
        };
        let effect = match at.effect {
            Some(Effect::Arpeggio(x, y)) => [0.0, x as f64, y as f64][(k % 3) as usize],
            Some(Effect::Vibrato(speed, depth)) => {
                let turn = speed as f64 * (at.wobble as u64 + k) as f64 / 64.0;
                depth as f64 / 16.0 * (std::f64::consts::TAU * turn).sin()
            }
            _ => 0.0,
        };
        at.note as f64 + moved + effect
    }

    /// How far a channel's phase moves each frame of tick `k` of its row.
    fn step(&self, at: &At, voice: &Voice, k: u64) -> u64 {
        let pitch = Score::pitch(at, k);
        match &voice.source {
            Source::Tone(wave) => chip::step(tone_hertz(*wave, pitch), 1.0, self.rate),
            Source::Sample(sound) => (((pitch - 60.0) / 12.0).exp2() * sound.rate() as f64 / self.rate as f64 * 4_294_967_296.0).round() as u64,
        }
    }

    /// Writes the song's samples from frame `from` on into `out`, as the voice reads them,
    /// replacing what `out` held. `levels` is room for an envelope's levels, as long as `out`.
    pub(crate) fn render(&self, from: u64, out: &mut [f32], levels: &mut [[f32; 2]]) {
        out.fill(0.0);
        let (speed, channels) = (self.tune.speed as u64, self.channels());
        let (mut frame, mut done) = (from, 0);
        while done < out.len() {
            let Some(at) = self.wrap(frame) else { break };
            frame = at;
            let tick = self.tick_at(frame);
            let run = (self.frame_of(tick + 1).min(self.frames) - frame).min((out.len() - done) as u64) as usize;
            let (row, k) = ((tick / speed) as usize, tick % speed);
            for at in &self.table[row * channels..(row + 1) * channels] {
                if at.sounding {
                    self.sing(at, row as u64 * speed, k, frame, &mut out[done..done + run], &mut levels[..run]);
                }
            }
            frame += run as u64;
            done += run;
        }
    }

    /// Adds one channel's frames from `frame` on, all in tick `k` of the row whose first
    /// tick is `row_tick`.
    fn sing(&self, at: &At, row_tick: u64, k: u64, frame: u64, out: &mut [f32], levels: &mut [[f32; 2]]) {
        let voice = &self.tune.voices[at.voice as usize];
        let gate = placed(voice.shape.shape(self.rate), at, frame);
        let levels = gate.levels(levels);
        if levels.is_empty() {
            return;
        }
        let mut phase = at.phase;
        for j in 0..k {
            phase = voice.source.moved(phase, self.frames_in(row_tick + j), self.step(at, voice, j));
        }
        let step = self.step(at, voice, k);
        phase = voice.source.moved(phase, frame - self.frame_of(row_tick + k), step);
        let gain = voice.volume * at.volume as f32 / 15.0;
        match &voice.source {
            Source::Tone(wave) => {
                let mut osc = Osc::new(&Tone { wave: *wave, hertz: tone_hertz(*wave, Score::pitch(at, k)) }, 1.0, self.rate, Phase::from_bits(phase));
                for (out, level) in out.iter_mut().zip(levels) {
                    let [[wave, _], _] = osc.pair(0, 0).expect("an oscillator always has a level");
                    *out += wave * level[0] * gain;
                }
            }
            Source::Sample(sound) => {
                let SoundInner::Decoded(decoded) = &sound.inner else { return };
                let (samples, channels, frames) = (&decoded.samples, decoded.channels, decoded.frames);
                for (out, level) in out.iter_mut().zip(levels) {
                    let at = (phase >> 32) as usize;
                    if at >= frames {
                        break;
                    }
                    let next = (at + 1).min(frames - 1);
                    let mix = (phase & 0xffff_ffff) as f32 / 4_294_967_296.0;
                    let (a, b) = if channels == 2 {
                        ((samples[at * 2] + samples[at * 2 + 1]) * 0.5, (samples[next * 2] + samples[next * 2 + 1]) * 0.5)
                    } else {
                        (samples[at], samples[next])
                    };
                    *out += (a + (b - a) * mix) * level[0] * gain;
                    phase = phase.saturating_add(step);
                }
            }
        }
    }
}

impl Source {
    /// A channel's place `frames` frames on at `step` a frame. A tone's phase goes round;
    /// a recording's place stops at the end, so a long note does not play it again.
    fn moved(&self, phase: u64, frames: u64, step: u64) -> u64 {
        match self {
            Source::Tone(_) => phase.wrapping_add(frames.wrapping_mul(step)),
            Source::Sample(_) => phase.saturating_add(frames.saturating_mul(step)),
        }
    }
}

/// The frequency a tone voice is played at for a pitch in semitones: 69 is the A at 440
/// hertz. Noise is clocked faster, so that drums sit among the notes.
fn tone_hertz(wave: Wave, pitch: f64) -> f32 {
    let hertz = 440.0 * ((pitch - 69.0) / 12.0).exp2();
    (if let Wave::Noise { .. } = wave { hertz * NOISE_CLOCKS } else { hertz }) as f32
}

/// The envelope of a channel's note at a song frame.
fn placed(shape: Shape, at: &At, frame: u64) -> Gate {
    let mut gate = Gate::open(shape, None);
    if at.off <= frame {
        gate.advance((at.off - at.began) as usize);
        gate.let_go();
        gate.advance((frame - at.off) as usize);
    } else {
        gate.advance((frame - at.began) as usize);
    }
    gate
}

/// A block of a song, rendered beforehand, as the voice's loop reads it: one frame a call.
pub(super) struct Sung<'a> {
    pub(super) samples: &'a [f32],
    pub(super) next: usize,
}

impl Frames for Sung<'_> {
    #[inline(always)]
    fn pair(&mut self, _at: usize, _next: usize) -> Option<[[f32; 2]; 2]> {
        let sample = self.samples[self.next];
        self.next += 1;
        Some([[sample; 2]; 2])
    }

    #[inline(always)]
    fn looped(&mut self, _loop_frames: usize) {}

    #[inline(always)]
    fn stopped_at(&mut self, _at: usize) {}
}

/// Where a word lies on its line, for errors.
#[derive(Copy, Clone)]
struct Spot {
    line: usize,
    column: usize,
}

fn fail(spot: Spot, what: impl std::fmt::Display) -> String {
    format!("line {}, column {}: {what}", spot.line, spot.column)
}

/// A line without its comment: a `#` at the start of the line or of a word, and all after
/// it. A `#` inside a word is a sharp, as in `F#3`.
fn uncommented(line: &str) -> &str {
    let at = line.char_indices().find(|&(i, c)| c == '#' && line[..i].chars().next_back().is_none_or(char::is_whitespace));
    at.map_or(line, |(i, _)| &line[..i])
}

/// The words of a line with the column each starts on, comments left out.
fn words(line: &str, number: usize) -> Vec<(Spot, &str)> {
    let text = uncommented(line);
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                words.push((Spot { line: number, column: text[..s].chars().count() + 1 }, &text[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    words
}

/// A word read as a number in a range.
fn number<T: std::str::FromStr + PartialOrd + std::fmt::Display + Copy>(spot: Spot, word: Option<&str>, what: &str, lo: T, hi: T) -> Result<T, String> {
    let Some(word) = word else { return Err(fail(spot, format!("expected {what} after this"))) };
    match word.parse::<T>() {
        Ok(value) if value >= lo && value <= hi => Ok(value),
        _ => Err(fail(spot, format!("expected {what} from {lo} to {hi}, found \"{word}\""))),
    }
}

const NOTE_NAMES: [&str; 12] = ["C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-"];

fn note(spot: Spot, word: &str) -> Result<Note, String> {
    let expected = || fail(spot, format!("expected a note such as C-4 or F#3, or ... for nothing, --- to let go or === to cut, found \"{word}\""));
    match word {
        "..." => return Ok(Note::Rest),
        "---" => return Ok(Note::Release),
        "===" => return Ok(Note::Cut),
        _ => {}
    }
    if word.len() != 3 || !word.is_char_boundary(2) {
        return Err(expected());
    }
    let semitone = NOTE_NAMES.iter().position(|name| *name == &word[..2]).ok_or_else(expected)?;
    let octave = word[2..].parse::<u8>().map_err(|_| expected())?;
    if octave > 9 || (octave == 9 && semitone > 7) {
        return Err(fail(spot, format!("the highest note is G-9, found \"{word}\"")));
    }
    Ok(Note::On((octave + 1) * 12 + semitone as u8))
}

fn hex_pair(spot: Spot, word: &str, digits: &str, what: &str) -> Result<(u8, u8), String> {
    let read: Vec<Option<u32>> = digits.chars().map(|c| c.to_digit(16)).collect();
    match read[..] {
        [Some(x), Some(y)] => Ok((x as u8, y as u8)),
        _ => Err(fail(spot, format!("expected {what}: two hexadecimal digits, found \"{word}\""))),
    }
}

fn effect(spot: Spot, word: &str) -> Result<Effect, String> {
    let letter = word.chars().next().unwrap_or(' ');
    let rest = &word[letter.len_utf8()..];
    let digits = |what: &str, hi: i32| -> Result<i32, String> {
        match rest.parse::<i32>() {
            Ok(n) if (0..=hi).contains(&n) && rest.bytes().all(|b| b.is_ascii_digit()) => Ok(n),
            _ => Err(fail(spot, format!("expected {what} from 0 to {hi}, found \"{word}\""))),
        }
    };
    match letter {
        'v' => Ok(Effect::Volume(digits("a volume, v and a number", 15)? as u8)),
        'a' => hex_pair(spot, word, rest, "an arpeggio, a and two semitones").map(|(x, y)| Effect::Arpeggio(x, y)),
        'u' => Ok(Effect::Slide(digits("a slide, u and hundredths of a semitone a tick", 9999)?)),
        'd' => Ok(Effect::Slide(-digits("a slide, d and hundredths of a semitone a tick", 9999)?)),
        'b' => hex_pair(spot, word, rest, "a vibrato, b and a speed and a depth").map(|(s, d)| Effect::Vibrato(s, d)),
        _ => Err(fail(spot, format!("expected an effect (v, a, u, d or b and its digits) or @ and a voice's name, found \"{word}\""))),
    }
}

fn voice(words: &[(Spot, &str)], audio: &Audio) -> Result<Voice, String> {
    let (at, _) = words[0];
    let Some(&(name_at, name)) = words.get(1) else { return Err(fail(at, "expected a voice's name after `voice`")) };
    let Some(&(wave_at, wave)) = words.get(2) else { return Err(fail(name_at, "expected a wave after the voice's name: pulse, triangle, noise, noise-short or sample")) };
    let mut rest = 3;
    let mut source = match wave {
        "pulse" => Source::Tone(Wave::Pulse { duty: 0.5 }),
        "triangle" => Source::Tone(Wave::Triangle),
        "noise" => Source::Tone(Wave::Noise { short: false }),
        "noise-short" => Source::Tone(Wave::Noise { short: true }),
        "sample" => {
            let Some(&(sound_at, sound)) = words.get(3) else { return Err(fail(wave_at, "expected the name of a loaded sound after `sample`")) };
            rest = 4;
            match audio.sound(sound) {
                Some(found) if matches!(found.inner, SoundInner::Decoded(_)) => Source::Sample(found.clone()),
                Some(_) => return Err(fail(sound_at, format!("expected a sound decoded in memory: \"{sound}\" is streamed or a tone"))),
                None => return Err(fail(sound_at, format!("expected the name of a sound added to the audio, found \"{sound}\", which is not loaded"))),
            }
        }
        _ => return Err(fail(wave_at, format!("expected a wave: pulse, triangle, noise, noise-short or sample, found \"{wave}\""))),
    };
    let (mut shape, mut volume) = (Envelope::default(), 0.25);
    let mut pairs = words[rest..].iter();
    while let Some(&(key_at, key)) = pairs.next() {
        let value = pairs.next().map(|(_, v)| *v);
        let seconds = |what| number::<f32>(key_at, value, what, 0.0, 3600.0);
        match key {
            "duty" => match &mut source {
                Source::Tone(Wave::Pulse { duty }) => *duty = number(key_at, value, "a duty", 0.0, 1.0)?,
                _ => return Err(fail(key_at, "expected a setting this wave takes: only a pulse has a duty")),
            },
            "attack" => shape.attack = seconds("seconds of attack")?,
            "decay" => shape.decay = seconds("seconds of decay")?,
            "sustain" => shape.sustain = number(key_at, value, "a sustain level", 0.0, 1.0)?,
            "release" => shape.release = seconds("seconds of release")?,
            "volume" => volume = number(key_at, value, "a volume", 0.0, 16.0)?,
            _ => return Err(fail(key_at, format!("expected duty, attack, decay, sustain, release or volume, found \"{key}\""))),
        }
    }
    Ok(Voice { name: name.to_string(), source, shape, volume })
}

fn cell(spot: Spot, text: &str, voices: &[Voice]) -> Result<Cell, String> {
    let words = words(text, spot.line);
    let shift = |s: Spot| Spot { line: s.line, column: s.column + spot.column - 1 };
    let Some(&(first_at, first)) = words.first() else { return Err(fail(spot, "expected a note such as C-4, or ... for nothing, in this cell, found nothing")) };
    let mut cell = Cell { note: note(shift(first_at), first)?, voice: None, effect: None };
    for &(at, word) in &words[1..] {
        let at = shift(at);
        if let Some(name) = word.strip_prefix('@') {
            if cell.voice.is_some() {
                return Err(fail(at, "expected one voice change in a cell, found a second"));
            }
            let found = voices.iter().position(|v| v.name == name).ok_or_else(|| fail(at, format!("expected the name of a voice of this song after @, found \"{name}\"")))?;
            cell.voice = Some(found as u16);
        } else if cell.effect.is_some() {
            return Err(fail(at, format!("expected one effect in a cell, found a second, \"{word}\"")));
        } else {
            cell.effect = Some(effect(at, word)?);
        }
    }
    Ok(cell)
}

/// Reads the text of a `tune 1` file into a song as written.
fn read(text: &str, audio: &Audio) -> Result<Tune, String> {
    let mut lines = text.lines().enumerate().map(|(i, line)| (i + 1, line)).filter(|(n, line)| !words(line, *n).is_empty());
    let Some((n, first)) = lines.next() else { return Err("line 1, column 1: expected `tune 1`, found an empty file".into()) };
    match words(first, n)[..] {
        [(_, "tune"), (_, "1")] => {}
        [(_, "tune"), (at, version)] => return Err(fail(at, format!("expected version 1 of the tune format, found \"{version}\""))),
        [(at, _), ..] => return Err(fail(at, "expected `tune 1` on the first line")),
        [] => unreachable!(),
    }
    let mut speed = None;
    let mut voices: Vec<Voice> = Vec::new();
    let mut patterns: Vec<(String, Spot, Vec<Cell>)> = Vec::new();
    let mut order: Option<Vec<(Spot, String)>> = None;
    let mut loop_index: Option<(Spot, usize)> = None;
    for (n, line) in lines {
        let words = words(line, n);
        let (at, keyword) = words[0];
        let after_patterns = |what: &str| if order.is_some() { Err(fail(at, format!("expected nothing but `loop` after `order`, found {what}"))) } else { Ok(()) };
        match keyword {
            "speed" => {
                if speed.is_some() || !patterns.is_empty() {
                    return Err(fail(at, "expected one `speed` line, before the first pattern"));
                }
                speed = Some(number::<u32>(at, words.get(1).map(|w| w.1), "ticks a row", 1, 255)?);
            }
            "voice" => {
                if !patterns.is_empty() {
                    return Err(fail(at, "expected every `voice` line before the first pattern"));
                }
                if voices.len() == MAX_CHANNELS {
                    return Err(fail(at, format!("expected at most {MAX_CHANNELS} voices")));
                }
                let voice = voice(&words, audio)?;
                if voices.iter().any(|v| v.name == voice.name) {
                    return Err(fail(words[1].0, format!("expected a new voice's name, found \"{}\" a second time", voice.name)));
                }
                voices.push(voice);
            }
            "pattern" => {
                after_patterns("a pattern")?;
                if speed.is_none() || voices.is_empty() {
                    return Err(fail(at, "expected a `speed` line and at least one `voice` line before the first pattern"));
                }
                let Some(&(name_at, name)) = words.get(1) else { return Err(fail(at, "expected a pattern's name after `pattern`")) };
                if patterns.iter().any(|(p, ..)| p == name) {
                    return Err(fail(name_at, format!("expected a new pattern's name, found \"{name}\" a second time")));
                }
                patterns.push((name.to_string(), name_at, Vec::new()));
            }
            "order" => {
                after_patterns("a second `order`")?;
                if words.len() < 2 {
                    return Err(fail(at, "expected the names of patterns after `order`"));
                }
                order = Some(words[1..].iter().map(|&(s, w)| (s, w.to_string())).collect());
            }
            "loop" => {
                if order.is_none() || loop_index.is_some() {
                    return Err(fail(at, "expected one `loop` line, after the `order` line"));
                }
                loop_index = Some((at, number::<usize>(at, words.get(1).map(|w| w.1), "the index of a pattern in the order", 0, usize::MAX)?));
            }
            _ => {
                let Some((_, _, cells)) = patterns.last_mut() else {
                    return Err(fail(at, format!("expected tune, speed, voice, pattern, order or loop, found \"{keyword}\"")));
                };
                after_patterns("a row")?;
                let text = uncommented(line);
                let mut column = 1;
                let mut row = Vec::new();
                for part in text.split('|') {
                    let spot = Spot { line: n, column };
                    if row.len() == voices.len() {
                        return Err(fail(spot, format!("expected {} cells, one for each voice, found more", voices.len())));
                    }
                    row.push(cell(spot, part, &voices)?);
                    column += part.chars().count() + 1;
                }
                if row.len() < voices.len() {
                    let end = Spot { line: n, column: text.trim_end().chars().count() + 1 };
                    return Err(fail(end, format!("expected {} cells, one for each voice, separated by |, found {}", voices.len(), row.len())));
                }
                cells.extend(row);
            }
        }
    }
    let end = Spot { line: text.lines().count().max(1), column: 1 };
    let Some(order) = order else { return Err(fail(end, "expected an `order` line naming the patterns to play")) };
    let mut cells = Vec::new();
    let mut starts = Vec::new();
    for (spot, name) in &order {
        let (_, pattern_at, pattern) = patterns.iter().find(|(p, ..)| p == name).ok_or_else(|| fail(*spot, format!("expected the name of a pattern, found \"{name}\", which no pattern has")))?;
        if pattern.is_empty() {
            return Err(fail(*pattern_at, format!("expected rows in pattern \"{name}\"")));
        }
        starts.push(cells.len() / voices.len());
        cells.extend_from_slice(pattern);
    }
    let loop_row = match loop_index {
        Some((spot, index)) => Some(*starts.get(index).ok_or_else(|| fail(spot, format!("expected an index into the order, from 0 to {}, found {index}", order.len() - 1)))?),
        None => None,
    };
    Ok(Tune { speed: speed.expect("a pattern needs a speed"), voices, cells, loop_row })
}

/// One game tick of a song's own ticks, in fixed point: a song's place in the log is in
/// 1/65,536 of its ticks, so slow motion can move it by a part of a tick a tick.
const WHOLE: u64 = 1 << 16;

/// A song `Audio` started, which `keep_time` keeps in step with the game's tick.
#[derive(Debug)]
pub(super) struct Playing {
    pub(super) id: VoiceId,
    song: Song,
    /// Where the song was at the end of each tick: a mark wherever it did not move on as
    /// the last mark says. Empty until `keep_time` first sees the song.
    marks: Vec<Mark>,
    /// Paused by `keep_time`: while time goes back, or while the time controls hold the game.
    held: bool,
    /// Paused by the game.
    paused: bool,
    /// The game paused it or let it go on since `keep_time` last saw it.
    asked: bool,
}

/// From the end of tick `tick` on, the song had played `place` (in `WHOLE`s of its ticks),
/// and it moved on by `pace` a tick: `WHOLE` at full speed, more in slow motion, none while
/// the game had it paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    tick: u64,
    place: u64,
    pace: u64,
}

/// The game's clock as `keep_time` saw it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Clock {
    tick: u64,
    played: u64,
}

/// What a tick end did to the clock, for each song to follow.
#[derive(Clone, Copy)]
struct Moved {
    last: Clock,
    now: Clock,
    step: Step,
    /// The engine moved the clock outside a tick since `keep_time` last saw it.
    landed: bool,
    /// The time controls hold the game.
    stilled: bool,
    /// A song's ticks, in `WHOLE`s, from this tick end to the next: more than one while slow
    /// motion or the time controls' speed spread the ticks out, as the device plays on.
    pace: u64,
}

/// How the clock moved since `keep_time` last saw it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// One tick on.
    On,
    /// Not at all: a tick hit-stop held.
    Stood,
    /// Back, while time is held going back.
    Back,
    /// Back or on inside the tick, after its `update`: a rewind the game asked for.
    Rewound,
    /// Anywhere else, by a way the engine did not say.
    Jumped,
}

impl Step {
    fn between(last: Clock, now: Clock, rewinding: bool) -> Step {
        let update_ran = now.played == last.played + 1;
        if rewinding {
            Step::Back
        } else if now.tick == last.tick && now.played == last.played {
            Step::Stood
        } else if now.tick == last.tick + 1 && update_ran {
            Step::On
        } else if update_ran {
            Step::Rewound
        } else {
            Step::Jumped
        }
    }
}

impl Playing {
    /// `keep_time` has not seen the song yet: it was started in the tick that just ended.
    fn unseen(&self) -> bool {
        self.marks.is_empty()
    }

    /// Where the song was at the end of `tick`, and how fast it moved on from there. `None`
    /// before the song began.
    fn at(&self, tick: u64) -> Option<(u64, u64)> {
        let mark = self.marks.iter().rev().find(|mark| mark.tick <= tick)?;
        Some((mark.place + mark.pace * (tick - mark.tick), mark.pace))
    }

    /// Writes down that the song was at `place` at the end of `tick`, moving on by `pace`.
    fn mark(&mut self, tick: u64, place: u64, pace: u64) {
        let mark = Mark { tick, place, pace };
        match self.marks.last_mut() {
            Some(last) if last.tick == tick => *last = mark,
            Some(last) if last.place + last.pace * (tick - last.tick) == place && last.pace == pace => {}
            _ => self.marks.push(mark),
        }
    }
}

impl Audio {
    /// Starts a song on the music bus, in place of the music that was playing, and keeps
    /// it in time with the game's tick from then on (`keep_time`). A song read for another
    /// output rate is worked out again for this one first.
    pub fn play_song(&mut self, song: &Song) -> VoiceId {
        let song = match self.rate() {
            Some(rate) => song.at(rate, self.tick_rate).unwrap_or_else(|_| song.clone()),
            None => song.clone(),
        };
        let id = self.change_music(Play::new(song.sound()), 0.0, Fade::Linear);
        self.songs.push(Playing { id, song, marks: Vec::new(), held: false, paused: false, asked: false });
        id
    }

    /// The game's tick rate, which songs read now are worked out for.
    pub fn tick_rate(&self) -> u32 {
        self.tick_rate
    }

    pub(crate) fn set_tick_rate(&mut self, tick_rate: u32) {
        self.tick_rate = tick_rate;
    }

    /// Keeps songs in time with the tick, as `keep_time_under` does for ticks that the time
    /// controls do not hold and that took one tick of real time over `Time::scale`. The
    /// engine calls `keep_time_under` at the end of every tick, and `HeadlessSim` this.
    pub fn keep_time(&mut self, time: &Time) {
        self.keep_time_under(time, false, 1.0);
    }

    /// Keeps songs in time with the tick. Each song keeps a log of how far it had played,
    /// in its own ticks, by the end of each tick: one more a tick, `1 / (scale × speed)` in
    /// slow motion or at a debug `speed`, as many for a tick that stands still (hit-stop,
    /// through which music plays on), none while the game has it paused. While the ticks
    /// follow each other it sends nothing but the game's pauses: the song plays on by
    /// itself. While time is held going back (`Time::rewinding`), or while the time
    /// controls hold the game (`stilled`), every song waits, silent. When the clock jumps
    /// (a rewind, a scrub, a replay or a restore), or goes on after it was held, the log is
    /// cut at the moment landed on, and each song moves to the place it had there, playing
    /// or paused as it was, and goes on from there; a song started after that moment stops.
    pub(crate) fn keep_time_under(&mut self, time: &Time, stilled: bool, speed: f32) {
        self.tick_rate = time.tick_rate;
        let now = Clock { tick: time.tick, played: time.played() };
        let last = self.clock.replace(now).unwrap_or(now);
        let landed = std::mem::take(&mut self.landed);
        if self.songs.is_empty() {
            return;
        }
        let step = Step::between(last, now, time.is_rewinding());
        let pace = (WHOLE as f64 / (time.scale() as f64 * speed as f64)).round() as u64;
        let mut songs = std::mem::take(&mut self.songs);
        songs.retain_mut(|song| self.keep(song, Moved { last, now, step, landed, stilled, pace }));
        self.songs = songs;
    }

    /// Tells songs the clock was moved outside a tick (a scrub, a restore or a loaded
    /// save): the next `keep_time` takes `time` as where it landed.
    #[cfg(any(feature = "rewind", feature = "save"))]
    pub(crate) fn time_jumped(&mut self, time: &Time) {
        self.clock = Some(Clock { tick: time.tick, played: time.played() });
        self.landed = true;
    }

    /// Holds every song, silent, until the next tick moves it to its place: the time
    /// controls stopped the game.
    #[cfg(feature = "rewind")]
    pub(crate) fn hold_songs(&mut self) {
        for i in 0..self.songs.len() {
            if !self.songs[i].held {
                self.songs[i].held = true;
                self.transport.send(Command::Pause { id: self.songs[i].id, on: true });
            }
        }
    }

    /// Keeps one song in time; false when it stopped.
    fn keep(&mut self, song: &mut Playing, moved_by: Moved) -> bool {
        let Moved { last, now, step, landed, stilled, pace: now_pace } = moved_by;
        let id = song.id;
        if song.unseen() {
            if step == Step::Rewound {
                return self.drop_song(id);
            }
            song.marks.push(Mark { tick: now.tick, place: 0, pace: if song.paused { 0 } else { now_pace } });
            song.asked = false;
            if stilled {
                song.held = true;
                self.transport.send(Command::Pause { id, on: true });
            }
            return true;
        }
        let (place, playing, moved) = match step {
            Step::Back => {
                if !song.held {
                    song.held = true;
                    self.transport.send(Command::Pause { id, on: true });
                }
                song.asked = false;
                return true;
            }
            Step::On | Step::Stood => {
                let moved = landed || song.held;
                if moved {
                    song.marks.retain(|mark| mark.tick <= last.tick);
                }
                let Some((place, pace)) = song.at(last.tick) else { return self.drop_song(id) };
                let logged = pace != 0;
                let playing = if song.asked || !moved { !song.paused } else { logged };
                let resumed_by_game = !moved && playing && !logged;
                if resumed_by_game {
                    self.transport.send(Command::Seek { id, frame: song.song.score().frame_of_place(place) });
                }
                (place + pace, playing, moved)
            }
            Step::Rewound | Step::Jumped => {
                song.marks.retain(|mark| mark.tick <= now.tick);
                let Some((place, pace)) = song.at(now.tick) else { return self.drop_song(id) };
                (place, pace != 0, true)
            }
        };
        song.mark(now.tick, place, if playing { now_pace } else { 0 });
        if moved {
            self.transport.send(Command::Seek { id, frame: song.song.score().frame_of_place(place) });
        }
        if moved || stilled != song.held || song.paused == playing {
            self.transport.send(Command::Pause { id, on: stilled || !playing });
        }
        song.paused = !playing;
        song.held = stilled;
        song.asked = false;
        true
    }

    /// Stops a song and stops keeping it in time; false, for `retain`.
    fn drop_song(&mut self, id: VoiceId) -> bool {
        self.transport.send(Command::Stop { id });
        if self.music == Some(id) {
            self.music = None;
        }
        false
    }

    /// Pauses or lets go on a song as the game asks. False for any other sound.
    pub(super) fn pause_song(&mut self, id: VoiceId, on: bool) -> bool {
        let Some(song) = self.songs.iter_mut().find(|song| song.id == id) else { return false };
        song.paused = on;
        song.asked = true;
        let on = on || song.held;
        self.transport.send(Command::Pause { id, on });
        true
    }

    /// Stops keeping a song in time: it was stopped, or it ended.
    pub(super) fn forget_song(&mut self, id: VoiceId) {
        self.songs.retain(|song| song.id != id);
    }
}
