//! The world moves by its own clock (SPEC.md section 6): every step that moves the
//! world is given `Time::world_ticks`, which stands still while the world is held, so how
//! long a game holds the world (`Time::pause_world`) does not change how it moves afterwards.
//! A held world is then the same world when it goes on, and a recording, a rewind or a World
//! Save across a hold goes on as the original did.

use voidlith::headless::HeadlessGame;
use voidlith::input::InputLog;
use voidlith::prelude::*;
use voidlith::save::WorldSave;
use voidlith::sim::weather::{Climate, Readings, WeatherState};
use voidlith::sim::{Rewind, StateHash};
use voidlith::world::terrain::FragmentSettings;
use voidlith::world::tilemap::{LayerDesc, TileAnimation, TileFrame, encode_cell};

const ROCK: [u8; 4] = [90, 80, 70, 255];
const SAND: [u8; 4] = [220, 190, 110, 255];
const WATER: [u8; 4] = [40, 110, 220, 255];
const WOOD: [u8; 4] = [120, 84, 50, 255];
const LAVA: [u8; 4] = [240, 90, 20, 255];

/// The world is held in the tick its clock reads this, from the next tick on.
const HOLD_AT: u64 = 10;
/// The blasts go off in the tick the world's clock reads this, after the hold.
const BLAST_AT: u64 = 12;
/// How many ticks the world moves after the blasts before the worlds are compared.
const MOVING: u64 = 120;
/// The holds compared: none, and a hold of each of these many ticks.
const HOLDS: [u32; 5] = [0, 1, 2, 7, 30];

type Scene = fn(u32, u32) -> Option<([u8; 4], Material)>;

/// A slab of rock hanging from the top edge by a stem at x 210, which the second blast cuts,
/// so that it comes loose as a Fragment and falls.
fn slab(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (190..230, 20..30) | (210, 0..20) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

fn sand_and_water(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 120..) => Some((ROCK, Material::Rock)),
        (0..80, 60..120) => Some((SAND, Material::Sand)),
        (80..180, 90..120) => Some((WATER, Material::Water)),
        _ => slab(x, y),
    }
}

fn wood_and_lava(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 120..) => Some((ROCK, Material::Rock)),
        (40..120, 70..120) => Some((WOOD, Material::Wood)),
        (120..200, 105..120) => Some((LAVA, Material::Lava)),
        _ => slab(x, y),
    }
}

/// Holds the world for `hold` ticks once its clock reads `HOLD_AT`, and sets off a blast in
/// the middle of the scene and one through the slab's stem once it reads `BLAST_AT`. It
/// decides by the world's clock, so every run blasts the same world.
#[derive(Clone)]
struct Held {
    hold: u32,
    left: u32,
    blast: (Vec2, f32, u8),
}

impl Held {
    fn init(ctx: &mut Ctx, scene: Scene, blast: (Vec2, f32, u8), hold: u32) -> Self {
        ctx.world.keep_edits(400_000);
        let t = ctx.world.create_terrain(256, 128, Vec2::ZERO, 10);
        t.generate_materials(scene);
        t.set_fragments(Some(FragmentSettings::default()));
        Held { hold, left: 0, blast }
    }

    /// Holds and lets go: `hold` ticks are held, counting the one `pause_world(false)` is
    /// called in, since a tick is held or not from its start.
    fn hold_and_let_go(&mut self, ctx: &mut Ctx) -> bool {
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                ctx.time.pause_world(false);
            }
            return true;
        }
        if ctx.time.world_paused() {
            return true;
        }
        if ctx.time.world_ticks() == HOLD_AT && self.hold > 0 {
            self.left = self.hold;
            self.hold = 0;
            ctx.time.pause_world(true);
        }
        false
    }
}

impl Game for Held {
    fn update(&mut self, ctx: &mut Ctx) {
        if self.hold_and_let_go(ctx) {
            return;
        }
        if ctx.time.world_ticks() == BLAST_AT {
            let t = ctx.world.terrain.as_mut().unwrap();
            let (at, radius, heat) = self.blast;
            t.explode(at, radius, heat, |_| {});
            t.explode(Vec2::new(210.5, 10.0), 2.0, 0, |_| {});
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn config() -> Config {
    let mut cfg = Config::new("world clock");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 4096, max_particles: 4096, ..Default::default() };
    cfg
}

/// Everything in the state hash but the clocks: what decides how the world goes on.
fn world_hash<G: Game>(h: &HeadlessGame<G>) -> u64 {
    let e = &h.engine;
    let mut hash = StateHash::new();
    e.rng.hash_into(&mut hash);
    e.actors.hash_into(&mut hash);
    e.lights.hash_into(&mut hash);
    e.fx.hash_into(&mut hash);
    e.weather.hash_into(&mut hash);
    if let Some(t) = &e.world.terrain {
        t.hash_into(&mut hash);
    }
    for map in &e.world.tilemaps {
        map.hash_into(&mut hash);
    }
    e.world.solids.hash_into(&mut hash);
    e.world.waves.hash_into(&mut hash);
    hash.finish()
}

/// Every pixel of the terrain, its four bytes and its material.
fn picture<G: Game>(h: &HeadlessGame<G>) -> Vec<([u8; 4], Option<Material>)> {
    let t = h.engine.world.terrain.as_ref().unwrap();
    let (w, hgt) = t.size();
    (0..hgt as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))).map(|(x, y)| (t.pixel(x, y).unwrap_or([0; 4]), t.material_at(x, y))).collect()
}

