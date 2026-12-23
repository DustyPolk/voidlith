//! Actors that hear (SPEC.md section 15.4): `ctx.noise` and Lua's
//! `world.noise` make noises, the materials make their own, rain and thunder raise a noise
//! floor, and an actor with `hearing` above 0 is told of the loudest noise that reached it
//! in a tick, louder than its hearing and the floor, muffled by the solid ground between.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::actors::{Actors, Sensed};
use voidlith::sim::noise::DEFAULT_HEARING;
use voidlith::sim::weather::{Readings, WeatherEvent};

const W: u32 = 240;
const H: u32 = 100;
const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.max_actors = 256;
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg
}

/// A floor from row 80, and a wall 16 pixels thick from x 96 to 112, floor to ceiling.
fn build_room(world: &mut World) {
    let t = world.create_terrain(W, H, Vec2::ZERO, 10);
    t.generate_materials(|x, y| (y >= 80 || (96..112).contains(&x)).then_some((ROCK, Material::Rock)));
}

/// The room of `build_room` as a game. Strikes asked for are called down from `update`, so that they land as any would; keys
/// make noises, for the replay.
#[derive(Clone)]
struct Room {
    strike: Option<(u64, Vec2)>,
    pour: bool,
}

impl Room {
    fn init(ctx: &mut Ctx) -> Self {
        build_room(&mut ctx.world);
        Room { strike: None, pour: false }
    }
}

