//! Moving Solids as simulation state (SPEC.md sections 15.2 and 15.3): a game with platforms,
//! a press, a pusher and pixel shapes that come and go is recorded, rewound and replayed.

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::save::{SaveKind, SolidSave, SolidShapeSave, SolidSlotSave, SolidsSave, WorldSave, from_json, to_json};
use voidlith::input::InputLog;
use voidlith::sim::{Rewind, StateHash};
use voidlith::sim::bubbles::BubbleShape;
use voidlith::world::solids::{Crush, SolidPixel};
use voidlith::save::io::{decode_container, encode_container};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The `World::keep_edits` number the next game uses. Each test sets it, and `PIXELS`, through
/// `game` before the game is made.
static KEEP_EDITS: AtomicUsize = AtomicUsize::new(0);
/// Whether the next game makes pixel shapes.
static PIXELS: AtomicBool = AtomicBool::new(true);
static TURN: Mutex<()> = Mutex::new(());

const FLOOR: f32 = 60.0;

/// A yard on a floor. A platform goes back and forth with an actor on it. A press comes down
/// on an actor and pins it, and a ram pushes another along the floor. A sprite-backed solid
/// moves inside a half-rate time bubble. Every 20 ticks a pixel shape is made where the random
/// generator says and the oldest of four is removed. A hero walks and jumps on input.
#[derive(Clone)]
struct Yard {
    rider: ActorId,
    pushee: ActorId,
    hero: ActorId,
    platform: SolidId,
    press: SolidId,
    ram: SolidId,
    sprite: SolidId,
    shapes: VecDeque<SolidId>,
    pixel_shapes: bool,
    rider_x: f32,
    pushee_x: f32,
    /// Ticks the rider moved while standing still.
    carried: u32,
    /// Ticks the pushee moved while standing still.
    pushed: u32,
    /// Crushes read in `update`, in all.
    crushes: u32,
    added: u32,
    removed: u32,
}

fn pixels(w: u32, h: u32, shade: u8) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let corner = (x == 0 || x == w - 1) && (y == 0 || y == h - 1);
            [shade, 220 - shade / 2, 90, if corner { 0 } else { 255 }]
        })
        .collect()
}

impl Yard {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.input.bind("left", [Key::A]);
        ctx.input.bind("right", [Key::D]);
        ctx.input.bind("jump", [Key::Space]);
        ctx.world.create_terrain(256, 72, Vec2::ZERO, 10).generate(|_, y| (y >= FLOOR as u32).then_some([120, 90, 60, 255]));
        ctx.world.keep_edits(KEEP_EDITS.load(Ordering::Relaxed));
        ctx.time.bubble(1, BubbleShape::rect(Vec2::new(50.0, 10.0), Vec2::new(84.0, 34.0)), 0.5);

        let solids = &mut ctx.world.solids;
        let platform = solids.add_box(IVec2::new(10, 40), UVec2::new(24, 3)).unwrap();
        solids.set_color(platform, [200, 60, 60]);
        solids.set_layer(platform, 7);
        let press = solids.add_box(IVec2::new(80, 20), UVec2::new(16, 4)).unwrap();
        solids.set_color(press, [60, 60, 200]);
        let ram = solids.add_box(IVec2::new(0, 50), UVec2::new(6, 10)).unwrap();
        let pixel_shapes = PIXELS.load(Ordering::Relaxed);
        let sprite = if pixel_shapes {
            solids.add_pixels(IVec2::new(60, 20), 8, 6, &pixels(8, 6, 120)).unwrap()
        } else {
            solids.add_box(IVec2::new(60, 20), UVec2::new(8, 6)).unwrap()
        };
        solids.set_layer(sprite, 5);

        let spawn = |ctx: &mut Ctx, x: f32, y: f32| ctx.actors.spawn(Actor::at(Vec2::new(x, y))).unwrap();
        let (rider, pushee, hero) = (spawn(ctx, 22.0, 40.0), spawn(ctx, 10.0, FLOOR), spawn(ctx, 100.0, FLOOR));
        spawn(ctx, 88.0, FLOOR);
        Yard {
            rider,
            pushee,
            hero,
            platform,
            press,
            ram,
            sprite,
            shapes: VecDeque::new(),
            pixel_shapes,
            rider_x: 22.0,
            pushee_x: 10.0,
            carried: 0,
            pushed: 0,
            crushes: 0,
            added: 0,
            removed: 0,
        }
    }
}

impl Game for Yard {

    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        self.crushes += ctx.world.solids.crushes().len() as u32;

