//! Fixed-tick time, time scale, hit-stop, and a small deterministic random generator.

use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

#[cfg(feature = "save")]
use crate::bubbles::BubbleSave;
use crate::bubbles::{BubbleShape, BubbleVisual, Bubbles};
use crate::types::PaletteId;
use crate::sim::StateHash;

pub struct Time {
    /// Ticks of game time elapsed. Does not advance during hit-stop. Goes back with a rewind.
    pub tick: u64,
    pub tick_rate: u32,
    scale: f32,
    hitstop: u32,
    quit: bool,
    world_paused: bool,
    /// Ticks played: the same as `tick`, except that a rewind the game asks for does not
    /// turn it back. Recorded input and the time controls count in it (SPEC 15.2).
    played: u64,
    /// Ticks the world has moved (`world_ticks`).
    world: u64,
    /// How far back the game asked to rewind in this tick (`rewind`), done after the tick.
    rewind_request: Option<u64>,
    /// How far back a rewind asked for in this tick can reach: set before each tick.
    rewind_reach: u64,
    /// Time is going back, a step every tick (`rewinding`), and how many snapshots a step is.
    rewinding: bool,
    rewind_speed: u8,
    /// Places where time runs at another rate (`bubble`).
    bubbles: Bubbles,
}

/// A copy of `Time`'s snapshotted clock and bubble fields, made by `Time::save` and put
/// back by `Time::restore` (or `Time::restore_rewind`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TimeSnapshot {
    tick: u64,
    played: u64,
    world: u64,
    scale: f32,
    hitstop: u32,
    world_paused: bool,
    rewinding: bool,
    rewind_speed: u8,
    bubbles: Bubbles,
}

impl Default for TimeSnapshot {
    fn default() -> Self {
        TimeSnapshot {
            tick: 0,
            played: 0,
            world: 0,
            scale: 1.0,
            hitstop: 0,
            world_paused: false,
            rewinding: false,
            rewind_speed: 1,
            bubbles: Bubbles::default(),
        }
    }
}

impl TimeSnapshot {
    /// The game tick at the moment this snapshot was taken.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// The ticks played at the moment this snapshot was taken.
    pub fn played(&self) -> u64 {
        self.played
    }
}

/// World Save DTO for [`Time`] and its time [`Bubbles`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeSave {
    pub tick: u64,
    pub played: u64,
    pub world: u64,
    pub tick_rate: u32,
    pub scale: f32,
    pub hitstop: u32,
    pub world_paused: bool,
    pub rewinding: bool,
    pub rewind_speed: u8,
    pub bubbles: Vec<BubbleSave>,
    /// Was hit-stop turned off? In saves from format 7 on, and written only when set. The
    /// clock has no such setting: `Time::to_save` writes it clear and `Time::load_save`
    /// does not read it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hitstop_off: bool,
}

/// The fewest and most snapshots a held rewind steps back each tick (`Time::set_rewind_speed`).
pub const REWIND_SPEED_RANGE: (u32, u32) = (1, 4);

/// The slowest and fastest time scale. Not zero, because a game whose `update` never runs
/// could not set the scale back. Not above 4, because at most 5 ticks run per displayed frame.
pub const TIME_SCALE_RANGE: (f32, f32) = (0.05, 4.0);

impl Time {
    pub fn new(tick_rate: u32) -> Time {
        Time {
            tick: 0,
            tick_rate,
            scale: 1.0,
            hitstop: 0,
            quit: false,
            world_paused: false,
            played: 0,
            world: 0,
            rewind_request: None,
            rewind_reach: 0,
            rewinding: false,
            rewind_speed: 1,
            bubbles: Bubbles::default(),
        }
    }

    /// Seconds per tick.
    pub fn dt(&self) -> f32 {
        1.0 / self.tick_rate as f32
    }

