//! Foresight (SPEC.md section 6): a film of how the held world would play out if a given
//! action happened now.
//!
//! In each tick of a hold (`Time::pause_world`) the game asks for the film with
//! `Ctx::foresee`: an action (a plain `fn`, nothing captured), a value that can be compared
//! and how the film plays (`Playback`). The engine copies the frozen world into a world it
//! keeps for the film (`World::copy_from`), runs the action on the copy and moves the copy
//! ahead with `step_world`, the same list of steps the live tick runs, with nothing beside
//! them: no `Game::update`, scripts, actors, weather, particles, fluid or sound. On release
//! the game calls `Ctx::commit_foresight` with the same action and value, which runs the
//! action on the real world.
//!
//! From the tick that asks, a frame draws the held present cold, in the palette the game
//! names for it or in a tint of the engine's. While the film is shown, the frame draws the
//! film's world in place of the live one, with what the film changed in the colours of any
//! frame and a bar that fills as the film plays (`Renderer::render_film`).
//!
//! The film is display data. It is in no snapshot, save or state hash, and the game cannot
//! read it: `Engine::foresight_film` is the one view of it, for tools and tests.
//!
//! A film is of one frozen world. When that world is gone, because time went back, a
//! snapshot or a save came in, a level was entered or the terrain was replaced, the film
//! ends, and a game that still asks gets a film of the world as it now is.
//!
//! Without the `foresight` feature, `Ctx::foresee` does nothing and `Ctx::commit_foresight`
//! still runs the action.

use crate::gfx::palette_regions::PaletteId;
use crate::sim_state::WorldSlot;
/// The game's tuned values, as an `Action` reads them.
pub use crate::tuning::Tuning;

/// What Foresight films and what a release commits: a plain function that changes the world
/// at once. It is given the world, the game's value, and the tuned values to read
/// (`Tuning::get`). It must use nothing else: the same world, value and tuned values give the
/// same result, on the film's copy and on the real world.
///
/// Two requests are for the same action when the two pointers are equal. Name a function
/// that is not generic at one place in the game, and that holds. Rust does not promise one
/// address for a generic or inlined function named at two places, so a game that asks from
/// two places may see its film start again when it changes from one to the other. The film
/// is still of the action last asked for.
pub type Action<V> = fn(&mut WorldSlot, &V, &Tuning);

/// The film's length when a game asks for none: three and a half seconds of the world.
pub const DEFAULT_TICKS: u32 = 210;
/// The most future ticks a film shows. A longer one is held to this.
pub const MAX_TICKS: u32 = 300;
/// The most future ticks a film plays in one held tick. A faster one is held to this: a
/// future tick costs about as much as a tick of the game, and they all run in one frame.
pub const MAX_SPEED: u32 = 8;

/// What a film does once it has shown its last frame.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// It stays on its last frame for as long as it is asked for.
    Stay,
    /// It stays on its last frame for `hold` held ticks, shows the present for `gap` held
    /// ticks, and plays again.
    Loop { hold: u32, gap: u32 },
}

/// How a film plays, and what the held present is drawn in. The playing is counted in held
/// game ticks, never in displayed frames, so that a clip or a replay shows the film the game
/// showed. The film waits for the aim to rest, plays, and then ends as `end` says. Asking
/// with another `Playback` starts the film again, as another action or value does.
///
/// Make one with `Playback::default` or `Playback::ticks` and set what differs. Later
/// versions add fields.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Playback {
    /// How many future ticks the film shows. `DEFAULT_TICKS`. Held to between 1 and
    /// `MAX_TICKS`.
    pub ticks: u32,
    /// Future ticks played in each held tick. 3. Held to between 1 and `MAX_SPEED`.
    pub speed: u32,
    /// Held ticks a new aim stays as it is before its film starts. 8: an aim that keeps
    /// moving would show only each film's first moments, and costs no copy this way. 0
    /// starts the film in the tick that asks.
    pub rest: u32,
    /// What the film does at its last frame. It holds it for 16 held ticks, shows the
    /// present for 10, and plays again.
    pub end: End,
    /// The palette the held present is drawn in, from the tick that asks: all that the film
    /// has not changed. A slot the game filled (`Renderer::set_palette_slot`), such as a
    /// ramp of cold colours taken from the game's palette. `None`, the default: a cold tint
    /// of the engine's, quantized to the game's palette as any frame is.
    pub present: Option<PaletteId>,
}