impl Game for Room {
    fn update(&mut self, ctx: &mut Ctx) {
        if let Some((tick, at)) = self.strike
            && tick == ctx.time.tick
        {
            ctx.weather.strike(at);
        }
        if self.pour && ctx.time.tick % 120 < 60 {
            ctx.world.terrain.as_mut().unwrap().paint_material(Vec2::new(40.5, 30.0), 2.5, SAND, Material::Sand);
        }
        if ctx.input.key_down(Key::N) {
            ctx.noise(Vec2::new(60.0 + (ctx.time.tick % 40) as f32, 70.0), 2.5);
        }
        if ctx.input.key_down(Key::M) {
            ctx.noise(Vec2::new(150.0, 60.0), 5.0);
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn room() -> HeadlessGame<Room> {
    HeadlessGame::new(&config(), 1, Room::init).unwrap()
}

/// A listener standing on the floor at `x`, 16 pixels tall: its ear is at (x, 72).
fn listener(x: f32, hearing: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, ignores_liquid: true, height: 16.0, hearing, ..Actor::at(Vec2::new(x, 80.0)) }
}

/// The room and the actors in it, with no engine: `step` runs what a tick of the engine
/// runs for actors in clear weather, in its order (`clear_sensed`, `sense`, `step`, `hear`).
struct Ears {
    world: World,
    actors: Actors,
    rng: Rng,
}

impl Ears {
    fn room() -> Ears {
        let mut world = World::new();
        build_room(&mut world);
        Ears { world, actors: Actors::new(256), rng: Rng::new(1) }
    }
    fn step(&mut self) {
        self.actors.clear_sensed();
        self.actors.sense(&self.world, 0.0, &mut self.rng);
        self.actors.step(&self.world, &[], 1000.0 / 60.0);
        self.actors.hear(&self.world, 0.0, std::iter::empty(), 60);
    }
    /// Makes a noise and runs the tick that hears it.
    fn noise(&mut self, pos: Vec2, loudness: f32) {
        assert!(self.actors.noises.make(pos, loudness));
        self.step();
    }
}

/// What `actor` heard at the end of the last tick, if anything.
fn heard(actors: &Actors, actor: ActorId) -> Option<(Vec2, f32)> {
    actors.sensed().iter().find_map(|e| match e.what {
        Sensed::Heard { pos, loudness } if e.actor == actor => Some((pos, loudness)),
        _ => None,
    })
}

/// Makes a noise and runs the tick that hears it.
fn noise(h: &mut HeadlessGame<Room>, pos: Vec2, loudness: f32) {
    assert!(h.engine.ctx().noise(pos, loudness));
    h.step();
}

#[test]
fn an_actor_behind_a_wall_hears_a_loud_noise_and_not_a_soft_one() {
    let mut h = Ears::room();
    h.step();
    let behind = h.actors.spawn(listener(130.0, DEFAULT_HEARING)).unwrap();
    let beside = h.actors.spawn(listener(80.0, DEFAULT_HEARING)).unwrap();
    let deaf = h.actors.spawn(listener(70.0, 0.0)).unwrap();
    // 64 pixels from the one behind the wall, 14 from the one beside it.
    let at = Vec2::new(66.0, 72.0);

    h.noise(at, 4.0);
    let (from, loud) = heard(&h.actors, behind).expect("the loud noise is heard through the wall");
    assert_eq!(from, at);
    // 4 less one unit for 64 pixels, then muffled by the 16 pixels of rock to 0.3.
    assert!((loud - 3.0 * 0.3).abs() < 0.02, "{loud}");
    let (_, near) = heard(&h.actors, beside).unwrap();
    assert!((near - (4.0 - 14.0 / 64.0)).abs() < 1e-3, "in the open, distance alone: {near}");
    assert!(heard(&h.actors, deaf).is_none(), "hearing 0 hears nothing");

    h.noise(at, 1.5);
    assert!(heard(&h.actors, behind).is_none(), "the soft one is lost in the wall");
    assert!(heard(&h.actors, beside).is_some(), "and heard where nothing is in the way");

    // Dug through where the line passes, the soft one is heard behind it too.
    h.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(104.0, 72.0), 10.0, |_| {});
    h.noise(at, 1.5);
    let (_, open) = heard(&h.actors, behind).expect("heard through the hole");
    assert!((open - 0.5).abs() < 1e-3, "{open}");

    // Of two noises in a tick an ear is told of the loudest that reaches it, once.
    h.actors.noises.make(Vec2::new(150.0, 72.0), 1.0);
    h.actors.noises.make(at, 1.5);
    h.step();
    assert_eq!(h.actors.sensed().iter().filter(|e| e.actor == behind).count(), 1);
    assert_eq!(heard(&h.actors, behind).unwrap().0, Vec2::new(150.0, 72.0));
    // The table is empty once heard, and a noise that is not a number above 0 is not made.
    assert!(h.actors.noises.waiting().is_empty());
    assert!(!h.actors.noises.make(at, 0.0) && !h.actors.noises.make(at, f32::NAN));
}

#[test]
fn thunder_drowns_a_noise_for_a_second() {
    let mut h = room();
    let ear = h.engine.actors.spawn(listener(80.0, DEFAULT_HEARING)).unwrap();
    // Clear weather held still, its focus at the listener; a strike 40 pixels off at tick 5,
    // whose thunder arrives 10 ticks later.
    h.engine.weather.set(Readings::default());
    h.engine.weather.set_focus(Vec2::new(80.0, 72.0));
    h.engine.game.strike = Some((5, Vec2::new(40.0, 0.0)));
    let at = Vec2::new(66.0, 72.0);
    let mut arrived = None;
    for _ in 0..140 {
        h.engine.ctx().noise(at, 1.5);
        h.step();
        let thunder = h.engine.weather.events().iter().any(|e| matches!(e, WeatherEvent::Thunder { .. }));
        if thunder {
            arrived = Some(h.engine.time.tick);
        }
        let since = arrived.map(|t| h.engine.time.tick - t);
        match since {
            // From the tick it arrives, for a second, the floor is above the noise.
            Some(s) if s < 60 => {
                assert!(heard(&h.engine.actors, ear).is_none(), "{s} ticks after the thunder");
                assert!(h.engine.actors.noises.floor() > 1.5, "{}", h.engine.actors.noises.floor());
            }
            _ => {
                assert!(heard(&h.engine.actors, ear).is_some(), "at tick {}, thunder at {arrived:?}", h.engine.time.tick);
                assert_eq!(h.engine.actors.noises.floor(), 0.0);
            }
        }
    }
    assert!(arrived.is_some(), "the thunder came");
    // Rain raises the floor a little: a footstep heard from 40 pixels (0.375) is heard in
    // clear weather and drowned in a downpour (0.5), and the noise above (1.28) is not.
    let step = Vec2::new(40.0, 72.0);
    noise(&mut h, step, 1.0);
    assert!(heard(&h.engine.actors, ear).is_some());
    h.engine.weather.set(Readings { cover: 1.0, rain: 1.0, ..Default::default() });
    noise(&mut h, step, 1.0);
    assert!(heard(&h.engine.actors, ear).is_none());
    assert_eq!(h.engine.actors.noises.floor(), 0.5);
    noise(&mut h, at, 1.5);
    assert!(heard(&h.engine.actors, ear).is_some());
}

#[test]
fn sand_poured_nearby_is_heard_and_a_pile_at_rest_is_not() {
    let mut h = room();
    let near = h.engine.actors.spawn(listener(56.0, DEFAULT_HEARING)).unwrap();
    let far = h.engine.actors.spawn(listener(200.0, DEFAULT_HEARING)).unwrap();
    h.engine.game.pour = true;
    let (mut ticks, mut loudest) = (0, 0.0f32);
    for _ in 0..120 {
        h.step();
        if let Some((from, loudness)) = heard(&h.engine.actors, near) {
            ticks += 1;
            loudest = loudest.max(loudness);
            assert!((from.x - 40.5).abs() < 24.0 && from.y > 50.0, "heard at {from:?}, the pile under the pour");
        }
        assert!(heard(&h.engine.actors, far).is_none(), "the far side of the wall hears nothing of it");
    }
    println!("the pour heard in {ticks} of 120 ticks, at most {loudest:.2}");
    assert!(ticks >= 30, "heard in only {ticks} ticks");
    // The pour stopped at tick 60; once the pile is at rest, nothing.
    h.engine.game.pour = false;
    for _ in 0..180 {
        h.step();
    }
    for _ in 0..30 {
        h.step();
        assert!(heard(&h.engine.actors, near).is_none(), "a pile at rest is silent");
    }
}

#[test]
fn a_session_with_noises_replays_exactly_and_a_rewind_hears_the_same() {
    let session = |h: &mut HeadlessGame<Room>, frames: std::ops::Range<u32>, hashes: &mut Vec<(u64, usize)>| {
        for frame in frames {
            h.engine.input.set_key(Key::N, frame % 7 < 3);
            h.engine.input.set_key(Key::M, frame % 50 == 25);
            h.step();
            hashes.push((h.engine.state_hash(), h.engine.actors.sensed().len()));
        }
    };
    let make = || {
        let mut h = room();
        h.engine.world.keep_edits(100_000);
        h.engine.game.pour = true;
        h.engine.weather.set(Readings { cover: 0.6, rain: 0.4, ..Default::default() });
        for i in 0..12 {
            h.engine.actors.spawn(listener(20.0 + i as f32 * 18.0, 0.1 + (i % 3) as f32 * 0.3)).unwrap();
        }
        h
    };
    let mut h = make();
    h.engine.record_input(512);
    let mut hashes = Vec::new();
    session(&mut h, 0..200, &mut hashes);
    let heard: usize = hashes.iter().map(|&(_, n)| n).sum();
    assert!(heard > 200, "the session heard little: {heard}");
    let log = h.engine.stop_recording().unwrap();

    let mut replay = make();
    replay.engine.play_input(log);
    for (frame, expected) in hashes.iter().enumerate() {
        replay.step();
        assert_eq!((replay.engine.state_hash(), replay.engine.actors.sensed().len()), *expected, "at frame {frame}");
    }

    // A noise made and not yet heard comes back with a rewind, and is heard again.
    let mut h = make();
    let mut first = Vec::new();
    session(&mut h, 0..40, &mut first);
    h.engine.ctx().noise(Vec2::new(30.0, 60.0), 3.0);
    let snap = h.engine.snapshot();
    let mut after = Vec::new();
    session(&mut h, 40..100, &mut after);
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.actors.noises.waiting().len(), 1);
    let mut again = Vec::new();
    session(&mut h, 40..100, &mut again);
    assert_eq!(after, again);
}

