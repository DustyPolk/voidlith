//! Actors that burn (SPEC.md section 15.4): an actor with flammability
//! catches fire from burning terrain, from heat, from lava and from `ignite`, and goes out
//! in water, in rain under open sky, when its time is up and from `extinguish`. Its fire is
//! in the state hash, so a recorded session replays exactly.

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::materials::MaterialDef;
use voidlith::sim::actors::{PutOut, Sensed, SensedEvent};
use voidlith::sim::weather::Readings;

const ROCK: [u8; 4] = [90, 80, 70, 255];
const GRASS: [u8; 4] = [60, 140, 50, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const OIL: [u8; 4] = [70, 52, 28, 255];
const LAVA: [u8; 4] = [240, 90, 20, 255];

/// The world: a rock floor from row 56; a strip of grass on it at x 8..24 (row 55); a
/// pool of water at x 40..56 and one of oil at x 64..80, rows 40..56; lava at x 88..104,
/// rows 46..56; and a rock roof over x 108..128 at rows 20..24.
fn world(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (8..24, 55) => Some((GRASS, Material::Grass)),
        (40..56, 40..56) => Some((WATER, Material::Water)),
        (64..80, 40..56) => Some((OIL, Material::Oil)),
        (88..104, 46..56) => Some((LAVA, Material::Lava)),
        (108..128, 20..24) => Some((ROCK, Material::Rock)),
        (36..40 | 56..64 | 80..88 | 104..108, 40..56) => Some((ROCK, Material::Rock)),
        (_, 56..) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

/// A game that keeps every fire event Rust sees. On a pressed I it sets actor 0 alight; on
/// a pressed W it moves actor 0 into the water.
#[derive(Clone, Default)]
struct Fires {
    seen: Vec<SensedEvent>,
    actors: Vec<ActorId>,
    /// Flammability of the actors `init` makes: one on the grass and one by the water.
    replay_scene: bool,
}

impl Fires {
    fn init(ctx: &mut Ctx) -> Self {
        let t = ctx.world.create_terrain(128, 64, Vec2::ZERO, 10);
        // Flames that do not burn away, so the grass burns all through a test.
        for flame in [Material::Fire, Material::BurningGrass] {
            let def = *t.material_def(flame);
            t.redefine_material(flame, MaterialDef { burn: 0.0, ..def });
        }
        t.generate_materials(world);
        Fires::default()
    }
}

impl Game for Fires {
    fn update(&mut self, ctx: &mut Ctx) {
        self.seen.extend(ctx.actors.sensed().iter().filter(|e| matches!(e.what, Sensed::Ignited | Sensed::Extinguished(_))));
        if self.replay_scene {
            if ctx.input.key_pressed(Key::I) {
                ctx.actors.ignite(self.actors[0], 400);
            }
            if ctx.input.key_pressed(Key::W) {
                ctx.actors.get_mut(self.actors[0]).unwrap().pos = Vec2::new(48.0, 55.0);
            }
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

impl Fires {
    fn events(&self, actor: ActorId) -> Vec<Sensed> {
        self.seen.iter().filter(|e| e.actor == actor).map(|e| e.what).collect()
    }
}

fn game(seed: u64) -> HeadlessGame<Fires> {
    let mut cfg = Config::new("burning");
    cfg.seed = seed;
    cfg.gfx = GfxConfig { virtual_size: (128, 64), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let mut h = HeadlessGame::new(&cfg, 1, Fires::init).unwrap();
    #[cfg(feature = "lua")]
    {
        h.engine.hot_reload.enabled = false;
    }
    h
}

/// An actor held still with its feet at (x, y), 8 wide and 10 tall.
fn held(x: f32, y: f32, flammability: f32) -> Actor {
    Actor { gravity: 0.0, collides: false, ignores_liquid: true, half_width: 4.0, height: 10.0, flammability, ..Actor::at(Vec2::new(x, y)) }
}

fn steps(h: &mut HeadlessGame<Fires>, n: usize) {
    for _ in 0..n {
        h.step();
    }
}

fn burning(h: &HeadlessGame<Fires>, a: ActorId) -> bool {
    h.engine.actors.get(a).unwrap().burn.burning()
}

#[test]
fn an_actor_catches_from_burning_grass_by_its_flammability_and_never_at_zero() {
    let mut h = game(1);
    h.engine.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(16.0, 55.5), 10.0);
    // Only the flames can set these alight: no heat is enough.
    let keen = h.engine.actors.spawn(Actor { ignition_heat: 255, ..held(12.0, 55.0, 0.2) }).unwrap();
    let never = h.engine.actors.spawn(Actor { ignition_heat: 255, ..held(20.0, 55.0, 0.0) }).unwrap();
    let mut caught = None;
    for tick in 0..120 {
        h.step();
        if caught.is_none() && burning(&h, keen) {
            caught = Some(tick);
        }
    }
    assert!(h.engine.actors.get(keen).unwrap().contact.burning, "it stands in the flames");
    assert!(caught.is_some_and(|t| t > 0), "it caught after a few tries, by chance: tick {caught:?}");
    assert_eq!(h.engine.game.events(keen)[0], Sensed::Ignited);
    assert!(!burning(&h, never) && h.engine.game.events(never).is_empty(), "flammability 0 never burns");
    assert!(!h.engine.actors.ignite(never, 100), "not even when set alight by hand");
    assert_eq!(h.engine.actors.burning().map(|(id, _)| id).collect::<Vec<_>>(), vec![keen]);
}

#[test]
fn an_actor_catches_from_heat_and_from_lava() {
    let mut h = game(1);
    // Rock heated well past 48, the heat it catches at, under its feet.
    for x in [30.5, 18.5] {
        h.engine.world.terrain.as_mut().unwrap().heat_circle(Vec2::new(x, 57.5), 3.0, 120);
    }
    let hot = h.engine.actors.spawn(held(30.0, 57.0, 0.5)).unwrap();
    // Apart, so that the fire cannot pass from one to the other.
    let cold = h.engine.actors.spawn(Actor { ignition_heat: 200, ..held(18.0, 57.0, 0.5) }).unwrap();
    // In the lava, with no heat able to set it alight: the lava does.
    let in_lava = h.engine.actors.spawn(Actor { ignition_heat: 255, ..held(96.0, 54.0, 0.5) }).unwrap();
    h.step();
    assert!(burning(&h, hot), "heat {}", h.engine.actors.get(hot).unwrap().contact.heat);
    assert!(!burning(&h, cold), "below its own ignition heat");
    assert!(burning(&h, in_lava));
    assert_eq!(h.engine.game.events(in_lava), vec![], "the event reaches Rust in the next update");
    h.step();
    assert_eq!(h.engine.game.events(in_lava), vec![Sensed::Ignited]);
    // Lava keeps it burning past its time.
    steps(&mut h, 300);
    assert!(burning(&h, in_lava));
}

#[test]
fn an_actor_goes_out_in_water_and_burns_on_in_oil() {
    let mut h = game(1);
    let wet = h.engine.actors.spawn(held(48.0, 30.0, 1.0)).unwrap();
    let oily = h.engine.actors.spawn(Actor { burn_ticks: 60, ..held(72.0, 30.0, 0.4) }).unwrap();
    assert!(h.engine.actors.ignite(wet, 500) && h.engine.actors.ignite(oily, 60));
    steps(&mut h, 3);
    assert!(burning(&h, wet) && burning(&h, oily));
    // Dropped into the pools.
    h.engine.actors.get_mut(wet).unwrap().pos.y = 55.0;
    h.engine.actors.get_mut(oily).unwrap().pos.y = 55.0;
    steps(&mut h, 2);
    assert!(!burning(&h, wet));
    assert_eq!(h.engine.game.events(wet), vec![Sensed::Ignited, Sensed::Extinguished(PutOut::Liquid(Material::Water))]);
    // In oil it burns fiercely and does not run out.
    steps(&mut h, 200);
    let a = h.engine.actors.get(oily).unwrap();
    assert!(a.burn.burning() && a.burn.strength == 1.0 && a.burn.ticks > 200, "{:?}", a.burn);
}

#[test]
fn rain_puts_out_an_actor_under_open_sky_and_not_one_under_a_roof() {
    let mut h = game(1);
    // A burning actor heats the ground under it, which boils the rain lying there: the steam
    // would put it out as water. Not this test's business.
    h.engine.actors.burn_look.spread_every = 0;
    let open = h.engine.actors.spawn(held(30.0, 55.0, 1.0)).unwrap();
    let roofed = h.engine.actors.spawn(held(118.0, 55.0, 1.0)).unwrap();
    h.engine.actors.ignite(open, 1000);
    h.engine.actors.ignite(roofed, 1000);
    h.engine.weather.set(Readings { cover: 1.0, rain: 0.2, ..Default::default() });
    steps(&mut h, 5);
    assert!(burning(&h, open) && burning(&h, roofed), "drizzle below the threshold puts nothing out");
    h.engine.weather.set(Readings { cover: 1.0, rain: 0.8, ..Default::default() });
    steps(&mut h, 2);
    assert!(!burning(&h, open) && burning(&h, roofed));
    assert_eq!(h.engine.game.events(open), vec![Sensed::Ignited, Sensed::Extinguished(PutOut::Rain)]);
    // In the rain it cannot catch again; set alight by hand, it goes straight out.
    h.engine.actors.ignite(open, 100);
    steps(&mut h, 2);
    assert!(!burning(&h, open));
}

#[test]
fn a_fire_runs_out_after_its_time_or_when_put_out() {
    let mut h = game(1);
    let a = h.engine.actors.spawn(held(30.0, 30.0, 0.6)).unwrap();
    let b = h.engine.actors.spawn(held(10.0, 30.0, 0.6)).unwrap();
    assert!(h.engine.actors.ignite(a, 30));
    assert_eq!(h.engine.actors.get(a).unwrap().burn.strength, 0.6, "it burns as strongly as it is flammable");
    steps(&mut h, 29);
    assert!(burning(&h, a));
    h.step();
    let burn = h.engine.actors.get(a).unwrap().burn;
    assert!(!burn.burning() && burn.ticks == 30, "{burn:?}");
    h.step();
    assert_eq!(h.engine.game.events(a), vec![Sensed::Ignited, Sensed::Extinguished(PutOut::Time)]);
    // `extinguish` on one that burns, and on one that no longer does.
    h.engine.actors.ignite(b, 30);
    assert!(h.engine.actors.ignite(b, 50) && h.engine.actors.get(b).unwrap().burn.ticks_left == 50, "a longer time wins");
    assert!(h.engine.actors.extinguish(b));
    assert!(!h.engine.actors.extinguish(b));
    // Called fires join the other events at the next sensing, so Rust sees them an update later.
    steps(&mut h, 2);
    assert_eq!(h.engine.game.events(b), vec![Sensed::Ignited, Sensed::Extinguished(PutOut::Called)]);
}

/// The replay scene: actor 0 by the water, set alight and then dropped in by keys; actor 1
/// on burning grass, catching by chance.
fn replay_game(seed: u64) -> HeadlessGame<Fires> {
    let mut h = game(seed);
    h.engine.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(16.0, 55.5), 10.0);
    let a = h.engine.actors.spawn(held(48.0, 30.0, 0.5)).unwrap();
    let b = h.engine.actors.spawn(Actor { ignition_heat: 255, ..held(16.0, 55.0, 0.1) }).unwrap();
    h.engine.game.actors = vec![a, b];
    h.engine.game.replay_scene = true;
    h
}

#[test]
fn a_recorded_session_with_burning_actors_replays_to_the_same_hash_every_frame() {
    let mut h = replay_game(7);
    h.engine.record_input(512);
    let mut hashes = Vec::new();
    for frame in 0..240 {
        h.engine.input.set_key(Key::I, frame == 20);
        h.engine.input.set_key(Key::W, frame == 150);
        h.step();
        hashes.push(h.engine.state_hash());
    }
    let (a, b) = (h.engine.game.actors[0], h.engine.game.actors[1]);
    assert_eq!(h.engine.game.events(a), vec![Sensed::Ignited, Sensed::Extinguished(PutOut::Liquid(Material::Water))]);
    assert_eq!(h.engine.game.events(b)[0], Sensed::Ignited, "the one on the grass caught by chance");
    let log = h.engine.stop_recording().unwrap();
    let mut replay = replay_game(7);
    replay.engine.play_input(log);
    for (frame, expected) in hashes.iter().enumerate() {
        replay.step();
        assert_eq!(replay.engine.state_hash(), *expected, "at frame {frame}");
    }
    assert_eq!(replay.engine.game.seen, h.engine.game.seen);
}

#[test]
fn a_rewind_puts_the_fire_back() {
    let mut h = replay_game(3);
    h.engine.world.keep_edits(100_000);
    h.engine.sim.actors.ignite(h.engine.game.actors[0], 100);
    steps(&mut h, 10);
    let snap = h.engine.snapshot();
    let hash = h.engine.state_hash();
    steps(&mut h, 120);
    assert!(!burning(&h, h.engine.game.actors[0]));
    h.engine.restore(&snap).unwrap();
    assert_eq!(h.engine.state_hash(), hash);
    let burn = h.engine.actors.get(h.engine.game.actors[0]).unwrap().burn;
    assert!(burn.burning() && burn.ticks == 10, "{burn:?}");
}

#[cfg(feature = "lua")]
#[test]
fn a_script_sets_its_actor_alight_and_hears_it_catch_and_go_out() {
    let mut h = game(1);
    let src = r#"return {
        spawn = function(self)
            self.flammability = 0.7
            self.vars.lit = 0
            assert(not self.burning)
            assert(world.ignite_actor(self, 20), "it is flammable now")
            assert(self.burning, "and burns at once")
        end,
        ignited = function(self) self.vars.lit += 1 end,
        extinguished = function(self, why)
            assert(why == "time", `went out by {why}`)
            assert(not self.burning)
            self.health = self.burned
        end,
        update = function(self)
            if self.burning then assert(self.burned >= 0) end
        end,
    }"#;
    h.engine.scripts.load_source("torch", src).unwrap();
    let a = h.engine.ctx().spawn_scripted("torch", held(30.0, 30.0, 0.0)).unwrap();
    assert!(burning(&h, a));
    assert_eq!(h.engine.actors.get(a).unwrap().flammability, 0.7);
    steps(&mut h, 25);
    let errors = h.engine.scripts.take_errors();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(h.engine.actors.get(a).unwrap().health, 20.0, "the script heard it go out after 20 ticks");
    // A script puts out another.
    let src = r#"return {
        spawn = function(self) self.flammability = 1 end,
        update = function(self)
            if self.burning then assert(world.extinguish_actor(self)); self.health = 1 end
        end,
    }"#;
    h.engine.scripts.load_source("douser", src).unwrap();
    let b = h.engine.ctx().spawn_scripted("douser", held(10.0, 30.0, 0.0)).unwrap();
    h.step();
    assert!(h.engine.actors.ignite(b, 100));
    steps(&mut h, 2);
    assert!(!burning(&h, b) && h.engine.actors.get(b).unwrap().health == 1.0);
    assert!(h.engine.scripts.take_errors().is_empty());
}
