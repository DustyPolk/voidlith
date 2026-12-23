use voidlith::headless::{HeadlessGame, skip_without_gpu};
use voidlith::prelude::*;

const COIN: Vec2 = Vec2::new(40.0, 18.0);

#[derive(Clone)]
struct Collector {
    player: Vec2,
    coin_left: bool,
    score: u32,
    clicked: Option<Vec2>,
    walker: ActorId,
}

impl Collector {
    fn boot(ctx: &mut Ctx) -> Self {
        let walker = ctx.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(4.0, 4.0)) }).unwrap();
        Collector { player: Vec2::new(10.0, 18.0), coin_left: true, score: 0, clicked: None, walker }
    }

    fn config() -> Config {
        let mut cfg = Config::new("collector");
        cfg.gfx = GfxConfig::headless_test((64, 36));
        cfg
    }
}

impl Game for Collector {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_down(Key::D) {
            self.player.x += 2.0;
        }
        if self.coin_left && self.player.distance(COIN) < 4.0 {
            self.coin_left = false;
            self.score += 1;
        }
        if ctx.input.mouse_pressed(MouseButton::Left) {
            self.clicked = Some(ctx.input.mouse_world);
        }
        let drift = Vec2::new(ctx.rng.range(-1.0, 1.0), ctx.rng.range(-1.0, 1.0));
        if let Some(walker) = ctx.actors.get_mut(self.walker) {
            walker.vel = drift;
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(self.player.x, 18.0));
        frame.sprite(Sprite::WHITE, self.player).scale(4.0, 4.0);
        if self.coin_left {
            frame.sprite(Sprite::WHITE, COIN).scale(2.0, 2.0).tint(Color::rgb8(242, 199, 64));
        }
    }
}

fn collector() -> HeadlessGame<Collector> {
    HeadlessGame::without_gpu(&Collector::config(), 2, Collector::boot).unwrap()
}

fn walk_then_click(h: &mut HeadlessGame<Collector>, hashes: &mut Vec<u64>) {
    h.hold_key(Key::D, 20);
    hashes.push(h.engine.state_hash());
    h.click_mouse(Vec2::new(64.0, 36.0), MouseButton::Left);
    hashes.push(h.engine.state_hash());
}

#[test]
fn a_game_is_played_with_no_gpu() {
    let mut h = collector();
    assert!(h.engine.renderer.gpu.is_noop());
    assert_eq!(h.engine.game.score, 0);

    assert!(h.step_until(5, |e| e.time.tick == 5));
    assert_eq!(h.engine.game.player.x, 10.0, "nothing is held yet");

    h.hold_key(Key::D, 20);
    assert_eq!(h.engine.game.player.x, 50.0);
    assert_eq!(h.engine.game.score, 1, "the walk passes over the coin");
    assert!(!h.engine.game.coin_left);

    assert_eq!(h.engine.renderer.last_camera(), Vec2::new(50.0, 18.0), "`draw` ran and set the camera");
    h.engine.assert_no_errors().unwrap();
}

#[test]
fn a_click_reaches_the_world_through_the_view_draw_set() {
    let mut h = collector();
    h.step();
    h.click_mouse(Vec2::new(64.0, 36.0), MouseButton::Left);
    assert_eq!(h.engine.game.clicked, Some(Vec2::new(10.0, 18.0)), "the middle of the window is where the camera looks");
}

#[test]
fn two_runs_with_no_gpu_agree_at_every_step() {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    walk_then_click(&mut collector(), &mut a);
    walk_then_click(&mut collector(), &mut b);
    assert_eq!(a, b);
}

#[test]
#[should_panic(expected = "draws nothing")]
fn reading_the_picture_with_no_gpu_panics() {
    let mut h = collector();
    h.step();
    h.read_output();
}

#[cfg(feature = "save")]
#[test]
fn a_world_save_is_taken_and_loaded_with_no_gpu() {
    let mut h = collector();
    h.step_ticks(10);
    let (hash, at) = (h.engine.state_hash(), h.engine.actors.get(h.engine.game.walker).unwrap().pos);
    let save = h.engine.save_world().unwrap();

    h.step_ticks(10);
    assert_ne!(h.engine.state_hash(), hash);
    h.engine.load_world(&save).unwrap();
    assert_eq!(h.engine.state_hash(), hash);
    assert_eq!(h.engine.actors.get(h.engine.game.walker).unwrap().pos, at);
}

#[test]
fn the_game_comes_out_the_same_as_on_a_gpu() {
    if skip_without_gpu() {
        return;
    }
    let (mut with, mut without) = (Vec::new(), Vec::new());
    walk_then_click(&mut HeadlessGame::new(&Collector::config(), 2, Collector::boot).unwrap(), &mut with);
    walk_then_click(&mut collector(), &mut without);
    assert_eq!(with, without);
}

#[cfg(feature = "lua")]
#[path = "../examples/game.rs"]
#[allow(dead_code)]
mod game;

#[cfg(feature = "lua")]
#[test]
fn the_reference_game_comes_out_the_same_as_on_a_gpu() {
    if skip_without_gpu() {
        return;
    }
    let cfg = game::game_config().rewind_ticks(game::REWIND_TICKS);
    let mut with = game::headless().unwrap();
    let mut without = HeadlessGame::without_gpu(&cfg, 4, |ctx| game::Cave::new(ctx, None)).unwrap();
    let (mut bot_with, mut bot_without) = (game::Bot::default(), game::Bot::default());
    for frame in 0..900 {
        assert_eq!(bot_with.drive(&mut with).unwrap(), bot_without.drive(&mut without).unwrap(), "the hero's place at frame {frame}");
        with.step();
        without.step();
        assert_eq!(game::state_hash(&with), game::state_hash(&without), "the state after frame {frame}");
    }
    assert!(without.engine.game.last_error.is_empty(), "{}", without.engine.game.last_error);
    assert!(bot_without.digs > 0, "the run got as far as the rubble");
}
