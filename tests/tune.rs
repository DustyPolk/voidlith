//! The game's own tuned values (SPEC 18.4): `ctx.tune`, `frame.tune` and Lua's
//! `tune`, set in the tuning panel, and not in snapshots.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::engine::tuning::{MAX_TUNED, TuneValue};
#[cfg(feature = "debug-overlay")]
use voidlith::engine::tuning::WidgetRect;

fn config() -> Config {
    let mut cfg = Config::new("tune");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), max_particles: 1024, ..Default::default() };
    cfg
}

#[cfg(feature = "debug-overlay")]
fn mouse(h: &mut HeadlessGame<impl Game>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

#[cfg(feature = "debug-overlay")]
fn rect(h: &HeadlessGame<impl Game>, key: &str) -> WidgetRect {
    h.engine.tune_widget_rect(key).unwrap_or_else(|| panic!("the panel drew no {key}"))
}

#[cfg(feature = "debug-overlay")]
fn unfold(h: &mut HeadlessGame<impl Game>, group: &str) {
    let heading = rect(h, group).centre();
    mouse(h, heading, true);
    mouse(h, heading, false);
}

/// Jumps from y = 100 whenever it is back there, by the tuned `hero.jump`.
#[cfg(feature = "lua")]
const JUMPER: &str = "return {
    update = function(self)
        if self.pos.y >= 100 then
            self.pos = vec2(self.pos.x, 100)
            self.vel = vec2(0, -tune('hero.jump', 4, 0, 10))
        end
    end,
}";

#[cfg(feature = "lua")]
#[derive(Clone)]
struct Jumper {
    id: ActorId,
}

#[cfg(feature = "lua")]
impl Jumper {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("jumper", JUMPER).unwrap();
        let id = ctx.spawn_scripted("jumper", Actor { collides: false, ..Actor::at(Vec2::new(60.0, 100.0)) }).unwrap();
        Jumper { id }
    }
}

impl Game for Jumper {
    fn update(&mut self, ctx: &mut Ctx) {
        ctx.tune_bool("hero.glide", false);
        ctx.tune_color("hero.cape", Color::hex(0xc04040));
    }
    fn draw(&self, frame: &mut Frame) {
        frame.tune("lamp.radius", 48.0, 0.0..=128.0);
        frame.tune_color("lamp.color", Color::hex(0xffd080));
    }
}

#[cfg(feature = "lua")]
fn jumper() -> HeadlessGame<Jumper> {
    HeadlessGame::new(&config(), 4, Jumper::init).unwrap()
}

/// How high the actor gets above where it jumps from, over `ticks` ticks.
#[cfg(all(feature = "lua", feature = "debug-overlay"))]
fn peak(h: &mut HeadlessGame<Jumper>, ticks: u32) -> f32 {
    let mut top = 100.0f32;
    for _ in 0..ticks {
        h.step();
        top = top.min(h.engine.actors.get(h.engine.game.id).unwrap().pos.y);
    }
    100.0 - top
}

#[cfg(all(feature = "lua", feature = "debug-overlay"))]
#[test]
fn a_lua_actor_jumps_higher_when_the_panel_turns_its_jump_up() {
    let mut h = jumper();
    h.engine.set_tune_panel(true);
    let low = peak(&mut h, 80);
    assert_eq!(h.engine.tuning.get("hero.jump"), Some(TuneValue::Number(4.0)), "registered by its first call");
    unfold(&mut h, "hero.");
    unfold(&mut h, "lamp.");
    let (hero, lamp, light) = (rect(&h, "hero."), rect(&h, "lamp."), rect(&h, "light"));
    assert!(hero.min.y < lamp.min.y && lamp.min.y < light.min.y, "the game's groups first, in the order their names were registered");
    for key in ["hero.glide", "hero.cape", "hero.cape.g", "lamp.radius", "lamp.color"] {
        rect(&h, key);
    }
    let bar = rect(&h, "hero.jump");
    mouse(&mut h, bar.centre(), true);
    mouse(&mut h, bar.centre() + Vec2::new(bar.size.x * 0.4, 0.0), true);
    h.save_output("target/shots/63d/panel_game_groups.png").unwrap();
    mouse(&mut h, bar.centre() + Vec2::new(bar.size.x * 0.4, 0.0), false);
    let Some(TuneValue::Number(jump)) = h.engine.tuning.get("hero.jump") else { panic!("hero.jump is a number") };
    assert!((jump - 8.0).abs() < 1e-3, "four tenths of the bar for 0 to 10 is 4 more: {jump}");
    let high = peak(&mut h, 160);
    assert!(high > 3.0 * low, "twice the speed is about four times the height: {low} then {high}");
}