#[test]
fn hearing_64_noises_with_100_actors_is_cheap() {
    let (mut world, mut actors) = (World::new(), Actors::new(256));
    // A wider cave: 640 by 360, rock with pillars every 80 pixels and a floor.
    let t = world.create_terrain(640, 360, Vec2::ZERO, 10);
    t.generate_materials(|x, y| (y >= 340 || (x % 80 < 8 && y % 120 > 40)).then_some((ROCK, Material::Rock)));
    let mut rng = Rng::new(9);
    for _ in 0..100 {
        let at = Vec2::new(rng.range(10.0, 630.0), rng.range(30.0, 330.0));
        actors.spawn(Actor { hearing: rng.range(0.1, 0.5), gravity: 0.0, collides: false, ignores_liquid: true, height: 16.0, ..Actor::at(at) }).unwrap();
    }
    let noises: Vec<(Vec2, f32)> = (0..64).map(|_| (Vec2::new(rng.range(10.0, 630.0), rng.range(20.0, 320.0)), rng.range(1.0, 4.0))).collect();
    // What a tick hears: the events wait in the sensed queue, which fills and then drops the
    // rest, as it would if nothing delivered them; the hearing itself is the same.
    let hear = |actors: &mut Actors| {
        for &(at, loudness) in &noises {
            actors.noises.make(at, loudness);
        }
        actors.hear(&world, 0.0, std::iter::empty(), 60);
    };
    hear(&mut actors);
    let heard = actors.sensed().len();
    let batch = |actors: &mut Actors, n: u32| {
        let start = std::time::Instant::now();
        for _ in 0..n {
            hear(actors);
        }
        start.elapsed().as_secs_f64() * 1e6 / n as f64
    };
    batch(&mut actors, 20);
    let mut times: Vec<f64> = (0..5).map(|_| batch(&mut actors, 100)).collect();
    times.sort_by(f64::total_cmp);
    let each = times[2];
    println!("64 noises, 100 hearing actors: {each:.1} µs a tick (batches {times:.1?}, {heard} of 100 heard one)");
    assert!(heard > 10, "{heard} heard");
    if !cfg!(debug_assertions) {
        assert!(each < 500.0, "{each} µs a tick");
    }
}

