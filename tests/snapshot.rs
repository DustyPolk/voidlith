//! Engine snapshots (SPEC.md section 15.2): a Rust game with actors, digging, tile edits,
//! timed effects and hit-stop is turned back and replayed.

use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::{Rewind, StateHash};
use voidlith::world::materials::{MaterialDef, Phase};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many terrain and tile edits the next game keeps. Each test sets it before making its game.
static KEEP_EDITS: AtomicUsize = AtomicUsize::new(0);
/// The tests share that setting, so they take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Little creatures that hop about a strip of ground and dig holes in it.
#[derive(Clone)]
struct Diggers {
    diggers: Vec<ActorId>,
    /// Terrain pixels dug out so far.
    dug: u32,
}

impl Diggers {
    fn init(ctx: &mut Ctx) -> Self {
        let gfx = &mut *ctx.gfx;
        gfx.settings.lighting = true;
        gfx.settings.ambient = Color::linear(0.02, 0.02, 0.03);
        // Ground across the lower half of a strip twice as wide as the view.
        ctx.world.create_terrain(128, 72, Vec2::ZERO, 10).generate(|_, y| (y >= 40).then_some([120, 90, 60, 255]));
        // A row of loose blocks above it, as a tile map.
        let block = encode_cell(Some(Sprite::WHITE), 0, true);
        let cells = (0..16 * 9).map(|i| if i / 16 == 3 && i % 3 == 0 { block } else { 0 }).collect();
        ctx.world.add_tilemap(Vec2::ZERO, (16, 9), (8, 8), vec![LayerDesc { name: "blocks".into(), layer: 12, cells, ..Default::default() }], Vec::new());
        ctx.world.keep_edits(KEEP_EDITS.load(Ordering::Relaxed));

        let mut game = Diggers { diggers: Vec::new(), dug: 0 };
        for i in 0..5 {
            game.spawn(ctx, 16.0 + i as f32 * 22.0);
        }
        game
    }
}

impl Game for Diggers {

    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        // Each digger on the ground may hop.
        for &id in &self.diggers {
            let hop = ctx.rng.chance(0.08);
            let to = Vec2::new(ctx.rng.range(-1.5, 1.5), -ctx.rng.range(1.5, 3.0));
            if let Some(a) = ctx.actors.get_mut(id) {
                if a.on_ground && hop {
                    a.vel = to;
                } else if a.on_ground {
                    a.vel.x *= 0.8;
                }
            }
        }
        // Now and then: one digs under itself, with a shockwave.
        if tick % 20 == 7 {
            let id = self.diggers[ctx.rng.below(self.diggers.len() as u32) as usize];
            if let Some(pos) = ctx.actors.get(id).map(|a| a.pos) {
                let mut removed = 0;
                ctx.world.terrain.as_mut().unwrap().carve_circle(pos + Vec2::new(0.0, 3.0), 5.0, |_| removed += 1);
                self.dug += removed;
                ctx.fx.shockwave(pos, 20.0, 3.0, 12);
            }
        }
        // A new one arrives, an old one leaves, a hole is filled in, a block appears or goes.
        if tick % 33 == 5 {
            let x = ctx.rng.range(8.0, 120.0);
            self.spawn(ctx, x);
        }
        if tick % 47 == 11 && self.diggers.len() > 2 {
            let gone = self.diggers.swap_remove(ctx.rng.below(self.diggers.len() as u32) as usize);
            ctx.actors.despawn(gone);
        }
        if tick % 60 == 40 {
            let at = Vec2::new(ctx.rng.range(8.0, 120.0), 42.0);
            ctx.world.terrain.as_mut().unwrap().paint_circle(at, 4.0, [200, 200, 60, 255]);
        }
        if tick % 25 == 3 {
            let tx = ctx.rng.below(16) as i32;
            let map = &mut ctx.world.tilemaps[0];
            let cell = if map.cell(0, tx, 3) == 0 { encode_cell(Some(Sprite::WHITE), 0, true) } else { 0 };
            map.set_cell(0, tx, 3, cell);
        }
        if tick % 50 == 20 {
            ctx.time.hitstop(3);
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }
}

impl Diggers {
    /// A digger falls in from the top. It carries a light, which is how it shows in the picture.
    fn spawn(&mut self, ctx: &mut Ctx, x: f32) {
        let actor = Actor { light_radius: 18.0, light_color: Color::hex(0xf9c87a), ..Actor::at(Vec2::new(x, 4.0)) };
        if let Some(id) = ctx.actors.spawn(actor) {
            self.diggers.push(id);
        }
    }
}