        let walk = ctx.input.down("right") as i32 as f32 - ctx.input.down("left") as i32 as f32;
        let jump = ctx.input.pressed("jump");
        if let Some(hero) = ctx.actors.get_mut(self.hero)
            && hero.on_ground
        {
            hero.vel.x = walk * 0.5;
            if jump {
                hero.vel.y = -2.5;
            }
        }
        if let Some(rider) = ctx.actors.get(self.rider) {
            self.carried += (rider.on_ground && rider.vel.x == 0.0 && rider.pos.x != self.rider_x) as u32;
            self.rider_x = rider.pos.x;
        }
        if tick % 200 == 0
            && let Some(pushee) = ctx.actors.get_mut(self.pushee)
        {
            pushee.pos.x = 10.0;
            pushee.prev.x = 10.0;
        }
        if let Some(pushee) = ctx.actors.get(self.pushee) {
            self.pushed += (pushee.on_ground && pushee.vel.x == 0.0 && pushee.pos.x != self.pushee_x) as u32;
            self.pushee_x = pushee.pos.x;
        }

        let solids = &mut ctx.world.solids;
        solids.set_velocity(self.platform, Vec2::new(if (tick / 40) % 2 == 0 { 0.5 } else { -0.5 }, 0.0));
        let phase = tick % 100;
        solids.set_velocity(
            self.press,
            Vec2::new(
                0.0,
                if phase < 40 {
                    1.0
                } else if phase < 80 {
                    -0.7
                } else {
                    0.0
                },
            ),
        );
        solids.set_velocity(self.ram, Vec2::new(if tick % 200 < 100 { 0.5 } else { -0.5 }, 0.0));
        let out = (tick / 80) % 2 == 0;
        solids.set_velocity(self.sprite, if out { Vec2::new(0.4, 0.3) } else { Vec2::new(-0.4, -0.3) });

        if self.pixel_shapes && tick % 20 == 5 {
            let (x, y, w, h) = (ctx.rng.below(100) as i32, ctx.rng.below(10) as i32, 4 + ctx.rng.below(5), 3 + ctx.rng.below(3));
            let shade = ctx.rng.below(200) as u8;
            let solids = &mut ctx.world.solids;
            if let Ok(id) = solids.add_pixels(IVec2::new(x, y), w, h, &pixels(w, h, shade)) {
                solids.set_velocity(id, Vec2::new(0.1, 0.0));
                self.shapes.push_back(id);
                self.added += 1;
            }
            if self.shapes.len() > 3 {
                let old = self.shapes.pop_front().unwrap();
                assert!(solids.remove(old));
                self.removed += 1;
            }
        }
        if ctx.input.key_pressed(Key::B) {
            ctx.time.set_rewind_speed(2);
            ctx.time.rewinding(true);
        }
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if !ctx.input.key_down(Key::B) {
            ctx.time.rewinding(false);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let kept = YardState {
            actors: [self.rider, self.pushee, self.hero].map(ActorId::to_number),
            solids: [self.platform, self.press, self.ram, self.sprite].map(SolidId::to_number),
            shapes: self.shapes.iter().map(|id| id.to_number()).collect(),
            pixel_shapes: self.pixel_shapes,
            rider_x: self.rider_x,
            pushee_x: self.pushee_x,
            counts: [self.carried, self.pushed, self.crushes, self.added, self.removed],
        };
        Ok(Some(to_json(&kept)?))
    }

    fn load_state(&mut self, _: &str, bytes: &[u8]) -> Result<(), String> {
        let kept: YardState = from_json(bytes)?;
        [self.rider, self.pushee, self.hero] = kept.actors.map(ActorId::from_number);
        [self.platform, self.press, self.ram, self.sprite] = kept.solids.map(SolidId::from_number);
        self.shapes = kept.shapes.into_iter().map(SolidId::from_number).collect();
        self.pixel_shapes = kept.pixel_shapes;
        (self.rider_x, self.pushee_x) = (kept.rider_x, kept.pushee_x);
        [self.carried, self.pushed, self.crushes, self.added, self.removed] = kept.counts;
        Ok(())
    }
}

/// What `Yard` keeps in a World Save: its handles as numbers, and its counters.
#[derive(Serialize, Deserialize)]
struct YardState {
    actors: [f64; 3],
    solids: [f64; 4],
    shapes: Vec<f64>,
    pixel_shapes: bool,
    rider_x: f32,
    pushee_x: f32,
    counts: [u32; 5],
}

