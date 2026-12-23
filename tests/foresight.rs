//! Foresight (SPEC.md section 6): a film of how the held world would play out
//! if an action happened now.
//!
//! Every test drives a real game through the headless runner and checks what a game author
//! or a tool can observe: the real world after a release, the live state hash, and the one
//! read-only view of the film (`Engine::foresight_film`).
//!
//! - Exact: after a commit the real world plays out as the film showed, tick for tick, in
//!   scenes of sand and water, wood and lava, and rock that breaks into Fragments; for 10
//!   lengths of hold; in worlds already moving; in time bubbles; with tile maps; and both
//!   worlds run on past the film's end.
//! - Complete: a film of doing nothing is the world left alone, from many moments of a world
//!   with everything in it. State missing from the film's copy shows here as a difference.
//! - The first tick, Harmless, and the film's rules.

#![cfg(feature = "foresight")]

use voidlith::engine::foresight::{Action, End, MAX_SPEED, MAX_TICKS, Playback, Tuning};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};
use voidlith::sim::{ActorsSlot, StateHash};
use voidlith::world::fields::Field;
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::world::terrain::FragmentSettings;
use voidlith::world::tilemap::{LayerDesc, TileAnimation, TileFrame, encode_cell};
use voidlith::world::waves::WaveImpulse;
use voidlith::world::{WorldParts, WorldTick, step_world};
use std::collections::BTreeMap;

const ROCK: [u8; 3] = [96, 84, 74];
const SAND: [u8; 3] = [220, 190, 110];
const WATER: [u8; 3] = [40, 110, 220];
const DIRT: [u8; 3] = [110, 80, 52];
const WOOD: [u8; 3] = [124, 84, 48];
const LAVA: [u8; 3] = [240, 96, 24];

const W: u32 = 320;
const H: u32 = 200;

#[derive(Copy, Clone, Debug, PartialEq)]
enum Scene {
    /// A sand bank, and a water tank on a ledge over a floor of dirt.
    SandWater,
    /// A cup of lava over a wooden beam that spans a pit of lava.
    WoodLava,
    /// A rock bridge held at one end over a pool, and a block hanging from the top edge:
    /// Fragment detection is on.
    Bridge,
    /// The bridge scene with a tile map that holds rock (one tile animated), a Moving Solid,
    /// two time bubbles, a kept sky line, a walk map, a material of the game's own, and a
    /// Fragment search too small to finish in a tick.
    Everything,
    /// The canyon the costs are measured in: 1,024 by 512, a bridge, a tank and a sand bank.
    Canyon,
    /// A bed of damp dirt on rock with grass planted in it: the grass grows.
    Meadow,
    /// A level entered from a Tiled map, whose terrain is one of its tile layers.
    Level,
}

/// The map of `Scene::Level`: 48 by 32 pixels of ground.
#[cfg(feature = "tiled")]
const GROUND: &str = "tests/assets/tiled/terrain/ground.tmj";
const GRASS: [u8; 3] = [70, 150, 60];

fn shade(rgb: [u8; 3], x: u32, y: u32) -> [u8; 4] {
    let d = ((x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 13) as i32 - 6;
    let c = |v: u8| (v as i32 + d * 2).clamp(0, 255) as u8;
    [c(rgb[0]), c(rgb[1]), c(rgb[2]), 255]
}

/// The scene, by world pixel. `grit` is the material the heap on the cliff of
/// `Scene::Everything` is made of.
fn pixel(scene: Scene, grit: Material, x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let of = |rgb, material| Some((shade(rgb, x, y), material));
    let (rock, sand, water) = (of(ROCK, Material::Rock), of(SAND, Material::Sand), of(WATER, Material::Water));
    match scene {
        Scene::SandWater => match (x, y) {
            (_, 184..) => rock,
            (_, 180..184) => of(DIRT, Material::Dirt),
            // The tank: a ledge on a pillar, two walls, and the water between them.
            (190..270, 150..156) | (226..234, 156..180) | (190..194, 96..150) | (266..270, 96..150) => rock,
            (194..266, 104..150) => water,
            (16..110, ..180) if y as i32 >= 120 + (x as i32 - 16) * 60 / 94 => sand,
            _ => None,
        },
        Scene::WoodLava => match (x, y) {
            (_, 184..) => rock,
            (96..100, 160..184) | (220..224, 160..184) => rock,
            (100..220, 172..184) => of(LAVA, Material::Lava),
            (90..230, 150..156) | (96..100, 156..160) | (220..224, 156..160) => of(WOOD, Material::Wood),
            // The cup, and the lava in it.
            (130..134, 70..110) | (186..190, 70..110) | (130..190, 106..110) => rock,
            (134..186, 80..106) => of(LAVA, Material::Lava),
            _ => None,
        },
        Scene::Bridge | Scene::Everything => match (x, y) {
            (_, 184..) => rock,
            // The cliff the bridge is held by, the bridge, and the pool's far wall.
            (0..60, 100..184) | (60..210, 100..108) | (250..256, 150..184) => rock,
            (60..250, 168..184) => water,
            // The block that hangs from the top edge by a stem.
            (270..276, 0..50) | (258..288, 50..72) => rock,
            // Sand on the cliff, and two pieces of rock that only the tile map holds.
            (10..50, 84..100) if scene == Scene::Everything => of(SAND, grit),
            (144..160, 48..64) | (165..171, 48..60) if scene == Scene::Everything => rock,
            _ => None,
        },
        Scene::Canyon => match (x, y) {
            (_, 440..) => rock,
            (430..604, 432..440) => of(DIRT, Material::Dirt),
            (350..430, 330..) | (604..700, 330..) | (430..560, 330..340) => rock,
            (604..609, 270..330) | (660..665, 270..330) => rock,
            (609..660, 283..330) => water,
            (430..520, _) if y as i32 >= 390 + (x as i32 - 430) * 50 / 90 => sand,
            _ => None,
        },
        Scene::Meadow => match (x, y) {
            (_, 184..) => rock,
            (40 | 100 | 160 | 220 | 280, 172) => of(GRASS, Material::Grass),
            (20..300, 172..184) => of(DIRT, Material::Dirt),
            _ => None,
        },
        // Its terrain is the map's.
        Scene::Level => None,
    }
}

/// Two aims for each scene, with different outcomes.
fn aims(scene: Scene) -> [IVec2; 2] {
    match scene {
        // The tank's wall, and the sand bank.
        Scene::SandWater => [IVec2::new(192, 140), IVec2::new(60, 160)],
        // The cup's floor, and the beam.
        Scene::WoodLava => [IVec2::new(160, 108), IVec2::new(120, 153)],
        // The bridge's root, and the hanging block's stem.
        Scene::Bridge | Scene::Everything => [IVec2::new(66, 104), IVec2::new(273, 30)],
        Scene::Canyon => [IVec2::new(433, 335), IVec2::new(606, 322)],
        // Two places in the bed.
        Scene::Meadow => [IVec2::new(130, 176), IVec2::new(250, 176)],
        Scene::Level => [IVec2::new(24, 18), IVec2::new(8, 22)],
    }
}

/// The action: a blast at the aim.
fn blast(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), 9.0, 140, |_| {});
    }
}

/// A smaller blast: another action at the same aim.
fn small_blast(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), 4.0, 40, |_| {});
    }
}

/// The blast, a discharge into the pool, and the tile map's tiles taken away, so that the
/// rock they held falls: an action that changes charge and tile cells too. Its blast is
/// smaller while the animated tile is solid, so it reads the tiles' clock.
fn rework(world: &mut World, aim: &IVec2, _: &Tuning) {
    let radius = if world.solid_point(Vec2::new(172.0, 44.0)) { 6.0 } else { 9.0 };
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), radius, 140, |_| {});
        t.discharge(Vec2::new(150.0, 172.0), 220);
        // Cut into the rock under the tiles, so that Fragment detection looks at it.
        t.carve_circle(Vec2::new(152.0, 62.0), 3.0, |_| {});
        t.carve_circle(Vec2::new(168.0, 58.0), 2.0, |_| {});
    }
    if let Some(map) = world.tilemaps.first_mut() {
        for tx in 0..2 {
            map.set_cell(0, tx, 0, 0);
        }
    }
}

