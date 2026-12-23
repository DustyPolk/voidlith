//! The journey: the five set pieces in order, with the opening title card over the first
//! seconds of the first and the end title card over the last one's final shot. Each change
//! between pieces is a fade (`Transition`), with the world swapped while the picture is
//! black and the music cross-faded; there are no menus. A piece can be started directly
//! (`--piece <name>`), and the journey goes on from there to the end.
//!
//! Each piece's map is an engine Level (`Ctx::enter_level`), entered at the piece's entry
//! point at half way through the fade. The engine removes the last piece's tile maps,
//! terrain, actors, lights and the rest; the journey sets the piece up in `level_entered`.
//! The hourglass reaches back through the running piece and never into the one before: the
//! engine's rewind stops at a level's entry.

use super::art;
use super::autopilot::Section;
use super::caverns::Caverns;
use super::clifftop::{Clifftop, Dawn};
use super::forge::Forge;
use super::piece::{Past, SetPiece, Stage, rock_breaks_on_actors};
use super::player::Verb;
use super::shaft::Shaft;
use voidlith::prelude::*;
use voidlith::audio::{Bus, VoiceId};
use voidlith::gfx::font::Align;
use voidlith::gfx::rich_text::RichTextStyle;
use voidlith::sim::transition::Transition;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};

/// A set piece as the journey knows it: its name, and how to make it and its Autopilot.
#[derive(Copy, Clone)]
pub struct Entry {
    /// The name used by `--piece`, in pictures and in the music's name.
    pub name: &'static str,
    pub make: fn(&mut Ctx, &mut Stage, &Past) -> Box<dyn SetPiece>,
    pub moments: fn() -> &'static [&'static str],
    pub warm: fn(),
    pub pilot: fn() -> Box<dyn Section>,
    pub load: LoadPiece,
    pub art: art::PieceArt,
}

/// Makes a piece again from what its `save` wrote.
pub type LoadPiece = fn(&[u8]) -> Result<Box<dyn SetPiece>, String>;

/// The entry for a piece of type `T`: one line in `PIECES` registers a piece.
pub const fn entry<T: SetPiece>(name: &'static str, art: art::PieceArt) -> Entry {
    fn make<T: SetPiece>(ctx: &mut Ctx, stage: &mut Stage, past: &Past) -> Box<dyn SetPiece> {
        Box::new(T::setup(ctx, stage, past))
    }
    fn load<T: SetPiece>(bytes: &[u8]) -> Result<Box<dyn SetPiece>, String> {
        Ok(Box::new(T::load(bytes)?))
    }
    Entry {
        name,
        make: make::<T>,
        moments: T::moments,
        warm: T::warm,
        pilot: T::pilot,
        load: load::<T>,
        art,
    }
}

/// The set pieces, in the order they are played.
pub const PIECES: [Entry; 5] = [
    entry::<Clifftop>("clifftop", art::CLIFFTOP),
    entry::<Shaft>("shaft", art::SHAFT),
    entry::<Caverns>("caverns", art::CAVERNS),
    entry::<Forge>("forge", art::FORGE),
    entry::<Dawn>("dawn", art::DAWN),
];

/// The piece of that name, as `--piece` takes it.
pub fn piece_named(name: &str) -> Option<usize> {
    PIECES.iter().position(|p| p.name == name)
}

/// Where the journey is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Playing the set piece `PIECES[i]`. The first opens under the opening title card.
    Piece(usize),
    /// The end title card, over the last piece's final shot, which plays on under it.
    End,
}

/// The fade between phases: ticks to black, held black, back.
const FADE_TICKS: u32 = 30;
const FADE_HOLD: u32 = 10;
/// Seconds the music takes to cross-fade.
const CROSSFADE: f32 = 1.5;
/// Ticks a title card takes for each letter it types, and stays after the last.
const TYPE_TICKS: u64 = 4;
const CARD_STAYS: u64 = 150;
/// How loud the music plays while time goes back: the effects fall silent (the engine
/// pauses their bus), the music ducks, and the reversed whoosh plays.
const MUSIC_DUCKED: f32 = 0.35;
/// Ticks into a piece at which the headless run photographs it as it arrives.
pub const ARRIVE_TICKS: u64 = 90;

