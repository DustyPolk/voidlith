//! Hourglass: the engine's Tech Demo. A miner carries a cracked hourglass down
//! through a mountain and back up at dawn, through five set pieces joined by fades: the
//! Clifftop, the Shaft, the Drowned Caverns, the Forge and Dawn. Holding the hourglass
//! turns time back up to ten seconds. Nothing kills the miner.
//!
//!   A / D or arrows  move     Space or Up  jump     J or X  dig     K or C  throw a bomb
//!   R  hold the hourglass: time goes back while it is held, up to ten seconds
//!   Gamepad: left stick or d-pad to move, the lower face button to jump, the left one to
//!   dig, the right one to throw, the left shoulder button to hold the hourglass.
//!   A prompt names a verb's keys or buttons, whichever were used last, the first time a
//!   set piece needs it.
//!
//! Run:                   cargo run --release --example hourglass
//! Begin in a set piece:  cargo run --release --example hourglass -- --piece shaft
//!                        (clifftop, shaft, caverns, forge or dawn)
//! The Autopilot, no window, a picture of every striking moment and the frame times:
//!                        cargo run --release --example hourglass -- --headless <directory>
//! The same, every frame as a 320 by 180 PNG, for the trailer, with the sound it played
//! (`hourglass.wav`) and a looping GIF of each set piece's striking moment:
//!                        cargo run --release --example hourglass -- --frames <directory>
//!                        (`scripts/hourglass-trailer.sh <directory>` makes the MP4 from them)
//! The Autopilot in a window (it plays headless first, then the window plays its input):
//!                        cargo run --release --example hourglass -- --autopilot
//!
//! The files: `journey.rs` orders the set pieces, `piece.rs` is the interface each
//! implements, `player.rs` the hero, `prompts.rs` the key prompts, `autopilot.rs` the
//! Autopilot and the headless run, `art.rs` every asset path; one file a set piece.

pub mod art;
pub mod autopilot;
pub mod caverns;
pub mod clifftop;
pub mod forge;
pub mod journey;
pub mod piece;
pub mod player;
pub mod prompts;
pub mod shaft;
pub mod tiled;

use journey::{Journey, PIECES};
use piece::Stage;
use player::Verb;
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::audio::{Audio, MaterialSounds};
use voidlith::engine::clips::ClipSaved;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The view: every set piece renders at 320 by 180.
pub const W: u32 = 320;
pub const H: u32 = 180;
/// The volume of everything the demo plays.
const MASTER_VOLUME: f32 = 0.6;
/// How far back the hourglass reaches: ten seconds, and the tick it starts from.
pub const REWIND_TICKS: usize = 601;
const NO_PIECE: usize = usize::MAX;

pub fn config() -> Config {
    let mut cfg = Config::new("Hourglass").pixel_art(W, H).rewind_ticks(REWIND_TICKS);
    cfg.window_scale = 4;
    cfg.seed = 1;
    cfg.show_stats = false;
    cfg
}

#[derive(Clone)]
pub struct Hourglass {
    pub journey: Journey,
    pub stage: Stage,
    /// The Autopilot drives: the prompts are hidden. Set by whoever runs the Autopilot.
    pub autopilot: bool,
    /// Per-instance piece index used by clip worker re-instantiation so a clip taken in a later
    /// piece boots into that piece (with its tile maps and sheets loaded) before loading its
    /// WorldSave checkpoint, without any global static state.
    clip_start: Arc<AtomicUsize>,
}

impl Hourglass {
    pub fn new(ctx: &mut Ctx, start: Option<usize>, autopilot: bool, clip_start: Arc<AtomicUsize>) -> Self {
        player::bind(ctx.input);
        let pieces: Vec<_> = PIECES.iter().map(|p| (p.name, p.art)).collect();
        let art = art::Art::load(ctx, &pieces);
        ctx.audio.materials = MaterialSounds::made();
        // Headroom: the mixer clips at full scale, and the tree's thunder, the dam's burst
        // and the cave-in each went over it at full volume.
        ctx.audio.set_master_volume(MASTER_VOLUME);
        // Dug and blasted rock comes back when time is turned back. The Forge's cave-in
        // moves the most: about a million pixel changes in the ten seconds kept.
        ctx.world.keep_edits(1 << 21);
        let stage = Stage::new(art, Vec2::new(W as f32, H as f32));
        let journey = Journey::begin(ctx, start);
        Hourglass { journey, stage, autopilot, clip_start }
    }

    /// The prompt on screen and how opaque, as `draw` shows it.
    pub fn prompt_on_screen(&self) -> Option<(Verb, f32)> {
        self.stage.prompts.on_screen(self.stage.tick, self.autopilot)
    }
}

fn make_init(start: Option<usize>, autopilot: bool) -> impl Fn(&mut Ctx) -> Hourglass + Send + Sync + 'static {
    let clip_start = Arc::new(AtomicUsize::new(start.unwrap_or(NO_PIECE)));
    move |ctx| {
        let piece = Some(clip_start.load(Ordering::Relaxed)).filter(|&i| i != NO_PIECE);
        Hourglass::new(ctx, piece, autopilot, Arc::clone(&clip_start))
    }
}

