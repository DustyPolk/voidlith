//! A rewind the game asks for (SPEC.md section 15.2):
//! `Engine::keep_rewind`, `ctx.time.rewind`, `Game::rewound`, and a session with rewinds that
//! replays from its input and that the time controls scrub across; and time held going back
//! (`ctx.time.rewinding`, `Game::while_rewinding`).

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::audio::Bus;

/// Creatures that hop about a strip of ground and now and then dig a hole in it. The keys
/// ask for rewinds: R 120 ticks, T 45, Y further than anything is kept. H is a hit-stop. B
/// holds time going back at two snapshots a tick for as long as it is down, four with Shift.
#[derive(Clone)]
struct Hoppers {
    hoppers: Vec<ActorId>,
    /// Updates run in this timeline, and the sum of a random number drawn in each.
    steps: u32,
    noise: u32,
    /// Carried across rewinds by `rewound`: how many there were, and how many steps the
    /// game had run just before the last one.
    rewinds: u32,
    steps_before: u32,
    /// Carried too: how many times `while_rewinding` ran.
    held: u32,
}

impl Hoppers {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
        ctx.world.keep_edits(4096);
        let mut game = Hoppers { hoppers: Vec::new(), steps: 0, noise: 0, rewinds: 0, steps_before: 0, held: 0 };
        for i in 0..4 {
            game.hoppers.push(ctx.actors.spawn(Actor::at(Vec2::new(16.0 + i as f32 * 24.0, 30.0))).unwrap());
        }
        game
    }
}

impl Game for Hoppers {

    fn update(&mut self, ctx: &mut Ctx) {
        for &id in &self.hoppers {
            let (hop, to) = (ctx.rng.chance(0.1), Vec2::new(ctx.rng.range(-1.5, 1.5), -ctx.rng.range(1.5, 3.0)));
            if let Some(a) = ctx.actors.get_mut(id)
                && a.on_ground
            {
                a.vel = if hop { to } else { Vec2::new(a.vel.x * 0.8, a.vel.y) };
            }
        }
        if self.steps % 20 == 7 {
            let id = self.hoppers[ctx.rng.below(self.hoppers.len() as u32) as usize];
            if let Some(pos) = ctx.actors.get(id).map(|a| a.pos) {
                ctx.world.terrain.as_mut().unwrap().carve_circle(pos + Vec2::new(0.0, 4.0), 4.0, |_| {});
            }
        }
        self.steps += 1;
        self.noise = self.noise.wrapping_add(ctx.rng.below(1000));
        for (key, ticks) in [(Key::R, 120), (Key::T, 45), (Key::Y, 100_000)] {
            if ctx.input.key_pressed(key) {
                ctx.time.rewind(ticks);
            }
        }
        if ctx.input.key_pressed(Key::H) {
            ctx.time.hitstop(3);
        }
        if ctx.input.key_pressed(Key::B) {
            ctx.time.set_rewind_speed(2);
            ctx.time.rewinding(true);
        }
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        self.held += 1;
        if !ctx.input.key_down(Key::B) {
            ctx.time.rewinding(false);
        }
        ctx.sim.time.set_rewind_speed(if ctx.input.key_down(Key::Shift) { 4 } else { 2 });
    }

    fn draw(&self, _: &mut Frame) {}

    fn rewound(&mut self, before: &Self) {
        self.rewinds = before.rewinds + 1;
        self.steps_before = before.steps;
        self.held = before.held;
    }
}

fn game() -> HeadlessGame<Hoppers> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Hoppers::init).unwrap()
}

/// What decides how the game goes on: the engine's state and the game's own.
fn state(h: &HeadlessGame<Hoppers>) -> (u64, u32, u32) {
    (h.engine.state_hash(), h.engine.game.steps, h.engine.game.noise)
}

/// One frame with `key` held for it, then let go.
fn press(h: &mut HeadlessGame<Hoppers>, key: Key) {
    h.engine.input.set_key(key, true);
    h.step();
    h.engine.input.set_key(key, false);
}