    /// Slow motion or fast forward: how much game time passes per second of real time. 1 is
    /// normal, 0.5 runs half as many ticks per second. Every tick is still a whole tick, so
    /// the game plays out the same way, only slower; `Frame::alpha` keeps the motion smooth.
    /// Clamped to `TIME_SCALE_RANGE`; a value that is not a number is ignored.
    pub fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() {
            self.scale = scale.clamp(TIME_SCALE_RANGE.0, TIME_SCALE_RANGE.1);
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Freezes the game for `ticks` ticks. Effects keep animating.
    pub fn hitstop(&mut self, ticks: u32) {
        self.hitstop = self.hitstop.max(ticks);
    }

    /// Holds the world while the game goes on: for a pause screen. From the next tick, and
    /// until it is lifted, every tick still reads the input and runs `Game::update`, so a
    /// menu can be driven, and effects on real time (`.unscaled()`) go on; but the weather,
    /// the scripts, the actors, the terrain's materials, the particles and the effects on
    /// game time stand still. The tick count goes on, so recorded input stays tick for
    /// tick; the world's clock (`world_ticks`) does not, and the world moves by it, so it
    /// goes on after the hold as it would have without one. Frames are drawn at alpha 1,
    /// since nothing moves between ticks, and what goes by the world's clock (animated
    /// tiles, colour cycles, the gusts) holds still. Sound is not paused by this: pause it
    /// with `Audio::pause_all` or `pause_bus`.
    pub fn pause_world(&mut self, paused: bool) {
        self.world_paused = paused;
    }

    /// The world is held (`pause_world`).
    pub fn world_paused(&self) -> bool {
        self.world_paused
    }

    /// Ticks played since the game began. The same as `tick`, except that a rewind the
    /// game asks for (`rewind`) does not turn it back, so it never goes back during play;
    /// only the time controls' scrubber and `Engine::restore` set it back. Recorded input
    /// (`InputLog`) and the time controls' history count in it.
    pub fn played(&self) -> u64 {
        self.played
    }

    /// Ticks the world has moved: the same as `tick`, except that it stands still while the
    /// world is held (`pause_world`). It goes back with a rewind and is in snapshots and
    /// World Saves (not in the state hash). Every step that moves the world goes by it: the
    /// terrain's materials, the weather's rain on the world, burning actors, the waves actors
    /// make and the clock animated tiles are solid by; so does what must agree with them
    /// (`light_at`, the weather's look and wind, animated tiles' frames, the wind's gusts).
    /// Colour cycles turn by it (`Settings::cycles`), so a paused game holds them still.
    pub fn world_ticks(&self) -> u64 {
        self.world
    }

    /// The time, in ms, animated tiles are at between ticks: the frame they are drawn in
    /// and solid by until the next tick moves the world. It is that of the last tick that
    /// moved it, whose clock read `world_ticks() - 1` (`tile_clock_ms`); during a tick the
    /// engine sets the world's from `world_ticks()` (`World::set_tile_clock_ticks`). A
    /// restore and a World Save give it to the world, and the engine to the renderer
    /// (`Renderer::set_tile_clock`) every frame.
    #[cfg(feature = "sim-world")]
    pub fn tile_clock_ms(&self) -> u64 {
        crate::world::tile_clock_ms(self.world.saturating_sub(1), self.tick_rate)
    }

    /// The animated-tile clock, in ms, corresponding to a saved [`TimeSnapshot`].
    #[cfg(all(feature = "rewind", feature = "sim-world"))]
    pub(crate) fn tile_clock_ms_for(&self, snap: &TimeSnapshot) -> u64 {
        crate::world::tile_clock_ms(snap.world.saturating_sub(1), self.tick_rate)
    }

    /// Turns the world back `ticks` ticks, for a game where rewinding is part of play. It
    /// needs `Engine::keep_rewind`; without it nothing happens. Only a request: the engine
    /// restores the snapshot after this tick, scripts and actors included, and before the
    /// next one, so no tick sees half a world. The moment it lands on is `ticks` ticks
    /// before the end of this tick: `rewind(1)` undoes this tick. A rewind further back
    /// than `rewind_range` goes to the oldest moment it can reach. Asked for more than once in a
    /// tick, the furthest back wins. Everything in a snapshot goes back, the game's own
    /// state too; what the game keeps across a rewind it carries over in `Game::rewound`.
    pub fn rewind(&mut self, ticks: u64) {
        self.rewind_request = Some(self.rewind_request.map_or(ticks, |asked| asked.max(ticks)));
    }

    /// How many ticks back a rewind asked for in this tick can go: 0 without
    /// `Engine::keep_rewind`, and at most the ticks it keeps. It is cut off where the edit
    /// logs end (`World::keep_edits`): a snapshot whose terrain or tile edits have left the
    /// log cannot be reached, nor can any older one.
    pub fn rewind_range(&self) -> u64 {
        self.rewind_reach
    }

    /// Holds time going back, for as long as it is on: in each tick from the next one on,
    /// the engine steps the world back through the ring that `Engine::keep_rewind` keeps,
    /// `rewind_speed` snapshots at a time, and `draw` shows each moment it lands on. Neither
    /// `update` nor the scripts run while it is on, nor does anything in the world move;
    /// the game's `Game::while_rewinding` runs instead, before each step, and turns it off
    /// with `rewinding(false)`, after which that same tick plays on from the moment shown.
    /// A step back that would pass the oldest moment it can reach (`rewind_range`) stays on
    /// it. Sounds playing on the effects bus are paused while it is on. Without
    /// `Engine::keep_rewind` it does nothing.
    pub fn rewinding(&mut self, on: bool) {
        self.rewinding = on;
    }

    /// Is time going back (`rewinding`)? `Frame::rewinding` says the same to `draw`.
    pub fn is_rewinding(&self) -> bool {
        self.rewinding
    }

    /// How many snapshots each tick of a held rewind steps back: 1 (the default) goes back
    /// at the speed time came, 4 at four times it. Clamped to `REWIND_SPEED_RANGE`.
    pub fn set_rewind_speed(&mut self, snapshots: u32) {
        self.rewind_speed = snapshots.clamp(REWIND_SPEED_RANGE.0, REWIND_SPEED_RANGE.1) as u8;
    }

    pub fn rewind_speed(&self) -> u32 {
        self.rewind_speed as u32
    }

    /// Sets a time bubble, or moves it and changes its rate if bubble `id` exists: a circle
    /// or a rectangle of the world (`BubbleShape`) where time runs at `rate`, from 0 (held
    /// still) to 4 (`BUBBLE_RATE_RANGE`). Inside it each actor's time count grows by the rate
    /// every tick, and the actor moves and runs its behaviour once for each whole unit, so
    /// at 0.5 it steps every other tick and at 2 twice a tick; particles scale each step by
    /// the rate where they are; and each region of 16 by 16 pixels of the terrain's
    /// materials takes the steps the rate at its middle gives, so sand falls and fire burns
    /// at that rate (`Terrain::simulate_in`); the fluid's cells step at the rate at their
    /// middle; and a sound played with `play_at` plays at its pitch times the rate where it
    /// is, held still at 0. Where bubbles overlap, their rates multiply. It takes effect
    /// at once, for the rest of this tick. Up to `MAX_BUBBLES` (16): false, and nothing
    /// changes, past that or for a rate that is not a number. Bubbles are in snapshots and
    /// the state hash, so they go back with a rewind.
    pub fn bubble(&mut self, id: u32, shape: BubbleShape, rate: f32) -> bool {
        self.bubbles.set(id, shape, rate)
    }

    /// Removes time bubble `id`. False if there is none.
    pub fn pop_bubble(&mut self, id: u32) -> bool {
        self.bubbles.pop(id)
    }

    /// Sets the visual override (palette, rim, feather) for an existing time bubble `id`.
    /// Returns `false` if no bubble with `id` exists. Visuals are preserved across `Time::bubble`
    /// updates to the same `id`, and are included in snapshots and rewinds.
    pub fn bubble_visual(&mut self, id: u32, visual: BubbleVisual) -> bool {
        self.bubbles.set_visual(id, visual)
    }

    /// Sets the palette override for an existing time bubble `id`, keeping its current rim and
    /// feather. Returns `false` if no bubble with `id` exists.
    pub fn bubble_palette(&mut self, id: u32, palette: PaletteId) -> bool {
        let Some(existing) = self.bubbles.get(id).copied() else { return false };
        self.bubbles.set_visual(id, BubbleVisual { palette: Some(palette), ..existing.visual })
    }

    /// The time bubbles in the world.
    pub fn bubbles(&self) -> &Bubbles {
        &self.bubbles
    }

    /// How fast time runs at a world point: 1 outside every bubble. For the game's own
    /// objects that should slow with the actors.
    pub fn rate_at(&self, p: Vec2) -> f32 {
        self.bubbles.rate_at(p)
    }

    /// Asks the engine to close the window after this tick.
    pub fn quit(&mut self) {
        self.quit = true;
    }

    #[doc(hidden)]
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    #[doc(hidden)]
    pub fn hitstop_ticks(&self) -> u32 {
        self.hitstop
    }

    /// Consumes one tick of active hit-stop if any; returns `true` when hit-stop froze the tick.
    #[doc(hidden)]
    pub fn step_hitstop(&mut self) -> bool {
        if self.hitstop > 0 {
            self.hitstop -= 1;
            true
        } else {
            false
        }
    }

    #[doc(hidden)]
    pub fn advance_played(&mut self) {
        self.played += 1;
    }

    #[doc(hidden)]
    pub fn advance_world(&mut self) {
        self.world += 1;
    }

    #[doc(hidden)]
    pub fn set_rewind_reach(&mut self, reach: u64) {
        self.rewind_reach = reach;
    }

    #[doc(hidden)]
    pub fn take_rewind_request(&mut self) -> Option<u64> {
        self.rewind_request.take()
    }

    #[doc(hidden)]
    pub fn clear_rewind_request(&mut self) {
        self.rewind_request = None;
    }

    /// Saves the snapshotted clock and bubble fields.
    pub fn save(&self) -> TimeSnapshot {
        TimeSnapshot {
            tick: self.tick,
            played: self.played,
            world: self.world,
            scale: self.scale,
            hitstop: self.hitstop,
            world_paused: self.world_paused,
            rewinding: self.rewinding,
            rewind_speed: self.rewind_speed,
            bubbles: self.bubbles,
        }
    }

    /// Restores all snapshotted clock and bubble fields from `from`.
    pub fn restore(&mut self, from: &TimeSnapshot) {
        self.tick = from.tick;
        self.played = from.played;
        self.world = from.world;
        self.scale = from.scale;
        self.hitstop = from.hitstop;
        self.world_paused = from.world_paused;
        self.rewinding = from.rewinding;
        self.rewind_speed = from.rewind_speed;
        self.bubbles = from.bubbles;
    }

    /// Restores the world's clock and bubbles for a gameplay rewind (`Time::rewind` /
    /// `Time::rewinding`), keeping `played`, `rewinding`, and `rewind_speed`.
    pub fn restore_rewind(&mut self, from: &TimeSnapshot) {
        self.tick = from.tick;
        self.world = from.world;
        self.scale = from.scale;
        self.hitstop = from.hitstop;
        self.world_paused = from.world_paused;
        self.bubbles = from.bubbles;
    }

    /// Captures the simulation clock and time bubbles for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> TimeSave {
        TimeSave {
            tick: self.tick,
            played: self.played,
            world: self.world,
            tick_rate: self.tick_rate,
            scale: self.scale,
            hitstop: self.hitstop,
            world_paused: self.world_paused,
            rewinding: self.rewinding,
            rewind_speed: self.rewind_speed,
            bubbles: self.bubbles.to_save(),
            hitstop_off: false,
        }
    }

