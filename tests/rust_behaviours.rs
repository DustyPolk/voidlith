//! Actor behaviours written in Rust (SPEC.md sections 14.2 and 15.4): they run in the same
//! order as Lua ones, and hash, rewind, save and show in the inspector the same way.
#![cfg(feature = "sim-actors")]

use voidlith::sim::{Behaviour, Me, Var};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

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

fn game(max_actors: usize) -> HeadlessGame<Empty> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    cfg.max_actors = max_actors;
    let mut h = HeadlessGame::new(&cfg, 1, Empty::init).unwrap();
    h.engine.hot_reload.enabled = false;
    h
}

fn errors(h: &HeadlessGame<Empty>) -> Vec<String> {
    h.engine.diagnostics().script_errors
}

fn no_errors(h: &HeadlessGame<Empty>) {
    let errors = errors(h);
    assert!(errors.is_empty(), "{errors:?}");
}

fn floating(i: usize) -> Actor {
    Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new((i % 60) as f32, (i / 60) as f32)) }
}

const PHASE: Var = Var::at(0);
const COUNT: Var = Var::at(1);

struct Wander;

impl Behaviour for Wander {
    const VARS: &'static [&'static str] = &["phase", "n"];

    fn spawn(&self, me: &mut Me) {
        me.set_gravity(0.0);
        me.set_collides(false);
        let phase = me.random_range(0.0, 6.28);
        me.set_var(PHASE, phase);
    }

    fn update(&self, me: &mut Me) {
        let t = me.tick() as f64 * 0.05 + me.number(PHASE);
        me.set_vel(Vec2::new((t.cos() * 0.5) as f32, (t.sin() * 0.5) as f32));
        let n = me.number(COUNT);
        me.set_var(COUNT, n + 1.0);
    }
}

#[cfg(feature = "lua")]
const WANDER_LUA: &str = "
return {
    spawn = function(self)
        self.gravity = 0
        self.collides = false
        self.vars.phase = rng.range(0, 6.28)
    end,
    update = function(self)
        local t = time.tick() * 0.05 + self.vars.phase
        self.vel = vec2(math.cos(t) * 0.5, math.sin(t) * 0.5)
        self.vars.n = (self.vars.n or 0) + 1
    end,
}";

#[cfg(feature = "lua")]
fn pair(count: usize, pick: impl Fn(usize) -> &'static str) -> (HeadlessGame<Empty>, HeadlessGame<Empty>) {
    let build = |rust: bool| {
        let mut h = game(count + 8);
        if rust {
            h.engine.ctx().define_behaviour("a", Wander).unwrap();
        } else {
            h.engine.scripts.load_source("a", WANDER_LUA).unwrap();
        }
        h.engine.scripts.load_source("b", WANDER_LUA).unwrap();
        for i in 0..count {
            h.engine.ctx().spawn_scripted(pick(i), floating(i)).unwrap();
        }
        h
    };
    (build(false), build(true))
}

#[cfg(feature = "lua")]
fn same_for(ticks: u32, lua: &mut HeadlessGame<Empty>, mixed: &mut HeadlessGame<Empty>) {
    assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "before the first tick");
    for tick in 1..=ticks {
        lua.step();
        mixed.step();
        assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "after tick {tick}");
    }
    no_errors(lua);
    no_errors(mixed);
    let moved = lua.engine.actors.iter().filter(|(_, a)| a.vel != Vec2::ZERO).count();
    assert!(moved > 0, "the actors should be moving");
}

#[cfg(feature = "lua")]
#[test]
fn a_thousand_mixed_actors_hash_as_a_thousand_lua_actors() {
    let (mut lua, mut mixed) = pair(1000, |i| if i % 2 == 0 { "a" } else { "b" });
    same_for(40, &mut lua, &mut mixed);
}

#[cfg(feature = "lua")]
#[test]
fn mixed_actors_in_blocks_hash_as_lua_actors() {
    let (mut lua, mut mixed) = pair(1000, |i| if (i / 100) % 2 == 0 { "a" } else { "b" });
    same_for(40, &mut lua, &mut mixed);
}

#[cfg(feature = "lua")]
#[test]
fn a_rust_actor_sees_what_an_earlier_lua_actor_wrote_this_tick() {
    struct Reader;
    impl Behaviour for Reader {
        const VARS: &'static [&'static str] = &[];
        fn update(&self, me: &mut Me) {
            if let Some(leader) = me.nearest(Vec2::new(0.0, 0.0), "leader", 1000.0) {
                let x = me.pos_of(leader).map_or(-1.0, |p| p.x);
                me.set_health(x);
            }
        }
    }
    let mut h = game(8);
    h.engine.ctx().define_behaviour("reader", Reader).unwrap();
    h.engine.scripts.load_source("leader", "return { update = function(self) self.pos = vec2(time.tick() + 100, 5) end }").unwrap();
    let tag = h.engine.actors.tag("leader");
    let leader = h.engine.ctx().spawn_scripted("leader", Actor { tags: tag, ..floating(0) }).unwrap();
    let reader = h.engine.ctx().spawn_scripted("reader", floating(1)).unwrap();
    let _ = leader;
    for _ in 0..6 {
        h.step();
        let tick = h.engine.time.tick;
        let seen = h.engine.actors.get(reader).unwrap().health;
        if tick > 1 {
            assert_eq!(seen, tick as f32 + 99.0, "tick {tick}: the reader runs after the leader, so sees this tick's write");
        }
    }
    no_errors(&h);
}