/// What a developer tries on the film's copy: other rows of the material table, other
/// Fragment and blast settings, the materials moving twice a tick, a blast, and the tiles gone. A film of another action
/// after it must show none of this.
fn retune(world: &mut World, aim: &IVec2, tuning: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        if let Some(grit) = t.material_named("grit") {
            t.redefine_material(grit, MaterialDef { stands: 1, ..MaterialDef::new("grit", Phase::Powder, 90) });
        }
        t.redefine_material(Material::Water, MaterialDef { density: 200, ..*t.material_def(Material::Water) });
        let mut fragments = t.fragments().unwrap_or_default();
        (fragments.gravity, fragments.min_pixels) = (0.6, 400);
        t.set_fragments(Some(fragments));
        (t.thrown.gravity, t.material_steps) = (0.4, 2);
    }
    rework(world, aim, tuning);
}

/// Changes nothing.
fn nothing(_: &mut World, _: &IVec2, _: &Tuning) {}

/// A blast of the radius the game tuned.
fn tuned_blast(world: &mut World, aim: &IVec2, tuning: &Tuning) {
    let radius = match tuning.get("blast radius") {
        Some(voidlith::engine::tuning::TuneValue::Number(r)) => r,
        _ => 3.0,
    };
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), radius, 140, |_| {});
    }
}

/// A playback with each part given: the film's length and speed, the aim's rest, and what
/// the film does at its last frame.
fn playback(ticks: u32, speed: u32, rest: u32, end: End) -> Playback {
    let mut play = Playback::ticks(ticks);
    (play.speed, play.rest, play.end) = (speed, rest, end);
    play
}

/// A film that plays once to its end and stays there, with no wait for the aim to rest.
fn once(ticks: u32, speed: u32) -> Playback {
    playback(ticks, speed, 0, End::Stay)
}

#[derive(Copy, Clone)]
struct Plan {
    scene: Scene,
    action: Action<IVec2>,
    /// The aim the hold ends on and commits with: an index into `aims`.
    aim: usize,
    /// The hold is asked for in the tick the world's clock reads this.
    freeze_at: u64,
    /// Held ticks, counting the one that commits or cancels.
    hold: u32,
    /// Aimed at the other aim for this many held ticks first.
    elsewhere_for: u32,
    /// The action asked for while aimed at the other aim.
    elsewhere: Action<IVec2>,
    /// Changes aim every this many held ticks (0: never), until 110 ticks before the end.
    wobble: u32,
    /// Asks for films.
    films: bool,
    play: Playback,
    /// Commits at the end. False cancels: the hold is lifted and nothing is done.
    commit: bool,
    /// Sets the world moving before the freeze: blasts, a cut, a fire.
    stir: bool,
    /// Keeps the history of edits a rewind needs, and the ring of snapshots.
    rewind: bool,
}

fn plan(scene: Scene, aim: usize, hold: u32) -> Plan {
    Plan { scene, action: blast, aim, freeze_at: 40, hold, elsewhere_for: 0, elsewhere: blast, wobble: 0, films: true, play: once(120, 1), commit: true, stir: true, rewind: false }
}

#[derive(Clone)]
struct Seer {
    plan: Plan,
    /// Held ticks so far, while holding.
    held: Option<u32>,
    done: bool,
}

impl Seer {
    fn init(ctx: &mut Ctx, plan: Plan) -> Seer {
        let scene = plan.scene;
        ctx.tune("blast radius", 3.0, 1.0..=20.0);
        #[cfg(feature = "tiled")]
        if scene == Scene::Level {
            ctx.enter_level(GROUND, "").unwrap();
            return Seer { plan, held: None, done: false };
        }
        let (w, h) = if scene == Scene::Canyon { (1024, 512) } else { (W, H) };
        let t = ctx.world.create_terrain(w, h, Vec2::ZERO, 10);
        // A material of the game's own, defined before the terrain is made of it: a heavy
        // powder that stands eight pixels above its neighbour.
        let grit = if scene == Scene::Everything { t.define_material(MaterialDef { stands: 8, ..MaterialDef::new("grit", Phase::Powder, 200) }).unwrap() } else { Material::Sand };
        t.generate_materials(|x, y| pixel(scene, grit, x, y));
        if matches!(scene, Scene::Bridge | Scene::Everything | Scene::Canyon) {
            let mut fragments = FragmentSettings::default();
            if scene == Scene::Everything {
                // Fewer pixels than the cliff has: a search that reaches it goes on in the next tick.
                fragments.search_pixels = 1500;
            }
            t.set_fragments(Some(fragments));
        }
        if scene == Scene::Everything {
            let still = ctx.gfx.sprite_from_rgba(8, 8, &[200u8; 256], (0, 0));
            let blinks = ctx.gfx.sprite_from_rgba(8, 8, &[[30u8, 200, 60, 255]; 64].concat(), (0, 0));
            let gone = ctx.gfx.sprite_from_rgba(8, 8, &[[30u8, 60, 200, 255]; 64].concat(), (0, 0));
            // The fourth tile is solid only by its animation's frames.
            let cells = vec![encode_cell(Some(still), 0, true), encode_cell(Some(still), 0, true), 0, encode_cell(Some(blinks), 0, false)];
            let map = ctx.world.add_tilemap(Vec2::new(144.0, 40.0), (4, 1), (8, 8), vec![LayerDesc { name: "shelf".into(), layer: 10, cells, ..Default::default() }], vec![]);
            // It is solid for 250 ms in every 400: what it holds depends on the tiles' clock.
            ctx.world.animate_tiles(map, &[TileAnimation { tile: blinks, frames: vec![TileFrame { sprite: blinks, ms: 250, solid: true }, TileFrame { sprite: gone, ms: 150, solid: false }] }]);
            let lift = ctx.world.solids.add_box(IVec2::new(20, 60), UVec2::new(12, 4)).unwrap();
            ctx.world.solids.set_velocity(lift, Vec2::new(0.5, 0.25));
            ctx.time.bubble(1, BubbleShape::circle(Vec2::new(110.0, 150.0), 44.0), 0.25);
            ctx.time.bubble(2, BubbleShape::rect(Vec2::new(240.0, 0.0), Vec2::new(320.0, 200.0)), 2.0);
            ctx.world.enable_sky_line();
            ctx.world.enable_walk_map(&[voidlith::world::walk::WalkKind::new(6.0, 10.0)]);
            // Tile objects that collide, with no picture: a shelf over the pool, which the
            // bridge falls on, one under the hanging block, and a row of posts.
            let posts = (0..12).map(|i| (Vec2::new(20.0 + 24.0 * i as f32, 150.0), Vec2::new(24.0 + 24.0 * i as f32, 160.0)));
            let boxes = [(Vec2::new(100.0, 140.0), Vec2::new(140.0, 144.0)), (Vec2::new(262.0, 120.0), Vec2::new(284.0, 126.0))].into_iter().chain(posts).collect();
            ctx.world.tilemaps[map].set_object_solids(boxes);
        }
        Seer { plan, held: None, done: false }
    }

    /// The action and the aim asked for after `held` held ticks.
    fn asked_at(&self, held: u32) -> (Action<IVec2>, IVec2) {
        let (p, aims) = (self.plan, aims(self.plan.scene));
        let other = held < p.elsewhere_for || (p.wobble > 0 && held + 110 < p.hold && (held / p.wobble) % 2 == 1);
        if other { (p.elsewhere, aims[1 - p.aim]) } else { (p.action, aims[p.aim]) }
    }