fn game(seed: u64, keep_edits: usize, pixel_shapes: bool) -> HeadlessGame<Yard> {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    KEEP_EDITS.store(keep_edits, Ordering::Relaxed);
    PIXELS.store(pixel_shapes, Ordering::Relaxed);
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig {
        virtual_size: (128, 72),
        guard: 8,
        max_sprites: 64,
        max_particles: 256,
        ..Default::default()
    };
    cfg.seed = seed;
    HeadlessGame::new(&cfg, 1, Yard::init).unwrap()
}

/// What a player does, by tick: walk right, jump, walk left, jump again.
fn play(h: &mut HeadlessGame<Yard>) {
    let t = h.engine.time.tick % 200;
    h.engine.input.set_key(Key::D, (5..40).contains(&t));
    h.engine.input.set_key(Key::A, (60..110).contains(&t));
    h.engine.input.set_key(Key::Space, t == 20 || t == 120);
}

/// One number for everything: the engine's state and the game's own.
fn hash(h: &HeadlessGame<Yard>) -> u64 {
    let g = &h.engine.game;
    let mut hash = StateHash::new();
    hash.write_pod(&[
        h.engine.state_hash(),
        g.carried as u64,
        g.pushed as u64,
        g.crushes as u64,
        g.added as u64,
        g.removed as u64,
        g.rider_x.to_bits() as u64,
        g.pushee_x.to_bits() as u64,
    ]);
    hash.write_debug(&g.shapes);
    hash.finish()
}

/// Everything a game author can see of the solids at one moment.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    tick: u64,
    hash: u64,
    solids: Vec<(SolidId, MovingSolid, Vec<(UVec2, SolidPixel)>)>,
    crushes: Vec<Crush>,
    shapes: Vec<SolidId>,
    ids: Vec<f64>,
    added: u32,
    removed: u32,
}

fn look(h: &HeadlessGame<Yard>) -> Look {
    let solids = &h.engine.world.solids;
    Look {
        tick: h.engine.time.tick,
        hash: hash(h),
        solids: solids.iter().map(|(id, s)| (id, s, solids.pixels(id).collect())).collect(),
        crushes: solids.crushes().to_vec(),
        shapes: h.engine.game.shapes.iter().copied().collect(),
        ids: {
            let g = &h.engine.game;
            [g.rider, g.pushee, g.hero].map(ActorId::to_number).into_iter().chain([g.platform, g.press, g.ram, g.sprite].map(SolidId::to_number)).collect()
        },
        added: h.engine.game.added,
        removed: h.engine.game.removed,
    }
}

#[test]
fn a_recorded_session_replays_to_the_same_state_at_every_frame_in_a_fresh_game() {
    let mut h = game(1, 1 << 14, true);
    h.engine.record_input(1000);
    let mut frames = Vec::new();
    for _ in 0..500 {
        play(&mut h);
        h.step();
        frames.push((h.engine.time.tick, hash(&h)));
    }
    let g = &h.engine.game;
    assert!(g.carried > 40, "the rider was carried while standing still on {} ticks", g.carried);
    assert!(g.pushed > 20, "the pushee was pushed on {} ticks", g.pushed);
    assert!(g.crushes > 20, "{} Crushes were counted", g.crushes);
    assert!(g.added >= 20 && g.removed >= 15, "{} pixel shapes made, {} removed", g.added, g.removed);
    let before = h.engine.state_hash();
    let platform = h.engine.game.platform;
    h.engine.world.solids.set_layer(platform, 8);
    assert_ne!(h.engine.state_hash(), before, "the state hash notices a change to a solid");
    h.engine.world.solids.set_layer(platform, 7);
    assert_eq!(h.engine.state_hash(), before);
    let log = h.engine.stop_recording().unwrap();

    let mut replay = game(999, 1 << 14, true);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in frames.iter().enumerate() {
        replay.step();
        assert_eq!((replay.engine.time.tick, hash(&replay)), *expected, "the replay differs at frame {frame}");
    }
}