#[test]
fn an_actor_spawned_in_update_runs_from_the_next_tick() {
    struct Spawner;
    impl Behaviour for Spawner {
        const VARS: &'static [&'static str] = &["done"];
        fn update(&self, me: &mut Me) {
            if me.var(Var::at(0)) == voidlith::sim::Value::Unset {
                me.set_var(Var::at(0), true);
                me.spawn("ticker", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(40.0, 20.0)) });
            }
        }
    }
    struct Ticker;
    impl Behaviour for Ticker {
        const VARS: &'static [&'static str] = &[];
        fn spawn(&self, me: &mut Me) {
            me.set_health(100.0);
        }
        fn update(&self, me: &mut Me) {
            let h = me.health();
            me.set_health(h + 1.0);
        }
    }
    let mut h = game(8);
    h.engine.ctx().define_behaviour("spawner", Spawner).unwrap();
    h.engine.ctx().define_behaviour("ticker", Ticker).unwrap();
    h.engine.ctx().spawn_scripted("spawner", floating(0)).unwrap();
    h.step();
    let (_, child) = h.engine.actors.iter().find(|(_, a)| a.pos.x == 40.0).expect("the child exists after the tick that spawned it");
    assert_eq!(child.health, 100.0, "its spawn hook ran, its update has not");
    h.step();
    let (_, child) = h.engine.actors.iter().find(|(_, a)| a.pos.x == 40.0).unwrap();
    assert_eq!(child.health, 101.0, "its first update is in the next tick");
    h.step();
    let (_, child) = h.engine.actors.iter().find(|(_, a)| a.pos.x == 40.0).unwrap();
    assert_eq!(child.health, 102.0);
    no_errors(&h);
}

#[cfg(feature = "lua")]
#[test]
fn a_name_defined_in_rust_and_lua_is_refused() {
    let mut h = game(8);
    h.engine.ctx().define_behaviour("a", Wander).unwrap();
    assert!(h.engine.ctx().define_behaviour("a", Wander).is_ok(), "defining a Rust name again replaces it");
    let lua = h.engine.scripts.load_source("a", WANDER_LUA);
    assert!(lua.is_err(), "Lua after Rust: {lua:?}");
    h.engine.scripts.load_source("b", WANDER_LUA).unwrap();
    let rust = h.engine.ctx().define_behaviour("b", Wander);
    assert!(rust.is_err(), "Rust after Lua: {rust:?}");
    let id = h.engine.ctx().spawn_scripted("b", floating(0)).unwrap();
    h.step();
    assert_ne!(h.engine.actors.get(id).unwrap().vel, Vec2::ZERO);
}

#[test]
fn an_unknown_behaviour_name_is_reported() {
    let mut h = game(8);
    h.engine.ctx().spawn_scripted("nobody", floating(0)).unwrap();
    assert!(errors(&h).iter().any(|e| e.contains("nobody")), "{:?}", errors(&h));
}

#[test]
fn a_panic_in_a_hook_stops_that_actor_and_no_other() {
    struct Bomb;
    impl Behaviour for Bomb {
        const VARS: &'static [&'static str] = &[];
        fn update(&self, me: &mut Me) {
            if me.tick() == 3 {
                panic!("boom");
            }
            me.set_health(me.health() + 1.0);
        }
    }
    let mut h = game(8);
    h.engine.ctx().define_behaviour("bomb", Bomb).unwrap();
    let (a, b) = (h.engine.ctx().spawn_scripted("bomb", floating(0)).unwrap(), h.engine.ctx().spawn_scripted("bomb", floating(1)).unwrap());
    for _ in 0..6 {
        h.step();
    }
    let seen = errors(&h);
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen[0].contains("boom"));
    assert_eq!(h.engine.actors.get(a).unwrap().health, h.engine.actors.get(b).unwrap().health);
    assert!(h.engine.actors.get(a).unwrap().health < 6.0, "stopped for good");
}

