//! Lua tweens (SPEC.md sections 10.1 and 14.3): they agree bit for bit with Rust's, and a
//! tween whose tick count lives in `self.vars` replays exactly after a rewind.
#![cfg(feature = "lua")]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::Rewind;
use voidlith::sim::bubbles::BubbleShape;
use voidlith::sim::tween::{Ease, tween};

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

fn floating(pos: Vec2) -> Actor {
    Actor { gravity: 0.0, collides: false, ..Actor::at(pos) }
}

fn no_errors(h: &mut HeadlessGame<Empty>) {
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
}

const EASES: [(&str, Ease); 9] = [
    ("ease.linear", Ease::Linear),
    ("ease.in_quad", Ease::InQuad),
    ("ease.out_quad", Ease::OutQuad),
    ("ease.in_out_quad", Ease::InOutQuad),
    ("ease.in_cubic", Ease::InCubic),
    ("ease.out_cubic", Ease::OutCubic),
    ("ease.in_out_cubic", Ease::InOutCubic),
    ("ease.out_back", Ease::OutBack),
    ("ease.steps(4)", Ease::Steps(4)),
];

fn tweener(ease: &str) -> String {
    format!(
        "local N = tween.new(-30, 170.5, 60, {ease})
        local P = tween.new(vec2(4, 40), vec2(-12.5, 7.25), 60, {ease})
        return {{
            spawn = function(self) self.vars.age = 0 end,
            update = function(self)
                local age = self.vars.age
                self.height = N:at(age)
                self.pos = P:at(age)
                self.vars.age = age + 1
            end,
        }}"
    )
}

#[test]
fn every_ease_matches_rust_bit_for_bit() {
    let mut h = game();
    let mut actors = Vec::new();
    for (i, (lua, _)) in EASES.iter().enumerate() {
        h.engine.scripts.load_source(&format!("ease{i}"), &tweener(lua)).unwrap();
        actors.push(h.engine.ctx().spawn_scripted(&format!("ease{i}"), floating(Vec2::ZERO)).unwrap());
    }
    let mut compared = 0;
    for age in 0..=60u32 {
        h.step();
        for (&id, &(lua, ease)) in actors.iter().zip(&EASES) {
            let a = h.engine.actors.get(id).unwrap();
            let number = tween(-30.0f32, 170.5, 60).ease(ease).at(age as f32);
            let point = tween(Vec2::new(4.0, 40.0), Vec2::new(-12.5, 7.25), 60).ease(ease).at(age as f32);
            assert_eq!(a.height.to_bits(), number.to_bits(), "{lua} number at {age}");
            assert_eq!((a.pos.x.to_bits(), a.pos.y.to_bits()), (point.x.to_bits(), point.y.to_bits()), "{lua} vector at {age}");
            compared += 1;
        }
    }
    assert_eq!(compared, 9 * 61);
    no_errors(&mut h);
}

#[test]
fn a_value_and_an_actor_position_match_rust_tick_for_tick() {
    let mut h = game();
    let src = "local P = tween.new(vec2(0, 20), vec2(200, 20), 60, ease.out_cubic)
        local V = tween.new(1, 0.25, 40, ease.in_out_quad)
        return {
            spawn = function(self) self.vars.age = 0 end,
            update = function(self)
                local age = self.vars.age
                self.pos = P:at(age)
                self.height = V:at(age)
                self.vars.age = age + 1
            end,
        }";
    h.engine.scripts.load_source("slide", src).unwrap();
    let id = h.engine.ctx().spawn_scripted("slide", floating(Vec2::ZERO)).unwrap();
    let path = tween(Vec2::new(0.0, 20.0), Vec2::new(200.0, 20.0), 60).ease(Ease::OutCubic);
    let value = tween(1.0f32, 0.25, 40).ease(Ease::InOutQuad);
    for age in 0..90u32 {
        h.step();
        let a = h.engine.actors.get(id).unwrap();
        assert_eq!(a.pos, path.at(age as f32), "position at {age}");
        assert_eq!(a.height.to_bits(), value.at(age as f32).to_bits(), "value at {age}");
    }
    assert_eq!(h.engine.actors.get(id).unwrap().pos.x, 200.0);
    no_errors(&mut h);
}

