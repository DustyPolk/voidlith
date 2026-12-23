//! Chip voices (SPEC.md section 16.2): a pulse, a triangle and noise, each a function of
//! a whole-number phase, and the envelope that shapes any voice.
//!
//! Nothing here knows a voice of the mixer. A `Phase` and a `Gate` are plain values that
//! the mixer keeps on a voice and moves on by the frames it mixes.

use super::mixer::{Frames, RAMP_SECONDS, clean, frames_in};

/// The shape of a chip voice. The waves are not smoothed: their edges alias as the old
/// sound chips' did.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Wave {
    /// 1 for `duty` of each period, from 0 to 1, and -1 for the rest. 0.5 is a square.
    Pulse { duty: f32 },
    /// Stepped through 32 levels from -1 to 1: 64 steps a period, up through the levels
    /// and down again, each end held for two steps. It starts in the middle, going up.
    Triangle,
    /// A shift register of 15 bits, read once per clock. It repeats after 32,767 clocks,
    /// which is a hiss; `short` makes it repeat after 93, which gives it a pitch.
    Noise { short: bool },
}

/// A chip voice: a wave and how often it repeats. `Sound::tone` makes a sound of it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Tone {
    pub wave: Wave,
    /// Periods a second. For noise, clocks of the register a second.
    pub hertz: f32,
}

/// How long an unlooped tone stays at its sustain level when `Play::hold` does not say.
pub(super) const NOTE_SECONDS: f32 = 0.25;

/// How many times higher a pitch is, `semitones` up.
pub(super) fn octaves(semitones: f32) -> f32 {
    (semitones / 12.0).exp2()
}

impl Tone {
    /// A pulse at middle C, note 60. `duty` is the part of each period it is up, from 0 to 1.
    pub fn pulse(duty: f32) -> Tone {
        Tone { wave: Wave::Pulse { duty }, hertz: 0.0 }.note(60.0)
    }

    /// A triangle at middle C, note 60.
    pub fn triangle() -> Tone {
        Tone { wave: Wave::Triangle, hertz: 0.0 }.note(60.0)
    }

    /// Noise whose register is clocked `hertz` times a second.
    pub fn noise(hertz: f32) -> Tone {
        Tone { wave: Wave::Noise { short: false }, hertz }
    }

    /// Noise that repeats after 93 clocks.
    pub fn short_noise(hertz: f32) -> Tone {
        Tone { wave: Wave::Noise { short: true }, hertz }
    }

    pub fn hertz(mut self, hertz: f32) -> Tone {
        self.hertz = hertz;
        self
    }

    /// At a note number: 69 is the A at 440 hertz, 60 is middle C, and 1 is a semitone.
    pub fn note(self, note: f32) -> Tone {
        self.hertz(440.0 * octaves(note - 69.0))
    }

    /// A frequency that is not a number, or below zero, is 0, and a duty is kept from 0 to 1.
    pub(super) fn cleaned(self) -> Tone {
        let wave = match self.wave {
            Wave::Pulse { duty } => Wave::Pulse { duty: clean(duty, 0.0, 1.0, 0.5) },
            wave => wave,
        };
        Tone { wave, hertz: clean(self.hertz, 0.0, f32::MAX, 0.0) }
    }
}

/// How loud a note is over its life, in seconds: up from silence to full over `attack`,
/// down to `sustain` (a level from 0 to 1) over `decay`, held there, and down to silence
/// over `release` once the note is let go. Each part is a straight line. `Play::envelope`
/// puts one on a voice, a tone or a recorded sound.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Envelope {
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Default for Envelope {
    /// Full at once, held, and let go over the few milliseconds any stopped sound takes.
    fn default() -> Envelope {
        Envelope { attack: 0.0, decay: 0.0, sustain: 1.0, release: RAMP_SECONDS }
    }
}

/// The most frames a sloped part of an envelope lasts: `Piece::rise` counts them in an `i32`.
const LONGEST_SLOPE: u32 = i32::MAX as u32;

impl Envelope {
    pub(super) fn shape(self, rate: u32) -> Shape {
        let frames = |seconds: f32| frames_in(seconds, rate).min(LONGEST_SLOPE);
        Shape { attack: frames(self.attack), decay: frames(self.decay), sustain: clean(self.sustain, 0.0, 1.0, 1.0), release: frames(self.release) }
    }
}