/// How a run ended after its hold: the hold, the world hash, the terrain's pixels, and the
/// most pixels in the air and Fragments falling at once on the way.
struct Run {
    hold: u32,
    hash: u64,
    pixels: Vec<([u8; 4], Option<Material>)>,
    most_flying: usize,
    most_fragments: usize,
}

/// Runs `game` with each hold of `HOLDS` until the world has moved `MOVING` ticks past the
/// blasts.
fn after_each_hold<G: Game>(make: impl Fn(u32) -> HeadlessGame<G>) -> Vec<Run> {
    HOLDS
        .iter()
        .map(|&hold| {
            let mut h = make(hold);
            let (mut most_flying, mut most_fragments) = (0, 0);
            while h.engine.time.world_ticks() < BLAST_AT + MOVING {
                h.step();
                most_flying = most_flying.max(h.engine.world.terrain.as_ref().unwrap().flying().len());
                most_fragments = most_fragments.max(h.engine.world.solids.len());
            }
            assert_eq!(h.engine.time.tick, BLAST_AT + MOVING + hold as u64, "the hold of {hold} ticks held the world that long");
            Run { hold, hash: world_hash(&h), pixels: picture(&h), most_flying, most_fragments }
        })
        .collect()
}

fn held_world_goes_on_as_if_never_held(scene: Scene, blast: (Vec2, f32, u8)) {
    let runs = after_each_hold(|hold| HeadlessGame::new(&config(), 1, move |ctx| Held::init(ctx, scene, blast, hold)).unwrap());
    let never = &runs[0];
    assert!(never.most_flying > 50 && never.most_fragments > 0, "the blasts threw pixels ({}) and cut a Fragment loose ({})", never.most_flying, never.most_fragments);
    for run in &runs[1..] {
        let hold = run.hold;
        let changed = never.pixels.iter().zip(&run.pixels).filter(|(a, b)| a != b).count();
        assert_eq!(changed, 0, "after a hold of {hold} ticks, {changed} pixels differ from the world never held");
        assert_eq!((run.most_flying, run.most_fragments), (never.most_flying, never.most_fragments), "after a hold of {hold} ticks: pixels in the air and Fragments falling");
        assert_eq!(run.hash, never.hash, "after a hold of {hold} ticks the world (fields, flying pixels, Fragments) differs");
    }
}

#[test]
fn sand_and_water_move_on_after_a_hold_as_if_it_had_never_been() {
    held_world_goes_on_as_if_never_held(sand_and_water, (Vec2::new(80.0, 92.0), 10.0, 60));
}

#[test]
fn wood_and_lava_move_on_after_a_hold_as_if_it_had_never_been() {
    held_world_goes_on_as_if_never_held(wood_and_lava, (Vec2::new(120.0, 104.0), 10.0, 200));
}

// ---- Every other step that moves the world: the weather's rain on it, burning actors, the
// waves actors make, and the clock animated tiles are solid by.

/// Frames of the trap tile: solid for 500 ms (30 ticks), open for 500.
const TRAP_FRAME_MS: u32 = 500;

/// A storm over sand, water and wood, its rain falling round the trap where the camera is; an
/// actor on fire beside the wood; an actor walking
/// into the water, which makes waves; and a row of animated tiles that are solid half the
/// time, with an actor standing on them that falls while they are open. The world is held
/// for `hold` ticks once its clock reads `HOLD_AT`, and while `P` is held down in a tick.
#[derive(Clone)]
struct Storm {
    held: Held,
    trap: Option<ActorId>,
    tiles: (Sprite, Sprite),
}

fn storm_scene(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 120..) => Some((ROCK, Material::Rock)),
        (0..60, 80..120) => Some((SAND, Material::Sand)),
        (60..160, 100..120) => Some((WATER, Material::Water)),
        (170..200, 90..120) => Some((WOOD, Material::Wood)),
        _ => None,
    }
}

fn solid_tile_colour() -> [u8; 4] {
    [230, 40, 40, 255]
}