    /// Before the freeze: what leaves the world moving when it is held.
    fn stir(&self, ctx: &mut Ctx) {
        let (p, now) = (self.plan, ctx.time.world_ticks());
        let before = |ticks: u64| now + ticks == p.freeze_at;
        let Some(t) = ctx.sim.world.terrain.as_mut() else { return };
        match p.scene {
            Scene::SandWater => {
                // Sand in the air and sliding, and the tank's lip cut: water already flows.
                if before(4) {
                    t.explode(Vec2::new(40.0, 140.0), 6.0, 60, |_| {});
                }
                if before(10) {
                    t.carve_circle(Vec2::new(268.0, 108.0), 5.0, |_| {});
                }
            }
            Scene::WoodLava => {
                // The beam's end is alight, and lava is in the air.
                if before(25) {
                    for x in 200..230 {
                        t.fields.set(Field::Heat, x, 152, 255);
                    }
                }
                if before(3) {
                    t.explode(Vec2::new(150.0, 176.0), 5.0, 200, |_| {});
                }
            }
            Scene::Bridge | Scene::Everything => {
                // The hanging block is cut free and falls: a Fragment in flight. Pixels of
                // the pool are in the air, and a wave runs on it.
                if before(14) {
                    t.carve_circle(Vec2::new(273.0, 44.0), 6.0, |_| {});
                }
                if before(3) {
                    t.explode(Vec2::new(200.0, 170.0), 6.0, 60, |_| {});
                }
                // Cut in the last tick before the freeze: the search for what it freed is
                // still to come when the world is held.
                if before(0) && p.scene == Scene::Everything {
                    t.carve_circle(Vec2::new(180.0, 104.0), 5.0, |_| {});
                }
                if before(3) {
                    ctx.sim.world.wave(Vec2::new(120.0, 168.0), 2.0, 24.0);
                }
            }
            Scene::Canyon => {
                if before(4) {
                    t.explode(Vec2::new(470.0, 428.0), 6.0, 60, |_| {});
                }
            }
            // Rain, as far as growth is concerned, in every tick up to the freeze: the bed
            // is damp, and stays so for a while.
            Scene::Meadow => {
                for (x, y) in (20..300).flat_map(|x| (172..184).map(move |y| (x, y))) {
                    t.fields.set(Field::Moisture, x, y, 80);
                }
            }
            Scene::Level => {
                if before(3) {
                    t.explode(Vec2::new(36.0, 20.0), 4.0, 60, |_| {});
                }
            }
        }
    }
}

impl Game for Seer {
    fn update(&mut self, ctx: &mut Ctx) {
        let p = self.plan;
        if let Some(held) = self.held {
            let held = held + 1;
            self.held = Some(held);
            if held == p.hold {
                if p.commit {
                    ctx.commit_foresight(p.action, aims(p.scene)[p.aim]);
                }
                ctx.time.pause_world(false);
                (self.held, self.done) = (None, true);
            } else if p.films {
                let (action, aim) = self.asked_at(held);
                ctx.foresee(action, aim, p.play);
            }
            return;
        }
        if p.stir && !self.done {
            self.stir(ctx);
        }
        if !self.done && ctx.time.world_ticks() == p.freeze_at {
            ctx.time.pause_world(true);
            self.held = Some(0);
            if p.films {
                let (action, aim) = self.asked_at(0);
                ctx.foresee(action, aim, p.play);
            }
        }
    }
    fn draw(&self, f: &mut Frame) {
        if self.plan.scene == Scene::Canyon {
            f.camera(Vec2::new(515.0, 355.0));
        }
    }
}

fn config() -> Config {
    let mut cfg = Config::new("foresight");
    cfg.gfx = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 8192, max_particles: 4096, ..Default::default() };
    cfg
}

fn game(plan: Plan) -> HeadlessGame<Seer> {
    let mut h = HeadlessGame::new(&config(), 1, move |ctx| Seer::init(ctx, plan)).unwrap();
    if plan.rewind {
        h.engine.world.keep_edits(1 << 18);
        #[cfg(feature = "rewind")]
        h.engine.keep_rewind(240);
    }
    h
}

/// The world's own state, without the clocks: terrain (pixels, materials, fields, flying
/// pixels, the Fragment search), tile maps, Moving Solids and the Wave Field.
fn world_hash(w: &World) -> u64 {
    let mut hash = StateHash::new();
    if let Some(t) = &w.terrain {
        t.hash_into(&mut hash);
    }
    for map in &w.tilemaps {
        map.hash_into(&mut hash);
    }
    w.solids.hash_into(&mut hash);
    w.waves.hash_into(&mut hash);
    hash.finish()
}

type SolidDetail = (IVec2, UVec2, Vec2, bool, Vec<(UVec2, [u8; 4], Material)>);

/// What a game can read of a world, compared directly.
#[derive(PartialEq)]
struct Detail {
    pixels: Vec<([u8; 4], Option<Material>)>,
    /// Heat, moisture and charge.
    fields: Vec<[u8; 3]>,
    flying: Vec<(Vec2, Vec2, Material, [u8; 4])>,
    /// Moving Solids, Fragments in flight among them, with their pixels.
    solids: Vec<SolidDetail>,
    tiles: Vec<u32>,
    waves: Vec<WaveImpulse>,
    /// Where the sky ends in each column.
    sky: Vec<u32>,
}

fn detail(w: &World) -> Detail {
    let t = w.terrain.as_ref().unwrap();
    let (tw, th) = t.size();
    let coords = || (0..th as i32).flat_map(move |y| (0..tw as i32).map(move |x| (x, y)));
    Detail {
        pixels: coords().map(|(x, y)| (t.pixel(x, y).unwrap_or([0; 4]), t.material_at(x, y))).collect(),
        fields: coords().map(|(x, y)| [t.fields.get(Field::Heat, x, y), t.fields.get(Field::Moisture, x, y), t.fields.get(Field::Charge, x, y)]).collect(),
        flying: t.flying().iter().map(|p| (p.pos, p.vel, p.material, p.rgba)).collect(),
        solids: w.solids.iter().map(|(id, s)| (s.pos, s.size, s.vel, s.fragment, w.solids.pixels(id).map(|(at, px)| (at, px.rgba, px.material)).collect())).collect(),
        tiles: w.tilemaps.iter().flat_map(|m| (0..m.layers.len()).flat_map(move |l| (0..m.size.1 as i32).flat_map(move |y| (0..m.size.0 as i32).map(move |x| m.cell(l, x, y))))).collect(),
        waves: w.waves.iter().copied().collect(),
        sky: (0..tw).map(|x| w.sky_y(x as f32 + 0.5).to_bits()).collect(),
    }
}

/// What differs between two details, in words.
fn differences(film: &Detail, real: &Detail) -> String {
    let px = film.pixels.iter().zip(&real.pixels).filter(|(a, b)| a.0 != b.0).count();
    let mat = film.pixels.iter().zip(&real.pixels).filter(|(a, b)| a.1 != b.1).count();
    let f = |i: usize| film.fields.iter().zip(&real.fields).filter(|(a, b)| a[i] != b[i]).count();
    let same = |equal: bool| if equal { "same" } else { "DIFFER" };
    format!(
        "pixels {px}, materials {mat}, heat {}, moisture {}, charge {}, flying {} vs {} ({}), solids {} vs {} ({}), tiles {}, waves {}, sky {}",
        f(0),
        f(1),
        f(2),
        film.flying.len(),
        real.flying.len(),
        same(film.flying == real.flying),
        film.solids.len(),
        real.solids.len(),
        same(film.solids == real.solids),
        same(film.tiles == real.tiles),
        same(film.waves == real.waves),
        same(film.sky == real.sky),
    )
}

/// A world moved by the engine's own list of steps and nothing else: the film's world, taken
/// out of the view at the film's end and run on by the test.
struct Alone<'a> {
    world: &'a mut World,
    actors: &'a mut ActorsSlot,
    bubbles: &'a Bubbles,
    world_tick: u64,
    tick_rate: u32,
    wind_x: f32,
}

impl WorldTick for Alone<'_> {
    fn parts(&mut self) -> WorldParts<'_> {
        WorldParts { world: self.world, actors: self.actors, bubbles: self.bubbles, world_tick: self.world_tick, tick_rate: self.tick_rate, wind_x: self.wind_x }
    }
}

/// What a run saw.
#[derive(Default)]
struct Seen {
    /// Film ticks whose world was compared with the real one, and how many were the same.
    compared: u32,
    matched: u32,
    first_bad: Option<u32>,
    /// The film tick compared directly, and what differed there.
    last: u32,
    last_diff: Option<String>,
    /// Ticks past the film's end that both worlds were run on for, and the first that differed.
    past: u32,
    past_bad: Option<u32>,
    /// What the real world went through, to show that a scene did what it is for.
    most_flying: usize,
    most_fragments: usize,
    hot: usize,
    wet: usize,
    charged: usize,
    /// Pixels of grass when the action was committed, and at the film's last tick.
    grass: (usize, usize),
}

