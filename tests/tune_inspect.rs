//! The tuning panel's actor inspector (SPEC 18.4): a click in the world selects
//! the frontmost actor under it and is kept from the game; its fields and Lua vars are edited
//! as state.
#![cfg(all(feature = "debug-overlay", feature = "lua"))]

#[path = "../examples/showcase.rs"]
#[allow(dead_code)]
mod showcase;

#[path = "../examples/game.rs"]
#[allow(dead_code)]
mod game;

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::tuning::{VarValue, VarsView, WidgetRect};

/// Keeps its `speed` var in `health` every tick, so the game sees what Lua holds.
const WALKER: &str = "return {
    spawn = function(self)
        self.vars.speed = 1
        self.vars.armed = false
        self.vars.aim = vec2(1, 2)
    end,
    update = function(self)
        self.health = self.vars.speed
    end,
}";

const AT: Vec2 = Vec2::new(-60.0, 40.0);

#[derive(Clone, Default)]
struct Picked {
    /// On layer 2, then on layer 1, both standing at `AT`; and one spawned at tick 50.
    front: Option<ActorId>,
    back: Option<ActorId>,
    late: Option<ActorId>,
    presses: u32,
    ticks: u32,
}

fn still(layer: u8, at: Vec2) -> Actor {
    Actor { layer, gravity: 0.0, collides: false, half_width: 4.0, height: 8.0, ..Actor::at(at) }
}

impl Picked {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("walker", WALKER).unwrap();
        let front = ctx.spawn_scripted("walker", Actor { light_radius: 20.0, ..still(2, AT) });
        let back = ctx.spawn_scripted("walker", still(1, AT));
        Picked { front, back, ..Picked::default() }
    }
}