fn game(keep_edits: usize) -> HeadlessGame<Diggers> {
    KEEP_EDITS.store(keep_edits, Ordering::Relaxed);
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (128, 72), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Diggers::init).unwrap()
}

/// One number for everything: the engine's state and the game's own.
fn hash(h: &HeadlessGame<Diggers>) -> u64 {
    let mut hash = StateHash::new();
    hash.write_pod(&[h.engine.state_hash(), h.engine.game.dug as u64]);
    for id in &h.engine.game.diggers {
        hash.write_pod(&id.to_number());
    }
    hash.finish()
}

#[test]
fn a_game_with_actors_and_terrain_rewinds_120_ticks_and_replays_to_the_same_state() {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut h = game(20_000);
    let mut ring = Rewind::new(400);
    // Play six seconds, saving before every frame and noting the tick and the hash.
    let mut frames = Vec::new();
    for _ in 0..360 {
        h.engine.record(&mut ring);
        frames.push((h.engine.time.tick, hash(&h)));
        h.step();
    }
    let (end_tick, end_hash, end_picture) = (h.engine.time.tick, hash(&h), h.engine.renderer.read_final());
    let game = &h.engine.game;
    assert!(game.dug > 300 && game.diggers.len() >= 3 && h.engine.actors.len() == game.diggers.len(), "dug {} with {} diggers", game.dug, game.diggers.len());
    assert!(end_tick < 360, "hit-stop froze some ticks");

    // Back 120 ticks. Everything is as it was at the last frame of that tick.
    let target = end_tick - 120;
    assert_eq!(h.engine.rewind(&mut ring, target), Ok(target));
    let from = frames.iter().rposition(|&(tick, _)| tick == target).unwrap();
    assert_eq!((h.engine.time.tick, hash(&h)), frames[from]);
    assert_eq!(ring.newest(), Some(target));
    // The terrain on the graphics card went back too: the picture is not the one from the end.
    h.render();
    assert_ne!(h.engine.renderer.read_final().2, end_picture.2);

    // Forward again: every frame matches the first time through, and so do the end and its picture.
    for &(tick, first_time) in &frames[from..] {
        assert_eq!((h.engine.time.tick, hash(&h)), (tick, first_time), "the replay differs at tick {tick}");
        h.engine.record(&mut ring);
        h.step();
    }
    assert_eq!((h.engine.time.tick, hash(&h)), (end_tick, end_hash));
    assert_eq!(h.engine.renderer.read_final().2, end_picture.2, "the replayed picture differs");
}

#[test]
fn a_snapshot_holds_time_and_handles_and_restoring_twice_is_harmless() {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut h = game(20_000);
    for _ in 0..30 {
        h.step();
    }
    let saved = h.engine.snapshot();
    let (before, first, tick) = (hash(&h), h.engine.game.diggers[0], h.engine.time.tick);
    assert_eq!((saved.tick(), tick), (27, 27), "thirty frames, three of them frozen by hit-stop");

    // Change everything a snapshot holds: time scale, hit-stop, actors, effects, terrain, tiles, the game.
    h.engine.time.set_scale(0.5);
    h.engine.time.hitstop(9);
    h.engine.actors.despawn(first);
    let late = h.engine.actors.spawn(Actor::at(Vec2::new(5.0, 5.0))).unwrap();
    h.engine.fx.shake(2.0, 30);
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(60.0, 44.0), 8.0, |_| {});
    h.engine.world.tilemaps[0].set_cell(0, 1, 1, 77);
    h.engine.game.dug = 99_999;
    for _ in 0..40 {
        h.step();
    }
    assert_ne!(hash(&h), before);

    assert_eq!(h.engine.restore(&saved), Ok(()));
    assert_eq!((hash(&h), h.engine.time.tick, h.engine.time.scale()), (before, tick, 1.0));
    assert!(h.engine.actors.alive(first), "a handle from before the snapshot works again");
    assert!(!h.engine.actors.alive(late), "a handle from after it is dead");
    assert_eq!(h.engine.world.tilemaps[0].cell(0, 1, 1), 0);
    // The same snapshot can be restored again, from any later moment.
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.engine.restore(&saved), Ok(()));
    assert_eq!(hash(&h), before);
}

