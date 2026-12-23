//! Set piece 3, the Drowned Caverns. Glowing fungus and moss light
//! the cave: they feed global illumination and bloom, and the hourglass at the hero's hip
//! glows faintly so the hero reads in the dark. Thin god rays fall through cracks in the low
//! roof, a spot light inside each crack, split into strands by a light cookie, with dust
//! hanging in them; a colour-cycled waterfall pours into a still pool; spores drift on the
//! GPU fluid. The striking moment: the hero bombs a tall rock dam, the deep reservoir behind
//! it bursts out in water and mist, the camera holds on the dam while the flood comes at the
//! hero and sweeps spores and spray along, and as the water closes over the fungus the cave's
//! light shifts and dims, then settles.
//!
//! The cave is all terrain, made by the engine when the level is entered from the terrain
//! layers of `assets/hourglass/caverns.tmj` (made by `assets/hourglass/src/caverns_map.py`):
//! bedrock in the colours of the ground tiles, stalactites hung from the roof, moss in rock,
//! the dam in rock from its sprite, and the water. Setup adds what a tile cannot hold: the
//! glow of the moss, where the tileset's glow file says, and a back wall of boulders. The
//! map is also read as data, for the roof over each column (the god rays) and the places the
//! piece's objects mark.

use super::art::{self, Art};
use super::autopilot::{Hands, Section, Sight};
use super::piece::{Past, SetPiece, Stage};
use super::tiled::{Shared, TileSheet, clear_tiles, layer_ids, object, shared};
use voidlith::tiled::{TiledMap, TiledObject};
use super::player::{self, Verb};
use voidlith::assets::decode_aseprite;
use voidlith::prelude::*;
use voidlith::world::materials::MaterialDef;
use voidlith::gfx::Gi;
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::world::cycles::Cycle;
use voidlith::world::events::MaterialEvent;
use voidlith::world::terrain::FragmentSettings;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

const WATER_LAYER: u8 = 23;
const PROP_LAYER: u8 = 27;
const BAT_LAYER: u8 = 40;
/// The map's tiles are 16 px, 8 to a row of the tileset's image.
const TILE: i32 = 16;
const TILESET_COLUMNS: u32 = 8;
/// The ground's Wang tiles are ids 1 to 15, the back wall's 16 to 19.
const GROUND_TILES: std::ops::RangeInclusive<u32> = 1..=15;
const BACK_TILES: std::ops::RangeInclusive<u32> = 16..=19;

/// The way the moonlight falls through the cracks in the roof.
const MOON: Vec2 = Vec2::new(0.3, 1.0);
/// Where a crack's light comes from: this far above the roof, inside the crack, so that its
/// fan of rays is already wide where it leaves the rock. Its reach and spread.
const RAY_APEX: f32 = 30.0;
const RAY_REACH: f32 = 200.0;
const RAY_SPREAD: f32 = 0.2;
/// Particle kinds: spores that glow and ride the fluid, and the flood's spray.
pub const K_SPORE: u8 = 40;
const K_SPRAY: u8 = 41;
/// Dust that hangs in the moonlight.
const K_MOTE: u8 = 42;

const SPORE: [u8; 3] = [0x6f, 0xe0, 0xb0];
const SPRAY: [u8; 3] = [0x8c, 0xd0, 0xdc];
const MOTE: [u8; 3] = [0x8a, 0x94, 0xad];
/// Moss the water has covered: the fungus ramp's darkest green.
const DROWNED_MOSS: [u8; 4] = [0x1a, 0x3d, 0x3a, 255];
/// How strongly moss glows, out of 1, at the glow file's full white.
const MOSS_GLOW: f32 = 0.55;
/// A fungus's light: its reach, and how bright. A drowned one's fades by `FADE` a tick.
const FUNGUS_LIGHT: (f32, f32) = (56.0, 1.1);
/// The hourglass's own glow: its reach, and how bright.
const HOURGLASS_GLOW: (f32, f32) = (40.0, 0.8);
const FADE: f32 = 0.025;

/// Steps of the terrain's materials a tick while the flood runs, so that it surges; one
/// otherwise.
const FLOOD_STEPS: u32 = 4;
/// Terrain pixels changed that the caverns remember, for the hourglass: the flood moves
/// over two thousand a tick at its height, and ten seconds of it must fit.
const FLOOD_EDITS: usize = 1 << 21;
/// Ticks into the piece at which the glow is photographed: spores are in the air by then.
const GLOW_PICTURE: u64 = 150;
/// Ticks after the break at which the flood is photographed: the surge at its height, as it
/// reaches the hero.
const FLOOD_PICTURE: u64 = 55;
/// Ticks the hero stands in the moonlight over the bank before it is photographed.
const RAYS_PICTURE: u32 = 50;
/// How far the camera lets the hero walk from the middle of the view while it holds on the
/// dam, so that the flood comes at the hero across the frame; and ticks after the flood has
/// settled before the camera lets go.
const DAM_SHOT: f32 = 104.0;
const DAM_SHOT_AFTER: u64 = 150;
/// How far the dam's upper half stands above its lower.
const DAM_RISE: f32 = 26.0;
/// The dam gives way once this share of its rock is gone.
const DAM_GIVES: f32 = 0.95;
/// The flood has settled when fewer water pixels than this moved in a tick, for this long,
/// and no sooner than `SETTLE_SOONEST` after the break. Thin films of water keep a few
/// pixels moving for a long time; by `SETTLE_LATEST` the flood has settled anyway.
const STILL_PIXELS: u32 = 140;
const STILL_TICKS: u64 = 40;
const SETTLE_SOONEST: u64 = 300;
const SETTLE_LATEST: u64 = 900;

/// What the caverns draw with, made once when the game starts (`Art::load`), so that a save
/// taken in the caverns loads into any game.
#[derive(Copy, Clone, Debug)]
pub struct CavernsArt {
    pub fungus: SheetId,
    pub bat: SheetId,
    /// The roof's light cookie, and a strip of the waterfall.
    pub cookie: Sprite,
    pub fall: Sprite,
}

impl CavernsArt {
    pub fn load(ctx: &mut Ctx) -> CavernsArt {
        let gfx = &mut *ctx.gfx;
        CavernsArt {
            fungus: ctx.assets.load_sheet(gfx, "caverns_fungus", art::CAVERNS_FUNGUS, Pivot::BottomCenter).expect("the caverns' fungus"),
            bat: ctx.assets.load_sheet(gfx, "caverns_bat", art::CAVERNS_BAT, Pivot::Center).expect("the caverns' bat"),
            cookie: roof_cookie(gfx),
            fall: waterfall_sprite(gfx),
        }
    }
}