#[test]
fn a_rewind_from_update_lands_on_the_state_of_that_tick() {
    let mut h = game();
    h.engine.keep_rewind(600);
    assert!(h.engine.rewind_kept());
    // The state at the start of every tick, by tick.
    let mut seen = vec![state(&h)];
    for _ in 0..300 {
        h.step();
        seen.push(state(&h));
    }
    // The last tick could reach back to the start: tick 299 ends at 300, and tick 0 is kept.
    assert_eq!(h.engine.time.rewind_range(), 300);
    assert!(h.engine.world.terrain.as_ref().unwrap().edit_mark() > 0, "the hoppers should have dug");

    // R in tick 300: 120 ticks before the end of that tick is the start of tick 181.
    press(&mut h, Key::R);
    assert_eq!((h.engine.time.tick, h.engine.time.played()), (181, 301), "the world went back; the ticks played did not");
    assert_eq!(state(&h), seen[181], "the very state of that tick, rock included");
    // `rewound` saw the game as it was before: 301 steps, no rewinds yet.
    assert_eq!((h.engine.game.rewinds, h.engine.game.steps_before), (1, 301));

    // With nothing pressed, the world plays on as it did the first time.
    for expected in &seen[182..240] {
        h.step();
        assert_eq!(state(&h), *expected, "at tick {}", h.engine.time.tick);
    }
}

#[test]
fn a_rewind_further_back_than_the_ring_goes_to_its_oldest_moment() {
    let mut h = game();
    h.engine.keep_rewind(100);
    let mut seen = vec![state(&h)];
    for _ in 0..250 {
        h.step();
        seen.push(state(&h));
    }
    // Ticks 150 to 249 are kept.
    assert_eq!(h.engine.time.rewind_range(), 100);
    // 120 back from the end of tick 250 is 131, older than anything kept: tick 151 it is,
    // the oldest moment the ring held while tick 250 ran.
    press(&mut h, Key::R);
    assert_eq!((h.engine.time.tick, state(&h)), (151, seen[151]));
    // The ring now ends there, so the next rewind reaches only as far back as that.
    h.step();
    assert_eq!(h.engine.time.rewind_range(), 1);
    press(&mut h, Key::Y);
    assert_eq!((h.engine.time.tick, state(&h)), (151, seen[151]));
    assert_eq!(h.engine.game.rewinds, 2);
}

#[test]
fn without_keep_rewind_nothing_is_saved_and_a_rewind_does_nothing() {
    let mut h = game();
    for _ in 0..50 {
        h.step();
    }
    assert!(!h.engine.rewind_kept());
    assert_eq!(h.engine.time.rewind_range(), 0);
    press(&mut h, Key::R);
    assert_eq!((h.engine.time.tick, h.engine.time.played(), h.engine.game.rewinds), (51, 51, 0));
    // Turned on, then off again: the same.
    h.engine.keep_rewind(60);
    h.step();
    assert_eq!(h.engine.time.rewind_range(), 1);
    h.engine.keep_rewind(0);
    press(&mut h, Key::R);
    assert_eq!((h.engine.time.tick, h.engine.game.rewinds), (53, 0));
}

/// The frames of a session with three rewinds and two hit-stops.
const SESSION: [(u32, Key); 5] = [(100, Key::H), (200, Key::R), (330, Key::T), (345, Key::H), (420, Key::R)];

fn play_session(h: &mut HeadlessGame<Hoppers>, frames: u32, keys: bool) -> Vec<(u64, u32, u32, u64, u64)> {
    let mut seen = Vec::new();
    for frame in 0..frames {
        match SESSION.iter().find(|s| s.0 == frame).filter(|_| keys) {
            Some(&(_, key)) => press(h, key),
            None => h.step(),
        }
        let (hash, steps, noise) = state(h);
        seen.push((hash, steps, noise, h.engine.time.tick, h.engine.time.played()));
    }
    seen
}

#[test]
fn a_session_with_three_rewinds_replays_from_its_input() {
    let mut h = game();
    h.engine.keep_rewind(600);
    h.engine.record_input(1000);
    let seen = play_session(&mut h, 520, true);
    assert_eq!(h.engine.game.rewinds, 3);
    // The world's tick went back three times; the ticks played went on.
    let &(.., tick, played) = seen.last().unwrap();
    assert!(tick + 120 + 45 + 120 <= played + 6, "tick {tick}, played {played}");
    let log = h.engine.stop_recording().unwrap();
    assert_eq!((log.start_tick(), log.end_tick()), (0, played));

    // A fresh game, the same input: the same state at every frame.
    let mut replay = game();
    replay.engine.keep_rewind(600);
    replay.engine.play_input(log);
    let again = play_session(&mut replay, 520, false);
    for (frame, (a, b)) in seen.iter().zip(&again).enumerate() {
        assert_eq!(a, b, "at frame {frame}");
    }
    assert_eq!(replay.engine.game.rewinds, 3);
}