/// How far an oscillator's phase moves per output frame, in 2^-32 of a period. Rounded
/// up, so the phase is never behind the true one: on a frame where the true phase is
/// exactly on an edge of the wave, the wave is past the edge, as its definition says.
pub(super) fn step(hertz: f32, pitch: f32, rate: u32) -> u64 {
    (hertz as f64 * pitch as f64 * 4_294_967_296.0 / rate as f64).ceil() as u64
}

/// Where an oscillator is: whole periods since the note began in the high 32 bits (for
/// noise, clocks of the register), and how far through the period it is in the low 32.
/// Whole numbers, so the phase after `k` frames is the same whether it is reached a frame
/// at a time, a block at a time or in one jump. The count of periods starts again after
/// 2^32 of them, which is where noise jumps to another place in its run.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct Phase(u64);

impl Phase {
    pub(super) const START: Phase = Phase(0);

    /// A phase from its whole-number form: periods in the high 32 bits, the fraction in the low.
    pub(super) fn from_bits(bits: u64) -> Phase {
        Phase(bits)
    }

    #[inline(always)]
    fn after(self, frames: u64, step: u64) -> Phase {
        Phase(self.0.wrapping_add(frames.wrapping_mul(step)))
    }

    #[inline(always)]
    fn within(self) -> u32 {
        self.0 as u32
    }

    #[inline(always)]
    fn periods(self) -> u32 {
        (self.0 >> 32) as u32
    }
}

const LONG_NOISE_CLOCKS: u32 = 32_767;
const SHORT_NOISE_CLOCKS: u32 = 93;

/// A wave as a function of the phase alone.
#[derive(Copy, Clone)]
enum Kernel {
    /// Up while the phase within the period is under `below`, which is 2^32 for a duty of 1.
    Pulse { below: u64 },
    Triangle,
    LongNoise,
    ShortNoise,
}

impl Kernel {
    #[inline(always)]
    fn level(self, phase: Phase) -> f32 {
        match self {
            Kernel::Pulse { below } => if (phase.within() as u64) < below { 1.0 } else { -1.0 },
            Kernel::Triangle => TRIANGLE[(phase.within() >> 26) as usize],
            Kernel::LongNoise => noise(&LONG_NOISE, phase.periods() % LONG_NOISE_CLOCKS),
            Kernel::ShortNoise => noise(&SHORT_NOISE, phase.periods() % SHORT_NOISE_CLOCKS),
        }
    }
}

const TRIANGLE: [f32; 64] = {
    let mut steps = [0.0; 64];
    let mut step = 0;
    while step < 64 {
        let from_the_middle = (step + 16) % 64;
        let level = if from_the_middle < 32 { from_the_middle } else { 63 - from_the_middle };
        steps[step] = (2 * level as i32 - 31) as f32 / 31.0;
        step += 1;
    }
    steps
};

/// Bit `i` is bit 0 of the register after `i` clocks from 1.
static LONG_NOISE: [u32; 1024] = register_bits(1, LONG_NOISE_CLOCKS);
static SHORT_NOISE: [u32; 3] = register_bits(6, SHORT_NOISE_CLOCKS);

/// One period of the register: bit 0 xor bit `tap` comes in at bit 14 on each clock.
const fn register_bits<const WORDS: usize>(tap: u32, clocks: u32) -> [u32; WORDS] {
    let mut bits = [0; WORDS];
    let mut register = 1u16;
    let mut clock = 0;
    while clock < clocks {
        bits[(clock / 32) as usize] |= ((register & 1) as u32) << (clock % 32);
        register = (register >> 1) | (((register ^ (register >> tap)) & 1) << 14);
        clock += 1;
    }
    bits
}

#[inline(always)]
fn noise(bits: &[u32], clock: u32) -> f32 {
    if bits[(clock / 32) as usize] >> (clock % 32) & 1 == 0 { 1.0 } else { -1.0 }
}

/// A chip voice for the length of one block: the tone, how fast it turns at the voice's
/// pitch, and where it is.
pub(super) struct Osc {
    kernel: Kernel,
    step: u64,
    phase: Phase,
}

