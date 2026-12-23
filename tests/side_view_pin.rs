//! The side view, pinned: one scene that uses what a side-view game uses, run for
//! 300 ticks, with its state hash and the bytes of its World Save written down. The numbers
//! were taken before the top-down view existed. A change that adds a view, or anything else a
//! side-view game does not ask for, leaves them as they are.
//!
//! A change that means to alter how a side-view world moves (a new rule for sand, another
//! order in the tick) alters them too. Then run the test, read the two numbers it prints, and
//! write them here in the same change, saying why in its message.
#![cfg(all(feature = "sim-world", feature = "sim-actors", feature = "lua", feature = "save"))]

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;

const W: u32 = 160;
const H: u32 = 96;
const TICKS: u32 = 300;

/// `state_hash` of the scene after `TICKS` ticks.
const STATE_HASH: u64 = 0x3f42_53e4_7dde_e91a;
/// FNV-1a of the uncompressed payload of its World Save at that tick.
const SAVE_DIGEST: u64 = 0x6f41_c1f9_3148_7b5d;

const ROCK: [u8; 4] = [92, 84, 78, 255];
const SAND: [u8; 4] = [214, 186, 112, 255];
const WATER: [u8; 4] = [40, 90, 200, 255];

/// Paces between two walls and jumps when it has stood for a while.
const PACER: &str = r#"
local Pacer = {}
function Pacer.spawn(self)
    self.vars.dir = 1
    self.vars.stood = 0
end
function Pacer.update(self)
    if self.hit_wall then
        self.vars.dir = -self.vars.dir
    end
    self.flip = self.vars.dir < 0
    self.vel = vec2(self.vars.dir * 0.75, self.vel.y)
    self.vars.stood = self.on_ground and self.vars.stood + 1 or 0
    if self.vars.stood > 35 then
        self.vel = vec2(self.vel.x, -3.0)
    end
end
return Pacer
"#;

#[derive(Clone)]
struct Scene {
    walker: ActorId,
    swimmer: ActorId,
    rider: ActorId,
    pacer: ActorId,
    lift: SolidId,
}

impl Scene {
    fn init(ctx: &mut Ctx) -> Scene {
        // A rock floor with walls at both ends, a ledge two pixels high, a basin of water and
        // a block of sand in the air that falls into a heap.
        ctx.world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
            (0..4, _) | (156.., _) => Some((ROCK, Material::Rock)),
            (104..140, 72..86) => (y >= 75).then_some((WATER, Material::Water)),
            (_, 72..) => Some((ROCK, Material::Rock)),
            (58..64, 70..72) => Some((ROCK, Material::Rock)),
            (14..26, 30..40) => Some((SAND, Material::Sand)),
            _ => None,
        });
        let lift = ctx.world.solids.add_box(IVec2::new(70, 56), UVec2::new(14, 4)).unwrap();
        ctx.world.solids.set_velocity(lift, Vec2::new(0.5, 0.0));
        ctx.scripts.load_source("pacer", PACER).unwrap();
        Scene {
            walker: ctx.actors.spawn(Actor::at(Vec2::new(40.0, 60.0))).unwrap(),
            swimmer: ctx.actors.spawn(Actor { density: 60.0, ..Actor::at(Vec2::new(122.0, 50.0)) }).unwrap(),
            rider: ctx.actors.spawn(Actor::at(Vec2::new(77.0, 50.0))).unwrap(),
            pacer: ctx.spawn_scripted("pacer", Actor::at(Vec2::new(32.0, 64.0))).unwrap(),
            lift,
        }
    }
}