impl Seen {
    fn exact(&self) -> bool {
        self.matched == self.compared && self.last_diff.is_none() && self.past_bad.is_none()
    }
}

/// Runs a hold with films, keeps what the view shows of the last film at each of its ticks,
/// commits, and compares the real world with it tick for tick. If the film reached its end,
/// both worlds are then run on for `past` ticks more.
fn exact(plan: Plan, past: u32) -> Seen {
    let mut h = game(plan);
    let mut film: BTreeMap<u32, u64> = BTreeMap::new();
    let mut last: Option<(u32, Detail)> = None;
    let mut end: Option<World> = None;
    while !h.engine.game.done {
        h.step();
        match h.engine.foresight_film() {
            Some(view) => {
                // An earlier tick than the last seen is another film: forget the one before.
                if film.last_key_value().is_some_and(|(&tick, _)| view.tick < tick) {
                    film.clear();
                    (last, end) = (None, None);
                }
                if !film.contains_key(&view.tick) {
                    film.insert(view.tick, world_hash(view.world));
                    last = Some((view.tick, detail(view.world)));
                    if view.tick == view.ticks {
                        end = Some(view.world.clone());
                    }
                }
            }
            // The tick that commits ends the film: what it showed is kept.
            None if h.engine.game.done => {}
            None => {
                film.clear();
                (last, end) = (None, None);
            }
        }
        assert!(h.engine.time.tick < 5000, "the hold never ended");
    }
    assert!(h.engine.foresight_film().is_none(), "the commit ended the film");
    assert_eq!(h.engine.time.world_ticks(), plan.freeze_at + 1, "the hold did not move the world");
    let mut seen = Seen::default();
    let Some((last_tick, last_detail)) = last else { return seen };
    seen.last = last_tick;
    let note = |seen: &mut Seen, w: &World| {
        let t = w.terrain.as_ref().unwrap();
        seen.most_flying = seen.most_flying.max(t.flying().len());
        seen.most_fragments = seen.most_fragments.max(w.solids.iter().filter(|(_, s)| s.fragment).count());
    };
    let grass = |w: &World| detail(w).pixels.iter().filter(|p| p.1 == Some(Material::Grass)).count();
    seen.grass.0 = grass(&h.engine.world);
    for k in 1..=last_tick {
        h.step();
        note(&mut seen, &h.engine.world);
        if let Some(&filmed) = film.get(&k) {
            seen.compared += 1;
            if world_hash(&h.engine.world) == filmed {
                seen.matched += 1;
            } else {
                seen.first_bad.get_or_insert(k);
            }
        }
    }
    let real = detail(&h.engine.world);
    seen.grass.1 = grass(&h.engine.world);
    (seen.hot, seen.wet, seen.charged) = real.fields.iter().fold((0, 0, 0), |(a, b, c), f| (a + (f[0] > 40) as usize, b + (f[1] > 0) as usize, c + (f[2] > 0) as usize));
    if real != last_detail {
        seen.last_diff = Some(differences(&last_detail, &real));
    }
    if let Some(mut alone) = end {
        let mut actors = ActorsSlot::new(0);
        for k in 1..=past {
            let (bubbles, world_tick, tick_rate, wind_x) = (*h.engine.time.bubbles(), h.engine.time.world_ticks(), h.engine.time.tick_rate, h.engine.renderer.settings.wind.x);
            step_world(&mut Alone { world: &mut alone, actors: &mut actors, bubbles: &bubbles, world_tick, tick_rate, wind_x });
            h.step();
            note(&mut seen, &h.engine.world);
            seen.past = k;
            if world_hash(&h.engine.world) != world_hash(&alone) {
                seen.past_bad = Some(k);
                break;
            }
        }
    }
    seen
}

fn line(name: &str, p: &Plan, s: &Seen) -> String {
    format!(
        "{name} hold {:>3} (elsewhere {:>2}, wobble {}, {} ticks at {}): compared {}/{} the same{}; at film tick {}: {}; past the end {} ticks{}; most flying {}, most Fragments {}, hot {}, wet {}, charged {}",
        p.hold,
        p.elsewhere_for,
        p.wobble,
        p.play.ticks,
        p.play.speed,
        s.matched,
        s.compared,
        s.first_bad.map_or(String::new(), |k| format!(" (first differs at film tick {k})")),
        s.last,
        s.last_diff.clone().unwrap_or_else(|| "identical".into()),
        s.past,
        s.past_bad.map_or(String::new(), |k| format!(" (DIFFERS {k} ticks past)")),
        s.most_flying,
        s.most_fragments,
        s.hot,
        s.wet,
        s.charged,
    )
}

/// Runs each plan, prints what it saw, and returns the lines of those that were not exact.
fn failures(name: &str, plans: &[Plan], past: u32) -> (Vec<String>, Vec<Seen>) {
    let mut bad = Vec::new();
    let mut all = Vec::new();
    for p in plans {
        let seen = exact(*p, past);
        let text = line(name, p, &seen);
        println!("{text}");
        if !seen.exact() {
            bad.push(text);
        }
        all.push(seen);
    }
    (bad, all)
}

/// The 10 lengths of hold. The first commits in the first held tick, with one film tick
/// shown; the next two end before the film does; two aim elsewhere first and one changes aim
/// again and again, so the film's world is taken back to the frozen world for a new aim; the
/// playback differs from hold to hold, the default (which waits, loops and shows the present)
/// among them.
fn holds(scene: Scene, aim: usize) -> Vec<Plan> {
    let p = |hold| plan(scene, aim, hold);
    vec![
        p(1),
        p(7),
        Plan { play: once(120, 3), ..p(37) },
        p(121),
        Plan { play: once(120, 2), ..p(64) },
        Plan { elsewhere_for: 25, ..p(150) },
        Plan { elsewhere_for: 60, play: once(210, 3), ..p(140) },
        Plan { wobble: 7, ..p(200) },
        Plan { play: playback(Playback::default().ticks, 3, 8, End::Stay), ..p(90) },
        Plan { play: once(MAX_TICKS, 3), ..p(104) },
    ]
}

fn assert_exact(name: &str, plans: &[Plan], past: u32) -> Vec<Seen> {
    let (bad, all) = failures(name, plans, past);
    assert!(bad.is_empty(), "the film and the real world differ:\n{}", bad.join("\n"));
    let compared: u32 = all.iter().map(|s| s.compared).sum();
    assert!(all.iter().all(|s| s.compared > 0), "every hold compared at least one film tick");
    println!("{name}: {} holds, {compared} film ticks compared, all the same", all.len());
    all
}

#[test]
fn exact_in_sand_and_water() {
    for aim in 0..2 {
        let all = assert_exact("sand and water", &holds(Scene::SandWater, aim), 40);
        assert!(all.iter().any(|s| s.most_flying > 10), "pixels flew");
        if aim == 0 {
            assert!(all.iter().any(|s| s.wet > 50), "the tank's water reached the dirt");
        }
    }
}

#[test]
fn exact_in_wood_and_lava() {
    for aim in 0..2 {
        let all = assert_exact("wood and lava", &holds(Scene::WoodLava, aim), 40);
        assert!(all.iter().any(|s| s.hot > 100), "the scene burned");
    }
}

#[test]
fn exact_in_rock_that_breaks_into_fragments() {
    for aim in 0..2 {
        let all = assert_exact("bridge", &holds(Scene::Bridge, aim), 40);
        // The block cut before the freeze is in flight when the world is held; the bridge's
        // root, cut by the action, frees the bridge.
        assert!(all.iter().any(|s| s.most_fragments >= if aim == 0 { 2 } else { 1 }), "Fragments fell");
    }
}

