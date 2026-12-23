//! The Autopilot: the Tech Demo playing itself. Like the Showcase's `Bot`, it sits outside
//! the game, looks at the world between ticks and presses keys through the normal input
//! path, so a replay of what it pressed plays out the same with nobody driving.
//!
//! Each set piece gives it a section (`SetPiece::pilot`), started fresh when the piece
//! begins. A section looks (`Sight`) and says what to press (`Hands`); the Autopilot turns
//! that into keys. Title cards and fades need no keys.
//!
//! This file also holds the headless run (`run`): the Autopilot from the opening title to
//! the end title, saving a picture of each named moment and the frame times of each phase,
//! and for the trailer every frame, the sound and a looping GIF of each set piece.
//! A window has no hook to press keys each frame, so `--autopilot` plays such a run's
//! recorded input in a window.

use super::journey::{Journey, PIECES, Phase};
use super::piece::{SetPiece, Stage};
use super::player::{VERBS, Verb};
use super::{Hourglass, headless_at, headless_with};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::actors::Actors;
use voidlith::audio::Audio;
use voidlith::engine::clips::ClipOptions;
use voidlith::input::InputLog;
use std::fmt::Write as _;
use std::time::Instant;

/// One set piece's part of the Autopilot. It is made when the piece begins and asked once
/// a frame, before the tick, what to press.
pub trait Section {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands);
}

/// What a section sees: the game and the world, as they are between ticks.
pub struct Sight<'a> {
    pub game: &'a Hourglass,
    pub actors: &'a Actors,
    pub world: &'a World,
    /// The tick about to be played.
    pub tick: u64,
}

impl Sight<'_> {
    pub fn stage(&self) -> &Stage {
        &self.game.stage
    }

    pub fn journey(&self) -> &Journey {
        &self.game.journey
    }

    /// The hero's body.
    pub fn hero(&self) -> Option<&Actor> {
        self.game.stage.hero.id.and_then(|id| self.actors.get(id))
    }

    /// The running piece, as its own type.
    pub fn piece<T: SetPiece>(&self) -> Option<&T> {
        self.game.journey.piece.as_ref().and_then(|p| p.as_any().downcast_ref::<T>())
    }

    /// Ticks since the piece began.
    pub fn ticks(&self) -> u64 {
        self.tick.saturating_sub(self.game.stage.began)
    }
}

/// What a section asks to press this frame. Everything not asked for is let go.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Hands {
    /// -1 walks left, 1 right, 0 stands.
    walk: i8,
    /// Verbs held down.
    held: u8,
}

impl Hands {
    /// Walks left (below 0), right (above 0), or stands (0).
    pub fn walk(&mut self, dir: f32) {
        self.walk = if dir > 0.0 {
            1
        } else if dir < 0.0 {
            -1
        } else {
            0
        };
    }

    /// Holds the verb's key down this frame. A held key presses once; to press again, let
    /// it go for a frame.
    pub fn hold(&mut self, verb: Verb) {
        if verb == Verb::Move {
            self.walk = 1;
        } else {
            self.held |= verb.bit();
        }
    }

    pub fn holds(&self, verb: Verb) -> bool {
        self.held & verb.bit() != 0
    }
}

/// The scripted player: the running piece's section.
#[derive(Default)]
pub struct Autopilot {
    section: Option<(usize, Box<dyn Section>)>,
}

impl Autopilot {
    /// Presses this frame's keys, for the tick `h.step()` plays next.
    pub fn drive(&mut self, h: &mut HeadlessGame<Hourglass>) {
        let game = &h.engine.game;
        let mut hands = Hands::default();
        if let Phase::Piece(i) = game.journey.phase
            && game.journey.next.is_none()
        {
            if self.section.as_ref().is_none_or(|(at, _)| *at != i) {
                self.section = Some((i, (PIECES[i].pilot)()));
            }
            let sight = Sight {
                game,
                actors: &h.engine.actors,
                world: &h.engine.world,
                tick: h.engine.time.tick,
            };
            if let Some((_, section)) = &mut self.section {
                section.drive(&sight, &mut hands);
            }
        }
        let input = &mut h.engine.input;
        input.set_key(Key::A, hands.walk < 0);
        input.set_key(Key::D, hands.walk > 0);
        for verb in VERBS.into_iter().filter(|&v| v != Verb::Move) {
            input.set_key(verb.key(), hands.holds(verb));
        }
    }
}