impl Default for Playback {
    fn default() -> Playback {
        Playback { ticks: DEFAULT_TICKS, speed: 3, rest: 8, end: End::Loop { hold: 16, gap: 10 }, present: None }
    }
}

impl Playback {
    /// The default playback of a film `ticks` future ticks long.
    pub fn ticks(ticks: u32) -> Playback {
        Playback { ticks, ..Playback::default() }
    }
}

#[cfg(feature = "foresight")]
pub(crate) use film::Foresight;
#[cfg(feature = "foresight")]
pub use film::{FilmStats, FilmView, Timing};

#[cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind"))]
pub(crate) mod pin;
#[cfg(all(feature = "foresight", feature = "debug-overlay", feature = "rewind"))]
pub use pin::{Pin, PinRefusal, Waits};

#[cfg(feature = "foresight")]
mod film {
    use super::{Action, End, MAX_SPEED, MAX_TICKS, Playback};
    use crate::bubbles::Bubbles;
    use crate::sim_state::{ActorsSlot, SimState};
    use crate::tuning::Tuning;
    use crate::world::{World, WorldParts, WorldTick, step_world};
    use std::any::Any;
    use web_time::Instant;

    impl Playback {
        fn bounded(self) -> Playback {
            Playback { ticks: self.ticks.clamp(1, MAX_TICKS), speed: self.speed.clamp(1, MAX_SPEED), ..self }
        }
    }

    /// An action with its value, kept so that the film can be started again.
    trait Stored {
        fn run(&self, world: &mut World, tuning: &Tuning);
        fn as_any(&self) -> &dyn Any;
        fn as_any_mut(&mut self) -> &mut dyn Any;
    }

    struct Act<V> {
        action: Action<V>,
        value: V,
    }

    impl<V: PartialEq + 'static> Stored for Act<V> {
        fn run(&self, world: &mut World, tuning: &Tuning) {
            (self.action)(world, &self.value, tuning)
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
    }

    /// What the game asked for in the tick being run.
    enum Asked {
        Nothing,
        /// The film in progress, again.
        Same,
        /// Another film, of this action and value.
        New(Playback, Box<dyn Stored>),
    }

    /// Where a film is in its loop. Each `left` is how many more held ticks the stage lasts.
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    enum Stage {
        /// The aim is new: the present is shown, and the copy is not the film's yet.
        Resting { left: u32 },
        /// The copy has played `Film::tick` future ticks, fewer than the film has.
        Playing,
        /// The copy is at the film's last tick, and stays there (`End::Stay`).
        Stayed,
        /// The copy is at the film's last tick, before the present is shown (`End::Loop`).
        Holding { left: u32 },
        /// The present is shown before the film plays again; the copy is still at the last
        /// tick.
        Gap { left: u32 },
    }

    /// The frozen world a film looks ahead from, in all but what the world holds: which
    /// world it is, what its ticks are run with, and the tuned values the action reads. While
    /// a world is held and nothing but its game's edits changes it, this stays as it is. A
    /// film is of one of these, and `Foresight::advance` is the one place that finds the
    /// engine's to be another: the film of the old one ends there, whatever made it another.
    #[derive(Copy, Clone, PartialEq)]
    struct Frozen {
        /// `World::epoch`: another after a rewind, a restore, a World Save's load and a
        /// level's entry.
        epoch: u64,
        /// `Terrain::id`: another for a terrain made anew or replaced, none for one removed.
        terrain: Option<u64>,
        /// The world's clock at the film's first future tick (`Time::world_ticks`).
        world_tick: u64,
        tick_rate: u32,
        bubbles: Bubbles,
        /// `Tuning::version`: with another tuned value the action is another action.
        tuned: u32,
    }