/// Time bubbles, a tile map that holds rock (with a tile that is solid by the tiles' clock),
/// a Moving Solid, charge, a material of the game's own, a Fragment search that takes more
/// than a tick, and an action that changes tile cells.
#[test]
fn exact_with_bubbles_tiles_solids_and_charge() {
    let with = |hold, play| Plan { action: rework, play, ..plan(Scene::Everything, 0, hold) };
    let plans = [with(1, once(120, 1)), with(121, once(120, 1)), with(104, once(MAX_TICKS, 3)), Plan { freeze_at: 47, ..with(130, once(120, 1)) }, Plan { freeze_at: 53, aim: 1, ..with(75, once(210, 3)) }];
    let all = assert_exact("everything", &plans, 60);
    assert!(all.iter().any(|s| s.charged > 0), "the pool was charged");
    assert!(all.iter().any(|s| s.most_fragments >= 3), "the rock the tiles held fell too");
}

/// Plants grow in the film as they will in the world: the grass spreads along the damp bed
/// while the film plays, from where the search for places to grow had got to.
#[test]
fn exact_where_plants_grow() {
    let p = |aim, hold, play| Plan { play, ..plan(Scene::Meadow, aim, hold) };
    let plans = [p(0, 37, once(MAX_TICKS, 3)), p(1, 64, once(MAX_TICKS, 3)), p(0, 104, once(MAX_TICKS, 3)), Plan { action: nothing, ..p(0, 50, once(MAX_TICKS, 3)) }];
    let all = assert_exact("meadow", &plans, 80);
    for s in &all {
        println!("grass: {} pixels at the commit, {} at the film's last tick", s.grass.0, s.grass.1);
    }
    assert!(all.iter().all(|s| s.grass.1 > s.grass.0 + 100), "the grass grew while every film played");
}

/// In a level entered from a Tiled map: the film's world holds the level as the world does.
#[cfg(feature = "tiled")]
#[test]
fn exact_in_a_level() {
    let p = |aim, hold| Plan { play: once(120, 3), ..plan(Scene::Level, aim, hold) };
    let all = assert_exact("level", &[p(0, 1), p(0, 30), p(1, 55), Plan { action: small_blast, ..p(1, 90) }], 60);
    assert!(all.iter().all(|s| s.most_flying > 0), "each blast threw pixels of the level's ground");
    // The film's world says which level it is of, as the world does.
    let mut h = game(p(0, 30));
    while h.engine.foresight_film().is_none() {
        h.step();
    }
    let level = |w: &World| w.level().map(|level| level.path.clone());
    assert!(level(&h.engine.world).is_some_and(|path| path.ends_with("ground.tmj")));
    assert_eq!(level(h.engine.foresight_film().unwrap().world), level(&h.engine.world));
}

/// With the history of edits and the ring of snapshots on, as a game that rewinds has them:
/// the film is as exact, and as harmless.
#[test]
fn exact_and_harmless_with_what_a_rewind_keeps() {
    let with = |hold, play| Plan { action: rework, play, rewind: true, ..plan(Scene::Everything, 0, hold) };
    assert_exact("everything, rewind kept", &[with(1, once(120, 1)), with(104, once(MAX_TICKS, 3)), Plan { aim: 1, freeze_at: 53, ..with(75, once(210, 3)) }], 60);
    assert_exact("sand and water, rewind kept", &[Plan { rewind: true, ..plan(Scene::SandWater, 0, 37) }, Plan { rewind: true, elsewhere_for: 20, ..plan(Scene::SandWater, 1, 64) }], 60);
    for (scene, commit) in [(Scene::Everything, true), (Scene::SandWater, false)] {
        let (problems, films) = harmless(Plan { wobble: 9, commit, rewind: true, play: playback(Playback::default().ticks, 3, 2, Playback::default().end), action: rework, ..plan(scene, 0, 260) }, 200);
        println!("{scene:?}, rewind kept: films started {films}, problems {}", problems.len());
        assert!(films >= 10 && problems.is_empty(), "Foresight changed the game ({films} films):\n{}", problems.join("\n"));
    }
}

/// What one film did to its copy is gone from the next. The first aim's action changes the
/// material table and the Fragment, blast and material settings on the copy and takes tiles
/// away; the film of the plain blast that follows is still the real world's future. And a
/// commit of the changing action itself plays out as its film showed.
#[test]
fn exact_after_a_film_that_changed_settings_on_its_copy() {
    let p = |hold, play| Plan { play, ..plan(Scene::Everything, 0, hold) };
    let plans = [
        Plan { elsewhere: retune, elsewhere_for: 70, ..p(200, once(120, 1)) },
        Plan { elsewhere: retune, wobble: 12, ..p(260, once(120, 1)) },
        Plan { elsewhere: retune, elsewhere_for: 45, ..p(160, once(MAX_TICKS, 3)) },
        Plan { action: retune, ..p(121, once(120, 1)) },
        Plan { action: retune, elsewhere_for: 30, ..p(140, once(MAX_TICKS, 3)) },
    ];
    assert_exact("settings", &plans, 60);
}

/// The canyon, the scene the costs are measured in.
#[test]
fn exact_in_the_canyon() {
    let p = |aim, hold, play| Plan { play, ..plan(Scene::Canyon, aim, hold) };
    assert_exact("canyon", &[p(0, 121, once(120, 1)), p(1, 75, once(210, 3)), p(1, 104, once(MAX_TICKS, 3))], 40);
}

/// Story 54. A film of doing nothing must be the world left alone: from many moments of a
/// world with everything in it, the film of an action that changes nothing is compared with
/// what the world does when the hold is lifted, tick for tick to the film's end and on past
/// it. Whatever decides how the world moves on and is not in the film's copy shows here.
#[test]
fn a_film_of_doing_nothing_is_the_world_left_alone() {
    let mut plans = Vec::new();
    for (i, freeze_at) in [20u64, 27, 33, 40, 46, 52, 61, 75, 90, 130].into_iter().enumerate() {
        let scene = [Scene::Everything, Scene::SandWater, Scene::WoodLava][i % 3];
        // Every tick compared in some, three ticks at a time to the longest film in others.
        let (hold, play) = if i % 2 == 0 { (104, once(MAX_TICKS, 3)) } else { (121, once(120, 1)) };
        plans.push(Plan { action: nothing, freeze_at, play, ..plan(scene, 0, hold) });
    }
    let all = assert_exact("nothing", &plans, 80);
    assert!(all.iter().all(|s| s.past == 80), "every film reached its end and both worlds ran on");
    assert!(all.iter().any(|s| s.most_fragments > 0) && all.iter().any(|s| s.most_flying > 0) && all.iter().any(|s| s.hot > 100), "the worlds were moving");
}

/// A commit with another action than the film's makes another world: the comparison can fail.
#[test]
fn the_comparison_can_fail() {
    #[derive(Clone)]
    struct Wrong(Seer);
    impl Game for Wrong {
        fn update(&mut self, ctx: &mut Ctx) {
            let p = self.0.plan;
            if self.0.held.map(|h| h + 1) == Some(p.hold) {
                ctx.commit_foresight(small_blast, aims(p.scene)[p.aim]);
                ctx.time.pause_world(false);
                (self.0.held, self.0.done) = (None, true);
                return;
            }
            self.0.update(ctx)
        }
        fn draw(&self, _: &mut Frame) {}
    }
    let p = plan(Scene::Bridge, 0, 130);
    let mut h = HeadlessGame::new(&config(), 1, move |ctx| Wrong(Seer::init(ctx, p))).unwrap();
    let mut film = None;
    while !h.engine.game.0.done {
        h.step();
        if let Some(view) = h.engine.foresight_film().filter(|v| v.tick == 120) {
            film = Some(world_hash(view.world));
        }
    }
    for _ in 0..120 {
        h.step();
    }
    assert!(film.is_some(), "the film reached its end");
    assert_ne!(Some(world_hash(&h.engine.world)), film, "a different commit gives a different world");
}

/// A film asked for in the tick that asks for the hold begins from the frozen world, which
/// is the world as that tick left it; and the first tick the world moves after the commit is
/// the film's first.
#[test]
fn the_first_tick() {
    for scene in [Scene::SandWater, Scene::WoodLava, Scene::Bridge] {
        let p = plan(scene, 0, 1);
        let mut h = game(p);
        while h.engine.game.held.is_none() {
            h.step();
        }
        // The tick that asked for the hold and the film has run, and the world moved in it.
        assert_eq!(h.engine.time.world_ticks(), p.freeze_at + 1);
        let frozen = world_hash(&h.engine.world);
        let view = h.engine.foresight_film().expect("the film began in the tick that asked");
        assert_eq!((view.tick, view.shown), (1, true), "one future tick played, and it is shown");
        let first = world_hash(view.world);
        assert_ne!(first, frozen, "the film's world has the action in it and has moved");
        // The next tick is held: it commits. The world is still the frozen one, with the blast.
        h.step();
        assert!(h.engine.game.done && h.engine.foresight_film().is_none());
        assert_eq!(h.engine.time.world_ticks(), p.freeze_at + 1, "the committing tick did not move the world");
        h.step();
        assert_eq!(world_hash(&h.engine.world), first, "{scene:?}: the first moving tick is the film's first");
    }
}

