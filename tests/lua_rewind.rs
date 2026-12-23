//! Lua state in engine snapshots (SPEC.md sections 14.2 and 15.2): `self.vars` and the
//! behaviour of each actor are saved and restored; `run` coroutines start again.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::Rewind;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h
}

/// An actor that neither falls nor collides, so scripts alone decide where it is.
fn floating() -> Actor {
    Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }
}

fn no_errors(h: &mut HeadlessGame<Empty>) {
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

/// A creature that keeps all of its state in vars: a counter, a flag, where it started and
/// who made it. It wanders by the engine's random numbers, has a child now and then, and
/// leaves after a while. Nothing in it waits, so a rewound run must repeat exactly.
const WANDERER: &str = "
local W = {}
function W.spawn(self)
    self.gravity = 0
    self.collides = false
    self.vars.age = 0
    self.vars.home = self.pos
    self.vars.high = false
end
function W.update(self)
    local v = self.vars
    v.age += 1
    v.high = not v.high
    self.pos = v.home + vec2(rng.range(-6, 6), if v.high then 2 else 0)
    if v.age % 23 == 0 then
        local child = world.spawn('wanderer', self.pos + vec2(3, 0))
        if child then
            child.vars.parent = self
        end
    end
    -- A child steps towards its parent's home for as long as the parent lives.
    local parent = v.parent
    if parent and parent:alive() then
        v.home = v.home + (parent.vars.home - v.home) * 0.05
    end
    if v.age > 70 + (self.id % 7) * 9 then
        self:despawn()
    end
end
return W";

#[test]
fn vars_and_behaviours_are_restored_and_the_game_replays_exactly() {
    let mut h = game();
    h.engine.scripts.load_source("wanderer", WANDERER).unwrap();
    for i in 0..4 {
        h.engine.ctx().spawn_scripted("wanderer", Actor { pos: Vec2::new(10.0 + 12.0 * i as f32, 18.0), ..floating() }).unwrap();
    }
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()));
        h.step();
    }
    let end = (h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors());
    no_errors(&mut h);
    let most = seen.iter().map(|s| s.1).max().unwrap();
    assert!(most > 6 && seen.iter().any(|s| s.1 < most), "actors should come and go: {:?}", seen.iter().map(|s| s.1).collect::<Vec<_>>());

    // Back 120 ticks: the very state of that tick, vars included, and one behaviour per actor.
    assert_eq!(h.engine.rewind(&mut ring, 80), Ok(80));
    assert_eq!((h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), seen[80]);
    assert_eq!(seen[80].1, seen[80].2, "every actor here has a behaviour");
    // Played again, every tick is the tick it was.
    for expected in &seen[81..] {
        h.step();
        assert_eq!((h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), *expected, "at tick {}", h.engine.time.tick);
    }
    h.step();
    assert_eq!((h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), end);
    no_errors(&mut h);

    // All the way back to before anything was scripted is a state too.
    let fresh = game();
    let empty = fresh.engine.snapshot();
    let mut h = fresh;
    h.engine.scripts.load_source("wanderer", WANDERER).unwrap();
    let blank = h.engine.state_hash();
    h.engine.ctx().spawn_scripted("wanderer", floating()).unwrap();
    for _ in 0..30 {
        h.step();
    }
    h.engine.restore(&empty).unwrap();
    assert_eq!((h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), (blank, 0, 0));
    // A new actor in a slot that was used in the undone future starts with empty vars.
    h.engine.scripts.load_source("probe", "return { update = function(self) self.layer = if self.vars.age == nil then 7 else 99 end }").unwrap();
    let probe = h.engine.ctx().spawn_scripted("probe", floating()).unwrap();
    h.step();
    assert_eq!(h.engine.actors.get(probe).unwrap().layer, 7);
    no_errors(&mut h);
}

#[test]
fn a_run_coroutine_starts_again_from_the_top_after_a_rewind() {
    let mut h = game();
    // `run` counts its own starts in a var and then moves one pixel every ten ticks.
    let src = "return {
        run = function(self)
            self.vars.starts = (self.vars.starts or 0) + 1
            while true do
                wait(10)
                self.pos = self.pos + vec2(1, 0)
            end
        end,
        update = function(self) self.layer = self.vars.starts or 0 end,
    }";
    h.engine.scripts.load_source("stepper", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("stepper", floating()).unwrap();
    let at = |h: &HeadlessGame<Empty>| {
        let a = h.engine.actors.get(id).unwrap();
        (a.pos.x, a.layer)
    };
    for _ in 0..25 {
        h.step();
    }
    // Started at tick 0, moved at ticks 10 and 20. The layer is set before `run` in a tick.
    assert_eq!(at(&h), (2.0, 1));
    let saved = h.engine.snapshot();
    for _ in 0..15 {
        h.step();
    }
    assert_eq!(at(&h), (3.0, 1), "the third step came at tick 30");

    h.engine.restore(&saved).unwrap();
    assert_eq!(at(&h), (2.0, 1), "the actor and its vars are back");
    for _ in 0..2 {
        h.step();
    }
    // The coroutine began again: `starts` went up, and the wait is counted from tick 25.
    assert_eq!(at(&h), (2.0, 2));
    for _ in 0..7 {
        h.step();
    }
    assert_eq!(at(&h).0, 2.0, "tick 30 passed without a step");
    for _ in 0..2 {
        h.step();
    }
    assert_eq!(at(&h), (3.0, 2), "the step came ten ticks after the restart, at tick 35");
    no_errors(&mut h);
}