#[test]
fn the_time_controls_scrub_back_and_forth_across_a_rewind() {
    let mut h = game();
    h.engine.enable_time_controls(600);
    h.engine.keep_rewind(600);
    // The state at the start of every tick played, by tick played.
    let mut seen = vec![state(&h)];
    for _ in 0..200 {
        h.step();
        seen.push(state(&h));
    }
    // R in tick 200: the world goes back to tick 81, and play goes on from there.
    press(&mut h, Key::R);
    seen.push(state(&h));
    assert_eq!((h.engine.time.tick, h.engine.time.played()), (81, 201));
    assert_eq!(seen[201], seen[81]);
    for _ in 0..100 {
        h.step();
        seen.push(state(&h));
    }
    let present = state(&h);
    assert_eq!(h.engine.history_range(), Some((0, 300)), "the history is kept by ticks played");

    // Before the rewind, across it, and back to the present.
    for played in [150, 230, 199, 201, 120, 301] {
        assert_eq!(h.engine.scrub_to(played), Ok(played));
        assert_eq!(state(&h), seen[played as usize], "scrubbed to tick played {played}");
        assert_eq!(h.engine.time.played(), played);
    }
    assert_eq!(state(&h), present);
    // Scrubbing restores a snapshot from outside the game's ring, which starts again empty.
    assert_eq!(h.engine.time.rewind_range(), 0);

    // From before the rewind, play goes on with nothing pressed this time: the world is as
    // it was the first time at tick 200, and with no rewind there it goes on to tick 230.
    h.engine.scrub_to(150).unwrap();
    h.engine.resume();
    for _ in 150..200 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, h.engine.time.played(), state(&h)), (200, 200, seen[200]));
    for _ in 200..230 {
        h.step();
    }
    assert_eq!((h.engine.time.tick, h.engine.time.played()), (230, 230));
    assert_eq!(h.engine.time.rewind_range(), 80, "the ring fills again as the game plays, from tick 150");
}

#[test]
fn a_rewind_past_what_the_edit_log_keeps_lands_on_the_oldest_moment_it_can_reach() {
    let mut h = game();
    // Too short for every hole dug in the 300 ticks the ring keeps.
    h.engine.world.keep_edits(100);
    h.engine.keep_rewind(600);
    let mut seen = vec![state(&h)];
    for _ in 0..300 {
        h.step();
        seen.push(state(&h));
    }
    let reach = h.engine.time.rewind_range();
    assert!(reach > 0 && reach < 300, "the reach counts only moments the terrain can be taken back to, not all {reach}");
    let oldest = h.engine.time.tick - reach;
    // Y asks for further back than anything is kept: it lands where a held rewind stops.
    press(&mut h, Key::Y);
    assert_eq!((h.engine.time.tick, h.engine.game.rewinds), (oldest, 1));
    assert_eq!(state(&h), seen[oldest as usize]);
}

#[test]
fn time_held_back_past_what_the_edit_log_keeps_stays_on_the_oldest_moment_it_can_reach() {
    let mut h = game();
    // Too short for every hole dug in the 300 ticks the ring keeps.
    h.engine.world.keep_edits(100);
    h.engine.keep_rewind(600);
    let mut seen = vec![state(&h)];
    for _ in 0..300 {
        h.step();
        seen.push(state(&h));
    }
    let reach = h.engine.time.rewind_range();
    assert!(reach > 0 && reach < 300, "the reach counts only moments the terrain can be taken back to, not all {reach}");
    let oldest = h.engine.time.tick - reach;
    h.engine.input.set_key(Key::B, true);
    for _ in 0..120 {
        h.step();
    }
    // Time went back as far as the edit log allows and stays there, still held.
    assert!(h.engine.time.is_rewinding());
    assert_eq!((h.engine.time.tick, h.engine.time.rewind_range()), (oldest, 0));
    assert_eq!(game_state(&h), (seen[oldest as usize].1, seen[oldest as usize].2));
    h.engine.input.set_key(Key::B, false);
    h.step();
    assert_eq!((h.engine.time.tick, state(&h)), (oldest + 1, seen[oldest as usize + 1]));
}

/// The game's own state, which a held rewind puts back as it goes.
fn game_state(h: &HeadlessGame<Hoppers>) -> (u32, u32) {
    (h.engine.game.steps, h.engine.game.noise)
}