fn open_tile_colour() -> [u8; 4] {
    [40, 230, 40, 255]
}

impl Storm {
    fn init(ctx: &mut Ctx, hold: u32) -> Self {
        let held = Held::init(ctx, storm_scene, (Vec2::new(60.0, 100.0), 8.0, 60), hold);
        ctx.weather.set_climate(Climate::stormy());
        ctx.weather.force(WeatherState::Storm, 1);
        ctx.weather.set_focus(Vec2::new(232.0, 40.0));
        let burner = ctx.actors.spawn(Actor { gravity: 0.0, collides: false, ignores_liquid: true, half_width: 4.0, height: 10.0, flammability: 1.0, ..Actor::at(Vec2::new(165.0, 88.0)) });
        ctx.actors.ignite(burner.unwrap(), 600);
        ctx.actors.spawn(Actor { vel: Vec2::new(0.7, 0.0), half_width: 3.0, height: 6.0, ..Actor::at(Vec2::new(50.0, 70.0)) });
        let tiles = (ctx.gfx.sprite_from_rgba(4, 4, &solid_tile_colour().repeat(16), (0, 0)), ctx.gfx.sprite_from_rgba(4, 4, &open_tile_colour().repeat(16), (0, 0)));
        let trap = Storm::lay_trap(ctx, tiles);
        Storm { held, trap, tiles }
    }

    /// A row of 8 animated tiles at (216, 40) to (248, 44), over nothing, and an actor on it.
    fn lay_trap(ctx: &mut Ctx, (solid, open): (Sprite, Sprite)) -> Option<ActorId> {
        let mut cells = vec![0u32; 8 * 2];
        for x in 0..8 {
            cells[8 + x] = encode_cell(Some(solid), 0, false);
        }
        let index = ctx.world.add_tilemap(Vec2::new(216.0, 36.0), (8, 2), (4, 4), vec![LayerDesc { name: "trap".into(), layer: 10, cells, ..Default::default() }], vec![]);
        let frames = vec![TileFrame { sprite: solid, ms: TRAP_FRAME_MS, solid: true }, TileFrame { sprite: open, ms: TRAP_FRAME_MS, solid: false }];
        ctx.world.animate_tiles(index, &[TileAnimation { tile: solid, frames }]);
        ctx.actors.spawn(Actor { half_width: 2.0, height: 4.0, ..Actor::at(Vec2::new(232.0, 39.0)) })
    }
}

impl Game for Storm {
    fn update(&mut self, ctx: &mut Ctx) {
        if ctx.input.key_pressed(Key::P) {
            let held = ctx.time.world_paused();
            ctx.time.pause_world(!held);
        }
        if self.held.hold_and_let_go(ctx) {
            return;
        }
        // The actor that fell through the trap is put back on it, so it keeps falling.
        if let Some(a) = self.trap.and_then(|id| ctx.actors.get_mut(id))
            && a.pos.y > 100.0
        {
            (a.pos, a.vel) = (Vec2::new(232.0, 39.0), Vec2::ZERO);
        }
        if ctx.time.world_ticks() == BLAST_AT {
            let t = ctx.world.terrain.as_mut().unwrap();
            t.explode(Vec2::new(60.0, 100.0), 8.0, 60, |_| {});
            t.ignite_circle(Vec2::new(172.0, 92.0), 3.0);
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(232.0, 40.0));
        let _ = self.tiles;
    }
}

fn storm(hold: u32) -> HeadlessGame<Storm> {
    HeadlessGame::new(&config(), 1, move |ctx| Storm::init(ctx, hold)).unwrap()
}

#[test]
fn the_weather_fire_waves_and_animated_tiles_move_on_after_a_hold_as_if_it_had_never_been() {
    let runs = after_each_hold(storm);
    let lights: Vec<_> = HOLDS
        .iter()
        .map(|&hold| {
            let mut h = storm(hold);
            while h.engine.time.world_ticks() < BLAST_AT + MOVING {
                h.step();
            }
            if hold == 0 {
                assert!(h.engine.weather.readings().rain > 0.5, "it rains");
                assert!(!h.engine.world.waves.is_empty(), "the walker makes waves");
            }
            h.engine.light_at(Vec2::new(100.0, 60.0))
        })
        .collect();
    for (k, run) in runs.iter().enumerate().skip(1) {
        assert_eq!(run.hash, runs[0].hash, "after a hold of {} ticks the world differs from the one never held", run.hold);
        assert_eq!(lights[k], lights[0], "after a hold of {} ticks, light_at reads the same", run.hold);
    }
}

