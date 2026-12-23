//! Clips (SPEC.md section 18.5): the last seconds of play, drawn again away from the live
//! game and saved as one looping GIF, or as numbered PNG frames when a GIF cannot hold them.
//!
//! While `Engine::keep_clips` is active, the engine maintains a rolling ring of up to three
//! in-memory `WorldSave` checkpoints (CPU state + visuals-only GPU state captured via
//! non-blocking async readback, ADR-0004) and prunes older ticks from the shared `InputLog`.
//! When a clip is requested, a worker thread creates a fresh headless engine with its own
//! GPU device, runs the game's boot closure (`Init`) and any `Engine::setup`, loads the newest checkpoint at or
//! before the clip's first tick via `Engine::load_world`, and replays only the trailing
//! ticks from there (falling back seamlessly to tick-0 replay before the first checkpoint
//! covers the requested clip). It saves every second tick of the last seconds asked for.
//!
//! With a palette the clip is written as a GIF (`gif_file`), the palette its colour table;
//! without one, the frames stay as PNGs. With `ClipOptions::seamless` the clip ends where it
//! loops back to its first frame with the least jump.
//!
//! Off unless `Engine::keep_clips` was called; a game that never calls it records nothing,
//! allocates no checkpoint or GPU staging buffers, and pays one integer check per frame (rule R9).

use crate::engine::{Config, Engine, Game, Init, Setup};
use crate::input::{InputLog, Key};
use crate::save::WorldSave;
use crate::save::checkpoint::CheckpointRing;
use crate::sim_state::SimState;
use crate::user_dir::UserFiles;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

mod gif_file;

/// The key that saves a clip. The engine reads it once per displayed frame, also while the
/// game is paused by the time controls.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClipKeys {
    /// Saves a clip as long as the engine keeps (`Engine::keep_clips`).
    pub save: Key,
}

impl Default for ClipKeys {
    fn default() -> Self {
        ClipKeys { save: Key::F12 }
    }
}

/// How clips are written. `Engine::clips.options`; a clip takes the options in force when it
/// is asked for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClipOptions {
    /// How many times larger than the virtual size the GIF is drawn, each pixel a square of
    /// `scale` x `scale`: 3 by default. The PNG frames stay at the virtual size.
    pub scale: u32,
    /// Ends the clip so that it loops without a jump: among the frames of its last second,
    /// the one most like its first is found, and the clip ends on the frame before it, so
    /// that the first frame comes back where that one would have been. Off by default.
    pub seamless: bool,
    /// Keeps the numbered PNG frames beside the GIF. Off by default: a clip written as a GIF
    /// is the GIF alone. A clip that cannot be a GIF is always PNG frames.
    pub keep_frames: bool,
}

impl Default for ClipOptions {
    fn default() -> Self {
        ClipOptions { scale: 3, seamless: false, keep_frames: false }
    }
}

/// A clip that was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSaved {
    /// The clip's folder. It holds the GIF, `clip-NNN.gif` after the folder's name, and the
    /// PNG frames `0000.png`, `0001.png` and on, oldest first, when there is no GIF or
    /// `ClipOptions::keep_frames` keeps them.
    pub folder: PathBuf,
    /// The GIF, or why the clip was saved as PNG frames instead.
    pub gif: Result<PathBuf, String>,
    /// How many frames the clip has: one for every second tick.
    pub frames: u32,
    /// How many seconds the clip lasts.
    pub seconds: f32,
    /// How many seconds were asked for. More than `seconds` when the game had not run that
    /// long, or when it was more than the engine keeps.
    pub asked: f32,
}

/// How many displayed frames the line about a finished clip stays on screen.
const MESSAGE_FRAMES: u32 = 240;