    impl Frozen {
        fn of(sim: &SimState, tuning: &Tuning) -> Frozen {
            Frozen {
                epoch: sim.world.epoch(),
                terrain: sim.world.terrain.as_ref().map(|terrain| terrain.id()),
                world_tick: sim.time.world_ticks(),
                tick_rate: sim.time.tick_rate,
                bubbles: *sim.time.bubbles(),
                tuned: tuning.version(),
            }
        }
    }

    /// A film: always of an action, a value and a frozen world.
    struct Film {
        act: Box<dyn Stored>,
        play: Playback,
        from: Frozen,
        stage: Stage,
        /// Future ticks the copy has played since the action.
        tick: u32,
        /// The wind along the rows when this showing started (`Settings::wind`). Not part of
        /// `from`: a wind the game turns in the hold does not end the film.
        wind_x: f32,
    }

    /// Mean and worst of a timed piece of work, in milliseconds.
    #[derive(Copy, Clone, Debug, Default)]
    pub struct Timing {
        pub count: u64,
        pub sum_ms: f64,
        pub worst_ms: f64,
    }

    impl Timing {
        fn push(&mut self, since: Instant) {
            let ms = since.elapsed().as_secs_f64() * 1000.0;
            self.count += 1;
            self.sum_ms += ms;
            self.worst_ms = self.worst_ms.max(ms);
        }

        pub fn mean_ms(&self) -> f64 {
            if self.count == 0 { 0.0 } else { self.sum_ms / self.count as f64 }
        }
    }

    /// What Foresight's work cost since the engine was made (`Engine::foresight_stats`).
    #[derive(Copy, Clone, Debug, Default)]
    pub struct FilmStats {
        /// Copying the live world into the film's world.
        pub copy: Timing,
        /// Running the action on the copy.
        pub action: Timing,
        /// One future tick of the copy.
        pub tick: Timing,
        /// How many times a film started: each new aim that rested, and each time a film
        /// played again.
        pub starts: u64,
    }