impl Game for Picked {
    fn update(&mut self, ctx: &mut Ctx) {
        self.presses += ctx.input.mouse_pressed(MouseButton::Left) as u32;
        self.ticks += 1;
        if self.ticks == 50 {
            self.late = ctx.actors.spawn(still(1, Vec2::new(-110.0, 40.0)));
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Picked> {
    let mut cfg = Config::new("tune inspect");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 4, Picked::init).unwrap();
    h.engine.set_tune_panel(true);
    h.step();
    h
}

/// Where the world point `at` is in the window, by the last frame's view.
fn window_of(h: &HeadlessGame<impl Game>, at: Vec2) -> Vec2 {
    let origin = h.engine.renderer.window_to_world(Vec2::ZERO);
    let per_pixel = h.engine.renderer.window_to_world(Vec2::ONE) - origin;
    (at - origin) / per_pixel
}

/// The middle of an actor's box, in the window.
fn on(h: &HeadlessGame<impl Game>, id: ActorId) -> Vec2 {
    window_of(h, h.engine.actors.get(id).unwrap().center())
}

fn rect(h: &HeadlessGame<impl Game>, key: &str) -> WidgetRect {
    h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the panel drew no {key}"))
}

fn mouse(h: &mut HeadlessGame<impl Game>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

fn click(h: &mut HeadlessGame<impl Game>, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

fn drag(h: &mut HeadlessGame<impl Game>, from: Vec2, to: Vec2) {
    mouse(h, from, true);
    mouse(h, to, true);
    mouse(h, to, false);
}

fn type_number(h: &mut HeadlessGame<impl Game>, key: &str, text: &str) {
    click(h, rect(h, key).centre());
    h.engine.input.type_text(text);
    h.step();
    h.engine.input.set_key(Key::Enter, true);
    h.step();
    h.engine.input.set_key(Key::Enter, false);
    h.step();
}

fn recorded_left(h: &HeadlessGame<Picked>) -> bool {
    let log = h.engine.input_log().unwrap();
    (log.start_tick()..log.end_tick()).any(|t| log.get(t).unwrap().mouse_down(MouseButton::Left))
}

fn vars(h: &HeadlessGame<impl Game>, id: ActorId) -> VarsView {
    let mut view = VarsView::default();
    h.engine.scripts.inspect(id, &mut view);
    view
}

#[test]
fn select_and_edit() {
    let mut h = game();
    h.engine.record_input(600);
    let (front, back) = (h.engine.game.front.unwrap(), h.engine.game.back.unwrap());
    let at = on(&h, back);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(front), "of two actors under the click, the one on the higher layer");
    assert_eq!(h.engine.game.presses, 0, "the game saw no click");
    assert!(!recorded_left(&h), "and none was recorded");

    let (lo, hi) = h.engine.actors.get(front).unwrap().bounds();
    let (lo, hi) = (window_of(&h, lo).round(), window_of(&h, hi).round());
    let (w, _, px) = h.read_output();
    let pixel = |p: Vec2| {
        let i = (p.y as usize * w as usize + p.x as usize) * 4;
        [px[i], px[i + 1], px[i + 2]]
    };
    let gold = [250, 214, 120];
    assert_eq!(pixel(lo - 1.0), gold, "a box just outside the actor's top left corner");
    assert_eq!(pixel(Vec2::new(hi.x, hi.y)), gold, "and its bottom right");
    assert_ne!(pixel((lo + hi) * 0.5), gold, "and not over it");

    let bar = rect(&h, "actor.light_radius");
    drag(&mut h, bar.centre(), bar.centre() + Vec2::new(40.0, 0.0));
    let radius = h.engine.actors.get(front).unwrap().light_radius;
    assert!((radius - (20.0 + 40.0 * 256.0 / bar.size.x)).abs() < 0.01, "40 pixels of a bar for 0 to 256 took the radius from 20 to {radius}");
    assert_eq!(h.engine.actors.get(back).unwrap().light_radius, 0.0, "the other actor is untouched");

    assert_eq!(vars(&h, front).behaviour(), "walker");
    assert_eq!(vars(&h, front).iter().map(|(name, _)| name).collect::<Vec<_>>(), ["speed", "armed", "aim"], "the vars in the order the behaviour named them");
    type_number(&mut h, "var.speed", "7.5");
    assert_eq!(vars(&h, front).get("speed"), Some(VarValue::Number(7.5)), "Lua holds the typed value");
    assert_eq!(vars(&h, back).get("speed"), Some(VarValue::Number(1.0)));
    h.step();
    assert_eq!(h.engine.actors.get(front).unwrap().health, 7.5, "and the behaviour reads it");
    let at = rect(&h, "var.armed").centre();
    click(&mut h, at);
    assert_eq!(vars(&h, front).get("armed"), Some(VarValue::Switch(true)));
    let aim = rect(&h, "var.aim.y");
    drag(&mut h, aim.centre(), aim.centre() + Vec2::new(-20.0, 0.0));
    assert!(matches!(vars(&h, front).get("aim"), Some(VarValue::Vector([x, y, 0.0])) if x == 1.0 && y < 2.0), "{:?}", vars(&h, front).get("aim"));
    assert_eq!((h.engine.game.presses, recorded_left(&h)), (0, false), "the game saw none of the panel's clicks");

    let at = window_of(&h, Vec2::new(20.0, -40.0));
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), None, "a click on empty world lets the selection go");
    assert_eq!(h.engine.game.presses, 1, "and is the game's");
    assert!(recorded_left(&h), "and is recorded");
}

#[test]
fn edit_drops_future() {
    let mut h = game();
    h.engine.enable_time_controls(300);
    let front = h.engine.game.front.unwrap();
    for _ in 0..120 {
        h.step();
    }
    let present = h.engine.time.tick;
    assert_eq!(h.engine.scrub_to(60), Ok(60));
    h.step();
    let at = on(&h, front);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(front));
    assert_eq!(h.engine.history_range().map(|r| r.1), Some(present), "selecting is not an edit: the future is kept");
    type_number(&mut h, "actor.pos.y", "60");
    let a = *h.engine.actors.get(front).unwrap();
    assert_eq!((a.pos.y, a.prev.y), (60.0, 60.0), "moved with nothing to blend from");
    assert_eq!(h.engine.time.tick, 60);
    assert_eq!(h.engine.history_range().map(|r| r.1), Some(60), "the history ends at the edit");
    assert!(h.engine.replay_recorded().is_err(), "the recorded future is gone");
    h.engine.resume();
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.time.tick, 70);
    assert_eq!(h.engine.actors.get(front).unwrap().pos.y, 60.0, "the game went on from the edited state");
}

#[test]
fn move_while_paused() {
    let mut h = game();
    h.engine.enable_time_controls(300);
    let front = h.engine.game.front.unwrap();
    for _ in 0..120 {
        h.step();
    }
    let present = h.engine.time.tick;
    h.engine.scrub_to(60).unwrap();
    h.step();
    let (before, at) = (*h.engine.actors.get(front).unwrap(), on(&h, front));
    mouse(&mut h, at, true);
    mouse(&mut h, at + Vec2::new(16.0, 0.0), true);
    mouse(&mut h, at + Vec2::new(32.0, 0.0), true);
    let moving = *h.engine.actors.get(front).unwrap();
    assert_eq!(moving.pos - before.pos, Vec2::new(8.0, 0.0), "32 window pixels at 4 to a world pixel");
    assert_eq!(h.engine.history_range().map(|r| r.1), Some(present), "nothing is committed while the button is held");
    mouse(&mut h, at + Vec2::new(32.0, 0.0), false);
    let moved = *h.engine.actors.get(front).unwrap();
    assert_eq!((moved.pos - before.pos, moved.prev - before.prev), (Vec2::new(8.0, 0.0), Vec2::new(8.0, 0.0)), "pos and prev moved together");
    assert_eq!(h.engine.history_range().map(|r| r.1), Some(60), "committed when let go");
    assert_eq!(h.engine.game.presses, 0, "the game saw none of it");
    h.engine.scrub_to(0).unwrap();
    h.engine.scrub_to(60).unwrap();
    assert_eq!(h.engine.actors.get(front).unwrap().pos, moved.pos, "the history holds the moved actor");
}

