//! Players (SPEC.md section 16.1): pads read apart through `Input::player`, in the input
//! frame that a log, an echo and a World Save carry, and the World Save version that came
//! with them (SPEC.md section 15.2).

use voidlith::headless::HeadlessGame;
use voidlith::input::{InputLog, PadAxis, PadButton};
use voidlith::prelude::*;
use voidlith::save::{SAVE_FORMAT_VERSION, WorldSave};

const STARTS: [Vec2; 2] = [Vec2::new(100.0, 39.0), Vec2::new(250.0, 39.0)];
const TICKS: u32 = 600;

#[derive(Clone)]
struct Dots {
    dots: [ActorId; 2],
    echo: Option<ActorId>,
}

impl Dots {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(400, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
        ctx.input.bind_axis("move", Key::A, Key::D);
        ctx.input.bind_pad_axis("move", PadAxis::LeftX);
        ctx.input.bind("jump", [Key::Space]);
        ctx.input.bind("jump", [PadButton::South]);
        ctx.input.keep_history(TICKS as usize);
        Dots { dots: STARTS.map(|at| ctx.actors.spawn(Actor::at(at)).unwrap()), echo: None }
    }
}

fn drive(a: &mut Actor, walk: f32, jump: bool) {
    a.vel.x = walk;
    if jump && a.on_ground {
        a.vel.y = -3.0;
    }
}

impl Game for Dots {
    fn update(&mut self, ctx: &mut Ctx) {
        for (n, &dot) in self.dots.iter().enumerate() {
            let player = ctx.input.player(n);
            let (walk, jump) = (player.value("move"), player.pressed("jump"));
            drive(ctx.sim.actors.get_mut(dot).unwrap(), walk, jump);
        }
        if let Some(echo) = self.echo
            && let Some(frame) = ctx.sim.actors.input(echo)
        {
            let (walk, jump) = ctx.input.with_frame(&frame, |input| (input.player(1).value("move"), input.player(1).pressed("jump")));
            drive(ctx.sim.actors.get_mut(echo).unwrap(), walk, jump);
        }
    }

    fn draw(&self, _: &mut Frame) {}
}

fn game() -> HeadlessGame<Dots> {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 1024, ..Default::default() };
    HeadlessGame::without_gpu(&cfg, 1, Dots::init).unwrap()
}

fn play(h: &mut HeadlessGame<Dots>, frame: u32) {
    let input = &mut h.engine.input;
    input.set_player_pad_axis(1, PadAxis::LeftX, if (100..400).contains(&frame) { -0.5 } else { 0.0 });
    input.set_player_pad_button(1, PadButton::South, frame % 61 == 30);
    input.set_player_pad_axis(0, PadAxis::LeftX, if frame < 200 { 0.5 } else { -0.25 });
    input.set_player_pad_button(0, PadButton::South, frame % 97 == 5);
    input.set_key(Key::D, (450..500).contains(&frame));
}

fn dot(h: &HeadlessGame<Dots>, id: ActorId) -> Vec2 {
    h.engine.actors.get(id).unwrap().pos
}

#[test]
fn two_players_replay_to_the_same_hash_at_every_tick() {
    let mut h = game();
    h.engine.record_input(1024);
    let mut hashes = Vec::new();
    for frame in 0..TICKS {
        play(&mut h, frame);
        h.step();
        hashes.push(h.engine.state_hash());
    }
    let [first, second] = h.engine.game.dots.map(|id| dot(&h, id));
    let walked = (200.0 * 0.5 - 350.0 * 0.25 + 50.0 * (1.0 - 0.25), -300.0 * 0.5);
    assert_eq!((first.x - STARTS[0].x, second.x - STARTS[1].x), walked);
    let log = h.engine.stop_recording().unwrap();
    assert_eq!(log.len(), TICKS as usize);
    let last = log.get(TICKS as u64 - 1).unwrap();
    assert!(last.seated(0) && last.seated(1) && !last.seated(2));

    let mut replay = game();
    replay.engine.input.set_player_pad_axis(1, PadAxis::LeftX, 1.0);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in hashes.iter().enumerate() {
        assert!(replay.engine.playing_input());
        replay.step();
        assert_eq!(replay.engine.state_hash(), *expected, "at frame {frame}");
    }
    assert_eq!(replay.engine.game.dots.map(|id| dot(&replay, id)), [first, second]);
}