/// How long each phase's frames took, as the Showcase's run reports them: on the CPU, a
/// tick and the recording of its frame, and the mean GPU time of all passes.
#[derive(Debug, Default)]
pub struct FrameTimes {
    pub phases: Vec<PhaseTimes>,
}

/// One phase's frame times, in milliseconds. Its first frame sets it up while the fade
/// covers the picture (the run's first frame draws the opening piece set up by `init`), and
/// is kept apart from the frames of play.
#[derive(Clone, Copy, Debug)]
pub struct PhaseTimes {
    pub name: &'static str,
    /// Frames, the setup frame included (the end card sets nothing up: its first frame).
    pub frames: u32,
    /// The setup frame on the CPU.
    pub setup_ms: f64,
    /// The frames of play on the CPU: their sum and the worst.
    pub play_sum_ms: f64,
    pub play_worst_ms: f64,
    /// The mean GPU time of all the phase's frames.
    pub gpu_ms: f32,
}

impl PhaseTimes {
    /// The worst frame of play and the setup frame each fit in a sixtieth of a second with
    /// the GPU's mean.
    pub fn holds_60(&self) -> bool {
        self.setup_ms.max(self.play_worst_ms) + (self.gpu_ms as f64) < 1000.0 / 60.0
    }
}

impl FrameTimes {
    fn add(&mut self, h: &mut HeadlessGame<Hourglass>, ms: f64) {
        let name = h.engine.game.journey.phase_name();
        if self.phases.last().is_none_or(|p| p.name != name) {
            self.finish(h);
            self.phases.push(PhaseTimes { name, frames: 1, setup_ms: ms, play_sum_ms: 0.0, play_worst_ms: 0.0, gpu_ms: 0.0 });
            return;
        }
        let p = self.phases.last_mut().expect("pushed above");
        (p.frames, p.play_sum_ms, p.play_worst_ms) = (p.frames + 1, p.play_sum_ms + ms, p.play_worst_ms.max(ms));
    }

    /// Takes the GPU time of the phase being measured.
    fn finish(&mut self, h: &mut HeadlessGame<Hourglass>) {
        let renderer = &mut h.engine.renderer;
        renderer.flush_gpu_times();
        if let Some(p) = self.phases.last_mut() {
            p.gpu_ms = renderer.gpu_times.mean_total_ms();
        }
        renderer.gpu_times.reset();
    }

    /// One line a phase: frames, the setup frame, the mean and the worst frame of play on
    /// the CPU, the GPU's mean, and whether it holds 60 frames a second (`holds_60`).
    pub fn report(&self) -> String {
        let mut out = String::from("Frame times of the Autopilot run at 320 by 180: CPU, a tick and its frame; GPU, all passes; picture saves not counted.\n");
        for p in &self.phases {
            let holds = if p.holds_60() { "holds 60 frames a second" } else { "DOES NOT hold 60 frames a second" };
            let _ = writeln!(
                out,
                "{:<10} {:6} frames  setup {:6.2} ms  play: CPU mean {:6.2} ms, worst {:6.2} ms  GPU mean {:6.3} ms  {holds}",
                p.name,
                p.frames,
                p.setup_ms,
                p.play_sum_ms / (p.frames - 1).max(1) as f64,
                p.play_worst_ms,
                p.gpu_ms
            );
        }
        let frames: u32 = self.phases.iter().map(|p| p.frames).sum();
        let _ = writeln!(out, "In all {frames} frames, {}:{:02} at 60 frames a second.", frames / 3600, frames / 60 % 60);
        out
    }
}