/// What makes a session that never holds the world go exactly as before: each
/// step that moved the world by `tick` now moves it by `world_ticks()`, and the two are equal at
/// every tick of such a session, through hit-stop and rewinds. (A golden sequence of state
/// hashes is not kept: the weather's day clock and the screen shake call the platform's `sin`
/// and `cos`, so the hashes may differ between platforms. SPEC.md 19.5.)
#[test]
fn a_session_never_held_moves_its_world_by_the_tick() {
    let mut h = storm(0);
    let mut ring = Rewind::new(300);
    for frame in 0..200u64 {
        h.engine.record(&mut ring);
        if frame == 40 {
            h.engine.time.hitstop(6);
        }
        h.step();
        assert_eq!(h.engine.time.world_ticks(), h.engine.time.tick, "at frame {frame}");
    }
    assert!(h.engine.time.tick < 200, "hit-stop held the tick too");
    assert_eq!(h.engine.rewind(&mut ring, 60), Ok(60));
    for frame in 0..50 {
        h.step();
        assert_eq!(h.engine.time.world_ticks(), h.engine.time.tick, "after the rewind, at frame {frame}");
    }
}

/// A clouded sky with no lightning of its own, and a ground strike the game calls down once the
/// world's clock reads `BLAST_AT`, after a hold of `hold` ticks.
#[derive(Clone)]
struct Strike {
    held: Held,
}

impl Game for Strike {
    fn update(&mut self, ctx: &mut Ctx) {
        if !self.held.hold_and_let_go(ctx) && ctx.time.world_ticks() == BLAST_AT {
            ctx.weather.strike(Vec2::new(100.0, 0.0));
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

#[test]
fn light_at_sees_a_strike_made_after_a_hold() {
    let strike = |hold: u32| {
        HeadlessGame::new(&config(), 1, move |ctx| {
            let held = Held::init(ctx, sand_and_water, (Vec2::ZERO, 0.0, 0), hold);
            ctx.weather.set(Readings { cover: 0.5, ..Default::default() });
            Strike { held }
        })
        .unwrap()
    };
    // The light at a point away from the strike, from the tick before it to 30 ticks after.
    let lights = |hold: u32| {
        let mut h = strike(hold);
        let mut lights = Vec::new();
        while h.engine.time.world_ticks() < BLAST_AT + 30 {
            h.step();
            let w = h.engine.time.world_ticks();
            if w >= BLAST_AT {
                if w == BLAST_AT + 1 {
                    assert!(h.engine.renderer.flash_level(w) > 0.5, "after a hold of {hold} ticks the strike's flash is live at the world's tick {w}");
                }
                lights.push(h.engine.light_at(Vec2::new(20.0, 40.0)));
            }
        }
        lights
    };
    let never = lights(0);
    assert!(never[1].r > never[0].r, "the strike lights the world: {:?} then {:?}", never[0], never[1]);
    for hold in HOLDS[1..].iter().copied() {
        assert_eq!(lights(hold), never, "after a hold of {hold} ticks, light_at reads the strike as it does with no hold");
    }
}

/// Where the trap's middle tile is in the final image, which the camera centres on (232, 40).
fn trap_pixel(img: &(u32, u32, Vec<u8>)) -> [u8; 3] {
    let (w, h, px) = img;
    let (x, y) = (w / 2 + 2, h / 2 + 1);
    let i = ((y * w + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2]]
}

/// Steps `h` once, with P down or not, and checks that the trap is drawn in the frame it is
/// solid by.
fn step_and_compare(h: &mut HeadlessGame<Storm>, p: bool) {
    h.engine.input.set_key(Key::P, p);
    h.step();
    let solid = h.engine.world.solid_point(Vec2::new(233.0, 41.0));
    let [r, g, _] = trap_pixel(&h.engine.renderer.read_final());
    assert!(r != g, "the trap is drawn: {r} {g}");
    let (tick, w) = (h.engine.time.tick, h.engine.time.world_ticks());
    assert_eq!(r > g, solid, "at tick {tick} (world tick {w}) the trap is drawn {} but {}", if r > g { "solid" } else { "open" }, if solid { "solid" } else { "open" });
}

#[test]
fn an_animated_tile_is_drawn_in_the_frame_it_is_solid_by_at_every_tick() {
    // Moving, and through a hold of 45 ticks from world tick 10, with no rain over the trap.
    let mut h = calm(45);
    for _ in 0..200 {
        step_and_compare(&mut h, false);
    }
    // The trap changes frame every 30 ticks of the world's clock: held for 3 ticks at each
    // world tick round the changes at 30 and 60, so on both sides of each.
    for at in (28..34).chain(58..64) {
        let mut h = calm(0);
        while h.engine.time.world_ticks() < at {
            step_and_compare(&mut h, false);
        }
        step_and_compare(&mut h, true);
        for _ in 0..3 {
            step_and_compare(&mut h, false);
            assert_eq!((h.engine.time.world_paused(), h.engine.time.world_ticks()), (true, at + 1), "held");
        }
    }
}

// ---- Recordings, rewinds and World Saves across a hold.

/// What a player does: holds the world with P at frame 30 and lets go at frame 47.
fn press(h: &mut HeadlessGame<Storm>, frame: u32) {
    h.engine.input.set_key(Key::P, frame == 30 || frame == 47);
}

#[test]
fn a_recording_with_a_hold_replays_to_the_same_hash_at_every_frame() {
    let mut h = storm(7);
    h.engine.record_input(512);
    let mut hashes = Vec::new();
    for frame in 0..200 {
        press(&mut h, frame);
        h.step();
        hashes.push(h.engine.state_hash());
    }
    assert!(h.engine.time.world_ticks() + 20 < h.engine.time.tick, "the world was held: by the schedule and by P");
    let log = h.engine.stop_recording().unwrap();
    let mut replay = storm(7);
    replay.engine.play_input(InputLog::from_bytes(&log.to_bytes()).unwrap());
    for (frame, expected) in hashes.iter().enumerate() {
        replay.step();
        assert_eq!(replay.engine.state_hash(), *expected, "at frame {frame}");
    }
}

#[test]
fn a_rewind_across_a_hold_replays_to_the_same_hash() {
    let mut h = storm(7);
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for frame in 0..200 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        press(&mut h, frame);
        h.step();
    }
    // Back to before the scheduled hold, and on again through both holds.
    assert_eq!(h.engine.rewind(&mut ring, 5), Ok(5));
    assert_eq!(h.engine.state_hash(), seen[5]);
    assert_eq!(h.engine.time.world_ticks(), 5, "the world's clock went back too");
    for (frame, expected) in seen.iter().enumerate().skip(6) {
        press(&mut h, frame as u32 - 1);
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "after the rewind, at frame {frame}");
    }
}

/// The storm's world without the weather, so that no rain is drawn over the trap.
fn calm(hold: u32) -> HeadlessGame<Storm> {
    HeadlessGame::new(&config(), 1, move |ctx| {
        let storm = Storm::init(ctx, hold);
        ctx.weather.off();
        storm
    })
    .unwrap()
}

// ---- Rain over the trap: the kept sky line and animated tiles.

#[test]
fn a_rewind_of_rain_over_animated_tiles_replays_to_the_same_hash() {
    let mut h = storm(0);
    let mut ring = Rewind::new(300);
    let mut seen = Vec::new();
    for _ in 0..100 {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert!(h.engine.weather.readings().rain > 0.5, "it rains");
    assert_eq!(h.engine.rewind(&mut ring, 5), Ok(5));
    for (frame, expected) in seen.iter().enumerate().skip(6) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "after the rewind, at frame {frame}");
    }
}