#[test]
fn rewinding_120_ticks_puts_every_solid_back_and_play_goes_on_as_before() {
    let mut h = game(1, 1 << 14, true);
    let mut ring = Rewind::new(400);
    let mut seen = Vec::new();
    for _ in 0..360 {
        h.engine.record(&mut ring);
        seen.push(look(&h));
        play(&mut h);
        h.step();
    }
    let end = look(&h);
    let target = end.tick - 120;
    let from = seen.iter().position(|s| s.tick == target).unwrap();
    assert!(
        end.added - seen[from].added >= 5 && end.removed - seen[from].removed >= 5,
        "pixel shapes were made and removed in those ticks"
    );
    assert!(seen[from].solids.iter().any(|(_, s, _)| s.pixels > 0) && seen[from].solids.iter().any(|(_, s, _)| s.layer == 7 && s.color == [200, 60, 60]));

    assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
    assert_eq!(look(&h), seen[from], "every solid, its pixels, the Crushes and the hash are as they were");
    for first_time in &seen[from..] {
        assert_eq!(look(&h), *first_time, "the replay differs at tick {}", first_time.tick);
        h.engine.record(&mut ring);
        play(&mut h);
        h.step();
    }
    assert_eq!(look(&h), end);
}

#[test]
fn the_picture_goes_back_with_a_rewind_to_before_a_pixel_shape_was_removed() {
    let mut h = game(1, 1 << 14, true);
    let mut ring = Rewind::new(400);
    let mut pictures = HashMap::new();
    for _ in 0..300 {
        h.engine.record(&mut ring);
        play(&mut h);
        h.step();
        if h.engine.time.tick >= 200 {
            pictures.insert(h.engine.time.tick, h.engine.renderer.read_final().2);
        }
    }
    // A shape is made and the oldest removed at tick 245.
    let target = 243;
    assert_ne!(pictures[&target], pictures[&300], "the pixel shapes of the two moments look different");
    assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
    h.render();
    assert!(
        h.engine.renderer.read_final().2 == pictures[&target],
        "the frame rendered after the rewind differs from the one rendered at tick {target} the first time"
    );
}

#[test]
fn without_keep_edits_a_rewind_across_a_pixel_shape_is_refused_and_nothing_changes() {
    let mut h = game(1, 0, true);
    let mut ring = Rewind::new(400);
    let mut seen = HashMap::new();
    for _ in 0..50 {
        h.engine.record(&mut ring);
        seen.insert(h.engine.time.tick, look(&h));
        play(&mut h);
        h.step();
    }
    // Shapes were made at ticks 5, 25 and 45.
    let (now, ids) = (look(&h), h.engine.world.solids.iter().map(|(id, _)| id).collect::<Vec<_>>());
    let error = h.engine.rewind(&mut ring, 30).unwrap_err();
    assert!(error.contains("Moving Solids"), "{error}");
    assert_eq!(look(&h), now, "a refused rewind changes nothing");
    assert_eq!(h.engine.world.solids.iter().map(|(id, _)| id).collect::<Vec<_>>(), ids);

    for _ in 0..10 {
        h.engine.record(&mut ring);
        play(&mut h);
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 46), Ok(46), "no shape was made or removed since tick 46");
    assert_eq!(look(&h), seen[&46]);
}

#[test]
fn a_world_with_only_box_solids_rewinds_without_keep_edits() {
    let mut h = game(1, 0, false);
    let mut ring = Rewind::new(400);
    let mut seen = Vec::new();
    for _ in 0..200 {
        h.engine.record(&mut ring);
        seen.push(look(&h));
        play(&mut h);
        h.step();
    }
    assert!(h.engine.game.crushes > 0 && h.engine.game.carried > 0);
    assert_eq!(h.engine.rewind(&mut ring, 80), Ok(80));
    assert_eq!(look(&h), seen[80]);
    for first_time in &seen[80..] {
        assert_eq!(look(&h), *first_time, "the replay differs at tick {}", first_time.tick);
        h.engine.record(&mut ring);
        play(&mut h);
        h.step();
    }
}

#[test]
fn holding_time_back_takes_the_solids_back_and_play_after_it_matches_the_first_run() {
    let mut h = game(1, 1 << 14, true);
    h.engine.keep_rewind(600);
    let mut seen = HashMap::new();
    seen.insert(0, hash(&h));
    for _ in 0..300 {
        play(&mut h);
        h.step();
        seen.insert(h.engine.time.tick, hash(&h));
    }
    let (added, removed) = (h.engine.game.added, h.engine.game.removed);
    h.engine.input.set_key(Key::D, false);
    h.engine.input.set_key(Key::A, false);
    h.engine.input.set_key(Key::B, true);
    for _ in 0..40 {
        h.step();
    }
    h.engine.input.set_key(Key::B, false);
    while h.engine.time.is_rewinding() {
        h.step();
    }
    let back = h.engine.time.tick;
    assert!(back < 230, "time went back from 300 to {back}");
    assert!(
        h.engine.game.added < added && h.engine.game.removed < removed,
        "pixel shapes were made and removed in the ticks held back"
    );
    assert_eq!(hash(&h), seen[&back], "the solids and everything else are as they were at tick {back}");
    for _ in 0..60 {
        play(&mut h);
        h.step();
        assert_eq!(hash(&h), seen[&h.engine.time.tick], "play after holding back differs at tick {}", h.engine.time.tick);
    }
}