/// The places the piece is built round, read from the map.
#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Spots {
    pub start: [f32; 2],
    /// The dam's box.
    pub dam_min: [f32; 2],
    pub dam_max: [f32; 2],
    /// Where the moonlight through the two cracks over the bank lands on the floor, between
    /// their rays: the hero stops there to look up.
    pub ray_x: f32,
    /// Where the waterfall leaves the roof.
    pub waterfall: [f32; 2],
    pub exit_min: [f32; 2],
    pub exit_max: [f32; 2],
    /// The world's size.
    pub size: [f32; 2],
}

/// A glowing fungus: an actor, which carries its light.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Fungus {
    id: ActorId,
    at: Vec2,
    drowned: bool,
}

/// A bat: flits under the roof until the dam goes, then flees.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Bat {
    id: ActorId,
    home: Vec2,
    fled: bool,
}

/// A stretch of still water to draw a water volume over: its top-left and size.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Pool {
    min: Vec2,
    size: Vec2,
}

#[derive(Clone)]
pub struct Caverns {
    spots: Spots,
    /// Where the moonlight through each crack in the roof comes from.
    rays: Vec<Vec2>,
    fungus: Vec<Fungus>,
    bats: Vec<Bat>,
    /// The terrain pixels of moss that glows until the water covers it.
    moss: Arc<Vec<(u16, u16)>>,
    /// Solid pixels of the dam at first.
    dam_rock: u32,
    /// The hero's blasts counted at the end of the last tick.
    blasts: u32,
    /// The tick the dam gave way, and the tick the flood settled.
    broken_at: Option<u64>,
    settled_at: Option<u64>,
    /// Ticks in a row with little water moving, after the break.
    still: u64,
    /// The moments taken, a bit each.
    taken: u8,
    /// Water pixels moved in the last tick.
    flowing: u32,
    /// Ticks in a row the hero has stood in the moonlight over the bank.
    lit: u32,
    /// How far the camera lets the hero go from the middle of the view: it grows while the
    /// camera holds on the dam, and shrinks when it lets go, so that the view pans.
    framing: f32,
    /// What `draw` shows of the water: still stretches, where the flood runs and how hard,
    /// and where the waterfall lands.
    pools: Vec<Pool>,
    flow: Vec<(Vec2, Vec2)>,
    fall_to: f32,
}

const MOMENTS: &[&str] = &["glow", "godrays", "flood", "after"];

impl Caverns {
    fn take(&mut self, stage: &mut Stage, k: usize) {
        if self.taken & (1 << k) == 0 {
            self.taken |= 1 << k;
            stage.moment(MOMENTS[k]);
        }
    }

    /// The dam has given way.
    pub fn broken(&self) -> bool {
        self.broken_at.is_some()
    }

    /// The flood has run its course: the tick it settled.
    pub fn settled(&self) -> Option<u64> {
        self.settled_at
    }

    pub fn spots(&self) -> &Spots {
        &self.spots
    }

    /// Where each fungus stands, and whether the water has covered it.
    pub fn fungus(&self) -> impl Iterator<Item = (Vec2, bool)> + '_ {
        self.fungus.iter().map(|f| (f.at, f.drowned))
    }
}

/// What the caverns' setup builds from, made from their files alone: the map with its
/// roof, the tileset, where the dam stands (its top-left on the lower half, and its size),
/// the terrain pixels of moss with the solidity each glows at, and the back wall, a row after
/// another.
struct Prepared {
    map: MapData,
    tileset: Tileset,
    dam_at: Vec2,
    dam_size: Vec2,
    moss: Arc<Vec<(u16, u16)>>,
    glow: Vec<u8>,
    back: Vec<Option<[u8; 3]>>,
}

/// The caverns' `Prepared`, made once a process: on the worker thread `SetPiece::warm`
/// runs during the fade into the caverns, or by `setup` if it is not there yet.
fn prepared() -> Result<&'static Prepared, String> {
    static PREPARED: Shared<Prepared> = Shared::new();
    shared(&PREPARED, || {
        let tiled = TiledMap::read(art::CAVERNS.map)?;
        let map = MapData::read(&tiled)?;
        let tileset = Tileset::read(&tiled)?;
        let map = map.with_roof(&tileset);
        // The dam's place, from its sprite: two of them, one on the other, mirrored, so that it
        // holds back a reservoir taller than the sprite.
        let dam = decode_aseprite(Path::new(art::CAVERNS_DAM), Pivot::BottomCenter)?;
        let whole = &dam.images[dam.tags.iter().find(|t| t.name == "whole").map_or(0, |t| t.from)];
        let dam_at = (map.point("dam") - Vec2::new(whole.pivot.0 as f32, whole.pivot.1 as f32)).round();
        let (w, h) = ((map.cols * TILE) as u32, (map.rows * TILE) as u32);
        let (mut moss, mut glow) = (Vec::new(), Vec::new());
        let mut back = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                if let Some((_, g)) = map.ground(&tileset, x as i32, y as i32)
                    && g > 0.0
                {
                    moss.push((x as u16, y as u16));
                    // A solid pixel glows by how far short of opaque it is (SPEC 13.1).
                    glow.push(255 - (g * MOSS_GLOW * 253.0) as u8);
                }
                back.push(map.back(&tileset, x as i32, y as i32).map(|_| back_wall(x as i32, y as i32)));
            }
        }
        let dam_size = Vec2::new(whole.w as f32, whole.h as f32);
        Ok(Prepared { map, tileset, dam_at, dam_size, moss: Arc::new(moss), glow, back })
    })
}

