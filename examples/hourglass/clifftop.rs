//! Set pieces 1 and 5, the Clifftop in a night storm and Dawn on the same clifftop.
//! They share one place, the terrain layers of the asset set's map: rock, a fringe of dry
//! grass that burns, a large dead tree in wood, and the top of the shaft, a hollow under a
//! thin crust. The engine makes that terrain when it enters the level. Each piece points
//! the camera itself (`direct`), so every shot is composed.
//!
//! **The Clifftop.** The miner stands on a crag at the cliff's edge, under the opening title
//! and the storm clouds. It drops to the grass and walks toward the dead tree; a bolt on the
//! hill ahead stops it short, and the storm gathers over the tree. Lightning splits the
//! trunk open and sets the crown alight; burning bark falls into the dry grass, and the
//! wind drives the fire back down the hill after the miner, who runs, then jumps over its
//! front. It walks back over the burnt ground to watch the tree burn, the ground over the
//! shaft rumbles, and with a second bolt it gives way.
//!
//! **Dawn.** One shot. The miner climbs out of the same hole, in a last snowfall that
//! settles, and stands by the tree the Clifftop burnt, which smoulders (its state carried
//! across in `Ruin`). The snow stops, the clouds warm and part, and the sun rises behind
//! the tree; its branches and the clouds cut its light into rays. The end title comes up
//! over the sunrise.

use super::art::{self, CLIFFTOP};
use super::autopilot::{Hands, Section, Sight};
use super::journey::opening_card_ticks;
use super::piece::{Past, SetPiece, Stage};
use super::tiled::{Pixel, Shared, TileSheet, clear_tiles, layer_ids, layer_picture, object, pixels_of, shared};
use voidlith::tiled::TiledMap;
use super::player::{self, Verb};
use voidlith::prelude::*;
use voidlith::audio::WeatherSounds;
use voidlith::gfx::Gi;
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::particles::{ParticleKind, Spawn};
use voidlith::sim::{PushField, StateHash};
use voidlith::sim::weather::{Climate, Rainfall, Readings, Strikes, WeatherState};
use voidlith::world::materials::{MaterialDef, Phase};
use voidlith::world::terrain::FragmentSettings;
use voidlith::world::weather_look::RainLook;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The size of the map's tiles.
const TILE: u32 = 16;
/// Grass tufts stand in front of the terrain, clouds far behind it.
const TUFT_LAYER: u8 = 26;
const CLOUD_LAYER: u8 = 4;
/// The tileset's dry-grass tuft tiles, and the burnt ones drawn once the grass under them
/// has gone.
const TUFT_TILES: [u32; 2] = [20, 21];
const BURNT_TUFT_TILES: [u32; 2] = [22, 23];
/// Where on the crag the Clifftop opens.
const CRAG_X: f32 = 20.0;
/// The crust left over the hollow of the shaft, in pixels.
const CRUST: f32 = 8.0;
/// The camera's lowest edge before the ground gives way, so the sky fills most of the view.
const VIEW_FLOOR: f32 = 276.0;
/// The size of the view.
const VIEW: Vec2 = Vec2::new(320.0, 180.0);
/// Where the opening shot looks from the hero on the crag: the hero stands low on the left,
/// under the title, with the cliff's edge and the storm beyond.
const OPENING_SHOT: Vec2 = Vec2::new(60.0, -56.0);
/// Particle kinds: fire's sparks, the dust of the collapse, embers' smoke at dawn, and
/// the rock that falls when the ground gives way.
const K_SPARK: u8 = 40;
const K_DUST: u8 = 41;
const K_WISP: u8 = 42;
const K_CHUNK: u8 = 43;

/// Where things are on the clifftop, from its map.
#[derive(Copy, Clone, Debug)]
struct Spots {
    /// The top of the crag the Clifftop opens on, where the hero's feet stand.
    crag: Vec2,
    /// The hollow of the shaft under its crust: left, top, right, bottom.
    hollow: (f32, f32, f32, f32),
    /// The tree's foot, and its highest pixel, where lightning lands.
    tree_foot: Vec2,
    tree_top: Vec2,
}

/// The clifftop as both pieces first find it: the terrain the level made, the map's markers and
/// the tree's layers. Made once a process from the first terrain a piece is set up in, which is
/// as the map made it, and shared by reference, so a snapshot copies a pointer.
struct Land {
    w: u32,
    h: u32,
    /// The terrain as the level made it. The tree's wood is `Material::Wood` here; the pieces
    /// make it `DEAD_WOOD` and `HEARTWOOD` (`build`).
    pixels: Vec<Pixel>,
    /// The back wall: where the map's `back` layer has a pixel, its colour.
    back: Vec<Option<[u8; 3]>>,
    spots: Spots,
    /// Grass tufts: where each stands, and which of the two tiles it is.
    tufts: Vec<(Vec2, usize)>,
    /// The tree's pixels that the split cracks out, in the world: the map's `crack` points.
    crack: Vec<Vec2>,
    /// The tree's pixels, in the world.
    tree: Vec<Vec2>,
    /// The thick of the trunk and the great limbs, by index: the map's `heartwood` layer, made
    /// `HEARTWOOD`, which does not burn, so the trunk stands dark with its split burning, under
    /// a burning crown.
    heart: std::collections::HashSet<u32>,
    /// The tileset's tuft tiles, cut to their blades: rgba, width, height.
    tuft_art: Vec<(Vec<u8>, u32, u32)>,
}

static LAND: Shared<Land> = Shared::new();

impl Land {
    /// The land, made from `terrain`, which must be the pristine terrain of the clifftop's
    /// level, the first time it is asked for in the process: both pieces, every load and every
    /// clip's engine share it.
    fn made(terrain: &Terrain) -> Result<&'static Land, String> {
        shared(&LAND, || Land::read(terrain))
    }

    /// The land made by an earlier setup, for a piece loaded from a save: the save's engine
    /// enters the level, which sets a piece up, before the piece is loaded.
    fn made_earlier() -> Result<&'static Land, String> {
        LAND.get().ok_or("no set piece of the clifftop has been set up yet")?.as_ref().map_err(Clone::clone)
    }

    /// Reads the map, the tileset and the tree's layers, and the terrain the level made of
    /// them.
    fn read(terrain: &Terrain) -> Result<Land, String> {
        let map = TiledMap::read(CLIFFTOP.map)?;
        let sheet = TileSheet::of(&map)?;
        let tile_rgba = |t: u32, i: u32, j: u32| sheet.pixel(t, i, j);
        let (cols, _) = map.size;
        let (w, h) = terrain.size();
        let pixels = pixels_of(terrain);
        let surface = |x: f32| (0..h).find(|&y| pixels[(y * w + x as u32) as usize].is_some()).unwrap_or(h) as f32;

        // The tree: its wood, the heartwood layer's pixels among it, and the crack the lightning
        // splits it along.
        let mut tree: Vec<Vec2> = (0..w * h).filter(|&k| pixels[k as usize].is_some_and(|(_, m)| m == Material::Wood)).map(|k| Vec2::new((k % w) as f32, (k / w) as f32)).collect();
        tree.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        let terrain_sheet = TileSheet::nth(&map, 1)?;
        let heart = layer_picture(&map, "heartwood", 1, &terrain_sheet)?.into_iter().map(|(k, _)| k).collect();
        let mut crack: Vec<Vec2> = map.objects_named("crack").map(|o| o.pos).collect();
        crack.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        let tree_foot = object(&map, "dead_tree")?.pos;
        let tree_top = tree.iter().copied().filter(|p| (p.x - tree_foot.x).abs() < 24.0).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or(tree_foot);

        // The shaft: a hollow under a crust, at the flat part of the shaft's mouth.
        let mouth = object(&map, "shaft_mouth")?;
        let (left, right) = (mouth.pos.x + 14.0, mouth.pos.x + mouth.size.x - 6.0);
        let top = surface((left + right) * 0.5) + CRUST;
        let bottom = (h - 24) as f32;

        // The grass tufts of the decor layer, standing on the ground under them.
        let decor = layer_ids(&map, "decor")?;
        let mut tufts = Vec::new();
        for (k, &cell) in decor.iter().enumerate() {
            if let Some(kind) = TUFT_TILES.iter().position(|&t| cell == t + 1) {
                let x = (k as u32 % cols * TILE) as f32;
                tufts.push((Vec2::new(x, surface(x + 8.0)), kind));
            }
        }
        // The tufts' blades: rows 2 to 7 of their tiles, with the burnt ones after them.
        let tuft_art = TUFT_TILES
            .iter()
            .chain(&BURNT_TUFT_TILES)
            .map(|&t| {
                let rgba: Vec<u8> = (2..8).flat_map(|j| (0..TILE).flat_map(move |i| tile_rgba(t, i, j))).collect();
                (rgba, TILE, 6)
            })
            .collect();

        // The back wall behind it, where the map's `back` layer has its pictures.
        let mut back = vec![None; (w * h) as usize];
        for (k, wall) in layer_picture(&map, "back", 1, &terrain_sheet)? {
            back[k as usize] = Some([wall[0], wall[1], wall[2]]);
        }

        // The hero starts on the crag at the left edge, higher than the map's `start`.
        let crag = Vec2::new(CRAG_X, surface(CRAG_X));
        Ok(Land { w, h, pixels, back, spots: Spots { crag, hollow: (left, top, right, bottom), tree_foot, tree_top }, tufts, crack, tree, heart, tuft_art })
    }

    /// Makes the level's terrain (which `Land::made` was read from, and has not been touched)
    /// the land of a piece: the tree's wood `DEAD_WOOD` and `HEARTWOOD`, and with `ruin` laid
    /// over it. The back wall, and the terrain's look.
    fn build(&self, ctx: &mut Ctx, ruin: Option<&Ruin>) {
        let terrain = ctx.world.terrain.as_mut().expect("the clifftop's map has terrain layers");
        let ember = terrain.define_material(EMBER).expect("room for the ember");
        let dead = terrain.define_material(MaterialDef { burns_as: ember, ..DEAD_WOOD }).expect("room for the dead wood");
        let heartwood = terrain.define_material(HEARTWOOD).expect("room for the heartwood");
        // Grass that burns a while, so a fire's front is a band, not a line.
        let grass = terrain.material_def(Material::BurningGrass).clone();
        terrain.redefine_material(Material::BurningGrass, MaterialDef { burn: 0.035, ..grass });
        // Steam, from rain on burnt ground, and the fire's smoke: wisps that thin away fast,
        // and steam never falls again as water, so the sky does not fill with gas and
        // puddles that the terrain must move every tick.
        let steam = terrain.material_def(Material::Steam).clone();
        terrain.redefine_material(Material::Steam, MaterialDef { fade: 0.04, cold_at: 0, ..steam });
        let smoke = terrain.material_def(Material::Smoke).clone();
        terrain.redefine_material(Material::Smoke, MaterialDef { fade: 0.025, ..smoke });
        // The terrain is as the level made it, which `pixels` is a copy of: only the tree's wood
        // and what the ruin changed are made again, the wood as its two rows.
        let named = |k: u32, pixel: Pixel| pixel.map(|(c, m)| (c, if m != Material::Wood { m } else if self.heart.contains(&k) { heartwood } else { dead }));
        for at in &self.tree {
            let k = at.y as u32 * self.w + at.x as u32;
            terrain.remake_pixel(k % self.w, k / self.w, named(k, self.pixels[k as usize]));
        }
        if let Some(ruin) = ruin {
            for (k, pixel) in ruin.pixels() {
                terrain.remake_pixel(k % self.w, k / self.w, named(k, pixel));
            }
        }
        terrain.generate_back(|x, y| self.back[(y * self.w + x) as usize]);
    }

    /// The tuft sprites, the dry then the burnt, in the atlas. A piece makes them in its
    /// setup, or in its first tick after a load, which has no renderer to hand.
    fn tuft_sprites(&self, gfx: &mut Renderer) -> [Sprite; 4] {
        std::array::from_fn(|k| {
            let (rgba, w, h) = &self.tuft_art[k];
            gfx.sprite_from_rgba(*w, *h, rgba, (*w as i32 / 2, *h as i32))
        })
    }
}