#[test]
fn terrain_cannot_go_back_further_than_its_edit_log_reaches() {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // No log at all: the default.
    let mut h = game(0);
    let saved = h.engine.snapshot();
    assert_eq!(h.engine.restore(&saved), Ok(()), "nothing was edited, so there is nothing to undo");
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(60.0, 44.0), 3.0, |_| {});
    let edited = hash(&h);
    let error = h.engine.restore(&saved).unwrap_err();
    assert!(error.contains("keep_edits"), "{error}");
    assert_eq!(hash(&h), edited, "a failed restore changes nothing");

    // A log of 50 pixels: a small hole can be undone, a large one cannot.
    let mut h = game(50);
    let saved = h.engine.snapshot();
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(60.0, 44.0), 3.0, |_| {});
    assert_eq!(h.engine.restore(&saved), Ok(()));
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(60.0, 44.0), 9.0, |_| {});
    assert!(h.engine.restore(&saved).is_err());
    // Regenerating the terrain cuts every earlier snapshot off, whatever the log's size.
    let mut h = game(100_000);
    let saved = h.engine.snapshot();
    h.engine.world.terrain.as_mut().unwrap().generate(|_, y| (y >= 50).then_some([90, 90, 90, 255]));
    assert!(h.engine.restore(&saved).is_err());
    // A ring that holds nothing old enough says so.
    let mut ring = Rewind::new(4);
    for _ in 0..10 {
        h.engine.record(&mut ring);
        h.step();
    }
    assert!(h.engine.rewind(&mut ring, 2).unwrap_err().contains("no snapshot"));
    assert_eq!(h.engine.rewind(&mut ring, 8), Ok(8));
}

/// A pool of heavy gas on a floor, with no weather. The game turns a wind on at tick 60.
#[derive(Clone)]
struct Breeze;

impl Breeze {
    fn init(ctx: &mut Ctx) -> Self {
        let t = ctx.world.create_terrain(128, 72, Vec2::ZERO, 10);
        let gas = t.define_material(MaterialDef { fade: 0.0, ..MaterialDef::new("Heavy", Phase::Gas, 60) }).unwrap();
        t.generate_materials(|x, y| match (x, y) {
            (_, 60..) => Some(([90, 80, 70, 255], Material::Rock)),
            (40..80, 50..60) => Some(([120, 200, 60, 255], gas)),
            _ => None,
        });
        ctx.world.keep_edits(1 << 20);
        Breeze
    }
}

impl Game for Breeze {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.time.tick == 60 {
            ctx.gfx.settings.wind = Vec2::new(1.0, 0.0);
        }
    }
    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(64.0, 36.0));
    }
}

#[test]
fn a_rewind_to_before_the_wind_changed_replays_in_the_wind_of_that_tick() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (128, 72), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Breeze::init).unwrap();
    let mut ring = Rewind::new(200);
    let mut frames = Vec::new();
    for _ in 0..120 {
        h.engine.record(&mut ring);
        frames.push((h.engine.time.tick, h.engine.state_hash()));
        h.step();
    }
    assert_eq!(h.engine.renderer.settings.wind, Vec2::new(1.0, 0.0));
    assert_eq!(h.engine.rewind(&mut ring, 30), Ok(30));
    assert_eq!(h.engine.renderer.settings.wind, Vec2::ZERO, "the wind is put back to what it was at tick 30");
    for &(tick, first_time) in &frames[30..] {
        assert_eq!((h.engine.time.tick, h.engine.state_hash()), (tick, first_time), "the replay differs at tick {tick}");
        h.step();
    }
}

#[test]
fn a_handle_from_after_a_snapshot_names_what_the_replay_spawns_in_its_slot() {
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut h = game(0);
    let actors = &mut h.engine.actors;
    let kept = actors.spawn(Actor::at(Vec2::new(8.0, 8.0))).unwrap();
    let gone = actors.spawn(Actor::at(Vec2::new(8.0, 8.0))).unwrap();
    actors.despawn(gone);
    let saved = h.engine.snapshot();
    // One into the slot freed before the snapshot, one into a slot never used before it.
    let later = [(); 2].map(|_| h.engine.actors.spawn(Actor::at(Vec2::new(8.0, 8.0))).unwrap());
    h.engine.restore(&saved).unwrap();

    let actors = &mut h.engine.actors;
    assert!(actors.alive(kept) && !actors.alive(gone), "handles from before the snapshot mean what they meant then");
    assert!(later.iter().all(|&id| !actors.alive(id)), "handles from after the snapshot are dead right after the restore");
    // Generations come from the snapshot alone, so that every replay from it agrees with the
    // run that was recorded: the replay hands out the same handles again, in the same order.
    let replayed = [(); 2].map(|_| actors.spawn(Actor { layer: 9, ..Actor::at(Vec2::new(8.0, 8.0)) }).unwrap());
    assert_eq!(replayed, later);
    assert!(later.iter().all(|&id| actors.get(id).unwrap().layer == 9), "an old handle names the actor the replay spawned in its slot");
}