/// What two sessions with the same plan differ in, tick by tick: one asks for films, the
/// other does not.
fn harmless(with: Plan, after: u32) -> (Vec<String>, u64) {
    let (mut a, mut b) = (game(with), game(Plan { films: false, ..with }));
    let mut problems = Vec::new();
    let total = with.freeze_at as u32 + with.hold + after;
    for tick in 0..total {
        a.step();
        b.step();
        if a.engine.state_hash() != b.engine.state_hash() {
            problems.push(format!("tick {tick}: the state hash differs"));
        }
        // What the hash leaves out, directly.
        if tick % 25 == 0 || tick + 1 == total {
            let (da, db) = (detail(&a.engine.world), detail(&b.engine.world));
            if da != db {
                problems.push(format!("tick {tick}: the world differs: {}", differences(&da, &db)));
            }
            if a.engine.rng.state() != b.engine.rng.state() {
                problems.push(format!("tick {tick}: the random generator differs"));
            }
        }
        if problems.len() > 10 {
            break;
        }
    }
    assert_eq!(b.engine.foresight_stats().starts, 0, "the session that did not ask made no film");
    (problems, a.engine.foresight_stats().starts)
}

#[test]
fn harmless_through_a_commit_and_many_changes_of_aim() {
    for scene in [Scene::Everything, Scene::WoodLava] {
        let (problems, films) = harmless(Plan { wobble: 9, play: playback(Playback::default().ticks, 3, 2, Playback::default().end), action: rework, ..plan(scene, 0, 260) }, 200);
        println!("{scene:?}: films started {films}, problems {}", problems.len());
        assert!(films >= 10, "the session with Foresight showed films: {films}");
        assert!(problems.is_empty(), "Foresight changed the game:\n{}", problems.join("\n"));
    }
}

#[test]
fn harmless_through_a_cancelled_hold() {
    let (problems, films) = harmless(Plan { commit: false, wobble: 5, play: once(120, 3), ..plan(Scene::SandWater, 0, 200) }, 150);
    println!("films started {films}, problems {}", problems.len());
    assert!(films >= 10, "the session with Foresight showed films: {films}");
    assert!(problems.is_empty(), "Foresight changed the game:\n{}", problems.join("\n"));
}

// ---- The film's rules.

/// What a tick of a scripted hold asks for.
type Ask = Option<(Action<IVec2>, IVec2, Playback)>;

/// A game that holds the world from `from` on and asks for what `script` says in each tick.
#[derive(Clone)]
struct Scripted {
    from: u64,
    script: fn(u64) -> Ask,
    /// A hit-stop asked for in this tick, for this many ticks.
    hitstop: Option<(u64, u32)>,
    /// Lifts the hold in this tick, after asking as `script` says: a cancel.
    lift: Option<u64>,
    /// Asks for a film while time is held going back, where no film is shown.
    asks_going_back: bool,
}

impl Game for Scripted {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        if tick == self.from {
            ctx.time.pause_world(true);
        }
        if let Some((at, ticks)) = self.hitstop
            && at == tick
        {
            ctx.time.hitstop(ticks);
        }
        if let Some((action, aim, play)) = (self.script)(tick) {
            ctx.foresee(action, aim, play);
        }
        if self.lift == Some(tick) {
            ctx.time.pause_world(false);
        }
    }
    #[cfg(feature = "rewind")]
    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if self.asks_going_back {
            ctx.foresee(blast, A, once(60, 1));
        }
    }
    fn draw(&self, _: &mut Frame) {}
}

fn scripted(from: u64, script: fn(u64) -> Ask) -> HeadlessGame<Scripted> {
    HeadlessGame::new(&config(), 1, move |ctx| {
        ctx.world.create_terrain(W, H, Vec2::ZERO, 10).generate_materials(|x, y| pixel(Scene::SandWater, Material::Sand, x, y));
        Scripted { from, script, hitstop: None, lift: None, asks_going_back: false }
    })
    .unwrap()
}

/// The film after each of `ticks` ticks: the future tick it has reached and whether it is
/// shown, or `None` with no film.
fn watch(h: &mut HeadlessGame<Scripted>, ticks: u32) -> Vec<Option<(u32, bool)>> {
    (0..ticks)
        .map(|_| {
            h.step();
            h.engine.foresight_film().map(|v| (v.tick, v.shown))
        })
        .collect()
}

const A: IVec2 = IVec2::new(192, 140);
const B: IVec2 = IVec2::new(60, 160);

#[test]
fn the_same_request_plays_the_film_holds_its_last_frame_and_loops() {
    // 30 future ticks, 3 for each held tick, the last frame held for 4 ticks, the present
    // shown for 3, no wait for the aim.
    let mut h = scripted(5, |tick| (tick >= 5).then_some((blast, A, playback(30, 3, 0, End::Loop { hold: 4, gap: 3 }))));
    let seen = watch(&mut h, 32);
    assert!(seen[..5].iter().all(Option::is_none), "no film before it is asked for");
    let play: Vec<_> = (1..=10).map(|k| Some((k * 3, true))).collect();
    assert_eq!(seen[5..15], play[..], "three future ticks for each held tick, from the tick that asks");
    assert_eq!(seen[15..19], [Some((30, true)); 4], "the last frame is held");
    assert_eq!(seen[19..22], [Some((30, false)); 3], "then the present is shown");
    assert_eq!(seen[22..32], play[..], "and the film plays again");
    assert_eq!(h.engine.foresight_stats().starts, 2, "the same request started the film once, and the loop once more");
    let ticks = h.engine.foresight_film().unwrap().ticks;
    assert_eq!(ticks, 30);
}

#[test]
fn a_new_aim_starts_the_film_again_once_it_has_rested() {
    fn script(tick: u64) -> Ask {
        let play = playback(60, 2, 8, End::Stay);
        (tick >= 5).then_some((blast, if tick < 30 { A } else { B }, play))
    }
    let mut h = scripted(5, script);
    let seen = watch(&mut h, 45);
    assert!(seen[5..13].iter().all(Option::is_none), "the first aim rests for 8 held ticks");
    assert_eq!(seen[13], Some((2, true)), "then its film starts");
    assert_eq!(seen[29], Some((34, true)), "and plays while the aim stays");
    assert!(seen[30..38].iter().all(Option::is_none), "a new aim ends the film and rests");
    assert_eq!(seen[38], Some((2, true)), "then the film of the new aim starts");
    assert_eq!(h.engine.foresight_stats().starts, 2);
}

#[test]
fn another_action_or_playback_starts_the_film_again() {
    fn script(tick: u64) -> Ask {
        match tick {
            5..20 => Some((blast, A, once(60, 1))),
            20..30 => Some((small_blast, A, once(60, 1))),
            30.. => Some((small_blast, A, once(61, 1))),
            _ => None,
        }
    }
    let mut h = scripted(5, script);
    let seen = watch(&mut h, 35);
    assert_eq!(seen[19], Some((15, true)));
    assert_eq!(seen[20], Some((1, true)), "another action: the film starts again");
    assert_eq!(seen[29], Some((10, true)));
    assert_eq!(seen[30], Some((1, true)), "another length: the film starts again");
    assert_eq!(h.engine.foresight_stats().starts, 3);
}