impl Osc {
    pub(super) fn new(tone: &Tone, pitch: f32, rate: u32, phase: Phase) -> Osc {
        let kernel = match tone.wave {
            Wave::Pulse { duty } => Kernel::Pulse { below: (duty as f64 * 4_294_967_296.0).ceil() as u64 },
            Wave::Triangle => Kernel::Triangle,
            Wave::Noise { short: false } => Kernel::LongNoise,
            Wave::Noise { short: true } => Kernel::ShortNoise,
        };
        Osc { kernel, step: step(tone.hertz, pitch, rate), phase }
    }

    pub(super) fn phase(&self) -> Phase {
        self.phase
    }
}

impl Frames for Osc {
    #[inline(always)]
    fn pair(&mut self, _at: usize, _next: usize) -> Option<[[f32; 2]; 2]> {
        let level = self.kernel.level(self.phase);
        self.phase = self.phase.after(1, self.step);
        Some([[level; 2]; 2])
    }

    #[inline(always)]
    fn looped(&mut self, _loop_frames: usize) {}

    #[inline(always)]
    fn stopped_at(&mut self, _at: usize) {}
}

/// The frame a note is let go at when nobody has let it go.
const NEVER: u64 = u64::MAX;

/// An envelope in output frames. `sustain` is from 0 to 1.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Shape {
    attack: u32,
    decay: u32,
    sustain: f32,
    release: u32,
}

/// One straight part of an envelope, for the frames from `start` up to `end`.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Piece {
    from: f32,
    slope: f32,
    start: u64,
    end: u64,
}

impl Piece {
    fn line(from: f32, to: f32, start: u64, len: u32) -> Piece {
        Piece { from, slope: (to - from) / len as f32, start, end: start + len as u64 }
    }

    fn flat(level: f32, start: u64, end: u64) -> Piece {
        Piece { from: level, slope: 0.0, start, end }
    }

    /// The level `frames` frames into a sloped piece.
    #[inline(always)]
    fn rise(&self, frames: i32) -> f32 {
        self.from + self.slope * frames as f32
    }

    fn at(&self, n: u64) -> f32 {
        if self.slope == 0.0 { self.from } else { self.rise((n - self.start) as i32) }
    }
}

impl Shape {
    /// The part a held note is in at frame `n`. A part of no frames is never chosen.
    fn held(&self, n: u64) -> Piece {
        let (attack, decay) = (self.attack as u64, self.decay as u64);
        if n < attack {
            Piece::line(0.0, 1.0, 0, self.attack)
        } else if n < attack + decay {
            Piece::line(1.0, self.sustain, attack, self.decay)
        } else {
            Piece::flat(self.sustain, attack + decay, NEVER)
        }
    }
}

/// The envelope of one note as it plays. `piece` is worked out from the other three
/// fields and from nothing else, so a gate walked to frame `n` and a gate placed at frame
/// `n` are the same value.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct Gate {
    shape: Shape,
    /// The frame the note is let go at.
    off: u64,
    /// Frames mixed since the note began.
    n: u64,
    /// `n` lies in it until the note is over.
    piece: Piece,
}

impl Gate {
    /// A note at its first frame. `hold` is how many frames it stays at the sustain level
    /// before it lets go by itself.
    pub(super) fn open(shape: Shape, hold: Option<u32>) -> Gate {
        let off = hold.map_or(NEVER, |hold| shape.attack as u64 + shape.decay as u64 + hold as u64);
        let mut gate = Gate { shape, off, n: 0, piece: Piece::flat(0.0, 0, 0) };
        gate.place();
        gate
    }

    /// Lets the note go at the frame it is at. A note already let go keeps its release.
    pub(super) fn let_go(&mut self) {
        if self.n < self.off {
            self.off = self.n;
            self.place();
        }
    }

    fn place(&mut self) {
        let Gate { shape, off, n, .. } = *self;
        self.piece = if n < off {
            let held = shape.held(n);
            Piece { end: held.end.min(off), ..held }
        } else if n - off < shape.release as u64 {
            Piece::line(shape.held(off).at(off), 0.0, off, shape.release)
        } else {
            Piece::flat(0.0, n, n)
        };
    }