/// Saved while the trap is open, from a session whose sky line was made while it was solid.
#[test]
fn a_world_save_of_rain_over_animated_tiles_goes_on_as_the_original() {
    let mut h = storm(0);
    for _ in 0..45 {
        h.step();
    }
    assert!(!h.engine.world.solid_point(Vec2::new(233.0, 41.0)), "the trap is open");
    let save = h.engine.save_world().unwrap();
    let mut loaded = storm(0);
    loaded.engine.load_world(&save).unwrap();
    assert_eq!(loaded.engine.state_hash(), h.engine.state_hash());
    for frame in 45..200 {
        h.step();
        loaded.step();
        assert_eq!(loaded.engine.state_hash(), h.engine.state_hash(), "at frame {frame}");
    }
}

#[test]
fn a_world_save_made_after_a_hold_goes_on_as_the_original() {
    let mut h = storm(7);
    for frame in 0..60 {
        press(&mut h, frame);
        h.step();
    }
    let (tick, world) = (h.engine.time.tick, h.engine.time.world_ticks());
    assert!(world + 20 < tick, "the world was held");
    let save = h.engine.save_world().unwrap();
    let mut loaded = storm(0);
    loaded.engine.load_world(&save).unwrap();
    assert_eq!((loaded.engine.time.tick, loaded.engine.time.world_ticks()), (tick, world), "the save keeps both clocks");
    assert_eq!(loaded.engine.state_hash(), h.engine.state_hash());
    for frame in 60..200 {
        press(&mut h, frame);
        press(&mut loaded, frame);
        h.step();
        loaded.step();
        assert_eq!(loaded.engine.state_hash(), h.engine.state_hash(), "at frame {frame}");
        assert_eq!(loaded.engine.world.solid_point(Vec2::new(233.0, 41.0)), h.engine.world.solid_point(Vec2::new(233.0, 41.0)), "the trap at frame {frame}");
    }
}



// ---- A rewind or a World Save where the sky line moved, with no tile map at all.