#[test]
fn ages_before_the_start_and_after_the_end_clamp_like_rust() {
    let mut h = game();
    let src = "local T = tween.new(10, 50, 20, ease.out_back)
        return {
            update = function(self)
                self.pos = vec2(T:at(-5), T:at(20))
                self.height = T:at(1e6)
                self.health = (if T:done(19) then 1 else 0) + (if T:done(20) then 2 else 0) + (if T:done(21) then 4 else 0)
            end,
        }";
    let other = "local Z = tween.new(7, 9, 0, ease.linear)
        local S = tween.new(0, 8, 8, ease.steps(0))
        return { update = function(self) self.pos = vec2(Z:at(0), S:at(4)) end }";
    h.engine.scripts.load_source("clamp", src).unwrap();
    h.engine.scripts.load_source("flat", other).unwrap();
    let (id, flat) = (h.engine.ctx().spawn_scripted("clamp", floating(Vec2::ZERO)).unwrap(), h.engine.ctx().spawn_scripted("flat", floating(Vec2::ZERO)).unwrap());
    h.step();
    let t = tween(10.0f32, 50.0, 20).ease(Ease::OutBack);
    let a = h.engine.actors.get(id).unwrap();
    assert_eq!((a.pos, a.height), (Vec2::new(t.at(-5.0), t.at(20.0)), t.at(1e6)));
    assert_eq!((a.pos.x, a.pos.y, a.height), (10.0, 50.0, 50.0), "from before the start, to from the end on");
    assert_eq!(a.health, 6.0, "done is false at 19 and true at 20 and 21, as Rust's done");
    let a = h.engine.actors.get(flat).unwrap();
    assert_eq!(a.pos, Vec2::new(9.0, tween(0.0f32, 8.0, 8).ease(Ease::Steps(0)).at(4.0)), "no ticks is the end, and Steps(0) is one step");
    no_errors(&mut h);
}

#[test]
fn a_tween_that_cannot_be_made_is_a_script_error() {
    for (what, expr) in [
        ("a number and a vector", "tween.new(1, vec2(1, 2), 10)"),
        ("a string", "tween.new('a', 'b', 10)"),
        ("a fraction of a tick", "tween.new(0, 1, 2.5)"),
        ("a negative length", "tween.new(0, 1, -1)"),
        ("an ease that does not exist", "tween.new(0, 1, 10, 8)"),
        ("an ease that is not a number", "tween.new(0, 1, 10, 'linear')"),
        ("too many steps", "tween.new(0, 1, 10, ease.steps(256))"),
        ("a name that is not an ease", "tween.new(0, 1, 10, ease.out_quart)"),
        ("an ease of false", "tween.new(0, 1, 10, false)"),
        ("more ticks than a tick count holds", "tween.new(0, 1, 5e9)"),
    ] {
        let mut h = game();
        h.engine.scripts.load_source("bad", &format!("return {{ spawn = function(self) local t = {expr} end }}")).unwrap();
        h.engine.ctx().spawn_scripted("bad", floating(Vec2::ZERO)).unwrap();
        h.step();
        let errors = h.engine.scripts.take_errors();
        assert_eq!(errors.len(), 1, "{what}: {errors:?}");
    }
}