/// What the Clifftop left of the land: each pixel that differs from the land as first
/// built, by index, with its colour and material (`None` for empty). Fire still burning
/// is kept as fire, for Dawn's embers.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ruin {
    changed: Vec<(u32, [u8; 4], Option<u8>)>,
}

/// The dead tree's wood: dry, it catches sooner than wood, and burns as `EMBER`.
const DEAD_WOOD: MaterialDef = MaterialDef { ignite_at: 40, ..MaterialDef::new("DeadWood", Phase::Static, 60) };
/// The thick of the dead tree: it never catches, but glows where the fire heats it.
const HEARTWOOD: MaterialDef = MaterialDef { ignite_at: 0, glow_at: 72, ..MaterialDef::new("Heartwood", Phase::Static, 60) };
/// The dead tree burning: a flame that glows and lasts, so the trunk burns down slowly
/// and a charred husk is left standing.
const EMBER: MaterialDef = MaterialDef { burn_heat: 80, burn: 0.0008, glow: 0.5, ..MaterialDef::new("Ember", Phase::Static, 60) };

/// The built-in materials a ruin can hold, by their number.
const MATERIALS: [Material; 22] = [
    Material::Rock,
    Material::Sand,
    Material::Water,
    Material::Wood,
    Material::Fire,
    Material::Bedrock,
    Material::Smoke,
    Material::Steam,
    Material::Grass,
    Material::BurningGrass,
    Material::Ice,
    Material::Glass,
    Material::Lava,
    Material::Metal,
    Material::Dirt,
    Material::Mud,
    Material::Oil,
    Material::BurningOil,
    Material::Acid,
    Material::Fumes,
    Material::Powder,
    Material::Snow,
];

impl Ruin {
    /// Compares the terrain with the land as first built. Gases are left out: they would
    /// hang where they were.
    fn take(land: &Land, terrain: &Terrain) -> Ruin {
        let mut changed = Vec::new();
        for y in 0..land.h {
            for x in 0..land.w {
                let k = (y * land.w + x) as usize;
                // The tree's own materials are kept as the wood and fire they stand for.
                let now = terrain.material_at(x as i32, y as i32).filter(|m| ![Material::Smoke, Material::Steam].contains(m)).map(|m| match terrain.material_def(m).name {
                    "DeadWood" | "Heartwood" => Material::Wood,
                    "Ember" => Material::Fire,
                    _ => m,
                });
                let rgba = now.and_then(|_| terrain.pixel(x as i32, y as i32)).unwrap_or([0; 4]);
                let was = land.pixels[k];
                if was.map(|(c, m)| (c, Some(m))) != now.map(|m| (rgba, Some(m))) && (was.is_some() || now.is_some()) {
                    changed.push((k as u32, rgba, now.map(Material::id)));
                }
            }
        }
        Ruin { changed }
    }

    /// The pixels the ruin changes, by index, in the order they are laid.
    fn pixels(&self) -> impl Iterator<Item = (u32, Pixel)> + '_ {
        self.changed.iter().map(|&(k, rgba, m)| (k, m.and_then(|m| MATERIALS.get(m as usize)).map(|&m| (rgba, m))))
    }

    /// What the storm leaves when Dawn is played without the Clifftop before it: the grass
    /// burnt from the foot of the crag to past the tree, the tree split and its near half
    /// burnt away, the shaft open, embers in the trunk.
    fn aftermath(land: &Land) -> Ruin {
        let (l, top, r, _) = land.spots.hollow;
        let mut changed = Vec::new();
        for (k, px) in land.pixels.iter().enumerate() {
            let (x, y) = ((k as u32 % land.w) as f32, (k as u32 / land.w) as f32);
            let Some((rgba, m)) = *px else { continue };
            let burnt_grass = m == Material::Grass && (40.0..760.0).contains(&x);
            let crust = x >= l && x < r && y < top && y >= top - CRUST;
            let tree = m == Material::Wood;
            let heart = land.heart.contains(&(k as u32));
            let crack = land.crack.contains(&Vec2::new(x, y));
            // The split, and the near half of the crown burnt away, as the Clifftop's fire
            // leaves it: the thick wood stands, and the far half's branches.
            let burnt_wood = tree && !heart && x < land.spots.tree_foot.x + 3.0;
            if burnt_grass || crust || crack || burnt_wood {
                changed.push((k as u32, [0; 4], None));
            } else if heart && noise(k as u32, 8) < 0.06 {
                changed.push((k as u32, rgba, Some(Material::Fire.id())));
            }
        }
        Ruin { changed }
    }

    /// The ruin as Dawn builds it: burning pixels go out, to char that glows a little, the
    /// tree's wood is charred, and the shaft is filled up to `PIT` below its rim. Char is
    /// rock, as what water leaves of fire is, so the warm embers cannot set the tree going
    /// again: it smoulders.
    fn at_dawn(&self, land: &Land) -> Ruin {
        let (l, top, r, bottom) = land.spots.hollow;
        let char = |rgba: [u8; 4], glow: u8| [rgba[0] / 3, rgba[1] / 3, rgba[2] / 3, glow];
        let rock = Some(Material::Rock.id());
        let mut changed: Vec<_> = self
            .changed
            .iter()
            .map(|&(k, rgba, m)| match m.and_then(|m| MATERIALS.get(m as usize)) {
                Some(&m) if m == Material::Fire || m == Material::BurningGrass => (k, [0x7a, 0x1c, 0x12, 110], rock),
                Some(&m) if m == Material::Wood => (k, char(rgba, 255), rock),
                _ => (k, rgba, m),
            })
            .collect();
        // The tree's wood the fire never reached is charred too.
        let touched: std::collections::HashSet<u32> = self.changed.iter().map(|c| c.0).collect();
        for p in &land.tree {
            let k = p.y as u32 * land.w + p.x as u32;
            if !touched.contains(&k)
                && let Some((rgba, _)) = land.pixels[k as usize]
            {
                changed.push((k, char(rgba, 255), rock));
            }
        }
        for y in (top + PIT) as u32..bottom as u32 + 1 {
            for x in l as u32..r as u32 {
                let shade = [0x2b2733u32, 0x443c45, 0x34385a][(noise(x, y) * 3.0) as usize].to_be_bytes();
                changed.push((y * land.w + x, [shade[1], shade[2], shade[3], 255], Some(Material::Rock.id())));
            }
        }
        Ruin { changed }
    }

    /// Where fire was still burning: Dawn's embers.
    fn embers(&self, w: u32) -> Vec<Vec2> {
        let burning = [Material::Fire.id(), Material::BurningGrass.id()];
        self.changed
            .iter()
            .filter(|c| c.2.is_some_and(|m| burning.contains(&m)))
            .map(|c| Vec2::new((c.0 % w) as f32 + 0.5, (c.0 / w) as f32 + 0.5))
            .collect()
    }
}