/// The clips the engine keeps and draws. `Engine::clips` is always there; it does nothing
/// until `Engine::keep_clips` has been called.
pub struct Clips {
    /// The hotkey, or `None` for no hotkey: clips are then saved by calls only.
    pub keys: Option<ClipKeys>,
    /// Where clip folders are made: `clips` by default. A relative folder is beside the game
    /// when it runs in its source folder; anywhere else it is under the player's folder, and
    /// with no player folder the clip is refused.
    pub dir: PathBuf,
    pub(crate) refused: Option<String>,
    /// How clips are written.
    pub options: ClipOptions,
    /// The longest clip, in ticks; 0 while clips are off.
    kept: u64,
    /// This engine is drawing a clip for another: it keeps and draws none of its own.
    pub(crate) in_worker: bool,
    drawing: Option<Drawing>,
    /// The line about the last clip, and for how many more frames it is shown.
    message: String,
    message_frames: u32,
    /// How the last clip ended, until `Engine::wait_for_clip` takes it.
    last: Option<Result<ClipSaved, String>>,
    /// Whether the most recently started clip accelerated from a rolling `WorldSave` checkpoint.
    pub(crate) last_used_checkpoint: bool,
    /// The `WorldSave::played` tick of the checkpoint used by the most recently started clip.
    pub(crate) last_checkpoint_tick: Option<u64>,
}

/// A clip being drawn on its worker thread.
struct Drawing {
    worker: std::thread::JoinHandle<Result<Drawn, String>>,
    /// Frames saved so far, written by the worker.
    done: Arc<AtomicU32>,
    frames: u32,
    saved: ClipSaved,
}

impl Default for Clips {
    fn default() -> Self {
        Clips {
            keys: Some(ClipKeys::default()),
            dir: PathBuf::from("clips"),
            refused: None,
            options: ClipOptions::default(),
            kept: 0,
            in_worker: false,
            drawing: None,
            message: String::new(),
            message_frames: 0,
            last: None,
            last_used_checkpoint: false,
            last_checkpoint_tick: None,
        }
    }
}

pub(crate) trait ClipWorker {
    fn load_world(&mut self, cp: &WorldSave) -> Result<(), String>;
    fn play_input(&mut self, log: InputLog);
    fn played(&self) -> u64;
    fn tick_rate(&self) -> u32;
    fn palette(&self) -> Option<&crate::gfx::Palette>;
    fn read_final(&self) -> (u32, u32, Vec<u8>);
    fn render(&mut self);
    fn step(&mut self);
}

impl<G: Game> ClipWorker for crate::headless::HeadlessGame<G> {
    fn load_world(&mut self, cp: &WorldSave) -> Result<(), String> {
        self.engine.load_world(cp)
    }
    fn play_input(&mut self, log: InputLog) {
        self.engine.play_input(log);
    }
    fn played(&self) -> u64 {
        self.engine.sim.time.played()
    }
    fn tick_rate(&self) -> u32 {
        self.engine.sim.time.tick_rate
    }
    fn palette(&self) -> Option<&crate::gfx::Palette> {
        self.engine.renderer.palette()
    }
    fn read_final(&self) -> (u32, u32, Vec<u8>) {
        self.engine.renderer.read_final()
    }
    fn render(&mut self) {
        crate::headless::HeadlessGame::render(self);
    }
    fn step(&mut self) {
        crate::headless::HeadlessGame::step(self);
    }
}

pub(crate) type WorkerFactory = Box<dyn FnOnce(Config, UserFiles) -> Result<Box<dyn ClipWorker>, String> + Send + 'static>;