#[cfg(feature = "lua")]
#[test]
fn a_replay_after_a_change_runs_through_the_new_value() {
    let mut a = jumper();
    a.engine.enable_time_controls(600);
    for _ in 0..120 {
        a.step();
    }
    let pos = |h: &HeadlessGame<Jumper>| h.engine.actors.get(h.engine.game.id).unwrap().pos;
    let (end, old, old_pos) = (a.engine.time.tick, a.engine.state_hash(), pos(&a));
    let at = a.engine.scrub_by(-70).unwrap();
    a.engine.tuning.set("hero.jump", TuneValue::Number(8.0)).unwrap();
    a.engine.replay_recorded().unwrap();
    while a.engine.replaying() {
        a.step();
    }
    assert_eq!(a.engine.time.tick, end, "the replay ran to the end of the recording");
    let new = a.engine.state_hash();
    assert_ne!(new, old, "through the new value, which no snapshot undid");
    assert_ne!(pos(&a), old_pos, "so the actor is somewhere else");

    let mut b = jumper();
    while b.engine.time.tick < at {
        b.step();
    }
    b.engine.tuning.set("hero.jump", TuneValue::Number(8.0)).unwrap();
    while b.engine.time.tick < end {
        b.step();
    }
    assert_eq!(b.engine.state_hash(), new, "it ends where the new value leads from the old state");
}

#[derive(Clone)]
struct Still;

impl Still {
    fn init(_: &mut Ctx) -> Self {
        Still
    }
}

impl Game for Still {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

/// The colour `tests::draw_messages` writes in, as the debug layer puts it on screen.
#[cfg(feature = "debug-overlay")]
fn message_pixels(h: &HeadlessGame<impl Game>) -> usize {
    h.read_output().2.chunks(4).filter(|p| p[..3] == [255, 150, 120]).count()
}

#[test]
fn a_257th_name_is_refused_with_a_message_not_a_crash() {
    let mut h = HeadlessGame::new(&config(), 4, Still::init).unwrap();
    h.step();
    #[cfg(feature = "debug-overlay")]
    assert_eq!(message_pixels(&h), 0);
    let mut ctx = h.engine.ctx();
    for i in 0..MAX_TUNED {
        assert_eq!(ctx.tune(&format!("many.{i}"), i as f32, 0.0..=1000.0), i as f32);
    }
    assert!(ctx.tuning.errors().is_empty());
    assert_eq!(ctx.tune("one.too.many", 7.0, 0.0..=10.0), 7.0, "refused: its default");
    assert_eq!(ctx.tuning.errors().len(), 1, "with a message");
    assert_eq!(ctx.tune("one.too.many", 7.0, 0.0..=10.0), 7.0);
    assert_eq!(ctx.tuning.errors().len(), 1, "reported once, however often it is asked for");
    assert!(ctx.tuning.get("one.too.many").is_none());
    assert!(ctx.tuning.errors()[0].contains("one.too.many"), "{}", ctx.tuning.errors()[0]);
    #[cfg(feature = "lua")]
    {
        ctx.scripts.load_source("greedy", "return { update = function(self) self.height = tune('lua.too.many', 3, 0, 5) end }").unwrap();
        let id = ctx.spawn_scripted("greedy", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::ZERO) }).unwrap();
        for _ in 0..3 {
            h.step();
        }
        assert_eq!(h.engine.actors.get(id).unwrap().height, 3.0, "Lua gets its default too");
        assert_eq!(h.engine.tuning.errors().len(), 2, "{:?}", h.engine.tuning.errors());
    }
    h.step();
    #[cfg(feature = "debug-overlay")]
    {
        h.save_output("target/shots/63d/refused.png").unwrap();
        assert!(message_pixels(&h) > 100, "the message is on screen");
    }
}

/// A square whose colour and size are tuned in `draw`.
#[derive(Clone)]
struct Lamp;

impl Lamp {
    fn init(_: &mut Ctx) -> Self {
        Lamp
    }
}

impl Game for Lamp {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, frame: &mut Frame) {
        let colour = frame.tune_color("lamp.color", Color::hex(0xff0000));
        let size = frame.tune("lamp.size", 20.0, 1.0..=100.0);
        frame.sprite(Sprite::WHITE, Vec2::ZERO).scale(size, size).tint(colour);
    }
}

#[test]
fn frame_tune_in_draw_shows_a_change_while_paused() {
    let mut h = HeadlessGame::new(&config(), 1, Lamp::init).unwrap();
    h.engine.enable_time_controls(60);
    h.step();
    h.engine.pause();
    h.step();
    let count = |h: &HeadlessGame<Lamp>, rgb: [u8; 3]| h.read_output().2.chunks(4).filter(|p| p[..3] == rgb).count();
    assert_eq!(count(&h, [255, 0, 0]), 400, "a red square of 20 by 20");
    let tick = h.engine.time.tick;
    h.engine.tuning.set("lamp.color", TuneValue::Color(Color::hex(0x0000ff))).unwrap();
    h.engine.tuning.set("lamp.size", TuneValue::Number(10.0)).unwrap();
    h.step();
    assert_eq!(h.engine.time.tick, tick, "still paused");
    assert_eq!((count(&h, [255, 0, 0]), count(&h, [0, 0, 255])), (0, 100), "now a blue square of 10 by 10");
}
