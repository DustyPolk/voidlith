//! Unified timeline driver (`Timeline`): fixed-tick accumulation, hit-stop, debug time
//! controls and scrubbing, gameplay rewind (`keep_rewind` / `Time::rewind` / `Time::rewinding`),
//! replay playback, unified input recording with retention/truncation, audio hush on rewind,
//! and clip trigger queue.
//!
//! Operates directly on `&mut SimState` (plus `&mut G`, `&mut Input`, and `&mut Audio`)
//! with zero dependency on `Renderer` so all timeline logic lives in one deep module with
//! one snapshot-ring abstraction, one input-log retention policy, zero self-borrow `.take()`
//! dances, and pure-CPU testability without a GPU.

use crate::audio::Audio;
#[cfg(feature = "rewind")]
use crate::audio::Bus;
#[cfg(feature = "rewind")]
use crate::engine::Snapshot;
use crate::input::{Input, InputLog};
#[cfg(feature = "rewind")]
use crate::input::Key;
#[cfg(feature = "sim-actors")]
use crate::behaviour::ScriptHost;
#[cfg(all(feature = "sim-actors", feature = "rewind"))]
use crate::behaviour::HostSnapshot;
#[cfg(feature = "rewind")]
use crate::sim::Rewind;
use crate::sim_state::SimState;
use crate::time::{Rng, Time};
use glam::Vec2;
#[cfg(feature = "rewind")]
use std::any::Any;

/// At most this many ticks run per displayed frame; beyond it, time is dropped.
pub const MAX_CATCH_UP: u32 = 5;

/// The keys that work the time controls. The engine reads them once per displayed frame,
/// also while the game is paused, when `update` does not run and could not read them.
#[cfg(feature = "rewind")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TimeKeys {
    /// Pause, and go on again from where the game is now.
    pub pause: Key,
    /// While paused: run one tick.
    pub step: Key,
    /// One step slower: full speed, a half, a quarter, a tenth.
    pub slower: Key,
    /// One step faster, up to full speed.
    pub faster: Key,
    /// Held: go back through the history, one tick per frame. Pauses the game.
    pub back: Key,
    /// Held: go forward again through the history.
    pub forward: Key,
    /// Play the recorded input again from the moment shown, up to where the recording ends.
    pub replay: Key,
    /// Held with `back` or `forward`: five ticks per frame.
    pub fast: Key,
}

#[cfg(feature = "rewind")]
impl Default for TimeKeys {
    fn default() -> Self {
        TimeKeys { pause: Key::F5, step: Key::F6, slower: Key::F7, faster: Key::F8, back: Key::F9, forward: Key::F10, replay: Key::F11, fast: Key::Shift }
    }
}

/// The speeds `slower` and `faster` move through.
#[cfg(feature = "rewind")]
pub const DEBUG_SPEEDS: [f32; 4] = [1.0, 0.5, 0.25, 0.1];

/// The state of the debug time controls. Does nothing until `enable_time_controls` is called.
#[cfg(feature = "rewind")]
#[derive(Clone, Debug)]
pub struct TimeControls {
    /// No ticks run while this is set, except the ones asked for with `step`.
    pub paused: bool,
    /// How fast game time runs for debugging, on top of the game's own time scale: 1 is
    /// normal, 0.25 a quarter speed. Not part of the game's state and not in snapshots.
    pub speed: f32,
    /// The hotkeys, or `None` for no hotkeys: the controls are then worked by calls only.
    pub keys: Option<TimeKeys>,
    /// Draw a line of text at the bottom of the screen while paused, slowed or replaying.
    pub show: bool,
    /// Why the last scrub or replay could not be done. Shown on screen; cleared by the next that works.
    pub error: String,
    /// Ticks to run although paused.
    pub(crate) steps: u32,
    /// Recorded input is being played from a scrubbed moment; the game pauses when it runs out.
    pub(crate) replaying: bool,
    /// How many ticks of history are kept.
    pub(crate) history: usize,
    /// The pause is a pin of Foresight's film (`Engine::pin_foresight`, SPEC 6). The pin is
    /// that pause for as long as it stands as it was made (`TimelineCore::is_pinned`), so
    /// nothing that ends or moves a pause has to know of pins.
    pub(crate) pinned: Option<Pinned>,
}

/// A pin of Foresight's film: the `World::epoch` of the world it was made in, and whether
/// the time controls had paused the game before it, which the unpin puts back.
#[cfg(feature = "rewind")]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pinned {
    pub(crate) epoch: u64,
    pub(crate) in_pause: bool,
}

#[cfg(feature = "rewind")]
impl Default for TimeControls {
    fn default() -> Self {
        TimeControls { paused: false, speed: 1.0, keys: Some(TimeKeys::default()), show: true, error: String::new(), steps: 0, replaying: false, history: 0, pinned: None }
    }
}

