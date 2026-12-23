//! Time bubbles (SPEC.md sections 6, 11.1 and 15.4): circles and rectangles
//! of the world where time runs at another rate. An actor inside one takes a step, moving and
//! running its behaviour, for each whole unit its time count gathers; a particle scales its
//! step by the rate where it is.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::sim::actors::ActorTime;
use voidlith::sim::bubbles::BubbleShape;

fn config() -> Config {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (160, 90), guard: 8, max_sprites: 64, max_particles: 2048, ..Default::default() };
    cfg
}

/// Floats right at a pixel a tick, through nothing.
fn drifter(y: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, vel: Vec2::new(1.0, 0.0), ..Actor::at(Vec2::new(10.0, y)) }
}

/// Three drifters, in a band at rate 0.5, in one at rate 2 and in none.
#[derive(Clone)]
struct Lanes {
    slow: ActorId,
    fast: ActorId,
    free: ActorId,
}

impl Lanes {
    fn init(ctx: &mut Ctx) -> Self {
        assert!(ctx.time.bubble(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(1000.0, 20.0)), 0.5));
        assert!(ctx.time.bubble(2, BubbleShape::rect(Vec2::new(0.0, 30.0), Vec2::new(1000.0, 50.0)), 2.0));
        Lanes { slow: ctx.actors.spawn(drifter(14.0)).unwrap(), fast: ctx.actors.spawn(drifter(44.0)).unwrap(), free: ctx.actors.spawn(drifter(74.0)).unwrap() }
    }
}

impl Game for Lanes {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

fn x_of(h: &HeadlessGame<impl Game>, id: ActorId) -> f32 {
    h.engine.actors.get(id).unwrap().pos.x
}

#[test]
fn an_actor_in_a_slow_bubble_goes_half_as_far_and_in_a_fast_one_twice() {
    let mut h = HeadlessGame::new(&config(), 1, Lanes::init).unwrap();
    let start = h.engine.time.tick;
    for _ in 0..60 {
        h.step();
    }
    assert_eq!(h.engine.time.tick - start, 60);
    let g = h.engine.game.clone();
    assert_eq!((x_of(&h, g.free), x_of(&h, g.slow), x_of(&h, g.fast)), (70.0, 40.0, 130.0));
    let slow = h.engine.actors.get(g.slow).unwrap().time;
    assert_eq!((slow.rate, h.engine.actors.get(g.fast).unwrap().time.steps, h.engine.actors.get(g.free).unwrap().time), (0.5, 2, ActorTime::default()));
    assert_eq!(h.engine.time.rate_at(Vec2::new(5.0, 10.0)), 0.5);
}

#[test]
fn a_slow_actor_is_drawn_moving_smoothly_between_its_steps() {
    let mut h = HeadlessGame::new(&config(), 1, Lanes::init).unwrap();
    let id = h.engine.game.slow;
    // Where it is drawn at the start and end of each tick's frame interval: it never goes back,
    // and where one tick's interval ends the next begins.
    let drawn = |h: &HeadlessGame<Lanes>, alpha: f32| {
        let a = h.engine.actors.get(id).unwrap();
        a.prev.lerp(a.pos, a.time.blend(alpha)).x
    };
    let mut last_end = drawn(&h, 1.0);
    for _ in 0..20 {
        h.step();
        let (begin, mid, end) = (drawn(&h, 0.0), drawn(&h, 0.5), drawn(&h, 1.0));
        assert_eq!(begin, last_end, "continuous from one tick to the next");
        assert!(begin < mid && mid < end, "moving in every frame: {begin} {mid} {end}");
        assert_eq!(end - begin, 0.5, "half a pixel a tick");
        last_end = end;
    }
}

/// A scripted counter: `update` counts in `health` and moves a pixel; `run` counts in
/// `density` every ten steps.
const COUNTER: &str = "return {
    spawn = function(self) self.health = 0; self.density = 0 end,
    update = function(self)
        self.health += 1
        self.pos += vec2(1, 0)
    end,
    run = function(self)
        while true do
            self.density += 1
            wait(10)
        end
    end,
}";