/// The cards' words: a line in the title font, and a smaller line under it.
const OPENING: (&str, &str) = ("{wave}HOURGLASS{/}", "A TECH DEMO");
const ENDING: (&str, &str) = ("VOIDLITH", "THANK YOU FOR PLAYING");
/// How far down the view each card's big line stands: the opening over the storm, the
/// ending high in the sky.
const OPENING_TOP: f32 = 70.0;
const ENDING_TOP: f32 = 22.0;
/// How far left of the middle the ending stands, clear of the sun rising behind the tree.
const ENDING_LEFT: f32 = 84.0;
const FADE_TICKS_PER_LETTER: u64 = 2;

fn card_fade_ticks() -> u64 {
    card_ticks(OPENING) / TYPE_TICKS * FADE_TICKS_PER_LETTER
}

fn card_fade_from() -> u64 {
    card_ticks(OPENING) + CARD_STAYS
}

/// Ticks into the first piece at which the opening title card has gone: its pilot waits
/// for it.
pub fn opening_card_ticks() -> u64 {
    card_fade_from() + card_fade_ticks()
}

#[derive(Clone)]
pub struct Journey {
    pub phase: Phase,
    /// The piece being played, in `Phase::Piece`.
    pub piece: Option<Box<dyn SetPiece>>,
    pub past: Past,
    /// The tick the phase began.
    pub since: u64,
    /// Where the fade that is running leads.
    pub next: Option<usize>,
    /// The hourglass reached the start of the piece and has been held since.
    pub spent: bool,
    /// The hourglass's whoosh while time goes back. Carried across a rewind.
    pub whoosh: Option<VoiceId>,
    /// How many times the hourglass was turned. Carried across a rewind, so not hashed.
    pub turns: u32,
    pub fading_card_at: Option<Vec2>,
}

impl Journey {
    /// A journey at its first piece, or, with `start`, in that piece.
    pub fn begin(ctx: &mut Ctx, start: Option<usize>) -> Journey {
        let mut journey = Journey {
            phase: Phase::Piece(0),
            piece: None,
            past: Past::default(),
            since: 0,
            next: None,
            spent: false,
            whoosh: None,
            turns: 0,
            fading_card_at: None,
        };
        journey.enter(ctx, start.unwrap_or(0));
        journey
    }

    /// The end card has been read: the run is over.
    pub fn finished(&self, tick: u64) -> bool {
        self.phase == Phase::End && tick >= self.since + card_ticks(ENDING) + CARD_STAYS
    }