/// A storm over flat rock with a pillar at x 120 and no tile map; in `Climate::wintry` its
/// snow lies on the rock and moves the sky line. With `blast_at`, the game blasts the top
/// of the pillar, the highest ground, when the world's clock reads it.
#[derive(Clone)]
struct Squall {
    blast_at: Option<u64>,
}

fn squall_scene(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    match (x, y) {
        (_, 100..) | (116..124, 60..) => Some((ROCK, Material::Rock)),
        _ => None,
    }
}

impl Game for Squall {
    fn update(&mut self, ctx: &mut Ctx) {
        if Some(ctx.time.world_ticks()) == self.blast_at {
            ctx.world.terrain.as_mut().unwrap().explode(Vec2::new(120.0, 62.0), 6.0, 0, |_| {});
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(128.0, 64.0));
    }
}

fn squall(climate: Climate, blast_at: Option<u64>) -> HeadlessGame<Squall> {
    HeadlessGame::new(&config(), 1, move |ctx| {
        ctx.world.keep_edits(400_000);
        ctx.world.create_terrain(256, 128, Vec2::ZERO, 10).generate_materials(squall_scene);
        ctx.weather.set_climate(climate);
        ctx.weather.force(WeatherState::Storm, 1);
        ctx.weather.set_focus(Vec2::new(128.0, 64.0));
        Squall { blast_at }
    })
    .unwrap()
}

/// Records `frames` frames, rewinds to frame 5, checks the rewound world with `rewound`, and
/// steps on, the state hash at each frame the same as the first time. Returns the game as it ends.
fn rewinds_to_the_same_hash<G: Game>(mut h: HeadlessGame<G>, frames: usize, rewound: impl Fn(&HeadlessGame<G>)) -> HeadlessGame<G> {
    let mut ring = Rewind::new(frames);
    let mut seen = Vec::new();
    for _ in 0..frames {
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 5), Ok(5));
    assert_eq!(h.engine.state_hash(), seen[5]);
    rewound(&h);
    for (frame, expected) in seen.iter().enumerate().skip(6) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "after the rewind, at frame {frame}");
    }
    h
}

#[test]
fn a_rewind_of_a_snowstorm_with_no_tile_map_replays_to_the_same_hash() {
    let h = rewinds_to_the_same_hash(squall(Climate::wintry(), None), 300, |_| {});
    let t = h.engine.world.terrain.as_ref().unwrap();
    let snow = (0..256).flat_map(|x| (0..128).map(move |y| (x, y))).filter(|&(x, y)| t.material_at(x, y) == Some(Material::Snow)).count();
    assert!(snow > 100, "snow lies on the rock: {snow} pixels");
}

#[test]
fn a_rewind_past_a_blast_of_the_highest_ground_replays_to_the_same_hash() {
    let _ = rewinds_to_the_same_hash(squall(Climate::stormy(), Some(50)), 100, |h| {
        // The pillar is whole again, and the sky ends on its top, not in the crater.
        assert!(!h.engine.world.exposed(Vec2::new(120.5, 63.0)), "inside the pillar, before the next tick");
        assert_eq!(h.engine.world.sky_y(120.5), 60.0);
    });
}


/// Carves the top off the pillar between two ticks, as a game's tool or an editor may.
fn carve_between_ticks(h: &mut HeadlessGame<Squall>) {
    h.engine.world.terrain.as_mut().unwrap().carve_circle(Vec2::new(120.0, 62.0), 6.0, |_| {});
}

/// Blasts the top off the pillar between two ticks: the blast waits for the
/// next tick to push the waves and the fluid.
fn explode_between_ticks(h: &mut HeadlessGame<Squall>) {
    h.engine.world.terrain.as_mut().unwrap().explode(Vec2::new(120.0, 62.0), 6.0, 0, |_| {});
}

/// The blasts the next tick shows in the fluid.
fn fluid_blasts(h: &HeadlessGame<Squall>) -> Vec<(Vec2, f32)> {
    h.engine.world.terrain.as_ref().unwrap().fluid_blasts().map(|b| (b.pos, b.radius)).collect()
}

/// Steps 40 frames, makes `edit` between two ticks, saves the world to a file's bytes and
/// loads it into a fresh game, which then goes on as the original, frame by frame.
fn world_save_after_an_edit_between_ticks_goes_on_as_the_original(edit: fn(&mut HeadlessGame<Squall>)) {
    let mut h = squall(Climate::stormy(), None);
    for _ in 0..40 {
        h.step();
    }
    edit(&mut h);
    let save = WorldSave::from_bytes(&h.engine.save_world().unwrap().to_bytes().unwrap()).unwrap();
    let mut loaded = squall(Climate::stormy(), None);
    loaded.engine.load_world(&save).unwrap();
    assert_eq!(loaded.engine.state_hash(), h.engine.state_hash());
    assert_eq!(fluid_blasts(&loaded), fluid_blasts(&h), "the blasts the next tick shows in the fluid");
    for frame in 40..200 {
        h.step();
        loaded.step();
        assert_eq!(loaded.engine.state_hash(), h.engine.state_hash(), "at frame {frame}");
    }
}