#[derive(Clone)]
struct Scripted {
    ids: Vec<ActorId>,
}

impl Scripted {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("counter", COUNTER).unwrap();
        // A quarter-speed band, a frozen one, a double-speed one and open ground.
        assert!(ctx.time.bubble(1, BubbleShape::rect(Vec2::new(-1000.0, 0.0), Vec2::new(1000.0, 20.0)), 0.25));
        assert!(ctx.time.bubble(2, BubbleShape::circle(Vec2::new(0.0, 40.0), 10.0), 0.0));
        assert!(ctx.time.bubble(3, BubbleShape::rect(Vec2::new(-1000.0, 70.0), Vec2::new(1000.0, 90.0)), 2.0));
        let ids = [14.0, 44.0, 84.0, 124.0].iter().map(|&y| ctx.spawn_scripted("counter", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(0.0, y)) }).unwrap()).collect();
        Scripted { ids }
    }
}

impl Game for Scripted {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn behaviours_run_once_a_step_and_wait_counts_steps() {
    let mut h = HeadlessGame::new(&config(), 1, Scripted::init).unwrap();
    for _ in 0..80 {
        h.step();
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    let seen: Vec<(f32, f32, f32)> = h.engine.game.ids.iter().map(|&id| h.engine.actors.get(id).unwrap()).map(|a| (a.pos.x, a.health, a.density)).collect();
    // Quarter speed: 20 steps in 80 ticks, so 20 updates and a run at steps 1 and 11.
    assert_eq!(seen[0], (20.0, 20.0, 2.0), "quarter speed");
    // Frozen: no step at all, so its coroutine never started.
    assert_eq!(seen[1], (0.0, 0.0, 0.0), "frozen");
    assert_eq!(seen[2], (160.0, 160.0, 16.0), "double speed");
    assert_eq!(seen[3], (80.0, 80.0, 8.0), "open ground");
}

/// Particles: the same floating kind spawned in open air, into a slow bubble and into a
/// frozen one, and a falling one in the frozen bubble.
#[derive(Clone)]
struct Motes;

impl Motes {
    fn init(ctx: &mut Ctx) -> Self {
        let p = &mut ctx.gfx.particles;
        p.set_kind(1, ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() });
        p.set_kind(2, ParticleKind { gravity: 0.2, drag: 0.0, collide: false, fade_ticks: 0.0, ..Default::default() });
        // Everything right of x = 30 in the middle band runs at a quarter; the circle is frozen.
        assert!(ctx.sim.time.bubble(1, BubbleShape::rect(Vec2::new(30.0, 25.0), Vec2::new(200.0, 35.0)), 0.25));
        assert!(ctx.sim.time.bubble(2, BubbleShape::circle(Vec2::new(60.0, 60.0), 10.0), 0.0));
        let spawn = |p: &mut voidlith::gfx::particles::Particles, pos: Vec2, vel: Vec2, life: f32, kind: u8| {
            p.spawn(Spawn { pos, vel, rgb: [255, 255, 255], life, kind });
        };
        spawn(p, Vec2::new(10.0, 10.0), Vec2::new(1.0, 0.0), 100.0, 1);
        spawn(p, Vec2::new(10.0, 30.0), Vec2::new(1.0, 0.0), 100.0, 1);
        spawn(p, Vec2::new(60.0, 60.0), Vec2::new(1.0, 0.0), 30.0, 1);
        spawn(p, Vec2::new(62.0, 58.0), Vec2::new(0.0, 0.5), 30.0, 2);
        Motes
    }
}

impl Game for Motes {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

#[test]
fn a_particle_slows_inside_a_bubble_and_stands_still_in_a_frozen_one() {
    let mut h = HeadlessGame::new(&config(), 1, Motes::init).unwrap();
    for _ in 0..60 {
        h.step();
    }
    let mut ps = h.engine.renderer.read_particles();
    ps.sort_by(|a, b| a.slot.cmp(&b.slot));
    assert_eq!(ps.len(), 4, "{ps:?}");
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    // The init frame steps nothing; 60 ticks follow. In open air: 60 pixels and 60 ticks of life.
    let (open, slowed, frozen, falling) = (ps[0], ps[1], ps[2], ps[3]);
    assert!(near(open.pos.x, 70.0) && near(open.life, 40.0), "{open:?}");
    // Twenty ticks to reach the bubble at x = 30, then forty at a quarter: ten pixels and ten
    // ticks of life.
    assert!(near(slowed.pos.x, 40.0) && near(slowed.life, 70.0), "{slowed:?}");
    // Held: where it was spawned, with all its life, and alive long after the 30 ticks it
    // would have lived anywhere else.
    assert_eq!((frozen.pos, frozen.vel, frozen.life), (Vec2::new(60.0, 60.0), Vec2::new(1.0, 0.0), 30.0));
    assert_eq!((falling.pos, falling.vel, falling.life), (Vec2::new(62.0, 58.0), Vec2::new(0.0, 0.5), 30.0));
    // Popped, it goes on, and dies when its life runs out.
    assert!(h.engine.ctx().time.pop_bubble(2));
    for _ in 0..20 {
        h.step();
    }
    let ps = h.engine.renderer.read_particles();
    let frozen = ps.iter().find(|p| p.slot == frozen.slot).unwrap();
    assert!(near(frozen.pos.x, 80.0) && near(frozen.life, 10.0), "{frozen:?}");
    for _ in 0..12 {
        h.step();
    }
    assert!(h.engine.renderer.read_particles().iter().all(|p| p.slot != frozen.slot));
}

/// A falling actor in a frozen bubble and its flames: it neither falls nor burns down.
#[derive(Clone)]
struct Held {
    id: ActorId,
}

impl Held {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(160, 90, Vec2::ZERO, 10).generate(|_, y| (y >= 80).then_some([120, 90, 60, 255]));
        let id = ctx.actors.spawn(Actor { vel: Vec2::new(0.5, 0.0), ..Actor::at(Vec2::new(60.0, 40.0)) }).unwrap();
        assert!(ctx.time.bubble(7, BubbleShape::circle(Vec2::new(60.0, 36.0), 12.0), 0.0));
        Held { id }
    }
}

impl Game for Held {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
    }
}