    /// The name of the phase, for pictures and frame times.
    pub fn phase_name(&self) -> &'static str {
        match self.phase {
            Phase::Piece(i) => PIECES[i].name,
            Phase::End => "end",
        }
    }

    /// One tick of the journey and of whatever it is in.
    pub fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        stage.tick = ctx.time.tick;
        stage.moments.clear();
        if ctx.fx.transition_half_way()
            && let Some(next) = self.next.take()
        {
            self.enter(ctx, next);
        }
        let ticks = stage.tick - self.since;
        match self.phase {
            Phase::End => {
                if ticks == card_ticks(ENDING) + 20 {
                    stage.moments.push(("end", "card"));
                }
                // The last piece's final shot plays on under the card, with nobody playing.
                let art = stage.art;
                stage.hero.tick(ctx, &art, &stage.hazards);
                if let Some(piece) = self.piece.as_mut() {
                    piece.tick(ctx, stage);
                }
                stage.cam.hold();
            }
            Phase::Piece(i) => {
                if i == 0 && ticks == card_ticks(OPENING) + 20 {
                    stage.moments.push(("title", "card"));
                }
                let art = stage.art;
                let used = stage.hero.tick(ctx, &art, &stage.hazards);
                rock_breaks_on_actors(ctx, stage);
                let held = ctx.input.down(Verb::Hourglass.action());
                self.spent &= held;
                let turning = held && self.can_turn_back(ctx, stage);
                stage.prompts.tick(stage.tick, used | if turning { Verb::Hourglass.bit() } else { 0 });
                if turning {
                    ctx.time.rewinding(true);
                    self.turns += 1;
                }
                // Between asking for a piece's level and its entry, at the end of the tick, there is no piece.
                if let Some(piece) = self.piece.as_mut() {
                    piece.tick(ctx, stage);
                }
                if stage.ticks() == ARRIVE_TICKS {
                    stage.moments.push((PIECES[i].name, "arrive"));
                }
                if let Some(at) = stage.hero.id.and_then(|id| ctx.actors.get(id)).map(|a| a.pos) {
                    stage.cam.follow(at, None);
                } else {
                    stage.cam.hold();
                }
                if self.next.is_none() && self.piece.as_ref().is_some_and(|p| p.done(stage)) {
                    if i + 1 < PIECES.len() {
                        self.go(ctx, i + 1);
                    } else {
                        // No fade: the end card comes up over the last piece's final shot.
                        (self.phase, self.since) = (Phase::End, ctx.time.tick);
                    }
                }
            }
        }
        if ctx.time.is_rewinding()
            && self.whoosh.is_none()
            && let Some(sound) = ctx.audio.sound(art::SFX_WHOOSH_NAME).cloned()
        {
            // The effects bus is hushed while time goes back; the whoosh is on another.
            self.whoosh = Some(ctx.audio.play(Play::new(&sound).looped(true).volume(0.8).bus(Bus::Interface)));
            ctx.audio.set_bus_volume(Bus::Music, MUSIC_DUCKED);
        }
        let fading = self.phase == Phase::Piece(0) && (card_fade_from()..opening_card_ticks()).contains(&(stage.tick - self.since));
        self.fading_card_at = fading.then(|| self.fading_card_at.unwrap_or(stage.cam.center() - stage.cam.view * 0.5));
    }

    /// Can the hourglass turn time back now: in a piece, not fading out of it, with at
    /// least a tick of the piece behind, and not held since it reached the piece's start.
    pub fn can_turn_back(&self, ctx: &Ctx, stage: &Stage) -> bool {
        matches!(self.phase, Phase::Piece(_)) && self.next.is_none() && !self.spent && ctx.time.tick > stage.began + 1 && ctx.time.rewind_range() > 1
    }

    /// While time goes back: it stops when the hourglass is let go, and at the start of
    /// the piece. Stopped there, time plays on, and the hourglass must be let go before it
    /// turns again. (Ten seconds back, the engine holds time still instead: the oldest
    /// snapshot it keeps is still in this piece, which the piece's start is not.)
    pub fn while_rewinding(&mut self, ctx: &mut Ctx, stage: &Stage) {
        let held = ctx.input.down(Verb::Hourglass.action());
        let at_start = ctx.time.tick <= stage.began + ctx.time.rewind_speed() as u64;
        if !held || at_start {
            ctx.time.rewinding(false);
            self.spent = held;
            if let Some(id) = self.whoosh.take() {
                ctx.audio.fade_out(id, 0.15);
            }
            ctx.audio.set_bus_volume(Bus::Music, 1.0);
        }
    }

    /// Starts the fade to the piece `PIECES[next]`, and warms the piece up on a worker
    /// thread meanwhile (`SetPiece::warm`). A browser has no threads: there `setup` does it.
    fn go(&mut self, ctx: &mut Ctx, next: usize) {
        self.next = Some(next);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(PIECES[next].warm);
        ctx.fx.transition(Transition::fade(FADE_TICKS).hold(FADE_HOLD));
    }

    /// Leaves the piece it is in and asks for the level of `PIECES[i]`, with the picture
    /// covered. The engine enters it at the end of the tick, and `level_entered` begins the piece.
    fn enter(&mut self, ctx: &mut Ctx, i: usize) {
        if let Some(mut piece) = self.piece.take() {
            piece.leave(ctx);
            if let Phase::Piece(was) = self.phase {
                self.past.pieces.push((was, piece));
            }
        }
        (self.phase, self.since) = (Phase::Piece(i), ctx.time.tick);
        let entry = PIECES[i].art;
        if let Err(e) = ctx.enter_level(entry.map, entry.entry) {
            panic!("the {} set piece's level: {e}", PIECES[i].name);
        }
    }

    /// The engine has entered the level of a set piece: sets the piece up in it. Which piece
    /// is the one whose map and entry point the level has (a World Save enters its own).
    pub fn level_entered(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let level = ctx.world.level().expect("the hook runs inside a level");
        let (path, point) = (level.path.clone(), level.entry.clone());
        let i = PIECES.iter().position(|p| std::path::Path::new(p.art.map) == path && p.art.entry == point).expect("a level of the journey is a set piece's");
        reset_look(ctx, stage);
        (self.phase, self.since) = (Phase::Piece(i), ctx.time.tick);
        (stage.tick, stage.began) = (ctx.time.tick, ctx.time.tick);
        let entry = PIECES[i];
        (stage.piece, stage.declared) = (entry.name, (entry.moments)());
        self.piece = Some((entry.make)(ctx, stage, &self.past));
        let (min, max) = stage.bounds;
        stage.cam = Camera::new(stage.cam.view, (min + max) * 0.5).bounds(min, max).pixel_snap(true);
        stage.cam.cut(stage.hero.at, None);
        let music = art::music_name(entry.name);
        if let Some(sound) = ctx.audio.sound(&music).cloned() {
            ctx.audio.play_music(Play::new(&sound).volume(0.5), CROSSFADE);
        }
    }

    /// Draws the piece, and a card over it. The camera is set first.
    pub fn draw(&self, frame: &mut Frame, stage: &Stage, autopilot: bool) {
        frame.camera(stage.cam.at(frame.alpha()));
        let tick = stage.tick;
        let ticks = tick - self.since;
        if let Some(piece) = &self.piece {
            piece.draw(frame, stage);
        }
        let view_top_left = stage.cam.at(frame.alpha()) - frame.virtual_size() * 0.5;
        match self.phase {
            Phase::End => draw_card(frame, stage, view_top_left - Vec2::new(ENDING_LEFT, 0.0), ENDING, ENDING_TOP, (ticks / TYPE_TICKS) as usize, 1.0),
            Phase::Piece(i) => {
                if i == 0 && ticks < opening_card_ticks() {
                    let faded = ticks.saturating_sub(card_fade_from());
                    let letters = (ticks / TYPE_TICKS).min(card_ticks(OPENING) / TYPE_TICKS);
                    let opacity = 1.0 - faded as f32 / card_fade_ticks() as f32;
                    draw_card(frame, stage, self.fading_card_at.unwrap_or(view_top_left), OPENING, OPENING_TOP, letters as usize, opacity);
                }
                // While time goes back, the hero holds the hourglass up and its sand pours up:
                // the `rise` tag plays forward as the tick shown runs back.
                if frame.rewinding() {
                    let n = art::HOURGLASS_FRAMES as u64;
                    let k = n - 1 - (tick / art::HOURGLASS_TICKS) % n;
                    frame.sprite(stage.art.hourglass[k as usize], stage.hero.at + Vec2::new(0.0, -17.0)).layer(62).unlit();
                }
                stage.prompts.draw(frame, stage.art.small_font, tick, autopilot);
            }
        }
    }

    /// After a rewind: carries over what it must not take back, the running piece's share
    /// included (`SetPiece::rewound`).
    pub fn rewound(&mut self, before: &Journey) {
        (self.whoosh, self.turns) = (before.whoosh, before.turns);
        if let (Some(piece), Some(was)) = (self.piece.as_mut(), before.piece.as_ref()) {
            piece.rewound(was.as_ref());
        }
    }

    /// The journey's part of the state hash, with the running piece's.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let phase = match self.phase {
            Phase::Piece(i) => 1 + i as u64,
            Phase::End => 99,
        };
        let next = self.next.map_or(u64::MAX, |i| 1 + i as u64);
        hash.write_pod(&[phase, self.since, next, self.past.pieces.len() as u64, self.spent as u64]);
        if let Some(piece) = &self.piece {
            piece.hash_into(hash);
        }
    }
}