#[cfg(feature = "lua")]
#[test]
fn an_actor_moved_from_lua_to_rust_and_back_keeps_its_place_and_its_hash() {
    let (mut lua, mut mixed) = pair(60, |i| if i % 3 == 0 { "a" } else { "b" });
    for tick in 1..=30 {
        lua.step();
        mixed.step();
        if tick == 10 || tick == 20 {
            let to = if tick == 10 { "b" } else { "a" };
            let ids: Vec<ActorId> = lua.engine.actors.iter().map(|(id, _)| id).filter(|id| id.index() % 6 == 0).collect();
            for id in ids {
                lua.engine.ctx().attach(id, to);
                mixed.engine.ctx().attach(id, to);
            }
        }
        assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "after tick {tick}");
    }
    no_errors(&lua);
    no_errors(&mixed);
}

#[test]
fn a_despawned_rust_actor_leaves_nothing_to_the_next_in_its_slot() {
    let mut h = game(8);
    h.engine.ctx().define_behaviour("wander", Wander).unwrap();
    let first = h.engine.ctx().spawn_scripted("wander", floating(0)).unwrap();
    for _ in 0..5 {
        h.step();
    }
    h.engine.actors.despawn(first);
    h.step();
    let blank = h.engine.state_hash();
    let second = h.engine.ctx().spawn_scripted("wander", floating(0)).unwrap();
    assert_eq!(second.index(), first.index(), "the slot is reused");
    assert_ne!(h.engine.state_hash(), blank);
    h.step();
    assert!(h.engine.actors.get(first).is_none(), "the old id is dead");
    assert!(h.engine.actors.get(second).is_some());
    no_errors(&h);
}

#[cfg(feature = "rewind")]
#[test]
fn rust_actor_vars_survive_a_rewind_and_a_world_save() {
    use voidlith::sim::Rewind;
    let mut h = game(64);
    h.engine.ctx().define_behaviour("wander", Wander).unwrap();
    for i in 0..20 {
        h.engine.ctx().spawn_scripted("wander", floating(i)).unwrap();
    }
    let mut ring = Rewind::new(100);
    let mut seen = Vec::new();
    for _ in 0..60 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    let end = h.engine.state_hash();
    assert_eq!(h.engine.rewind(&mut ring, 20), Ok(20));
    assert_eq!(h.engine.state_hash(), seen[20]);
    for expected in &seen[21..] {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "at tick {}", h.engine.time.tick);
    }
    h.step();
    assert_eq!(h.engine.state_hash(), end);
    no_errors(&h);

    #[cfg(feature = "save")]
    {
        let save = h.engine.save_world_cpu().unwrap();
        let mut b = game(64);
        b.engine.ctx().define_behaviour("wander", Wander).unwrap();
        b.engine.load_world(&save).unwrap();
        assert_eq!(b.engine.state_hash(), h.engine.state_hash(), "loaded into a fresh engine");
        for tick in 0..30 {
            h.step();
            b.step();
            assert_eq!(b.engine.state_hash(), h.engine.state_hash(), "tick {tick} after the load");
        }
        no_errors(&b);

        let mut c = game(64);
        let refused = c.engine.load_world(&save);
        assert!(refused.is_err(), "no behaviour of that name here");
        assert_eq!(c.engine.actors.len(), 0, "nothing was loaded");
    }
}

#[test]
fn rust_actors_in_a_time_bubble_take_their_steps() {
    use voidlith::sim::bubbles::BubbleShape;
    struct Counter;
    impl Behaviour for Counter {
        const VARS: &'static [&'static str] = &[];
        fn update(&self, me: &mut Me) {
            me.set_health(me.health() + 1.0);
        }
    }
    let mut h = game(8);
    h.engine.ctx().define_behaviour("counter", Counter).unwrap();
    let inside = h.engine.ctx().spawn_scripted("counter", floating(0)).unwrap();
    let outside = h.engine.ctx().spawn_scripted("counter", Actor { pos: Vec2::new(500.0, 500.0), ..floating(1) }).unwrap();
    assert!(h.engine.ctx().time.bubble(1, BubbleShape::circle(Vec2::ZERO, 64.0), 2.0));
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.actors.get(outside).unwrap().health, 10.0);
    assert_eq!(h.engine.actors.get(inside).unwrap().health, 20.0, "two steps a tick in a fast bubble");
    no_errors(&h);
}

#[cfg(feature = "lua")]
mod lua_switching {
    use super::*;
    use std::time::Duration;

    const COUNT_LUA: &str = "return { update = function(self) self.health = self.health + 1 end }";
    const DRAW_LUA: &str = "return { update = function(self) self.health = rng.range(0, 1000) end }";