    /// Has the note been let go and its release run out?
    pub(super) fn over(&self) -> bool {
        self.n >= self.piece.end
    }

    /// The level of each of the note's next frames, up to the one the note is over at.
    /// Each is there twice, once for each side of a stereo frame.
    pub(super) fn levels<'a>(&self, levels: &'a mut [[f32; 2]]) -> &'a [[f32; 2]] {
        let (mut gate, mut filled) = (*self, 0);
        while filled < levels.len() && !gate.over() {
            let run = (gate.piece.end - gate.n).min((levels.len() - filled) as u64) as usize;
            let (piece, levels) = (gate.piece, &mut levels[filled..filled + run]);
            if piece.slope == 0.0 {
                levels.fill([piece.from; 2]);
            } else {
                for (level, frames) in levels.iter_mut().zip((gate.n - piece.start) as i32..) {
                    *level = [piece.rise(frames); 2];
                }
            }
            filled += run;
            gate.advance(run);
        }
        &levels[..filled]
    }

    /// On by `frames` frames.
    pub(super) fn advance(&mut self, frames: usize) {
        self.n += frames as u64;
        self.place();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oscillator_read_to_a_frame_is_at_the_phase_jumped_to() {
        for wave in [Wave::Pulse { duty: 0.25 }, Wave::Triangle, Wave::Noise { short: false }, Wave::Noise { short: true }] {
            let tone = Tone { wave, hertz: 7_919.0 };
            let mut osc = Osc::new(&tone, 1.5, 48_000, Phase::START);
            for frames in 0..5_000u64 {
                let jumped = Phase::START.after(frames, osc.step);
                assert_eq!(osc.phase(), jumped, "{wave:?}, frame {frames}");
                assert_eq!(osc.pair(0, 0), Some([[osc.kernel.level(jumped); 2]; 2]), "{wave:?}, frame {frames}");
            }
        }
    }

    #[test]
    fn a_gate_walked_to_a_frame_is_the_gate_placed_there() {
        let shapes = [(0, 0, 1.0, 0), (5, 0, 1.0, 3), (0, 7, 0.25, 4), (4, 6, 0.5, 9), (3, 3, 0.0, 2)];
        for (attack, decay, sustain, release) in shapes {
            let shape = Shape { attack, decay, sustain, release };
            for hold in [None, Some(0), Some(1), Some(11)] {
                for let_go_at in [None, Some(0), Some(2), Some(8), Some(15), Some(40)] {
                    for block in [1, 3, 64] {
                        let (mut walked, mut n, mut heard) = (Gate::open(shape, hold), 0, Vec::new());
                        while n < 60 {
                            let frames = block.min((let_go_at.filter(|at| *at > n).unwrap_or(60) - n) as usize);
                            if let_go_at == Some(n) {
                                walked.let_go();
                            }
                            let mut levels = [[9.0; 2]; 64];
                            heard.extend(walked.levels(&mut levels[..frames]).iter().map(|level| {
                                assert_eq!(level[0], level[1]);
                                level[0]
                            }));
                            walked.advance(frames);
                            n += frames as u64;
                            let mut placed = Gate { n, ..walked };
                            placed.place();
                            assert_eq!(walked, placed, "{shape:?}, hold {hold:?}, let go at {let_go_at:?}, frame {n}");
                            assert_eq!(walked.over(), walked.levels(&mut [[0.0; 2]]).is_empty());
                        }
                        let mut frame_by_frame = Vec::new();
                        let mut gate = Gate::open(shape, hold);
                        for n in 0..60 {
                            if let_go_at == Some(n) {
                                gate.let_go();
                            }
                            if gate.over() {
                                break;
                            }
                            frame_by_frame.push(gate.piece.at(n));
                            gate = Gate { n: n + 1, ..gate };
                            gate.place();
                        }
                        assert_eq!(heard, frame_by_frame, "{shape:?}, hold {hold:?}, let go at {let_go_at:?}, blocks of {block}");
                        assert!(walked.over() || (hold.is_none() && let_go_at.is_none()), "{shape:?}, hold {hold:?}, let go at {let_go_at:?} never ended");
                    }
                }
            }
        }
    }
}