#[test]
fn vars_hold_numbers_booleans_vectors_and_actors_and_refuse_the_rest() {
    let mut h = game();
    // Each check reports through the actor's layer: 1 passed, anything else is where it stopped.
    let checks = "return {
        spawn = function(self)
            local v = self.vars
            assert(v.nothing == nil)
            v.n = 1.5
            v.flag = true
            v.at = vec2(3, -4)
            v.friend = world.spawn('friend', vec2(9, 9))
            assert(v.n == 1.5 and v.flag == true and v.at == vec2(3, -4))
            assert(v.friend.id ~= self.id and v.friend:alive() and v.friend.pos == vec2(9, 9))
            -- A var can change type, and nil empties it.
            v.n = false
            assert(v.n == false)
            v.n = nil
            assert(v.n == nil)
            -- Another actor's vars are reached through its handle.
            v.friend.vars.greeting = 42
            assert(world.find('friend')[1].vars.greeting == 42)
            -- A handle outlives its actor and says so.
            v.friend:despawn()
            assert(v.friend ~= nil and not v.friend:alive())
            -- Text and tables do not fit.
            assert(not pcall(function() v.name = 'slime' end))
            assert(not pcall(function() v.list = {} end))
            assert(not pcall(function() v[1] = 5 end))
            -- Sixteen names, and no more. Four are taken; a refused value takes none.
            for i = 1, 12 do
                v['extra' .. i] = i
            end
            local ok, err = pcall(function() v.one_too_many = 1 end)
            assert(not ok and string.find(err, 'at most 16'), err)
            assert(v.extra12 == 12 and v.flag == true)
            self.layer = 1
        end,
    }";
    h.engine.scripts.load_source("friend", "return { spawn = function(self) self:tag('friend') end }").unwrap();
    h.engine.scripts.load_source("checks", checks).unwrap();
    let id = h.engine.ctx().spawn_scripted("checks", floating()).unwrap();
    no_errors(&mut h);
    assert_eq!(h.engine.actors.get(id).unwrap().layer, 1);

    // The friend's slot is free. Its next occupant does not inherit the greeting.
    h.engine.scripts.load_source("heir", "return { spawn = function(self) self.layer = if self.vars.greeting == nil then 2 else 99 end }").unwrap();
    let heir = h.engine.ctx().spawn_scripted("heir", floating()).unwrap();
    no_errors(&mut h);
    assert_eq!(h.engine.actors.get(heir).unwrap().layer, 2);

    // Replacing a behaviour's script keeps the vars of the actors that run it.
    h.engine.scripts.load_source("checks", "return { update = function(self) self.layer = self.vars.extra12 + (if self.vars.flag then 100 else 0) end }").unwrap();
    h.step();
    no_errors(&mut h);
    assert_eq!(h.engine.actors.get(id).unwrap().layer, 112);

    // Only the first write of a name is checked as it happens. A var that exists can be given
    // anything while scripts run; a snapshot keeps what fits, drops the rest and says so.
    h.engine.scripts.load_source("checks", "return { update = function(self) self.vars.flag = 'text' end }").unwrap();
    h.step();
    no_errors(&mut h);
    let saved = h.engine.snapshot();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.len() == 1 && errors[0].contains("'flag' holds a string"), "{errors:?}");
    h.engine.scripts.load_source("checks", "return { update = function(self) self.layer = if self.vars.flag == nil then 3 else 99 end }").unwrap();
    h.engine.restore(&saved).unwrap();
    h.step();
    no_errors(&mut h);
    assert_eq!(h.engine.actors.get(id).unwrap().layer, 3);
}

#[test]
fn an_actor_stopped_by_an_error_stays_stopped_after_a_rewind() {
    let mut h = game();
    let src = "return { update = function(self)
        self.pos = self.pos + vec2(1, 0)
        if self.pos.x >= 5 then error('five is enough') end
    end }";
    h.engine.scripts.load_source("fragile", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("fragile", floating()).unwrap();
    for _ in 0..8 {
        h.step();
    }
    assert_eq!(h.engine.scripts.take_errors().len(), 1);
    let broken = h.engine.snapshot();
    assert_eq!(h.engine.actors.get(id).unwrap().pos.x, 5.0);
    h.step();
    h.engine.restore(&broken).unwrap();
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(h.engine.actors.get(id).unwrap().pos.x, 5.0, "its update does not run again");
    no_errors(&mut h);
}

#[test]
fn timeline_time_controls_scrub_restores_lua_vars_and_replays_identically() {
    let mut h = game();
    h.engine.enable_time_controls(120);
    h.engine.scripts.load_source("wanderer", WANDERER).unwrap();
    for i in 0..3 {
        h.engine.ctx().spawn_scripted("wanderer", Actor { pos: Vec2::new(12.0 + 14.0 * i as f32, 18.0), ..floating() }).unwrap();
    }
    let mut seen = Vec::new();
    for _ in 0..80 {
        seen.push((h.engine.time.tick, h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()));
        h.step();
    }
    let end = (h.engine.time.tick, h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors());
    no_errors(&mut h);

    // Scrub back 40 ticks via the engine's Timeline time controls and verify Lua state matches.
    let target = seen[40].0;
    assert_eq!(h.engine.scrub_to(target), Ok(target));
    assert_eq!((h.engine.time.tick, h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), seen[40]);

    // Scrub forward again via `scrub_by` to the recorded end and verify exact match.
    assert_eq!(h.engine.scrub_by(40), Ok(end.0));
    assert_eq!((h.engine.time.tick, h.engine.state_hash(), h.engine.actors.len(), h.engine.scripts.scripted_actors()), end);
    no_errors(&mut h);
}