#[test]
fn time_held_back_for_60_frames_at_speed_2_lands_120_ticks_back_and_plays_on_from_there() {
    let mut h = game();
    h.engine.keep_rewind(600);
    let mut seen = vec![state(&h)];
    for _ in 0..300 {
        h.step();
        seen.push(state(&h));
    }
    // B goes down in tick 300, which plays to its end; time goes back from tick 301 on.
    h.engine.input.set_key(Key::B, true);
    h.step();
    assert!(h.engine.time.is_rewinding());
    assert_eq!((h.engine.time.tick, h.engine.time.rewind_speed()), (301, 2));
    let rewinds = h.engine.game.rewinds;
    for frame in 1..=60u64 {
        h.step();
        // Each frame shows the moment two ticks further back, as the world was then.
        let tick = 301 - 2 * frame;
        assert_eq!(h.engine.time.tick, tick, "after {frame} frames held");
        assert_eq!(game_state(&h), (seen[tick as usize].1, seen[tick as usize].2));
    }
    assert!(h.engine.time.is_rewinding());
    // Every frame held is a tick played, so that the input decides it on a replay too.
    assert_eq!(h.engine.time.played(), 361);
    // `update` did not run; `while_rewinding` did, once a frame, and `rewound` once a step.
    assert_eq!((h.engine.game.held, h.engine.game.rewinds - rewinds), (60, 60));
    assert_eq!(h.engine.time.rewind_range(), 181, "the ring reaches back to tick 0 from tick 181");

    // B is let go: the hook sees it and that same tick plays on from tick 181, as it did
    // the first time, since nothing is pressed now either.
    h.engine.input.set_key(Key::B, false);
    h.step();
    assert!(!h.engine.time.is_rewinding());
    assert_eq!((h.engine.time.tick, h.engine.time.played()), (182, 362));
    assert_eq!(state(&h), seen[182]);
    for expected in &seen[183..260] {
        h.step();
        assert_eq!(state(&h), *expected, "at tick {}", h.engine.time.tick);
    }
}

#[test]
fn time_held_back_past_the_ring_stays_on_its_oldest_moment() {
    let mut h = game();
    h.engine.keep_rewind(100);
    let mut seen = vec![state(&h)];
    for _ in 0..150 {
        h.step();
        seen.push(state(&h));
    }
    h.engine.input.set_key(Key::B, true);
    h.engine.input.set_key(Key::Shift, true);
    // Tick 150 saved itself, so ticks 51 to 150 are kept; at four a tick that is 25 frames
    // back, and then the moment shown stays put.
    for _ in 0..40 {
        h.step();
    }
    assert!(h.engine.time.is_rewinding());
    assert_eq!((h.engine.time.tick, h.engine.time.rewind_range()), (51, 0));
    h.engine.input.set_key(Key::B, false);
    h.step();
    assert_eq!((h.engine.time.tick, state(&h)), (52, seen[52]));
}

#[test]
fn without_keep_rewind_holding_time_back_does_nothing() {
    let mut h = game();
    for _ in 0..50 {
        h.step();
    }
    h.engine.input.set_key(Key::B, true);
    h.step();
    h.step();
    assert!(!h.engine.time.is_rewinding());
    assert_eq!((h.engine.time.tick, h.engine.game.held), (52, 0));
}

#[test]
fn sounds_on_the_effects_bus_wait_while_time_goes_back() {
    let mut h = game();
    h.engine.keep_rewind(600);
    for _ in 0..100 {
        h.step();
    }
    h.engine.input.set_key(Key::B, true);
    h.step();
    assert!(h.engine.audio.bus_paused(Bus::Effects), "paused at the end of the tick that asked");
    assert!(!h.engine.audio.bus_paused(Bus::Music));
    h.step();
    h.engine.input.set_key(Key::B, false);
    h.step();
    assert!(!h.engine.audio.bus_paused(Bus::Effects), "going on again once play does");

    // A bus the game paused itself stays paused after the rewind.
    h.engine.audio.pause_bus(Bus::Effects);
    h.engine.input.set_key(Key::B, true);
    h.step();
    h.step();
    h.engine.input.set_key(Key::B, false);
    h.step();
    assert!(!h.engine.time.is_rewinding());
    assert!(h.engine.audio.bus_paused(Bus::Effects));
}

/// A session where time is held back twice, the second time faster for a while.
fn play_held_session(h: &mut HeadlessGame<Hoppers>, keys: bool) -> Vec<(u64, u32, u32, u64, u64)> {
    let mut seen = Vec::new();
    for frame in 0..400u32 {
        if keys {
            h.engine.input.set_key(Key::B, (150..190).contains(&frame) || (300..340).contains(&frame));
            h.engine.input.set_key(Key::Shift, (310..320).contains(&frame));
        }
        h.step();
        let (hash, steps, noise) = state(h);
        seen.push((hash, steps, noise, h.engine.time.tick, h.engine.time.played()));
    }
    seen
}

