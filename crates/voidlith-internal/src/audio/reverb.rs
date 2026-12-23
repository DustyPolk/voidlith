//! The mixer's reverb (SPEC.md section 16.3): the sound of a room, as a tail after every
//! sound. Four comb filters side by side and two all-pass filters after them, for each
//! side, after Schroeder and the public-domain Freeverb. Like the rest of the mixer it
//! takes its memory when it is made and never allocates, frees or locks.

/// The lengths of the delay lines at 44,100 frames a second: numbers with no common
/// factors, so that their echoes do not line up.
const COMBS: [usize; 4] = [1116, 1277, 1422, 1557];
const ALLPASSES: [usize; 2] = [556, 341];
/// The right side's lines are this much longer, which makes the tail wide.
const SPREAD: usize = 23;
/// How much of each echo's high end is lost on the way round: walls soak up treble.
const DAMP: f32 = 0.3;
/// A tail whose loudest sample is below this has died away.
const SILENCE: f32 = 1e-6;

struct Comb {
    line: Box<[f32]>,
    at: usize,
    /// How much of what comes out goes back in. Set from the length of the tail.
    feedback: f32,
    damped: f32,
}

impl Comb {
    fn step(&mut self, input: f32) -> f32 {
        let out = self.line[self.at];
        self.damped = out * (1.0 - DAMP) + self.damped * DAMP;
        self.line[self.at] = input + self.damped * self.feedback;
        self.at = if self.at + 1 == self.line.len() { 0 } else { self.at + 1 };
        out
    }
}

struct Allpass {
    line: Box<[f32]>,
    at: usize,
}

impl Allpass {
    fn step(&mut self, input: f32) -> f32 {
        let held = self.line[self.at];
        self.line[self.at] = input + held * 0.5;
        self.at = if self.at + 1 == self.line.len() { 0 } else { self.at + 1 };
        held - input
    }
}

pub(super) struct Reverb {
    rate: f32,
    /// Left, then right.
    combs: [[Comb; 4]; 2],
    allpasses: [[Allpass; 2]; 2],
    /// How much of the reverb is heard: as it is now, and where it is heading.
    wet: f32,
    target: f32,
    /// Nothing is in the delay lines, so there is nothing to work out.
    settled: bool,
}

impl Reverb {
    pub fn new(rate: u32) -> Reverb {
        let rate = rate as f32;
        let line = |frames: usize, side: usize| vec![0.0f32; (((frames + side * SPREAD) as f32 * rate / 44_100.0).round() as usize).max(1)].into_boxed_slice();
        let side = |side: usize| {
            (
                COMBS.map(|frames| Comb { line: line(frames, side), at: 0, feedback: 0.0, damped: 0.0 }),
                ALLPASSES.map(|frames| Allpass { line: line(frames, side), at: 0 }),
            )
        };
        let ((left_combs, left_allpasses), (right_combs, right_allpasses)) = (side(0), side(1));
        let mut reverb = Reverb { rate, combs: [left_combs, right_combs], allpasses: [left_allpasses, right_allpasses], wet: 0.0, target: 0.0, settled: true };
        reverb.set(0.0, 1.0);
        reverb
    }

    /// How much of the reverb is heard, from 0 to 1, and how long a sound takes to die
    /// away in it: the seconds in which the tail falls by 60 decibels.
    pub fn set(&mut self, amount: f32, seconds: f32) {
        self.target = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { self.target };
        if seconds.is_finite() {
            let seconds = seconds.clamp(0.1, 10.0);
            for comb in self.combs.iter_mut().flatten() {
                // Once round a line of this length must take off its share of the 60 decibels.
                comb.feedback = 10f32.powf(-3.0 * comb.line.len() as f32 / (self.rate * seconds));
            }
        }
    }

    /// Is the reverb to be fed: is it heard, or still fading away?
    pub fn on(&self) -> bool {
        self.target > 0.0 || self.wet > 0.0
    }

    /// Is there anything in the delay lines to work out?
    pub fn running(&self) -> bool {
        !self.settled
    }

    fn clear(&mut self) {
        for comb in self.combs.iter_mut().flatten() {
            comb.line.fill(0.0);
            comb.damped = 0.0;
        }
        for allpass in self.allpasses.iter_mut().flatten() {
            allpass.line.fill(0.0);
        }
        self.settled = true;
    }

    /// Feeds the reverb one sample per frame of `out` and adds what comes out of it to
    /// `out`. `ramp` is the most the amount heard may change per frame. With the amount
    /// at zero, or with nothing fed and the tail died away, this does nothing.
    pub fn process(&mut self, feed: &[f32], out: &mut [f32], ramp: f32) {
        if !self.on() {
            return;
        }
        let fed = feed.iter().any(|&sample| sample != 0.0);
        if self.settled && !fed {
            // Silence in, silence out: the amount can be where it is going at once.
            self.wet = self.target;
            return;
        }
        self.settled = false;
        let mut loudest = 0.0f32;
        for (frame, &input) in out.as_chunks_mut::<2>().0.iter_mut().zip(feed) {
            self.wet += (self.target - self.wet).clamp(-ramp, ramp);
            for ((out, combs), allpasses) in frame.iter_mut().zip(&mut self.combs).zip(&mut self.allpasses) {
                let mut echo = combs.iter_mut().map(|comb| comb.step(input)).sum::<f32>() * 0.25;
                for allpass in allpasses {
                    echo = allpass.step(echo);
                }
                loudest = loudest.max(echo.abs());
                *out += echo * self.wet;
            }
        }
        // The tail has died away, or the reverb was turned off and has faded: empty the
        // lines, so that the next sound starts in a silent room and no time is spent here.
        if (!fed && loudest < SILENCE) || !self.on() {
            self.clear();
        }
    }
}