#[test]
fn an_echo_replays_a_second_player() {
    const RECORDED: u32 = 120;
    let mut h = game();
    let mut walked = Vec::new();
    for frame in 0..RECORDED {
        play(&mut h, frame + 60);
        h.step();
        assert_ne!(h.engine.input.value("move"), h.engine.input.player(1).value("move"), "an echo that read the merged stick would not walk as player 1 did");
        walked.push(dot(&h, h.engine.game.dots[1]));
    }
    assert!(walked.iter().any(|at| at.y < STARTS[1].y) && walked[RECORDED as usize - 1].x < STARTS[1].x, "player 1 jumped and walked left");

    let echo = h.engine.actors.spawn(Actor::at(STARTS[1])).unwrap();
    let track = h.engine.input.track(0, RECORDED as u64);
    assert!(h.engine.actors.set_input(echo, track));
    h.engine.game.echo = Some(echo);
    h.engine.input.release_player(0);
    h.engine.input.set_player_pad_axis(1, PadAxis::LeftX, 1.0);
    let before = dot(&h, h.engine.game.dots[1]);
    for (tick, at) in walked.iter().enumerate() {
        h.step();
        assert_eq!(dot(&h, echo), *at, "the echo at its tick {tick}");
    }
    assert_eq!(dot(&h, h.engine.game.dots[1]).x, before.x + RECORDED as f32, "the live player 1 walked right all the while");
}

#[test]
fn a_world_save_keeps_the_seats_and_the_screen_mouse() {
    const SAVED: u64 = 40;
    let mut h = game();
    for frame in 0..SAVED as u32 {
        play(&mut h, frame);
        h.engine.input.set_mouse_screen(Vec2::new(frame as f32, 20.0));
        h.step();
    }
    let echo = h.engine.actors.spawn(Actor::at(STARTS[1])).unwrap();
    let track = h.engine.input.track(0, SAVED);
    assert!(h.engine.actors.set_input(echo, track));

    let save = h.engine.save_world_cpu().unwrap();
    assert_eq!((save.format_version, SAVE_FORMAT_VERSION), (7, 7));
    let read = WorldSave::from_bytes(&save.to_bytes().unwrap()).unwrap();
    let mut loaded = game();
    loaded.engine.load_world(&read).unwrap();

    let (kept, track) = (loaded.engine.input.track(0, SAVED), h.engine.input.track(0, SAVED));
    assert_eq!((kept.len(), &kept), (SAVED as usize, &track));
    let seats = |tick: u32| [0, 1, 2, 3].map(|n| kept.frame(tick).seated(n));
    assert_eq!((seats(4), seats(5), seats(39)), ([false; 4], [true, false, false, false], [true, true, false, false]));
    assert_eq!(kept.frame(39).mouse_screen(), Vec2::new(39.0, 20.0));
    assert_eq!((kept.frame(39).player_axis(0, PadAxis::LeftX), kept.frame(30).player_down(1, PadButton::South)), (0.5, true));
    assert_eq!(loaded.engine.actors.input(echo), h.engine.actors.input(echo));
    assert_eq!(loaded.engine.state_hash(), h.engine.state_hash());
}

#[test]
fn a_save_from_before_players_loads_with_no_one_seated() {
    const SAVED: u64 = 10;
    let mut h = game();
    h.engine.world.solids.add_box(IVec2::new(300, 30), UVec2::new(8, 4)).unwrap();
    for _ in 0..SAVED {
        h.engine.input.set_key(Key::D, true);
        h.step();
    }
    let mut save = h.engine.save_world_cpu().unwrap();
    save.format_version = 6;
    let mut loaded = game();
    loaded.engine.load_world(&save).unwrap();
    assert_eq!(loaded.engine.state_hash(), h.engine.state_hash());
    let kept = loaded.engine.input.track(0, SAVED);
    assert_eq!(kept.len(), SAVED as usize);
    assert!(kept.frames().iter().all(|f| f.key_down(Key::D) && (0..4).all(|n| !f.seated(n)) && f.mouse_screen() == Vec2::ZERO));
}