/// Single type-erased snapshot-ring seam serving BOTH debug history scrubbing and gameplay
/// rewind so `TimelineCore` is completely non-generic (compiled once in `voidlith-internal`)
/// and `Timeline<G>` itself does not carry a `G: Clone` bound.
///
/// Because `TimelineCore` is disjoint from `SimState` and `G`, every operation
/// borrows `self` and the target state directly with zero `Option::take()` dances.
#[cfg(feature = "rewind")]
trait SnapshotRing {
    /// Saves `(sim, scripts, game)` under `tick`, reusing warm slot allocations in place.
    fn record(&mut self, tick: u64, sim: &SimState, #[cfg(feature = "sim-actors")] scripts: Option<&ScriptHost>, game: &dyn Any);
    /// Debug scrub: restores newest snapshot at or before `tick` without dropping later
    /// snapshots, restoring all clock fields including `played`.
    fn restore_scrub(&self, tick: u64, sim: &mut SimState, #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>, game: &mut dyn Any) -> Result<u64, String>;
    /// Gameplay rewind: clamps `tick` to `oldest_reachable`, preserves `played`/`rewinding`/`rewind_speed`,
    /// drops snapshots after the restored tick, and returns `(restored_tick, before_snapshot)` using a
    /// warm reusable `before` slot.
    fn restore_rewind(
        &mut self,
        tick: u64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
    ) -> Result<(u64, &dyn Any), String>;
    /// Oldest and newest ticks held.
    fn range(&self) -> Option<(u64, u64)>;
    /// Oldest tick held.
    #[cfg(feature = "save")]
    fn oldest(&self) -> Option<u64>;
    /// Oldest tick held that the world can still be taken back to: one whose terrain and
    /// tile map edits are all still in their edit logs. Newer snapshots need less of the logs,
    /// so every one after it can be taken back to too.
    fn oldest_reachable(&self, sim: &SimState) -> Option<u64>;
    /// Drops all snapshots while keeping warm memory.
    fn clear(&mut self);
}

#[cfg(feature = "rewind")]
struct Ring<G> {
    ring: Rewind<Snapshot<G>>,
    /// Warm scratch copy of the game before a gameplay rewind, reused via `clone_from`.
    before: Option<G>,
}

#[cfg(feature = "rewind")]
impl<G: Clone> Ring<G> {
    fn new(capacity: usize) -> Self {
        Ring { ring: Rewind::new(capacity), before: None }
    }
}

#[cfg(feature = "rewind")]
impl<G: Clone + 'static> SnapshotRing for Ring<G> {
    fn record(&mut self, tick: u64, sim: &SimState, #[cfg(feature = "sim-actors")] scripts: Option<&ScriptHost>, game: &dyn Any) {
        let game = game.downcast_ref::<G>().expect("Timeline snapshot game type mismatch");
        self.ring.record_with(
            tick,
            || {
                #[cfg(feature = "sim-actors")]
                let scripts_snap = {
                    let mut snap = HostSnapshot::default();
                    if let Some(scripts) = scripts {
                        scripts.save(&sim.actors, &mut snap);
                    }
                    snap
                };
                Snapshot {
                    sim: sim.snapshot(),
                    #[cfg(feature = "sim-actors")]
                    scripts: scripts_snap,
                    game: game.clone(),
                }
            },
            |slot| {
                sim.save(&mut slot.sim);
                #[cfg(feature = "sim-actors")]
                if let Some(scripts) = scripts {
                    scripts.save(&sim.actors, &mut slot.scripts);
                }
                slot.game.clone_from(game);
            },
        );
    }

    fn restore_scrub(&self, tick: u64, sim: &mut SimState, #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>, game: &mut dyn Any) -> Result<u64, String> {
        let game = game.downcast_mut::<G>().expect("Timeline scrub game type mismatch");
        let (at, saved) = self.ring.get(tick).ok_or_else(|| format!("no snapshot at or before tick {tick} is kept"))?;
        #[cfg(feature = "sim-actors")]
        let rows_before = sim.actors.high_water();
        sim.restore(&saved.sim)?;
        #[cfg(feature = "sim-actors")]
        if let Some(scripts) = scripts {
            scripts.restore(&sim.actors, &saved.scripts, rows_before);
        }
        game.clone_from(&saved.game);
        Ok(at)
    }

    fn restore_rewind(
        &mut self,
        tick: u64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
    ) -> Result<(u64, &dyn Any), String> {
        let game = game.downcast_mut::<G>().expect("Timeline rewind game type mismatch");
        // With no snapshot the world can be taken back to, the newest one is tried, to say why.
        let floor = self.oldest_reachable(sim).or(self.ring.newest()).ok_or("nothing is kept to rewind to")?;
        let (at, saved) = self.ring.get(tick.max(floor)).expect("the floor is a snapshot held");
        match &mut self.before {
            Some(before) => before.clone_from(game),
            None => self.before = Some(game.clone()),
        }
        #[cfg(feature = "sim-actors")]
        let rows_before = sim.actors.high_water();
        sim.restore_rewind(&saved.sim)?;
        #[cfg(feature = "sim-actors")]
        if let Some(scripts) = scripts {
            scripts.restore(&sim.actors, &saved.scripts, rows_before);
        }
        game.clone_from(&saved.game);
        self.ring.forget_after(at);
        Ok((at, self.before.as_ref().expect("set above")))
    }

    fn range(&self) -> Option<(u64, u64)> {
        Some((self.ring.oldest()?, self.ring.newest()?))
    }

    #[cfg(feature = "save")]
    fn oldest(&self) -> Option<u64> {
        self.ring.oldest()
    }

    fn oldest_reachable(&self, sim: &SimState) -> Option<u64> {
        self.ring.oldest_where(|saved| sim.can_restore(&saved.sim))
    }

    fn clear(&mut self) {
        self.ring.clear();
    }
}

/// Unified retention policy for `TimelineCore::recording`, shared across explicit manual
/// recording (`record_input`), debug time controls (`enable_time_controls`), clips
/// (`keep_clips`), and bug reports (`keep_bugs`).
#[derive(Copy, Clone, Debug, Default)]
struct LogRetention {
    manual: Option<ManualStart>,
    history: usize,
    clips: bool,
    bugs: bool,
}

/// Where a recording the game started (`record_input`) begins in the shared log, and the
/// random generator's state at that tick, so that `stop_recording` can hand back a log that
/// starts there and replays like one recorded on its own.
#[derive(Copy, Clone, Debug)]
struct ManualStart {
    from: u64,
    seed: Option<u64>,
}

impl LogRetention {
    fn active(&self) -> bool {
        self.manual.is_some() || self.history > 0 || self.clips || self.bugs
    }

    fn rolling_checkpoints(&self) -> bool {
        self.clips || self.bugs
    }

