//! Moving Solids from Luau, pure CPU over a bare `World`.

#![cfg(feature = "lua")]

use voidlith::prelude::*;
use voidlith::assets::Assets;
use voidlith::audio::Audio;
use voidlith::engine::tuning::Tuning;
use voidlith::engine::world_ctx::WorldCtx;
use voidlith::sim::SimState;
use voidlith::sim::bubbles::BubbleShape;
use voidlith::world::solids::{Blocker, Obstacle};
use voidlith::world::tilemap::Prop;
use voidlith::script::Scripts;

const ROCK: [u8; 4] = [90, 80, 70, 255];

struct Rig {
    sim: SimState,
    scripts: Scripts,
    input: Input,
    assets: Assets,
    audio: Audio,
    tuning: Tuning,
}

impl Rig {
    fn new() -> Rig {
        let mut sim = SimState::new(60, 7, 64);
        sim.world.create_terrain(64, 64, Vec2::ZERO, 10).generate_materials(|_, y| (y >= 32).then_some((ROCK, Material::Rock)));
        Rig {
            sim,
            scripts: Scripts::new(64).expect("Lua host"),
            input: Input::default(),
            assets: Assets::default(),
            audio: Audio::silent(),
            tuning: Tuning::default(),
        }
    }

    fn split(&mut self) -> (&mut Scripts, WorldCtx<'_>) {
        let Rig { sim, scripts, input, assets, audio, tuning } = self;
        let ctx = WorldCtx { sim, gfx: None, assets, input, audio, tuning };
        (scripts, ctx)
    }

    fn actor(&mut self, behaviour: &str, at: Vec2) -> ActorId {
        let id = self.sim.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(at) }).unwrap();
        let (scripts, mut ctx) = self.split();
        scripts.attach(&mut ctx, id, behaviour);
        id
    }

    /// One tick as the engine runs it.
    fn tick(&mut self) {
        let bubbles = self.sim.time.bubbles().clone();
        self.sim.actors.clock(&bubbles);
        self.sim.world.solids.clock(&bubbles);
        let (scripts, mut ctx) = self.split();
        scripts.tick(&mut ctx);
        self.sim.world.step_solids(&mut self.sim.actors);
        self.sim.actors.step(&self.sim.world, &[], 1000.0 / 60.0);
        self.sim.time.tick += 1;
    }

    fn errors(&mut self) -> Vec<String> {
        self.scripts.take_errors()
    }

    fn solid(&self, id: SolidId) -> MovingSolid {
        self.sim.world.solids.get(id).expect("the solid is there")
    }
}

fn only(rig: &Rig) -> (SolidId, MovingSolid) {
    let mut all = rig.sim.world.solids.iter();
    let one = all.next().expect("one solid");
    assert!(all.next().is_none(), "no other");
    one
}

#[test]
fn a_script_makes_a_solid_sets_its_velocity_each_tick_and_reads_where_it_was_blocked() {
    let mut rig = Rig::new();
    let src = "return {
        spawn = function(self)
            local lift, why = solids.add(vec2(10, 20), vec2(8, 4), { layer = 3, color = 0xc04020 })
            assert(lift and why == nil, 'there is room for the first solid')
            assert(lift:alive() and lift.pos == vec2(10, 20) and lift.size == vec2(8, 4) and lift.pixels == 0)
            assert(lift.vel == vec2(0, 0) and lift.layer == 3 and lift.color == 0xc04020)
            assert(not lift.blocked and lift.blocked_x == nil and lift.blocked_y == nil)
            self.vars.lift = lift.id
        end,
        update = function(self)
            local lift = solids.get(self.vars.lift)
            lift.vel = vec2(0, 2)
            if lift.blocked_y == 'world' and lift.blocked then
                self.health = lift.pos.y
            end
        end,
    }";
    rig.scripts.load_source("dropper", src).unwrap();
    rig.actor("dropper", Vec2::new(40.0, 10.0));
    assert_eq!(rig.errors(), Vec::<String>::new());
    let (id, made) = only(&rig);
    assert_eq!((made.pos, made.size, made.layer, made.color), (IVec2::new(10, 20), UVec2::new(8, 4), 3, [0xc0, 0x40, 0x20]));

    for _ in 0..20 {
        rig.tick();
    }
    assert_eq!(rig.errors(), Vec::<String>::new());
    let now = rig.solid(id);
    assert_eq!(now.pos, IVec2::new(10, 28), "dropped to the rock, whose top is 32, and stopped with its 4 pixels on it");
    assert_eq!(now.vel, Vec2::new(0.0, 2.0), "the engine leaves the velocity the script set");
    assert_eq!((now.blocked_x, now.blocked_y), (None, Some(Blocker::World)));
    let reader = rig.sim.actors.iter().next().unwrap().1;
    assert_eq!(reader.health, 28.0, "the script saw 'world' on y and blocked true in the tick after");
}