/// A small hash of a few numbers, for looks that must not use the game's generator.
fn noise(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    (x & 0xffff) as f32 / 65535.0
}

/// Pixels of `what` in a box of the terrain, `step` apart.
fn count_in(world: &World, min: Vec2, max: Vec2, step: usize, what: &[Material]) -> usize {
    let Some(t) = world.terrain.as_ref() else { return 0 };
    (min.y as i32..max.y as i32)
        .step_by(step)
        .flat_map(|y| (min.x as i32..max.x as i32).step_by(step).map(move |x| (x, y)))
        .filter(|&(x, y)| t.material_at(x, y).is_some_and(|m| what.contains(&m)))
        .count()
}

/// The nearest burning pixel to `at` along the ground, within `reach` either side: its
/// x less `at.x`.
fn fire_near(world: &World, at: Vec2, reach: f32) -> Option<f32> {
    let t = world.terrain.as_ref()?;
    let burning = |x: i32| (at.y as i32 - 10..at.y as i32 + 4).any(|y| t.material_at(x, y).is_some_and(|m| m == Material::BurningGrass || m == Material::Fire));
    (0..reach as i32).flat_map(|d| [d, -d]).find(|&d| burning(at.x as i32 + d)).map(|d| d as f32)
}

/// The look both pieces share: lit, with global illumination, a dark night to begin with.
fn light_the_scene(ctx: &mut Ctx) {
    let s = &mut ctx.gfx.settings;
    s.lighting = true;
    s.gi = Gi::radiance_cascades();
    s.fluid = Some(FluidSettings { look: FluidLook::fire(), keep_velocity: 0.97, buoyancy: 0.08, ..Default::default() });
    s.ambient = Color::hex(0x50597a).scale(0.6);
    // A storm sky, palest at the horizon, so the land and the tree stand dark against it.
    (s.sky_top, s.sky_bottom) = (Color::hex(0x151627), Color::hex(0x50597a));
    let p = &mut ctx.gfx.particles;
    p.set_kind(K_SPARK, ParticleKind { gravity: -0.012, emissive: 2.2, fade_ticks: 14.0, wind: 0.6, layer: 30, ..Default::default() });
    p.set_kind(K_DUST, ParticleKind { gravity: 0.03, drag: 0.05, fade_ticks: 30.0, wind: 0.3, emissive: 0.25, layer: 30, ..Default::default() });
    p.set_kind(K_CHUNK, ParticleKind { gravity: 0.16, drag: 0.01, fade_ticks: 20.0, emissive: 0.12, layer: 30, ..Default::default() });
    p.set_kind(K_WISP, ParticleKind { gravity: -0.008, drag: 0.02, fade_ticks: 60.0, wind: 0.8, layer: 30, ..Default::default() });
}

/// Flames over what burns in view: hot dye in the fluid at up to `FLAMES` burning pixels,
/// spread along the fire, which rises and glows. (Pushing the fluid with the wind as well
/// pressed the dye into a hard bright bar.)
fn flames(ctx: &mut Ctx, view: (Vec2, Vec2)) {
    let Some(t) = ctx.world.terrain.as_ref() else { return };
    let mut burning = Vec::new();
    for y in (view.0.y.max(0.0) as i32..view.1.y as i32).step_by(3) {
        for x in (view.0.x.max(0.0) as i32..view.1.x as i32).step_by(3) {
            if t.material_at(x, y).is_some_and(|m| t.material_def(m).burn_heat > 0) {
                burning.push(Vec2::new(x as f32 + 0.5, y as f32));
            }
        }
    }
    let every = burning.len().div_ceil(FLAMES).max(1);
    for at in burning.into_iter().step_by(every) {
        ctx.gfx.fluid_emit(at, [0.3, 0.9, 0.0, 0.0], 1.6);
    }
}

/// The most flames a tick adds to the fluid: it takes 32 splats a frame.
const FLAMES: usize = 15;

/// The miner's lamp: a small warm light at the hero's head, so the hero reads in the dark.
fn lamp(frame: &mut Frame, stage: &Stage, strength: f32, reach: f32) {
    if strength > 0.0 {
        frame.light(Light::point(stage.hero.at + Vec2::new(stage.hero.facing * 3.0, -13.0), reach).color(Color::hex(0xecb48c)).intensity(strength));
    }
}

/// A cloud: a bank of overlapping puffs, `w` by `h`, domed on top and flatter below, with
/// a soft edge dithered away into the sky, shaded in four steps of `ramp` (dark to light)
/// from its belly up to its rim, lit from the upper right.
fn cloud(gfx: &mut Renderer, seed: u32, w: u32, h: u32, ramp: [u32; 4]) -> Sprite {
    const BAYER: [f32; 16] = [0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0];
    let (fw, fh) = (w as f32, h as f32);
    let n = (w / 9).clamp(4, 16);
    let puffs: Vec<(f32, f32, f32)> = (0..n)
        .map(|i| {
            let t = (i as f32 + 0.5 + (noise(seed, 10 + i) - 0.5) * 0.7) / n as f32;
            // Puffs are biggest in the middle of the bank, so it is domed.
            let r = fh * (0.22 + 0.26 * (t * std::f32::consts::PI).sin() + noise(seed, 20 + i) * 0.12);
            let x = 4.0 + r * 0.6 + t * (fw - 8.0 - r * 1.2);
            (x, fh - r - 1.0 - noise(seed, 30 + i) * fh * 0.12, r)
        })
        .collect();
    let density = |x: f32, y: f32| puffs.iter().map(|&(px, py, r)| 1.0 - ((x - px).powi(2) + ((y - py) * 1.15).powi(2)).sqrt() / r).fold(f32::MIN, f32::max);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let d = density(fx, fy);
            let dither = BAYER[((y % 4) * 4 + x % 4) as usize] / 16.0;
            // The edge thins away over a band, in the dither's pattern.
            if d < 0.3 * dither + 0.02 {
                continue;
            }
            let lit = (d - density(fx + 2.0, fy - 2.5)).max(0.0);
            let level = 1.3 - fy / fh * 1.6 + lit * 2.4 + d * 0.4;
            let step = ((level * 1.6 + dither - 0.5).floor() as i32).clamp(0, 3) as usize;
            let c = ramp[step];
            let k = ((y * w + x) * 4) as usize;
            rgba[k..k + 4].copy_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
        }
    }
    gfx.sprite_from_rgba(w, h, &rgba, (w as i32 / 2, h as i32 / 2))
}

/// Points the camera at `goal` this tick, eased from where it is by `ease` (each axis a
/// share a tick), kept inside the world's rectangle `(min, max)` but for `open` pixels of
/// sky beyond its left and top edges. The journey's camera follows the hero inside
/// `stage.bounds`, so bounds the size of the view put its centre where the piece wants it.
/// On a piece's first ticks it goes there at once.
fn direct(stage: &mut Stage, (min, max): (Vec2, Vec2), goal: Vec2, ease: Vec2, open: Vec2) {
    let half = stage.cam.view * 0.5;
    let goal = Vec2::new(goal.x.clamp(min.x - open.x + half.x, max.x - half.x), goal.y.clamp(min.y - open.y + half.y, max.y - half.y));
    let now = stage.cam.center();
    let at = if stage.ticks() <= 2 { goal } else { now + (goal - now) * ease };
    stage.cam = stage.cam.bounds(at - half, at + half);
}

/// The tufts whose grass has burnt away, a bit each, as the terrain now stands.
fn burnt_tufts(land: &Land, world: &World) -> u128 {
    let Some(t) = world.terrain.as_ref() else { return 0 };
    land.tufts.iter().enumerate().take(128).fold(0, |mask, (k, &(at, _))| {
        let grass = (4..12).any(|dx| t.material_at(at.x as i32 + dx, at.y as i32 + 1) == Some(Material::Grass));
        if grass { mask } else { mask | 1 << k }
    })
}