#[test]
fn a_film_keeps_to_its_length_limit() {
    let mut h = scripted(2, |tick| (tick >= 2).then_some((blast, A, once(5000, 6))));
    let seen = watch(&mut h, 56);
    assert_eq!(seen[2..5], [Some((6, true)), Some((12, true)), Some((18, true))]);
    assert_eq!(seen[50..], [Some((294, true)), Some((300, true)), Some((300, true)), Some((300, true)), Some((300, true)), Some((300, true))], "it stops at 300 future ticks");
    assert_eq!(h.engine.foresight_film().unwrap().ticks, MAX_TICKS);
    // A held tick plays at most `MAX_SPEED` future ticks, whatever speed is asked for.
    let mut h = scripted(2, |tick| (tick >= 2).then_some((blast, A, once(60, 300))));
    assert_eq!(watch(&mut h, 5)[2..], [Some((MAX_SPEED, true)), Some((2 * MAX_SPEED, true)), Some((3 * MAX_SPEED, true))], "a speed of 300 is held to the limit");
    assert!(MAX_SPEED <= 8, "all of a held tick's future ticks run in one frame");
    let mut h = scripted(2, |tick| (tick >= 2).then_some((blast, A, playback(0, 0, 0, End::Stay))));
    assert_eq!(watch(&mut h, 4)[2..], [Some((1, true)); 2], "a film has at least one tick, and plays at least one a tick");
}

#[test]
fn a_tick_that_does_not_ask_ends_the_film() {
    let mut h = scripted(5, |tick| (5..20).contains(&tick).then_some((blast, A, once(60, 1))));
    let seen = watch(&mut h, 25);
    assert_eq!(seen[19], Some((15, true)));
    assert!(seen[20..].iter().all(Option::is_none), "the film ended with the first tick that did not ask");
    assert!(h.engine.time.world_paused(), "and the hold is the game's: it is still on");
    assert!(h.engine.foresight_error().is_none());
}