    /// The film, read only (`Engine::foresight_film`).
    pub struct FilmView<'a> {
        /// The film's world: the frozen world with the action done and `tick` future ticks
        /// played.
        pub world: &'a World,
        /// How many future ticks the film's world has played, at most `ticks`.
        pub tick: u32,
        /// The film's length in future ticks.
        pub ticks: u32,
        /// Whether the frame shows the film's world. False while the present is shown
        /// before the film plays again.
        pub shown: bool,
    }

    /// In upper case, for the overlay's font.
    const NOT_HELD: &str = "FORESIGHT ASKED FOR WITH THE WORLD NOT HELD: PAUSE THE WORLD FIRST";

    /// How many ticks an error stays on screen after the last tick that made the mistake: 4
    /// seconds at 60 ticks a second, long enough to read and not for ever.
    const ERROR_TICKS: u32 = 240;

    /// Why a film that was asked for is not shown, and for how many more ticks that is said.
    struct Refusal {
        text: &'static str,
        left: u32,
    }

    /// Foresight's state: the request of the tick, the film in progress, and the world kept
    /// for it. None of it is state of the simulation.
    pub(crate) struct Foresight {
        asked: Asked,
        film: Option<Film>,
        /// The memory of an action and value no longer in use, kept for the next request: a
        /// new aim of the same type allocates nothing.
        spare: Option<Box<dyn Stored>>,
        /// The film's world. Kept between films, so that a copy allocates nothing once warm,
        /// and so from the first film until the engine is dropped.
        copy: World,
        /// No actors: the copy's Moving Solids carry and push nobody.
        actors: ActorsSlot,
        error: Option<Refusal>,
        stats: FilmStats,
    }

    impl Default for Foresight {
        fn default() -> Foresight {
            Foresight { asked: Asked::Nothing, film: None, spare: None, copy: World::new(), actors: ActorsSlot::new(0), error: None, stats: FilmStats::default() }
        }
    }

    impl Foresight {
        /// `Ctx::foresee`. The last request of a tick is the tick's.
        pub(crate) fn ask<V: PartialEq + 'static>(&mut self, action: Action<V>, value: V, play: Playback) {
            let play = play.bounded();
            self.forget_request();
            let film_is_this = self.film.as_ref().is_some_and(|film| film.play == play && film.act.as_any().downcast_ref::<Act<V>>().is_some_and(|a| std::ptr::fn_addr_eq(a.action, action) && a.value == value));
            if film_is_this {
                self.asked = Asked::Same;
                return;
            }
            let act = match self.spare.take() {
                Some(mut kept) => match kept.as_any_mut().downcast_mut::<Act<V>>() {
                    Some(stored) => {
                        *stored = Act { action, value };
                        kept
                    }
                    None => Box::new(Act { action, value }),
                },
                None => Box::new(Act { action, value }),
            };
            self.asked = Asked::New(play, act);
        }

        /// Drops the request made so far in this tick, or outside one: the engine calls it
        /// before each `Game::update`, so that only what that `update` asks is the tick's.
        pub(crate) fn forget_request(&mut self) {
            if let Asked::New(_, act) = std::mem::replace(&mut self.asked, Asked::Nothing) {
                self.spare = Some(act);
            }
        }

        /// Ends the film: a commit, or a tick that did not ask.
        pub(crate) fn end(&mut self) {
            self.forget_request();
            if let Some(film) = self.film.take() {
                self.spare = Some(film.act);
            }
        }

        /// Whether a film is asked for: from the tick that asks to the tick that ends it,
        /// while the aim rests and between two showings too. What rolling checkpoints wait for.
        #[cfg(feature = "save")]
        pub(crate) fn filming(&self) -> bool {
            self.film.is_some()
        }

        /// Whether there is a film to pin: one is asked for, and the frozen world it is of
        /// is the engine's still. A tuned value may have changed since the film's last step:
        /// that starts it again, and does not end it.
        #[cfg(all(feature = "debug-overlay", feature = "rewind"))]
        pub(crate) fn pinnable(&self, sim: &SimState, tuning: &Tuning) -> bool {
            self.film.as_ref().is_some_and(|film| film.from == Frozen { tuned: film.from.tuned, ..Frozen::of(sim, tuning) })
        }

        /// Whether the game uses Foresight: it is asking for a film in a hold, or a film of
        /// its has started. The tuning panel shows the pin's row to such a game only.
        #[cfg(all(feature = "debug-overlay", feature = "rewind"))]
        pub(crate) fn in_use(&self) -> bool {
            self.film.is_some() || self.stats.starts > 0
        }

        /// The film, unless the frozen world it is of is gone: between the ticks, before
        /// `advance` has ended it, such a film is not shown.
        pub(crate) fn view(&self, sim: &SimState, tuning: &Tuning) -> Option<FilmView<'_>> {
            let film = self.film.as_ref().filter(|film| film.from == Frozen::of(sim, tuning))?;
            let shown = match film.stage {
                Stage::Resting { .. } => return None,
                Stage::Playing | Stage::Stayed | Stage::Holding { .. } => true,
                Stage::Gap { .. } => false,
            };
            Some(FilmView { world: &self.copy, tick: film.tick, ticks: film.play.ticks, shown })
        }

        pub(crate) fn error(&self) -> Option<&'static str> {
            self.error.as_ref().map(|refusal| refusal.text)
        }

        pub(crate) fn stats(&self) -> FilmStats {
            self.stats
        }

        /// Run by the engine at the end of each tick whose `update` ran: takes the tick's
        /// request, then moves the film on (`advance`). `wind_x` is the wind the live tick gives the materials
        /// (`Settings::wind`).
        pub(crate) fn end_of_tick(&mut self, sim: &SimState, tuning: &Tuning, wind_x: f32, began_held: bool) {
            if let Some(refusal) = &mut self.error {
                refusal.left -= 1;
                if refusal.left == 0 {
                    self.error = None;
                }
            }
            let another = match std::mem::replace(&mut self.asked, Asked::Nothing) {
                Asked::Nothing => return self.end(),
                Asked::Same => None,
                Asked::New(play, act) => Some((play, act)),
            };
            // The next tick must be held, or the film would be of a world about to move.
            if !sim.time.world_paused() {
                self.end();
                if let Some((_, act)) = another {
                    self.spare = Some(act);
                }
                if !began_held {
                    if self.error.is_none() {
                        eprintln!("voidlith: {NOT_HELD}");
                    }
                    self.error = Some(Refusal { text: NOT_HELD, left: ERROR_TICKS });
                }
                return;
            }
            self.error = None;
            if let Some((play, act)) = another {
                let film = Film { act, play, from: Frozen::of(sim, tuning), stage: Stage::Resting { left: play.rest }, tick: 0, wind_x };
                if let Some(old) = self.film.replace(film) {
                    self.spare = Some(old.act);
                }
            }
            self.advance(sim, tuning, wind_x);
        }

        /// Moves the film on by one step of its playing: a held tick's worth. It waits, starts
        /// from a fresh copy of `sim`'s world with the action done, plays `Playback::speed`
        /// future ticks, or counts down at its last frame.
        pub(crate) fn advance(&mut self, sim: &SimState, tuning: &Tuning, wind_x: f32) {
            let Some(film) = self.film.as_mut() else { return };
            let now = Frozen::of(sim, tuning);
            if film.from != now {
                (film.from, film.stage, film.tick) = (now, Stage::Resting { left: film.play.rest }, 0);
            }
            let gap = match film.play.end {
                End::Loop { gap, .. } => gap,
                End::Stay => 0,
            };
            film.stage = match film.stage {
                Stage::Playing | Stage::Stayed => film.stage,
                Stage::Resting { left } if left > 0 => Stage::Resting { left: left - 1 },
                Stage::Holding { left } if left > 0 => Stage::Holding { left: left - 1 },
                Stage::Holding { .. } if gap > 0 => Stage::Gap { left: gap - 1 },
                Stage::Gap { left } if left > 0 => Stage::Gap { left: left - 1 },
                Stage::Resting { .. } | Stage::Holding { .. } | Stage::Gap { .. } => {
                    let t0 = Instant::now();
                    self.copy.copy_from(&sim.world);
                    self.stats.copy.push(t0);
                    let t0 = Instant::now();
                    film.act.run(&mut self.copy, tuning);
                    self.stats.action.push(t0);
                    self.stats.starts += 1;
                    (film.tick, film.wind_x) = (0, wind_x);
                    Stage::Playing
                }
            };
            if film.stage == Stage::Playing {
                for _ in 0..film.play.speed.min(film.play.ticks - film.tick) {
                    let t0 = Instant::now();
                    step_world(&mut FilmTick { world: &mut self.copy, actors: &mut self.actors, film });
                    self.stats.tick.push(t0);
                    film.tick += 1;
                }
                if film.tick == film.play.ticks {
                    film.stage = match film.play.end {
                        End::Stay => Stage::Stayed,
                        End::Loop { hold, .. } => Stage::Holding { left: hold },
                    };
                }
            }
        }

        /// What a frame shows of the film, while the world is held for one: the present
        /// cold, and the film's world over it while it is shown (`view`).
        pub(crate) fn frame(&self, sim: &SimState, tuning: &Tuning) -> Option<crate::gfx::film::Film<'_>> {
            use crate::gfx::film::{Film, Future};
            let film = self.film.as_ref().filter(|_| sim.time.world_paused())?;
            let future = self.view(sim, tuning).filter(|view| view.shown).map(|view| Future { world: view.world, run: self.stats.starts, tick: view.tick, ticks: view.ticks });
            Some(Film { present: film.play.present, future })
        }
    }

    /// One future tick of the film's world: the world's own steps, with nothing beside them.
    struct FilmTick<'a> {
        world: &'a mut World,
        actors: &'a mut ActorsSlot,
        film: &'a Film,
    }

    impl WorldTick for FilmTick<'_> {
        fn parts(&mut self) -> WorldParts<'_> {
            let film = self.film;
            let from = &film.from;
            WorldParts { world: self.world, actors: self.actors, bubbles: &from.bubbles, world_tick: from.world_tick + film.tick as u64, tick_rate: from.tick_rate, wind_x: film.wind_x }
        }
    }
}