/// Draws each tuft, dry while the grass under it stands and burnt once it has gone
/// (`burnt`, from `burnt_tufts`), swaying in the wind and the push field.
fn draw_tufts(frame: &mut Frame, stage: &Stage, land: &Land, sprites: &[Sprite; 4], burnt: u128) {
    let (min, max) = stage.cam.view_rect();
    for (k, &(at, kind)) in land.tufts.iter().enumerate() {
        if at.x + 16.0 < min.x || at.x > max.x + 16.0 {
            continue;
        }
        let sprite = if burnt >> k.min(127) & 1 == 0 { sprites[kind] } else { sprites[2 + kind] };
        frame.sprite(sprite, at + Vec2::new(8.0, 0.0)).layer(TUFT_LAYER).sway(3.6);
    }
}

// ---------------------------------------------------------------------------------------
// The Clifftop.
// ---------------------------------------------------------------------------------------

/// How close to the tree the hero comes before it is struck, and how long after that: the
/// storm gathers, with bolts on the plain beyond the tree `GATHER` ticks in. Burning bark
/// falls into the grass at the tree's foot `BARK_FALLS` ticks after the strike.
const STRIKE_REACH: f32 = 92.0;
const STRIKE_DELAY: u64 = 250;
const GATHER: [u64; 2] = [50, 150];
const BARK_FALLS: u64 = 110;
/// Ticks the split in the trunk glows after the strike.
const SPLIT_GLOWS: u64 = 60 * 8;
/// Ticks after the strike that the strike and the tree burning are photographed.
const LIGHTNING_SHOT: u64 = 3;
const BURNING_SHOT: u64 = 100;
/// Once the fire has run and the hero stands over the hollow (no sooner than `RUMBLE_AFTER`
/// after the strike), the ground rumbles and cracks for `RUMBLE` ticks; then a second bolt
/// strikes beside the hollow and the ground gives way. On its own `COLLAPSE_ANYWAY` after
/// the strike.
const RUMBLE_AFTER: u64 = 60 * 8;
/// Ticks the hero stands over the hollow, watching the tree burn, before it rumbles.
const LOOK: u64 = 340;
/// Where on the walk a bolt strikes the hill ahead and stops the hero for `STARTLE` ticks.
const STARTLE_X: f32 = 250.0;
const STARTLE: u64 = 120;
/// Ticks after the hero reaches the ridge that a far bolt lights the tree from behind.
const RIDGE_BOLT: u64 = 60;
const RUMBLE: u64 = 180;
const COLLAPSE_ANYWAY: u64 = 60 * 40;
/// Ticks after the ground gives way that the piece holds on the hero falling.
const FALL_HOLD: u64 = 130;
/// Ticks from the second bolt to the crust giving way.
const COLLAPSE_LAG: u64 = 2;
/// Ticks after the ground gives way that it is photographed.
const COLLAPSE_SHOT: u64 = 12;
/// Ticks the crust takes to give way, from its middle out, and the tick when the flank slabs
/// cut free.
const COLLAPSE_TICKS: u64 = 36;
const FLANK_CUT: u64 = 6;

#[derive(Clone)]
pub struct Clifftop {
    land: &'static Land,
    /// The tuft and cloud sprites; `None` after a load until the next tick makes them.
    looks: Option<StormLooks>,
    /// The tufts whose grass has burnt (`burnt_tufts`).
    burnt: u128,
    pushes: PushField,
    /// The tick a bolt struck the hill ahead of the hero, the hero reached the ridge, came
    /// within reach of the tree, the strike, the hero began to stand over the hollow, the
    /// rumble under the hero there, and the collapse.
    startled_at: Option<u64>,
    ridge_at: Option<u64>,
    armed_at: Option<u64>,
    struck_at: Option<u64>,
    stood_at: Option<u64>,
    rumble_at: Option<u64>,
    collapse_at: Option<u64>,
    /// What the storm left, taken as the piece ends, for Dawn.
    ruin: Option<Arc<Ruin>>,
}

/// The Clifftop's sprites: the grass tufts, and the storm's clouds.
#[derive(Copy, Clone)]
struct StormLooks {
    tufts: [Sprite; 4],
    clouds: [Sprite; STORM_CLOUDS],
}

/// Storm clouds: big dark banks high in the sky, lit only by the lightning.
const STORM_CLOUDS: usize = 9;

impl StormLooks {
    fn make(land: &Land, gfx: &mut Renderer) -> StormLooks {
        let clouds = std::array::from_fn(|k| {
            let k = k as u32;
            cloud(gfx, 100 + k, 110 + (noise(k, 1) * 90.0) as u32, 34 + (noise(k, 2) * 22.0) as u32, [0x151627, 0x232540, 0x34385a, 0x50597a])
        });
        StormLooks { tufts: land.tuft_sprites(gfx), clouds }
    }

    /// The storm's clouds roll over the top of the sky, slowly, on the gale, in two depths
    /// that move with the camera by different shares.
    fn draw_clouds(&self, frame: &mut Frame, stage: &Stage) {
        let cam = stage.cam.at(frame.alpha());
        let t = stage.tick as f32 + frame.alpha();
        for (k, &c) in self.clouds.iter().enumerate() {
            let k32 = k as u32;
            let far = k % 2 == 0;
            let (follow, speed) = if far { (0.8, 0.05) } else { (0.6, 0.11) };
            let span = 720.0;
            let x = (noise(k32, 5) * span - cam.x * (1.0 - follow) - t * speed).rem_euclid(span) - span * 0.5;
            let y = -96.0 + noise(k32, 6) * 34.0 + if far { 0.0 } else { 14.0 } - (cam.y - 186.0) * (1.0 - follow);
            frame.sprite(c, (cam + Vec2::new(x, y)).floor()).layer(CLOUD_LAYER + !far as u8).unlit();
        }
    }
}

impl Clifftop {
    fn spots(&self) -> Spots {
        self.land.spots
    }

    /// Is the hero over the hollow?
    fn over_hollow(&self, at: Vec2) -> bool {
        let (l, _, r, _) = self.spots().hollow;
        at.x > l + 4.0 && at.x < r - 4.0
    }

    fn strike(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let s = self.spots();
        self.struck_at = Some(stage.tick);
        ctx.weather.strike(s.tree_top);
        player::play(ctx, art::SFX_THUNDER_NAME, 1.0);
        ctx.fx.shake(5.0, 26);
        self.pushes.blast(s.tree_top + Vec2::new(0.0, 20.0), 4.0, 120.0, 50.0);
        if let Some(t) = ctx.world.terrain.as_mut() {
            // The bolt splits the tree open down its crack, and sets its crown alight.
            for p in &self.land.crack {
                t.carve_circle(*p + Vec2::new(0.5, 0.5), 1.1, |_| {});
            }
            t.ignite_circle(s.tree_top + Vec2::new(0.0, 2.0), 3.0);
            // And the top of each side of the crown.
            for side in [-1.0f32, 1.0] {
                let top = self.land.tree.iter().filter(|p| (p.x - s.tree_foot.x) * side > 10.0).min_by(|a, b| a.y.total_cmp(&b.y));
                if let Some(&top) = top {
                    t.ignite_circle(top + Vec2::new(0.5, 1.5), 2.5);
                }
            }
        }
        for k in 0..40u32 {
            let a = noise(k, 7) * std::f32::consts::TAU;
            let speed = 0.6 + noise(k, 11) * 1.8;
            ctx.gfx.particles.spawn(Spawn { pos: s.tree_top + Vec2::new(0.0, 10.0), vel: Vec2::new(a.cos(), a.sin() - 0.6) * speed, rgb: [255, 209, 102], life: 30.0 + noise(k, 3) * 30.0, kind: K_SPARK });
        }
        // The blast throws the hero back, stunned for a moment: a knock-back, not a hurt,
        // so the sprite does not flash white in the picture of the strike.
        if stage.hero_at().distance(s.tree_foot) < 90.0
            && let Some(body) = stage.hero.id.and_then(|id| ctx.actors.get_mut(id))
        {
            body.vel = Vec2::new(-2.4, -2.2);
            stage.hero.hurt_at = Some(stage.tick);
        }
    }

    /// Where the camera looks: at the hero on the crag, low and to the left under the title,
    /// with the sky open beyond the cliff; then a little ahead of the hero, but always with
    /// the whole tree in view once it is near; and down the shaft after the collapse.
    fn shot(&self, stage: &Stage) -> (Vec2, Vec2, Vec2) {
        let (at, s) = (stage.hero_at(), self.spots());
        let mid = (s.hollow.0 + s.hollow.2) * 0.5;
        if self.collapse_at.is_some() {
            // The camera lags the fall, so the hole and what falls into it stay in view.
            return (Vec2::new(mid, (at.y - 30.0).max(s.hollow.1 - 60.0)), Vec2::new(0.08, 0.06), Vec2::ZERO);
        }
        if self.rumble_at.is_some() {
            return (Vec2::new(mid + 40.0, s.hollow.1 - 40.0), Vec2::splat(0.04), Vec2::ZERO);
        }
        if at.x < s.crag.x + 24.0 && at.y < s.crag.y + 4.0 {
            return (at + OPENING_SHOT, Vec2::splat(0.05), Vec2::new(110.0, 80.0));
        }
        // After the strike the hero keeps to the left of the view, the fire coming from the
        // right.
        let mut x = at.x + if self.struck_at.is_some() { 64.0 } else { stage.hero.facing * 36.0 };
        if at.x > s.tree_foot.x - 380.0 {
            x = x.max(s.tree_foot.x - 112.0).min(at.x + 124.0);
        }
        let ease = if self.struck_at.is_some() { 0.06 } else { 0.03 };
        (Vec2::new(x, at.y - 30.0), Vec2::new(ease, 0.05), Vec2::ZERO)
    }