/// Ticks a card takes to type both its lines.
fn card_ticks(card: (&str, &str)) -> u64 {
    (visible_letters(card.0) + visible_letters(card.1)) as u64 * TYPE_TICKS
}

/// Letters of rich text, leaving out its `{...}` tags.
fn visible_letters(text: &str) -> usize {
    let mut tag = false;
    text.chars()
        .filter(|&c| {
            match c {
                '{' => tag = true,
                '}' => {
                    tag = false;
                    return false;
                }
                _ => {}
            }
            !tag
        })
        .count()
}

/// A title card with its first `typed` letters showing: the big line's, `top` pixels down
/// the view, then the small line's under it. Drawn in the world, unlit and in front, not on the overlay, so that it is in the
/// final picture that screenshots and clips keep.
fn draw_card(frame: &mut Frame, stage: &Stage, top_left: Vec2, card: (&str, &str), top: f32, typed: usize, opacity: f32) {
    let view = frame.virtual_size();
    let big = visible_letters(card.0);
    let style = RichTextStyle::new().color(Color::hex(0xfdf07a)).outline(Color::hex(0x2a1640)).unlit().layer(CARD_LAYER).opacity(opacity);
    frame.rich_text_box(stage.art.title_font, top_left + Vec2::new(0.0, top), view.x, Align::Center, card.0, style.reveal(typed));
    if typed > big {
        let style = RichTextStyle::new().color(Color::hex(0xcdd6e3)).unlit().layer(CARD_LAYER).opacity(opacity);
        frame.rich_text_box(stage.art.small_font, top_left + Vec2::new(0.0, top + 26.0), view.x, Align::Center, card.1, style.reveal(typed - big));
    }
}