/// Two solids that move one pixel a tick, one in a half-rate bubble and one outside it, and
/// an actor floating beside the first at the same speed.
#[derive(Clone)]
struct Drift {
    inside: SolidId,
    outside: SolidId,
    floater: ActorId,
}

impl Drift {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.time.bubble(1, BubbleShape::rect(Vec2::new(0.0, 0.0), Vec2::new(250.0, 30.0)), 0.5);
        let solids = &mut ctx.world.solids;
        let (inside, outside) = (
            solids.add_box(IVec2::new(10, 10), UVec2::new(8, 4)).unwrap(),
            solids.add_box(IVec2::new(10, 40), UVec2::new(8, 4)).unwrap(),
        );
        let floater = ctx
            .actors
            .spawn(Actor {
                gravity: 0.0,
                collides: false,
                ..Actor::at(Vec2::new(14.0, 24.0))
            })
            .unwrap();
        Drift { inside, outside, floater }
    }
}

impl Game for Drift {

    fn update(&mut self, ctx: &mut Ctx) {
        ctx.world.solids.set_velocity(self.inside, Vec2::X);
        ctx.world.solids.set_velocity(self.outside, Vec2::X);
        ctx.actors.get_mut(self.floater).unwrap().vel = Vec2::X;
    }

    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn a_solid_in_a_half_rate_bubble_goes_half_as_far_and_as_far_as_an_actor_beside_it() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig {
        virtual_size: (64, 36),
        guard: 8,
        max_sprites: 16,
        max_particles: 16,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, Drift::init).unwrap();
    for tick in 1..=60 {
        h.step();
        let solids = &h.engine.world.solids;
        let game = &h.engine.game;
        let (inside, outside) = (solids.get(game.inside).unwrap().pos.x - 10, solids.get(game.outside).unwrap().pos.x - 10);
        let floater = h.engine.actors.get(game.floater).unwrap().pos.x - 14.0;
        assert_eq!(outside, tick, "outside the bubble it moves a pixel a tick");
        assert_eq!(inside as f32, floater, "tick {tick}: the solid goes as far as the actor in the same bubble");
        assert!((tick / 2 - inside).abs() <= 1, "tick {tick}: in the half-rate bubble it has gone {inside}");
    }
    let (inside, outside) = (
        h.engine.world.solids.get(h.engine.game.inside).unwrap(),
        h.engine.world.solids.get(h.engine.game.outside).unwrap(),
    );
    assert_eq!((inside.pos.x, outside.pos.x), (40, 70));
    assert_eq!(inside.time.rate, 0.5);
}

/// A game with terrain and an actor, and no Moving Solid at any time.
#[derive(Clone)]
struct Bare;

impl Bare {
    fn init(ctx: &mut Ctx) -> Self {
        ctx.world.create_terrain(64, 36, Vec2::ZERO, 10).generate(|_, y| (y >= 30).then_some([120, 90, 60, 255]));
        ctx.actors.spawn(Actor::at(Vec2::new(20.0, 10.0)));
        Bare
    }
}

impl Game for Bare {

    fn update(&mut self, _: &mut Ctx) {}

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(32.0, 18.0));
    }
}

fn bare() -> HeadlessGame<Bare> {
    let mut cfg = Config::new("bare");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 16, max_particles: 16, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Bare::init).unwrap()
}

/// A Yard in the middle of play: pixel shapes have come and gone, a Crush report waits and a
/// solid is inside the half-rate bubble.
fn midway() -> HeadlessGame<Yard> {
    let mut h = game(1, 1 << 14, true);
    for _ in 0..800 {
        play(&mut h);
        h.step();
        let solids = &h.engine.world.solids;
        if h.engine.time.tick >= 130 && !solids.crushes().is_empty() && solids.iter().any(|(_, s)| s.time.rate < 1.0) {
            let g = &h.engine.game;
            assert!(g.added >= 6 && g.removed >= 3, "{} pixel shapes made and {} removed by now", g.added, g.removed);
            return h;
        }
    }
    panic!("no tick had a Crush report waiting and a solid in the bubble");
}