impl SetPiece for Caverns {
    fn setup(ctx: &mut Ctx, stage: &mut Stage, _past: &Past) -> Self {
        let Prepared { map, tileset, dam_at, dam_size, moss, glow, back } = prepared().expect("the caverns' map, tileset and dam");
        let (map, tileset, dam_at) = (map, tileset, *dam_at);
        clear_tiles(ctx);
        let size = Vec2::new((map.cols * TILE) as f32, (map.rows * TILE) as f32);
        let (exit_min, exit_max) = map.rect("exit");
        let start = map.point("start");
        let rays = map.cracks(tileset);
        let spots = Spots {
            start: start.into(),
            dam_min: (dam_at - Vec2::new(0.0, DAM_RISE)).into(),
            dam_max: (dam_at + *dam_size).into(),
            ray_x: {
                // The two cracks nearest the dam on its near side; the bank's floor is a step
                // above the start's.
                let bank: Vec<Vec2> = rays.iter().copied().filter(|r| r.x < dam_at.x).rev().take(2).collect();
                let floor = start.y - TILE as f32;
                bank.iter().map(|r| r.x + (floor - r.y) * MOON.x / MOON.y).sum::<f32>() / bank.len().max(1) as f32
            },
            waterfall: map.point("waterfall").into(),
            exit_min: exit_min.into(),
            exit_max: exit_max.into(),
            size: size.into(),
        };

        // The cave is the map's terrain layers: ground, moss, the dam, the pool and the reservoir.
        let w = size.x as u32;
        let terrain = ctx.world.terrain.as_mut().expect("the caverns' map has terrain layers");
        // The bomb's heat does not boil the reservoir: steam would cling under the roof.
        let water = MaterialDef { hot_at: 0, ..terrain.material_def(Material::Water).clone() };
        terrain.redefine_material(Material::Water, water);
        // Moss glows: a tile cannot hold that, so the moss pixels are made less than opaque.
        for (&(x, y), &solidity) in moss.iter().zip(glow) {
            let (x, y) = (x as u32, y as u32);
            if let (Some(material), Some(rgba)) = (terrain.material_at(x as i32, y as i32), terrain.pixel(x as i32, y as i32)) {
                terrain.remake_pixel(x, y, Some(([rgba[0], rgba[1], rgba[2], solidity], material)));
            }
        }
        terrain.generate_back(|x, y| back[(y * w + x) as usize]);
        terrain.back_dim = 0.75;
        // Enough of the past to turn the whole flood back with the hourglass.
        terrain.keep_edits(FLOOD_EDITS);
        terrain.set_fragments(Some(FragmentSettings::default()));
        let dam_rock = count_solid(terrain, Vec2::from(spots.dam_min), Vec2::from(spots.dam_max));

        // The fungus and the bats.
        let caverns = stage.art.caverns;
        let glow = ctx.assets.sheet(caverns.fungus).tag("glow");
        let fly = ctx.assets.sheet(caverns.bat).tag("fly");
        let fungus = map
            .points("fungus")
            .enumerate()
            .filter_map(|(k, at)| {
                let body = Actor {
                    sheet: Some(caverns.fungus),
                    anim: glow,
                    layer: PROP_LAYER,
                    gravity: 0.0,
                    collides: false,
                    flip: k % 2 == 1,
                    light_radius: FUNGUS_LIGHT.0,
                    light_color: Color::hex(0x6fe0b0),
                    light_intensity: FUNGUS_LIGHT.1,
                    ignores_liquid: true,
                    ..Actor::at(at)
                };
                ctx.actors.spawn(body).map(|id| Fungus { id, at, drowned: false })
            })
            .collect();
        let bats = map
            .points("bat")
            .filter_map(|home| {
                let body = Actor { sheet: Some(caverns.bat), anim: fly, layer: BAT_LAYER, gravity: 0.0, collides: false, ignores_liquid: true, ..Actor::at(home) };
                ctx.actors.spawn(body).map(|id| Bat { id, home, fled: false })
            })
            .collect();

        // The look: dark, lit by what glows.
        let s = &mut ctx.gfx.settings;
        s.lighting = true;
        s.gi = Gi::radiance_cascades();
        s.ambient = Color::linear(0.18, 0.24, 0.45);
        // Little dither: the dark stays clean, and the shapes read.
        s.dither = 0.3;
        (s.sky_top, s.sky_bottom) = (Color::hex(0x232540), Color::hex(0x34385a));
        s.bloom = 0.9;
        s.emissive_scale = 1.4;
        // The fluid carries the spores and the spray, and calms soon after a push.
        // Its dye is cold mist, even the bomb's hot puff: spray hangs in the air, nothing burns.
        let mist = FluidLook {
            thin: Color::linear(0.3, 0.42, 0.55),
            thick: Color::linear(0.12, 0.2, 0.3),
            warm: Color::linear(0.4, 0.55, 0.65),
            hot: Color::linear(0.55, 0.7, 0.8),
            opacity: 0.55,
            glow: 0.0,
            lit: true,
            gi_emit: 0.0,
            smoke_occlude: 0.0,
        };
        s.fluid = Some(FluidSettings { buoyancy: 0.0, keep_velocity: 0.97, keep_dye: 0.96, look: mist, ..FluidSettings::default() });
        s.cycles = vec![Cycle::new(2, 7.0)];
        s.volumetrics.density = 1.0;
        s.volumetrics.dust_strength = 0.5;
        let floating = ParticleKind { gravity: -0.004, drag: 0.01, collide: false, fade_ticks: 40.0, flutter: 0.4, emissive: 1.6, fluid: 1.0, layer: 45, ..Default::default() };
        ctx.gfx.particles.set_kind(K_SPORE, floating);
        ctx.gfx.particles.set_kind(K_SPRAY, ParticleKind { gravity: 0.07, emissive: 0.5, flutter: 0.0, fade_ticks: 14.0, fluid: 0.25, layer: 44, ..floating });
        ctx.gfx.particles.set_kind(K_MOTE, ParticleKind { gravity: 0.0005, drag: 0.02, flutter: 0.5, emissive: 0.45, fluid: 0.6, fade_ticks: 60.0, layer: 44, ..floating });

        let art: Art = stage.art;
        stage.hero.place(ctx, &art, start);
        stage.bounds = (Vec2::ZERO, size);
        Caverns {
            spots,
            rays,
            fungus,
            bats,
            moss: moss.clone(),
            dam_rock,
            blasts: stage.hero.blasts,
            broken_at: None,
            settled_at: None,
            still: 0,
            taken: 0,
            flowing: 0,
            lit: 0,
            framing: 0.0,
            pools: Vec::new(),
            flow: Vec::new(),
            fall_to: 0.0,
        }
    }

    fn warm() {
        // An error is kept, for `setup` to report.
        let _ = prepared();
    }