/// Records 200 frames with `edit` made between two ticks before frame 40, rewinds to frame
/// 40 and steps on, the state hash at each frame the same as the first time.
fn rewind_after_an_edit_between_ticks_replays_to_the_same_hash(edit: fn(&mut HeadlessGame<Squall>)) {
    let mut h = squall(Climate::stormy(), None);
    let mut ring = Rewind::new(200);
    let mut seen = Vec::new();
    let mut blasts_at_40 = Vec::new();
    for frame in 0..200 {
        if frame == 40 {
            edit(&mut h);
            blasts_at_40 = fluid_blasts(&h);
        }
        h.engine.record(&mut ring);
        seen.push(h.engine.state_hash());
        h.step();
    }
    assert_eq!(h.engine.rewind(&mut ring, 40), Ok(40));
    assert_eq!(h.engine.state_hash(), seen[40]);
    assert_eq!(fluid_blasts(&h), blasts_at_40, "the blasts the next tick shows in the fluid");
    for (frame, expected) in seen.iter().enumerate().skip(41) {
        h.step();
        assert_eq!(h.engine.state_hash(), *expected, "after the rewind, at frame {frame}");
    }
}

#[test]
fn a_world_save_made_after_an_edit_between_ticks_goes_on_as_the_original() {
    world_save_after_an_edit_between_ticks_goes_on_as_the_original(carve_between_ticks);
}

#[test]
fn a_rewind_to_a_snapshot_taken_after_an_edit_between_ticks_replays_to_the_same_hash() {
    rewind_after_an_edit_between_ticks_replays_to_the_same_hash(carve_between_ticks);
}

#[test]
fn a_world_save_made_after_a_blast_between_ticks_goes_on_as_the_original() {
    world_save_after_an_edit_between_ticks_goes_on_as_the_original(explode_between_ticks);
}

#[test]
fn a_rewind_to_a_snapshot_taken_after_a_blast_between_ticks_replays_to_the_same_hash() {
    rewind_after_an_edit_between_ticks_replays_to_the_same_hash(explode_between_ticks);
}

#[test]
fn a_blast_waiting_for_the_next_tick_is_in_the_state_hash() {
    let (mut blasted, mut calm) = (squall(Climate::stormy(), None), squall(Climate::stormy(), None));
    for _ in 0..40 {
        blasted.step();
        calm.step();
    }
    // In the air above the rain's highest water, out of reach of every pixel, so the blast
    // moves nothing until the next tick turns it into a wave.
    let t = blasted.engine.world.terrain.as_ref().unwrap();
    let (x, y) = (0..128).flat_map(|y| (0..256).map(move |x| (x, y))).find(|&(x, y)| t.material_at(x, y) == Some(Material::Water)).expect("rain has pooled by frame 40");
    blasted.engine.world.terrain.as_mut().unwrap().explode(Vec2::new(x as f32 + 0.5, y as f32 - 8.0), 6.0, 0, |_| {});
    assert_eq!(picture(&blasted), picture(&calm), "the blast moved no pixel");
    assert_ne!(blasted.engine.state_hash(), calm.engine.state_hash(), "a blast waiting for the next tick");
    blasted.step();
    calm.step();
    assert_ne!(world_hash(&blasted), world_hash(&calm), "the blast made a wave in the next tick");
}

#[test]
fn a_blast_whose_center_or_radius_is_not_finite_makes_nothing_and_the_world_still_loads() {
    let mut h = squall(Climate::stormy(), None);
    for _ in 0..40 {
        h.step();
    }
    let (hash, blasts) = (h.engine.state_hash(), fluid_blasts(&h));
    let t = h.engine.world.terrain.as_mut().unwrap();
    for (center, radius) in [(Vec2::new(f32::NAN, 62.0), 6.0), (Vec2::new(120.0, f32::INFINITY), 6.0), (Vec2::new(120.0, 62.0), f32::NAN), (Vec2::new(120.0, 62.0), f32::INFINITY)] {
        assert_eq!(t.explode(center, radius, 200, |_| {}), 0, "a blast at {center} of radius {radius} threw nothing");
    }
    assert_eq!(h.engine.state_hash(), hash, "the terrain and the blasts waiting for the next tick are as before");
    assert_eq!(fluid_blasts(&h), blasts, "no blast waits for the next tick");
    let save = WorldSave::from_bytes(&h.engine.save_world().unwrap().to_bytes().unwrap()).unwrap();
    let mut loaded = squall(Climate::stormy(), None);
    loaded.engine.load_world(&save).expect("the world saved after them loads");
    assert_eq!(loaded.engine.state_hash(), hash);
}