impl Game for Hourglass {

    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_pressed(Key::Escape) {
            ctx.time.quit();
        }
        self.journey.tick(ctx, &mut self.stage);
    }

    fn level_entered(&mut self, ctx: &mut Ctx) {
        self.journey.level_entered(ctx, &mut self.stage);
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        self.journey.while_rewinding(ctx, &self.stage);
    }

    fn rewound(&mut self, before: &Self) {
        // What a rewind does not take back: the whoosh playing, the hourglass's count, and
        // the prompts already shown.
        self.journey.rewound(&before.journey);
        self.stage.prompts = before.stage.prompts;
        self.autopilot = before.autopilot;
        // The moments of the tick shown were photographed when it was played; a step back is
        // no tick of play, and has only the moment the piece names for it, if any.
        self.stage.moments.clear();
        if let Some(name) = self.journey.piece.as_mut().and_then(|p| p.rewound_moment()) {
            self.stage.moment(name);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        self.journey.draw(frame, &self.stage, self.autopilot);
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let save = GameSave {
            journey: self.journey.to_save()?,
            stage: self.stage.to_save(),
            autopilot: self.autopilot,
        };
        Ok(Some(voidlith::save::to_json(&save)?))
    }

    fn load_state(&mut self, _game_version: &str, bytes: &[u8]) -> Result<(), String> {
        let save: GameSave = voidlith::save::from_json(bytes)?;
        let mut journey = self.journey.clone();
        let mut stage = self.stage.clone();
        journey.load_save(save.journey, &mut stage)?;
        stage.load_save(save.stage);
        (self.journey, self.stage, self.autopilot) = (journey, stage, save.autopilot);
        Ok(())
    }
}

/// What a save of the world keeps of the game's own state.
#[derive(Serialize, Deserialize)]
struct GameSave {
    journey: journey::JourneySave,
    stage: piece::StageSave,
    autopilot: bool,
}

/// The piece of that name, or an error that says there is none.
fn piece_arg(start: Option<&str>) -> Result<Option<usize>, String> {
    start.map(|name| journey::piece_named(name).ok_or_else(|| format!("no set piece is called {name}"))).transpose()
}

/// The game with no window, at `scale` times the view, begun in the piece named `start`
/// or at the opening title, with the hourglass's rewind kept.
pub fn headless_at(start: Option<&str>, scale: u32, autopilot: bool) -> Result<HeadlessGame<Hourglass>, String> {
    headless_with(start, scale, autopilot, Audio::silent())
}

/// `headless_at` with an `Audio` made beforehand: one from `Audio::offline` lets the
/// trailer run hear what the demo plays.
pub fn headless_with(start: Option<&str>, scale: u32, autopilot: bool, audio: Audio) -> Result<HeadlessGame<Hourglass>, String> {
    let piece = piece_arg(start)?;
    HeadlessGame::with_audio(&config(), scale, audio, make_init(piece, autopilot))
}

/// Saves a clip of the last `seconds` (`Engine::save_clip`) and waits for it. The clip is
/// drawn by a fresh game on a worker thread, which loads a save of the world taken in the
/// running piece; a save loads only into a game with the same tile maps and sprite sheets
/// (the Forge keeps a map and piece sheets), so the fresh game begins in the running piece.
pub fn save_clip(h: &mut HeadlessGame<Hourglass>, seconds: f32) -> Result<ClipSaved, String> {
    let running = match h.engine.game.journey.phase {
        journey::Phase::Piece(i) => i,
        journey::Phase::End => PIECES.len() - 1,
    };
    h.engine.game.clip_start.store(running, Ordering::Relaxed);
    h.engine.save_clip(seconds)?;
    h.engine.wait_for_clip().ok_or("no clip was drawn")?
}

/// The game with no window at the opening title, played by a person.
pub fn headless() -> Result<HeadlessGame<Hourglass>, String> {
    headless_at(None, 1, false)
}

/// One number for the state of the whole demo: the engine's, the journey's, the piece's and
/// the hero's. Presentation (prompts, the Autopilot flag, sounds) is left out.
pub fn state_hash(h: &HeadlessGame<Hourglass>) -> u64 {
    let g = &h.engine.game;
    let mut hash = StateHash::new();
    hash.write_pod(&[h.engine.state_hash(), g.stage.began]);
    hash.write_pod(&[g.stage.cam.center(), g.stage.cam.prev()]);
    g.stage.hero.hash_into(&mut hash);
    g.journey.hash_into(&mut hash);
    hash.finish()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).map(|i| args.get(i + 1).map_or(".", String::as_str));
    let start = after("--piece");
    let result = if let Some(dir) = after("--headless") {
        autopilot::run(start, Some(dir), None).and_then(|run| report(dir, &run))
    } else if let Some(dir) = after("--frames") {
        autopilot::run(start, Some(dir), Some(dir)).and_then(|run| report(dir, &run))
    } else if args.iter().any(|a| a == "--autopilot") {
        // A window has no hook to press keys each frame: the Autopilot plays headless first,
        // and the window plays back what it pressed.
        autopilot::run(start, None, None).and_then(|run| {
            let piece = piece_arg(start)?;
            voidlith::run(config().replay_input(run.input), make_init(piece, true))
        })
    } else {
        piece_arg(start).and_then(|piece| voidlith::run(config(), make_init(piece, false)))
    };
    if let Err(e) = result {
        eprintln!("hourglass failed: {e}");
        std::process::exit(1);
    }
}

/// Prints what a headless run did.
fn report(dir: &str, run: &autopilot::Run) -> Result<(), String> {
    print!("{}", run.times.report());
    println!("hourglass: played {}; {} pictures in {dir}", run.pieces.join(", "), run.pictures.len());
    if run.finished { Ok(()) } else { Err("the Autopilot did not reach the end title".into()) }
}