/// The layer title cards are drawn on: in front of everything.
const CARD_LAYER: u8 = 250;

/// Puts back what a level does not own and the last piece changed: the weather and the look.
/// A piece's `leave` takes away what else it made (time bubbles, say).
fn reset_look(ctx: &mut Ctx, stage: &mut Stage) {
    stage.hero.forget();
    ctx.weather.off();
    let s = &mut ctx.gfx.settings;
    let keep = (s.show_stats, s.gpu_timings, s.buffer_view);
    *s = Settings::pixel_art();
    base_look(s);
    (s.show_stats, s.gpu_timings, s.buffer_view) = keep;
    stage.hazards.clear();
}

/// The look every piece starts from.
pub fn base_look(s: &mut Settings) {
    s.light_bands = 5.0;
    s.dither = 0.8;
    s.bloom = 0.8;
}

/// What a save keeps of the journey: the phase, and each piece as its own bytes.
#[derive(Serialize, Deserialize)]
pub struct JourneySave {
    phase: Phase,
    since: u64,
    next: Option<usize>,
    spent: bool,
    turns: u32,
    #[serde(default)]
    fading_card_at: Option<[f32; 2]>,
    piece: Option<Vec<u8>>,
    past: Vec<(usize, Vec<u8>)>,
}

impl Journey {
    pub fn to_save(&self) -> Result<JourneySave, String> {
        Ok(JourneySave {
            phase: self.phase,
            since: self.since,
            next: self.next,
            spent: self.spent,
            turns: self.turns,
            fading_card_at: self.fading_card_at.map(Into::into),
            piece: self.piece.as_ref().map(|p| p.save()).transpose()?,
            past: self.past.pieces.iter().map(|(i, p)| Ok((*i, p.save()?))).collect::<Result<_, String>>()?,
        })
    }

    /// Puts the journey back as `save` left it, and names the running piece on the stage.
    pub fn load_save(&mut self, save: JourneySave, stage: &mut Stage) -> Result<(), String> {
        let entry = |i: usize| PIECES.get(i).ok_or_else(|| format!("the save names set piece {i}, and there are {}", PIECES.len()));
        // The end card is over the last piece, which plays on under it.
        let running = match save.phase {
            Phase::Piece(i) => i,
            Phase::End => PIECES.len() - 1,
        };
        let Some(bytes) = &save.piece else { return Err(format!("the save is in set piece {running} and holds none")) };
        self.piece = Some((entry(running)?.load)(bytes)?);
        self.past.pieces = save.past.iter().map(|(i, bytes)| Ok((*i, (entry(*i)?.load)(bytes)?))).collect::<Result<_, String>>()?;
        (self.phase, self.since, self.next, self.spent, self.turns, self.whoosh) = (save.phase, save.since, save.next, save.spent, save.turns, None);
        self.fading_card_at = save.fading_card_at.map(Into::into);
        (stage.piece, stage.declared) = (PIECES[running].name, (PIECES[running].moments)());
        Ok(())
    }

    /// The names of the pieces finished, in order.
    pub fn past_names(&self) -> Vec<&'static str> {
        self.past.pieces.iter().map(|(i, _)| PIECES[*i].name).collect()
    }
}