pub(crate) fn worker_factory<G: Game>(init: &Init<G>, setup: &Option<Setup<G>>) -> WorkerFactory {
    let init = Arc::clone(init);
    let setup = setup.clone();
    Box::new(move |cfg, files| {
        let mut h = crate::headless::HeadlessGame::<G>::with_audio_arc(&cfg, 1, crate::audio::Audio::silent(), files, init)?;
        let engine = &mut h.engine;
        engine.clips.in_worker = true;
        if let Some(setup) = &setup {
            setup(engine);
        }
        engine.timeline.disable_live_tools();
        engine.hot_reload.enabled = false;
        Ok(Box::new(h))
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn save_clip_parts(
    clips: &mut Clips,
    timeline: &crate::timeline::TimelineCore,
    checkpoints: &CheckpointRing,
    sim: &SimState,
    config: &Config,
    user_files: &UserFiles,
    make_worker: WorkerFactory,
    seconds: f32,
) -> Result<PathBuf, String> {
    let result = start_clip_parts(clips, timeline, checkpoints, sim, config, user_files, make_worker, seconds);
    if let Err(why) = &result {
        clips.message = format!("CLIP NOT SAVED: {why}");
        clips.message_frames = MESSAGE_FRAMES;
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn start_clip_parts(
    clips: &mut Clips,
    timeline: &crate::timeline::TimelineCore,
    checkpoints: &CheckpointRing,
    sim: &SimState,
    config: &Config,
    user_files: &UserFiles,
    make_worker: WorkerFactory,
    seconds: f32,
) -> Result<PathBuf, String> {
    if clips.in_worker {
        return Err("this engine is drawing a clip itself".into());
    }
    if clips.drawing.is_some() {
        return Err("another clip is being drawn".into());
    }
    if clips.kept == 0 {
        return Err("clips are off: call Engine::keep_clips first".into());
    }
    let log = timeline.input_log().ok_or("clips are off: call Engine::keep_clips first")?;
    let end = sim.time.played();
    if end == 0 {
        return Err("nothing has been played yet".into());
    }
    let rate = sim.time.tick_rate as f32;
    let asked = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    let ticks = ((asked * rate).round() as u64).clamp(1, clips.kept).min(end);
    // Every second tick, the last frame at the moment shown.
    let frames = ticks.div_ceil(2) as u32;
    let first = end - 2 * (frames as u64 - 1);

    // A ring's reach before the first frame, so that a rewind held in the clip finds in the
    // drawing engine's ring the snapshots it found in this one (`sync_clip_checkpoints`).
    let checkpoint = checkpoints
        .latest_at_or_before(first.saturating_sub(timeline.rewind_capacity()))
        .filter(|cp| log.start_tick() <= cp.played() && (cp.played() == end || log.end_tick() >= end))
        .cloned();

    let mut log = log.clone();
    log.drop_from(end);
    if let Some(cp) = &checkpoint {
        log.drop_before(cp.played());
    } else if log.start_tick() != 0 || log.seed().is_none() {
        return Err(format!("the input is recorded only from tick {}: call Engine::keep_clips before the first tick", log.start_tick()));
    }

    if let Some(why) = clips.refused.as_ref().filter(|_| clips.dir.is_relative()) {
        return Err(why.clone());
    }
    let folder = next_folder(&clips.dir)?;
    let (cfg, files, done) = (config.for_worker(), user_files.for_clip(), Arc::new(AtomicU32::new(0)));
    let (to, counter, options) = (folder.clone(), done.clone(), clips.options);
    let checkpoint_tick = checkpoint.as_ref().map(WorldSave::played);
    let worker = std::thread::Builder::new()
        .name("voidlith clip".into())
        .spawn(move || draw_clip(cfg, files, make_worker, checkpoint, log, first, end, options, &to, &counter))
        .map_err(|e| format!("the thread to draw it on could not start: {e}"))?;
    let saved = ClipSaved { folder: folder.clone(), gif: Err(String::new()), frames, seconds: frames as f32 * 2.0 / rate, asked };
    clips.drawing = Some(Drawing { worker, done, frames, saved });
    clips.last = None;
    clips.last_used_checkpoint = checkpoint_tick.is_some();
    clips.last_checkpoint_tick = checkpoint_tick;
    Ok(folder)
}

impl crate::engine::EngineHost<'_> {
    pub(crate) fn keep_clips(&mut self, seconds: u32) {
        if self.clips.in_worker {
            return;
        }
        if cfg!(target_arch = "wasm32") && seconds > 0 {
            eprintln!("voidlith: clips are not kept in a browser: a clip is drawn on a thread of its own");
            return;
        }
        self.clips.kept = seconds as u64 * self.sim.time.tick_rate as u64;
        self.timeline_core.set_clips_retention(seconds > 0, self.sim.time.tick_rate as usize * 60);
        self.sync_clip_checkpoints();
    }

    pub(crate) fn sync_clip_checkpoints(&mut self) {
        let ticks = if self.clips.kept > 0 { self.clips.kept + self.timeline_core.rewind_capacity() } else { 0 };
        self.checkpoints.set_clips_window(ticks, self.sim.time.played());
    }

    pub(crate) fn save_clip_with(&mut self, seconds: f32, make_worker: WorkerFactory) -> Result<PathBuf, String> {
        save_clip_parts(self.clips, self.timeline_core, self.checkpoints, self.sim, self.config, self.user_files, make_worker, seconds)
    }

    pub(crate) fn wait_for_clip(&mut self) -> Option<Result<ClipSaved, String>> {
        if let Some(drawing) = self.clips.drawing.take() {
            self.finish_clip(drawing);
        }
        self.clips.last.take()
    }

    fn finish_clip(&mut self, drawing: Drawing) {
        let Drawing { worker, frames, saved, .. } = drawing;
        let rate = self.sim.time.tick_rate as f32;
        let short = saved.seconds + 0.05 < saved.asked;
        let result = match worker.join() {
            Ok(Ok(d)) if d.drawn == frames => Ok(ClipSaved { gif: d.gif, frames: d.kept, seconds: d.kept as f32 * 2.0 / rate, ..saved }),
            Ok(Ok(d)) => Err(format!("{} frames were drawn, not {frames}", d.drawn)),
            Ok(Err(why)) => Err(why),
            Err(_) => Err("the thread drawing it panicked".into()),
        };
        self.clips.message = match &result {
            Ok(clip) => {
                let what = match &clip.gif {
                    Ok(gif) => gif.display().to_string(),
                    Err(why) => format!("{} as PNG frames, as {why}", clip.folder.display()),
                };
                if short {
                    format!("CLIP SAVED: {what} ({:.1} s of the {:.1} asked for, all there is)", clip.seconds, clip.asked)
                } else {
                    format!("CLIP SAVED: {what} ({:.1} s)", clip.seconds)
                }
            }
            Err(why) => format!("CLIP NOT SAVED: {why}"),
        };
        eprintln!("voidlith: {}", self.clips.message);
        self.clips.message_frames = MESSAGE_FRAMES;
        self.clips.last = Some(result);
    }

    pub(crate) fn clip_frame(&mut self, on_clip: &mut dyn FnMut(&mut Self, f32)) {
        if self.clips.drawing.as_ref().is_some_and(|d| d.worker.is_finished()) {
            let drawing = self.clips.drawing.take().expect("checked above");
            self.finish_clip(drawing);
        }
        self.clips.message_frames = self.clips.message_frames.saturating_sub(1);
        if let Some(keys) = self.clips.keys
            && self.clips.kept > 0
            && self.input.frame_pressed(keys.save)
        {
            let secs = self.clips.kept as f32 / self.sim.time.tick_rate as f32;
            on_clip(self, secs);
        }
    }

    pub(crate) fn clip_line(&self, out: &mut crate::gfx::frame::StackStr<160>) {
        use std::fmt::Write;
        if let Some((done, frames)) = self.clips.drawing.as_ref().map(|d| (d.done.load(Ordering::Relaxed).min(d.frames), d.frames)) {
            let _ = write!(out, "CLIP {}%", done * 100 / frames.max(1));
        } else if self.clips.message_frames > 0 {
            for c in self.clips.message.chars() {
                if !out.push(c) {
                    break;
                }
            }
        }
    }
}

impl<G: Game> Engine<G> {
    /// Keeps what clips of up to `seconds` seconds need (`save_clip`); 0 turns clips off.
    /// Maintains a rolling ring of up to three async `WorldSave` checkpoints and a bounded
    /// `InputLog` covering the clip window, so clip draw time and memory stay O(1) across long
    /// sessions while falling back to tick-0 replay before the first checkpoint completes.
    /// Set `Config::clip_seconds` before boot, or call this before the first tick. Not in a
    /// browser, which has no threads to draw one on.
    pub fn keep_clips(&mut self, seconds: u32) {
        self.host_mut().keep_clips(seconds);
    }

    /// Keeps checkpoints and input for clips: over the longest clip, and before it as many
    /// ticks as the gameplay rewind ring keeps (`keep_rewind`). A rewind held in a clip goes
    /// back through snapshots taken before the clip began, and the engine that draws the
    /// clip holds only those it played since its checkpoint. With clips off they keep none,
    /// whatever the rewind ring keeps.
    pub(crate) fn sync_clip_checkpoints(&mut self) {
        self.host_mut().sync_clip_checkpoints();
    }

    /// Are clips kept (`keep_clips`)?
    pub fn clips_kept(&self) -> bool {
        self.clips.kept > 0
    }

    /// Starts drawing a clip of the last `seconds` seconds, which ends at the moment shown,
    /// on a worker thread, and returns the folder it will be saved in. A clip longer than
    /// the game has run, or than `keep_clips` keeps, is as long as what there is, and
    /// `ClipSaved::asked` says what was asked for. The line on the debug layer shows its
    /// progress and then the folder; `wait_for_clip` waits for it. Fails with clips off,
    /// while another clip is being drawn, and before the first tick.
    pub fn save_clip(&mut self, seconds: f32) -> Result<PathBuf, String> {
        let factory = worker_factory(&self.init, &self.setup);
        self.host_mut().save_clip_with(seconds, factory)
    }

    /// The line the debug layer shows about the last clip: its folder, or why it was not
    /// saved. Empty before the first.
    pub fn clip_message(&self) -> &str {
        &self.clips.message
    }

    /// How far the clip being drawn has got: frames saved and frames in all. `None` while
    /// none is being drawn.
    pub fn clip_progress(&self) -> Option<(u32, u32)> {
        self.clips.drawing.as_ref().map(|d| (d.done.load(Ordering::Relaxed).min(d.frames), d.frames))
    }

    /// Waits until the clip being drawn is saved, and says how it ended: the clip, or why
    /// it could not be drawn. Without a clip being drawn, how the last one ended, once.
    pub fn wait_for_clip(&mut self) -> Option<Result<ClipSaved, String>> {
        self.host_mut().wait_for_clip()
    }
}

impl crate::engine::Ctx<'_> {
    /// Saves a clip of the last `seconds` seconds when this tick is over, as
    /// `Engine::save_clip` does. Needs `Engine::keep_clips`.
    pub fn save_clip(&mut self, seconds: f32) {
        *self.clip_request = Some(seconds);
    }
}

/// The first folder `clip-NNN` under `dir` that does not exist yet, made.
fn next_folder(dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for n in 1..10_000 {
        let folder = dir.join(format!("clip-{n:03}"));
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", folder.display())),
        }
    }
    Err(format!("{} holds 9,999 clips already", dir.display()))
}

/// What the worker drew: the frames, the frames the clip kept (fewer when it was made
/// seamless) and the GIF, or why there is none.
struct Drawn {
    drawn: u32,
    kept: u32,
    gif: Result<PathBuf, String>,
}

/// On the worker: makes the game again, optionally restores a rolling `WorldSave` checkpoint,
/// plays the recorded input up to the tick `end`, and saves the final image after every second
/// tick from `first` on, as PNG frames and into the GIF. Returns what was drawn.
#[allow(clippy::too_many_arguments)]
fn draw_clip(
    cfg: Config,
    files: UserFiles,
    make_worker: WorkerFactory,
    checkpoint: Option<WorldSave>,
    log: InputLog,
    first: u64,
    end: u64,
    options: ClipOptions,
    folder: &Path,
    done: &AtomicU32,
) -> Result<Drawn, String> {
    let mut h = make_worker(cfg, files)?;
    if let Some(cp) = &checkpoint {
        h.load_world(cp)?;
    }
    let replay_start = h.played();
    h.play_input(log);
    let rate = h.tick_rate();
    let name = folder.file_name().map_or("clip".into(), |n| n.to_string_lossy().into_owned());
    let gif_path = folder.join(format!("{name}.gif"));
    let mut gif: Option<Result<gif_file::GifFile, String>> = None;
    let window = if options.seamless { (rate / 2).max(1) as usize } else { 0 };
    let (mut first_frame, mut held) = (Vec::new(), std::collections::VecDeque::new());
    let (mut next, mut saved, mut steps) = (first, 0u32, 0u64);

    let mut capture = |h: &mut dyn ClipWorker, at: u64, next: &mut u64, saved: &mut u32| -> Result<(), String> {
        let (w, hgt, px) = h.read_final();
        crate::headless::save_png(folder.join(format!("{saved:04}.png")), w, hgt, &px)?;
        let gif = gif.get_or_insert_with(|| gif_file::GifFile::create(&gif_path, h.palette(), (w, hgt), options.scale.max(1), rate));
        if *saved == 0 {
            first_frame = px.clone();
        }
        held.push_back(px);
        while held.len() > window {
            let px = held.pop_front().expect("longer than the window");
            if let Ok(file) = gif
                && let Err(why) = file.push(&px)
            {
                *gif = Err(why);
            }
        }
        *saved += 1;
        done.store(*saved, Ordering::Relaxed);
        while *next <= at {
            *next += 2;
        }
        Ok(())
    };

    if checkpoint.is_some() && h.played() == next {
        h.render();
        let at = h.played();
        capture(&mut *h, at, &mut next, &mut saved)?;
    }

    let max_steps = end.saturating_sub(replay_start) * 8 + 600;
    while h.played() < end {
        h.step();
        steps += 1;
        let at = h.played();
        if at >= next {
            capture(&mut *h, at, &mut next, &mut saved)?;
        }
        if steps > max_steps {
            return Err(format!("the replay stopped at tick {at} of {end}"));
        }
    }
    // A seamless clip ends before the held frame most like its first: the last such frame,
    // so that the clip stays as long as it can. It keeps at least two frames.
    let held_from = saved as usize - held.len();
    let mut kept = saved;
    if options.seamless && saved >= 3 {
        let best = (held_from.max(2)..saved as usize).rev().min_by_key(|&j| gif_file::pixels_apart(&held[j - held_from], &first_frame));
        kept = best.map_or(saved, |j| j as u32);
    }
    let gif = match gif {
        Some(Ok(mut file)) => held.iter().take((kept as usize).saturating_sub(held_from)).try_for_each(|px| file.push(px)).and_then(|()| file.finish()),
        Some(Err(why)) => Err(why),
        None => Err("no frame was drawn".into()),
    };
    let gif = match gif {
        Ok(()) => Ok(gif_path),
        Err(why) => {
            let _ = std::fs::remove_file(&gif_path);
            Err(why)
        }
    };
    // The PNG frames past a seamless clip's end, and all of them beside a GIF unless kept.
    let from = if gif.is_ok() && !options.keep_frames { 0 } else { kept };
    for n in from..saved {
        std::fs::remove_file(folder.join(format!("{n:04}.png"))).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    Ok(Drawn { drawn: saved, kept, gif })
}