    /// Validates a [`TimeSave`] without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &TimeSave) -> Result<(), String> {
        if save.tick_rate == 0 {
            return Err("world save has invalid tick_rate 0".into());
        }
        if save.tick > u64::MAX / 1000 {
            return Err(format!("world save tick {} overflows millisecond clock", save.tick));
        }
        if !save.scale.is_finite() || save.scale <= 0.0 {
            return Err(format!("world save has invalid time scale {}", save.scale));
        }
        Bubbles::check_save(&save.bubbles)?;
        Ok(())
    }

    /// Atomically restores a validated [`TimeSave`], clearing transient rewind mailboxes.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &TimeSave) {
        self.tick = save.tick;
        self.played = save.played;
        self.world = save.world;
        self.tick_rate = save.tick_rate;
        self.scale = save.scale;
        self.hitstop = save.hitstop;
        self.world_paused = save.world_paused;
        self.rewinding = save.rewinding;
        self.rewind_speed = save.rewind_speed;
        self.bubbles.load_save(&save.bubbles);
        self.rewind_request = None;
        self.rewind_reach = 0;
    }

    /// Adds the snapshotted clock and bubble state to a `StateHash`.
    /// `played` and `world` are omitted so gameplay rewinds match earlier hashes of the
    /// same world tick.
    pub fn hash_into(&self, hash: &mut StateHash) {
        hash.write_pod(&[self.tick, self.hitstop as u64, self.scale.to_bits() as u64]);
        // Nothing while the world runs, so hashes from before `pause_world` are unchanged.
        if self.world_paused {
            hash.write_pod(&1u64);
        }
        // Likewise a held rewind, which decides what the next tick does.
        if self.rewinding {
            hash.write_pod(&[2u64, self.rewind_speed as u64]);
        }
        // Likewise the time bubbles. Preserve the exact pre-`BubbleVisual` Debug layout when
        // `visual == BubbleVisual::default()` so existing state hashes stay bit-identical.
        if !self.bubbles.is_empty() {
            use std::fmt::Write;
            hash.write_pod(&3u64);
            for b in self.bubbles.iter() {
                let _ = write!(hash, "Bubble {{ id: {:?}, shape: {:?}, rate: {:?} }}", b.id, b.shape, b.rate);
                if b.visual != BubbleVisual::default() {
                    hash.write_debug(&b.visual);
                }
            }
        }
    }
}