#[test]
fn a_frozen_bubble_holds_an_actor_still() {
    let mut h = HeadlessGame::new(&config(), 1, Held::init).unwrap();
    for _ in 0..40 {
        h.step();
    }
    let a = *h.engine.actors.get(h.engine.game.id).unwrap();
    assert_eq!((a.pos, a.vel, a.time.steps), (Vec2::new(60.0, 40.0), Vec2::new(0.5, 0.0), 0));
    // Let go, it falls to the floor.
    h.engine.ctx().time.pop_bubble(7);
    for _ in 0..60 {
        h.step();
    }
    let a = *h.engine.actors.get(h.engine.game.id).unwrap();
    assert!(a.on_ground && a.pos.y == 80.0 && a.pos.x > 60.0, "{a:?}");
    assert_eq!(a.time, ActorTime::default());
}

#[test]
fn bubbles_are_in_snapshots_and_the_state_hash() {
    let mut h = HeadlessGame::new(&config(), 1, Lanes::init).unwrap();
    for _ in 0..7 {
        h.step();
    }
    let saved = h.engine.snapshot();
    let hash = h.engine.state_hash();
    let positions = |h: &HeadlessGame<Lanes>| [h.engine.game.slow, h.engine.game.fast, h.engine.game.free].map(|id| h.engine.actors.get(id).unwrap().pos);
    let mut later = Vec::new();
    for _ in 0..30 {
        h.step();
        later.push((positions(&h), h.engine.state_hash()));
    }
    // A bubble moved and another popped change the hash, and the restore puts both back.
    let mut ctx = h.engine.ctx();
    ctx.time.bubble(1, BubbleShape::circle(Vec2::ZERO, 3.0), 0.5);
    ctx.time.pop_bubble(2);
    h.engine.restore(&saved).unwrap();
    assert_eq!(h.engine.state_hash(), hash);
    assert_eq!(h.engine.time.bubbles().len(), 2);
    for (i, expected) in later.iter().enumerate() {
        h.step();
        assert_eq!((positions(&h), h.engine.state_hash()), *expected, "frame {i} after the restore");
    }
    // With no bubbles the hash is not what it was with them.
    let with = h.engine.state_hash();
    h.engine.ctx().time.pop_bubble(1);
    h.engine.ctx().time.pop_bubble(2);
    assert_ne!(h.engine.state_hash(), with);
}

