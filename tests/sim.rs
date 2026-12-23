//! The simulation kit used the way a game would: a world of plain data in a `Pool`, driven
//! by the engine's random generator, saved every tick in a `Rewind` ring.

use bytemuck::{Pod, Zeroable};
use voidlith::prelude::*;
use voidlith::sim::{FrameArena, Handle, Pool, Rewind, StateHash};

/// A spark that drifts and burns out.
#[derive(Copy, Clone, Pod, Zeroable)]
#[repr(C)]
struct Spark {
    pos: [f32; 2],
    vel: [f32; 2],
    life: u32,
    hue: u32,
}

/// A whole world: copying it is a snapshot.
#[derive(Clone)]
struct World {
    tick: u64,
    rng: Rng,
    sparks: Pool<Spark>,
    /// A spark the world follows by handle, to show that handles survive a rewind.
    watched: Option<Handle<Spark>>,
    score: u32,
}

impl World {
    fn new() -> World {
        World { tick: 0, rng: Rng::new(42), sparks: Pool::new(64), watched: None, score: 0 }
    }

    /// One tick: every spark moves and ages, dead ones go, and new ones appear at random.
    /// The arena holds this tick's list of sparks that hit the floor, as scratch data.
    fn step(&mut self, arena: &FrameArena) {
        let landed = arena.alloc_slice(self.sparks.capacity(), 0u32).unwrap();
        let mut count = 0;
        for (handle, s) in self.sparks.iter_mut() {
            s.vel[1] += 0.05;
            s.pos = [s.pos[0] + s.vel[0], s.pos[1] + s.vel[1]];
            s.life -= 1;
            if s.pos[1] > 100.0 {
                landed[count] = handle.index() as u32;
                count += 1;
            }
        }
        self.score += landed[..count].iter().sum::<u32>();
        self.sparks.retain(|_, s| s.life > 0 && s.pos[1] <= 100.0);
        if self.watched.is_some_and(|h| !self.sparks.contains(h)) {
            self.watched = None;
        }
        for _ in 0..self.rng.below(3) {
            let spark = Spark { pos: [self.rng.range(0.0, 200.0), 0.0], vel: [self.rng.range(-1.0, 1.0), self.rng.range(0.0, 2.0)], life: 20 + self.rng.below(60), hue: self.rng.below(360) };
            let made = self.sparks.insert(spark);
            if self.watched.is_none() {
                self.watched = made;
            }
        }
        self.tick += 1;
    }

    fn hash(&self) -> u64 {
        let mut h = StateHash::new();
        h.write_pod(&[self.tick, self.rng.state()]);
        self.sparks.hash_into(&mut h);
        h.write_pod(&[self.score, self.watched.map_or(u32::MAX, |w| w.index() as u32)]);
        h.finish()
    }
}

#[test]
fn a_world_rewinds_120_ticks_and_replays_to_the_same_state() {
    let mut arena = FrameArena::new(4096);
    let mut world = World::new();
    let mut ring = Rewind::new(180);
    // Play 300 ticks, saving the world before each one and noting its hash.
    let mut hashes = Vec::new();
    for _ in 0..300 {
        ring.record(world.tick, &world);
        hashes.push(world.hash());
        arena.reset();
        world.step(&arena);
    }
    let end = world.hash();
    assert!(!world.sparks.is_empty() && world.score > 0, "the world should have been busy");
    assert_eq!((ring.len(), ring.oldest(), ring.newest()), (180, Some(120), Some(299)));

    // Back 120 ticks. The world is exactly what it was then.
    assert_eq!(ring.restore(180, &mut world), Some(180));
    assert_eq!((world.tick, world.hash()), (180, hashes[180]));
    assert_eq!(ring.newest(), Some(180), "the future was dropped");
    // The handle the world held then works again.
    assert!(world.watched.is_none_or(|h| world.sparks.contains(h)));

    // Forward again: every tick matches the first time, and so does the end.
    for (tick, &first_time) in hashes.iter().enumerate().skip(180) {
        assert_eq!(world.hash(), first_time, "tick {tick} differs on replay");
        ring.record(world.tick, &world);
        arena.reset();
        world.step(&arena);
    }
    assert_eq!(world.hash(), end);
    assert_eq!(ring.newest(), Some(299));

    // A different seed is a different world, so the hash is telling states apart.
    let mut other = World::new();
    other.rng = Rng::new(43);
    for _ in 0..300 {
        arena.reset();
        other.step(&arena);
    }
    assert_ne!(other.hash(), end);
    // Nothing older than the ring holds can be restored.
    assert_eq!(ring.restore(100, &mut world), None);
}

/// The engine hands every `update` an arena that it empties first.
#[derive(Clone)]
struct Scratch {
    seen: Vec<(usize, usize)>,
}

impl Scratch {
    fn init(_: &mut Ctx) -> Self {
        Scratch { seen: Vec::new() }
    }
}

impl Game for Scratch {
    fn update(&mut self, ctx: &mut Ctx) {
        let before = ctx.arena.used();
        let list = ctx.arena.alloc_slice(100, 0u16).expect("the arena has room");
        list[99] = 7;
        self.seen.push((before, ctx.arena.used()));
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn the_engine_empties_its_arena_before_every_update() {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 64, max_particles: 1024, ..Default::default() };
    cfg.arena_bytes = 1000;
    let mut h = voidlith::headless::HeadlessGame::new(&cfg, 1, Scratch::init).unwrap();
    assert_eq!(h.engine.arena.capacity(), 1008);
    for _ in 0..5 {
        h.step();
    }
    assert_eq!(h.engine.game.seen, [(0, 200); 5], "each update starts with an empty arena");
}

#[test]
fn pools_whose_next_insert_goes_to_different_slots_hash_apart() {
    let hash = |p: &Pool<u32>| {
        let mut h = StateHash::new();
        p.hash_into(&mut h);
        h.finish()
    };
    // The same items, freed in a different order: the next insert takes a different slot.
    let (mut a, mut b) = (Pool::new(4), Pool::new(4));
    let ha: Vec<_> = (0..3).map(|i| a.insert(i).unwrap()).collect();
    let hb: Vec<_> = (0..3).map(|i| b.insert(i).unwrap()).collect();
    a.remove(ha[0]);
    a.remove(ha[1]);
    b.remove(hb[1]);
    b.remove(hb[0]);
    assert_ne!(hash(&a), hash(&b), "free slots in a different order");
    assert_ne!(a.insert(9).unwrap().index(), b.insert(9).unwrap().index());
    // The same slots free in the same order, one of them freed twice as often: the next
    // insert hands out a handle of a different generation.
    let (mut a, mut b) = (Pool::new(2), Pool::new(2));
    let first = a.insert(1).unwrap();
    a.remove(first);
    let first = a.insert(1).unwrap();
    a.remove(first);
    let first = b.insert(1).unwrap();
    b.remove(first);
    assert_ne!(hash(&a), hash(&b), "a free slot of another generation");
    assert_ne!(a.insert(5), b.insert(5));
}