    /// The ground over the hollow rumbles under the hero: tremors that grow, cracks that
    /// open in the crust, dust puffing up from them.
    fn rumble(&self, ctx: &mut Ctx, since: u64) {
        let (l, top, r, _) = self.spots().hollow;
        let crust = top - CRUST;
        if since.is_multiple_of(26) {
            ctx.fx.shake(1.0 + 2.0 * since as f32 / RUMBLE as f32, 14);
            // A crack opens, from the middle out.
            let k = (since / 26) as u32;
            let x = (l + r) * 0.5 + (noise(k, 61) - 0.5) * (r - l) * (0.3 + 0.15 * k as f32);
            if let Some(t) = ctx.world.terrain.as_mut() {
                for d in 0..4 {
                    t.carve_circle(Vec2::new(x + (noise(k, 62 + d) - 0.5) * 2.0, crust + d as f32 * 1.5 + 0.5), 0.6, |_| {});
                }
            }
            for j in 0..6u32 {
                ctx.gfx.particles.spawn(Spawn {
                    pos: Vec2::new(x + (noise(k, 70 + j) - 0.5) * 6.0, crust),
                    vel: Vec2::new((noise(j, k) - 0.5) * 0.6, -0.3 - noise(j, 71) * 0.5),
                    rgb: [0x8a, 0x7a, 0x72],
                    life: 36.0,
                    kind: K_DUST,
                });
            }
        }
    }

    /// The crust over the hollow gives way as Fragments, from its middle out: the centre slab
    /// drops first under the hero's feet, then the flanks.
    fn collapse(&self, ctx: &mut Ctx, since: u64) {
        let (l, top, r, _) = self.spots().hollow;
        let mid = (l + r) * 0.5;
        let Some(t) = ctx.world.terrain.as_mut() else { return };
        let cut_seam = |t: &mut Terrain, x: f32, y0: f32, y1: f32| {
            let mut y = y0;
            while y <= y1 {
                t.carve_circle(Vec2::new(x, y), 1.2, |_| {});
                y += 1.5;
            }
        };
        let (top_cut, bot_cut) = (top - CRUST - 2.0, top + 1.0);
        if since == 0 {
            cut_seam(t, mid - 8.0, top_cut, bot_cut);
            cut_seam(t, mid + 8.0, top_cut, bot_cut);
        } else if since == FLANK_CUT {
            cut_seam(t, l, top_cut, bot_cut);
            cut_seam(t, r, top_cut, bot_cut);
        }
        if since == 0 {
            // The crust bursts: dust thrown up out of the hole, and rock dropping into it.
            for k in 0..70u32 {
                let x = l + noise(k, 81) * (r - l);
                let up = noise(k, 82) < 0.6;
                let (vel, rgb, kind, life) = if up {
                    (Vec2::new((noise(k, 83) - 0.5) * 1.6, -0.6 - noise(k, 84) * 1.8), [0x8a, 0x7a, 0x72], K_DUST, 50.0 + noise(k, 85) * 40.0)
                } else {
                    let c = [[0x44u8, 0x3c, 0x45], [0x66, 0x52, 0x48], [0x2b, 0x27, 0x33]][(noise(k, 86) * 3.0) as usize];
                    (Vec2::new((noise(k, 83) - 0.5) * 0.8, -0.8 - noise(k, 84) * 1.2), c, K_CHUNK, 70.0)
                };
                ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(x, top - CRUST), vel, rgb, life, kind });
            }
        }
        if since.is_multiple_of(4) {
            for k in 0..8u32 {
                let x = l + noise(since as u32, k) * (r - l);
                ctx.gfx.particles.spawn(Spawn {
                    pos: Vec2::new(x, top - CRUST),
                    vel: Vec2::new((noise(k, since as u32) - 0.5) * 0.8, -0.3 - noise(k, 5) * 0.6),
                    rgb: [0x8a, 0x7a, 0x72],
                    life: 40.0,
                    kind: K_DUST,
                });
            }
        }
    }
}

impl SetPiece for Clifftop {
    fn setup(ctx: &mut Ctx, stage: &mut Stage, _past: &Past) -> Self {
        let terrain = ctx.world.terrain.as_ref().expect("the clifftop's map has terrain layers");
        let land = Land::made(terrain).expect("the clifftop's map, tileset and tree");
        clear_tiles(ctx);
        land.build(ctx, None);
        let looks = Some(StormLooks::make(&land, ctx.gfx));
        light_the_scene(ctx);
        if let Some(t) = ctx.world.terrain.as_mut() {
            (t.fire.sparks, t.fire.spark_kind, t.fire.smoke) = (0.05, K_SPARK, 0.02);
            t.fire.smoke_colour = [0x44, 0x3c, 0x45];
            t.set_fragments(Some(FragmentSettings::default()));
        }
        // The night storm: heavy rain slanting on a gale from the right, lightning now and
        // then. Rain neither soaks the grass nor puts fire out, and leaves no water: the fire
        // must run. Strikes of the storm only scorch; the one on the tree is the piece's own.
        ctx.weather.set(Readings { cover: 1.0, rain: 0.85, wind: Vec2::new(-1.5, 0.0), gust: 0.7, storm: 0.3, wetness: 0.6, cold: 0.25 });
        ctx.weather.rainfall = Rainfall { max_rain_cells: 0, soak: 0, puts_out_fire: false, ..Rainfall::default() };
        // No current either: a discharge keeps the terrain awake for seconds, at a cost.
        ctx.weather.strikes = Strikes { heat: 0, strength: 0, ..Strikes::default() };
        let mut sounds = WeatherSounds::made();
        sounds.thunder = ctx.audio.sound(art::SFX_THUNDER_NAME).cloned().or(sounds.thunder);
        ctx.audio.weather = sounds;
        // The journey cuts the camera to the hero inside these bounds: the opening shot.
        let opening = land.spots.crag + OPENING_SHOT;
        stage.bounds = (opening - VIEW * 0.5, opening + VIEW * 0.5);
        let art = stage.art;
        stage.hero.place(ctx, &art, land.spots.crag);
        stage.need(Verb::Move);
        Clifftop { land, looks, burnt: 0, pushes: PushField::default(), startled_at: None, ridge_at: None, armed_at: None, struck_at: None, stood_at: None, rumble_at: None, collapse_at: None, ruin: None }
    }