#[test]
fn between_tick_explode_matches_uninterrupted_run_across_rewind_and_world_save() {
    const WATER: [u8; 4] = [40, 110, 220, 255];
    const SAND: [u8; 4] = [210, 185, 110, 255];
    const POWDER: [u8; 4] = [60, 58, 64, 255];

    let build = || {
        HeadlessGame::new(&config(), 1, |ctx| {
            ctx.gfx.settings.fluid = Some(Default::default());
            ctx.world.keep_edits(400_000);
            ctx.world.create_terrain(256, 128, Vec2::ZERO, 10).generate_materials(|x, y| match (x, y) {
                (_, 100..) | (0..4, 70..) | (252.., 70..) => Some((ROCK, Material::Rock)),
                (20..100, 84..100) => Some((WATER, Material::Water)),
                (110..150, 84..100) => Some((SAND, Material::Sand)),
                (170..186, 92..100) => Some((POWDER, Material::Powder)),
                _ => None,
            });
            Squall { blast_at: None }
        })
        .unwrap()
    };

    let mut uninterrupted = build();
    let mut rewound = build();
    let mut ring = Rewind::new(120);
    for _ in 0..16 {
        uninterrupted.step();
        rewound.engine.record(&mut ring);
        rewound.step();
    }
    assert_eq!(rewound.engine.state_hash(), uninterrupted.engine.state_hash());

    let air_blast = (Vec2::new(60.0, 78.0), 6.0);
    let sand_blast = (Vec2::new(130.0, 88.0), 5.0);
    for h in [&mut uninterrupted, &mut rewound] {
        let t = h.engine.world.terrain.as_mut().unwrap();
        assert_eq!(t.explode(air_blast.0, air_blast.1, 0, |_| {}), 0);
        assert!(t.explode(sand_blast.0, sand_blast.1, 80, |_| {}) > 0);
    }

    let capture_tick = uninterrupted.engine.time.tick;
    let capture_hash = uninterrupted.engine.state_hash();
    let capture_blasts = fluid_blasts(&uninterrupted);
    assert_eq!(capture_blasts, vec![air_blast, sand_blast]);

    // Capture both a Rewind ring snapshot and a full CPU+GPU World Save (.vlsave bytes).
    rewound.engine.record(&mut ring);
    let save_bytes = uninterrupted.engine.save_world().unwrap().to_bytes().unwrap();

    // Advance the uninterrupted reference run and record bit-exact hashes.
    let mut expected_hashes = Vec::new();
    for tick in 0..48 {
        uninterrupted.step();
        if tick == 0 {
            assert!(!uninterrupted.engine.world.waves.is_empty(), "pending blast must emit Wave Impulse on next tick");
        }
        expected_hashes.push(uninterrupted.engine.state_hash());
    }

    // Advance `rewound` past the snapshot and detonate powder so live `terrain.blasts()` is
    // non-empty before rewinding back to the between-tick blast snapshot.
    rewound.step();
    assert!(rewound.engine.world.terrain.as_mut().unwrap().ignite_circle(Vec2::new(178.0, 96.0), 4.0) > 0);
    rewound.step();
    assert!(!rewound.engine.world.terrain.as_ref().unwrap().blasts().is_empty());

    assert_eq!(rewound.engine.rewind(&mut ring, capture_tick), Ok(capture_tick));
    assert_eq!(rewound.engine.state_hash(), capture_hash);
    assert!(rewound.engine.world.terrain.as_ref().unwrap().blasts().is_empty(), "rewind must clear post-snapshot powder blasts");
    assert_eq!(fluid_blasts(&rewound), capture_blasts);
    for (tick, &expected) in expected_hashes.iter().enumerate() {
        rewound.step();
        assert_eq!(rewound.engine.state_hash(), expected, "rewind diverged at tick {tick}");
    }

    // Load the full CPU+GPU World Save into a fresh HeadlessGame and verify parity.
    let save = WorldSave::from_bytes(&save_bytes).unwrap();
    let mut loaded = build();
    loaded.engine.load_world(&save).unwrap();
    assert_eq!(loaded.engine.state_hash(), capture_hash);
    assert!(loaded.engine.world.terrain.as_ref().unwrap().blasts().is_empty());
    assert_eq!(fluid_blasts(&loaded), capture_blasts);
    for (tick, &expected) in expected_hashes.iter().enumerate() {
        loaded.step();
        assert_eq!(loaded.engine.state_hash(), expected, "World Save diverged at tick {tick}");
    }
}