#[test]
fn the_film_moves_by_held_ticks_whatever_the_display_rate() {
    let script: fn(u64) -> Ask = |tick| (tick >= 5).then_some((blast, A, playback(30, 3, 2, End::Loop { hold: 4, gap: 3 })));
    // One frame for each tick.
    let each = watch(&mut scripted(5, script), 40);
    // No frame at all, and three frames for each tick.
    let run = |frames: u32| {
        let mut h = scripted(5, script);
        (0..40)
            .map(|_| {
                h.engine.tick();
                for _ in 0..frames {
                    h.render();
                }
                h.engine.foresight_film().map(|v| (v.tick, v.shown))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(0), each, "with no frame drawn");
    assert_eq!(run(3), each, "with three frames a tick");
}

#[test]
fn a_hit_stop_in_a_hold_leaves_the_film_as_it_is() {
    let mut h = scripted(5, |tick| (tick >= 5).then_some((blast, A, once(60, 1))));
    h.engine.game.hitstop = Some((10, 4));
    let seen = watch(&mut h, 22);
    // Tick 10 asks for the hit-stop: the next 4 steps run no `update`, and the film waits.
    assert_eq!(seen[10], Some((6, true)));
    assert_eq!(seen[11..15], [Some((6, true)); 4], "the film neither moved nor ended");
    assert_eq!(seen[15], Some((7, true)), "and goes on after it");
}

/// A cancel in the tick that also asks: the film ends and nothing is said, as when the tick
/// had not asked. The world was held when the tick began, so asking was no mistake.
#[test]
fn asking_in_the_tick_that_lifts_the_hold_is_not_an_error() {
    let mut h = scripted(5, |tick| (5..=20).contains(&tick).then_some((blast, A, once(60, 1))));
    let mut quiet = scripted(5, |_| None);
    (h.engine.game.lift, quiet.engine.game.lift) = (Some(20), Some(20));
    let seen = watch(&mut h, 26);
    watch(&mut quiet, 26);
    assert_eq!(seen[19], Some((15, true)));
    assert!(seen[20..].iter().all(Option::is_none), "the film ended with the hold");
    assert!(!h.engine.time.world_paused());
    assert_eq!(h.engine.foresight_error(), None, "asking in the tick that lifts the hold is not an error");
    assert_eq!(h.read_output().2, quiet.read_output().2, "and nothing of it is on screen: the frame is the one of a game that never asked");
    assert_eq!(h.engine.state_hash(), quiet.engine.state_hash());
}

/// Only what `update` asks for is a tick's request. One made between ticks, through the
/// engine's context, starts no film in the next tick.
#[test]
fn a_request_made_between_ticks_is_not_the_next_ticks() {
    let mut h = scripted(5, |_| None);
    watch(&mut h, 10);
    for _ in 0..4 {
        h.engine.ctx().foresee(blast, A, once(60, 1));
        h.step();
        assert!(h.engine.foresight_film().is_none(), "the tick's `update` did not ask");
        assert_eq!(h.engine.foresight_error(), None);
    }
    assert_eq!(h.engine.foresight_stats().starts, 0);
}

/// Nor does one made while time is held going back: the first tick forward that does not
/// ask has no film.
#[cfg(feature = "rewind")]
#[test]
fn a_request_made_while_time_goes_back_is_not_the_next_ticks() {
    let mut h = scripted(5, |_| None);
    h.engine.world.keep_edits(1 << 16);
    h.engine.keep_rewind(600);
    h.engine.game.asks_going_back = true;
    watch(&mut h, 20);
    h.engine.time.rewinding(true);
    assert!(watch(&mut h, 4).iter().all(Option::is_none));
    h.engine.time.rewinding(false);
    h.engine.game.from = h.engine.time.tick;
    assert!(watch(&mut h, 3).iter().all(Option::is_none), "no tick's `update` asked for a film");
    assert_eq!(h.engine.foresight_stats().starts, 0);
}

/// Time held going back shows no future: the film ends, and asking again once time runs
/// forward starts a film of the world as it then is.
#[cfg(feature = "rewind")]
#[test]
fn time_held_going_back_ends_the_film() {
    let mut h = scripted(5, |tick| (tick >= 5).then_some((blast, A, once(60, 1))));
    h.engine.world.keep_edits(1 << 16);
    h.engine.keep_rewind(600);
    let seen = watch(&mut h, 20);
    assert_eq!(seen[19], Some((15, true)));
    h.engine.time.rewinding(true);
    assert!(watch(&mut h, 4).iter().all(Option::is_none), "no film while time is held going back");
    h.engine.time.rewinding(false);
    // Back at an earlier tick, the game holds the world again and asks: a new film.
    h.engine.game.from = h.engine.time.tick;
    let again = watch(&mut h, 3);
    assert_eq!(again, [Some((1, true)), Some((2, true)), Some((3, true))], "asked for again, the film starts from the world as it is");
}

#[test]
fn asking_with_the_world_not_held_shows_an_error_and_no_film() {
    // Never held: `from` is a tick that does not come.
    let mut h = scripted(u64::MAX, |_| Some((blast, A, once(60, 1))));
    let mut quiet = scripted(u64::MAX, |_| None);
    for _ in 0..6 {
        h.step();
        quiet.step();
        assert!(h.engine.foresight_film().is_none(), "no film outside a hold");
        assert!(h.engine.foresight_error().is_some_and(|e| e.contains("NOT HELD")), "the error says why");
        assert_eq!(h.engine.state_hash(), quiet.engine.state_hash(), "and the game goes on as if it had not asked");
    }
    assert_eq!(h.engine.foresight_stats().starts, 0);
    // The frame says so too: the overlay has the message's white text where the quiet game has none.
    let white = |h: &HeadlessGame<Scripted>| h.read_output().2.chunks_exact(4).take(320 * 20).filter(|p| p[..3] == [255, 255, 255]).count();
    assert!(white(&h) > 100 && white(&quiet) == 0, "the error is on screen: {} white pixels against {}", white(&h), white(&quiet));
    // Asked for in a hold, the film comes and the error goes.
    h.engine.game.from = h.engine.time.tick;
    h.step();
    assert!(h.engine.foresight_film().is_some() && h.engine.foresight_error().is_none());
}

/// A commit needs no film: with none ever asked for it runs the action, as it does after one.
#[test]
fn a_commit_runs_the_action_with_or_without_a_film() {
    let run = |films: bool| {
        let mut h = game(Plan { films, ..plan(Scene::SandWater, 0, 30) });
        let before = loop {
            h.step();
            if h.engine.game.held == Some(28) {
                break world_hash(&h.engine.world);
            }
        };
        h.step();
        h.step();
        assert!(h.engine.game.done);
        (before, world_hash(&h.engine.world))
    };
    let (with, without) = (run(true), run(false));
    assert_ne!(with.0, with.1, "the commit changed the world");
    assert_eq!(with, without, "the same with a film shown and with none");
}

/// The action reads tuned values, on the film's copy and on the real world alike.
#[test]
fn the_action_reads_tuned_values() {
    let hole = |w: &World| (150..230).flat_map(|x| (100..180).map(move |y| (x, y))).filter(|&(x, y)| pixel(Scene::SandWater, Material::Sand, x as u32, y as u32).is_some() && w.terrain.as_ref().unwrap().material_at(x, y).is_none()).count();
    let run = |radius: Option<f32>| {
        let mut h = game(Plan { action: tuned_blast, stir: false, play: once(1, 1), ..plan(Scene::SandWater, 0, 4) });
        if let Some(radius) = radius {
            h.engine.tuning.set("blast radius", voidlith::engine::tuning::TuneValue::Number(radius)).unwrap();
        }
        let mut filmed = None;
        while !h.engine.game.done {
            h.step();
            if let Some(view) = h.engine.foresight_film() {
                filmed = Some((hole(view.world), world_hash(view.world)));
            }
        }
        h.step();
        let (film_hole, film_hash) = filmed.expect("a film was shown");
        assert_eq!(world_hash(&h.engine.world), film_hash, "the real blast is the film's");
        film_hole
    };
    let (small, large) = (run(None), run(Some(12.0)));
    println!("pixels the film showed gone: {small} at the default radius, {large} at 12");
    assert!(small > 0 && large > small * 4, "the film's blast has the tuned radius");
}

/// The action reads the tuned values, so a film made before one of them changed is of
/// another action: it starts again, and the commit does what the new film showed.
#[test]
fn a_tuned_value_changed_in_a_hold_starts_the_film_again() {
    let mut h = game(Plan { action: tuned_blast, stir: false, play: playback(1, 1, 2, End::Stay), ..plan(Scene::SandWater, 0, 30) });
    let film = |h: &HeadlessGame<Seer>| h.engine.foresight_film().map(|view| world_hash(view.world));
    while h.engine.game.held != Some(10) {
        h.step();
    }
    let small = film(&h).expect("the film of the default radius is shown");
    assert_eq!(h.engine.foresight_stats().starts, 1);
    h.engine.tuning.set("blast radius", voidlith::engine::tuning::TuneValue::Number(12.0)).unwrap();
    h.step();
    assert_eq!(film(&h), None, "the film of the old value is gone with the tick after the change");
    h.step();
    h.step();
    let large = film(&h).expect("and the film of the new value starts once the aim has rested");
    assert_ne!(small, large, "it shows the larger blast");
    assert_eq!(h.engine.foresight_stats().starts, 2);
    // Unchanged from here on, the tuned values leave the film running.
    while !h.engine.game.done {
        h.step();
    }
    assert_eq!(h.engine.foresight_stats().starts, 2);
    h.step();
    assert_eq!(world_hash(&h.engine.world), large, "the commit is the blast the film showed");
}

/// A blast of `R` pixels: a generic function, of which each `R` is another action.
fn dig<const R: u32>(world: &mut World, aim: &IVec2, _: &Tuning) {
    if let Some(t) = world.terrain.as_mut() {
        t.explode(aim.as_vec2(), R as f32, 140, |_| {});
    }
}

/// Actions are told apart by their function pointers. A generic action named at one place
/// in the game is one action from tick to tick, so its film runs on; another instance of
/// it is another action.
#[test]
fn a_generic_action_asked_for_at_one_place_keeps_its_film() {
    fn script(tick: u64) -> Ask {
        match tick {
            5..40 => Some((dig::<4>, A, once(60, 1))),
            40.. => Some((dig::<9>, A, once(60, 1))),
            _ => None,
        }
    }
    let mut h = scripted(5, script);
    let seen = watch(&mut h, 45);
    assert_eq!(seen[5..40].iter().map(|s| s.unwrap().0).collect::<Vec<_>>(), (1..=35).collect::<Vec<_>>(), "one film, which is never starved by starting again");
    assert_eq!(seen[40], Some((1, true)), "another instance is another action");
    assert_eq!(h.engine.foresight_stats().starts, 2);
}

// ---- What it costs.

/// The canyon, held from tick 40: for `MOVING` ticks the aim moves every tick
/// and each tick's film starts at once, then the aim stays and the default film loops.
#[derive(Clone)]
struct Mover;

const MOVING: u64 = 180;

impl Game for Mover {
    fn update(&mut self, ctx: &mut Ctx) {
        let tick = ctx.time.tick;
        if tick < 40 {
            return;
        }
        ctx.time.pause_world(true);
        let held = tick - 40;
        if held < MOVING {
            // Back and forth along the bridge and up to the tank, a pixel or two a tick.
            let aim = IVec2::new(433 + (held % 90) as i32 * 2, 335 - (held % 30) as i32);
            ctx.foresee(blast, aim, playback(Playback::default().ticks, 3, 0, Playback::default().end));
        } else {
            ctx.foresee(blast, aims(Scene::Canyon)[1], Playback::default());
        }
    }
    fn draw(&self, f: &mut Frame) {
        f.camera(Vec2::new(515.0, 355.0));
    }
}

/// The costs of a film at 320 by 180 in the 1,024 by 512 scene (SPEC 19.5): the copy, the
/// action, a future tick, and a whole frame (tick and draw) while the aim keeps moving and
/// while a film loops. A film starts in the tick its aim is asked for when the game sets no
/// wait. The budget is checked in a release build only: 60 frames a second is 16.7 ms.
#[test]
fn a_film_starts_at_once_and_leaves_sixty_frames_a_second() {
    let plan = plan(Scene::Canyon, 0, 1);
    let mut h = HeadlessGame::new(&config(), 1, move |ctx| {
        Seer::init(ctx, plan);
        Mover
    })
    .unwrap();
    let frames = |h: &mut HeadlessGame<Mover>, ticks: u64, at_once: bool| {
        let mut ms = Vec::new();
        for _ in 0..ticks {
            let t0 = std::time::Instant::now();
            h.step();
            // The final picture is read back, so that the frame's GPU work is in the time.
            let _ = h.engine.renderer.read_final();
            ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            if at_once {
                assert_eq!(h.engine.foresight_film().map(|v| v.tick), Some(3), "a new aim's film is shown in the frame of the tick that asked");
            }
        }
        ms
    };
    let spread = |ms: &[f64]| (ms.iter().sum::<f64>() / ms.len() as f64, ms.iter().copied().fold(0.0, f64::max), ms.iter().filter(|&&m| m > 1000.0 / 60.0).count());
    let free = spread(&frames(&mut h, 40, false)[10..]);
    let moving = spread(&frames(&mut h, MOVING, true)[10..]);
    let starts = h.engine.foresight_stats().starts;
    assert_eq!(starts, MOVING, "every tick of a moving aim started a film");
    let still = spread(&frames(&mut h, 600, false));
    let stats = h.engine.foresight_stats();
    assert!(stats.starts - starts >= 5, "the film of the resting aim looped");
    println!("adapter: {}", h.engine.renderer.adapter_name());
    for (name, (mean, worst, over)) in [("frame, world moving, no hold", free), ("frame, held, a new aim's film every tick", moving), ("frame, held, the aim rests and its film loops", still)] {
        println!("{name:<46} mean {mean:.3} ms, worst {worst:.3} ms, {over} over 16.7 ms");
    }
    for (name, t) in [("copy of the frozen world", stats.copy), ("action (a blast) on the copy", stats.action), ("one future tick", stats.tick)] {
        println!("{name:<46} mean {:.3} ms, worst {:.3} ms (n {})", t.mean_ms(), t.worst_ms, t.count);
    }
    if !cfg!(debug_assertions) {
        assert!(moving.0 < 8.0 && still.0 < 8.0, "a held frame with a film takes {:.2} ms (aim moving) and {:.2} ms (film looping) on average", moving.0, still.0);
        assert_eq!((moving.2, still.2), (0, 0), "held frames with a film over 16.7 ms (aim moving, film looping)");
    }
}