    struct Noop;
    impl Behaviour for Noop {
        const VARS: &'static [&'static str] = &[];
    }

    struct Draw;
    impl Behaviour for Draw {
        const VARS: &'static [&'static str] = &[];
        fn update(&self, me: &mut Me) {
            let x = me.random_range(0.0, 1000.0);
            me.set_health(x as f32);
        }
    }

    fn health(h: &HeadlessGame<Empty>, id: ActorId) -> f32 {
        h.engine.actors.get(id).unwrap().health
    }

    #[test]
    fn an_actor_that_goes_from_lua_to_rust_and_back_in_one_gap_runs_once_a_tick() {
        let mut h = game(8);
        h.engine.scripts.load_source("a", COUNT_LUA).unwrap();
        h.engine.ctx().define_behaviour("r", Noop).unwrap();
        let id = h.engine.ctx().spawn_scripted("a", floating(0)).unwrap();
        h.step();
        let base = health(&h, id);
        h.engine.ctx().attach(id, "r");
        h.engine.ctx().attach(id, "a");
        for _ in 0..3 {
            h.step();
        }
        assert_eq!(health(&h, id), base + 3.0);
        assert_eq!(h.engine.scripts.scripted_actors(), 1);
    }

    #[test]
    fn switches_in_both_directions_between_ticks_keep_every_actor_in_place() {
        let build = |rust: bool| {
            let mut h = game(16);
            h.engine.scripts.load_source("a", DRAW_LUA).unwrap();
            if rust {
                h.engine.ctx().define_behaviour("r", Draw).unwrap();
            } else {
                h.engine.scripts.load_source("r", DRAW_LUA).unwrap();
            }
            h.engine.scripts.load_source("b", DRAW_LUA).unwrap();
            let ids: Vec<ActorId> = ["a", "r", "a", "a", "a"].iter().enumerate().map(|(i, b)| h.engine.ctx().spawn_scripted(b, floating(i)).unwrap()).collect();
            (h, ids)
        };
        let (mut lua, ids) = build(false);
        let (mut mixed, _) = build(true);
        for _ in 0..2 {
            lua.step();
            mixed.step();
        }
        for h in [&mut lua, &mut mixed] {
            h.engine.ctx().attach(ids[3], "r");
            h.engine.ctx().attach(ids[1], "b");
        }
        for tick in 0..3 {
            lua.step();
            mixed.step();
            assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "tick {tick} after the switches");
        }
        no_errors(&lua);
        no_errors(&mixed);
    }

    #[test]
    fn a_lua_script_can_spawn_an_actor_that_runs_a_rust_behaviour() {
        let spawner = "return { update = function(self) if not self.vars.done then self.vars.done = true; world.spawn('b', vec2(10, 10)); world.spawn('r', vec2(20, 10)); world.spawn('b', vec2(30, 10)) end end }";
        let build = |rust: bool| {
            let mut h = game(16);
            if rust {
                h.engine.ctx().define_behaviour("r", Draw).unwrap();
            } else {
                h.engine.scripts.load_source("r", DRAW_LUA).unwrap();
            }
            h.engine.scripts.load_source("b", DRAW_LUA).unwrap();
            h.engine.scripts.load_source("spawner", spawner).unwrap();
            h.engine.ctx().spawn_scripted("spawner", floating(0)).unwrap();
            h
        };
        let (mut lua, mut mixed) = (build(false), build(true));
        for tick in 0..4 {
            lua.step();
            mixed.step();
            assert_eq!(lua.engine.actors.len(), mixed.engine.actors.len());
            assert_eq!(lua.engine.scripts.scripted_actors(), mixed.engine.scripts.scripted_actors(), "tick {tick}");
            assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "tick {tick}");
        }
        assert_eq!(mixed.engine.actors.len(), 4);
        no_errors(&mixed);
        // The child of Rust runs its `update` from the tick after it was spawned.
        let (_, child) = mixed.engine.actors.iter().find(|(_, a)| a.pos.x == 20.0).unwrap();
        assert!(child.health > 0.0);
    }

    #[test]
    fn time_spent_in_rust_hooks_does_not_count_against_the_next_lua_actor() {
        struct Slow;
        impl Behaviour for Slow {
            const VARS: &'static [&'static str] = &[];
            fn update(&self, me: &mut Me) {
                if me.tick() == 3 {
                    std::thread::sleep(Duration::from_millis(80));
                }
            }
        }
        let mut h = game(8);
        h.engine.scripts.budget = 20_000;
        h.engine.ctx().define_behaviour("slow", Slow).unwrap();
        h.engine.scripts.load_source("busy", COUNT_LUA).unwrap();
        h.engine.ctx().spawn_scripted("slow", floating(0)).unwrap();
        let lua = h.engine.ctx().spawn_scripted("busy", floating(1)).unwrap();
        for _ in 0..6 {
            h.step();
        }
        no_errors(&h);
        assert_eq!(health(&h, lua), 6.0);
    }
}