/// Bubbles set and read from Lua.
const KEEPER: &str = "return {
    update = function(self)
        if time.tick() == 3 then
            assert(time.bubble(5, vec2(10, 10), 20, 0.5))
            assert(time.bubble_rect(6, vec2(100, 0), vec2(80, 20), 3))
        end
        if time.tick() == 4 then
            self.pos = vec2(time.rate_at(vec2(12, 8)), time.rate_at(vec2(90, 10)))
            self.health = time.rate_at(vec2(50, 50))
            self.density = (if time.pop_bubble(6) then 1 else 0) + (if time.pop_bubble(6) then 2 else 0)
        end
    end,
}";

#[derive(Clone)]
struct Keeper(ActorId);

impl Keeper {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.hot_reload.enabled = false;
        ctx.scripts.load_source("keeper", KEEPER).unwrap();
        Keeper(ctx.spawn_scripted("keeper", Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(200.0, 200.0)) }).unwrap())
    }
}

impl Game for Keeper {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn scripts_set_read_and_pop_bubbles() {
    let mut h = HeadlessGame::new(&config(), 1, Keeper::init).unwrap();
    for _ in 0..6 {
        h.step();
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    let a = h.engine.actors.get(h.engine.game.0).unwrap();
    // Inside the circle, where the two overlap, and outside both; popped once, not twice.
    assert_eq!((a.pos, a.health, a.density), (Vec2::new(0.5, 3.0), 1.0, 1.0));
    assert_eq!(h.engine.time.bubbles().iter().map(|b| b.id).collect::<Vec<_>>(), [5]);
}

/// The cost of the actors' clocks: 1,000 actors walking over a floor, with no bubbles and
/// with 16 that cover none of them, so that every actor tests all 16. Run in a release
/// build: `cargo test --release --test time_bubbles -- --ignored --nocapture`.
#[test]
#[ignore]
fn what_bubbles_cost() {
    #[derive(Clone)]
    struct Crowd;
    impl Crowd {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.world.create_terrain(1200, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
            for i in 0..1000 {
                ctx.actors.spawn(Actor { vel: Vec2::new(0.3, 0.0), ..Actor::at(Vec2::new(40.0 + i as f32, 39.0)) }).unwrap();
            }
            Crowd
        }
    }

    impl Game for Crowd {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let run = |bubbles: bool| {
        let mut cfg = config();
        cfg.max_actors = 1024;
        let mut h = HeadlessGame::new(&cfg, 1, Crowd::init).unwrap();
        if bubbles {
            for id in 0..16 {
                h.engine.ctx().time.bubble(id, BubbleShape::circle(Vec2::new(id as f32 * 70.0, -200.0), 30.0), 0.5);
            }
        }
        let mut best = f64::MAX;
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            for _ in 0..600 {
                h.engine.tick();
            }
            best = best.min(t0.elapsed().as_secs_f64() * 1e6 / 600.0);
        }
        best
    };
    for _ in 0..2 {
        println!("1,000 actors, no bubbles: {:.1} µs a tick; 16 bubbles: {:.1} µs a tick", run(false), run(true));
    }
}

/// Sparks streaming right through a quarter-speed rectangle and a frozen circle, and three
/// drifting slimes, whose animation runs on their own time too: one through the rectangle, one into the circle, one in
/// the open. Pictures under target/shots/64d.
#[derive(Clone)]
struct Stream {
    ids: Vec<ActorId>,
    seed: u32,
}

const SLOW: (Vec2, Vec2) = (Vec2::new(60.0, 8.0), Vec2::new(100.0, 44.0));
const STILL: (Vec2, f32) = (Vec2::new(122.0, 64.0), 14.0);

impl Stream {
    fn init(ctx: &mut Ctx) -> Self {
        let (gfx, assets) = (&mut *ctx.gfx, &mut *ctx.assets);
        let sheet = assets.load_sheet(gfx, "slime", "assets/slime.aseprite", Pivot::At(8, 12)).unwrap();
        let anim = ctx.assets.sheet(sheet).all();
        ctx.gfx.particles.set_kind(1, ParticleKind { gravity: 0.0, drag: 0.0, collide: false, fade_ticks: 20.0, emissive: 1.2, ..Default::default() });
        ctx.time.bubble(1, BubbleShape::rect(SLOW.0, SLOW.1), 0.25);
        ctx.time.bubble(2, BubbleShape::circle(STILL.0, STILL.1), 0.0);
        let slime = |y: f32| Actor { gravity: 0.0, collides: false, vel: Vec2::new(0.6, 0.0), sheet: Some(sheet), anim, ..Actor::at(Vec2::new(8.0, y)) };
        let ids = [30.0, 70.0, 86.0].iter().map(|&y| ctx.actors.spawn(slime(y)).unwrap()).collect();
        Stream { ids, seed: 7 }
    }
}

impl Game for Stream {
    fn update(&mut self, ctx: &mut Ctx) {
        for _ in 0..3 {
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let y = 12.0 + (self.seed >> 8) as f32 / 16_777_216.0 * 66.0;
            let rgb = if self.seed & 1 == 0 { [255, 190, 90] } else { [120, 220, 255] };
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(2.0, y), vel: Vec2::new(1.5, 0.0), rgb, life: 150.0, kind: 1 });
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(80.0, 45.0));
        // The bubbles' edges, a dot every few pixels.
        let edge = Color::rgb8(90, 110, 200);
        let mut dot = |p: Vec2| {
            f.sprite(Sprite::WHITE, p).tint(edge).unlit().layer(10);
        };
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            for p in [Vec2::new(SLOW.0.x + (SLOW.1.x - SLOW.0.x) * t, SLOW.0.y), Vec2::new(SLOW.0.x + (SLOW.1.x - SLOW.0.x) * t, SLOW.1.y)] {
                dot(p);
            }
            for p in [Vec2::new(SLOW.0.x, SLOW.0.y + (SLOW.1.y - SLOW.0.y) * t), Vec2::new(SLOW.1.x, SLOW.0.y + (SLOW.1.y - SLOW.0.y) * t)] {
                dot(p);
            }
        }
        for i in 0..40 {
            let a = i as f32 / 40.0 * std::f32::consts::TAU;
            dot(STILL.0 + Vec2::new(a.cos(), a.sin()) * STILL.1);
        }
        let _ = &self.ids;
    }
}

#[test]
fn pictures_of_sparks_and_actors_in_bubbles() {
    let mut cfg = config();
    cfg.gfx.max_sprites = 512;
    let mut h = HeadlessGame::new(&cfg, 4, Stream::init).unwrap();
    let dir = "target/shots/64d";
    std::fs::create_dir_all(dir).unwrap();
    for frame in 1..=200 {
        h.step();
        if frame % 50 == 0 {
            h.save_output(format!("{dir}/stream_{frame:03}.png")).unwrap();
        }
    }
    let x = |i: usize| h.engine.actors.get(h.engine.game.ids[i]).unwrap().pos.x;
    // The open one went 120 pixels; the one held in the circle stopped where its centre
    // crossed the edge, at x 108.1; the one in the box, which it reached at x 60 after 87
    // ticks, has gone on at a quarter of the speed since: 0.15 pixels a tick.
    assert!((x(2) - 128.0).abs() < 1e-3 && (108.1..108.8).contains(&x(1)) && (77.0..78.0).contains(&x(0)), "{} {} {}", x(0), x(1), x(2));
}