/// Deterministic random numbers (PCG32). Plain data, so it can be snapshotted.
#[derive(Copy, Clone)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut r = Rng { state: seed.wrapping_add(0x9e37_79b9_7f4a_7c15) };
        r.next_u32();
        r
    }

    /// The generator's whole state as one number, for hashing a world or comparing two runs.
    pub fn state(&self) -> u64 {
        self.state
    }

    /// A generator in a state that `state` gave earlier: it continues the same sequence.
    pub fn from_state(state: u64) -> Rng {
        Rng { state }
    }

    pub fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        xorshifted.rotate_right((old >> 59) as u32)
    }

    /// Uniform in [0, 1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }

    /// Uniform in [lo, hi).
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }

    /// Uniform integer in [0, n).
    pub fn below(&mut self, n: u32) -> u32 {
        ((self.next_u32() as u64 * n as u64) >> 32) as u32
    }

    pub fn chance(&mut self, p: f32) -> bool {
        self.f32() < p
    }

    /// A direction of length 1.
    pub fn unit(&mut self) -> Vec2 {
        let a = self.f32() * std::f32::consts::TAU;
        Vec2::new(a.cos(), a.sin())
    }

    /// Adds the generator's state to a `StateHash`.
    pub fn hash_into(&self, hash: &mut StateHash) {
        hash.write_pod(&self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_gives_the_same_sequence() {
        let (mut a, mut b, mut c) = (Rng::new(7), Rng::new(7), Rng::new(8));
        let xs: Vec<u32> = (0..16).map(|_| a.next_u32()).collect();
        let ys: Vec<u32> = (0..16).map(|_| b.next_u32()).collect();
        let zs: Vec<u32> = (0..16).map(|_| c.next_u32()).collect();
        assert_eq!(xs, ys);
        assert_ne!(xs, zs);
    }

    #[test]
    fn ranges_stay_in_bounds() {
        let mut r = Rng::new(1);
        for _ in 0..10_000 {
            let f = r.f32();
            assert!((0.0..1.0).contains(&f));
            assert!(r.below(7) < 7);
            assert!((r.unit().length() - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn time_snapshot_round_trips_clock_and_bubbles_without_touching_mailboxes() {
        let mut time = Time::new(60);
        time.tick = 120;
        time.played = 145;
        time.world = 110;
        time.set_scale(0.5);
        time.hitstop(4);
        time.pause_world(true);
        time.rewinding(true);
        time.set_rewind_speed(3);
        assert!(time.bubble(7, BubbleShape::circle(Vec2::new(10.0, 20.0), 15.0), 0.25));

        let snap: TimeSnapshot = time.save();
        assert_eq!((snap.tick(), snap.played()), (120, 145));

        // Mutate every snapshotted field AND every non-snapshotted field.
        time.tick = 999;
        time.played = 1000;
        time.world = 888;
        time.set_scale(2.0);
        time.hitstop = 0;
        time.pause_world(false);
        time.rewinding(false);
        time.set_rewind_speed(1);
        assert!(time.pop_bubble(7));
        assert!(time.bubble(9, BubbleShape::rect(Vec2::ZERO, Vec2::splat(8.0)), 2.0));
        time.quit();
        time.rewind(30);
        time.rewind_reach = 77;

        time.restore(&snap);
        assert_eq!(time.tick, 120);
        assert_eq!(time.played(), 145);
        assert_eq!(time.world_ticks(), 110);
        assert_eq!(time.scale(), 0.5);
        assert_eq!(time.hitstop, 4);
        assert!(time.world_paused());
        assert!(time.is_rewinding());
        assert_eq!(time.rewind_speed(), 3);
        assert_eq!(time.bubbles().len(), 1);
        assert_eq!(time.rate_at(Vec2::new(10.0, 20.0)), 0.25);
        // Non-snapshotted config/mailboxes survive restore unchanged.
        assert_eq!(time.tick_rate, 60);
        assert!(time.quit);
        assert_eq!(time.rewind_request, Some(30));
        assert_eq!(time.rewind_reach, 77);
    }

    #[test]
    fn restore_rewind_preserves_played_rewinding_and_rewind_speed() {
        let mut time = Time::new(60);
        time.tick = 40;
        time.played = 40;
        time.world = 35;
        time.set_scale(0.75);
        time.hitstop(2);
        time.pause_world(false);
        time.rewinding(false);
        time.set_rewind_speed(1);
        assert!(time.bubble(1, BubbleShape::circle(Vec2::ZERO, 10.0), 0.5));
        let earlier = time.save();

        time.tick = 100;
        time.played = 150;
        time.world = 95;
        time.set_scale(2.0);
        time.hitstop = 0;
        time.pause_world(true);
        time.rewinding(true);
        time.set_rewind_speed(4);
        time.pop_bubble(1);

        time.restore_rewind(&earlier);
        assert_eq!(time.tick, 40);
        assert_eq!(time.world_ticks(), 35);
        assert_eq!(time.scale(), 0.75);
        assert_eq!(time.hitstop, 2);
        assert!(!time.world_paused());
        assert_eq!(time.bubbles().len(), 1);
        // Gameplay rewind keeps the live play counter and held-rewind controls.
        assert_eq!(time.played(), 150);
        assert!(time.is_rewinding());
        assert_eq!(time.rewind_speed(), 4);
    }

    #[test]
    fn time_hash_includes_clock_and_bubbles_and_omits_played_and_world() {
        let hash_of = |t: &Time| {
            let mut h = crate::sim::StateHash::new();
            t.hash_into(&mut h);
            h.finish()
        };

        let mut a = Time::new(60);
        a.tick = 10;
        let base = hash_of(&a);

        // `played`, `world`, and non-snapshotted fields do not affect the hash.
        a.played = 999;
        a.world = 5;
        a.quit();
        a.rewind(12);
        a.rewind_reach = 50;
        assert_eq!(hash_of(&a), base);

        // Every hashed clock/bubble field changes the hash.
        let mut b = Time::new(60);
        b.tick = 11;
        assert_ne!(hash_of(&b), base);

        let mut c = Time::new(60);
        c.tick = 10;
        c.hitstop(1);
        assert_ne!(hash_of(&c), base);

        let mut d = Time::new(60);
        d.tick = 10;
        d.set_scale(0.5);
        assert_ne!(hash_of(&d), base);

        let mut e = Time::new(60);
        e.tick = 10;
        e.pause_world(true);
        assert_ne!(hash_of(&e), base);

        let mut f = Time::new(60);
        f.tick = 10;
        f.rewinding(true);
        let rewinding_1 = hash_of(&f);
        assert_ne!(rewinding_1, base);
        f.set_rewind_speed(3);
        assert_ne!(hash_of(&f), rewinding_1);

        let mut g = Time::new(60);
        g.tick = 10;
        g.bubble(1, BubbleShape::circle(Vec2::ZERO, 5.0), 0.5);
        assert_ne!(hash_of(&g), base);
    }

    #[test]
    fn rng_hash_into_distinguishes_generator_states() {
        let hash_of = |r: &Rng| {
            let mut h = crate::sim::StateHash::new();
            r.hash_into(&mut h);
            h.finish()
        };
        let mut a = Rng::new(7);
        let b = Rng::new(7);
        assert_eq!(hash_of(&a), hash_of(&b));
        a.next_u32();
        assert_ne!(hash_of(&a), hash_of(&b));
    }

    #[cfg(feature = "save")]
    #[test]
    fn a_time_save_round_trips_hitstop_off_and_an_old_save_reads_it_clear() {
        let mut time = Time::new(60);
        let mut save = time.to_save();
        let old = serde_json::to_string(&save).unwrap();
        assert!(!save.hitstop_off && !old.contains("hitstop_off"), "clear, it is not written: the save is as format 6 wrote it");
        assert_eq!(serde_json::from_str::<TimeSave>(&old).unwrap(), save);
        save.hitstop_off = true;
        let json = serde_json::to_string(&save).unwrap();
        assert!(json.contains("\"hitstop_off\":true"), "{json}");
        assert_eq!(serde_json::from_str::<TimeSave>(&json).unwrap(), save);
        Time::check_save(&save).unwrap();
        time.load_save(&save);
        assert!(!time.to_save().hitstop_off);
    }
}