#[test]
fn a_session_with_time_held_back_replays_from_its_input() {
    let mut h = game();
    h.engine.keep_rewind(600);
    h.engine.record_input(1000);
    let seen = play_held_session(&mut h, true);
    assert!(h.engine.game.held > 70);
    let log = h.engine.stop_recording().unwrap();

    let mut replay = game();
    replay.engine.keep_rewind(600);
    replay.engine.play_input(log);
    let again = play_held_session(&mut replay, false);
    for (frame, (a, b)) in seen.iter().zip(&again).enumerate() {
        assert_eq!(a, b, "at frame {frame}");
    }
}

#[cfg(feature = "lua")]
mod lua {
    use super::*;

    #[derive(Clone)]
    struct Counted {
        rewinds: u32,
    }

    impl Counted {
        fn init(_: &mut Ctx) -> Self {
            Counted { rewinds: 0 }
        }
    }

    impl Game for Counted {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
        fn rewound(&mut self, before: &Self) {
            self.rewinds = before.rewinds + 1;
        }
        // Lets go of a held rewind once it is back at tick 70 or earlier.
        fn while_rewinding(&mut self, ctx: &mut Ctx) {
            if ctx.time.tick <= 70 {
                ctx.time.rewinding(false);
            }
        }
    }

    /// Counts its ticks in a var and asks to go back 60 whenever the count reaches 100, so
    /// it rewinds every 60 ticks. Its x is the count, its y how far back it could have gone.
    const LOOPER: &str = "return {
        update = function(self)
            self.vars.count = (self.vars.count or 0) + 1
            self.pos = vec2(self.vars.count, time.rewind_range())
            if self.vars.count == 100 then
                time.rewind(60)
            end
        end,
    }";

    #[test]
    fn a_script_can_rewind_the_world() {
        let mut cfg = Config::new("test");
        cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
        let mut h = HeadlessGame::new(&cfg, 1, Counted::init).unwrap();
        h.engine.hot_reload.enabled = false;
        h.engine.keep_rewind(600);
        h.engine.scripts.load_source("looper", LOOPER).unwrap();
        let id = h.engine.ctx().spawn_scripted("looper", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        let mut counts = Vec::new();
        for _ in 0..230 {
            h.step();
            counts.push(h.engine.actors.get(id).unwrap().pos);
        }
        assert!(h.engine.scripts.take_errors().is_empty());
        // Up to 100, then back to 40 at once, and so on.
        assert_eq!((counts[98].x, counts[99].x, counts[100].x), (99.0, 40.0, 41.0));
        assert_eq!((counts[158].x, counts[159].x), (99.0, 40.0));
        assert_eq!(h.engine.game.rewinds, 3);
        // Before the first rewind the ring reached back to the start of play.
        assert_eq!(counts[98].y, 99.0);
    }

    /// Counts its ticks in a var, its x, and holds time back at three ticks a step when the
    /// count reaches 100.
    const HOLDER: &str = "return {
        update = function(self)
            self.vars.count = (self.vars.count or 0) + 1
            self.pos = vec2(self.vars.count, 0)
            if self.vars.count == 100 then
                time.set_rewind_speed(3)
                time.rewinding(true)
            end
        end,
    }";

    #[test]
    fn a_script_can_hold_time_back() {
        let mut cfg = Config::new("test");
        cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
        let mut h = HeadlessGame::new(&cfg, 1, Counted::init).unwrap();
        h.engine.hot_reload.enabled = false;
        h.engine.keep_rewind(600);
        h.engine.scripts.load_source("holder", HOLDER).unwrap();
        let id = h.engine.ctx().spawn_scripted("holder", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        let mut shown = Vec::new();
        for _ in 0..115 {
            h.step();
            shown.push((h.engine.actors.get(id).unwrap().pos.x, h.engine.time.is_rewinding()));
        }
        assert!(h.engine.scripts.take_errors().is_empty());
        // Up to 100, then three ticks back a frame, the script not running, to tick 70;
        // there the game lets go and the count goes on from 70.
        assert_eq!(shown[99], (100.0, true));
        assert_eq!((shown[100], shown[101], shown[109]), ((97.0, true), (94.0, true), (70.0, true)));
        assert_eq!((shown[110], shown[111]), ((71.0, false), (72.0, false)));
    }
}