impl Game for Scene {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        // The lift goes to and fro, and up for a while in the middle of each trip.
        let across = if (tick / 60) % 2 == 0 { 0.5 } else { -0.5 };
        let up = if tick % 60 >= 40 { -0.25 } else { 0.25 };
        ctx.world.solids.set_velocity(self.lift, Vec2::new(across, up));
        // The walker goes right, over the ledge and under the lift, turns at a wall or the
        // water, and jumps now and then.
        let turn = ctx.rng.chance(0.01);
        if let Some(a) = ctx.actors.get_mut(self.walker) {
            let dir = if a.flip { -1.0 } else { 1.0 };
            a.flip ^= a.hit_wall || turn || (a.contact.liquid > 0.0 && dir > 0.0);
            a.vel.x = if a.flip { -1.1 } else { 1.1 };
            if a.on_ground && tick % 45 == 20 {
                a.vel.y = -3.4;
            }
        }
        if let Some(a) = ctx.actors.get_mut(self.swimmer) {
            a.vel.x = if (tick / 80) % 2 == 0 { 0.3 } else { -0.3 };
        }
    }

    fn draw(&self, frame: &mut Frame) {
        frame.camera(Vec2::new(W as f32 / 2.0, H as f32 / 2.0));
    }
}

fn scene() -> HeadlessGame<Scene> {
    let mut cfg = Config::new("side view pin");
    cfg.seed = 6901;
    cfg.max_actors = 16;
    cfg.gfx = GfxConfig { virtual_size: (W, H), guard: 8, max_sprites: 64, max_particles: 256, ..Default::default() };
    HeadlessGame::new(&cfg, 1, Scene::init).unwrap()
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// The bytes of a save's payload, uncompressed: the header carries a checksum of the
/// compressed bytes, which a newer zlib may pack another way.
fn payload(file: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let game_version_len = u16::from_le_bytes([file[32], file[33]]) as usize;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&file[34 + game_version_len..]).read_to_end(&mut out).unwrap();
    out
}

#[test]
fn a_side_view_scene_hashes_and_saves_as_it_did_before_the_top_down_view() {
    let mut h = scene();
    let at = |h: &HeadlessGame<Scene>, id: ActorId| h.engine.actors.get(id).unwrap().pos;
    let (walker, pacer) = (at(&h, h.engine.game.walker), at(&h, h.engine.game.pacer));
    let (mut swam, mut rode, mut jumped) = (false, false, false);
    for _ in 0..TICKS {
        h.step();
        let (game, actors) = (&h.engine.game, &h.engine.actors);
        swam |= actors.get(game.swimmer).unwrap().contact.liquid > 0.5;
        let (rider, lift) = (actors.get(game.rider).unwrap(), h.engine.world.solids.get(game.lift).unwrap());
        rode |= rider.on_ground && rider.pos.y as i32 == lift.pos.y && rider.pos.x > 80.0;
        jumped |= actors.get(game.walker).unwrap().vel.y < -2.0;
    }
    assert!(h.engine.scripts.take_errors().is_empty());
    assert!(swam, "the swimmer was never in the water");
    assert!(rode, "the lift never carried its rider");
    assert!(jumped, "the walker never jumped");
    assert_ne!(at(&h, h.engine.game.walker), walker, "the walker never moved");
    assert_ne!(at(&h, h.engine.game.pacer), pacer, "the Lua actor never moved");
    assert!(!h.engine.world.solid_point(Vec2::new(20.0, 34.0)), "the sand never fell");

    let hash = h.engine.state_hash();
    let digest = fnv1a(&payload(&h.engine.save_world_cpu().unwrap().to_bytes().unwrap()));
    println!("STATE_HASH {hash:#018x}  SAVE_DIGEST {digest:#018x}");
    assert_eq!(format!("{hash:#018x}"), format!("{STATE_HASH:#018x}"), "the state hash of a side-view scene changed");
    assert_eq!(format!("{digest:#018x}"), format!("{SAVE_DIGEST:#018x}"), "the World Save of a side-view scene changed");
}

#[test]
fn the_pinned_scene_runs_the_same_twice() {
    let (mut a, mut b) = (scene(), scene());
    for tick in 0..TICKS {
        a.step();
        b.step();
        assert_eq!(a.engine.state_hash(), b.engine.state_hash(), "two runs of the scene differ at tick {tick}");
    }
}