    fn moments() -> &'static [&'static str] {
        MOMENTS
    }

    fn pilot() -> Box<dyn Section> {
        Box::new(CavernsPilot::default())
    }

    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let (tick, hero) = (stage.tick, stage.hero_at());
        let (dam_min, dam_max) = (Vec2::from(self.spots.dam_min), Vec2::from(self.spots.dam_max));
        if stage.ticks() == GLOW_PICTURE {
            self.take(stage, 0);
        }
        self.lit = if (hero.x - self.spots.ray_x).abs() < 8.0 { self.lit + 1 } else { 0 };
        if self.lit == RAYS_PICTURE {
            self.take(stage, 1);
        }
        // The camera holds on the dam from when the hero first comes up to it until the flood
        // has settled, then pans back to the hero. A player who walks well away before the
        // dam breaks gets the camera back too.
        let released = self.settled_at.is_some_and(|at| tick >= at + DAM_SHOT_AFTER);
        let near = hero.x > dam_min.x - 30.0;
        let holding = !released && (near || (self.framing > 0.0 && (self.broken() || hero.x > dam_min.x - 200.0)));
        self.framing = if holding { (self.framing + 2.0).min(DAM_SHOT) } else { (self.framing - 0.75).max(0.0) };
        stage.cam.dead_zone.x = self.framing;
        if hero.x > dam_min.x - 90.0 && !self.broken() {
            stage.need(Verb::Bomb);
        }
        let Some(terrain) = ctx.world.terrain.as_mut() else { return };
        self.flowing = terrain.events().total(MaterialEvent::Flowed);
        terrain.material_steps = if self.broken() && self.settled_at.is_none() { FLOOD_STEPS } else { 1 };
        // The dam gives way when a blast has taken a bite out of it (the pick only chips it):
        // the rest bursts, in four blasts, and what they cut free falls as Fragments. A rock
        // that lands on the cave's floor holds the water behind it back to its own height, so
        // nothing large may come down between the dam and the hero or in the breach. The crown
        // and the near foot go while the rest still holds them up; the middle then lets the
        // reservoir out and frees the far shoulder, which falls into it and sinks; the last
        // opens the breach down to the floor.
        let blasted = std::mem::replace(&mut self.blasts, stage.hero.blasts) != stage.hero.blasts;
        if self.broken_at.is_none() && blasted && (count_solid(terrain, dam_min, dam_max) as f32) < self.dam_rock as f32 * DAM_GIVES {
            self.broken_at = Some(tick);
        }
        let mid = (dam_min + dam_max) * 0.5;
        let burst = match self.broken_at.map(|at| tick - at) {
            Some(0) => Some((Vec2::new(mid.x - 6.0, dam_min.y + 8.0), 15.0)),
            Some(3) => Some((Vec2::new(mid.x + 6.0, mid.y), 16.0)),
            Some(6) => Some((Vec2::new(dam_min.x + 4.0, dam_max.y - 16.0), 16.0)),
            Some(9) => Some((Vec2::new(dam_max.x - 8.0, dam_max.y - 10.0), 16.0)),
            _ => None,
        };
        // The water closes over the moss: it goes dark.
        let drowned_moss: Vec<(u16, u16)> = self.moss.iter().copied().filter(|&(x, y)| terrain.pixel(x as i32, y as i32).is_some_and(|p| p[3] < 255) && terrain.liquid_at(x as i32, y as i32 - 1)).collect();
        for &(x, y) in &drowned_moss {
            let at = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            terrain.carve_circle(at, 0.5, |_| {});
            terrain.paint_material(at, 0.5, DROWNED_MOSS, Material::Rock);
        }
        let terrain = &*terrain;
        // ... and over the fungus.
        let mut drowned_now = Vec::new();
        for f in self.fungus.iter_mut().filter(|f| !f.drowned) {
            if terrain.liquid(f.at - Vec2::new(0.0, 5.0)) {
                f.drowned = true;
                drowned_now.push(f.at);
            }
        }
        // The flood's picture: the surge at its height, spores swept along it.
        if self.broken_at.is_some_and(|at| tick >= at + FLOOD_PICTURE) {
            self.take(stage, 2);
        }
        let fall = Vec2::from(self.spots.waterfall);
        self.fall_to = (fall.y as i32..self.spots.size[1] as i32).find(|&y| terrain.liquid_at(fall.x as i32, y) || terrain.solid_at(fall.x as i32, y)).unwrap_or(0) as f32;
        // What the camera can see of the water, and a margin.
        let seen = {
            let (x, half) = (stage.cam.center().x, stage.cam.view.x * 0.5 + 24.0);
            ((x - half).max(0.0) as i32, (x + half).min(self.spots.size[0]) as i32)
        };
        self.pools = still_water(terrain, seen);
        self.flow = if self.broken() && self.settled_at.is_none() { flood_front(terrain, seen, dam_max.x, self.flowing) } else { Vec::new() };
        if let Some((p, r)) = burst {
            // The dam bursts with water, not fire: no heat, no hot puff of smoke, a cold
            // flash, and the water's spray thrown out over the shelf.
            if let Some(t) = ctx.world.terrain.as_mut() {
                // No rock is thrown as pixels: one that comes down on water stays where it
                // touched it, in the air once the water has gone, and a Fragment that falls
                // on it stays there too.
                let solids = std::mem::replace(&mut t.thrown.solids, 0.0);
                t.explode(p, r, 0, |_| {});
                t.thrown.solids = solids;
            }
            ctx.impact(Impact { strength: 0.0, intensity: 1.2, ..Impact::at(p).power(0.8).color(Color::hex(0x8cd0dc)) });
            for k in 0..36u64 {
                let (a, b) = (noise(tick, 500 + k), noise(tick, 600 + k));
                let vel = Vec2::new(-0.6 - a * 2.2, -1.6 * b - 0.3);
                ctx.gfx.particles.spawn(Spawn { pos: p + Vec2::new((a - 0.5) * 12.0, (b - 0.5) * 16.0), vel, rgb: if k % 3 == 0 { SPORE } else { SPRAY }, life: 40.0 + a * 40.0, kind: K_SPRAY });
            }
            player::play(ctx, art::SFX_BOMB_NAME, 0.5);
            for bat in &mut self.bats {
                bat.fled = true;
            }
        }
        // A drowned fungus shows its dark look, and its light fades out.
        let drowned = ctx.assets.sheet(stage.art.caverns.fungus).tag("drowned");
        for f in self.fungus.iter().filter(|f| f.drowned) {
            if let Some(body) = ctx.actors.get_mut(f.id) {
                if body.light_intensity == FUNGUS_LIGHT.1 {
                    body.anim = drowned;
                }
                body.light_intensity = (body.light_intensity - FADE).max(0.0);
            }
        }
        for at in drowned_now {
            for k in 0..14u32 {
                let a = k as f32 / 14.0 * std::f32::consts::TAU;
                let vel = Vec2::new(a.cos() * 0.6, -0.4 - a.sin().abs() * 0.6);
                ctx.gfx.particles.spawn(Spawn { pos: at - Vec2::new(0.0, 6.0), vel, rgb: SPORE, life: 150.0 + (k * 7 % 40) as f32, kind: K_SPORE });
            }
        }
        // The flood settles.
        if let Some(at) = self.broken_at
            && self.settled_at.is_none()
            && tick > at + SETTLE_SOONEST
        {
            self.still = if self.flowing < STILL_PIXELS { self.still + 1 } else { 0 };
            if self.still >= STILL_TICKS || tick >= at + SETTLE_LATEST {
                self.settled_at = Some(tick);
                self.take(stage, 3);
            }
        }
        // Spores drift up from the fungus that still glows; where the flood falls, it throws up
        // spray.
        for (k, f) in self.fungus.iter().enumerate() {
            if !f.drowned && (tick + k as u64 * 5).is_multiple_of(13) {
                let r = noise(tick, k as u64);
                let pos = f.at + Vec2::new((r - 0.5) * 12.0, -8.0);
                ctx.gfx.particles.spawn(Spawn { pos, vel: Vec2::new((r - 0.5) * 0.2, -0.15), rgb: SPORE, life: 180.0 + r * 120.0, kind: K_SPORE });
            }
        }
        for (k, &(at, vel)) in self.flow.iter().enumerate() {
            // Where it falls it throws spray every other tick; where it runs, now and then.
            let falls = vel.y > vel.x.abs() * 0.4;
            if (tick + k as u64).is_multiple_of(if falls { 2 } else { 4 }) && vel.length() > 0.5 {
                let r = noise(tick, 100 + k as u64);
                let v = vel * 0.5 + Vec2::new((r - 0.5) * 0.6, -0.5 - r * 0.5);
                ctx.gfx.particles.spawn(Spawn { pos: at + Vec2::new((r - 0.5) * 8.0, -1.0), vel: v, rgb: SPRAY, life: 24.0 + r * 20.0, kind: K_SPRAY });
            }
        }
        // Dust hangs in the moonlight where the camera can see it.
        for (k, &at) in self.rays.iter().enumerate() {
            if (at.x - stage.cam.center().x).abs() > stage.cam.view.x * 0.5 + 40.0 || !(tick + k as u64 * 3).is_multiple_of(7) {
                continue;
            }
            let (r, q) = (noise(tick, 300 + k as u64), noise(tick, 400 + k as u64));
            let along = 50.0 + r * 100.0;
            let pos = at + MOON.normalize() * along + MOON.perp().normalize() * (q - 0.5) * along * RAY_SPREAD * 1.6;
            if ctx.world.terrain.as_ref().is_some_and(|t| t.solid(pos)) {
                continue;
            }
            ctx.gfx.particles.spawn(Spawn { pos, vel: Vec2::new((q - 0.5) * 0.08, 0.02), rgb: MOTE, life: 150.0 + r * 90.0, kind: K_MOTE });
        }
        self.fly_bats(ctx, stage.art.caverns, tick);
    }

    fn draw(&self, frame: &mut Frame, stage: &Stage) {
        let art = stage.art.caverns;
        let t = (stage.tick as f32 + frame.alpha()) / 60.0;
        // The hourglass at the hero's hip glows faintly, so the hero reads in the dark.
        let hip = stage.hero.at - Vec2::new(stage.hero.facing * 3.0, 9.0);
        frame.light(Light::point(hip, HOURGLASS_GLOW.0).color(Color::hex(0xd4b27a)).intensity(HOURGLASS_GLOW.1));
        // Moonlight through the cracks in the roof, in strands between the roots hanging over
        // them, which sway a little.
        for &at in &self.rays {
            // The waterfall's crack lights the water more than the air.
            let fall = (at.x - self.spots.waterfall[0]).abs() < 16.0;
            frame.light(
                Light::spot(at, RAY_REACH, MOON.normalize(), RAY_SPREAD)
                    .color(Color::linear(0.45, 0.6, 1.0))
                    .intensity(1.5)
                    .shadow(Shadow::Hard)
                    .volumetric(if fall { 0.9 } else { 2.2 })
                    .cookie(art.cookie)
                    .cookie_offset(Vec2::new((t * 0.4).sin() * 0.03, 0.0)),
            );
        }
        // The waterfall, in water colours that cycle, down to the pool's surface.
        let top = Vec2::from(self.spots.waterfall);
        let mut y = top.y;
        while y < self.fall_to {
            frame.sprite(art.fall, Vec2::new(top.x - 2.0, y)).layer(WATER_LAYER).crop(5, (self.fall_to - y).min(16.0) as u32).emissive(0.05);
            y += 16.0;
        }
        // Still water gets a water volume. While the flood runs, the water is left to its
        // pixels: the volumes fade out at the break, and back in once it has settled, so that
        // none pops in and out as the surface moves.
        let now = stage.tick as f32 + frame.alpha();
        let still = match (self.broken_at, self.settled_at) {
            (None, _) => 1.0,
            (Some(at), None) => 1.0 - (now - at as f32) / 20.0,
            (Some(_), Some(at)) => (now - at as f32) / 90.0,
        }
        .clamp(0.0, 1.0);
        for p in self.pools.iter().filter(|_| still > 0.0) {
            frame
                .water(p.min, p.size)
                .shallow(Color::hex(0x4a96b0))
                .deep(Color::hex(0x1c3a5a))
                .opacity(0.75 * still)
                .reflection(0.25 * still)
                .refraction(still)
                .caustics(0.3 * still)
                // No foam: it would outline the rock under the water.
                .foam(0.0, Color::BLACK)
                .surface_highlight(Color::hex(0x8cd0dc))
                .layer(WATER_LAYER);
        }
        // The flood pushes the air, and throws up mist: all along it as it bursts out, and
        // after that where it falls over a step.
        let burst = self.broken_at.map_or(0.0, |at| 1.0 - (now - at as f32) / 100.0).max(0.0);
        for &(at, vel) in &self.flow {
            frame.fluid_impulse(at, vel, 14.0);
            let falls = vel.y > vel.x.abs() * 0.4;
            let mist = 0.45 * burst + if falls { 0.25 } else { 0.0 };
            if mist > 0.0 {
                frame.fluid_emit(at - Vec2::new(0.0, 3.0), [mist * vel.length(), 0.0, 0.0, 0.0], 9.0);
            }
        }
    }

    fn done(&self, stage: &Stage) -> bool {
        let at = stage.hero_at();
        let (min, max) = (Vec2::from(self.spots.exit_min), Vec2::from(self.spots.exit_max));
        at.x >= min.x && at.x <= max.x && at.y >= min.y && at.y <= max.y + 1.0
    }

    fn hash_into(&self, hash: &mut StateHash) {
        let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
        hash.write_pod(&[n(self.broken_at), n(self.settled_at), self.still, self.taken as u64, self.blasts as u64, self.lit as u64, self.framing.to_bits() as u64]);
        let bits = |flags: &mut dyn Iterator<Item = bool>| flags.enumerate().fold(0u64, |acc, (k, on)| acc | (on as u64) << (k % 64));
        hash.write_pod(&[bits(&mut self.fungus.iter().map(|f| f.drowned)), bits(&mut self.bats.iter().map(|b| b.fled))]);
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        voidlith::save::to_json(&CavernsSave {
            spots: self.spots,
            rays: self.rays.iter().map(|&r| r.into()).collect(),
            fungus: self.fungus.iter().map(|f| (f.id.to_number(), f.at.into(), f.drowned)).collect(),
            bats: self.bats.iter().map(|b| (b.id.to_number(), b.home.into(), b.fled)).collect(),
            moss: self.moss.to_vec(),
            dam_rock: self.dam_rock,
            blasts: self.blasts,
            broken_at: self.broken_at,
            settled_at: self.settled_at,
            still: self.still,
            taken: self.taken,
            lit: self.lit,
            framing: self.framing,
        })
    }

    fn load(bytes: &[u8]) -> Result<Self, String> {
        let s: CavernsSave = voidlith::save::from_json(bytes)?;
        Ok(Caverns {
            spots: s.spots,
            rays: s.rays.into_iter().map(Vec2::from).collect(),
            fungus: s.fungus.into_iter().map(|(id, at, drowned)| Fungus { id: ActorId::from_number(id), at: at.into(), drowned }).collect(),
            bats: s.bats.into_iter().map(|(id, home, fled)| Bat { id: ActorId::from_number(id), home: home.into(), fled }).collect(),
            moss: Arc::new(s.moss),
            dam_rock: s.dam_rock,
            blasts: s.blasts,
            broken_at: s.broken_at,
            settled_at: s.settled_at,
            still: s.still,
            taken: s.taken,
            lit: s.lit,
            framing: s.framing,
            flowing: 0,
            pools: Vec::new(),
            flow: Vec::new(),
            fall_to: 0.0,
        })
    }
}