#[test]
fn a_world_save_with_solids_loads_into_a_fresh_engine_that_then_plays_on_identically() {
    let mut h = midway();
    let save = h.engine.save_world_cpu().unwrap();
    let kept = save.cpu.world.solids.as_ref().expect("a world with solids saves them");
    assert!(!kept.masks.is_empty() && !kept.pixels.is_empty() && !kept.crushes.is_empty(), "the save holds pixel pools and a report");

    let bytes = encode_container(SaveKind::WorldSave, &save, &[]).unwrap();
    let (_, read, _) = decode_container(&bytes, SaveKind::WorldSave).unwrap();
    assert_eq!(read, save, "the disk container gives back the save it was made from");

    let added = h.engine.game.added;
    let mut fresh = game(999, 1 << 14, true);
    assert_ne!(look(&fresh), look(&h), "the fresh engine starts elsewhere");
    fresh.engine.load_world(&read).unwrap();
    assert_eq!(look(&fresh), look(&h), "every solid, pixel, report, the hash and the game's handles are as they were saved");

    for tick in 0..300 {
        play(&mut h);
        play(&mut fresh);
        h.step();
        fresh.step();
        assert_eq!(look(&fresh), look(&h), "the loaded game differs {tick} ticks after the load");
    }
    assert!(fresh.engine.game.added >= added + 10, "pixel shapes kept coming and going after the load");
}

#[test]
fn the_picture_after_a_load_is_the_picture_of_the_engine_that_saved() {
    let mut h = midway();
    let save = h.engine.save_world_cpu().unwrap();
    let mut fresh = game(999, 1 << 14, true);
    fresh.render();
    h.render();
    assert_ne!(fresh.engine.renderer.read_final().2, h.engine.renderer.read_final().2, "before the load the two pictures differ");
    fresh.engine.load_world(&save).unwrap();
    fresh.render();
    h.render();
    assert!(fresh.engine.renderer.read_final().2 == h.engine.renderer.read_final().2, "the loaded engine draws the pixel shapes it was given");
}

/// The sections of a decompressed container payload: tag and body.
fn sections(payload: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < payload.len() {
        let len = u64::from_le_bytes(payload[at + 4..at + 12].try_into().unwrap()) as usize;
        out.push((payload[at..at + 4].try_into().unwrap(), payload[at + 12..at + 12 + len].to_vec()));
        at += 12 + len;
    }
    out
}

fn payload_of(container: &[u8]) -> Vec<u8> {
    let header = 34 + u16::from_le_bytes(container[32..34].try_into().unwrap()) as usize;
    let mut payload = Vec::new();
    ZlibDecoder::new(&container[header..]).read_to_end(&mut payload).unwrap();
    payload
}

/// The container with its sections changed by `edit`, compressed again with a valid checksum:
/// only what the sections hold can make the reader refuse it.
fn repack(container: &[u8], edit: impl FnOnce(&mut Vec<([u8; 4], Vec<u8>)>)) -> Vec<u8> {
    let header = 34 + u16::from_le_bytes(container[32..34].try_into().unwrap()) as usize;
    let mut all = sections(&payload_of(container));
    edit(&mut all);
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    for (tag, body) in &all {
        enc.write_all(tag).unwrap();
        enc.write_all(&(body.len() as u64).to_le_bytes()).unwrap();
        enc.write_all(body).unwrap();
    }
    let compressed = enc.finish().unwrap();
    let mut crc = Crc::new();
    crc.update(&compressed);
    let mut out = container[..header].to_vec();
    out[28..32].copy_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&compressed);
    out
}