#[cfg(feature = "tiled")]
#[test]
fn a_map_object_runs_the_rust_behaviour_it_names() {
    use voidlith::world::tilemap::{MapObject, Prop};
    struct Count;
    impl Behaviour for Count {
        const VARS: &'static [&'static str] = &[];
        fn update(&self, me: &mut Me) {
            me.set_health(me.health() + 1.0);
        }
    }
    let mut h = game(8);
    h.engine.ctx().define_behaviour("count", Count).unwrap();
    let object = MapObject { id: 1, name: "bat".into(), class: "spawn".into(), props: vec![("behaviour".into(), Prop::Text("count".into()))], ..Default::default() };
    let id = h.engine.ctx().spawn_object(&object).unwrap();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(h.engine.actors.get(id).unwrap().health, 3.0);
    no_errors(&h);
}

/// Each case runs a game whose behaviour `r` is written in Rust against its twin, where `r` is
/// written in Lua, and expects the same game.
#[cfg(feature = "lua")]
mod lua_parity {
    use super::*;

    const DRAW_LUA: &str = "return { update = function(self) self.health = rng.range(0, 1000) end }";
    const DRAW_ON_SPAWN_LUA: &str = "
return {
    spawn = function(self)
        self.gravity = 0
        self.collides = false
        self.vel = vec2(0, 2)
        self.health = rng.range(0, 1000)
    end,
    update = function(self) self.health = rng.range(0, 1000) end,
}";