/// What a save keeps of the piece.
#[derive(Serialize, Deserialize)]
struct CavernsSave {
    spots: Spots,
    rays: Vec<[f32; 2]>,
    fungus: Vec<(f64, [f32; 2], bool)>,
    bats: Vec<(f64, [f32; 2], bool)>,
    moss: Vec<(u16, u16)>,
    dam_rock: u32,
    blasts: u32,
    broken_at: Option<u64>,
    settled_at: Option<u64>,
    still: u64,
    taken: u8,
    lit: u32,
    framing: f32,
}

impl Caverns {
    /// The bats flit in loops near home; once the dam goes they flee up and away.
    fn fly_bats(&mut self, ctx: &mut Ctx, art: CavernsArt, tick: u64) {
        let flee = ctx.assets.sheet(art.bat).tag("flee");
        for (k, bat) in self.bats.iter().enumerate() {
            let Some(body) = ctx.actors.get_mut(bat.id) else { continue };
            if bat.fled {
                if body.vel.y > -1.2 {
                    body.anim = flee;
                    body.vel = Vec2::new(if k % 2 == 0 { 1.4 } else { -1.2 }, -1.6);
                }
            } else {
                let t = tick as f32 / 60.0 + k as f32 * 2.1;
                let want = bat.home + Vec2::new((t * 0.9).sin() * 40.0, (t * 1.7).sin() * 10.0);
                body.vel = (want - body.pos) * 0.08;
            }
            body.flip = body.vel.x < 0.0;
        }
    }
}