/// What a run did.
pub struct Run {
    /// The end title was reached and read.
    pub finished: bool,
    /// The pieces played, in order.
    pub pieces: Vec<&'static str>,
    /// The pictures saved, by file name.
    pub pictures: Vec<String>,
    /// The state hash after every frame.
    pub hashes: Vec<u64>,
    /// Everything the Autopilot pressed, to replay.
    pub input: InputLog,
    pub times: FrameTimes,
    /// The frames a prompt was on screen in.
    pub prompt_frames: u32,
    /// The looping GIFs a run with `frames` saved, one a set piece, by path.
    pub gifs: Vec<String>,
}

/// The most frames a run takes before it is called stuck: eight minutes.
const LONGEST_RUN: u32 = 60 * 60 * 8;

/// Each set piece's striking moment, as (piece, moment): the trailer run saves a looping
/// GIF round each.
pub const CLIPS: [(&str, &str); 5] = [("clifftop", "tree_burning"), ("shaft", "cascade"), ("caverns", "flood"), ("forge", "forge_rewind"), ("dawn", "godrays")];
/// A GIF's seconds, and how many of them come after its moment.
const CLIP_SECONDS: u32 = 6;
const CLIP_AFTER: u32 = 3 * 60;
/// How many times larger than the view a GIF is drawn: 640 by 360.
const CLIP_SCALE: u32 = 2;
/// Sound frames a second in `hourglass.wav`: 800 a frame of the run.
const SOUND_RATE: u32 = 48_000;

/// Runs the Autopilot from the opening title (or from `start`, a piece's name) to the end
/// title. Saves a picture of every named moment in `pictures`, if given. With `frames`, it
/// is the trailer's run: it saves every frame there as `frame_<nnnnn>.png`, the sound it
/// played as `hourglass.wav`, and a looping GIF round each piece's striking moment
/// (`CLIPS`) as `hourglass_<piece>.gif`. The frames are the final picture, without the
/// overlay. Pictures are 320 by 180 with `frames`, and four times that without.
pub fn run(start: Option<&str>, pictures: Option<&str>, frames: Option<&str>) -> Result<Run, String> {
    let (audio, mut sound) = match frames {
        Some(_) => {
            let (audio, output) = Audio::offline(SOUND_RATE);
            (audio, Some((output, Vec::<i16>::new())))
        }
        None => (Audio::silent(), None),
    };
    let mut h = headless_with(start, if frames.is_some() { 1 } else { 4 }, true, audio)?;
    h.engine.renderer.settings.gpu_timings = true;
    h.engine.record_input(LONGEST_RUN as usize);
    if let Some(dir) = frames {
        h.engine.keep_clips(CLIP_SECONDS);
        h.engine.clips.dir = format!("{dir}/clips").into();
        h.engine.clips.options = ClipOptions { scale: CLIP_SCALE, seamless: true, keep_frames: false };
    }
    let mut pilot = Autopilot::default();
    let mut run = Run {
        finished: false,
        pieces: Vec::new(),
        pictures: Vec::new(),
        hashes: Vec::new(),
        input: InputLog::default(),
        times: FrameTimes::default(),
        prompt_frames: 0,
        gifs: Vec::new(),
    };
    let mut shots = 0u32;
    // The frame to save the next GIF at, and its piece.
    let mut clip: Option<(u32, &str)> = None;
    for frame in 0..LONGEST_RUN {
        pilot.drive(&mut h);
        let began = Instant::now();
        h.step();
        let ms = began.elapsed().as_secs_f64() * 1000.0;
        run.times.add(&mut h, ms);
        if let Some((output, heard)) = &mut sound {
            let mut step = [0.0f32; (SOUND_RATE / 60 * 2) as usize];
            output.render(&mut step);
            heard.extend(step.iter().map(|s| (s.clamp(-1.0, 1.0) * 32_767.0) as i16));
        }
        let game = &h.engine.game;
        run.hashes.push(super::state_hash(&h));
        if let Phase::Piece(i) = game.journey.phase
            && run.pieces.last() != Some(&PIECES[i].name)
        {
            run.pieces.push(PIECES[i].name);
        }
        if game.prompt_on_screen().is_some() {
            run.prompt_frames += 1;
        }
        if let Some(dir) = frames {
            // The picture as the game draws it, without the overlay: the debug layer's line
            // about each GIF saved would show for four seconds. The title cards are in the
            // world, and the Autopilot hides the prompts.
            h.save_final(format!("{dir}/frame_{frame:05}.png"))?;
        }
        for &(phase, moment) in &h.engine.game.stage.moments {
            let name = format!("hourglass_{shots:02}_{phase}_{moment}.png");
            if let Some(dir) = pictures {
                h.save_output(format!("{dir}/{name}"))?;
            }
            run.pictures.push(name);
            shots += 1;
            if let Some(&(piece, _)) = CLIPS.iter().find(|c| **c == (phase, moment)) {
                clip = Some((frame + CLIP_AFTER, piece));
            }
        }
        if let (Some(dir), Some((at, piece))) = (frames, clip)
            && at == frame
        {
            clip = None;
            run.gifs.push(save_gif(&mut h, dir, piece)?);
        }
        if h.engine.game.journey.finished(h.engine.time.tick) {
            run.finished = true;
            break;
        }
    }
    run.times.finish(&mut h);
    run.input = h.engine.stop_recording().ok_or("the run recorded no input")?;
    if let Some(dir) = pictures {
        std::fs::write(format!("{dir}/hourglass_frame_times.txt"), run.times.report()).map_err(|e| format!("{dir}: {e}"))?;
    }
    if let (Some(dir), Some((_, heard))) = (frames, &sound) {
        std::fs::write(format!("{dir}/hourglass.wav"), wav(heard)).map_err(|e| format!("{dir}: {e}"))?;
    }
    Ok(run)
}