/// A guard who hears: turns toward a noise and keeps what it heard.
#[cfg(feature = "lua")]
const GUARD: &str = "return {
    heard = function(self, x, y, loudness)
        self.vars.x = x
        self.vars.y = y
        self.vars.loudness = loudness
        self.vars.hearing = self.hearing
        self.flip = x < self.pos.x
    end,
}";

/// Makes a noise through Lua every tick it is told to.
#[cfg(feature = "lua")]
const BELL: &str = "return {
    update = function(self)
        assert(world.noise(self.pos - vec2(0, 8), 2))
        assert(world.noise(10, 70, 0.5))
    end,
}";

#[cfg(all(feature = "lua", feature = "debug-overlay"))]
#[test]
fn lua_makes_noises_and_hears_them() {
    use voidlith::engine::tuning::{VarValue, VarsView};
    let mut h = room();
    h.engine.hot_reload.enabled = false;
    h.engine.scripts.load_source("guard", GUARD).unwrap();
    h.engine.scripts.load_source("bell", BELL).unwrap();
    let guard = h.engine.ctx().spawn_scripted("guard", listener(80.0, 0.0)).unwrap();
    let bell = h.engine.ctx().spawn_scripted("bell", listener(60.0, 0.0)).unwrap();
    assert_eq!(h.engine.actors.get(guard).unwrap().hearing, DEFAULT_HEARING, "a heard hook gives it hearing");
    assert_eq!(h.engine.actors.get(bell).unwrap().hearing, 0.0);
    // The bell rings in this tick's scripts, is heard at its end, and the hook runs in the
    // next tick's scripts.
    h.step();
    h.step();
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let mut view = VarsView::default();
    h.engine.scripts.inspect(guard, &mut view);
    let number = |name| match view.get(name) {
        Some(VarValue::Number(n)) => n as f32,
        other => panic!("{name}: {other:?}"),
    };
    assert_eq!((number("x"), number("y")), (60.0, 72.0), "the louder of the two");
    assert!((number("loudness") - (2.0 - 20.0 / 64.0)).abs() < 1e-4, "{}", number("loudness"));
    assert_eq!(number("hearing"), DEFAULT_HEARING);
    assert!(h.engine.actors.get(guard).unwrap().flip, "it turned toward the noise");
}