/// The caverns' map, read as data: the tile ids of its ground and back layers by cell, and
/// its objects.
struct MapData {
    cols: i32,
    rows: i32,
    ground: Vec<u32>,
    back: Vec<u32>,
    /// The first open pixel under the roof, by column.
    roof: Vec<i32>,
    objects: Vec<TiledObject>,
}

/// The objects the piece needs one of, checked when the map is read.
const NEEDED: [&str; 6] = ["pool", "flood", "dam", "exit", "start", "waterfall"];

impl MapData {
    fn read(map: &TiledMap) -> Result<MapData, String> {
        for name in NEEDED {
            object(map, name)?;
        }
        Ok(MapData { cols: map.size.0 as i32, rows: map.size.1 as i32, ground: layer_ids(map, "ground")?, back: layer_ids(map, "back")?, roof: Vec::new(), objects: map.objects.clone() })
    }

    /// Finds the roof over each column, for the stalactites.
    fn with_roof(mut self, ts: &Tileset) -> MapData {
        self.roof = (0..self.cols * TILE).map(|x| (0..self.rows * TILE).find(|&y| !self.rock(ts, x, y)).unwrap_or(0)).collect();
        self
    }

    /// Where the light through each crack in the roof comes from: above the middle of each
    /// run of columns open at the top, inside the crack.
    fn cracks(&self, ts: &Tileset) -> Vec<Vec2> {
        let width = self.cols * TILE;
        let mut out = Vec::new();
        let mut x = 0;
        while x < width {
            if self.rock(ts, x, 0) {
                x += 1;
                continue;
            }
            let from = x;
            while x < width && !self.rock(ts, x, 0) {
                x += 1;
            }
            let mid = (from + x) / 2;
            // The roof's underside beside the crack.
            let roof = [mid - TILE * 2, mid + TILE * 2].iter().filter_map(|&c| self.roof.get(c.clamp(0, width - 1) as usize)).copied().max().unwrap_or(0);
            out.push(Vec2::new(mid as f32, (roof as f32 - RAY_APEX).round()));
        }
        out
    }

    fn points<'a>(&'a self, name: &'a str) -> impl Iterator<Item = Vec2> + 'a {
        self.objects.iter().filter(move |o| o.name == name).map(|o| o.pos)
    }

    fn point(&self, name: &str) -> Vec2 {
        self.points(name).next().expect("a needed object, checked when the map was read")
    }

    /// A rectangle object's top-left and bottom-right.
    fn rect(&self, name: &str) -> (Vec2, Vec2) {
        let o = self.objects.iter().find(|o| o.name == name).expect("a needed object, checked when the map was read");
        (o.pos, o.pos + o.size)
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.cols * TILE && y < self.rows * TILE
    }

    /// The gid of a layer's tile at a world pixel inside the map.
    fn gid(&self, layer: &[u32], x: i32, y: i32) -> u32 {
        layer[((y / TILE) * self.cols + x / TILE) as usize]
    }

    /// The ground at a world pixel: its colour and how much it glows, 0 to 1. Outside the
    /// map is rock.
    fn ground(&self, ts: &Tileset, x: i32, y: i32) -> Option<([u8; 4], f32)> {
        if !self.inside(x, y) {
            return Some(([0x15, 0x16, 0x27, 255], 0.0));
        }
        let gid = self.gid(&self.ground, x, y);
        if !GROUND_TILES.contains(&gid.wrapping_sub(1)) {
            return None;
        }
        let c = ts.pixel(gid - 1, x, y);
        (c[3] > 127).then(|| ([c[0], c[1], c[2], 255], ts.glow(gid - 1, x, y) as f32 / 255.0))
    }

    /// Whether the ground has rock at a world pixel.
    fn rock(&self, ts: &Tileset, x: i32, y: i32) -> bool {
        self.ground(ts, x, y).is_some()
    }

    /// The back wall's colour at a world pixel.
    fn back(&self, ts: &Tileset, x: i32, y: i32) -> Option<[u8; 3]> {
        if !self.inside(x, y) {
            return None;
        }
        let gid = self.gid(&self.back, x, y);
        BACK_TILES.contains(&gid.wrapping_sub(1)).then(|| {
            let c = ts.pixel(gid - 1, x, y);
            [c[0], c[1], c[2]]
        })
    }
}

/// The caverns' tileset picture, and how much each of its pixels glows by the glow side
/// file beside it (`<name>_e.png`), 0 to 255, in the red of each pixel.
struct Tileset {
    sheet: TileSheet,
    glow: TileSheet,
}