    fn moments() -> &'static [&'static str] {
        &["lightning", "tree_burning", "collapse"]
    }

    fn pilot() -> Box<dyn Section> {
        Box::new(ClifftopPilot::default())
    }

    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let tick = stage.tick;
        let s = self.spots();
        ctx.weather.set_focus(stage.cam.center());
        if self.looks.is_none() {
            self.looks = Some(StormLooks::make(&self.land, ctx.gfx));
        }
        if self.struck_at.is_some() {
            self.burnt = burnt_tufts(&self.land, &ctx.world);
        }
        let at = stage.hero_at();
        if let Some(hero) = stage.hero.id.and_then(|id| ctx.actors.get(id))
            && hero.vel.x.abs() > 0.2
        {
            self.pushes.wake(at + Vec2::new(0.0, -4.0), hero.vel, 14.0, 18.0);
        }
        self.pushes.tick(ctx.time.bubbles());
        let (goal, ease, open) = self.shot(stage);
        let floor = if self.collapse_at.is_some() { self.land.h as f32 } else { VIEW_FLOOR };
        direct(stage, (Vec2::ZERO, Vec2::new(self.land.w as f32, floor)), goal, ease, open);
        if stage.ticks() == 30 {
            stage.need(Verb::Jump);
        }
        if self.startled_at.is_none() && at.x >= STARTLE_X {
            // A bolt on the hill ahead: the hero stops short.
            self.startled_at = Some(tick);
            ctx.weather.strike(Vec2::new(STARTLE_X + 76.0, 150.0));
            ctx.fx.shake(3.0, 18);
        }
        if self.ridge_at.is_none() && at.x >= RIDGE_X {
            self.ridge_at = Some(tick);
        }
        if self.ridge_at.is_some_and(|r| tick == r + RIDGE_BOLT) {
            // Far off beyond the tree, a bolt shows it black against the flash.
            ctx.weather.strike(s.tree_foot + Vec2::new(250.0, 80.0));
        }
        if self.armed_at.is_none() && at.x >= s.tree_foot.x - STRIKE_REACH {
            self.armed_at = Some(tick);
        }
        if let Some(k) = self.armed_at.and_then(|a| GATHER.iter().position(|&g| tick == a + g)) {
            // The storm gathers: bolts on the plain beyond the tree light it from behind.
            ctx.weather.strike(s.tree_foot + Vec2::new(210.0 - 70.0 * k as f32, 60.0));
        }
        if self.struck_at.is_none() && self.armed_at.is_some_and(|a| tick >= a + STRIKE_DELAY) {
            self.strike(ctx, stage);
        }
        let Some(struck) = self.struck_at else { return };
        if tick == struck + BARK_FALLS {
            // Burning bark drops from the crown into the dry grass at the tree's foot.
            if let Some(t) = ctx.world.terrain.as_mut() {
                for dx in [-12.0, -5.0, 7.0] {
                    t.ignite_circle(s.tree_foot + Vec2::new(dx, -3.0), 3.0);
                }
            }
            for k in 0..24u32 {
                let from = s.tree_foot + Vec2::new((noise(k, 91) - 0.5) * 30.0, -40.0 - noise(k, 92) * 20.0);
                ctx.gfx.particles.spawn(Spawn { pos: from, vel: Vec2::new((noise(k, 93) - 0.5) * 0.6, 0.4), rgb: [255, 140, 60], life: 40.0, kind: K_SPARK });
            }
        }
        // The split glows: its wood is hot from the bolt for a few seconds.
        if tick < struck + SPLIT_GLOWS && (tick - struck).is_multiple_of(6)
            && let Some(t) = ctx.world.terrain.as_mut()
        {
            for p in self.land.crack.iter().step_by(3) {
                t.heat_circle(*p + Vec2::new(0.5, 0.5), 2.5, 120);
            }
        }
        flames(ctx, stage.cam.view_rect());
        // The picture of the strike, once the flash has eased and the bolt still shows.
        if tick == struck + LIGHTNING_SHOT {
            stage.moment("lightning");
        }
        if tick == struck + BURNING_SHOT {
            stage.moment("tree_burning");
        }
        let standing = self.over_hollow(at) && stage.hero.id.and_then(|id| ctx.actors.get(id)).is_some_and(|a| a.on_ground);
        self.stood_at = if standing && tick >= struck + RUMBLE_AFTER { self.stood_at.or(Some(tick)) } else { None };
        if self.rumble_at.is_none() && (self.stood_at.is_some_and(|t| tick >= t + LOOK) || tick >= struck + COLLAPSE_ANYWAY) {
            self.rumble_at = Some(tick);
        }
        if let Some(r) = self.rumble_at
            && self.collapse_at.is_none()
            && tick < r + RUMBLE
        {
            self.rumble(ctx, tick - r);
        }
        if self.collapse_at.is_none() && self.rumble_at.is_some_and(|r| tick >= r + RUMBLE) {
            // The second bolt lands on the shoulder of the hill beside the hollow.
            self.collapse_at = Some(tick + COLLAPSE_LAG);
            let (l, top, r, _) = s.hollow;
            ctx.weather.strike(Vec2::new((l + r) * 0.5, top));
            player::play(ctx, art::SFX_THUNDER_NAME, 1.0);
            ctx.fx.shake(4.0, 70);
        }
        if let Some(c) = self.collapse_at
            && tick >= c
            && tick - c <= COLLAPSE_TICKS
        {
            if tick == c {
                player::play(ctx, art::SFX_BOMB_NAME, 0.6);
            }
            // The picture of the collapse, once the crust has broken under the hero.
            if tick == c + COLLAPSE_SHOT {
                stage.moment("collapse");
            }
            self.collapse(ctx, tick - c);
        }
    }

    fn draw(&self, frame: &mut Frame, stage: &Stage) {
        frame.push_field(&self.pushes);
        // Down the shaft the lamp is all the light there is.
        let down = self.collapse_at.is_some_and(|c| stage.tick >= c);
        lamp(frame, stage, if down { 1.3 } else { 0.5 }, if down { 72.0 } else { 40.0 });
        if let Some(looks) = &self.looks {
            draw_tufts(frame, stage, &self.land, &looks.tufts, self.burnt);
            looks.draw_clouds(frame, stage);
        }
    }

    fn done(&self, stage: &Stage) -> bool {
        self.collapse_at.is_some_and(|c| stage.tick >= c + FALL_HOLD) && stage.hero_at().y > self.spots().hollow.1 + 64.0
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        if let Some(t) = ctx.world.terrain.as_ref() {
            self.ruin = Some(Arc::new(Ruin::take(&self.land, t)));
        }
        ctx.audio.weather = WeatherSounds::default();
    }

    fn hash_into(&self, hash: &mut StateHash) {
        let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
        hash.write_pod(&[n(self.startled_at), n(self.ridge_at), n(self.armed_at), n(self.struck_at), n(self.stood_at), n(self.rumble_at), n(self.collapse_at), self.burnt as u64, (self.burnt >> 64) as u64]);
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        voidlith::save::to_json(&ClifftopSave { burnt: self.burnt.to_string(), startled_at: self.startled_at, ridge_at: self.ridge_at, armed_at: self.armed_at, struck_at: self.struck_at, stood_at: self.stood_at, rumble_at: self.rumble_at, collapse_at: self.collapse_at, ruin: self.ruin.as_deref().cloned() })
    }

    fn load(bytes: &[u8]) -> Result<Self, String> {
        let s: ClifftopSave = voidlith::save::from_json(bytes)?;
        Ok(Clifftop {
            land: Land::made_earlier()?,
            looks: None,
            burnt: s.burnt.parse().map_err(|e| format!("the clifftop's burnt tufts: {e}"))?,
            pushes: PushField::default(),
            startled_at: s.startled_at,
            ridge_at: s.ridge_at,
            armed_at: s.armed_at,
            struck_at: s.struck_at,
            stood_at: s.stood_at,
            rumble_at: s.rumble_at,
            collapse_at: s.collapse_at,
            ruin: s.ruin.map(Arc::new),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct ClifftopSave {
    /// A `u128`, which JSON numbers cannot hold.
    burnt: String,
    startled_at: Option<u64>,
    ridge_at: Option<u64>,
    armed_at: Option<u64>,
    struck_at: Option<u64>,
    stood_at: Option<u64>,
    rumble_at: Option<u64>,
    collapse_at: Option<u64>,
    ruin: Option<Ruin>,
}

/// What the Clifftop's pilot is doing.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
enum Step {
    /// Stands on the crag under the opening title.
    #[default]
    Card,
    /// Walks off the crag and drops to the grass.
    Drop,
    /// Walks up to the top of the hill, and stops there to watch the storm.
    Ridge,
    /// Walks on toward the tree, and stops when the storm gathers over it.
    Tree,
    /// Stands, knocked back by the bolt, and watches the tree catch.
    Watch,
    /// Runs from the fire, back down the hill.
    Retreat,
    /// Faces the fire coming up the hill and jumps over its front.
    Leap,
    /// Walks back onto the burnt ground over the shaft and waits there.
    Hollow,
}

/// The Clifftop's part of the Autopilot: it walks, stops to look, backs away from the
/// fire and jumps it, as a person would, by what it sees.
#[derive(Default)]
struct ClifftopPilot {
    step: Step,
    /// It stands still until this tick: a pause between steps.
    until: u64,
    /// The tick the step began.
    since: u64,
}

/// Where the pilot stops on the hill to watch the storm, and how far it runs from the fire:
/// down the hill to the foot of the crag.
const RIDGE_X: f32 = 352.0;
const RETREAT_X: f32 = 96.0;

impl ClifftopPilot {
    fn next(&mut self, step: Step, tick: u64, pause: u64) {
        (self.step, self.since, self.until) = (step, tick, tick + pause);
    }
}

impl Section for ClifftopPilot {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands) {
        let (Some(piece), Some(hero)) = (sight.piece::<Clifftop>(), sight.hero()) else { return };
        let (tick, at, s) = (sight.tick, hero.pos, piece.spots());
        // A bolt close ahead stops it short.
        if tick < self.until || piece.startled_at.is_some_and(|t| tick < t + STARTLE) {
            return;
        }
        let walk = |hands: &mut Hands, dir: f32| {
            hands.walk(dir);
            if hero.hit_wall && hero.on_ground {
                hands.hold(Verb::Jump);
            }
        };
        match self.step {
            Step::Card => {
                if sight.ticks() >= opening_card_ticks() {
                    self.next(Step::Drop, tick, 150);
                }
            }
            Step::Drop => {
                walk(hands, 1.0);
                if hero.on_ground && at.y > s.crag.y + 40.0 {
                    self.next(Step::Ridge, tick, 30);
                }
            }
            Step::Ridge => {
                walk(hands, 1.0);
                if at.x >= RIDGE_X {
                    self.next(Step::Tree, tick, 140);
                }
            }
            Step::Tree => {
                if piece.struck_at.is_some() {
                    self.next(Step::Watch, tick, 0);
                } else if piece.armed_at.is_none() {
                    walk(hands, 1.0);
                }
            }
            Step::Watch => {
                if fire_near(sight.world, at, 36.0).is_some() || tick >= self.since + 260 {
                    self.next(Step::Retreat, tick, 0);
                }
            }
            Step::Retreat => {
                walk(hands, -1.0);
                if at.x <= RETREAT_X {
                    // Turns to face the fire.
                    hands.walk(1.0);
                    self.next(Step::Leap, tick, 2);
                }
            }
            Step::Leap => {
                let fire = fire_near(sight.world, at, 40.0);
                let close = fire.is_some_and(|d| (0.0..=20.0).contains(&d));
                if close && hero.on_ground {
                    hands.walk(1.0);
                    hands.hold(Verb::Jump);
                    self.next(Step::Hollow, tick, 0);
                } else if tick > self.since + 60 * 12 {
                    self.next(Step::Hollow, tick, 0);
                }
            }
            Step::Hollow => {
                let mid = (s.hollow.0 + s.hollow.2) * 0.5;
                let airborne = !hero.on_ground && tick < self.since + 40;
                if airborne || (at.x - mid).abs() > 4.0 {
                    walk(hands, if airborne { 1.0 } else { (mid - at.x).signum() });
                    if fire_near(sight.world, at, 14.0).is_some_and(|d| d * (mid - at.x).signum() > 0.0) && hero.on_ground {
                        hands.hold(Verb::Jump);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Dawn.
// ---------------------------------------------------------------------------------------

/// How deep the shaft's pit is below its rim at dawn: the hero jumps out of it.
const PIT: f32 = 14.0;
/// When the snow stops and the clouds begin to break, and how long they and the sunrise
/// take; the sun comes up `SUN_LAG` into that, over `SUNRISE`.
const CLEAR_AT: u64 = 60 * 14;
const CLEARING: u64 = 60 * 20;
const SUN_LAG: u64 = 60 * 3;
const SUNRISE: u64 = 60 * 15;
/// When the god rays are at their fullest, and when the final shot is over.
const RAYS_AT: u64 = CLEAR_AT + 60 * 17;
const DAWN_ENDS: u64 = CLEAR_AT + 60 * 33;
/// Snow on the clifftop, in view, before it is photographed.
const SNOW_SHOT: usize = 300;
/// The low sun's light on the land: where it goes.
const SUN_DIR: Vec2 = Vec2::new(-1.0, 0.25);
/// How far left of the burnt tree the hero stands to watch the sunrise through it.
const TREE_STAND: f32 = 46.0;
/// Where Dawn's one shot looks, from the burnt tree's foot: the tree right of the middle,
/// the sun rising behind its crown, the hero on the left and the sky above for the card.
const DAWN_SHOT: Vec2 = Vec2::new(-24.0, -62.0);
/// The clouds: `LOW` banks low behind the tree, then the middle and the high ones.
const CLOUDS: usize = 14;
const LOW: usize = 5;
const MIDDLE: usize = 10;
/// The ramps the clouds are shaded in, by night and lit by the dawn.
const NIGHT_CLOUD: [u32; 4] = [0x151627, 0x232540, 0x34385a, 0x50597a];
const DAWN_CLOUD: [u32; 4] = [0x34385a, 0x6e4a6a, 0xc07858, 0xecb48c];

/// The clifftop at dawn: what the Clifftop left, under the last of the storm.
#[derive(Clone)]
pub struct Dawn {
    land: &'static Land,
    /// Where the Clifftop's fire was still burning: the embers that smoulder.
    embers: Arc<Vec<Vec2>>,
    /// The tufts whose grass burnt.
    burnt: u128,
    looks: Option<DawnLooks>,
    pushes: PushField,
    /// The snow has been photographed.
    snow_shot: bool,
}

/// The sprites Dawn draws: the tufts, each cloud by night and by dawn, and the sun.
#[derive(Copy, Clone)]
struct DawnLooks {
    tufts: [Sprite; 4],
    night: [Sprite; CLOUDS],
    dawn: [Sprite; CLOUDS],
    sun: Sprite,
}

impl DawnLooks {
    fn make(land: &Land, gfx: &mut Renderer) -> DawnLooks {
        let size = |k: usize| {
            let n = |s| noise(k as u32, s);
            match k {
                k if k < LOW => (70 + (n(1) * 50.0) as u32, 20 + (n(2) * 10.0) as u32),
                k if k < MIDDLE => (110 + (n(1) * 70.0) as u32, 28 + (n(2) * 14.0) as u32),
                _ => (150 + (n(1) * 60.0) as u32, 24 + (n(2) * 12.0) as u32),
            }
        };
        let night = std::array::from_fn(|k| cloud(gfx, 200 + k as u32, size(k).0, size(k).1, NIGHT_CLOUD));
        let dawn = std::array::from_fn(|k| cloud(gfx, 200 + k as u32, size(k).0, size(k).1, DAWN_CLOUD));
        // The sun: white at its heart, through gold to orange at its rim.
        let r = 13i32;
        let sun: Vec<u8> = (-r..=r)
            .flat_map(|y| (-r..=r).map(move |x| (x, y)))
            .flat_map(|(x, y)| match ((x * x + y * y) as f32).sqrt() {
                d if d <= 5.5 => [0xee, 0xf0, 0xe8, 255],
                d if d <= 10.0 => [0xff, 0xd1, 0x66, 255],
                d if d <= r as f32 => [0xf0, 0x8a, 0x24, 255],
                _ => [0; 4],
            })
            .collect();
        let sun = gfx.sprite_from_rgba(2 * r as u32 + 1, 2 * r as u32 + 1, &sun, (r, r));
        DawnLooks { tufts: land.tuft_sprites(gfx), night, dawn, sun }
    }
}

/// A smooth step from 0 to 1 as `ticks` goes from `from` over `length`.
fn ease_in(ticks: u64, from: u64, length: u64) -> f32 {
    let t = (ticks.saturating_sub(from) as f32 / length as f32).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Dawn {
    /// How far the clouds have broken, 0 to 1.
    fn clearing(&self, ticks: u64) -> f32 {
        ease_in(ticks, CLEAR_AT, CLEARING)
    }

    /// How far the sun has risen, 0 to 1.
    fn sunrise(&self, ticks: u64) -> f32 {
        ease_in(ticks, CLEAR_AT + SUN_LAG, SUNRISE)
    }

    /// Where the sun is: behind the burnt tree, rising from the land's edge into its crown,
    /// so that its rays come through the branches.
    fn sun_at(&self, ticks: u64) -> Vec2 {
        let s = self.land.spots;
        let low = Vec2::new(s.tree_foot.x + 12.0, s.tree_foot.y - 16.0);
        let high = Vec2::new(s.tree_foot.x + 12.0, s.tree_top.y + 30.0);
        low.lerp(high, self.sunrise(ticks))
    }
}

impl SetPiece for Dawn {
    fn setup(ctx: &mut Ctx, stage: &mut Stage, past: &Past) -> Self {
        let terrain = ctx.world.terrain.as_ref().expect("the clifftop's map has terrain layers");
        let land = Land::made(terrain).expect("the clifftop's map, tileset and tree");
        let ruin = match past.find::<Clifftop>().and_then(|c| c.ruin.clone()) {
            Some(ruin) => ruin,
            None => Arc::new(Ruin::aftermath(&land)),
        };
        let embers = Arc::new(ruin.embers(land.w));
        clear_tiles(ctx);
        land.build(ctx, Some(&ruin.at_dawn(&land)));
        light_the_scene(ctx);
        ctx.gfx.settings.fluid = Some(FluidSettings { look: FluidLook::smoke(), keep_velocity: 0.97, ..Default::default() });
        ctx.gfx.settings.volumetrics.density = 1.0;
        ctx.gfx.settings.volumetrics.dust_strength = 0.1;
        // The last of the storm: a cold wind and snow, under a sky that will break.
        ctx.weather.set_climate(Climate::wintry());
        ctx.weather.set(Readings { cover: 0.85, rain: 0.6, wind: Vec2::new(0.4, 0.0), gust: 0.3, storm: 0.0, wetness: 0.3, cold: 0.7 });
        ctx.weather.rainfall = Rainfall { max_rain_cells: 6000, snow_chance: 0.5, ..Rainfall::default() };
        // Fewer flakes than the engine's snow, brighter, and the nearest larger, so they
        // read as flakes drifting in the light, not as a field of stars.
        ctx.gfx.weather_look.snow = RainLook {
            density: 0.75,
            shares: [0.0, 0.7, 0.3],
            fall: [0.3, 0.5, 0.75],
            streaks: [0.0, 1.0, 1.0],
            colours: [[110, 118, 140], [222, 228, 240], [250, 252, 255]],
            emissive: 0.2,
            flutter: [0.6, 1.0, 1.8],
            ..RainLook::snow()
        };
        ctx.audio.weather = WeatherSounds { rain_light: None, rain_heavy: None, thunder: None, ..WeatherSounds::made() };
        // The journey cuts the camera to the hero inside these bounds: Dawn's one shot.
        let shot = land.spots.tree_foot + DAWN_SHOT;
        stage.bounds = (shot - VIEW * 0.5, shot + VIEW * 0.5);
        let art = stage.art;
        let (l, top, r, _) = land.spots.hollow;
        stage.hero.place(ctx, &art, Vec2::new((l + r) * 0.5, top + PIT));
        let burnt = burnt_tufts(&land, &ctx.world);
        let looks = Some(DawnLooks::make(&land, ctx.gfx));
        Dawn { land, embers, burnt, looks, pushes: PushField::default(), snow_shot: false }
    }

    fn moments() -> &'static [&'static str] {
        &["snow", "godrays"]
    }

    fn pilot() -> Box<dyn Section> {
        Box::new(DawnPilot::default())
    }

    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let ticks = stage.ticks();
        ctx.weather.set_focus(stage.cam.center());
        if self.looks.is_none() {
            self.looks = Some(DawnLooks::make(&self.land, ctx.gfx));
        }
        let at = stage.hero_at();
        if let Some(hero) = stage.hero.id.and_then(|id| ctx.actors.get(id))
            && hero.vel.x.abs() > 0.2
        {
            self.pushes.wake(at + Vec2::new(0.0, -4.0), hero.vel, 14.0, 18.0);
        }
        self.pushes.tick(ctx.time.bubbles());
        let shot = self.land.spots.tree_foot + DAWN_SHOT;
        direct(stage, (Vec2::ZERO, Vec2::new(self.land.w as f32, VIEW_FLOOR)), shot, Vec2::splat(0.05), Vec2::ZERO);
        if ticks == CLEAR_AT {
            ctx.weather.force(WeatherState::Clear, CLEARING as u32);
        }
        // The embers keep warm: the snow melts round them, and they smoke.
        for (k, &e) in self.embers.iter().enumerate().step_by(3) {
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.heat_circle(e, 1.5, 24);
            }
            if (ticks + k as u64).is_multiple_of(9) && noise(k as u32, ticks as u32) < 0.5 {
                ctx.gfx.fluid_emit(e + Vec2::new(0.0, -2.0), [0.3, 0.05, 0.0, 0.0], 1.5);
            }
        }
        // The look rises from night to dawn as the clouds break: the sky warms from the
        // horizon up, and the light stays low enough for the rays to show.
        let (p, sun) = (self.clearing(ticks), self.sunrise(ticks));
        let s = &mut ctx.gfx.settings;
        s.ambient = Color::hex(0x50597a).scale(0.6).lerp(Color::hex(0x6e4a6a).scale(0.75), p);
        s.sky_top = Color::hex(0x232540).lerp(Color::hex(0x34385a), p).lerp(Color::hex(0x6e4a6a), sun * 0.6);
        s.sky_bottom = Color::hex(0x50597a).lerp(Color::hex(0x6e4a6a), p).lerp(Color::hex(0xecb48c), sun * 0.8);
        if !self.snow_shot && ticks.is_multiple_of(30) {
            let (min, max) = stage.cam.view_rect();
            if count_in(&ctx.world, min, max, 1, &[Material::Snow]) >= SNOW_SHOT {
                self.snow_shot = true;
                stage.moment("snow");
            }
        }
        if ticks == RAYS_AT {
            stage.moment("godrays");
        }
    }

    fn draw(&self, frame: &mut Frame, stage: &Stage) {
        let Some(looks) = &self.looks else { return };
        let ticks = stage.ticks();
        let (p, rise) = (self.clearing(ticks), self.sunrise(ticks));
        frame.push_field(&self.pushes);
        lamp(frame, stage, 0.5 * (1.0 - p), 40.0);
        draw_tufts(frame, stage, &self.land, &looks.tufts, self.burnt);
        let cam = stage.cam.at(frame.alpha());
        let t = ticks as f32 + frame.alpha();
        let sun = self.sun_at(ticks);
        if rise > 0.0 {
            // It comes up out of the haze on the horizon.
            frame.sprite(looks.sun, sun.floor()).layer(CLOUD_LAYER - 1).unlit().opacity(rise * 4.0).emissive(0.9 * rise);
        }
        // Once the sun is over the land, its light: low and warm over the land from the
        // right, and the rays, a point light at the sun that the branches and the low
        // clouds cut into shafts.
        let up = ((rise - 0.25) / 0.75).clamp(0.0, 1.0);
        if up > 0.0 {
            frame.light(Light::directional(SUN_DIR.normalize()).color(Color::hex(0xecb48c)).intensity(0.9 * up).shadow(Shadow::Soft(4.0)));
            frame.light(Light::point(sun, 460.0).color(Color::hex(0xffd166)).intensity(1.6 * up).shadow(Shadow::Soft(2.0)).volumetric(3.2 * up));
        }
        // The clouds: banks low behind the tree, and two layers above, each by night until
        // the dawn lights them. As the sky clears they part from the sun and thin away.
        for k in 0..CLOUDS {
            let k32 = k as u32;
            let (row, speed, part, thin) = match k {
                k if k < LOW => (sun.y - cam.y - 14.0 + noise(k32, 42) * 22.0, 0.012, 60.0, 0.3),
                k if k < MIDDLE => (-34.0 + noise(k32, 42) * 18.0, 0.025, 110.0, 0.55),
                _ => (-74.0 + noise(k32, 42) * 14.0, 0.04, 150.0, 0.7),
            };
            let span = 560.0;
            let x = (noise(k32, 40) * span + t * speed).rem_euclid(span) - span * 0.5;
            let side = if cam.x + x < sun.x { -1.0 } else { 1.0 };
            let at = Vec2::new(cam.x + x + side * part * p, cam.y + row + (noise(k32, 46) - 0.5) * 16.0 - 10.0 * p * noise(k32, 44));
            // Thinning: each cloud has its moment to go, and dithers away.
            let left = ((noise(k32, 43) - thin * p) * 5.0).clamp(0.0, 1.0);
            if left <= 0.0 {
                continue;
            }
            let lit = ease_in(ticks, CLEAR_AT + (noise(k32, 45) * 120.0) as u64, CLEARING / 2);
            if lit < 1.0 {
                frame.sprite(looks.night[k], at.floor()).layer(CLOUD_LAYER).unlit().opacity(left * (1.0 - lit));
            }
            if lit > 0.0 {
                let c = frame.sprite(looks.dawn[k], at.floor()).layer(CLOUD_LAYER).unlit().opacity(left * lit);
                // The clouds by the sun cut its light into rays.
                if k < MIDDLE && at.distance(sun) < 170.0 {
                    c.casts_shadow();
                }
            }
        }
        // A few embers glow and flicker in the char: the tree smoulders, it no longer burns.
        for (k, &e) in self.embers.iter().enumerate().step_by(4) {
            let flicker = noise(k as u32, (ticks / 6) as u32);
            if flicker > 0.45 {
                let c = if flicker > 0.85 { 0xffd166 } else { 0xf08a24 };
                frame.sprite(Sprite::WHITE, e.floor()).layer(TUFT_LAYER).tint(Color::hex(c)).emissive(0.6 + flicker);
            }
        }
    }

    fn done(&self, stage: &Stage) -> bool {
        stage.ticks() >= DAWN_ENDS
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        ctx.audio.weather = WeatherSounds::default();
        ctx.gfx.weather_look.snow = RainLook::snow();
    }

    fn hash_into(&self, hash: &mut StateHash) {
        hash.write_pod(&[self.snow_shot as u64]);
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        let embers: Vec<[f32; 2]> = self.embers.iter().map(|&e| e.into()).collect();
        voidlith::save::to_json(&DawnSave { embers, burnt: self.burnt.to_string(), snow_shot: self.snow_shot })
    }

    fn load(bytes: &[u8]) -> Result<Self, String> {
        let s: DawnSave = voidlith::save::from_json(bytes)?;
        Ok(Dawn {
            land: Land::made_earlier()?,
            embers: Arc::new(s.embers.into_iter().map(Vec2::from).collect()),
            burnt: s.burnt.parse().map_err(|e| format!("dawn's burnt tufts: {e}"))?,
            looks: None,
            pushes: PushField::default(),
            snow_shot: s.snow_shot,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct DawnSave {
    embers: Vec<[f32; 2]>,
    /// A `u128`, which JSON numbers cannot hold.
    burnt: String,
    snow_shot: bool,
}

/// What Dawn's pilot is doing.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
enum DawnStep {
    /// Gets its breath at the bottom of the pit, then jumps out of it.
    #[default]
    Climb,
    /// Walks to the burnt tree and stands by it, in the snow and then in the sunrise.
    Tree,
}

/// Dawn's part of the Autopilot.
#[derive(Default)]
struct DawnPilot {
    step: DawnStep,
    until: u64,
}

impl Section for DawnPilot {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands) {
        let (Some(piece), Some(hero)) = (sight.piece::<Dawn>(), sight.hero()) else { return };
        let (tick, at, s) = (sight.tick, hero.pos, piece.land.spots);
        if tick < self.until {
            return;
        }
        match self.step {
            DawnStep::Climb => {
                if sight.ticks() < 150 {
                    return;
                }
                hands.walk(1.0);
                if hero.on_ground && at.y > s.hollow.1 {
                    hands.hold(Verb::Jump);
                }
                if hero.on_ground && at.y < s.hollow.1 - 2.0 {
                    (self.step, self.until) = (DawnStep::Tree, tick + 40);
                }
            }
            DawnStep::Tree => {
                if at.x < s.tree_foot.x - TREE_STAND {
                    hands.walk(1.0);
                }
            }
        }
    }
}