#[test]
fn lua_tweens_match_rust_tick_for_tick_through_a_rewind() {
    let mut h = game();
    h.engine.scripts.load_file("tweener", "assets/scripts/tweener.luau").unwrap();
    let id = h.engine.ctx().spawn_scripted("tweener", floating(Vec2::new(10.0, 18.0))).unwrap();
    let slide = tween(0.0f32, 200.0, 60).ease(Ease::OutCubic);
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    for tick in 0..70u32 {
        h.engine.record(&mut ring);
        seen.push((h.engine.state_hash(), h.engine.actors.get(id).unwrap().pos));
        h.step();
        let x = h.engine.actors.get(id).unwrap().pos.x;
        assert_eq!(x.to_bits(), (10.0 + slide.at(tick as f32)).to_bits(), "Lua against Rust at tick {tick}");
    }
    let end = (h.engine.state_hash(), h.engine.actors.get(id).unwrap().pos);
    assert_eq!(end.1.x, 210.0, "the slide is over");
    no_errors(&mut h);

    // Back to tick 30, in the middle of the slide: the state of that tick.
    assert_eq!(h.engine.rewind(&mut ring, 30), Ok(30));
    assert_eq!((h.engine.state_hash(), h.engine.actors.get(id).unwrap().pos), seen[30]);
    for (tick, expected) in seen.iter().enumerate().skip(31) {
        h.step();
        assert_eq!((h.engine.state_hash(), h.engine.actors.get(id).unwrap().pos), *expected, "replayed tick {tick}");
    }
    h.step();
    assert_eq!((h.engine.state_hash(), h.engine.actors.get(id).unwrap().pos), end);
    no_errors(&mut h);
}

fn x_of(h: &HeadlessGame<Empty>, id: ActorId) -> f32 {
    h.engine.actors.get(id).unwrap().pos.x
}

#[test]
fn a_slide_spawned_late_starts_on_its_first_tick() {
    let mut h = game();
    h.engine.scripts.load_file("tweener", "assets/scripts/tweener.luau").unwrap();
    for _ in 0..40 {
        h.step();
    }
    let id = h.engine.ctx().spawn_scripted("tweener", floating(Vec2::new(10.0, 18.0))).unwrap();
    let slide = tween(0.0f32, 200.0, 60).ease(Ease::OutCubic);
    for age in 0..5u32 {
        h.step();
        assert_eq!(x_of(&h, id).to_bits(), (10.0 + slide.at(age as f32)).to_bits(), "age {age}");
    }
    no_errors(&mut h);
}

#[test]
fn a_held_world_and_a_time_bubble_hold_the_slide() {
    let mut h = game();
    h.engine.scripts.load_file("tweener", "assets/scripts/tweener.luau").unwrap();
    let id = h.engine.ctx().spawn_scripted("tweener", floating(Vec2::new(10.0, 18.0))).unwrap();
    let slide = tween(0.0f32, 200.0, 60).ease(Ease::OutCubic);
    for _ in 0..10 {
        h.step();
    }
    h.engine.ctx().time.pause_world(true);
    for _ in 0..30 {
        h.step();
    }
    assert_eq!(x_of(&h, id).to_bits(), (10.0 + slide.at(9.0)).to_bits(), "held");
    h.engine.ctx().time.pause_world(false);
    h.step();
    assert_eq!(x_of(&h, id).to_bits(), (10.0 + slide.at(10.0)).to_bits(), "the slide goes on from where the hold stopped it");

    let everywhere = BubbleShape::rect(Vec2::new(-1000.0, -1000.0), Vec2::new(1000.0, 1000.0));
    assert!(h.engine.ctx().time.bubble(1, everywhere, 0.0));
    for _ in 0..20 {
        h.step();
    }
    assert_eq!(x_of(&h, id).to_bits(), (10.0 + slide.at(10.0)).to_bits(), "still inside a rate 0 bubble");
    assert!(h.engine.ctx().time.pop_bubble(1));
    h.step();
    assert_eq!(x_of(&h, id).to_bits(), (10.0 + slide.at(11.0)).to_bits(), "and on from there");
    no_errors(&mut h);
}

#[test]
fn ease_names_are_the_indices_rust_gives_its_curves() {
    let mut h = game();
    for (i, (lua, ease)) in EASES.iter().enumerate() {
        h.engine.scripts.load_source(&format!("name{i}"), &format!("return {{ update = function(self) self.height = {lua} end }}")).unwrap();
        let id = h.engine.ctx().spawn_scripted(&format!("name{i}"), floating(Vec2::ZERO)).unwrap();
        h.step();
        assert_eq!(h.engine.actors.get(id).unwrap().height, ease.index() as f32, "{lua}");
    }
    no_errors(&mut h);
}