impl Tileset {
    fn read(map: &TiledMap) -> Result<Tileset, String> {
        let sheet = TileSheet::of(map)?;
        let glow_file = sheet.image.to_string_lossy().replace(".png", "_e.png");
        let glow = TileSheet::with_picture(glow_file.into(), TILE as u32, TILESET_COLUMNS)?;
        Ok(Tileset { sheet, glow })
    }

    /// Tile `id`'s pixel for world pixel (x, y).
    fn pixel(&self, id: u32, x: i32, y: i32) -> [u8; 4] {
        self.sheet.pixel(id, x.rem_euclid(TILE) as u32, y.rem_euclid(TILE) as u32)
    }

    /// How much tile `id`'s pixel for world pixel (x, y) glows.
    fn glow(&self, id: u32, x: i32, y: i32) -> u8 {
        let p = self.glow.pixel(id, x.rem_euclid(TILE) as u32, y.rem_euclid(TILE) as u32);
        if p[3] > 0 { p[0] } else { 0 }
    }
}

/// The cave's back wall at a world pixel: boulders, each with a dark seam round it and a pale
/// rim along its top, in the night-sky ramp, so that light finds shapes behind the hero.
fn back_wall(x: i32, y: i32) -> [u8; 3] {
    const W: i32 = 42;
    const H: i32 = 26;
    let hash = |a: i32, b: i32, salt: u64| noise(a as u64 & 0xffff | (b as u64 & 0xffff) << 16, salt);
    let (gx, gy) = (x.div_euclid(W), y.div_euclid(H));
    // The nearest and the next nearest boulder middles, rows squashed so boulders are wide.
    let mut near = [(f32::MAX, 0, 0, 0.0f32); 2];
    for cy in gy - 1..=gy + 1 {
        for cx in gx - 1..=gx + 1 {
            let px = (cx * W) as f32 + (cy.rem_euclid(2) * W / 2) as f32 + hash(cx, cy, 1) * W as f32 * 0.8;
            let py = (cy * H) as f32 + hash(cx, cy, 2) * H as f32 * 0.8;
            let (dx, dy) = (x as f32 + 0.5 - px, (y as f32 + 0.5 - py) * 1.5);
            let d = (dx * dx + dy * dy).sqrt();
            if d < near[0].0 {
                near = [(d, cx, cy, dy), near[0]];
            } else if d < near[1].0 {
                near[1] = (d, cx, cy, dy);
            }
        }
    }
    let ((d1, cx, cy, dy), (d2, ..)) = (near[0], near[1]);
    let seam = d2 - d1;
    if seam < 1.6 {
        [0x0a, 0x0a, 0x12]
    } else if seam < 3.2 && dy < 0.0 {
        [0x34, 0x38, 0x5a]
    } else if dy > H as f32 * 0.35 || hash(cx, cy, 3) < 0.3 {
        [0x15, 0x16, 0x27]
    } else {
        [0x23, 0x25, 0x40]
    }
}

/// Solid pixels in a box of the terrain.
fn count_solid(t: &Terrain, min: Vec2, max: Vec2) -> u32 {
    let mut n = 0;
    for y in min.y as i32..max.y as i32 {
        for x in min.x as i32..max.x as i32 {
            n += t.solid_at(x, y) as u32;
        }
    }
    n
}

/// The stretches of water lying still between columns `left` and `right`: runs of columns
/// whose water's top is at the same height, resting on ground and held at both ends by
/// ground or more water, so that a sheet pouring over an edge or a film running along is
/// left to its pixels.
fn still_water(t: &Terrain, (left, right): (i32, i32)) -> Vec<Pool> {
    let h = t.size().1 as i32;
    let held = |x: i32, y: i32| t.solid_at(x, y) || t.liquid_at(x, y);
    let mut out = Vec::new();
    let mut run: Option<(i32, i32, i32)> = None; // (first x, top, bottom)
    for x in left..=right {
        let column = (x < right)
            .then(|| {
                let top = (0..h).find(|&y| t.liquid_at(x, y) && t.liquid_at(x, y + 1))?;
                let bottom = (top..h).find(|&y| !t.liquid_at(x, y)).unwrap_or(h);
                t.solid_at(x, bottom).then_some((top, bottom))
            })
            .flatten();
        match (run, column) {
            (Some((x0, top, bottom)), Some((ct, cb))) if (ct - top).abs() <= 1 => run = Some((x0, top.min(ct), bottom.max(cb))),
            _ => {
                if let Some((x0, top, bottom)) = run
                    && x - x0 >= 6
                    && bottom - top >= 5
                    && held(x0 - 1, top + 2)
                    && held(x, top + 2)
                    && out.len() < 12
                {
                    out.push(Pool { min: Vec2::new(x0 as f32, top as f32), size: Vec2::new((x - x0) as f32, (bottom - top) as f32) });
                }
                run = column.map(|(ct, cb)| (x, ct, cb));
            }
        }
    }
    out
}

/// Where the flood runs between columns `left` and `right`, as points on its surface and the
/// way it goes, for pushing the fluid: along the water from the dam toward the basin, and
/// down where it falls.
fn flood_front(t: &Terrain, (left, right): (i32, i32), from_x: f32, flowing: u32) -> Vec<(Vec2, Vec2)> {
    let strength = (flowing as f32 / 400.0).min(1.0);
    if strength <= 0.05 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (h, mut x) = (t.size().1 as i32, (from_x as i32).min(right));
    while x > left && out.len() < 10 {
        if let Some(top) = (0..h).find(|&y| t.liquid_at(x, y)) {
            let down = if t.liquid_at(x, top + 6) { 0.2 } else { 0.9 };
            out.push((Vec2::new(x as f32, top as f32 + 2.0), Vec2::new(-1.4, down) * strength));
        }
        x -= 24;
    }
    out
}

/// A number from 0 to 1, the same for the same tick and salt.
fn noise(tick: u64, salt: u64) -> f32 {
    let mut v = tick.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ salt.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v ^= v >> 31;
    v = v.wrapping_mul(0x94d0_49bb_1331_11eb);
    (v >> 40) as f32 / (1u64 << 24) as f32
}