#[test]
fn a_solid_the_script_removed_is_gone_for_every_handle_as_a_despawned_actor_is() {
    let mut rig = Rig::new();
    let src = "return {
        spawn = function(self)
            local a = solids.add(vec2(10, 10), vec2(8, 4))
            local b = solids.get(a.id)
            assert(a == b, 'one table for one solid')
            assert(a:remove() and not a:remove(), 'it is removed once')
            assert(not a:alive() and not b:alive() and solids.get(a.id) == nil)
            self.vars.checks = 1
            local read = pcall(function() return a.pos end)
            local write = pcall(function() a.vel = vec2(1, 0) end)
            assert(not read and not write, 'a gone solid is an error to read or write')
            local c = solids.add(vec2(30, 10), vec2(8, 4))
            assert(c.id ~= a.id and c:alive() and not a:alive())
        end,
    }";
    rig.scripts.load_source("remover", src).unwrap();
    rig.actor("remover", Vec2::ZERO);
    assert_eq!(rig.errors(), Vec::<String>::new());
    assert_eq!(rig.sim.world.solids.len(), 1);
}

#[test]
fn a_script_that_asks_for_a_solid_with_no_room_is_told_why() {
    let mut rig = Rig::new();
    let src = "return {
        spawn = function(self)
            for i = 1, 64 do assert(solids.add(vec2(i, 0), vec2(1, 1))) end
            local none, why = solids.add(vec2(0, 5), vec2(1, 1))
            assert(none == nil and why == 'the Moving Solid store is full', why)
            local empty, why = solids.add(vec2(0, 5), vec2(0, 3))
            assert(empty == nil and why == 'the shape has no pixel', why)
        end,
    }";
    rig.scripts.load_source("filler", src).unwrap();
    rig.sim.world.solids.clear();
    rig.actor("filler", Vec2::ZERO);
    assert_eq!(rig.errors(), Vec::<String>::new());
    assert_eq!(rig.sim.world.solids.len(), 64);
}

#[test]
fn a_solids_own_script_runs_each_tick_before_the_solids_move_and_carries_an_actor() {
    let mut rig = Rig::new();
    let lift = "return {
        spawn = function(self) self.vel = vec2(self.props.speed, 0) end,
        update = function(self)
            if self.blocked_x then self.vel = -self.vel end
            if self.pos.x <= 4 and self.vel.x < 0 then self.vel = vec2(self.props.speed, 0) end
        end,
    }";
    rig.scripts.load_source("lift", lift).unwrap();
    let wall = rig.sim.world.solids.add_box(IVec2::new(40, 0), UVec2::new(4, 32)).unwrap();
    let spawn = |rig: &mut Rig| {
        let id = rig.sim.world.solids.add_box(IVec2::new(10, 28), UVec2::new(16, 4)).unwrap();
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, id, "lift", &[("speed".into(), Prop::Number(2.0))]);
        id
    };
    let id = spawn(&mut rig);
    assert_eq!(rig.errors(), Vec::<String>::new());
    assert_eq!(rig.solid(id).vel, Vec2::new(2.0, 0.0), "`spawn` ran at once and read self.props");
    let rider = rig.sim.actors.spawn(Actor { gravity: 0.5, ..Actor::at(Vec2::new(18.0, 28.0)) }).unwrap();

    let mut seen = Vec::new();
    for _ in 0..40 {
        rig.tick();
        seen.push(rig.solid(id).pos.x);
        let top = rig.solid(id).pos;
        let feet = rig.sim.actors.get(rider).unwrap().pos;
        assert_eq!(feet.y, top.y as f32, "the rider stands on the lift all the way");
    }
    assert_eq!(rig.errors(), Vec::<String>::new());
    let right_most = *seen.iter().max().unwrap();
    assert_eq!(right_most, 24, "it stops against the wall at 40 (its 16 wide box ends at 40)");
    assert!(seen.last().unwrap() < &right_most, "then goes back: the script saw blocked_x");
    assert_eq!(rig.sim.world.solids.get(wall).unwrap().pos, IVec2::new(40, 0));
    let feet = rig.sim.actors.get(rider).unwrap().pos;
    let top = rig.solid(id).pos;
    assert!((feet.x - top.x as f32 - 8.0).abs() <= 1.0, "carried along sideways: it is still on the lift, at {feet}");
}