    #[cfg(feature = "rewind")]
    fn prunable_by_history(&self) -> bool {
        self.history > 0 && self.manual.is_none() && !self.rolling_checkpoints()
    }
}

/// Non-generic timeline state owned inside [`Timeline<G>`]. Every tick/rewind/scrub/replay/
/// recording implementation lives on `TimelineCore` so it compiles once in `voidlith-internal`
/// instead of monomorphizing per `Game` type.
pub(crate) struct TimelineCore {
    accumulator: f64,
    alpha: f32,
    real_accumulator: f64,
    real_alpha: f32,
    /// Unified input log serving manual recording, debug replay, and clips.
    pub(crate) recording: Option<InputLog>,
    retention: LogRetention,
    /// Replay input log currently driving ticks.
    playing: Option<InputLog>,
    /// Debug scrubber snapshot ring (keyed by `Time::played`).
    #[cfg(feature = "rewind")]
    history: Option<Box<dyn SnapshotRing>>,
    /// Gameplay rewind snapshot ring (keyed by `Time::tick`).
    #[cfg(feature = "rewind")]
    rewind_ring: Option<Box<dyn SnapshotRing>>,
    /// How many snapshots `rewind_ring` keeps (`keep_rewind`), 0 without one.
    #[cfg(feature = "rewind")]
    rewind_capacity: usize,
    /// Whether held rewind paused `Bus::Effects` (`Some(true)` means we paused it and must resume).
    #[cfg(feature = "rewind")]
    rewind_hushed: Option<bool>,
    /// Seconds of a clip requested during a tick (`Ctx::save_clip`), drained after the tick.
    #[cfg(feature = "clips")]
    pub(crate) clip_request: Option<f32>,
}

/// Mutable `TimeControls` handle threaded through `TimelineCore` (`()` without `rewind`).
#[cfg(feature = "rewind")]
pub(crate) type ControlsMut<'a> = &'a mut TimeControls;
#[cfg(not(feature = "rewind"))]
pub(crate) type ControlsMut<'a> = ();

/// Shared `TimeControls` handle threaded through `TimelineCore` (`()` without `rewind`).
#[cfg(feature = "rewind")]
pub(crate) type ControlsRef<'a> = &'a TimeControls;
#[cfg(not(feature = "rewind"))]
pub(crate) type ControlsRef<'a> = ();

/// Owns the entire tick/rewind/scrub/replay/recording/clip-trigger lifecycle for a game `G`.
pub struct Timeline<G> {
    /// Debug time controls configuration and visible state (SPEC.md section 18.3).
    #[cfg(feature = "rewind")]
    pub controls: TimeControls,
    pub(crate) core: TimelineCore,
    _game: std::marker::PhantomData<fn() -> G>,
}

impl<G> Default for Timeline<G> {
    fn default() -> Self {
        Timeline::new()
    }
}

impl TimelineCore {
    pub(crate) fn new() -> Self {
        TimelineCore {
            accumulator: 0.0,
            alpha: 0.0,
            real_accumulator: 0.0,
            real_alpha: 0.0,
            recording: None,
            retention: LogRetention::default(),
            playing: None,
            #[cfg(feature = "rewind")]
            history: None,
            #[cfg(feature = "rewind")]
            rewind_ring: None,
            #[cfg(feature = "rewind")]
            rewind_capacity: 0,
            #[cfg(feature = "rewind")]
            rewind_hushed: None,
            #[cfg(feature = "clips")]
            clip_request: None,
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn time_controls_on(&self) -> bool {
        self.history.is_some()
    }

    #[cfg_attr(not(feature = "clips"), allow(dead_code))]
    pub(crate) fn rewind_capacity(&self) -> u64 {
        #[cfg(feature = "rewind")]
        {
            self.rewind_capacity as u64
        }
        #[cfg(not(feature = "rewind"))]
        {
            0
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn rewind_kept(&self) -> bool {
        self.rewind_ring.is_some()
    }

    pub(crate) fn is_paused(&self, controls: ControlsRef<'_>) -> bool {
        #[cfg(feature = "rewind")]
        {
            self.history.is_some() && controls.paused
        }
        #[cfg(not(feature = "rewind"))]
        {
            let _ = controls;
            false
        }
    }

    #[cfg(feature = "debug-overlay")]
    pub(crate) fn debug_speed(&self, controls: ControlsRef<'_>) -> f32 {
        #[cfg(feature = "rewind")]
        {
            controls.speed
        }
        #[cfg(not(feature = "rewind"))]
        {
            let _ = controls;
            1.0
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn pause(controls: &mut TimeControls) {
        controls.paused = true;
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn resume(controls: &mut TimeControls) {
        controls.paused = false;
        controls.steps = 0;
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn step_tick(controls: &mut TimeControls) {
        controls.steps += 1;
    }

    #[cfg(all(feature = "rewind", feature = "foresight", feature = "debug-overlay"))]
    pub(crate) fn pin(&self, controls: &mut TimeControls, epoch: u64) {
        controls.pinned = Some(Pinned { epoch, in_pause: self.is_paused(controls) });
        controls.paused = true;
        controls.steps = 0;
    }

    #[cfg(all(feature = "rewind", feature = "foresight", feature = "debug-overlay"))]
    pub(crate) fn unpin(controls: &mut TimeControls) {
        if let Some(pin) = controls.pinned.take()
            && !pin.in_pause
        {
            Self::resume(controls);
        }
    }

    #[cfg(all(feature = "rewind", feature = "foresight", feature = "debug-overlay"))]
    pub(crate) fn is_pinned(&self, controls: &TimeControls, epoch: u64) -> bool {
        self.is_paused(controls) && controls.steps == 0 && controls.pinned.is_some_and(|pin| pin.epoch == epoch)
    }

    #[cfg(all(feature = "rewind", feature = "foresight", feature = "debug-overlay"))]
    pub(crate) fn forget_ended_pin(&self, controls: &mut TimeControls, epoch: u64) {
        if !self.is_pinned(controls, epoch) {
            controls.pinned = None;
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn set_debug_speed(controls: &mut TimeControls, speed: f32) {
        if speed.is_finite() {
            controls.speed = speed.clamp(0.01, 1.0);
        }
    }

    pub(crate) fn render_alpha(&self, time: &Time) -> f32 {
        if time.hitstop_ticks() > 0 {
            0.0
        } else if time.world_paused() || time.is_rewinding() {
            1.0
        } else {
            self.alpha
        }
    }

    pub(crate) fn real_alpha(&self) -> f32 {
        self.real_alpha
    }

    pub(crate) fn drive_advance(
        &mut self,
        #[cfg_attr(feature = "rewind", allow(unused_mut))] mut controls: ControlsMut<'_>,
        dt: f64,
        sim: &mut SimState,
        run_game_tick: &mut dyn FnMut(&mut Self, ControlsMut<'_>, &mut SimState),
    ) -> (u32, bool) {
        let step = 1.0 / sim.time.tick_rate as f64;
        #[cfg(feature = "rewind")]
        if self.history.is_some() && controls.paused {
            let steps = std::mem::take(&mut controls.steps);
            for _ in 0..steps {
                run_game_tick(self, controls, sim);
                sim.fx.tick(true);
            }
            (self.accumulator, self.real_accumulator) = (0.0, 0.0);
            (self.alpha, self.real_alpha) = (1.0, 1.0);
            return (steps, true);
        }
        let due = step * (1.0 - 1e-9);
        #[cfg(feature = "rewind")]
        let speed = controls.speed as f64;
        #[cfg(not(feature = "rewind"))]
        let speed = 1.0;
        self.accumulator += dt * sim.time.scale() as f64 * speed;
        let mut ran = 0;
        while self.accumulator >= due {
            if ran < MAX_CATCH_UP {
                #[cfg(feature = "rewind")]
                run_game_tick(self, controls, sim);
                #[cfg(not(feature = "rewind"))]
                run_game_tick(self, (), sim);
                ran += 1;
            }
            self.accumulator -= step;
            #[cfg(feature = "rewind")]
            if self.history.is_some() && controls.paused {
                self.accumulator = 0.0;
            }
        }
        #[cfg(not(feature = "rewind"))]
        let _ = &mut controls;
        self.alpha = (self.accumulator / step).max(0.0) as f32;
        self.real_accumulator += dt;
        let mut real_ran = 0;
        while self.real_accumulator >= due {
            if real_ran < MAX_CATCH_UP {
                sim.fx.tick(true);
                real_ran += 1;
            }
            self.real_accumulator -= step;
        }
        self.real_alpha = (self.real_accumulator / step).max(0.0) as f32;
        (ran, false)
    }

    pub(crate) fn take_input(&mut self, sim: &mut SimState, input: &mut Input, mouse_world: Vec2, mouse_screen: Vec2) {
        let played = sim.time.played();
        if let Some(log) = &self.playing
            && let Some(frame) = log.get(played)
        {
            if played == log.start_tick()
                && let Some(seed) = log.seed()
            {
                sim.rng = Rng::from_state(seed);
            }
            input.set_frame_with_text(frame, log.text_at(played));
        } else {
            input.mouse_world = mouse_world;
            input.sync_mouse_screen(mouse_screen);
            input.begin_tick();
        }
        if let Some(log) = &mut self.recording {
            if let Some(start) = &mut self.retention.manual
                && start.from == played
            {
                start.seed = Some(sim.rng.state());
            }
            log.record(played, sim.rng.state(), input.frame());
            let text = input.text();
            if !text.is_empty() {
                log.record_text(played, text);
            }
        }
        input.remember(played);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_tick(
        &mut self,
        controls: ControlsMut<'_>,
        sim: &mut SimState,
        mut scripts: ScriptsMut<'_>,
        driver: &mut dyn TickDriver,
        input: &mut Input,
        audio: &mut Audio,
        mouse_world: Vec2,
        mouse_screen: Vec2,
    ) -> TickOutcome {
        #[cfg(not(feature = "sim-actors"))]
        let _ = &mut scripts;
        #[cfg(not(feature = "rewind"))]
        let _ = controls;
        #[cfg(feature = "rewind")]
        {
            if let Some(history) = &mut self.history {
                history.record(
                    sim.time.played(),
                    sim,
                    #[cfg(feature = "sim-actors")]
                    scripts.as_deref(),
                    driver.game_any(),
                );
                let keep = controls.history as u64;
                if self.retention.prunable_by_history()
                    && let Some(log) = &mut self.recording
                    && log.len() as u64 > keep * 2
                {
                    log.drop_before(sim.time.played().saturating_sub(keep));
                }
            }
            if !sim.time.is_rewinding()
                && let Some(ring) = &mut self.rewind_ring
            {
                ring.record(
                    sim.time.tick,
                    sim,
                    #[cfg(feature = "sim-actors")]
                    scripts.as_deref(),
                    driver.game_any(),
                );
                sim.time.set_rewind_reach(ring.oldest_reachable(sim).map_or(0, |oldest| sim.time.tick + 1 - oldest));
            }
        }

        #[allow(unused_mut)]
        let mut input_taken = false;
        #[allow(unused_mut)]
        let mut stepped_back = false;
        let mut world_stepped = false;
        #[cfg(feature = "rewind")]
        if sim.time.is_rewinding() {
            input.stop_rumble();
            if self.rewind_ring.is_none() {
                sim.time.rewinding(false);
            } else {
                self.take_input(sim, input, mouse_world, mouse_screen);
                input_taken = true;
                #[cfg(feature = "sim-actors")]
                let s = scripts.as_deref_mut();
                #[cfg(not(feature = "sim-actors"))]
                let s = ();
                #[cfg(feature = "clips")]
                let clip_req = &mut self.clip_request;
                #[cfg(not(feature = "clips"))]
                let clip_req = ();
                driver.on_phase(TickPhase::WhileRewinding, sim, s, input, audio, clip_req);
                if sim.time.is_rewinding() {
                    if let Some(ring) = &mut self.rewind_ring {
                        let to = sim.time.tick.saturating_sub(sim.time.rewind_speed() as u64);
                        match ring.restore_rewind(
                            to,
                            sim,
                            #[cfg(feature = "sim-actors")]
                            scripts.as_deref_mut(),
                            driver.game_any_mut(),
                        ) {
                            Ok((_, before)) => driver.on_rewound(before),
                            Err(why) => {
                                eprintln!("voidlith: time held going back could not go further: {why}");
                                sim.time.rewinding(false);
                            }
                        }
                        sim.time.set_rewind_reach(ring.oldest_reachable(sim).map_or(0, |oldest| sim.time.tick.saturating_sub(oldest)));
                    }
                    sim.time.advance_played();
                    stepped_back = true;
                    input.stop_rumble();
                }
            }
        }
        #[cfg(not(feature = "rewind"))]
        if sim.time.is_rewinding() {
            input.stop_rumble();
            sim.time.rewinding(false);
        }

        if !stepped_back {
            let mut ran_body = false;
            world_stepped = voidlith_sim::step_sim::forward_tick(sim, |sim, held| {
                ran_body = true;
                if !input_taken {
                    self.take_input(sim, input, mouse_world, mouse_screen);
                }
                #[cfg(feature = "sim-actors")]
                let s = scripts.as_deref_mut();
                #[cfg(not(feature = "sim-actors"))]
                let s = ();
                #[cfg(feature = "clips")]
                let clip_req = &mut self.clip_request;
                #[cfg(not(feature = "clips"))]
                let clip_req = ();
                driver.on_phase(TickPhase::Update { held }, sim, s, input, audio, clip_req);
            });
            if !ran_body {
                input.tick_rumble();
            }
        }
        if sim.time.world_paused() {
            input.stop_rumble();
        }

        #[cfg(feature = "rewind")]
        {
            if let Some(ticks) = sim.time.take_rewind_request() {
                input.stop_rumble();
                if let Some(ring) = &mut self.rewind_ring {
                    let to = sim.time.tick.saturating_sub(ticks);
                    match ring.restore_rewind(
                        to,
                        sim,
                        #[cfg(feature = "sim-actors")]
                        scripts.as_deref_mut(),
                        driver.game_any_mut(),
                    ) {
                        Ok((_, before)) => driver.on_rewound(before),
                        Err(why) => {
                            eprintln!("voidlith: the rewind the game asked for could not be done: {why}");
                        }
                    }
                }
            }
            if sim.time.is_rewinding() || controls.replaying || self.is_paused(controls) {
                input.stop_rumble();
            }
            self.hush_while_rewinding(sim.time.is_rewinding(), audio);
            if controls.replaying && !self.playing_input(sim.time.played()) {
                controls.replaying = false;
                controls.paused = self.history.is_some();
                self.playing = None;
            }
        }
        TickOutcome {
            #[cfg(feature = "clips")]
            clip: self.clip_request.take(),
            world_stepped,
        }
    }

    #[cfg(feature = "rewind")]
    fn hush_while_rewinding(&mut self, rewinding: bool, audio: &mut Audio) {
        match (rewinding, self.rewind_hushed) {
            (true, None) => {
                let paused = audio.bus_paused(Bus::Effects);
                if !paused {
                    audio.pause_bus(Bus::Effects);
                }
                self.rewind_hushed = Some(!paused);
            }
            (false, Some(we_paused)) => {
                if we_paused {
                    audio.resume_bus(Bus::Effects);
                }
                self.rewind_hushed = None;
            }
            _ => {}
        }
    }

    pub(crate) fn playing_input(&self, played: u64) -> bool {
        self.playing.as_ref().is_some_and(|log| log.get(played).is_some())
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn history_range(&self) -> Option<(u64, u64)> {
        self.history.as_ref()?.range()
    }

    pub(crate) fn record_input(&mut self, ticks: usize) {
        let from = match &self.recording {
            Some(log) if self.retention.rolling_checkpoints() || self.retention.history > 0 => log.end_tick(),
            _ => {
                self.recording = Some(InputLog::with_capacity(ticks));
                0
            }
        };
        self.retention.manual = Some(ManualStart { from, seed: None });
    }

    pub(crate) fn input_log(&self) -> Option<&InputLog> {
        self.recording.as_ref()
    }

    pub(crate) fn stop_recording(&mut self) -> Option<InputLog> {
        let start = self.retention.manual.take();
        let mut log = if self.retention.active() { self.recording.clone() } else { self.recording.take() }?;
        if let Some(start) = start
            && start.from > log.start_tick()
        {
            log.start_at(start.from, start.seed);
        }
        Some(log)
    }

    #[cfg(feature = "clips")]
    pub(crate) fn set_clips_retention(&mut self, enabled: bool, initial_capacity: usize) {
        self.retention.clips = enabled;
        self.sync_rolling_log(enabled, initial_capacity);
    }

    #[cfg(feature = "bugs")]
    pub(crate) fn set_bugs_retention(&mut self, enabled: bool, initial_capacity: usize) {
        self.retention.bugs = enabled;
        self.sync_rolling_log(enabled, initial_capacity);
    }

    #[cfg(any(feature = "clips", feature = "bugs"))]
    fn sync_rolling_log(&mut self, enabled: bool, initial_capacity: usize) {
        if enabled {
            if self.recording.as_ref().is_none_or(|log| log.is_empty()) {
                let cap = initial_capacity.max(self.retention.history * 2 + 2);
                self.recording = Some(InputLog::with_capacity(cap));
            }
        } else if !self.retention.active() {
            self.recording = None;
        }
    }

    #[cfg(feature = "save")]
    pub(crate) fn prune_for_checkpoints(&mut self, now_played: u64, checkpoint_floor: u64) {
        if self.retention.manual.is_some() || !self.retention.rolling_checkpoints() {
            return;
        }
        #[cfg_attr(not(feature = "rewind"), allow(unused_mut))]
        let mut target = checkpoint_floor;
        #[cfg(feature = "rewind")]
        if self.retention.history > 0 {
            target = target.min(now_played.saturating_sub(self.retention.history as u64));
            if let Some(oldest_snap) = self.history.as_ref().and_then(|h| h.oldest()) {
                target = target.min(oldest_snap);
            }
        }
        #[cfg(not(feature = "rewind"))]
        let _ = now_played;
        if let Some(log) = &mut self.recording
            && target > log.start_tick()
        {
            log.drop_before(target);
        }
    }

    pub(crate) fn play_input(&mut self, log: InputLog) {
        self.playing = Some(log);
    }

    #[cfg(feature = "bugs")]
    pub(crate) fn start_bug_replay(&mut self, controls: ControlsMut<'_>, log: InputLog) {
        #[cfg(not(feature = "rewind"))]
        let _ = controls;
        if log.is_empty() {
            self.playing = None;
            #[cfg(feature = "rewind")]
            {
                controls.replaying = false;
                controls.paused = self.history.is_some();
                controls.steps = 0;
            }
        } else {
            self.playing = Some(log);
            #[cfg(feature = "rewind")]
            {
                controls.replaying = true;
                controls.paused = false;
                controls.steps = 0;
            }
        }
    }

    pub(crate) fn stop_playing(&mut self) -> Option<InputLog> {
        self.playing.take()
    }

    #[cfg(feature = "clips")]
    pub(crate) fn disable_live_tools(&mut self, controls: ControlsMut<'_>) {
        #[cfg(not(feature = "rewind"))]
        let _ = controls;
        #[cfg(feature = "rewind")]
        {
            self.history = None;
            controls.keys = None;
            controls.history = 0;
        }
        self.recording = None;
        self.retention = LogRetention::default();
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn forget_rewind(&mut self, sim: &mut SimState) {
        if let Some(ring) = &mut self.rewind_ring {
            ring.clear();
            sim.time.set_rewind_reach(0);
        }
    }

    #[cfg(feature = "save")]
    pub(crate) fn clear_history(&mut self, controls: ControlsMut<'_>, sim: &mut SimState) {
        #[cfg(not(feature = "rewind"))]
        let _ = controls;
        #[cfg(feature = "rewind")]
        {
            if let Some(history) = &mut self.history {
                history.clear();
            }
            if let Some(ring) = &mut self.rewind_ring {
                ring.clear();
            }
            controls.replaying = false;
            controls.steps = 0;
            controls.error.clear();
        }
        if let Some(log) = &mut self.recording {
            log.clear();
        }
        if let Some(manual) = &mut self.retention.manual {
            manual.from = sim.time.played();
            manual.seed = None;
        }
        self.playing = None;
        self.accumulator = 0.0;
        self.alpha = 0.0;
        self.real_accumulator = 0.0;
        self.real_alpha = 0.0;
        #[cfg(feature = "clips")]
        {
            self.clip_request = None;
        }
        sim.time.set_rewind_reach(0);
        sim.time.clear_rewind_request();
    }

    #[cfg(feature = "rewind")]
    fn save_present(&mut self, sim: &SimState, #[cfg(feature = "sim-actors")] scripts: Option<&ScriptHost>, game: &dyn Any) {
        if let Some(history) = &mut self.history
            && history.range().is_none_or(|(_, newest)| newest < sim.time.played())
        {
            history.record(
                sim.time.played(),
                sim,
                #[cfg(feature = "sim-actors")]
                scripts,
                game,
            );
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn commit_edit(&mut self, controls: &mut TimeControls, sim: &SimState, #[cfg(feature = "sim-actors")] scripts: Option<&ScriptHost>, game: &dyn Any) {
        let played = sim.time.played();
        if let Some(history) = &mut self.history {
            history.record(
                played,
                sim,
                #[cfg(feature = "sim-actors")]
                scripts,
                game,
            );
        }
        if let Some(log) = &mut self.recording {
            log.drop_from(played);
        }
        self.playing = None;
        controls.replaying = false;
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn scrub_to_with_scripts(
        &mut self,
        controls: &mut TimeControls,
        tick: u64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
    ) -> Result<u64, String> {
        let result = self.scrub_inner(
            controls,
            tick,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        );
        controls.error = result.as_ref().err().cloned().unwrap_or_default();
        result
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn scrub_by_with_scripts(
        &mut self,
        controls: &mut TimeControls,
        ticks: i64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
    ) -> Result<u64, String> {
        self.scrub_to_with_scripts(
            controls,
            sim.time.played().saturating_add_signed(ticks),
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        )
    }

    #[cfg(feature = "rewind")]
    fn scrub_inner(
        &mut self,
        controls: &mut TimeControls,
        tick: u64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
    ) -> Result<u64, String> {
        if self.history.is_none() {
            return Err("the time controls are off: call Engine::enable_time_controls first".into());
        }
        self.save_present(
            sim,
            #[cfg(feature = "sim-actors")]
            scripts.as_deref(),
            game,
        );
        let (oldest, newest) = self.history.as_ref().expect("checked above").range().ok_or("there is no history yet")?;
        let at = self.history.as_ref().expect("checked above").restore_scrub(
            tick.clamp(oldest, newest),
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        )?;
        self.forget_rewind(sim);
        controls.paused = true;
        controls.steps = 0;
        controls.replaying = false;
        self.playing = None;
        Ok(at)
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn replay_recorded_with_hot_reload(
        &mut self,
        controls: &mut TimeControls,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        hot_reload: Option<&crate::hot_reload::HotReload>,
    ) -> Result<u64, String> {
        let result = self.replay_inner(
            controls,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            hot_reload,
        );
        controls.error = result.as_ref().err().cloned().unwrap_or_default();
        result
    }

    #[cfg(feature = "rewind")]
    fn replay_inner(
        &mut self,
        controls: &mut TimeControls,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        hot_reload: Option<&crate::hot_reload::HotReload>,
    ) -> Result<u64, String> {
        if self.history.is_none() {
            return Err("the time controls are off: call Engine::enable_time_controls first".into());
        }
        let played = sim.time.played();
        let log = self.recording.as_ref().filter(|log| log.get(played).is_some()).ok_or("there is no recorded input from this moment on: scrub back first")?.clone();
        let end = log.end_tick();
        #[cfg(feature = "lua")]
        if let (Some(hr), Some(scripts)) = (hot_reload, scripts) {
            hr.reload_scripts_if_enabled(scripts);
        }
        #[cfg(not(feature = "lua"))]
        let _ = hot_reload;
        #[cfg(all(feature = "sim-actors", not(feature = "lua")))]
        let _ = scripts;
        self.play_input(log);
        controls.replaying = true;
        controls.paused = false;
        controls.steps = 0;
        Ok(end)
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn handle_keys(
        &mut self,
        controls: &mut TimeControls,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] mut scripts: Option<&mut ScriptHost>,
        game: &mut dyn Any,
        input: &Input,
        hot_reload: Option<&crate::hot_reload::HotReload>,
    ) {
        let Some(keys) = controls.keys else { return };
        let [pause, step, slower, faster, replay] = [keys.pause, keys.step, keys.slower, keys.faster, keys.replay].map(|k| input.frame_pressed(k));
        if pause {
            if controls.paused { Self::resume(controls) } else { Self::pause(controls) }
        }
        if step {
            Self::pause(controls);
            Self::step_tick(controls);
        }
        if slower || faster {
            let at = DEBUG_SPEEDS.iter().position(|&s| s <= controls.speed).unwrap_or(DEBUG_SPEEDS.len() - 1);
            let next = if slower { (at + 1).min(DEBUG_SPEEDS.len() - 1) } else { at.saturating_sub(1) };
            controls.speed = DEBUG_SPEEDS[next];
        }
        let by = if input.frame_down(keys.fast) { 5 } else { 1 };
        if input.frame_down(keys.back) {
            let _ = self.scrub_by_with_scripts(
                controls,
                -by,
                sim,
                #[cfg(feature = "sim-actors")]
                scripts.as_deref_mut(),
                game,
            );
        } else if input.frame_down(keys.forward) {
            let _ = self.scrub_by_with_scripts(
                controls,
                by,
                sim,
                #[cfg(feature = "sim-actors")]
                scripts.as_deref_mut(),
                game,
            );
        }
        if replay {
            let _ = self.replay_recorded_with_hot_reload(
                controls,
                sim,
                #[cfg(feature = "sim-actors")]
                scripts,
                hot_reload,
            );
        }
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn status_line(&self, controls: &TimeControls, time: &Time, out: &mut crate::gfx::frame::StackStr<96>, columns: usize) {
        use std::fmt::Write;
        let c = controls;
        if self.history.is_none() || !c.show || !(c.paused || c.replaying || c.speed != 1.0 || !c.error.is_empty()) {
            return;
        }
        if !c.error.is_empty() {
            let _ = write!(out, "{}", &c.error[..c.error.len().min(columns.min(90))]);
            return;
        }
        if c.paused && c.pinned.is_some() {
            let _ = write!(out, "FILM PINNED");
            return;
        }
        let _ = write!(out, "{}", if c.replaying { "REPLAY" } else if c.paused { "PAUSED" } else { "SLOW" });
        if c.speed != 1.0 {
            let _ = write!(out, " X{:.2}", c.speed);
        }
        let _ = write!(out, "  TICK {}", time.played());
        let places = columns.saturating_sub(out.as_str().len() + 12).min(20) as u64;
        if let Some((oldest, newest)) = self.history_range()
            && places >= 4
        {
            let now = time.played();
            let newest = newest.max(now);
            let end = if c.replaying { self.playing.as_ref().map_or(newest, |log| log.end_tick()) } else { newest };
            let span = end.saturating_sub(oldest).max(1);
            let at = (now.saturating_sub(oldest) * places / span).min(places);
            let _ = write!(out, "  [");
            for i in 0..=places {
                let _ = write!(out, "{}", if i == at { '#' } else { '-' });
            }
            let behind = end.saturating_sub(now);
            let _ = write!(out, "] -{}.{}S", behind / time.tick_rate as u64, behind % time.tick_rate as u64 * 10 / time.tick_rate as u64);
        }
    }

    #[cfg(feature = "rewind")]
    fn enable_time_controls_with(&mut self, controls: &mut TimeControls, ticks: usize, ring: Box<dyn SnapshotRing>) {
        self.history = Some(ring);
        controls.history = ticks;
        self.retention.history = ticks;
        if self.recording.is_none() {
            self.recording = Some(InputLog::with_capacity(ticks * 2 + 2));
        }
    }

    #[cfg(feature = "rewind")]
    fn keep_rewind_with(&mut self, ticks: usize, ring: Option<Box<dyn SnapshotRing>>, sim: &mut SimState) {
        self.rewind_ring = ring;
        self.rewind_capacity = ticks;
        sim.time.set_rewind_reach(0);
    }
}

/// Callback seam driving `TimelineCore::run_tick` without generic monomorphization.
pub(crate) trait TickDriver {
    #[cfg(feature = "rewind")]
    fn game_any(&self) -> &dyn Any;
    #[cfg(feature = "rewind")]
    fn game_any_mut(&mut self) -> &mut dyn Any;
    fn on_phase(
        &mut self,
        phase: TickPhase,
        sim: &mut SimState,
        scripts: ScriptsMut<'_>,
        input: &mut Input,
        audio: &mut Audio,
        clip_request: ClipRequestMut<'_>,
    );
    #[cfg(feature = "rewind")]
    fn on_rewound(&mut self, before: &dyn Any);
}

struct CpuTickDriver<'a, G, U, W, R> {
    game: &'a mut G,
    on_update: &'a mut U,
    #[cfg_attr(not(feature = "rewind"), allow(dead_code))]
    on_while_rewinding: &'a mut W,
    #[cfg_attr(not(feature = "rewind"), allow(dead_code))]
    on_rewound: &'a mut R,
    #[cfg(not(feature = "clips"))]
    clip_slot: Option<f32>,
}

impl<G: 'static, U, W, R> TickDriver for CpuTickDriver<'_, G, U, W, R>
where
    U: FnMut(&mut SimState, &mut G, &mut Input, &mut Option<f32>),
    W: FnMut(&mut SimState, &mut G, &mut Input),
    R: FnMut(&mut G, &G),
{
    #[cfg(feature = "rewind")]
    fn game_any(&self) -> &dyn Any {
        self.game
    }
    #[cfg(feature = "rewind")]
    fn game_any_mut(&mut self) -> &mut dyn Any {
        self.game
    }
    fn on_phase(
        &mut self,
        phase: TickPhase,
        sim: &mut SimState,
        _scripts: ScriptsMut<'_>,
        input: &mut Input,
        _audio: &mut Audio,
        clip: ClipRequestMut<'_>,
    ) {
        match phase {
            #[cfg(feature = "rewind")]
            TickPhase::WhileRewinding => (self.on_while_rewinding)(sim, self.game, input),
            TickPhase::Update { .. } => {
                #[cfg(feature = "clips")]
                (self.on_update)(sim, self.game, input, clip);
                #[cfg(not(feature = "clips"))]
                {
                    let _ = clip;
                    (self.on_update)(sim, self.game, input, &mut self.clip_slot);
                }
                sim.fx.clear_transition_events();
            }
        }
    }
    #[cfg(feature = "rewind")]
    fn on_rewound(&mut self, before: &dyn Any) {
        let before = before.downcast_ref::<G>().expect("Timeline before type mismatch");
        (self.on_rewound)(self.game, before);
    }
}

/// Phase invoked by `TimelineCore::run_tick` during a single game tick.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum TickPhase {
    /// Time is held going back (`Time::rewinding`); runs `Game::while_rewinding`.
    #[cfg(feature = "rewind")]
    WhileRewinding,
    /// Normal tick update (`held` reflects `Time::world_paused`).
    Update { held: bool },
}

/// Outcome returned by `TimelineCore::run_tick` so `EngineHost` can act on renderer-side counters
/// and clip requests without `Timeline` importing `Renderer`.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct TickOutcome {
    #[cfg(feature = "clips")]
    pub clip: Option<f32>,
    /// True when the world clock advanced this tick (`Engine` increments `renderer.sim_steps`).
    pub world_stepped: bool,
}

/// Optional mutable scripts handle threaded through `TimelineCore::run_tick` (`()` without `sim-actors`).
#[cfg(feature = "sim-actors")]
pub(crate) type ScriptsMut<'a> = Option<&'a mut ScriptHost>;
#[cfg(not(feature = "sim-actors"))]
pub(crate) type ScriptsMut<'a> = ();

/// Clip request mailbox threaded through `TimelineCore::run_tick` (`()` without `clips`).
#[cfg(feature = "clips")]
pub(crate) type ClipRequestMut<'a> = &'a mut Option<f32>;
#[cfg(not(feature = "clips"))]
pub(crate) type ClipRequestMut<'a> = ();

impl<G> Timeline<G> {
    pub fn new() -> Self {
        Timeline {
            #[cfg(feature = "rewind")]
            controls: TimeControls::default(),
            core: TimelineCore::new(),
            _game: std::marker::PhantomData,
        }
    }

    pub(crate) fn from_parts(
        core: TimelineCore,
        #[cfg(feature = "rewind")] controls: TimeControls,
    ) -> Self {
        Timeline {
            #[cfg(feature = "rewind")]
            controls,
            core,
            _game: std::marker::PhantomData,
        }
    }

    #[cfg(feature = "rewind")]
    #[inline]
    pub(crate) fn controls_ref(&self) -> ControlsRef<'_> {
        &self.controls
    }

    #[cfg(not(feature = "rewind"))]
    #[inline]
    pub(crate) fn controls_ref(&self) -> ControlsRef<'_> {}

    #[cfg(feature = "rewind")]
    #[inline]
    pub(crate) fn split_core(&mut self) -> (&mut TimelineCore, ControlsMut<'_>) {
        (&mut self.core, &mut self.controls)
    }

    #[cfg(not(feature = "rewind"))]
    #[inline]
    pub(crate) fn split_core(&mut self) -> (&mut TimelineCore, ControlsMut<'_>) {
        (&mut self.core, ())
    }

    /// Are the debug time controls enabled?
    #[cfg(feature = "rewind")]
    pub fn time_controls_on(&self) -> bool {
        self.core.time_controls_on()
    }

    /// Is gameplay rewind (`keep_rewind`) enabled?
    #[cfg(feature = "rewind")]
    pub fn rewind_kept(&self) -> bool {
        self.core.rewind_kept()
    }

    /// Is the game paused by the debug time controls?
    pub fn is_paused(&self) -> bool {
        self.core.is_paused(self.controls_ref())
    }

    /// Stops the game (when debug time controls are on).
    #[cfg(feature = "rewind")]
    pub fn pause(&mut self) {
        TimelineCore::pause(&mut self.controls);
    }

    /// Resumes the game from the moment shown.
    #[cfg(feature = "rewind")]
    pub fn resume(&mut self) {
        TimelineCore::resume(&mut self.controls);
    }

    /// While paused: queues one fixed tick to run on the next frame.
    #[cfg(feature = "rewind")]
    pub fn step_tick(&mut self) {
        TimelineCore::step_tick(&mut self.controls);
    }

    /// Sets the debug speed multiplier (clamped to `0.01..=1.0`, NaN/inf ignored).
    #[cfg(feature = "rewind")]
    pub fn set_debug_speed(&mut self, speed: f32) {
        TimelineCore::set_debug_speed(&mut self.controls, speed);
    }

    /// Interpolation alpha to render with, accounting for hit-stop, held world, and held rewind.
    pub fn render_alpha(&self, time: &Time) -> f32 {
        self.core.render_alpha(time)
    }

    /// Real-time interpolation alpha (for `unscaled` effects).
    pub fn real_alpha(&self) -> f32 {
        self.core.real_alpha()
    }

    /// Is the next tick at `played` going to take its input from a replayed log?
    pub fn playing_input(&self, played: u64) -> bool {
        self.core.playing_input(played)
    }

    /// Is recorded input being replayed from a scrubbed moment?
    #[cfg(feature = "rewind")]
    pub fn replaying(&self) -> bool {
        self.controls.replaying
    }

    /// The oldest and newest ticks (in `Time::played`) kept in debug history.
    #[cfg(feature = "rewind")]
    pub fn history_range(&self) -> Option<(u64, u64)> {
        self.core.history_range()
    }

    /// Starts saving the input of every tick from now on, with room for `ticks` ticks.
    pub fn record_input(&mut self, ticks: usize) {
        self.core.record_input(ticks);
    }

    /// The unified input log being recorded, if any.
    pub fn input_log(&self) -> Option<&InputLog> {
        self.core.input_log()
    }

    /// Stops manual recording and returns the recorded log, from the tick `record_input` was
    /// called at.
    pub fn stop_recording(&mut self) -> Option<InputLog> {
        self.core.stop_recording()
    }

    #[cfg(feature = "clips")]
    pub fn set_clips_retention(&mut self, enabled: bool, initial_capacity: usize) {
        self.core.set_clips_retention(enabled, initial_capacity);
    }

    /// Plays a recorded input log from its start tick onward.
    pub fn play_input(&mut self, log: InputLog) {
        self.core.play_input(log);
    }

    /// Stops playing a recorded log and hands it back.
    pub fn stop_playing(&mut self) -> Option<InputLog> {
        self.core.stop_playing()
    }

    #[cfg(feature = "clips")]
    pub(crate) fn disable_live_tools(&mut self) {
        let (core, controls) = self.split_core();
        core.disable_live_tools(controls);
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn forget_rewind(&mut self, sim: &mut SimState) {
        self.core.forget_rewind(sim);
    }

    /// Plays the recorded input again from `sim.time.played()` to the end of the recording,
    /// then pauses.
    #[cfg(feature = "rewind")]
    pub fn replay_recorded(&mut self, sim: &mut SimState) -> Result<u64, String> {
        self.core.replay_recorded_with_hot_reload(
            &mut self.controls,
            sim,
            #[cfg(feature = "sim-actors")]
            None,
            None,
        )
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn replay_recorded_with_hot_reload(
        &mut self,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        hot_reload: Option<&crate::hot_reload::HotReload>,
    ) -> Result<u64, String> {
        self.core.replay_recorded_with_hot_reload(
            &mut self.controls,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            hot_reload,
        )
    }
}

impl<G: 'static> Timeline<G> {
    #[cfg(feature = "rewind")]
    pub(crate) fn commit_edit(&mut self, sim: &SimState, #[cfg(feature = "sim-actors")] scripts: Option<&ScriptHost>, game: &G) {
        self.core.commit_edit(
            &mut self.controls,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        );
    }

    /// Runs `edit` on `(sim, game)` and commits it as the new present of the timeline,
    /// dropping any future history snapshots and truncating the unified input log from `played`.
    #[cfg(feature = "rewind")]
    pub fn edit_state<R>(&mut self, sim: &mut SimState, game: &mut G, edit: impl FnOnce(&mut SimState, &mut G) -> R) -> R {
        let result = edit(sim, game);
        self.commit_edit(
            sim,
            #[cfg(feature = "sim-actors")]
            None,
            game,
        );
        result
    }

    /// Scrubs to `tick` (in `Time::played`), restoring all simulation, world, and game state.
    #[cfg(feature = "rewind")]
    pub fn scrub_to(&mut self, tick: u64, sim: &mut SimState, game: &mut G) -> Result<u64, String> {
        self.core.scrub_to_with_scripts(
            &mut self.controls,
            tick,
            sim,
            #[cfg(feature = "sim-actors")]
            None,
            game,
        )
    }

    /// Scrubs by `ticks` relative to `sim.time.played()`.
    #[cfg(feature = "rewind")]
    pub fn scrub_by(&mut self, ticks: i64, sim: &mut SimState, game: &mut G) -> Result<u64, String> {
        self.core.scrub_by_with_scripts(
            &mut self.controls,
            ticks,
            sim,
            #[cfg(feature = "sim-actors")]
            None,
            game,
        )
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn scrub_to_with_scripts(
        &mut self,
        tick: u64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut G,
    ) -> Result<u64, String> {
        self.core.scrub_to_with_scripts(
            &mut self.controls,
            tick,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        )
    }

    #[cfg(feature = "rewind")]
    pub(crate) fn scrub_by_with_scripts(
        &mut self,
        ticks: i64,
        sim: &mut SimState,
        #[cfg(feature = "sim-actors")] scripts: Option<&mut ScriptHost>,
        game: &mut G,
    ) -> Result<u64, String> {
        self.core.scrub_by_with_scripts(
            &mut self.controls,
            ticks,
            sim,
            #[cfg(feature = "sim-actors")]
            scripts,
            game,
        )
    }

    /// Runs one fixed tick (game time + real time) purely on CPU without a `Renderer`,
    /// returning any pending clip request queued during the tick.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_cpu(
        &mut self,
        sim: &mut SimState,
        game: &mut G,
        input: &mut Input,
        audio: &mut Audio,
        mut on_update: impl FnMut(&mut SimState, &mut G, &mut Input, &mut Option<f32>),
        mut on_while_rewinding: impl FnMut(&mut SimState, &mut G, &mut Input),
        mut on_rewound: impl FnMut(&mut G, &G),
    ) -> Option<f32> {
        #[cfg(not(feature = "rewind"))]
        let _ = (&mut on_while_rewinding, &mut on_rewound);
        let mouse_world = input.mouse_window;
        let mouse_screen = input.mouse_window;
        #[cfg(feature = "sim-actors")]
        let no_scripts = None;
        #[cfg(not(feature = "sim-actors"))]
        let no_scripts = ();
        let mut driver = CpuTickDriver {
            game,
            on_update: &mut on_update,
            on_while_rewinding: &mut on_while_rewinding,
            on_rewound: &mut on_rewound,
            #[cfg(not(feature = "clips"))]
            clip_slot: None,
        };
        let (core, controls) = self.split_core();
        let outcome = core.run_tick(
            controls,
            sim,
            no_scripts,
            &mut driver,
            input,
            audio,
            mouse_world,
            mouse_screen,
        );
        sim.fx.tick(true);
        #[cfg(feature = "clips")]
        {
            outcome.clip
        }
        #[cfg(not(feature = "clips"))]
        {
            let _ = outcome;
            driver.clip_slot
        }
    }

    /// Pure-CPU fixed-tick frame driver for standalone tests and tools (no `Renderer` or GPU).
    /// Returns the number of game ticks run.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_cpu(
        &mut self,
        dt: f64,
        sim: &mut SimState,
        game: &mut G,
        input: &mut Input,
        audio: &mut Audio,
        mut on_update: impl FnMut(&mut SimState, &mut G, &mut Input, &mut Option<f32>),
        mut on_while_rewinding: impl FnMut(&mut SimState, &mut G, &mut Input),
        mut on_rewound: impl FnMut(&mut G, &G),
    ) -> u32 {
        #[cfg(not(feature = "rewind"))]
        let _ = (&mut on_while_rewinding, &mut on_rewound);
        let (core, controls) = self.split_core();
        let (ran, _) = core.drive_advance(controls, dt, sim, &mut |core, controls, sim| {
            let mouse_world = input.mouse_window;
            let mouse_screen = input.mouse_window;
            #[cfg(feature = "sim-actors")]
            let no_scripts = None;
            #[cfg(not(feature = "sim-actors"))]
            let no_scripts = ();
            let mut driver = CpuTickDriver {
                game,
                on_update: &mut on_update,
                on_while_rewinding: &mut on_while_rewinding,
                on_rewound: &mut on_rewound,
                #[cfg(not(feature = "clips"))]
                clip_slot: None,
            };
            let _ = core.run_tick(
                controls,
                sim,
                no_scripts,
                &mut driver,
                input,
                audio,
                mouse_world,
                mouse_screen,
            );
        });
        ran
    }
}

#[cfg(feature = "rewind")]
impl<G: Clone + 'static> Timeline<G> {
    /// Turns debug time controls on, keeping the last `ticks` ticks of snapshots and input.
    pub fn enable_time_controls(&mut self, ticks: usize) {
        let ticks = ticks.max(2);
        // One more than asked for: the present is saved too when scrubbing begins.
        self.core.enable_time_controls_with(&mut self.controls, ticks, Box::new(Ring::<G>::new(ticks + 1)));
    }

    /// Enables gameplay rewind (`Time::rewind` / `Time::rewinding`) for up to `ticks` ticks
    /// back; 0 turns it off.
    pub fn keep_rewind(&mut self, ticks: usize, sim: &mut SimState) {
        let ring = (ticks > 0).then(|| Box::new(Ring::<G>::new(ticks)) as Box<dyn SnapshotRing>);
        self.core.keep_rewind_with(ticks, ring, sim);
    }
}

#[cfg(all(test, feature = "bugs"))]
mod tests {
    use crate::bugs::BugReport;
    use crate::engine::{Config, Ctx, Game};
    use crate::gfx::{Frame, GfxConfig};
    use crate::headless::HeadlessGame;
    use crate::input::{InputFrame, InputLog, Key};

    const FULL: u64 = (1 << 30) / std::mem::size_of::<InputFrame>() as u64;

    #[derive(Clone)]
    struct Walker(f32);

    impl Game for Walker {
        fn update(&mut self, ctx: &mut Ctx) {
            self.0 += ctx.input.value("move");
        }
        fn draw(&self, _: &mut Frame) {}
    }

    fn walker() -> HeadlessGame<Walker> {
        let mut cfg = Config::new("walker");
        cfg.audio = false;
        cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
        HeadlessGame::without_gpu(&cfg, 1, |ctx| {
            ctx.input.bind_axis("move", Key::A, Key::D);
            Walker(0.0)
        })
        .unwrap()
    }

    fn go_to(h: &mut HeadlessGame<Walker>, played: u64) {
        let mut at = h.engine.sim.time.to_save();
        (at.tick, at.played) = (played, played);
        h.engine.sim.time.load_save(&at);
    }

    fn still_log_from_zero(ticks: u64) -> InputLog {
        let mut bytes = b"VLINPUT2".to_vec();
        bytes.extend((std::mem::size_of::<InputFrame>() as u32).to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        for n in [0, 7, ticks] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend((ticks as u32).to_le_bytes());
        bytes.extend(bytemuck::bytes_of(&InputFrame::default()));
        InputLog::from_bytes(&bytes).unwrap()
    }

    #[test]
    fn a_recording_that_fills_its_log_stops_and_the_game_and_its_bug_report_say_so() {
        let mut h = walker();
        h.engine.record_input(16);
        h.engine.timeline.core.recording = Some(still_log_from_zero(FULL));
        go_to(&mut h, FULL);
        h.engine.input.set_key(Key::D, true);
        h.step_ticks(3);
        let log = h.engine.input_log().unwrap();
        assert_eq!((h.engine.game.0, log.start_tick(), log.end_tick()), (3.0, 0, FULL), "the game plays on and the log takes none of its ticks");
        let said = "the input log is full at 4628197 ticks (21.4 hours at 60 a second) and records no tick from 4628197 on";
        assert_eq!(h.engine.all_errors(), [format!("[input] {said}")]);
        assert!(h.engine.assert_no_errors().unwrap_err().contains(said));

        let dir = std::env::temp_dir().join(format!("voidlith-full-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let report = h.engine.save_bug_report(dir.join("full.vlbug")).and_then(BugReport::load);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(report.unwrap().diagnostics.input_error.as_deref(), Some(said));

        let saved = InputLog::from_bytes(&h.engine.stop_recording().unwrap().to_bytes()).unwrap();
        assert_eq!((saved.start_tick(), saved.end_tick(), saved.seed()), (0, FULL, Some(7)));
        go_to(&mut h, FULL - 2);
        h.engine.play_input(saved);
        h.step_ticks(3);
        assert_eq!(h.engine.game.0, 4.0, "a replay plays the last two recorded ticks, still, and then the live key");
    }
}