/// The light cookie over the cracks: roots hanging over them, strands of light between.
fn roof_cookie(gfx: &mut Renderer) -> Sprite {
    const S: u32 = 32;
    let mut rgba = Vec::with_capacity((S * S * 4) as usize);
    for y in 0..S {
        for x in 0..S {
            let (fx, fy) = (x as f32 / S as f32 * std::f32::consts::TAU, y as f32 / S as f32 * std::f32::consts::TAU);
            let strands = (fx * 3.0 + fy.sin() * 0.6).sin() + 0.5 * (fx * 7.0 - fy.cos() * 0.8).sin();
            let v = if strands > 0.3 { 255 } else { 18 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    gfx.sprite_from_rgba(S, S, &rgba, (0, 0))
}

/// A strip of falling water, 5 by 16, in the palette's water ramp: colour cycling makes it
/// fall. Its edges are ragged, so the strips stacked down the fall do not read as a bar.
fn waterfall_sprite(gfx: &mut Renderer) -> Sprite {
    const ROWS: [&str; 16] = [
        ".012.", "0123.", ".2301", "1230.", ".301.", "3012.", ".1230", "2301.", ".3012", "0123.", ".230.", "2301.", ".012.", "1230.", ".3012", "3012.",
    ];
    let ramp = [0x1c3a5a_u32, 0x2a6080, 0x4a96b0, 0x8cd0dc];
    let legend: Vec<(char, u32)> = ramp.iter().enumerate().map(|(k, &c)| (char::from(b'0' + k as u8), c)).collect();
    gfx.sprite_from_rows(&ROWS, &legend, (0, 0))
}

/// The Autopilot's part in the caverns: it stands a while in the glow, wades the pool under
/// the waterfall, stops in the moonlight over the bank and looks up, tries the pick on the dam,
/// backs off and bombs it, watches the flood come at it from the bank in the moonlight, and once
/// it has settled climbs out through the empty reservoir, looking back once from the top of
/// the steps, and stops a moment among the last fungus that glow before it leaves.
#[derive(Default)]
struct CavernsPilot {
    step: u8,
    /// The tick the step began.
    since: u64,
    way: Way,
}

impl CavernsPilot {
    fn next(&mut self, tick: u64) {
        self.step += 1;
        self.since = tick;
        self.way = Way::default();
    }
}

/// How the pilot walks to where it is going and gets past what blocks it. It hops onto a
/// step it walks into; but where the blast left the dam's rock hanging over the sand the
/// flood brought down, a hop and the hero's step-up both hit the rock. That happens only
/// for some of the ticks the piece can begin at, as the materials move by the tick. So when
/// the hero has got no further for a while, it backs off a step, jumps at what blocks it and
/// swings the pick twice on the way up, until the way is clear.
#[derive(Default)]
struct Way {
    /// The furthest the hero has got, and the tick it last got further.
    furthest: Option<f32>,
    gained_at: u64,
    /// The tick it began to back off and jump, while it does.
    freeing: Option<u64>,
}

/// Ticks without headway before the hero works its way past what blocks it.
const STUCK_TICKS: u64 = 40;
/// Ticks it backs off for; then, from the jump, the ticks it swings the pick at, and
/// when it walks on.
const BACK_OFF: u64 = 8;
const SWINGS: [u64; 2] = [3, 15];
const FREED: u64 = 40;

impl Way {
    fn walk(&mut self, hands: &mut Hands, hero: &Actor, tick: u64, dir: f32) {
        if let Some(at) = self.freeing {
            match tick - at {
                t if t < BACK_OFF => hands.walk(-dir),
                t if t < FREED => {
                    hands.walk(dir);
                    let t = t - BACK_OFF;
                    if t == 0 {
                        hands.hold(Verb::Jump);
                    } else if SWINGS.contains(&t) {
                        hands.hold(Verb::Dig);
                    }
                }
                _ => (self.freeing, self.gained_at) = (None, tick),
            }
            return;
        }
        hands.walk(dir);
        if hero.hit_wall && hero.on_ground {
            hands.hold(Verb::Jump);
        }
        let x = hero.pos.x * dir;
        if self.furthest.is_none_or(|f| x > f + 0.5) {
            (self.furthest, self.gained_at) = (Some(x), tick);
        } else if tick >= self.gained_at + STUCK_TICKS {
            self.freeing = Some(tick);
        }
    }
}

/// Where the hero stands, by the dam's left edge: to dig at it, to throw at it, and to
/// watch the flood from; and, by the exit's left edge, where it looks back from and where it
/// stops among the last fungus.
const DIG_FROM: f32 = 10.0;
const THROW_FROM: f32 = 46.0;
const WATCH_FROM: f32 = 80.0;
const LOOK_BACK_FROM: f32 = 170.0;
const LAST_GLOW_FROM: f32 = 70.0;

impl Section for CavernsPilot {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands) {
        let (Some(c), Some(hero)) = (sight.piece::<Caverns>(), sight.hero()) else { return };
        let (tick, x) = (sight.tick, hero.pos.x);
        let waited = tick.saturating_sub(self.since);
        let spots = c.spots();
        let dam_x = spots.dam_min[0];
        match self.step {
            // Stands a while in the glow, then walks down into the pool and stops under the
            // waterfall.
            0 if sight.ticks() >= 300 => self.next(tick),
            1 if x >= spots.waterfall[0] - 14.0 => self.next(tick),
            1 => self.way.walk(hands, hero, tick, 1.0),
            2 if waited >= 150 => self.next(tick),
            // Up the bank into the moonlight, where it stops and looks up.
            3 if x >= spots.ray_x => self.next(tick),
            3 => self.way.walk(hands, hero, tick, 1.0),
            4 if waited >= 280 => self.next(tick),
            // Up to the dam; looks at it, swings the pick at it twice. It holds.
            5 if x >= dam_x - DIG_FROM => self.next(tick),
            5 => self.way.walk(hands, hero, tick, 1.0),
            6 if waited == 60 || waited == 88 => hands.hold(Verb::Dig),
            6 if waited >= 130 => self.next(tick),
            // Backs down to the bank, turns, and throws a bomb at it.
            7 if x <= dam_x - THROW_FROM => self.next(tick),
            7 => self.way.walk(hands, hero, tick, -1.0),
            8 if waited < 3 => hands.walk(1.0),
            8 if waited == 40 => hands.hold(Verb::Bomb),
            8 if waited >= 54 => self.next(tick),
            // Backs off to watch from the bank, in the moonlight.
            9 if x <= dam_x - WATCH_FROM => self.next(tick),
            9 => self.way.walk(hands, hero, tick, -1.0),
            // Turns to face the dam, and watches until the flood has settled and the dark with
            // it.
            10 if waited < 3 => hands.walk(1.0),
            10 if c.settled().is_some_and(|at| tick >= at + 330) => self.next(tick),
            // Out through the empty reservoir and up the steps, where it looks back.
            11 if x >= spots.exit_min[0] - LOOK_BACK_FROM => self.next(tick),
            11 => self.way.walk(hands, hero, tick, 1.0),
            12 if waited < 3 => hands.walk(-1.0),
            12 if waited >= 220 => self.next(tick),
            // On among the last fungus that glow, where it stops a moment, and out.
            13 if x >= spots.exit_min[0] - LAST_GLOW_FROM => self.next(tick),
            13 => self.way.walk(hands, hero, tick, 1.0),
            14 if waited >= 100 => self.next(tick),
            15 => self.way.walk(hands, hero, tick, 1.0),
            _ => {}
        }
    }
}