#[test]
fn a_crush_reaches_the_solids_script_and_the_actors_script_in_the_next_tick() {
    let mut rig = Rig::new();
    let press = "return {
        spawn = function(self) self.vel = vec2(0, 1) end,
        crush = function(self, actor, dir, against)
            assert(dir == vec2(0, 1) and against == 'world' and actor:alive())
            self.layer = 5
        end,
    }";
    // The hook marks the actor so that the test can read what it was given.
    let victim = "return {
        crushed = function(self, solid, dir, against)
            assert(solid:alive() and solid.blocked_y == 'actor', 'the solid is stopped by the actor')
            self.health = self.health + 1
            self.layer = if dir == vec2(0, 1) and against == 'world' then 7 else 99
        end,
    }";
    rig.scripts.load_source("press", press).unwrap();
    rig.scripts.load_source("victim", victim).unwrap();
    let actor = rig.sim.actors.spawn(Actor { collides: true, ..Actor::at(Vec2::new(20.0, 32.0)) }).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach(&mut ctx, actor, "victim");
    }
    let top = rig.sim.world.solids.add_box(IVec2::new(14, 0), UVec2::new(12, 4)).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, top, "press", &[]);
    }

    let mut first = None;
    for tick in 0..60 {
        rig.tick();
        if first.is_none() && !rig.sim.world.solids.crushes().is_empty() {
            first = Some(tick);
            let crush = rig.sim.world.solids.crushes()[0];
            assert_eq!((crush.solid, crush.actor, crush.dir, crush.against), (top, actor, IVec2::new(0, 1), Obstacle::World));
            assert_eq!(rig.sim.actors.get(actor).unwrap().health, 0.0, "the hooks run in the tick after the step that pressed");
            assert_eq!(rig.solid(top).layer, 0);
        }
    }
    assert_eq!(rig.errors(), Vec::<String>::new());
    assert!(first.is_some(), "the box pressed on the actor");
    let a = rig.sim.actors.get(actor).unwrap();
    assert!(a.health >= 2.0, "it came again in every tick the box pressed: {}", a.health);
    assert_eq!(a.layer, 7, "dir and against arrived as the solid pressed: down, against the world");
    assert_eq!(rig.solid(top).layer, 5, "the solid's own `crush` ran too");
}

#[test]
fn an_error_in_a_solids_script_names_the_hook_and_stops_only_that_solid() {
    let mut rig = Rig::new();
    rig.scripts.load_source("bad", "return { update = function(self) error('boom') end }").unwrap();
    rig.scripts.load_source("good", "return { update = function(self) self.vel = vec2(1, 0) end }").unwrap();
    let a = rig.sim.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).unwrap();
    let b = rig.sim.world.solids.add_box(IVec2::new(0, 10), UVec2::new(4, 4)).unwrap();
    for (id, name) in [(a, "bad"), (b, "good")] {
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, id, name, &[]);
    }
    for _ in 0..5 {
        rig.tick();
    }
    let errors = rig.errors();
    assert_eq!(errors.len(), 1, "once: the failed solid is stopped, {errors:?}");
    assert!(errors[0].starts_with("bad.update:") && errors[0].contains("boom"), "{errors:?}");
    assert_eq!(rig.solid(b).pos.x, 5, "the other solid's script goes on");
}