/// Does the metadata have a top-level `solids` key? (The terrain's thrown-pixel settings have a
/// field of that name deeper down.)
fn has_solids_key(payload: &[u8]) -> bool {
    let meta = sections(payload).into_iter().find(|(tag, _)| tag == b"META").unwrap().1;
    from_json::<serde_json::Value>(&meta).unwrap().get("solids").is_some()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_world_that_never_had_a_moving_solid_saves_none_and_leaves_no_trace_in_the_file() {
    let mut b = bare();
    for _ in 0..5 {
        b.step();
    }
    let save = b.engine.save_world_cpu().unwrap();
    assert_eq!(save.cpu.world.solids, None);
    let payload = payload_of(&encode_container(SaveKind::WorldSave, &save, &[]).unwrap());
    assert!(!has_solids_key(&payload), "the metadata has no solids key");
    assert!(!contains(&payload, b"SOLD"), "no SOLD section");

    let with = payload_of(&encode_container(SaveKind::WorldSave, &midway().engine.save_world_cpu().unwrap(), &[]).unwrap());
    assert!(has_solids_key(&with) && contains(&with, b"SOLD"), "a world with pixel shapes does write both");

    let mut y = midway();
    assert!(y.engine.world.solids.len() > 0);
    y.engine.load_world(&save).unwrap();
    assert!(y.engine.world.solids.is_empty(), "loading a save with no solids empties the store");
    assert_eq!(y.engine.save_world_cpu().unwrap().cpu.world.solids, None, "and the store reads as one that was never used");
}

fn pool_order(s: &SolidsSave) -> Vec<usize> {
    let mut at: Vec<(u32, usize)> = s
        .slots
        .iter()
        .enumerate()
        .filter_map(|(i, slot)| match slot.solid.as_ref()?.shape {
            SolidShapeSave::Pixels { words, .. } => Some((words, i)),
            SolidShapeSave::Box => None,
        })
        .collect();
    at.sort();
    at.into_iter().map(|(_, i)| i).collect()
}

fn pixel_shape(s: &mut SolidsSave, i: usize) -> (&mut SolidSave, u32, u32, u32) {
    let solid = s.slots[i].solid.as_mut().unwrap();
    let SolidShapeSave::Pixels { words, first, count } = solid.shape else { unreachable!() };
    (solid, words, first, count)
}

fn first_box(s: &SolidsSave) -> usize {
    s.slots.iter().position(|slot| matches!(slot.solid, Some(SolidSave { shape: SolidShapeSave::Box, .. }))).unwrap()
}

#[test]
fn malformed_solids_are_refused_and_nothing_changes() {
    let good = midway().engine.save_world_cpu().unwrap();
    let kept = good.cpu.world.solids.as_ref().unwrap();
    assert!(pool_order(kept).len() >= 2 && !kept.crushes.is_empty());

    type Mutation = Box<dyn Fn(&mut WorldSave)>;
    let on_solids = |f: fn(&mut SolidsSave)| -> Mutation { Box::new(move |w| f(w.cpu.world.solids.as_mut().unwrap())) };
    let on_first_box = |f: fn(&mut SolidSave)| -> Mutation {
        Box::new(move |w| {
            let s = w.cpu.world.solids.as_mut().unwrap();
            let i = first_box(s);
            f(s.slots[i].solid.as_mut().unwrap());
        })
    };
    let cases: Vec<(&str, &str, Mutation)> = vec![
        (
            "a slot too many",
            "slots (max 64)",
            on_solids(|s| {
                while s.slots.len() < 65 {
                    s.free.push(s.slots.len() as u16);
                    s.slots.push(SolidSlotSave { generation: 0, solid: None });
                }
            }),
        ),
        ("a free list that names a live slot", "which is in use", on_solids(|s| s.free.push(first_box(s) as u16))),
        (
            "a free list that names a slot twice",
            "twice",
            on_solids(|s| {
                s.slots.push(SolidSlotSave { generation: 0, solid: None });
                s.free.extend([s.slots.len() as u16 - 1; 2]);
            }),
        ),
        (
            "a free list that misses an empty slot",
            "missing from the free list",
            on_solids(|s| {
                let i = first_box(s);
                s.slots[i].solid = None;
            }),
        ),
        (
            "a pixel shape whose span leaves a gap in the mask pool",
            "leaves a gap in the mask pool",
            on_solids(|s| {
                let i = pool_order(s)[0];
                let SolidShapeSave::Pixels { words, .. } = &mut s.slots[i].solid.as_mut().unwrap().shape else { unreachable!() };
                *words += 1;
            }),
        ),
        (
            "a pixel shape whose span leaves a gap in the pixel pool",
            "leaves a gap in the pixel pool",
            on_solids(|s| {
                let i = pool_order(s)[1];
                let SolidShapeSave::Pixels { first, .. } = &mut s.slots[i].solid.as_mut().unwrap().shape else { unreachable!() };
                *first += 1;
            }),
        ),
        (
            "two shapes whose spans overlap",
            "overlaps another shape's mask pool",
            on_solids(|s| {
                let order = pool_order(s);
                let (_, at, ..) = pixel_shape(s, order[0]);
                let SolidShapeSave::Pixels { words, .. } = &mut s.slots[order[1]].solid.as_mut().unwrap().shape else { unreachable!() };
                *words = at;
            }),
        ),
        (
            "a count that is not the number of set bits",
            "its mask sets",
            on_solids(|s| {
                let i = *pool_order(s).last().unwrap();
                let SolidShapeSave::Pixels { count, .. } = &mut s.slots[i].solid.as_mut().unwrap().shape else { unreachable!() };
                *count += 1;
            }),
        ),
        (
            "a bit past the shape's width",
            "past its width",
            on_solids(|s| {
                let i = pool_order(s)[0];
                let (_, words, ..) = pixel_shape(s, i);
                let word = &mut s.masks[words as usize];
                *word &= !(1 << word.trailing_zeros());
                *word |= 1 << 63;
            }),
        ),
        (
            "a mask pool one word short",
            "mask span reaches past the end",
            on_solids(|s| {
                s.masks.pop();
            }),
        ),
        (
            "a mask pool one word long",
            "no shape owns",
            on_solids(|s| s.masks.push(0)),
        ),
        (
            "pixels that are not a multiple of 5 bytes",
            "not a multiple of 5",
            on_solids(|s| {
                s.pixels.pop();
            }),
        ),
        ("a material that does not exist", "unknown material id", on_solids(|s| s.pixels[4] = 200)),
        ("a velocity over the limit", "over the speed limit", on_first_box(|b| b.vel[0] = 16 * 65_536 + 1)),
        ("a remainder over one pixel", "remainder", on_first_box(|b| b.rem[1] = 65_537)),
        ("a clock with 5 steps", "5 steps", on_first_box(|b| b.time.steps = 5)),
        ("a clock rate that is not a number", "not a number", on_first_box(|b| b.time.rate = f32::NAN)),
        (
            "65 reports",
            "Crush reports (max 64)",
            on_solids(|s| {
                let report = s.crushes[0];
                s.crushes = vec![report; 65];
            }),
        ),
        ("a report whose direction is (1, 1)", "not one pixel along one axis", on_solids(|s| s.crushes[0].dir = [1, 1])),
        ("a box with a side of 0", "side of 0", on_first_box(|b| b.size[1] = 0)),
        ("a position outside the world", "outside the world", on_first_box(|b| b.pos[0] = (1 << 30) + 1)),
        ("format 5 with solids present", "only version 6 can", Box::new(|w| w.format_version = 5)),
    ];
    for (name, fault, mutate) in cases {
        let mut bad = good.clone();
        mutate(&mut bad);
        let mut fresh = game(999, 1 << 14, true);
        let before = look(&fresh);
        let refused = fresh.engine.load_world(&bad).expect_err(name);
        assert!(refused.contains(fault), "{name}: the refusal says '{refused}', not '{fault}'");
        assert_eq!(look(&fresh), before, "{name}: a refused save changed the engine");
    }
}

#[test]
fn a_container_whose_sold_section_disagrees_with_its_metadata_is_refused() {
    let with_pools = encode_container(SaveKind::WorldSave, &midway().engine.save_world_cpu().unwrap(), &[]).unwrap();
    let missing = repack(&with_pools, |all| all.retain(|(tag, _)| tag != b"SOLD"));
    let refused = decode_container(&missing, SaveKind::WorldSave).unwrap_err();
    assert!(refused.contains("missing 'SOLD' section declared by META"), "{refused}");

    let short = repack(&with_pools, |all| all.iter_mut().filter(|(tag, _)| tag == b"SOLD").for_each(|(_, body)| {
        body.pop();
    }));
    let refused = decode_container(&short, SaveKind::WorldSave).unwrap_err();
    assert!(refused.contains("corrupt 'SOLD' section"), "{refused}");

    let mut boxes = game(1, 1 << 14, false);
    for _ in 0..5 {
        boxes.step();
    }
    let boxes = encode_container(SaveKind::WorldSave, &boxes.engine.save_world_cpu().unwrap(), &[]).unwrap();
    assert!(!contains(&payload_of(&boxes), b"SOLD"), "solids that are boxes need no pools, and so no section");
    assert!(decode_container(&boxes, SaveKind::WorldSave).is_ok());
    let undeclared = repack(&boxes, |all| all.push((*b"SOLD", vec![0; 8])));
    let refused = decode_container(&undeclared, SaveKind::WorldSave).unwrap_err();
    assert!(refused.contains("unexpected 'SOLD' section not declared by META"), "{refused}");

    let mut b = bare();
    b.step();
    let none = encode_container(SaveKind::WorldSave, &b.engine.save_world_cpu().unwrap(), &[]).unwrap();
    let undeclared = repack(&none, |all| all.push((*b"SOLD", vec![0; 8])));
    let refused = decode_container(&undeclared, SaveKind::WorldSave).unwrap_err();
    assert!(refused.contains("without Moving Solids metadata"), "{refused}");
}