#[test]
fn a_click_on_an_actor_while_running_selects_without_moving_it() {
    let mut h = game();
    h.engine.enable_time_controls(300);
    let front = h.engine.game.front.unwrap();
    let (pos, at) = (h.engine.actors.get(front).unwrap().pos, on(&h, front));
    drag(&mut h, at, at + Vec2::new(40.0, 0.0));
    assert_eq!(h.engine.tune_selection(), Some(front));
    assert_eq!(h.engine.actors.get(front).unwrap().pos, pos, "only a paused game's actors are moved");
}

/// A click on empty world while paused is the game's and waits for the next tick; it does not
/// keep the next click, on an actor, from the panel. The panel's click takes the waiting one
/// with it: a button's press is one latch.
#[test]
fn a_paused_click_on_empty_world_then_on_an_actor_selects_it() {
    let mut h = game();
    h.engine.enable_time_controls(300);
    h.step();
    h.engine.pause();
    let empty = window_of(&h, Vec2::new(20.0, -40.0));
    click(&mut h, empty);
    let front = h.engine.game.front.unwrap();
    let at = on(&h, front);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(front));
    h.engine.step_tick();
    h.step();
    assert_eq!(h.engine.game.presses, 0, "the next tick has neither click");
    assert!(!recorded_left(&h), "and records neither");
}

#[test]
fn selection_clears_when_a_scrub_removes_the_actor() {
    let mut h = game();
    h.engine.enable_time_controls(300);
    for _ in 0..100 {
        h.step();
    }
    let late = h.engine.game.late.unwrap();
    let at = on(&h, late);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(late));
    assert!(h.engine.tune_widget_rect("actor.pos.x").is_some(), "the inspector shows it");
    assert!(vars(&h, late).iter().next().is_none() && vars(&h, late).behaviour().is_empty(), "an actor with no behaviour has no Lua side");
    h.engine.scrub_to(20).unwrap();
    h.step();
    assert_eq!(h.engine.tune_selection(), None, "spawned at tick 50, it is gone at 20");
    assert!(h.engine.tune_widget_rect("actor.pos.x").is_none(), "and so is its section");
}

#[test]
fn pictures_over_the_showcase() {
    let dir = "target/shots/63e";
    std::fs::create_dir_all(dir).unwrap();
    let mut h = showcase::headless_at(showcase::BURN).unwrap();
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..40 {
        h.step();
    }
    let slime = h.engine.game.burning.slimes[1].expect("the burning exhibit's slimes");
    h.engine.enable_time_controls(300);
    h.engine.set_tune_panel(true);
    h.step();
    h.engine.pause();
    let at = on(&h, slime);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(slime));
    h.engine.input.mouse_window = Vec2::new(300.0, 300.0);
    h.step();
    h.save_output(format!("{dir}/showcase_selected.png")).unwrap();
    let at = rect(&h, "actor.fire").centre();
    click(&mut h, at);
    h.save_output(format!("{dir}/showcase_fire.png")).unwrap();
}

/// The showcase's scripted actors, the time exhibit's hoppers, stand where the panel covers
/// them, so the inspector's Lua vars are pictured in the reference game.
#[test]
fn picture_of_lua_vars_in_the_reference_game() {
    let dir = "target/shots/63e";
    std::fs::create_dir_all(dir).unwrap();
    let mut h = game::headless().unwrap();
    game::start(&mut h).unwrap();
    for _ in 0..30 {
        h.step();
    }
    h.engine.enable_time_controls(300);
    h.engine.set_tune_panel(true);
    h.step();
    let in_view = |h: &HeadlessGame<game::Cave>, id: ActorId| {
        let at = on(h, id);
        at.x > 40.0 && at.x < 860.0 && at.y > 40.0 && at.y < 680.0
    };
    let scripted = h.engine.actors.iter().map(|(id, _)| id).filter(|&id| in_view(&h, id) && vars(&h, id).iter().count() > 1).collect::<Vec<_>>();
    let id = *scripted.iter().find(|&&id| vars(&h, id).behaviour() == "slime").or(scripted.first()).expect("a scripted actor with vars in view");
    h.engine.pause();
    let at = on(&h, id);
    click(&mut h, at);
    assert_eq!(h.engine.tune_selection(), Some(id));
    h.engine.input.mouse_window = Vec2::new(300.0, 300.0);
    h.step();
    h.save_output(format!("{dir}/lantern_deep_vars.png")).unwrap();
    let before = h.engine.actors.get(id).unwrap().pos;
    mouse(&mut h, at, true);
    mouse(&mut h, at + Vec2::new(-120.0, -80.0), true);
    h.save_output(format!("{dir}/lantern_deep_moving.png")).unwrap();
    assert_eq!(h.engine.actors.get(id).unwrap().pos - before, Vec2::new(-30.0, -20.0), "the box and the picture show where it is now");
    mouse(&mut h, at + Vec2::new(-120.0, -80.0), false);
}