    struct DrawOnSpawn;
    impl Behaviour for DrawOnSpawn {
        const VARS: &'static [&'static str] = &[];
        fn spawn(&self, me: &mut Me) {
            me.set_gravity(0.0);
            me.set_collides(false);
            me.set_vel(Vec2::new(0.0, 2.0));
            let x = me.random_range(0.0, 1000.0);
            me.set_health(x as f32);
        }
        fn update(&self, me: &mut Me) {
            let x = me.random_range(0.0, 1000.0);
            me.set_health(x as f32);
        }
    }

    fn twins(define: impl Fn(&mut HeadlessGame<Empty>, bool)) -> (HeadlessGame<Empty>, HeadlessGame<Empty>) {
        let build = |rust: bool| {
            let mut h = game(16);
            define(&mut h, rust);
            h
        };
        (build(false), build(true))
    }

    fn define_r(h: &mut HeadlessGame<Empty>, rust: bool) {
        if rust {
            h.engine.ctx().define_behaviour("r", DrawOnSpawn).unwrap();
        } else {
            h.engine.scripts.load_source("r", DRAW_ON_SPAWN_LUA).unwrap();
        }
    }

    fn same_hash_for(ticks: u32, lua: &mut HeadlessGame<Empty>, mixed: &mut HeadlessGame<Empty>) {
        assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "after setup");
        for tick in 1..=ticks {
            lua.step();
            mixed.step();
            assert_eq!(lua.engine.actors.len(), mixed.engine.actors.len(), "actors after tick {tick}");
            assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "after tick {tick}");
        }
        no_errors(lua);
        no_errors(mixed);
    }

    #[test]
    fn a_lua_spawn_hook_outside_a_tick_attaches_its_rust_child_at_once() {
        let (mut lua, mut mixed) = twins(|h, rust| {
            define_r(h, rust);
            h.engine.scripts.load_source("s", "return { spawn = function(self) world.spawn('r', vec2(20, 10)) end, update = function(self) self.health = rng.range(0, 1000) end }").unwrap();
            h.engine.ctx().spawn_scripted("s", floating(0)).unwrap();
        });
        assert_eq!(mixed.engine.scripts.scripted_actors(), 2, "the child is attached when setup returns");
        same_hash_for(4, &mut lua, &mut mixed);
    }

    #[test]
    fn lua_world_spawn_of_a_rust_behaviour_returns_the_actor_after_its_spawn_hook() {
        let sword = "
return {
    update = function(self)
        if self.vars.sword == nil then
            local s = world.spawn('r', self.pos + vec2(4, 0))
            self.vars.sword = s
            self.vars.spawns = (self.vars.spawns or 0) + 1
            if s then
                self.vars.seen = s.health
                s.vel = vec2(1, 0)
            end
        end
    end,
}";
        let (mut lua, mut mixed) = twins(|h, rust| {
            define_r(h, rust);
            h.engine.scripts.load_source("hero", sword).unwrap();
            h.engine.ctx().spawn_scripted("hero", floating(0)).unwrap();
        });
        same_hash_for(5, &mut lua, &mut mixed);
        assert_eq!(mixed.engine.actors.len(), 2, "the hero spawned one sword");
        let (_, sword) = mixed.engine.actors.iter().find(|(_, a)| a.vel.x == 1.0).expect("the hero's write after world.spawn is kept");
        assert_eq!(sword.vel, Vec2::new(1.0, 0.0));
    }

    #[test]
    fn spawn_hooks_that_cross_between_lua_and_rust_attach_in_spawn_order() {
        struct Parent;
        impl Behaviour for Parent {
            const VARS: &'static [&'static str] = &[];
            fn spawn(&self, me: &mut Me) {
                let pos = me.pos() + Vec2::new(4.0, 0.0);
                me.spawn("middle", Actor::at(pos));
            }
        }
        struct Leaf;
        impl Behaviour for Leaf {
            const VARS: &'static [&'static str] = &[];
            fn spawn(&self, me: &mut Me) {
                let x = me.random_range(0.0, 1000.0);
                me.set_health(x as f32);
            }
            fn update(&self, me: &mut Me) {
                let x = me.random_range(0.0, 1000.0);
                me.set_health(x as f32);
            }
        }
        let (mut lua, mut mixed) = twins(|h, rust| {
            if rust {
                h.engine.ctx().define_behaviour("parent", Parent).unwrap();
            } else {
                h.engine.scripts.load_source("parent", "return { spawn = function(self) world.spawn('middle', self.pos + vec2(4, 0)) end }").unwrap();
            }
            h.engine.scripts.load_source("middle", "return { spawn = function(self) world.spawn('leaf', self.pos + vec2(4, 0)) end, update = function(self) self.health = rng.range(0, 1000) end }").unwrap();
            if rust {
                h.engine.ctx().define_behaviour("leaf", Leaf).unwrap();
            } else {
                h.engine.scripts.load_source("leaf", "return { spawn = function(self) self.health = rng.range(0, 1000) end, update = function(self) self.health = rng.range(0, 1000) end }").unwrap();
            }
            h.engine.scripts.load_source("root", "return { update = function(self) if time.tick() % 2 == 0 then world.spawn('parent', vec2(time.tick(), 20)) end end }").unwrap();
            h.engine.ctx().spawn_scripted("root", floating(0)).unwrap();
            h.engine.ctx().spawn_scripted("parent", floating(1)).unwrap();
        });
        assert_eq!(mixed.engine.scripts.scripted_actors(), 4, "root, and a parent, a middle and a leaf at setup");
        same_hash_for(5, &mut lua, &mut mixed);
        assert_eq!(mixed.engine.scripts.scripted_actors(), 13);
    }

    struct Ctr;
    impl Behaviour for Ctr {
        const VARS: &'static [&'static str] = &["home", "n"];
        fn spawn(&self, me: &mut Me) {
            let pos = me.pos();
            me.set_var(Var::at(0), pos);
        }
        fn update(&self, me: &mut Me) {
            let n = me.number(Var::at(1));
            me.set_var(Var::at(1), n + 1.0);
        }
    }

    const CTR_LUA: &str = "return { spawn = function(self) self.vars.home = self.pos end, update = function(self) self.vars.n = (self.vars.n or 0) + 1 end }";

    fn define_ctr(h: &mut HeadlessGame<Empty>, rust: bool) {
        if rust {
            h.engine.ctx().define_behaviour("ctr", Ctr).unwrap();
        } else {
            h.engine.scripts.load_source("ctr", CTR_LUA).unwrap();
        }
    }

    #[test]
    fn lua_reads_and_writes_the_vars_of_a_rust_actor() {
        let poker = "return { update = function(self) if time.tick() == 3 then local o = world.nearest(self.pos, 'ctr', 1000); o.vars.n = 100 end end }";
        let reader = "
return {
    update = function(self)
        local o = world.nearest(self.pos, 'ctr', 1000)
        self.health = o.vars.n or -1
        self.vel = o.vars.home or vec2(-1, -1)
        self.vars.unset = o.vars.never_written
    end,
}";
        let (mut lua, mut mixed) = twins(|h, rust| {
            h.engine.scripts.load_source("poker", poker).unwrap();
            define_ctr(h, rust);
            h.engine.scripts.load_source("reader", reader).unwrap();
            let tag = h.engine.actors.tag("ctr");
            h.engine.ctx().spawn_scripted("poker", floating(0)).unwrap();
            h.engine.ctx().spawn_scripted("ctr", Actor { tags: tag, ..floating(1) }).unwrap();
            h.engine.ctx().spawn_scripted("reader", floating(2)).unwrap();
        });
        same_hash_for(5, &mut lua, &mut mixed);
        let (_, reader) = mixed.engine.actors.iter().last().unwrap();
        assert_eq!(reader.health, 102.0, "set to 100 in the fourth step, where time.tick() is 3, and counted up by the Rust actor in that step and the fifth, before the reader runs");
        assert_eq!(reader.vel, Vec2::new(1.0, 0.0), "the Rust actor's home, a vector");
    }

    #[test]
    fn a_rust_behaviour_attached_to_an_actor_with_vars_starts_them_empty() {
        let poker = "
return {
    update = function(self)
        local o = world.nearest(self.pos, 'ctr', 1000)
        if time.tick() == 0 then o.vars.n = 77 end
        if time.tick() == 4 then o.vars.n = 100 end
    end,
}";
        let reader = "return { update = function(self) self.health = world.nearest(self.pos, 'ctr', 1000).vars.n or -1 end }";
        let (mut lua, mut mixed) = twins(|h, rust| {
            h.engine.scripts.load_source("poker", poker).unwrap();
            define_ctr(h, rust);
            h.engine.scripts.load_source("reader", reader).unwrap();
            let tag = h.engine.actors.tag("ctr");
            h.engine.ctx().spawn_scripted("poker", floating(0)).unwrap();
            h.engine.actors.spawn(Actor { tags: tag, ..floating(1) }).unwrap();
            h.engine.ctx().spawn_scripted("reader", floating(2)).unwrap();
        });
        let health = |h: &HeadlessGame<Empty>| h.engine.actors.iter().last().unwrap().1.health;
        same_hash_for(2, &mut lua, &mut mixed);
        assert_eq!(health(&mixed), 77.0, "the reader sees what the poker wrote on the actor with no behaviour");
        for h in [&mut lua, &mut mixed] {
            let bare = h.engine.actors.iter().nth(1).unwrap().0;
            h.engine.ctx().attach(bare, "ctr");
            h.step();
        }
        assert_eq!(health(&mixed), -1.0, "a behaviour's vars start empty, so the 77 is gone");
        same_hash_for(3, &mut lua, &mut mixed);
        assert_eq!(health(&mixed), 101.0, "the poker's 100 reached the Rust actor, which counted it up once before the reader ran again");
    }

    #[cfg(feature = "rewind")]
    #[test]
    fn a_script_reaches_a_rust_actors_vars_after_a_rewind() {
        use voidlith::sim::Rewind;
        let poker = "
return {
    update = function(self)
        if time.tick() == 0 then world.nearest(self.pos, 'prop', 1000).vars.n = 77 end
        if time.tick() == 4 then world.nearest(self.pos, 'ctr', 1000).vars.n = 100 end
    end,
}";
        let reader = "return { update = function(self) self.health = world.nearest(self.pos, 'ctr', 1000).vars.n or -1 end }";
        let (mut lua, mut mixed) = twins(|h, rust| {
            h.engine.scripts.load_source("poker", poker).unwrap();
            define_ctr(h, rust);
            h.engine.scripts.load_source("reader", reader).unwrap();
            let (prop, ctr) = (h.engine.actors.tag("prop"), h.engine.actors.tag("ctr"));
            h.engine.ctx().spawn_scripted("poker", floating(0)).unwrap();
            h.engine.actors.spawn(Actor { tags: prop, ..floating(1) }).unwrap();
            h.engine.ctx().spawn_scripted("ctr", Actor { tags: ctr, ..floating(2) }).unwrap();
            h.engine.ctx().spawn_scripted("reader", floating(3)).unwrap();
        });
        let health = |h: &HeadlessGame<Empty>| h.engine.actors.iter().last().unwrap().1.health;
        for h in [&mut lua, &mut mixed] {
            let mut ring = Rewind::new(8);
            for _ in 0..3 {
                h.engine.record(&mut ring);
                h.step();
            }
            assert_eq!(h.engine.rewind(&mut ring, 2), Ok(2));
            h.step();
        }
        assert_eq!(health(&mixed), 3.0, "the reader sees the Rust actor's third count, not what the snapshot held");
        same_hash_for(3, &mut lua, &mut mixed);
        assert_eq!(health(&mixed), 102.0, "the poker's 100 reached the Rust actor after the rewind, and it counted on from there");
    }

    #[test]
    fn a_rust_actor_that_another_actor_despawned_is_no_longer_counted() {
        let killer = "return { update = function(self) if time.tick() == 1 then world.nearest(self.pos, 'ctr', 1000):despawn() end end }";
        let (mut lua, mut mixed) = twins(|h, rust| {
            define_ctr(h, rust);
            h.engine.scripts.load_source("killer", killer).unwrap();
            let tag = h.engine.actors.tag("ctr");
            h.engine.ctx().spawn_scripted("ctr", Actor { tags: tag, ..floating(0) }).unwrap();
            h.engine.ctx().spawn_scripted("killer", floating(1)).unwrap();
        });
        let counted = |lua: &HeadlessGame<Empty>, mixed: &HeadlessGame<Empty>| (lua.engine.scripts.scripted_actors(), mixed.engine.scripts.scripted_actors());
        same_hash_for(1, &mut lua, &mut mixed);
        assert_eq!(counted(&lua, &mixed), (2, 2));
        same_hash_for(1, &mut lua, &mut mixed);
        assert_eq!(counted(&lua, &mixed), (1, 1), "the killer ran after the actor it despawned, in the same tick");
        same_hash_for(2, &mut lua, &mut mixed);
        assert_eq!(counted(&lua, &mixed), (1, 1));
        no_errors(&mixed);
    }

    #[test]
    fn a_lua_write_to_a_var_a_rust_behaviour_does_not_name_is_one_error() {
        let mut h = game(8);
        h.engine.ctx().define_behaviour("ctr", Ctr).unwrap();
        h.engine.scripts.load_source("poker", "return { update = function(self) if time.tick() == 1 then world.nearest(self.pos, 'ctr', 1000).vars.speed = 3 end end }").unwrap();
        let tag = h.engine.actors.tag("ctr");
        h.engine.ctx().spawn_scripted("poker", floating(0)).unwrap();
        h.engine.ctx().spawn_scripted("ctr", Actor { tags: tag, ..floating(1) }).unwrap();
        for _ in 0..3 {
            h.step();
        }
        let errors = errors(&h);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("ctr") && errors[0].contains("speed"), "{errors:?}");
    }

    #[test]
    fn a_lua_write_of_a_value_a_var_cannot_hold_to_a_rust_actor_is_an_error_on_that_line() {
        let mut h = game(8);
        h.engine.ctx().define_behaviour("ctr", Ctr).unwrap();
        h.engine.scripts.load_source("poker", "return { update = function(self) if time.tick() == 1 then world.nearest(self.pos, 'ctr', 1000).vars.n = 'three' end end }").unwrap();
        let tag = h.engine.actors.tag("ctr");
        h.engine.ctx().spawn_scripted("poker", floating(0)).unwrap();
        h.engine.ctx().spawn_scripted("ctr", Actor { tags: tag, ..floating(1) }).unwrap();
        h.step();
        no_errors(&h);
        h.step();
        let errors = errors(&h);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("poker") && errors[0].contains("'n' was given a string"), "{errors:?}");
    }

    #[test]
    fn pairs_over_a_rust_actors_vars_lists_nothing() {
        let reader = "
return {
    update = function(self)
        local vars = world.nearest(self.pos, 'ctr', 1000).vars
        local listed = 0
        for _ in pairs(vars) do listed += 1 end
        self.health = listed
        self.gravity = vars.n
    end,
}";
        let mut h = game(8);
        h.engine.ctx().define_behaviour("ctr", Ctr).unwrap();
        h.engine.scripts.load_source("reader", reader).unwrap();
        let tag = h.engine.actors.tag("ctr");
        h.engine.ctx().spawn_scripted("ctr", Actor { tags: tag, ..floating(0) }).unwrap();
        h.engine.ctx().spawn_scripted("reader", floating(1)).unwrap();
        h.step();
        no_errors(&h);
        let (_, reader) = h.engine.actors.iter().last().unwrap();
        assert_eq!((reader.health, reader.gravity), (0.0, 1.0), "no var listed, and `n` read by name");
    }

    #[test]
    fn attaching_a_name_nobody_defines_leaves_a_rust_actor_as_it_was() {
        let (mut lua, mut mixed) = twins(|h, rust| {
            define_r(h, rust);
            h.engine.scripts.load_source("b", DRAW_LUA).unwrap();
            for (i, name) in ["b", "r", "b"].iter().enumerate() {
                h.engine.ctx().spawn_scripted(name, floating(i)).unwrap();
            }
        });
        let r = mixed.engine.actors.iter().nth(1).unwrap().0;
        for h in [&mut lua, &mut mixed] {
            h.step();
            h.engine.ctx().attach(r, "nobody");
        }
        for tick in 1..=3 {
            lua.step();
            mixed.step();
            assert_eq!(lua.engine.state_hash(), mixed.engine.state_hash(), "tick {tick} after the mistake");
        }
        assert_eq!(mixed.engine.scripts.scripted_actors(), 3);
        assert_eq!(errors(&lua), errors(&mixed));
        assert_eq!(errors(&mixed).len(), 1, "{:?}", errors(&mixed));
    }

    #[test]
    fn lua_actors_between_rust_ones_share_one_deadline_a_tick() {
        struct Idle;
        impl Behaviour for Idle {
            const VARS: &'static [&'static str] = &[];
        }
        let spin = "return { update = function(self) local s = 0 for i = 1, 6000 do s += i end self.health = s end }";
        let (mut lua, mut mixed) = twins(|h, rust| {
            h.engine.scripts.budget = 10_000;
            if rust {
                h.engine.ctx().define_behaviour("idle", Idle).unwrap();
            } else {
                h.engine.scripts.load_source("idle", "return {}").unwrap();
            }
            h.engine.scripts.load_source("spin", spin).unwrap();
            for (i, name) in ["spin", "idle", "spin", "idle", "spin"].iter().enumerate() {
                h.engine.ctx().spawn_scripted(name, floating(i)).unwrap();
            }
        });
        lua.step();
        mixed.step();
        assert_eq!(errors(&lua).len(), 1, "the second spinner runs past the shared budget: {:?}", errors(&lua));
        assert_eq!(errors(&mixed), errors(&lua));
    }
}
