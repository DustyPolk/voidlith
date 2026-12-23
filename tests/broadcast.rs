//! Broadcasts: a hook run on every actor whose behaviour defines it (`Actors::broadcast`,
//! `world.broadcast`), delivered in run order, skipped by actors without it, and replayed
//! exactly after a rewind.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::actors::{Hook, HookArg};

/// Broadcasts `pulse` from `update` every seventh tick, with the tick and a random point,
/// and keeps what it saw of the queue so the test can check that Rust sees broadcasts too.
#[derive(Clone)]
struct Pulser {
    pulse: Hook,
    seen: u32,
}

impl Pulser {
    fn init(ctx: &mut Ctx) -> Self {
        Pulser { pulse: ctx.actors.hook("pulse"), seen: 0 }
    }
}

impl Game for Pulser {
    fn update(&mut self, ctx: &mut Ctx) {
        self.seen += ctx.actors.broadcasts().len() as u32;
        let tick = ctx.time.tick;
        if tick % 7 == 3 {
            let at = Vec2::new(ctx.rng.range(0.0, 60.0), ctx.rng.range(0.0, 30.0));
            ctx.actors.broadcast(self.pulse, &[HookArg::Number(tick as f64), HookArg::Vector(at)]);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Pulser> {
    let mut cfg = Config::new("test");
    cfg.max_actors = 1100;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 2048, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Pulser::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h
}

fn floating(x: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(x, 10.0)) }
}

fn no_errors(h: &mut HeadlessGame<Pulser>) {
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

/// Listens for `alarm`: counts the calls, stamps the order it was called in, and keeps the
/// arguments. `order` is a local of the script file, shared by every actor running it.
const LISTENER: &str = "
local order = 0
return {
    alarm = function(self, n, v, who)
        order += 1
        self.vars.calls = (self.vars.calls or 0) + 1
        self.vars.stamp = order
        self.vars.n = n
        self.vars.v = v
        self.vars.who = who
        self.layer = 50
    end,
}";

const DEAF: &str = "return { update = function(self) end }";

#[test]
fn a_broadcast_reaches_exactly_the_actors_that_define_the_hook_in_run_order() {
    let mut h = game();
    h.engine.scripts.load_source("listener", LISTENER).unwrap();
    h.engine.scripts.load_source("deaf", DEAF).unwrap();
    let mut listeners = Vec::new();
    let mut deaf = Vec::new();
    for i in 0..1000 {
        let behaviour = if i % 100 == 37 { "listener" } else { "deaf" };
        let id = h.engine.ctx().spawn_scripted(behaviour, floating((i % 60) as f32)).unwrap();
        if behaviour == "listener" { listeners.push(id) } else { deaf.push(id) }
    }
    assert_eq!(listeners.len(), 10);
    let alarm = h.engine.actors.hook("alarm");
    let who = deaf[3];
    assert!(h.engine.actors.broadcast(alarm, &[HookArg::Number(4.5), HookArg::Vector(Vec2::new(1.0, 2.0)), HookArg::Actor(who)]));
    assert_eq!(h.engine.actors.broadcasts().len(), 1);
    h.step();
    no_errors(&mut h);
    assert!(h.engine.actors.broadcasts().is_empty(), "delivered broadcasts leave the queue");

    // The listeners were called and nobody else was.
    for (rank, id) in listeners.iter().enumerate() {
        assert_eq!(h.engine.actors.get(*id).unwrap().layer, 50, "listener {rank} was not called");
    }
    for id in &deaf {
        assert_ne!(h.engine.actors.get(*id).unwrap().layer, 50, "an actor without the hook was called");
    }
    // Each listener was called once, in the order the actors were spawned, with the
    // arguments. Their vars live in Lua, so a probe checks them there and any mismatch
    // comes back as a script error.
    let probe = "
return {
    seen = function(self, a, rank, who)
        local v = a.vars
        assert(v.calls == 1, `called {v.calls} times`)
        assert(v.stamp == rank, `called {v.stamp}th, expected {rank}th`)
        assert(v.n == 4.5, `number argument {v.n}`)
        assert(v.v == vec2(1, 2), `vector argument {v.v}`)
        assert(v.who == who, 'actor argument')
    end,
}";
    h.engine.scripts.load_source("probe", probe).unwrap();
    let p = h.engine.ctx().spawn_scripted("probe", floating(0.0)).unwrap();
    let seen = h.engine.actors.hook("seen");
    // Only the probe defines `seen`; it is asked about each listener in turn.
    for (rank, id) in listeners.iter().enumerate() {
        h.engine.actors.broadcast(seen, &[HookArg::Actor(*id), HookArg::Number(rank as f64 + 1.0), HookArg::Actor(who)]);
        h.step();
        no_errors(&mut h);
    }
    assert!(h.engine.actors.alive(p));
}

#[test]
fn a_hook_no_behaviour_defines_is_dropped_quietly_and_a_full_queue_counts() {
    let mut h = game();
    h.engine.scripts.load_source("deaf", DEAF).unwrap();
    h.engine.ctx().spawn_scripted("deaf", floating(5.0)).unwrap();
    let nobody = h.engine.actors.hook("nobody");
    for _ in 0..64 {
        assert!(h.engine.actors.broadcast(nobody, &[]));
    }
    assert!(!h.engine.actors.broadcast(nobody, &[]), "the 65th waiting broadcast is refused");
    assert_eq!(h.engine.actors.dropped_broadcasts(), 1);
    h.step();
    no_errors(&mut h);
    assert!(h.engine.actors.broadcasts().is_empty());
    // A hook defined later is heard from then on.
    h.engine.scripts.load_source("late", "return { nobody = function(self) self.layer = 9 end }").unwrap();
    let late = h.engine.ctx().spawn_scripted("late", floating(6.0)).unwrap();
    h.engine.actors.broadcast(nobody, &[]);
    h.step();
    assert_eq!(h.engine.actors.get(late).unwrap().layer, 9);
    no_errors(&mut h);
}

#[test]
fn a_script_broadcast_arrives_in_the_next_tick_and_rust_sees_it_waiting() {
    let mut h = game();
    // The caller broadcasts on its first update; the listener records the tick it heard it.
    h.engine.scripts.load_source("caller", "return { update = function(self)
        if self.vars.done == nil then
            self.vars.done = true
            assert(world.broadcast('ping', 7, self))
        end
    end }").unwrap();
    h.engine.scripts.load_source("hearer", "return { ping = function(self, n, from)
        assert(n == 7 and from ~= nil and from:alive())
        self.layer = time.tick()
    end }").unwrap();
    let hearer = h.engine.ctx().spawn_scripted("hearer", floating(4.0)).unwrap();
    h.engine.ctx().spawn_scripted("caller", floating(8.0)).unwrap();
    let start = h.engine.time.tick;
    h.step();
    assert_eq!(h.engine.actors.broadcasts().len(), 1, "sent during the scripts' run, it waits");
    let seen_before = h.engine.game.seen;
    h.step();
    no_errors(&mut h);
    assert_eq!(h.engine.actors.get(hearer).unwrap().layer, (start + 1) as u8);
    assert!(h.engine.game.seen > seen_before, "Rust's update saw the waiting broadcast");
    // More than four arguments is an error in the caller, not a crash.
    h.engine.scripts.load_source("greedy", "return { update = function(self) world.broadcast('ping', 1, 2, 3, 4, 5) end }").unwrap();
    h.engine.ctx().spawn_scripted("greedy", floating(9.0)).unwrap();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.iter().any(|e| e.contains("at most 4 arguments")), "{errors:?}");
}

#[test]
fn broadcasts_replay_tick_for_tick_after_a_rewind() {
    let mut h = game();
    // Rust broadcasts `pulse` every seventh tick; listeners move to the point it carries and
    // broadcast `echo` back, which other listeners count. Some listeners leave after a while.
    h.engine.scripts.load_source("listener", "return {
        pulse = function(self, tick, at)
            self.pos = at
            self.vars.pulses = (self.vars.pulses or 0) + 1
            world.broadcast('echo', self, tick)
            if self.vars.pulses > 4 and self.id % 3 == 0 then self:despawn() end
        end,
        echo = function(self, from, tick)
            self.vars.echoes = (self.vars.echoes or 0) + tick
            self.layer = (self.vars.echoes % 97)
        end,
    }").unwrap();
    h.engine.scripts.load_source("deaf", DEAF).unwrap();
    for i in 0..12 {
        h.engine.ctx().spawn_scripted(if i % 2 == 0 { "listener" } else { "deaf" }, floating(4.0 * i as f32)).unwrap();
    }
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.actors.len()));
        h.step();
    }
    no_errors(&mut h);
    assert!(seen.iter().any(|s| s.1 < 12), "some listeners left");
    assert_eq!(h.engine.rewind(&mut ring, 80), Ok(80));
    assert_eq!((h.engine.state_hash(), h.engine.actors.len()), seen[80]);
    for expected in &seen[81..] {
        h.step();
        assert_eq!((h.engine.state_hash(), h.engine.actors.len()), *expected, "at tick {}", h.engine.time.tick);
    }
    no_errors(&mut h);
}