/// Saves a looping GIF of the last `CLIP_SECONDS` as `<dir>/hourglass_<piece>.gif`, and
/// waits for it.
fn save_gif(h: &mut HeadlessGame<Hourglass>, dir: &str, piece: &str) -> Result<String, String> {
    let clip = super::save_clip(h, CLIP_SECONDS as f32)?;
    let gif = clip.gif.map_err(|why| format!("the {piece} clip is no GIF: {why}"))?;
    let to = format!("{dir}/hourglass_{piece}.gif");
    std::fs::rename(&gif, &to).map_err(|e| format!("{to}: {e}"))?;
    std::fs::remove_dir_all(&clip.folder).map_err(|e| format!("{}: {e}", clip.folder.display()))?;
    Ok(to)
}

/// A WAV file of 16-bit stereo samples at `SOUND_RATE`.
fn wav(stereo: &[i16]) -> Vec<u8> {
    let bytes = stereo.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    // The format: 16 bytes long, PCM, two channels, the rate, bytes a second, bytes a frame, bits.
    for part in [16u32.to_le_bytes(), [1, 0, 2, 0], SOUND_RATE.to_le_bytes(), (SOUND_RATE * 4).to_le_bytes(), [4, 0, 16, 0]] {
        out.extend_from_slice(&part);
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in stereo {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Plays recorded input with nobody driving, from where `run` began, and returns the state
/// hash after every frame.
pub fn replay(start: Option<&str>, input: InputLog) -> Result<Vec<u64>, String> {
    let mut h = headless_at(start, 1, true)?;
    let frames = input.len();
    h.engine.play_input(input);
    let mut hashes = Vec::with_capacity(frames);
    while h.engine.playing_input() {
        h.step();
        hashes.push(super::state_hash(&h));
    }
    Ok(hashes)
}