#[test]
fn a_solid_with_a_script_in_a_slow_bubble_runs_its_update_as_often_as_it_steps() {
    let mut rig = Rig::new();
    rig.scripts.load_source("count", "return { update = function(self) self.vel = self.vel + vec2(0.25, 0) end }").unwrap();
    let id = rig.sim.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, id, "count", &[]);
    }
    assert!(rig.sim.time.bubble(1, BubbleShape::rect(Vec2::new(-100.0, -100.0), Vec2::new(100.0, 100.0)), 0.5));
    for _ in 0..8 {
        rig.tick();
    }
    assert_eq!(rig.solid(id).vel.x, 1.0, "half the ticks have a step: four runs of update in eight ticks");
}

#[test]
fn a_solid_made_by_solids_add_with_a_behaviour_runs_its_update_every_tick_with_no_rust_attach() {
    let mut rig = Rig::new();
    rig.scripts.load_source("drift", "return { update = function(self) self.vel = vec2(1, 0) end }").unwrap();
    rig.scripts.load_source("maker", "return { spawn = function(self) solids.add(vec2(0, 0), vec2(4, 4), { behaviour = 'drift' }) end }").unwrap();
    rig.actor("maker", Vec2::new(50.0, 5.0));
    for _ in 0..10 {
        rig.tick();
    }
    let (_, solid) = only(&rig);
    assert!(solid.pos.x >= 9, "update ran every tick: x is {}", solid.pos.x);
    assert!(rig.errors().is_empty());
}

#[test]
fn the_guides_lift_snippet_moves_when_run_as_written() {
    let mut rig = Rig::new();
    rig.scripts.load_source("lift", "return { update = function(self) self.vel = vec2(0, -0.25) end }").unwrap();
    rig.scripts.load_source(
        "maker",
        "return { spawn = function(self)
            local lift, why = solids.add(vec2(20, 20), vec2(24, 4), { layer = 11, color = 0x58a23f, behaviour = 'lift', props = { travel = 12 } })
            if lift == nil then error(why) end
        end }",
    )
    .unwrap();
    rig.actor("maker", Vec2::new(50.0, 5.0));
    for _ in 0..40 {
        rig.tick();
    }
    let (_, solid) = only(&rig);
    assert!(solid.pos.y < 20, "the lift rose: y is {}", solid.pos.y);
}

#[test]
fn a_script_that_removes_its_own_solid_in_a_fast_bubble_is_not_called_again() {
    let mut rig = Rig::new();
    rig.scripts.load_source("selfrm", "return { update = function(self) if self.pos.x >= 3 then self:remove() return end self.vel = vec2(1, 0) end }").unwrap();
    let id = rig.sim.world.solids.add_box(IVec2::new(0, 0), UVec2::new(4, 4)).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, id, "selfrm", &[]);
    }
    assert!(rig.sim.time.bubble(1, BubbleShape::rect(Vec2::new(-100.0, -100.0), Vec2::new(100.0, 100.0)), 2.0));
    for _ in 0..10 {
        rig.tick();
    }
    assert!(rig.sim.world.solids.get(id).is_none(), "it removed itself");
    assert!(rig.errors().is_empty(), "no error from a call on the gone solid");
}

#[test]
fn a_crush_report_whose_actor_was_despawned_reaches_no_hook() {
    let mut rig = Rig::new();
    rig.scripts.load_source("press", "return { spawn = function(self) self.vel = vec2(0, 1) end, crush = function(self, actor, dir, against) local p = actor.pos; self.layer = 5 end }").unwrap();
    rig.scripts.load_source("victim", "return { crushed = function(self, solid) self.health += 1 end }").unwrap();
    let actor = rig.sim.actors.spawn(Actor { collides: true, ..Actor::at(Vec2::new(20.0, 32.0)) }).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach(&mut ctx, actor, "victim");
    }
    let top = rig.sim.world.solids.add_box(IVec2::new(14, 0), UVec2::new(12, 4)).unwrap();
    {
        let (scripts, mut ctx) = rig.split();
        scripts.attach_solid(&mut ctx, top, "press", &[]);
    }
    for _ in 0..60 {
        rig.tick();
        if !rig.sim.world.solids.crushes().is_empty() {
            break;
        }
    }
    assert!(!rig.sim.world.solids.crushes().is_empty(), "the actor was crushed");
    rig.errors();
    rig.sim.actors.despawn(actor);
    rig.tick();
    assert!(rig.errors().is_empty(), "the report of a gone actor is skipped");
    assert_eq!(rig.solid(top).layer, 0, "the solid's crush hook did not run for it");
}
