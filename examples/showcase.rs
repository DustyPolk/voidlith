//! The showcase: a walk through the engine's features, one exhibit at a time.
//!
//! A title, then a side-view world of exhibits joined left to right by doors, then an end
//! screen. You run, jump and dig, and carry a tool, switched with a key: a torch that sets
//! things alight, a zap that discharges into the ground, three liquids to pour (water, oil
//! and acid), and a blast. Each exhibit has a sign that names what it shows and the keys to
//! try. Fourteen exhibits: light, feel, three for the elements, weather and sound, time and
//! scripts, sprites, enemies that burn, day and night, tiles and smoke, buoyancy (pits of
//! water and oil to swim, with a crate, a stone and a log), a rewind exhibit (a fall undone, an
//! echo that holds a door, a slow time bubble), and a finale in a storm. P pauses.
//!
//!   A/D or arrows   run            Space, W or Up   jump          J   dig
//!   K               use the tool   Q / E            next / previous tool
//!   P               pause          Esc              quit
//!   In the buoyancy exhibit: S or Down dives, Space strokes up and jumps out at the surface,
//!   F drops the crate, the stone and the log in again.
//!   In the rewind exhibit: hold Z to turn time back, and let go to go on from there.
//!   Gamepad: left stick or d-pad to run, South to jump, West to dig, East to use the tool,
//!   R1 / L1 to change it, South or Start to begin, Start to pause.
//!   The title, the signs and the line at the top name the keys or the pad's buttons (as on
//!   an Xbox pad), whichever was used last.
//!
//! Run:                   cargo run --release --example showcase
//! Begin in exhibit N:    cargo run --release --example showcase -- --room 9   (1 to 14, as the
//!                        line at the top counts them; 9 is the burning exhibit)
//! Scripted, no window:   cargo run --release --example showcase -- --headless <output directory>
//! The cost of a tick:    cargo run --release --example showcase -- --cost

use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::audio::{Audio, MaterialSounds, VoiceId, WeatherSounds};
use voidlith::engine::tuning::TuneValue;
#[cfg(feature = "debug-overlay")]
use voidlith::engine::tuning::{TuneSide, WidgetRect};
use voidlith::gfx::{BufferView, Gi};
use voidlith::gfx::fluid::{FluidLook, FluidSettings};
use voidlith::gfx::font::{Align, FontGrid, FontId};
use voidlith::gfx::frame::{Distort, SwapSet};
use voidlith::gfx::particles::{Impulse, ParticleKind, Shatter, Spawn};
use voidlith::input::{InputDevice, InputLog, PadAxis, PadButton};
use voidlith::sim::actors::{Burn, PutOut, Sensed};
use voidlith::sim::bubbles::{BubbleShape, BubbleVisual};
use voidlith::sim::transition::{Transition, TransitionLook, Wipe};
use voidlith::sim::weather::{Climate, Rainfall, WeatherEvent, WeatherState, cold_of, sun_height};
use voidlith::sim::StateHash;
use voidlith::world::cycles::Cycle;
use voidlith::world::events::MaterialEvent;
use std::time::Instant;

/// The view, and each exhibit: one screen wide.
pub const W: u32 = 320;
pub const H: u32 = 180;
/// The top of the floor.
pub const FLOOR: u32 = 150;
/// A door: an opening in the wall between two exhibits, this high above the floor.
const DOOR_HIGH: u32 = 28;
/// The walls between exhibits are this thick.
const WALL: u32 = 6;

/// The exhibits, left to right: the name on the sign, what it shows, and the controls to
/// try there, with each action in braces, named on the sign by the device in use
/// (`Input::hint`). The time controls are keys only.
pub const EXHIBITS: [(&str, &str, &str); 14] = [
    ("LIGHT", "LIT BY WHAT GLOWS, AND BY LAMPS", "{gi} GI  {ramps} RAMPS  {held dither} DITHER  {buffers} BUFFERS  {stats} STATS"),
    ("FEEL", "HIT, DASH, SLOW TIME, SHATTER", "{dig} HIT  {dash} DASH  {slow motion} SLOW MOTION"),
    ("FIRE AND AIR", "GRASS, WOOD, SMOKE AND WIND", "{use} TORCH  {next tool} {previous tool} CHANGE TOOL  {use} POUR WATER"),
    ("HEAT AND CHANGE", "STEAM, LAVA, ICE, METAL, SAND, MUD, A WET FIELD", "{use} POUR WATER ON THE DIRT  {use} TORCH THE FIELD"),
    ("CURRENT, GROWTH AND MORE", "LIVE WATER, WET WOOD, GRASS, LIGHTNING, OIL, ACID, POWDER", "{use} ZAP  {use} POUR OIL ON THE POOL  {use} BLAST THE BANK  {use} POUR ACID"),
    ("WEATHER AND SOUND", "RAIN, A STORM, A CAVE THAT ECHOES, A WATERFALL", "{weather} WEATHER  {night} NIGHT  {strike} LIGHTNING WHERE YOU AIM"),
    ("TIME AND SCRIPTS", "BURN, BLAST, STRIKE, THEN TURN TIME BACK", "F9 HOLD TO REWIND  F11 REPLAY  F5 GO ON  {strike} STRIKE"),
    ("SPRITES", "OUTLINE, PALETTE SWAP, SILHOUETTE, WOBBLE, TRANSFORM", "WALK BEHIND THE PILLAR"),
    ("BURNING", "SLIMES CATCH FIRE, SPREAD IT, AND THE POOL PUTS THEM OUT", "{use} TORCH THE GRASS OR A SLIME"),
    ("DAY AND NIGHT", "A LOW SUN, LONG SHADOWS, NIGHTFALL AND SPOT LIGHTS", "STAND AND WATCH THE SUN GO DOWN"),
    ("TILES AND SMOKE", "ANIMATED TILES, A PARALLAX LAYER, SMOKE THAT PARTS ROUND YOU", "WALK THROUGH THE SMOKE"),
    ("BUOYANCY", "A CRATE FLOATS, A STONE SINKS, A LOG RESTS IN OIL ON WATER", "{dive} DIVE  {jump} SWIM UP, TAP TO JUMP OUT  {drop} DROP AGAIN"),
    ("REWIND", "A FALL UNDONE, AN ECHO HOLDS THE DOOR, A SLOW BUBBLE", "{rewind} HOLD TO TURN TIME BACK  STAND ON THE PLATE, THEN REWIND: YOUR ECHO REPEATS IT"),
    ("FINALE", "A STORM. REACH THE BEACON IN THE FORT ON THE HILL", "{use} BLAST THE WALL  F9 IF IT GOES WRONG"),
];

/// The tools the player carries, in the order the tool key goes through them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    Torch,
    Zap,
    Water,
    Oil,
    Acid,
    Blast,
}

pub const TOOLS: [Tool; 6] = [Tool::Torch, Tool::Zap, Tool::Water, Tool::Oil, Tool::Acid, Tool::Blast];

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Torch => "TORCH",
            Tool::Zap => "ZAP",
            Tool::Water => "POUR WATER",
            Tool::Oil => "POUR OIL",
            Tool::Acid => "POUR ACID",
            Tool::Blast => "BLAST",
        }
    }
    /// The liquid a pouring tool pours.
    fn liquid(self) -> Option<Material> {
        match self {
            Tool::Water => Some(Material::Water),
            Tool::Oil => Some(Material::Oil),
            Tool::Acid => Some(Material::Acid),
            _ => None,
        }
    }
}

/// The palette, written as its ramps, each one material from shadow to highlight: the
/// quantizer draws every pixel in these colours, ramp-aware lighting moves a colour along
/// its row, and the held dither keeps a pixel's choice while its light flickers.
#[rustfmt::skip]
pub const RAMPS: &[&[u32]] = &[
    &[0x0b0d1a, 0x151a2e, 0x1f2a44, 0x2d3a5c, 0x45547a, 0x6d7a99, 0x9aa7c0, 0xcdd6e3], // stone and sky
    &[0x2a1418, 0x4a1f1c, 0x7a2e1e, 0xb0471f, 0xf07b23, 0xf9b83a, 0xfdf07a, 0xfff8d0], // fire and lamps
    &[0x0b0d1a, 0x14305c, 0x24509a, 0x3a86d6, 0x73c8f0, 0xc8f0ff],                     // crystal and water
    &[0x0b0d1a, 0x12261c, 0x1f4a2a, 0x2f7336, 0x58a84a, 0x9bd66a, 0xd8f5a0],           // moss and acid
    &[0x151a2e, 0x2a1f1a, 0x3a2a18, 0x4a3628, 0x6a4e2c, 0x8f6a4e, 0xc8a060, 0xf0e0b0], // rock, wood and signs
    &[0x151a2e, 0x2a2a3a, 0x3a7ad0, 0xe8b04a, 0xf0c8a0, 0xffffff],                     // the player and text
    &[0x4a1008, 0x8a1c0c, 0xc8340c, 0xf0600e, 0xff9a1e, 0xffd24a],                     // lava, cycled
    &[0x1a4a78, 0x2a6ea8, 0x4a96d0, 0x7ec4ec, 0xb8e4f8, 0xeaf8ff],                     // the waterfall, cycled
];

/// The two ramps that cycle (9.15), with colours no other art uses, so that only the lava and
/// the waterfall move: indexes into `RAMPS`, and their speeds in entries a second.
pub const LAVA_RAMP: usize = 6;
pub const FALL_RAMP: usize = 7;
const LAVA_SPEED: f32 = 6.0;
const FALL_SPEED: f32 = 9.0;

/// The cycles the light exhibit shows, on `Settings::cycles`: the lava and the waterfall.
fn cycles() -> Vec<Cycle> {
    vec![Cycle::new(LAVA_RAMP, LAVA_SPEED), Cycle::new(FALL_RAMP, FALL_SPEED)]
}

/// The light exhibit's lava: a river high over the lamps' side that runs into a fall, and a
/// waterfall in the gap before them, both hung clear of the floor so that the player walks
/// under. They are far from the cave, whose light is only what glows in it.
const LAVA_RIVER: ((u32, u32), (u32, u32)) = ((236, 272), (60, 66));
const LAVA_FALL: ((u32, u32), (u32, u32)) = ((264, 272), (66, 110));
const FALL: ((u32, u32), (u32, u32)) = ((222, 230), (66, 110));

/// The colour of entry `entry` of ramp `ramp`, as a pixel with `alpha`.
fn ramp_pixel(ramp: usize, entry: u32, alpha: u8) -> [u8; 4] {
    let hex = RAMPS[ramp][entry as usize % RAMPS[ramp].len()];
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, alpha]
}

/// The palette of `RAMPS`.
pub fn palette() -> Palette {
    let mut colours: Vec<u32> = RAMPS.iter().flat_map(|ramp| ramp.iter().copied()).collect();
    colours.sort_unstable();
    colours.dedup();
    Palette::from_hex(&colours).with_ramps(RAMPS)
}

/// The weather exhibit's fifth state, after the storm: a cold snowfall.
const SNOWING: usize = WeatherState::ALL.len();
/// The chance a probe that lands makes a pixel of snow: a heavy fall, so that it lies in eight
/// seconds (the engine's 0.08 is about ten pixels deep in a minute over a wide world).
const SNOW_CHANCE: f32 = 0.6;
/// How much the wind blows the snow about, a tenth of the engine's, so that it mostly lies where it falls.
const SNOW_DRIFT: f32 = 0.05;

/// The light exhibit's switches, as the keys turn them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Switches {
    /// Global illumination: what glows lights the cave.
    pub gi: bool,
    /// Ramp-aware lighting: shadows and highlights move a colour along its ramp.
    pub ramps: bool,
    /// The held dither: a pixel keeps its colour while its light flickers a little.
    pub held_dither: bool,
}

/// The light exhibit: a cave on the left lit only by glowing pixels, crystals in its roof
/// and embers in its floor, and on the right two lamps with stone pillars that cast soft
/// shadows. Returns the pixel at (x, y) of the first exhibit, or `None` for what the
/// plain world has there.
fn light_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    // The lava glows by 1 - alpha / 255, and lights the cave with colours that move; the bands
    // run down the fall, since a cycle moves each colour one entry lighter.
    let in_fall = (LAVA_FALL.0.0..LAVA_FALL.0.1).contains(&x) && (LAVA_FALL.1.0..LAVA_FALL.1.1).contains(&y);
    if in_fall || ((LAVA_RIVER.0.0..LAVA_RIVER.0.1).contains(&x) && (LAVA_RIVER.1.0..LAVA_RIVER.1.1).contains(&y)) {
        return Some((ramp_pixel(LAVA_RAMP, 600 - (y + x / 2) / 3, 40), Material::Rock));
    }
    // The waterfall does not glow: the lamps light it.
    if (FALL.0.0..FALL.0.1).contains(&x) && (FALL.1.0..FALL.1.1).contains(&y) {
        return Some((ramp_pixel(FALL_RAMP, 600 - (y + x) / 2, 255), Material::Rock));
    }
    // The cave's roof, from the left wall to past the middle, with crystals hanging from it.
    if (10..150).contains(&x) && (78..86).contains(&y) {
        return Some(([0x2d, 0x3a, 0x5c, 255], Material::Rock));
    }
    // Crystals, wider at the root: a pixel that is solid and glows by 1 - alpha / 255.
    let crystal = [(30u32, 9u32), (62, 12), (96, 10), (128, 7)].iter().any(|&(cx, len)| (86..86 + len).contains(&y) && x.abs_diff(cx) <= 2 - (2 * (y - 86) / len).min(2));
    if crystal {
        return Some(([0x73, 0xc8, 0xf0, 24], Material::Rock));
    }
    // Embers in the cave's floor, glowing orange.
    if (52..96).contains(&x) && (FLOOR..FLOOR + 3).contains(&y) && (x * 7 + y * 3) % 5 < 3 {
        return Some(([0xf0, 0x7b, 0x23, 40], Material::Rock));
    }
    // A boulder to dig, small enough that a dig takes nearly all of it.
    if (BOULDER.0..BOULDER.1).contains(&x) && (FLOOR - 8..FLOOR).contains(&y) {
        return Some(([0x6d, 0x7a, 0x99, 255], Material::Rock));
    }
    // Low pillars on the right, under the lamps, low enough to jump: they cast the shadows.
    if ((214..220).contains(&x) || (262..268).contains(&x)) && (FLOOR - 18..FLOOR).contains(&y) {
        return Some(([0x45, 0x54, 0x7a, 255], Material::Rock));
    }
    None
}

/// Where the showcase's files live by default.
const DEFAULT_ASSET_ROOT: &str = "assets/showcase";

/// Where the player starts in exhibit `room`.
fn start_at(room: usize) -> Vec2 {
    START + Vec2::new(room.min(EXHIBITS.len() - 1) as f32 * W as f32, 0.0)
}

/// The path of one of the showcase's files under `root`.
fn asset_in(root: &str, name: &str) -> String {
    format!("{root}/{name}")
}

/// The light exhibit's tile map, `light_glow.tmj`: a row of glowing tiles on the cave's
/// floor, its tileset's tiles marked `emissive`, which light the cave with global
/// illumination. Where its top-left corner is, and the layer it is drawn on.
pub const GLOW_MAP_AT: Vec2 = Vec2::new(96.0, (FLOOR - 8) as f32);
pub const GLOW_MAP_LAYER: u8 = 35;
/// The banner, `banner.png`, hung under the light exhibit's lamps: art from a file.
pub const BANNER_AT: Vec2 = Vec2::new(240.0, 130.0);

/// The light exhibit's boulder, which the scripted run digs with the mouse.
pub const BOULDER: (u32, u32) = (180, 186);

/// The rooms of the elements, whose material sounds are heard.
pub const ELEMENT_ROOMS: std::ops::RangeInclusive<usize> = 2..=4;

/// The fire-and-air exhibit, the third: its left edge, and where its parts stand.
pub const FIRE_X: f32 = 2.0 * W as f32;
/// In a row along the floor: dry grass, a low wooden wall against it, and wet grass beyond.
/// The grass fire lights the wall, and the wall, burning long, heats the wet grass.
pub const DRY_GRASS: (u32, u32) = (16, 56);
pub const WALL_WOOD: (u32, u32) = (56, 62);
pub const WET_GRASS: (u32, u32) = (62, 100);
/// The wall is low, so that the player can jump it and the char it leaves.
pub const WALL_HIGH: u32 = 10;
/// The wind that blows in it, in pixels a tick.
pub const FIRE_WIND: f32 = 0.5;
/// The crate the player pours water on.
pub const CRATE: (u32, u32) = (270, 282);
const K_SPARK: u8 = 6;
/// The particle kind of the arcs that dance on live water.
const K_ARC: u8 = 7;
/// The particle kind of the waterfall's water.
const K_DROP: u8 = 8;
/// The particle kind of the spray a splash throws up.
const K_SPRAY: u8 = 10;

/// The fire-and-air exhibit's pixel at (x, y), x from its left edge.
fn fire_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    const WOOD: [u8; 4] = [0x8f, 0x6a, 0x4e, 255];
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    const GRASS: [u8; 4] = [0x58, 0xa8, 0x4a, 255];
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    // Grass, three pixels deep on the floor, dry and then, past the wall, wet.
    if (FLOOR - 3..FLOOR).contains(&y) && (inside(DRY_GRASS, x) || inside(WET_GRASS, x)) {
        return Some((GRASS, Material::Grass));
    }
    if inside(WALL_WOOD, x) && (FLOOR - WALL_HIGH..FLOOR).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    // A wooden post hanging from a rock shelf, short of the floor so the player passes under.
    if (108..134).contains(&x) && (96..100).contains(&y) {
        return Some((ROCK, Material::Rock));
    }
    if (119..122).contains(&x) && (100..138).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    // An open hut: rock walls with a doorway at the foot of each, a roof, wood inside.
    let hut_wall = (x == 146 || x == 147 || x == 196 || x == 197) && (102..136).contains(&y);
    if hut_wall || ((146..198).contains(&x) && (100..103).contains(&y)) {
        return Some((ROCK, Material::Rock));
    }
    if (162..182).contains(&x) && (FLOOR - 7..FLOOR).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    // A sealed room on a slab, the player passing under it; wood inside.
    let sealed_wall = (208..244).contains(&x) && (100..128).contains(&y) && !((210..242).contains(&x) && (102..124).contains(&y));
    if sealed_wall {
        return Some((ROCK, Material::Rock));
    }
    if (214..238).contains(&x) && (116..124).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    // A crate, to pour water on once it burns.
    if inside(CRATE, x) && (FLOOR - 10..FLOOR).contains(&y) {
        return Some((WOOD, Material::Wood));
    }
    None
}

/// The heat-and-change exhibit, the fourth: its left edge.
pub const HEAT_X: f32 = 3.0 * W as f32;
/// On the floor: a heap of sand, a bed of dirt, and a field of grass on dirt whose right half
/// the rain has wet.
pub const SAND: (u32, u32) = (22, 58);
pub const DIRT: (u32, u32) = (90, 140);
pub const FIELD: (u32, u32) = (170, 300);
pub const FIELD_WET: u32 = 236;
/// On a shelf over the floor: the parts painted in when the player first comes in.
pub const SHELF: u32 = 120;
pub const STEAM_BOX: ((u32, u32), (u32, u32)) = ((14, 52), (74, 96));
pub const LAVA_POOL: ((u32, u32), (u32, u32)) = ((66, 94), (108, 120));
pub const WATER_POOL: ((u32, u32), (u32, u32)) = ((94, 122), (108, 120));
pub const BEAM: ((u32, u32), (u32, u32)) = ((144, 166), (106, 111));
pub const ICE: ((u32, u32), (u32, u32)) = ((202, 228), (110, 120));
pub const POND: ((u32, u32), (u32, u32)) = ((238, 274), (107, 120));
pub const METAL_BAR: ((u32, u32), (u32, u32)) = ((282, 313), (92, 95));
pub const ROCK_BAR: ((u32, u32), (u32, u32)) = ((282, 313), (100, 103));

/// The heat-and-change exhibit's pixel at (x, y), x from its left edge: the rock that holds
/// its scenes, and what lies on its floor.
fn heat_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    let in_box = |b: ((u32, u32), (u32, u32))| inside(b.0, x) && inside(b.1, y);
    let rock = Some((ROCK, Material::Rock));
    // The shelf the scenes stand on, the player passing under it.
    if (8..314).contains(&x) && (SHELF..SHELF + 4).contains(&y) {
        return rock;
    }
    // A cold ceiling over the steam.
    if (8..58).contains(&x) && (70..73).contains(&y) {
        return rock;
    }
    // The basin of lava and water, the tray of lava under the beam, the lava pocket beside
    // the ice, and the cold pond with its lid, all rock.
    let walls = [(64, 66), (122, 124), (130, 132), (178, 180), (186, 188), (200, 202), (236, 238), (274, 276)];
    if walls.iter().any(|&w| inside(w, x)) && (104..SHELF).contains(&y) {
        return rock;
    }
    if (236..276).contains(&x) && (103..107).contains(&y) {
        return rock;
    }
    if (202..228).contains(&x) && (120..SHELF).contains(&y) {
        return rock;
    }
    // The bars, metal over rock, which the exhibit heats at their left ends.
    if in_box(METAL_BAR) {
        return Some(([0xcd, 0xd6, 0xe3, 255], Material::Metal));
    }
    if in_box(ROCK_BAR) {
        return rock;
    }
    // On the floor: sand, a bed of dirt, a field of grass on dirt.
    if inside(SAND, x) && (FLOOR - 10..FLOOR).contains(&y) {
        return Some(([0xf9, 0xb8, 0x3a, 255], Material::Sand));
    }
    if inside(DIRT, x) && (FLOOR - 8..FLOOR).contains(&y) {
        return Some(([0x6a, 0x4e, 0x2c, 255], Material::Dirt));
    }
    if inside(FIELD, x) && (FLOOR - 3..FLOOR).contains(&y) {
        return Some(([0x58, 0xa8, 0x4a, 255], Material::Grass));
    }
    None
}

/// The current-and-growth exhibit, the fifth: its left edge.
pub const CUR_X: f32 = 4.0 * W as f32;
/// Two pools in a rock basin on the floor, a pillar between them, the water's top at
/// `WATER_TOP`; a metal fence that dips into the first and runs over the second without
/// touching it. Its post goes two pixels into the water, so the player walks under it.
pub const POOL_A: (u32, u32) = (22, 62);
pub const POOL_B: (u32, u32) = (70, 108);
pub const WATER_TOP: u32 = 138;
pub const FENCE_X: u32 = 40;
pub const FENCE_Y: u32 = 118;
pub const FENCE_END: u32 = 106;
/// A plank of wood on the floor, soaked when the player first comes in. Its top row is at the
/// height the player's tools aim, where a flame has air.
pub const PLANK: (u32, u32) = (122, 154);
pub const PLANK_TOP: u32 = 144;
/// A bed of dirt, kept damp while the player is here, grass along its left part, which is
/// set alight when the player first comes in.
pub const BED: (u32, u32) = (154, 222);
pub const BED_GRASS: u32 = 192;
/// A pool at the foot of the heap, which the heap is a bank of sand beside.
pub const BANK_POOL: (u32, u32) = (226, 246);
pub const BANK_WATER_TOP: u32 = 140;
/// A cup of glass on the floor by the way out, acid in it, put there when the player first
/// comes in.
pub const CUP: (u32, u32) = (302, 310);
pub const CUP_TOP: u32 = 140;
/// A shelf high over the pools, a trail of powder along it. It ends before the plank, so
/// that the smoke of the fires past it rises freely: fire here needs air.
pub const POWDER_SHELF: (u32, u32) = (8, 112);
pub const POWDER_SHELF_Y: u32 = 64;
pub const TRAIL: (u32, u32) = (14, 106);
/// How long after oil is poured on the second pool the oil is lit, and then water thrown on
/// it. The trail of powder is lit when the player reaches the cup, on the way out, so that its
/// blasts, which throw grains of powder down on the pools, come after everything else.
pub const OIL_LIT_AFTER: u64 = 60;
pub const DOUSED_AFTER: u64 = 90;
/// A heap of sand, the highest ground near where the lightning is called down.
pub const HEAP: (u32, u32) = (246, 280);
pub const HEAP_HIGH: u32 = 16;
/// How long after the player first comes in the lightning strikes the sand.
pub const STRIKE_AFTER: u64 = 300;

/// The current-and-growth exhibit's pixel at (x, y), x from its left edge.
fn current_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    // The basin's walls and the pillar between the pools, as high as a jump, and high enough
    // over the water that oil poured on the second pool stays in it.
    if [(20, 22), (62, 70), (108, 110)].iter().any(|&w| inside(w, x)) && (WATER_TOP - 4..FLOOR).contains(&y) {
        return Some((ROCK, Material::Rock));
    }
    if (x == FENCE_X && (FENCE_Y..WATER_TOP + 2).contains(&y)) || (y == FENCE_Y && (FENCE_X..FENCE_END).contains(&x)) {
        return Some(([0xcd, 0xd6, 0xe3, 255], Material::Metal));
    }
    if (inside(POOL_A, x) || inside(POOL_B, x)) && (WATER_TOP..FLOOR).contains(&y) {
        return Some(([0x3a, 0x86, 0xd6, 255], Material::Water));
    }
    if inside(PLANK, x) && (PLANK_TOP..FLOOR).contains(&y) {
        return Some(([0x8f, 0x6a, 0x4e, 255], Material::Wood));
    }
    // The pool at the foot of the bank, walled on its left.
    if inside((224, 226), x) && (BANK_WATER_TOP - 2..FLOOR).contains(&y) {
        return Some((ROCK, Material::Rock));
    }
    if inside(BANK_POOL, x) && (BANK_WATER_TOP..FLOOR).contains(&y) {
        return Some(([0x3a, 0x86, 0xd6, 255], Material::Water));
    }
    // The cup, walls and bottom of glass.
    if inside(CUP, x) && (CUP_TOP..FLOOR).contains(&y) && (x == CUP.0 || x == CUP.1 - 1 || y == FLOOR - 1) {
        return Some(([0xc8, 0xf0, 0xff, 255], Material::Glass));
    }
    // The high shelf and the trail of powder on it.
    if inside(POWDER_SHELF, x) && (POWDER_SHELF_Y..POWDER_SHELF_Y + 3).contains(&y) {
        return Some((ROCK, Material::Rock));
    }
    if inside(TRAIL, x) && (POWDER_SHELF_Y - 2..POWDER_SHELF_Y).contains(&y) {
        return Some(([0x3a, 0x38, 0x3e, 255], Material::Powder));
    }
    if inside(BED, x) && (FLOOR - 5..FLOOR).contains(&y) {
        return Some(([0x6a, 0x4e, 0x2c, 255], Material::Dirt));
    }
    if (BED.0..BED_GRASS).contains(&x) && y == FLOOR - 6 {
        return Some(([0x58, 0xa8, 0x4a, 255], Material::Grass));
    }
    // The heap: a slope up to its peak and down again.
    let peak = (HEAP.0 + HEAP.1) / 2;
    if inside(HEAP, x) && y < FLOOR && FLOOR - y <= HEAP_HIGH.saturating_sub(x.abs_diff(peak) * HEAP_HIGH / ((HEAP.1 - HEAP.0) / 2)).max(1) {
        return Some(([0xf9, 0xb8, 0x3a, 255], Material::Sand));
    }
    None
}

/// The weather exhibit, the sixth: its left edge.
pub const WEATHER_X: f32 = 5.0 * W as f32;
/// A wooden hut with a door each side, under a slate roof wider than its walls, so that its
/// eaves drip; a lamp hangs under the left eave.
pub const HUT: (u32, u32) = (80, 130);
pub const ROOF: (u32, u32) = (70, 140);
pub const ROOF_Y: u32 = 120;
pub const HUT_LAMP: Vec2 = Vec2::new(WEATHER_X + 74.0, 125.0);
/// A lantern standing on the ground out in the open, which wet ground mirrors.
pub const GROUND_LANTERN: Vec2 = Vec2::new(WEATHER_X + 68.0, (FLOOR - 2) as f32);
/// Grass along the valley's floor, and where tufts that sway in the wind stand.
pub const VALLEY_GRASS: (u32, u32) = (10, 196);
pub const TUFTS: [u32; 14] = [16, 22, 29, 35, 42, 48, 55, 61, 146, 152, 159, 165, 172, 179];
/// Past the valley, a hill with a cave through it, a doorway at the foot of each side; then
/// a waterfall falling from a ledge, heard through the hill's rock until the player is out.
pub const HILL: (u32, u32) = (206, 290);
pub const HILL_TOP: u32 = 96;
pub const CAVE: (u32, u32) = (216, 280);
pub const CAVE_TOP: u32 = 112;
pub const CAVE_DOOR: u32 = 12;
pub const LEDGE: (u32, u32) = (290, 314);
pub const WATERFALL: Vec2 = Vec2::new(WEATHER_X + 303.0, 125.0);
/// Where water drips in the cave, every `DRIP_EVERY` ticks.
pub const DRIP: Vec2 = Vec2::new(WEATHER_X + 248.0, (CAVE_TOP + 1) as f32);
pub const DRIP_EVERY: u64 = 60;

/// The weather exhibit's pixel at (x, y), x from its left edge.
fn weather_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    // The hill, hollow, with a doorway at the foot of each side; the ledge the water falls
    // from.
    let hollow = inside(CAVE, x) && (CAVE_TOP..FLOOR).contains(&y);
    let doors = inside(HILL, x) && (FLOOR - CAVE_DOOR..FLOOR).contains(&y);
    if (inside(HILL, x) && (HILL_TOP..FLOOR).contains(&y) && !hollow && !doors) || (inside(LEDGE, x) && (HILL_TOP..HILL_TOP + 4).contains(&y)) {
        return Some(([0x6d, 0x7a, 0x99, 255], Material::Rock));
    }
    if inside(ROOF, x) && (ROOF_Y..ROOF_Y + 4).contains(&y) {
        return Some(([0x46, 0x4a, 0x56, 255], Material::Rock));
    }
    if (inside((HUT.0, HUT.0 + 2), x) || inside((HUT.1 - 2, HUT.1), x)) && (ROOF_Y + 4..FLOOR - 12).contains(&y) {
        return Some(([0x8f, 0x6a, 0x4e, 255], Material::Wood));
    }
    if inside(VALLEY_GRASS, x) && (FLOOR - 2..FLOOR).contains(&y) {
        return Some(([0x58, 0xa8, 0x4a, 255], Material::Grass));
    }
    None
}

/// The time exhibit, the seventh: its left edge.
pub const TIME_X: f32 = 6.0 * W as f32;
/// A pile of wood to burn, a block of rock to blast, and a shelf with a spire on it, the
/// highest ground near, for lightning to strike.
pub const WOODPILE: (u32, u32) = (40, 60);
pub const BLOCK: (u32, u32) = (100, 112);
pub const TIME_SHELF: (u32, u32) = (180, 230);
pub const TIME_SHELF_Y: u32 = 120;
pub const SPIRE: (u32, u32) = (202, 206);
pub const SPIRE_TOP: u32 = 96;

/// The finale, the last room: its left edge, and its number.
pub const FINALE_X: f32 = 13.0 * W as f32;
pub const FINALE: usize = 13;

/// The rewind exhibit, the thirteenth: its left edge, and its number. Time is part of play here,
/// in three beats from left to right. A pit in the floor, which the player falls into and turns
/// time back out of with the rewind key held. A pressure plate and a gate that is shut unless
/// something stands on the plate: the player's echo, made by a rewind over the ticks it stood
/// there, stands on it while the player goes through. And a slow time bubble over a waterfall of
/// sand and a burning pile of wood on two shelves, which the player walks through.
pub const REWIND_X: f32 = 12.0 * W as f32;
pub const REWIND: usize = 12;
/// The pit, and how far down it goes.
pub const REWIND_PIT: (u32, u32) = (44, 74);
pub const REWIND_PIT_BOTTOM: u32 = FLOOR + 22;
/// The plate's middle, and how far from it an actor still presses it.
pub const PLATE: u32 = 126;
pub const PLATE_REACH: f32 = 8.0;
/// The gate, a wall from the top of the room to the floor.
pub const GATE: (u32, u32) = (190, 194);
const GATE_PIXEL: [u8; 4] = [0xb0, 0x47, 0x1f, 255];
/// The time bubble: a box from just under the sign to the bottom of the room, with its sides, and
/// how fast time runs in it.
pub const BUBBLE_BOX: (u32, u32) = (204, 300);
pub const BUBBLE_TOP: u32 = 70;
pub const BUBBLE_RATE: f32 = 0.5;
const BUBBLE_ID: u32 = 1;
/// The sand's trough on its shelf and the spout above it, and the wood's tray on its shelf. The
/// sand pours (a grain a tick from each spout, up to `GRAINS`) once the player is past `POUR_FROM`.
pub const TROUGH: (u32, u32) = (222, 262);
pub const SPOUT: (u32, u32) = (237, 78);
/// The same shelf and spout outside the bubble, to see the bubble's sand against.
pub const CONTROL: (u32, u32) = (150, 180);
pub const CONTROL_SPOUT: (u32, u32) = (165, 78);
pub const TRAY: (u32, u32) = (266, 292);
pub const SHELF_Y: u32 = 104;
pub const LIP_HIGH: u32 = 8;
pub const POUR_FROM: u32 = 150;
pub const GRAINS: u32 = 200;
/// The ticks the input history keeps for echoes, and the ticks the game's rewind keeps.
pub const ECHO_HISTORY: usize = 600;
pub const REWIND_TICKS: usize = 360;

/// The buoyancy exhibit, the twelfth: its left edge, and its number. Two pits are cut into the
/// floor and filled flush with it, one of water and one of oil lying on water, and between
/// and beside them the floor goes on. The pits are on the way through, so the player swims
/// them. A crate, a stone and a log are dropped into them when the player first comes in.
pub const BUOY_X: f32 = 11.0 * W as f32;
pub const BUOY: usize = 11;
/// The pit of water, the pit of oil on water, how far down both go, and how thick the oil is.
pub const WATER_PIT: (u32, u32) = (70, 140);
pub const OIL_PIT: (u32, u32) = (180, 250);
pub const PIT_BOTTOM: u32 = FLOOR + 22;
pub const OIL_THICK: u32 = 6;
/// The speed of a stroke of the player's, up, and of a dive, down, in pixels a tick, and the
/// density the player swims with: a little over water's, so that it hangs in the water and
/// sinks only slowly.
pub const SWIM_STROKE: f32 = 1.5;
pub const SWIM_DIVE: f32 = 1.2;
pub const SWIM_DENSITY: f32 = 110.0;
/// The crossing speed, in pixels a tick, under which a splash throws no spray: the least the
/// splash sound is heard at.
pub const SPRAY_LEAST: f32 = 0.25;


/// The tiles-and-smoke exhibit, the eleventh: a Tiled map,
/// `tiles_near.tmj`, of two brick pillars with torches whose flames are animated tiles and a
/// fountain whose water is, and behind it a second map, `tiles_far.tmj`, a line of hills on a
/// layer with a parallax of a quarter. So that the hills can be seen to move, the camera
/// here pans 40 pixels past each side of the room as the player walks across it. A brazier
/// in the middle gives off smoke, the fluid, which a breeze from the left carries over the
/// room, and which parts round the player, who casts a shadow here.
pub const TILES: usize = 10;
pub const TILES_X: f32 = 10.0 * W as f32;
/// How far past each side of the room the camera pans.
pub const TILES_PAN: f32 = 40.0;
/// Where the near map's top-left corner is, and the layer it is drawn on.
pub const NEAR_MAP_AT: Vec2 = Vec2::new(TILES_X + 8.0, (FLOOR - 48) as f32);
pub const TILES_LAYER: u8 = 34;
/// The far map's top, in world pixels; across, it is placed for its parallax (`far_map_at`).
pub const FAR_MAP_TOP: f32 = (FLOOR - 80) as f32;
pub const FAR_PARALLAX: f32 = 0.25;
/// The brazier that smokes, from the exhibit's left edge.
pub const SMOKE_AT: f32 = 120.0;

/// The day-and-night exhibit, the tenth: under an open sky the day clock
/// runs from late afternoon, so a low sun throws the shadows of three standing stones a
/// long way, sets, and the moon comes up. As the light goes two street lamps come on, spot
/// lights shining down on the road, and a searchlight on a tower sweeps the night sky. The
/// sun and the moon are the day clock's directional lights; the stones, the lamps and the
/// tower are sprites that cast shadows.
pub const DAY: usize = 9;
pub const DAY_X: f32 = 9.0 * W as f32;
/// The time of day the clock starts at when the player comes in (0.75 is sunset), and the
/// ticks a whole day takes.
pub const DAY_START: f32 = 0.70;
pub const DAY_TICKS: u32 = 1800;
/// Where the stones, the lamps and the tower stand, from the exhibit's left edge.
pub const STONES: [f32; 3] = [86.0, 132.0, 178.0];
pub const STREET_LAMPS: [f32; 2] = [110.0, 226.0];
pub const TOWER: f32 = 282.0;
/// The top of the garden wall behind the exhibit.
pub const DAY_WALL_TOP: u32 = 66;

/// The burning exhibit, the ninth: a pen of three slimes, flammable
/// actors, each on its own patch of dry grass with bare rock between, and a pool at the
/// pen's end. A slime that burns runs for the pool; on the way its burning feet set alight
/// the patches it crosses, so the slimes there catch from it; the pool puts each out.
pub const BURN: usize = 8;
pub const BURN_X: f32 = 8.0 * W as f32;
/// The pen's walls, outer edges. Inside, a strip of bare floor where the player can stand
/// and reach the first patch with the torch, which works a little above the feet.
pub const PEN: (u32, u32) = (48, 212);
const PEN_WALL: u32 = 4;
const PEN_WALL_HIGH: u32 = 11;
/// The three patches of dry grass, and the pool, from the exhibit's left edge.
/// The patches are three pixels deep on the floor, like the fire-and-air exhibit's grass.
pub const PATCHES: [(u32, u32); 3] = [(70, 100), (108, 138), (146, 176)];
pub const BURN_POOL: (u32, u32) = (188, 208);
/// Where each slime lives, and how far it wanders either side.
pub const SLIME_HOMES: [f32; 3] = [85.0, 123.0, 161.0];
const SLIME_WANDER: f32 = 10.0;

/// The sprites exhibit, the eighth: five of the sprite effects of items
/// 56a to 56d, each on a plinth with its name over it. A figure outlined in gold; the same
/// figure three times, twice through a palette swap; a stone pillar in front of the player's
/// path, with a guard pacing behind it, so that both show as silhouettes where it hides
/// them; a ghost that wobbles; a crate that turns and grows and shrinks. The floor is
/// plain: everything is sprites.
pub const SPRITES: usize = 7;
pub const SPRITES_X: f32 = 7.0 * W as f32;
/// Where each display stands, from the exhibit's left edge.
pub const OUTLINE_AT: f32 = 62.0;
pub const SWAP_AT: [f32; 3] = [96.0, 112.0, 128.0];
/// The pillar's left and right edges; the guard paces 24 pixels either side of its middle.
pub const PILLAR: (f32, f32) = (174.0, 188.0);
pub const WOBBLE_AT: f32 = 232.0;
pub const TRANSFORM_AT: f32 = 276.0;
/// What each display's sign says, and where it stands.
pub const SPRITE_LABELS: [(&str, f32); 5] = [("OUTLINE", OUTLINE_AT), ("SWAP", 112.0), ("SILHOUETTE", 181.0), ("WOBBLE", WOBBLE_AT), ("TRANSFORM", TRANSFORM_AT)];
/// The figure's tunic and helmet, which the palette swaps change.
const TUNIC: u32 = 0xb0471f;
const HELMET: u32 = 0x9aa7c0;
/// A pond at the foot of a grass hill; the hill climbs a pixel for every two to a flat top,
/// where a wooden fort stands, and comes down the other side to the way out.
pub const FINALE_POND: (u32, u32) = (34, 74);
pub const FINALE_POND_DEEP: u32 = 6;
pub const HILL_FOOT: u32 = 80;
pub const HILL_PEAK: (u32, u32) = (200, 250);
pub const HILL_HIGH: u32 = 60;
pub const HILL_END: u32 = 310;
/// The fort: a front wall to get through, a roof, and a back wall with a doorway at its foot.
pub const FORT_FRONT: (u32, u32) = (206, 210);
pub const FORT_BACK: (u32, u32) = (240, 244);
pub const FORT_TOP: u32 = 62;
/// The beacon, on the hill's top inside the fort: reach it and it is lit.
pub const BEACON: Vec2 = Vec2::new(FINALE_X + 225.0, (FLOOR - HILL_HIGH) as f32);

/// The height of the finale's hill above the floor at x, from the room's left edge.
pub fn hill(x: u32) -> u32 {
    match x {
        _ if x < HILL_FOOT => 0,
        _ if x < HILL_PEAK.0 => (x - HILL_FOOT) / 2,
        _ if x < HILL_PEAK.1 => HILL_HIGH,
        _ if x < HILL_END => HILL_HIGH - (x - HILL_PEAK.1),
        _ => 0,
    }
}

/// The finale's pixel at (x, y), x from its left edge.
/// Where the far map's top-left corner goes so that its hills start just left of the view
/// when the camera is at the left end of its pan: a layer with parallax `p` is drawn at its
/// origin less `p` times the internal image's origin (SPEC 8.8), and the view starts `guard`
/// pixels into the internal image.
pub fn far_map_at(guard: f32) -> Vec2 {
    let origin = TILES_X - TILES_PAN - guard;
    Vec2::new((FAR_PARALLAX * origin + guard - 24.0).round(), FAR_MAP_TOP)
}

/// The burning exhibit's pixel at (x, y), x from its left edge: the pen's walls and floor,
/// its patches of grass, and the pool.
fn burning_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    // The pool, sunk into the floor and full to its brim.
    if inside(BURN_POOL, x) && (FLOOR..FLOOR + 4).contains(&y) {
        return Some(([0x3a, 0x86, 0xd6, 255], Material::Water));
    }
    let wall = inside((PEN.0, PEN.0 + PEN_WALL), x) || inside((PEN.1 - PEN_WALL, PEN.1), x);
    if wall && (FLOOR - PEN_WALL_HIGH..FLOOR).contains(&y) {
        return Some((ROCK, Material::Rock));
    }
    if (FLOOR - 3..FLOOR).contains(&y) && PATCHES.iter().any(|&p| inside(p, x)) {
        return Some(([0x58, 0xa8, 0x4a, 255], Material::Grass));
    }
    None
}

fn finale_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    let top = FLOOR - hill(x);
    // The pond, sunk in the floor.
    if inside(FINALE_POND, x) && (FLOOR..FLOOR + FINALE_POND_DEEP).contains(&y) {
        return Some(([0x3a, 0x86, 0xd6, 255], Material::Water));
    }
    // The hill: grass over earth-coloured bedrock. Not dirt: the storm's rain would soak
    // dirt to mud, and mud slumps, and the hill with it. Not rock: the storm's strikes, which
    // land on the hilltop again and again, heat rock until it melts, and it runs down the hill
    // as lava.
    if hill(x) > 0 && (top..FLOOR).contains(&y) {
        return Some(if y < top + 2 { ([0x58, 0xa8, 0x4a, 255], Material::Grass) } else { ([0x6a, 0x4e, 0x2c, 255], Material::Bedrock) });
    }
    // The fort, all wood: the front wall, the roof, and the back wall with a doorway.
    let wood = Some(([0x8f, 0x6a, 0x4e, 255], Material::Wood));
    let ground = FLOOR - HILL_HIGH;
    if inside(FORT_FRONT, x) && (FORT_TOP..ground).contains(&y) {
        return wood;
    }
    if inside((FORT_FRONT.0, FORT_BACK.1), x) && (FORT_TOP..FORT_TOP + 4).contains(&y) {
        return wood;
    }
    if inside(FORT_BACK, x) && (FORT_TOP + 4..ground - 12).contains(&y) {
        return wood;
    }
    None
}

/// The scripted actors at the time exhibit's far end: hoppers whose behaviour is a Lua file,
/// loaded with `load_file`, so that saving it changes them while the game runs (in a
/// development build, where scripts reload by themselves). Where each starts, and the file.
pub const HOPPERS: [u32; 3] = [252, 274, 296];
pub const HOPPER_SCRIPT: &str = "assets/scripts/showcase_hopper.luau";

/// The time exhibit's pixel at (x, y), x from its left edge.
fn time_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    if inside(WOODPILE, x) && (FLOOR - 12..FLOOR).contains(&y) {
        return Some(([0x8f, 0x6a, 0x4e, 255], Material::Wood));
    }
    if (inside(BLOCK, x) && (FLOOR - 12..FLOOR).contains(&y)) || (inside(TIME_SHELF, x) && (TIME_SHELF_Y..TIME_SHELF_Y + 4).contains(&y)) || (inside(SPIRE, x) && (SPIRE_TOP..TIME_SHELF_Y).contains(&y)) {
        return Some((ROCK, Material::Rock));
    }
    None
}

/// Paints a box of the heat-and-change exhibit with a material, pixel by pixel.
fn fill(t: &mut Terrain, b: ((u32, u32), (u32, u32)), m: Material, rgb: [u8; 3]) {
    for y in b.1.0..b.1.1 {
        for x in b.0.0..b.0.1 {
            t.paint_material(Vec2::new(HEAT_X + x as f32 + 0.5, y as f32 + 0.5), 0.5, [rgb[0], rgb[1], rgb[2], 255], m);
        }
    }
}

/// Soaks the wet grass, which the material table cannot say: moisture is a field.
fn soak_wet_grass(t: &mut Terrain) {
    for x in WET_GRASS.0..WET_GRASS.1 {
        for y in FLOOR - 3..FLOOR {
            t.fields.set(voidlith::world::fields::Field::Moisture, (FIRE_X as u32 + x) as i32, y as i32, 150);
        }
    }
}

/// The feel exhibit's statue, training dummy and brazier, on the floor, left to right past
/// its sign.
pub const STATUE: Vec2 = Vec2::new(W as f32 + 190.0, FLOOR as f32);
pub const DUMMY: Vec2 = Vec2::new(W as f32 + 244.0, FLOOR as f32);
pub const BRAZIER: Vec2 = Vec2::new(W as f32 + 292.0, FLOOR as f32);
/// How close the player must stand to hit the dummy or the statue.
pub const REACH: f32 = 20.0;
/// Particle kinds: the statue's pieces, the dust it gathers out of, the brazier's fire.
const K_SHARD: u8 = 3;
const K_DUST: u8 = 4;
const K_FIRE: u8 = 5;
/// The light exhibit's ember sparks in a wind, which carries them.
const K_EMBER: u8 = 9;
/// The statue lies in pieces this long, and takes this long to put itself together.
pub const BROKEN_TICKS: u64 = 100;
pub const MEND_TICKS: u64 = 60;
/// A dash lasts this many ticks, at this speed.
const DASH_TICKS: u32 = 10;
const DASH_SPEED: f32 = 5.0;

/// The statue in the feel exhibit.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Statue {
    Whole,
    Broken,
    Mending,
}

/// Where the light exhibit's lamps hang.
pub const LAMPS: [Vec2; 2] = [Vec2::new(198.0, 104.0), Vec2::new(286.0, 98.0)];

fn colour(m: Material) -> [u8; 4] {
    let [r, g, b] = match m {
        Material::Water => [40, 110, 220],
        Material::Oil => [70, 52, 28],
        Material::Acid => [140, 230, 60],
        Material::Bedrock => [40, 36, 34],
        _ => [92, 86, 80],
    };
    [r, g, b, 255]
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Phase {
    Title,
    Play,
    End,
}

/// What happens when the running transition has covered the picture: play begins, or the
/// end screen shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    Begin,
    End,
}

/// Ticks each half of the dither wipe from the title into the first exhibit takes.
pub const BEGIN_TICKS: u32 = 12;
/// Ticks each half of the circle that closes on the player at the way out takes.
pub const END_TICKS: u32 = 20;
/// Ticks the pause screen takes to dim the picture.
pub const PAUSE_DIM_TICKS: u32 = 10;
/// The widest a sign's text may be before it wraps.
const SIGN_TEXT: f32 = 268.0;

/// What each action is bound to, keyboard and gamepad alike.
pub fn bind(input: &mut Input) {
    input.bind_axis("move", Key::A, Key::D);
    input.bind_axis("move", Key::Left, Key::Right);
    input.bind_pad_axis("move", PadAxis::LeftX);
    input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
    input.bind("jump", [Key::Space, Key::W, Key::Up]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J]);
    input.bind("dig", [PadButton::West]);
    input.bind("dig", [MouseButton::Right]);
    input.bind("use", [Key::K]);
    input.bind("use", [PadButton::East]);
    input.bind("use", [MouseButton::Left]);
    input.bind("next tool", [Key::Q]);
    input.bind("next tool", [PadButton::R1]);
    input.bind("previous tool", [Key::E]);
    input.bind("previous tool", [PadButton::L1]);
    input.bind("start", [Key::Space, Key::Enter]);
    input.bind("pause", [Key::P]);
    input.bind("pause", [PadButton::Start]);
    // South first, so that the title asks for A on an Xbox pad.
    input.bind("start", [PadButton::South, PadButton::Start]);
    // The light exhibit's switches, and the tools to look inside a frame.
    input.bind("gi", [Key::G]);
    input.bind("gi", [PadButton::North]);
    input.bind("ramps", [Key::R]);
    input.bind("ramps", [PadButton::DPadUp]);
    input.bind("held dither", [Key::H]);
    input.bind("held dither", [PadButton::DPadDown]);
    input.bind("buffers", [Key::B]);
    input.bind("buffers", [PadButton::Select]);
    input.bind("stats", [Key::F1]);
    input.bind("stats", [PadButton::L2]);
    // The feel exhibit: a dash, and time slowed.
    input.bind("dash", [Key::Shift]);
    input.bind("dash", [PadButton::R2]);
    input.bind("slow motion", [Key::T]);
    input.bind("slow motion", [PadButton::RightStick]);
    // The weather exhibit: the next weather, night, and lightning where the player aims. On
    // a pad they share the light exhibit's buttons, which do nothing outside it.
    input.bind("weather", [Key::V]);
    input.bind("weather", [PadButton::North]);
    input.bind("night", [Key::N]);
    input.bind("night", [PadButton::DPadUp]);
    input.bind("strike", [Key::L]);
    input.bind("strike", [PadButton::DPadDown]);
    // The buoyancy exhibit: dive, and drop the crate, the stone and the log in again. On a pad
    // they share buttons that do nothing outside the exhibits they belong to.
    input.bind("dive", [Key::S, Key::Down]);
    input.bind("dive", [PadButton::DPadDown]);
    input.bind("drop", [Key::F]);
    input.bind("drop", [PadButton::North]);
    // The rewind exhibit: hold to turn time back.
    input.bind("rewind", [Key::Z]);
    input.bind("rewind", [PadButton::LeftStick]);
}

/// The buoyancy exhibit's pixel at (x, y), x from its left edge: water in the first pit, and in
/// the second the oil that lies on the water under it. `None` leaves the pixel to the plain
/// world.
fn buoyancy_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    if !(inside(WATER_PIT, x) || inside(OIL_PIT, x)) || !(FLOOR..PIT_BOTTOM).contains(&y) {
        return None;
    }
    if inside(OIL_PIT, x) && y < FLOOR + OIL_THICK {
        return Some((colour(Material::Oil), Material::Oil));
    }
    Some((colour(Material::Water), Material::Water))
}

/// Whether the pixel at (x, y), x from the rewind exhibit's left edge, is empty pit.
fn rewind_pit(x: u32, y: u32) -> bool {
    (REWIND_PIT.0..REWIND_PIT.1).contains(&x) && (FLOOR..REWIND_PIT_BOTTOM).contains(&y)
}

/// The rewind exhibit's pixel at (x, y), x from its left edge: the gate, shut, the shelves
/// of the sand and of the wood, each with a lip at its ends, and the wood in its tray.
fn rewind_exhibit(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    let inside = |r: (u32, u32), v: u32| (r.0..r.1).contains(&v);
    const ROCK: [u8; 4] = [0x6d, 0x7a, 0x99, 255];
    let shelf = (SHELF_Y..SHELF_Y + 3).contains(&y) && (inside(TROUGH, x) || inside(CONTROL, x) || inside(TRAY, x));
    let lips = (SHELF_Y - LIP_HIGH..SHELF_Y).contains(&y) && [TROUGH, CONTROL, TRAY].iter().any(|r| x < r.0 + 2 && x >= r.0 || x >= r.1 - 2 && x < r.1);
    let spout = (SPOUT.1 - 8..SPOUT.1).contains(&y) && [SPOUT, CONTROL_SPOUT].iter().any(|s| inside((s.0 - 4, s.0 + 5), x));
    if shelf || lips || spout {
        return Some((ROCK, Material::Rock));
    }
    if inside(GATE, x) && y < FLOOR {
        return Some((GATE_PIXEL, Material::Rock));
    }
    if inside((TRAY.0 + 2, TRAY.1 - 2), x) && (SHELF_Y - 6..SHELF_Y).contains(&y) {
        return Some(([0x8f, 0x6a, 0x4e, 255], Material::Wood));
    }
    None
}

/// The world: a floor along the bottom, a wall at each end, and between every two exhibits
/// a wall with a door at the bottom.
pub fn world(x: u32, y: u32) -> Option<([u8; 4], Material)> {
    if x < W
        && let Some(pixel) = light_exhibit(x, y)
    {
        return Some(pixel);
    }
    if (2 * W..3 * W).contains(&x)
        && let Some(pixel) = fire_exhibit(x - 2 * W, y)
    {
        return Some(pixel);
    }
    if (3 * W..4 * W).contains(&x)
        && let Some(pixel) = heat_exhibit(x - 3 * W, y)
    {
        return Some(pixel);
    }
    if (4 * W..5 * W).contains(&x)
        && let Some(pixel) = current_exhibit(x - 4 * W, y)
    {
        return Some(pixel);
    }
    if (5 * W..6 * W).contains(&x)
        && let Some(pixel) = weather_exhibit(x - 5 * W, y)
    {
        return Some(pixel);
    }
    if (6 * W..7 * W).contains(&x)
        && let Some(pixel) = time_exhibit(x - 6 * W, y)
    {
        return Some(pixel);
    }
    if (8 * W..9 * W).contains(&x)
        && let Some(pixel) = burning_exhibit(x - 8 * W, y)
    {
        return Some(pixel);
    }
    if (BUOY as u32 * W..(BUOY as u32 + 1) * W).contains(&x)
        && let Some(pixel) = buoyancy_exhibit(x - BUOY as u32 * W, y)
    {
        return Some(pixel);
    }
    if (REWIND as u32 * W..(REWIND as u32 + 1) * W).contains(&x) {
        if rewind_pit(x - REWIND as u32 * W, y) {
            return None;
        }
        if let Some(pixel) = rewind_exhibit(x - REWIND as u32 * W, y) {
            return Some(pixel);
        }
    }
    if (FINALE as u32 * W..(FINALE as u32 + 1) * W).contains(&x)
        && let Some(pixel) = finale_exhibit(x - FINALE as u32 * W, y)
    {
        return Some(pixel);
    }
    if y >= H - 6 {
        return Some((colour(Material::Bedrock), Material::Bedrock));
    }
    if y >= FLOOR {
        return Some((colour(Material::Rock), Material::Rock));
    }
    let width = W * EXHIBITS.len() as u32;
    let edge = x < WALL || x >= width - WALL;
    // The day-and-night exhibit has no walls at its sides, only its doors' frames, so that a
    // low sun shines straight in.
    let low = |k: u32| k == DAY as u32 || k == DAY as u32 + 1;
    let between = (1..EXHIBITS.len() as u32).any(|k| (k * W - WALL / 2..k * W + WALL / 2).contains(&x) && !low(k)) && y < FLOOR - DOOR_HIGH;
    (edge || between).then_some((colour(Material::Rock), Material::Rock))
}

#[derive(Clone)]
pub struct Showcase {
    pub phase: Phase,
    pub player: Option<ActorId>,
    pub tool: usize,
    /// The exhibit play starts in (`--room`).
    start_room: usize,
    /// The exhibit the player is in.
    pub room: usize,
    /// The furthest exhibit reached.
    pub reached: usize,
    /// Shows the exhibit the player is in, and cuts to the next one through its door.
    pub cam: Camera,
    pub tick: u64,
    pub ended_at: Option<u64>,
    /// What the running transition leads to, and the tick it began.
    pub pending: Option<(Pending, u64)>,
    /// The tick the pause screen opened, while it is open, and how often it has been.
    pub paused_at: Option<u64>,
    pub pauses: u32,
    pub switches: Switches,
    look: LookSet,
    /// The feel exhibit: how often the dummy was hit and when last, dashes made and the
    /// ticks left of one, whether time is slowed, and the statue.
    pub dummy_hits: u32,
    pub hit_at: Option<u64>,
    pub dashes: u32,
    pub dash_left: u32,
    pub slow: bool,
    pub statue: Statue,
    /// The dummy's straw burns: an actor with no sprite of its own holds its fire, which the
    /// torch tool lights and water puts out. Its burn state, copied each tick
    /// for drawing, and how often it was set alight and put out by water.
    pub dummy_actor: Option<ActorId>,
    pub dummy_burn: Burn,
    pub dummy_lit: u32,
    pub dummy_doused: u32,
    pub statue_since: u64,
    pub shattered: u32,
    pub mended: u32,
    /// The tick the fire-and-air exhibit's own fires were lit, when the player first came in.
    pub fires_lit_at: Option<u64>,
    /// Which tools have been used, a bit for each, by their place in `TOOLS`.
    pub tools_used: u8,
    /// The tick the heat-and-change exhibit's scenes were set going, when the player first came in.
    pub heat_set_at: Option<u64>,
    /// The current-and-growth exhibit.
    pub current: CurrentRoom,
    pub burning: BurningRoom,
    pub buoyancy: BuoyancyRoom,
    pub rewind: RewindRoom,
    /// How high the day clock's sun is, from 1 at noon to -1 at midnight; 1 with no clock.
    pub sun_up: f32,
    /// The tiles-and-smoke exhibit's two maps, by their place in the renderer's tile maps.
    pub near_map: Option<usize>,
    pub far_map: Option<usize>,
    /// The weather exhibit.
    pub weather: WeatherRoom,
    /// What is playing: the music's exhibit, and the sound exhibit's waterfall and last drip.
    pub sound: SoundRoom,
    /// When the player last called lightning down in the time exhibit.
    pub time_struck_at: Option<u64>,
    /// The hoppers, scripted actors, spawned when the player first comes into the time
    /// exhibit, and where each was at the end of the last update and which way it faced.
    pub hoppers: [Option<ActorId>; 3],
    hopper_at: [Option<(Vec2, bool)>; 3],
    facing: f32,
    /// Where the player was drawn from at the end of the last update.
    drawn_at: Vec2,
    /// Where the slime and the buoy were at the end of the last update.
    slime_at: Option<Vec2>,
    buoy_at: Option<Vec2>,
    /// What the buoy floats in, and how much of it is under.
    buoy_in: (Option<Material>, f32),
    body: Sprite,
    /// Each exhibit's sign board, as wide as its longest line, and how far down its second
    /// and third lines start.
    signs: Vec<Sprite>,
    sign_lines: Vec<[f32; 2]>,
    /// The title font, cut from `title_font.png`, and the font of the signs
    /// and the screens' smaller lines, the BMFont `assets/fonts/small.fnt`.
    title_font: FontId,
    sign_font: FontId,
    /// Dark boards behind the title's and the end's text, so it reads over the exhibit.
    title_panel: Sprite,
    end_panel: Sprite,
    door: Sprite,
    lamp: Sprite,
    dummy: Sprite,
    statue_sprite: Sprite,
    brazier: Sprite,
    haze: Sprite,
    slime_sprite: Sprite,
    buoy_sprite: Sprite,
    /// The buoyancy exhibit's stone and log, and the splash sound the engine makes, set while
    /// the player is there.
    stone_sprite: Sprite,
    log_sprite: Sprite,
    plate_sprite: Sprite,
    splash_sound: Option<Sound>,
    /// The sound of each kind of material event, for the elements' rooms (`element_sounds`).
    kind_sounds: Vec<(MaterialEvent, Sound)>,
    hopper_sprite: Sprite,
    flame: Sprite,
    /// The banner, from its file; `None` if it could not be loaded.
    pub banner: Option<Sprite>,
    /// The light exhibit's tile map, by its place in the renderer's tile maps.
    pub glow_map: Option<usize>,
    lantern: Sprite,
    /// The sprites exhibit: the figure, its two palette swaps, the plinth, the pillar, the
    /// guard, the ghost and the crate.
    figure: Sprite,
    swaps: [SwapSet; 2],
    plinth: Sprite,
    pillar: Sprite,
    ghost: Sprite,
    crate_sprite: Sprite,
    /// The day-and-night exhibit: a standing stone, a street lamp and the searchlight's tower.
    stone: Sprite,
    lamp_post: Sprite,
    tower: Sprite,
    tuft: Sprite,
    /// The music of each exhibit, the waterfall and a drip, all made in code.
    music: Vec<Sound>,
    waterfall: Sound,
    drip: Sound,
}

/// The burning exhibit's state: its slimes, where each was at the end of the last update
/// and how it burned, and how often one caught and was put out, and when first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BurningRoom {
    pub slimes: [Option<ActorId>; 3],
    pub seen: [Option<(Vec2, Burn)>; 3],
    pub set_at: Option<u64>,
    pub lit: u32,
    pub put_out: u32,
    pub first_lit_at: Option<u64>,
    pub spread_at: Option<u64>,
    pub first_out_at: Option<u64>,
}

/// What the showcase has playing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoundRoom {
    /// The exhibit whose music is playing.
    pub music_room: Option<usize>,
    pub waterfall: Option<VoiceId>,
    pub drip: Option<VoiceId>,
    pub drips: u32,
}

/// The weather exhibit's state: whether it has turned the weather on, which state it forced
/// last (by its place in `WeatherState::ALL`), whether it is night, and when the player last
/// called down lightning.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WeatherRoom {
    pub on: bool,
    /// The room it was turned on for: the weather exhibit or the finale.
    pub room: usize,
    pub state: usize,
    pub night: bool,
    pub struck_at: Option<u64>,
    /// When the player lit the finale's beacon.
    pub beacon_lit_at: Option<u64>,
    /// When thunder last arrived.
    pub thunder_at: Option<u64>,
}

/// The current-and-growth exhibit's state: when it was set going, its slime, the zaps, what
/// the slime was told when shocked, and when the lightning struck.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CurrentRoom {
    pub set_at: Option<u64>,
    pub slime: Option<ActorId>,
    pub zaps: u32,
    pub zapped_at: Option<u64>,
    /// How often the slime was told it was shocked, how hard the last time, and when.
    pub shocks: u32,
    pub shock: u8,
    pub shocked_at: Option<u64>,
    pub struck_at: Option<u64>,
    /// When the fire on the bed's grass went out, from which tick its burnt ground is damp.
    pub burnt_at: Option<u64>,
    /// The buoy that floats in the second pool.
    pub buoy: Option<ActorId>,
    /// When oil was first poured on the second pool, when the room lit it, and when it threw
    /// water on it.
    pub oil_at: Option<u64>,
    pub oil_lit_at: Option<u64>,
    pub doused_at: Option<u64>,
    /// When the trail of powder was lit, when the player first blasted here, and when first
    /// poured acid here.
    pub powder_at: Option<u64>,
    pub blasted_at: Option<u64>,
    pub acid_at: Option<u64>,
}

/// The buoyancy exhibit's state: the crate, the stone and the log, where each was at the end of
/// the last update and what the liquid round it made of it, how often the engine reported a
/// splash worth spraying, and what the player's last strokes and jumps in the water did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BuoyancyRoom {
    /// The crate, the stone and the log, by `PROPS`.
    pub props: [Option<ActorId>; 3],
    pub set_at: Option<u64>,
    /// The tick the props were last dropped, by the key or on first entry.
    pub dropped_at: Option<u64>,
    /// Each prop's feet, the share of its box under liquid, and the density that liquid
    /// pushes it up with.
    pub seen: [Option<(Vec2, f32, f32)>; 3],
    /// The splashes reported for something entering liquid fast enough to be heard, the tick
    /// of the last and how fast it crossed; and when the stone came to rest on the bottom after
    /// it was dropped.
    pub splashes: u32,
    pub splash_at: Option<u64>,
    pub splash_speed: f32,
    pub stone_rested_at: Option<u64>,
    /// The player's depth and height at the end of the last update.
    pub depth: u8,
    pub height: f32,
    /// A press of the jump key with the head under water, and what speed up it was given; and
    /// a press with the head out, and the tick of the last jump it gave.
    pub pressed_under: Option<(u64, f32)>,
    pub jumped_at: Option<u64>,
}

/// The rewind exhibit's state. All of it is in snapshots, so a rewind puts it back; `rewound`
/// carries over what must survive one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RewindRoom {
    /// The tick the player first came in, and the ticks played (`Time::played`) at the last update.
    pub set_at: Option<u64>,
    pub played: u64,
    /// Held rewinds begun, and echoes made. Carried across a rewind.
    pub rewinds: u32,
    pub echoes: u32,
    /// The tick the player fell into the pit: the first tick it was below the floor.
    pub fell_at: Option<u64>,
    /// The last tick played in which the player stood still on the plate. Carried across a rewind.
    pub stood: Option<u64>,
    /// An echo to make in the next tick: the ticks played from and up to. Made by `rewound`.
    pub pending: Option<(u64, u64)>,
    pub echo: Option<ActorId>,
    pub echo_at: Option<Vec2>,
    /// What stands on the plate, as the last update found it, and whether the gate is open.
    pub by_player: bool,
    pub by_echo: bool,
    pub gate_open: bool,
    pub gate_changed_at: Option<u64>,
    /// The grains of sand poured, the tick the wood was lit, and the ticks the player has spent
    /// where time runs slower than 1, with the rate there now.
    pub poured: u32,
    pub lit_at: Option<u64>,
    pub slowed_ticks: u32,
    pub rate: f32,
}

/// The crate, the stone and the log: half their width, their height and their density, and where
/// each is dropped from, across and above the floor. The stone is dropped from low, so that it
/// comes into the water slowly and the water is seen to hold it back as it sinks.
pub const PROPS: [(&str, f32, f32, f32, f32, f32); 3] = [("CRATE", 5.0, 10.0, 60.0, 91.0, 40.0), ("STONE", 4.0, 8.0, 110.0, 122.0, 1.0), ("LOG", 12.0, 6.0, 90.0, 215.0, 44.0)];

/// The vertical speed a swimmer's keys give a body `height` high that is `depth` pixels in
/// liquid: a dive goes down; with the head under (`depth` at or over `height`) the stroke key
/// swims up and no jump is allowed; once the head is out, a fresh press jumps. `None` leaves
/// the speed alone.
pub fn swim(depth: u8, height: f32, stroke_held: bool, jump_pressed: bool, dive_held: bool, jump_speed: f32) -> Option<f32> {
    let head_under = depth as f32 >= height;
    match (depth, head_under) {
        (0, _) => None,
        _ if dive_held => Some(SWIM_DIVE),
        (_, true) if stroke_held => Some(-SWIM_STROKE),
        (_, false) if jump_pressed => Some(-jump_speed),
        _ => None,
    }
}

/// What the game sets of the engine's settings for the exhibit the player is in. It is compared
/// with the last one set field by field, and only a field that changed is assigned.
#[derive(Copy, Clone, PartialEq)]
struct Look {
    wind: Option<Vec2>,
    ambient: Color,
    ambient_bottom: Option<Color>,
    gi: Gi,
    ramp_lighting: f32,
    dither_hold: f32,
    sky: (Color, Color),
    smoke: bool,
}

/// The look last assigned. Settings are not in snapshots, so a copy of this made for one is
/// empty: after going back in time the look is assigned again.
#[derive(Default)]
struct LookSet(Option<Look>);

impl Clone for LookSet {
    fn clone(&self) -> Self {
        LookSet(None)
    }
}

/// The file the panel's Save writes and the game loads, in a shipped build too.
const TUNING: &str = "assets/tuning/showcase.json";

/// The settings each exhibit sets for itself (`Showcase::light`): they differ between
/// exhibits, so Save leaves them out rather than record the exhibit it was pressed in.
const LOOK_SETTINGS: &[&str] = &["ambient", "ambient_gradient", "ambient_bottom", "sky_top", "sky_bottom", "gi", "ramp_lighting", "dither_hold", "fluid"];

/// The ticks the time controls keep, ten seconds, and the terrain edits kept for going back
/// through them.
pub const HISTORY: usize = 600;
pub const EDITS: usize = 1 << 20;

/// Where a new game begins: the first exhibit's left end, on the floor.
pub const START: Vec2 = Vec2::new(24.0, FLOOR as f32);

/// The world rectangle of exhibit `room`, as (top-left, bottom-right): one screen each,
/// side by side.
fn exhibit(room: usize) -> (Vec2, Vec2) {
    let min = Vec2::new(room as f32 * W as f32, 0.0);
    (min, min + Vec2::new(W as f32, H as f32))
}

/// Select and Start together open the tuning panel; the game's own use of either button
/// waits while both are held.
fn panel_chord(input: &Input) -> bool {
    input.pad_down(PadButton::Select) && input.pad_down(PadButton::Start)
}

/// The player's tuned numbers (SPEC 18.4), the same in every call: the first call registers
/// each with its default and range.
fn player_speed(ctx: &mut Ctx) -> f32 {
    ctx.tune("player.speed", 1.4, 0.2..=3.0)
}

fn player_jump(ctx: &mut Ctx) -> f32 {
    ctx.tune("player.jump", 3.6, 1.0..=8.0)
}

/// How far the torch tool reaches, and how hot it makes what it touches.
fn torch(ctx: &mut Ctx) -> (f32, u8) {
    (ctx.tune("torch.reach", 4.0, 1.0..=12.0), ctx.tune("torch.heat", 120.0, 0.0..=255.0) as u8)
}

impl Showcase {
    /// One tick of the game: the title, the exhibits and the end.
    fn play(&mut self, ctx: &mut Ctx) {
        self.tick = ctx.time.tick;
        if ctx.input.key_pressed(Key::Escape) {
            ctx.time.quit();
        }
        // The stats overlay, with GPU time per pass, and the buffer inspector work anywhere.
        if ctx.input.pressed("stats") {
            ctx.gfx.settings.show_stats = !ctx.gfx.settings.show_stats;
        }
        if ctx.input.pressed("buffers") && !panel_chord(ctx.input) {
            ctx.gfx.settings.buffer_view = ctx.gfx.settings.buffer_view.next();
        }
        if self.room == 0 {
            let s = &mut self.switches;
            s.gi ^= ctx.input.pressed("gi");
            s.ramps ^= ctx.input.pressed("ramps");
            s.held_dither ^= ctx.input.pressed("held dither");
        }
        self.light(ctx);
        // A transition has covered the picture: the change it hides happens now.
        if ctx.fx.transition_half_way()
            && let Some((then, _)) = self.pending.take()
        {
            match then {
                Pending::Begin => self.begin(ctx),
                Pending::End => self.finish(ctx),
            }
        }
        match self.phase {
            Phase::Title => {
                // The title dissolves into the first exhibit.
                if ctx.input.pressed("start") && self.pending.is_none() && !panel_chord(ctx.input) {
                    ctx.fx.transition(Transition::wipe(BEGIN_TICKS, Wipe::Dither));
                    self.pending = Some((Pending::Begin, self.tick));
                }
                return;
            }
            Phase::End => {
                // A press a second after the end begins again.
                if ctx.input.pressed("start") && self.pending.is_none() && !panel_chord(ctx.input) && self.ended_at.is_some_and(|at| self.tick >= at + 60) {
                    ctx.fx.transition(Transition::wipe(BEGIN_TICKS, Wipe::Dither));
                    self.pending = Some((Pending::Begin, self.tick));
                }
                return;
            }
            Phase::Play => {}
        }
        // The pause screen: the world is held and the sound paused until
        // the key is pressed again. Nothing else here runs meanwhile.
        if ctx.input.pressed("pause") && self.pending.is_none() && !panel_chord(ctx.input) {
            if self.paused_at.take().is_some() {
                ctx.time.pause_world(false);
                ctx.audio.resume_all();
            } else {
                self.paused_at = Some(self.tick);
                self.pauses += 1;
                ctx.time.pause_world(true);
                ctx.audio.pause_all();
            }
        }
        if self.paused_at.is_some() {
            return;
        }
        let (speed, jump_speed) = (player_speed(ctx), player_jump(ctx));
        let input = &*ctx.input;
        let (run, jump, dig, use_down, use_pressed) = (input.value("move"), input.pressed("jump"), input.pressed("dig"), input.down("use"), input.pressed("use"));
        let (dash, slow) = (input.pressed("dash"), input.pressed("slow motion"));
        let (stroke_held, dive_held) = (input.down("jump"), input.down("dive"));
        let weather_keys = (input.pressed("weather"), input.pressed("night"), input.pressed("strike"));
        let step = input.pressed("next tool") as i32 - input.pressed("previous tool") as i32;
        self.tool = (self.tool as i32 + step).rem_euclid(TOOLS.len() as i32) as usize;
        let Some(player) = self.player.and_then(|id| ctx.actors.get_mut(id)) else { return };
        player.vel.x += (run * speed - player.vel.x) * 0.3;
        // Only the buoyancy exhibit lets the player feel liquid: everywhere else it walks through
        // it as before. There it swims, by `swim`, and a jump from the bottom of a pit is a stroke.
        let swimming = self.room == BUOY;
        player.ignores_liquid = !swimming;
        let head_under = swimming && player.contact.depth as f32 >= player.height;
        if swimming {
            player.density = SWIM_DENSITY;
            let b = &mut self.buoyancy;
            (b.depth, b.height) = (player.contact.depth, player.height);
            if let Some(vy) = swim(player.contact.depth, player.height, stroke_held, jump, dive_held, jump_speed) {
                player.vel.y = vy;
                if jump && head_under {
                    b.pressed_under.get_or_insert((self.tick, -vy));
                } else if jump && vy < -SWIM_STROKE {
                    b.jumped_at = Some(self.tick);
                }
            }
        }
        if jump && player.on_ground && !head_under && !(swimming && player.contact.depth > 0) {
            player.vel.y = -jump_speed;
        }
        if run != 0.0 {
            self.facing = run.signum();
            player.flip = run < 0.0;
        }
        // A dash: a burst of speed the way the player faces, leaving a trail.
        if dash && self.dash_left == 0 {
            (self.dash_left, self.dashes) = (DASH_TICKS, self.dashes + 1);
        }
        if self.dash_left > 0 {
            player.vel.x = self.facing * DASH_SPEED;
            self.dash_left -= 1;
        }
        let x = player.pos.x;
        self.drawn_at = player.pos;
        self.slime_at = self.current.slime.and_then(|id| ctx.actors.get(id)).map(|a| a.pos);
        let buoy = self.current.buoy.and_then(|id| ctx.actors.get(id));
        self.buoy_at = buoy.map(|a| a.pos);
        self.buoy_in = buoy.map_or((None, 0.0), |a| (a.contact.liquid_material, a.contact.liquid));
        // Slow motion, in the feel exhibit only: the time scale drops to 0.3.
        let slowed = if self.room == 1 { self.slow ^ slow } else { false };
        if slowed != self.slow {
            self.slow = slowed;
            ctx.time.set_scale(if slowed { 0.3 } else { 1.0 });
        }
        let struck = self.room == 1 && self.feel(ctx, x, dig);
        if self.room == 2 {
            self.fire_and_air(ctx);
        }
        if self.room == 3 {
            self.heat_and_change(ctx);
        }
        if self.room == 4 {
            self.current_and_growth(ctx);
        }
        self.element_sounds(ctx);
        self.buoyancy_room(ctx);
        self.rewind_room(ctx);
        let aim = self.aim(ctx);
        self.weather_room(ctx, weather_keys, aim);
        // In the time exhibit, the hoppers, the first time the player comes in.
        #[cfg(feature = "lua")]
        if self.room == BURN {
            self.burning_room(ctx);
        }
        if self.room == TILES {
            self.smoke_room(ctx);
        }
        if self.room == 6 && self.hoppers[0].is_none() {
            for (k, x) in HOPPERS.into_iter().enumerate() {
                self.hoppers[k] = ctx.spawn_scripted("hopper", Actor { half_width: 2.0, height: 4.0, ignores_liquid: true, ..Actor::at(Vec2::new(TIME_X + x as f32, FLOOR as f32)) });
            }
        }
        for (k, id) in self.hoppers.into_iter().enumerate() {
            self.hopper_at[k] = id.and_then(|id| ctx.actors.get(id)).map(|a| (a.pos, a.flip));
        }
        // In the time exhibit the strike key calls lightning down too, the weather off.
        if self.room == 6
            && weather_keys.2
            && let Some(at) = aim
        {
            ctx.weather.strike(at);
            self.time_struck_at = Some(self.tick);
        }
        self.sounds(ctx);
        // The light exhibit's ember bed sheds glowing sparks, which light the cave too. A wind,
        // which only the tuning panel gives this exhibit, carries them; in still air they are
        // the kind it does not carry, as before, so that `light_pictures` measures the same.
        if self.room == 0 && self.tick.is_multiple_of(3) {
            let x = 52.0 + ((self.tick * 13) % 44) as f32;
            let kind = if ctx.gfx.settings.wind == Vec2::ZERO { K_FIRE } else { K_EMBER };
            ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(x, FLOOR as f32 - 1.0), vel: Vec2::new(0.0, -0.4), rgb: [240, 140, 50], life: 40.0, kind });
        }
        // When thunder arrives, for the picture of thunder you can see.
        if ctx.weather.events().iter().any(|e| matches!(e, WeatherEvent::Thunder { .. })) {
            self.weather.thunder_at = Some(self.tick);
        }
        if let Some(at) = self.aim(ctx) {
            if dig && !struck {
                Showcase::dig(ctx, at);
            }
            if use_down {
                self.tools_used |= 1 << self.tool;
                if use_pressed && TOOLS[self.tool] == Tool::Zap {
                    (self.current.zaps, self.current.zapped_at) = (self.current.zaps + 1, Some(self.tick));
                }
                if self.room == 4 && TOOLS[self.tool] == Tool::Blast && use_pressed {
                    self.current.blasted_at.get_or_insert(self.tick);
                }
                if self.room == 4 && TOOLS[self.tool] == Tool::Acid {
                    self.current.acid_at.get_or_insert(self.tick);
                }
                Showcase::use_tool(TOOLS[self.tool], ctx, at, use_pressed);
            }
        }
        // Through a door into the next exhibit, and out of the last one to the end.
        self.room = ((x / W as f32).max(0.0) as usize).min(EXHIBITS.len() - 1);
        self.reached = self.reached.max(self.room);
        // Out of the last exhibit: a circle closes on the player, and the end shows behind it.
        if x > (W * EXHIBITS.len() as u32 - WALL) as f32 - 10.0 && self.pending.is_none() {
            ctx.fx.transition(Transition::wipe(END_TICKS, Wipe::Circle(Vec2::new(x, FLOOR as f32 - 8.0))));
            self.pending = Some((Pending::End, self.tick));
        }
    }

    /// The rewind exhibit's tick. The first time the player comes in the time bubble is set. The
    /// rewind key, held, turns time back (`Game::while_rewinding` lets it go on when it is let
    /// go of). A rewind over ticks in which the player stood on the plate leaves an echo of them
    /// (`Game::rewound`, which asks, and here, which makes it), driven by the keys pressed then,
    /// so it stands on the plate while the player goes on. The gate is open while anything
    /// stands on the plate. Sand pours and the wood is lit once the player is past the plate.
    fn rewind_room(&mut self, ctx: &mut Ctx) {
        let speed = player_speed(ctx);
        let jump_speed = player_jump(ctx);
        let r = &mut self.rewind;
        r.played = ctx.time.played();
        if self.room != REWIND {
            return;
        }
        let Some((pos, on_ground, vel)) = self.player.and_then(|id| ctx.actors.get(id)).map(|a| (a.pos, a.on_ground, a.vel)) else { return };
        let xr = pos.x - REWIND_X;
        if r.set_at.is_none() {
            r.set_at = Some(self.tick);
            let (a, b) = (Vec2::new(REWIND_X + BUBBLE_BOX.0 as f32, BUBBLE_TOP as f32), Vec2::new(REWIND_X + BUBBLE_BOX.1 as f32, H as f32));
            ctx.time.bubble(BUBBLE_ID, BubbleShape::rect(a, b), BUBBLE_RATE);
            ctx.time.bubble_visual(BUBBLE_ID, BubbleVisual { palette: None, rim: Some(Color::hex(0x73c8f0)), feather: 4.0 });
        }
        // The held rewind: it goes back three snapshots a tick, and stops where the key is let go.
        if ctx.input.down("rewind") && ctx.time.rewind_range() > 1 {
            ctx.time.set_rewind_speed(3);
            ctx.time.rewinding(true);
            r.rewinds += 1;
        }
        if r.fell_at.is_none() && pos.y > FLOOR as f32 + 4.0 {
            r.fell_at = Some(self.tick);
        }
        // An echo of the ticks that the rewind went back over.
        if let Some((from, to)) = r.pending.take() {
            if let Some(old) = r.echo.take() {
                ctx.actors.despawn(old);
            }
            if let Some(id) = ctx.sim.actors.spawn(Actor { half_width: 3.0, height: 10.0, ignores_liquid: true, vel, ..Actor::at(pos) }) {
                ctx.sim.actors.set_input(id, ctx.input.track(from, to));
                (r.echo, r.echoes) = (Some(id), r.echoes + 1);
            }
        }
        // The echo runs on its recorded keys, as the player runs on the live ones.
        if let Some(id) = r.echo
            && let Some(frame) = ctx.sim.actors.input(id)
        {
            let actors = &mut ctx.sim.actors;
            ctx.input.with_frame(&frame, |input| {
                if let Some(body) = actors.get_mut(id) {
                    let run = input.value("move");
                    body.vel.x += (run * speed - body.vel.x) * 0.3;
                    if input.pressed("jump") && body.on_ground {
                        body.vel.y = -jump_speed;
                    }
                    if run != 0.0 {
                        body.flip = run < 0.0;
                    }
                }
            });
        }
        let plate = Vec2::new(REWIND_X + PLATE as f32, FLOOR as f32);
        let presses = |a: &Actor| a.on_ground && (a.pos.x - plate.x).abs() <= PLATE_REACH && (a.pos.y - plate.y).abs() < 2.0;
        r.echo_at = r.echo.and_then(|id| ctx.actors.get(id)).map(|a| a.pos);
        r.by_echo = r.echo.and_then(|id| ctx.actors.get(id)).is_some_and(presses);
        r.by_player = on_ground && (pos.x - plate.x).abs() <= PLATE_REACH && (pos.y - plate.y).abs() < 2.0;
        if r.by_player && vel.x.abs() < 0.05 {
            r.stood = Some(r.played);
        }
        // The gate is open while something is on the plate, and shuts only with nobody in it.
        let open = r.by_player || r.by_echo;
        let in_gate = (pos.x - (REWIND_X + (GATE.0 + GATE.1) as f32 * 0.5)).abs() < 8.0;
        if open != r.gate_open && (open || !in_gate) {
            r.gate_open = open;
            r.gate_changed_at = Some(self.tick);
            if let Some(t) = ctx.world.terrain.as_mut() {
                for y in 0..FLOOR {
                    for x in GATE.0..GATE.1 {
                        t.remake_pixel(REWIND_X as u32 + x, y, if open { None } else { Some((GATE_PIXEL, Material::Rock)) });
                    }
                }
            }
        }
        // Past the plate the sand pours, and the wood is lit.
        if xr >= POUR_FROM as f32 {
            if r.poured < GRAINS
                && let Some(t) = ctx.world.terrain.as_mut()
            {
                for spout in [SPOUT, CONTROL_SPOUT] {
                    let at = Vec2::new(REWIND_X + spout.0 as f32 - 1.0 + (r.poured % 3) as f32 + 0.5, spout.1 as f32 + 0.5);
                    t.paint_material(at, 0.5, [0xe8, 0xb0, 0x4a, 255], Material::Sand);
                }
                r.poured += 1;
            }
            if r.lit_at.is_none()
                && xr >= BUBBLE_BOX.0 as f32 - 8.0
                && let Some(t) = ctx.world.terrain.as_mut()
            {
                t.ignite_circle(Vec2::new(REWIND_X + (TRAY.0 + TRAY.1) as f32 * 0.5, (SHELF_Y - 3) as f32), 3.0);
                r.lit_at = Some(self.tick);
            }
        }
        r.rate = ctx.time.rate_at(pos);
        if r.rate < 1.0 {
            r.slowed_ticks += 1;
        }
    }

    /// The material sounds (16.3) are on in the three rooms of the elements, fire and air, heat
    /// and change, current and growth, where fire crackles, water runs and acid hisses where
    /// they are, and off in every other room, so that no other exhibit sounds different. The
    /// splash is the buoyancy exhibit's own (`buoyancy_room`).
    fn element_sounds(&mut self, ctx: &mut Ctx) {
        let want = ELEMENT_ROOMS.contains(&self.room);
        if want == ctx.audio.materials.get(MaterialEvent::Burning).is_some() {
            return;
        }
        for (kind, sound) in &self.kind_sounds {
            if want {
                ctx.audio.materials.set(*kind, sound.clone());
            } else {
                ctx.audio.materials.remove(*kind);
            }
        }
    }

    /// The buoyancy exhibit's tick. The crate, the stone and the log are put in when the player
    /// first comes in, and again, from where they began, when the drop key is pressed. What
    /// the liquid makes of each is noted for drawing. Each splash of something moving fast
    /// enough to be heard throws spray the colour of the liquid, and the splash sound is on
    /// only here, so that no other exhibit sounds different.
    fn buoyancy_room(&mut self, ctx: &mut Ctx) {
        let want_sound = self.room == BUOY;
        if want_sound != ctx.audio.materials.splash().is_some() {
            match (&self.splash_sound, want_sound) {
                (Some(sound), true) => ctx.audio.materials.set_splash(sound.clone()),
                _ => ctx.audio.materials.remove_splash(),
            }
        }
        let drop = ctx.input.pressed("drop");
        let b = &mut self.buoyancy;
        let start = |k: usize| Vec2::new(BUOY_X + PROPS[k].4, FLOOR as f32 - PROPS[k].5);
        if self.room == BUOY && b.set_at.is_none() {
            for (k, &(_, half_width, height, density, _, _)) in PROPS.iter().enumerate() {
                b.props[k] = ctx.actors.spawn(Actor { half_width, height, density, ..Actor::at(start(k)) });
            }
            (b.set_at, b.dropped_at) = (Some(self.tick), Some(self.tick));
        } else if drop && self.room == BUOY {
            for (k, id) in b.props.iter().enumerate() {
                if let Some(a) = id.and_then(|id| ctx.actors.get_mut(id)) {
                    (a.pos, a.vel) = (start(k), Vec2::ZERO);
                }
            }
            (b.dropped_at, b.stone_rested_at) = (Some(self.tick), None);
        }
        let sim = &mut *ctx.sim;
        for s in sim.actors.splashes() {
            let speed = s.vel.length();
            if !(BUOY_X..BUOY_X + W as f32).contains(&s.pos.x) || speed < SPRAY_LEAST {
                continue;
            }
            (b.splashes, b.splash_at, b.splash_speed) = (b.splashes + 1, Some(self.tick), speed);
            let rgb = if s.liquid == Material::Oil { [0xc8, 0xa0, 0x60] } else { [0xc8, 0xf0, 0xff] };
            for _ in 0..(6.0 + speed * 5.0).min(28.0) as u32 {
                let vel = Vec2::new(sim.rng.range(-0.9, 0.9) + s.vel.x * 0.3, -sim.rng.range(0.5, 1.1 + speed * 0.45));
                let pos = s.pos + Vec2::new(sim.rng.range(-3.0, 3.0), 0.0);
                ctx.gfx.particles.spawn(Spawn { pos, vel, rgb, life: sim.rng.range(14.0, 26.0), kind: K_SPRAY });
            }
        }
        for (k, id) in b.props.iter().enumerate() {
            let a = id.and_then(|id| ctx.actors.get(id));
            b.seen[k] = a.map(|a| (a.pos, a.contact.liquid, a.contact.displaced_density));
            if k == 1 && a.is_some_and(|a| a.on_ground && a.contact.depth > 0) {
                b.stone_rested_at.get_or_insert(self.tick);
            }
        }
    }

    /// The burning exhibit's tick: the slimes are put in the first time
    /// the player comes in; each wanders on its patch, and one that burns runs for the pool,
    /// hopping. What caught and what was put out is counted from what the engine sensed.
    fn burning_room(&mut self, ctx: &mut Ctx) {
        let b = &mut self.burning;
        if b.set_at.is_none() {
            for (k, home) in SLIME_HOMES.iter().enumerate() {
                let at = Vec2::new(BURN_X + home, (FLOOR - 3) as f32);
                // On its patch, three pixels over the floor.
                b.slimes[k] = ctx.actors.spawn(Actor { half_width: 4.0, height: 6.0, ignores_liquid: true, visible: false, flammability: 1.0, burn_ticks: 900, ..Actor::at(at) });
            }
            b.set_at = Some(self.tick);
        }
        for e in ctx.actors.sensed() {
            if !b.slimes.contains(&Some(e.actor)) {
                continue;
            }
            match e.what {
                Sensed::Ignited => {
                    b.lit += 1;
                    if b.lit == 1 {
                        b.first_lit_at = Some(self.tick);
                    } else if b.spread_at.is_none() {
                        b.spread_at = Some(self.tick);
                    }
                }
                Sensed::Extinguished(PutOut::Liquid(_)) => {
                    b.put_out += 1;
                    b.first_out_at.get_or_insert(self.tick);
                }
                _ => {}
            }
        }
        let pool = BURN_X + (BURN_POOL.0 + BURN_POOL.1) as f32 * 0.5;
        for (k, id) in b.slimes.iter().enumerate() {
            let Some(a) = id.and_then(|id| ctx.actors.get_mut(id)) else { continue };
            let burning = a.burn.burning();
            let wander = BURN_X + SLIME_HOMES[k] + SLIME_WANDER * (self.tick as f32 * 0.02 + k as f32 * 2.1).sin();
            let (target, speed, every) = if burning { (pool, 1.3, 18) } else { (wander, 0.35, 40) };
            a.vel.x = (target - a.pos.x).clamp(-1.0, 1.0) * speed;
            if a.on_ground && (self.tick + k as u64 * 13).is_multiple_of(every) {
                a.vel.y = -1.8;
            }
            b.seen[k] = Some((a.pos, a.burn));
        }
    }

    /// The tiles-and-smoke exhibit's tick: a breeze pushed in down the left
    /// edge of the view, and the brazier's smoke, cold, with a push up.
    fn smoke_room(&mut self, ctx: &mut Ctx) {
        let left = self.cam.center().x - W as f32 * 0.5 - 16.0;
        let gfx = &mut *ctx.gfx;
        for k in 0..6 {
            gfx.fluid_impulse(Vec2::new(left, 10.0 + k as f32 * 30.0), Vec2::new(0.09, 0.0), 30.0);
        }
        // Smoke at the height of the player's body, so that the breeze carries it through
        // where they stand, with only a little lift.
        let top = Vec2::new(TILES_X + SMOKE_AT, (FLOOR - 9) as f32);
        gfx.fluid_emit(top, [1.0, 0.0, 0.0, 0.0], 4.0);
        gfx.fluid_impulse(top, Vec2::new(0.0, -0.06), 4.0);
    }

    /// The day-and-night exhibit: the stones, the lamps and the tower, all
    /// casting shadows; the lamps' spot lights come on as the sun goes down, and the
    /// searchlight sweeps the sky once it is under the horizon.
    fn draw_day_exhibit(&self, f: &mut Frame) {
        let floor = FLOOR as f32;
        let at = |x: f32, y: f32| Vec2::new(DAY_X + x, y);
        for x in STONES {
            f.sprite(self.stone, at(x, floor)).layer(40).casts_shadow();
        }
        for x in STREET_LAMPS {
            // The lamps' thin posts cast no shadow: a spot that starts inside one would be
            // shadowed by it.
            f.sprite(self.lamp_post, at(x, floor)).layer(40);
        }
        f.sprite(self.tower, at(TOWER, floor)).layer(40).casts_shadow();
        let dusk = (1.0 - self.sun_up * 5.0).clamp(0.0, 1.0);
        if dusk > 0.0 {
            for x in STREET_LAMPS {
                f.light(Light::spot(at(x, floor - 30.0), 64.0, Vec2::new(0.0, 1.0), 0.6).color(Color::hex(0xf9b83a)).intensity(2.0 * dusk));
            }
        }
        if self.sun_up < 0.0 {
            let t = (self.tick as f32 + f.alpha()) / 60.0;
            let sweep = std::f32::consts::FRAC_PI_2 + 0.9 * (t * 0.7).sin();
            let dir = Vec2::new(-sweep.cos(), -sweep.sin());
            f.light(Light::spot(at(TOWER, floor - 45.0), 200.0, dir, 0.12).color(Color::hex(0xc8f0ff)).intensity(1.6 * (-self.sun_up * 6.0).min(1.0)));
        }
    }

    /// The burning exhibit's slimes, which flicker toward the fire while they burn and are
    /// charred for a while after.
    fn draw_burning_exhibit(&self, f: &mut Frame) {
        for (pos, burn) in self.burning.seen.iter().flatten() {
            let tint = if burn.burning() {
                Color::WHITE.lerp(Color::linear(1.0, 0.45, 0.2), 0.6 + 0.4 * ((burn.ticks as f32 * 1.7).sin() * 0.5 + 0.5))
            } else {
                Color::WHITE.lerp(Color::linear(0.25, 0.22, 0.2), burn.charred as f32 / 300.0)
            };
            f.sprite(self.slime_sprite, pos.round()).layer(41).tint(tint);
        }
    }

    /// The sprites exhibit's displays. Everything moves with game time
    /// only, so a replay draws the same.
    fn draw_sprites_exhibit(&self, f: &mut Frame) {
        let t = (self.tick as f32 + f.alpha()) / 60.0;
        let floor = FLOOR as f32;
        let at = |x: f32, y: f32| Vec2::new(SPRITES_X + x, y);
        for (name, x) in SPRITE_LABELS {
            f.text_box(self.sign_font, at(x - 30.0, 96.0), 60.0, Align::Center, name).tint(Color::hex(0xe0d0b0)).layer(31).unlit();
        }
        for x in [OUTLINE_AT, SWAP_AT[0], SWAP_AT[1], SWAP_AT[2], WOBBLE_AT, TRANSFORM_AT] {
            f.sprite(self.plinth, at(x, floor)).layer(40);
        }
        let stand = floor - 3.0;
        // An outline in gold, outside the figure.
        f.sprite(self.figure, at(OUTLINE_AT, stand)).layer(41).outline(Color::hex(0xfdf07a));
        // One picture, three figures: as drawn, and through two palette swaps.
        f.sprite(self.figure, at(SWAP_AT[0], stand)).layer(41);
        f.sprite(self.figure, at(SWAP_AT[1], stand)).layer(41).swap(self.swaps[0]);
        f.sprite(self.figure, at(SWAP_AT[2], stand)).layer(41).swap(self.swaps[1]);
        // The pillar, nearer than the player and the guard pacing behind it: where it hides
        // them they show as silhouettes.
        let middle = (PILLAR.0 + PILLAR.1) * 0.5;
        let guard = (middle + 24.0 * (t * 0.9).sin()).round();
        f.sprite(self.figure, at(guard, floor)).layer(45).flip_x((t * 0.9).cos() < 0.0).swap(self.swaps[0]).silhouette(Color::hex(0xf07b23));
        f.sprite(self.pillar, at(middle, floor)).layer(60);
        // A ghost that bobs and wobbles, a wave travelling up it.
        let bob = (2.0 * (t * 1.7).sin()).round();
        f.sprite(self.ghost, at(WOBBLE_AT, stand - 6.0 + bob)).layer(41).wobble(2.0, 0.15, 0.8);
        // A crate that turns and grows and shrinks about its middle.
        let grow = 1.0 + 0.35 * (t * 1.3).sin();
        f.sprite(self.crate_sprite, at(TRANSFORM_AT, stand - 12.0)).layer(41).rotate(t * 1.1).scale(grow, grow);
    }

    /// The end screen, once the circle has closed.
    fn finish(&mut self, ctx: &mut Ctx) {
        self.phase = Phase::End;
        self.ended_at = Some(self.tick);
        if let Some(id) = self.player.take() {
            ctx.actors.despawn(id);
        }
    }


    /// The camera shows the exhibit the player is in: each is one screen, so the view is
    /// held inside it, and it cuts to the next exhibit through the door. At the end it shows
    /// the last one.
    fn aim_camera(&mut self, ctx: &Ctx) {
        let room = if self.phase == Phase::End { EXHIBITS.len() - 1 } else { self.room };
        let (mut min, mut max) = exhibit(room);
        // In the tiles exhibit the camera pans a little past the room, so that its parallax
        // layer is seen to move.
        if room == TILES {
            (min.x, max.x) = (min.x - TILES_PAN, max.x + TILES_PAN);
        }
        let player = self.player.and_then(|id| ctx.actors.get(id)).map(|a| a.pos);
        let target = player.unwrap_or((min + max) * 0.5);
        if self.cam.bounds != Some((min, max)) {
            self.cam.bounds = Some((min, max));
            self.cam.cut(target, None);
        } else if player.is_some() {
            self.cam.follow(target, None);
        } else {
            self.cam.hold();
        }
    }

    fn begin(&mut self, ctx: &mut Ctx) {
        if let Some(id) = self.player.take() {
            ctx.actors.despawn(id);
        }
        if let Some(t) = ctx.world.terrain.as_mut() {
            t.generate_materials(world);
        }
        (self.fires_lit_at, self.tools_used, self.heat_set_at) = (None, 0, None);
        for id in [self.current.slime, self.current.buoy].into_iter().chain(self.burning.slimes).flatten() {
            ctx.actors.despawn(id);
        }
        for id in self.buoyancy.props.into_iter().flatten() {
            ctx.actors.despawn(id);
        }
        self.current = CurrentRoom::default();
        self.burning = BurningRoom::default();
        if let Some(id) = self.rewind.echo {
            ctx.actors.despawn(id);
        }
        ctx.time.pop_bubble(BUBBLE_ID);
        self.buoyancy = BuoyancyRoom::default();
        self.rewind = RewindRoom::default();
        if self.weather.on {
            ctx.weather.off();
            ctx.audio.weather = WeatherSounds::default();
        }
        self.weather = WeatherRoom::default();
        if let Some(id) = self.sound.waterfall {
            ctx.audio.stop(id);
        }
        self.sound = SoundRoom::default();
        self.time_struck_at = None;
        for id in self.hoppers.iter_mut().filter_map(Option::take) {
            ctx.actors.despawn(id);
        }
        let start = start_at(self.start_room);
        self.player = ctx.actors.spawn(Actor { half_width: 3.0, height: 10.0, ignores_liquid: true, ..Actor::at(start) });
        self.drawn_at = start;
        if let Some(id) = self.dummy_actor.take() {
            ctx.actors.despawn(id);
        }
        // Straw burns readily and for a long while, until water puts it out.
        let straw = Actor { half_width: 3.0, height: 16.0, ignores_liquid: true, gravity: 0.0, collides: false, visible: false, flammability: 1.0, burn_ticks: 1800, ..Actor::at(DUMMY) };
        self.dummy_actor = ctx.actors.spawn(straw);
        (self.dummy_burn, self.dummy_lit, self.dummy_doused) = (Burn::default(), 0, 0);
        (self.phase, self.tool, self.room, self.reached, self.ended_at, self.facing) = (Phase::Play, 0, 0, 0, None, 1.0);
        (self.dummy_hits, self.hit_at, self.dashes, self.dash_left, self.slow) = (0, None, 0, 0, false);
        (self.statue, self.statue_since, self.shattered, self.mended) = (Statue::Whole, 0, 0, 0);
        ctx.time.set_scale(1.0);
    }

    /// The fire-and-air exhibit's tick: the first time the player is in it, the wet grass is
    /// soaked and the post under the shelf, the hut's wood and the sealed room's wood are lit.
    /// The crate is for the player. Soaking it only then keeps the terrain's moisture step
    /// asleep, and free, until the player gets here.
    fn fire_and_air(&mut self, ctx: &mut Ctx) {
        if self.fires_lit_at.is_none()
            && let Some(t) = ctx.world.terrain.as_mut()
        {
            soak_wet_grass(t);
            for at in [Vec2::new(120.5, 120.0), Vec2::new(172.0, FLOOR as f32 - 4.0), Vec2::new(226.0, 120.0)] {
                t.ignite_circle(Vec2::new(FIRE_X, 0.0) + at, 3.0);
            }
            self.fires_lit_at = Some(self.tick);
        }
    }

    /// The heat-and-change exhibit's tick. The first time the player is in it, its scenes are
    /// set going: steam under the cold ceiling, lava beside water in the basin, lava under the
    /// beam and in the pocket beside the ice, the pond just above freezing, the sand heated hot enough to fuse, and
    /// the field's right half wet. Then, every tick while the player is here, the pond's lid is
    /// held cold and the bars are held hot at their left ends.
    fn heat_and_change(&mut self, ctx: &mut Ctx) {
        use voidlith::world::fields::Field;
        let Some(t) = ctx.world.terrain.as_mut() else { return };
        let o = HEAT_X as i32;
        if self.heat_set_at.is_none() {
            fill(t, STEAM_BOX, Material::Steam, [0xcd, 0xd6, 0xe3]);
            fill(t, LAVA_POOL, Material::Lava, [0xf0, 0x7b, 0x23]);
            fill(t, WATER_POOL, Material::Water, [0x3a, 0x86, 0xd6]);
            fill(t, ((132, 178), (112, SHELF)), Material::Lava, [0xf0, 0x7b, 0x23]);
            fill(t, BEAM, Material::Wood, [0x8f, 0x6a, 0x4e]);
            fill(t, ((188, 200), (110, SHELF)), Material::Lava, [0xf0, 0x7b, 0x23]);
            fill(t, ICE, Material::Ice, [0xc8, 0xf0, 0xff]);
            fill(t, POND, Material::Water, [0x3a, 0x86, 0xd6]);
            for y in POND.1.0..POND.1.1 {
                for x in POND.0.0..POND.0.1 {
                    t.fields.set(Field::Heat, o + x as i32, y as i32, 6);
                }
            }
            for y in FLOOR - 10..FLOOR {
                for x in SAND.0..SAND.1 {
                    t.fields.set(Field::Heat, o + x as i32, y as i32, 230);
                }
            }
            for y in FLOOR - 3..FLOOR + 1 {
                for x in FIELD_WET..FIELD.1 {
                    t.fields.set(Field::Moisture, o + x as i32, y as i32, 130);
                }
            }
            t.wake_materials();
            self.heat_set_at = Some(self.tick);
        }
        for x in POND.0.0..POND.0.1 {
            for y in 103..107 {
                t.fields.set(Field::Heat, o + x as i32, y, 0);
            }
        }
        for b in [METAL_BAR, ROCK_BAR] {
            for y in b.1.0..b.1.1 {
                for x in b.0.0..b.0.0 + 3 {
                    t.fields.set(Field::Heat, o + x as i32, y as i32, 250);
                }
            }
        }
    }

    /// The current-and-growth exhibit's tick. The plank is kept damp until the player comes up
    /// to it. On first entry the bed's grass is lit, the cup filled and the slime and the buoy
    /// put in the pools. Each tick here the bare dirt, and the burnt ground once its fire is out,
    /// are kept damp, and the slime's shocks noted; oil on the second pool is lit, then doused;
    /// the powder is lit when the player reaches the cup. `STRIKE_AFTER` ticks after the player
    /// came in, lightning is called down on the sand.
    fn current_and_growth(&mut self, ctx: &mut Ctx) {
        use voidlith::world::fields::Field;
        let o = CUR_X as i32;
        let player_x = self.player.and_then(|id| ctx.actors.get(id)).map_or(0.0, |a| a.pos.x);
        let c = &mut self.current;
        // The plank is kept soaked until the player comes up to it, as if it lay in a puddle.
        if player_x < CUR_X + PLANK.0 as f32 - 12.0
            && let Some(t) = ctx.world.terrain.as_mut()
        {
            for y in PLANK_TOP..FLOOR {
                for x in PLANK.0..PLANK.1 {
                    t.fields.set(Field::Moisture, o + x as i32, y as i32, 100);
                }
            }
        }
        if c.set_at.is_none() {
            let Some(t) = ctx.world.terrain.as_mut() else { return };
            t.ignite_circle(Vec2::new(CUR_X + BED.0 as f32 + 2.0, (FLOOR - 6) as f32 + 0.5), 2.0);
            for y in CUP_TOP + 2..FLOOR - 1 {
                for x in CUP.0 + 1..CUP.1 - 1 {
                    t.paint_material(Vec2::new(CUR_X + x as f32 + 0.5, y as f32 + 0.5), 0.5, [0x8c, 0xe6, 0x3c, 255], Material::Acid);
                }
            }
            let at = Vec2::new(CUR_X + (POOL_A.0 + 12) as f32, (WATER_TOP + 4) as f32);
            c.slime = ctx.actors.spawn(Actor { half_width: 4.0, height: 6.0, senses: true, ..Actor::at(at) });
            let at = Vec2::new(CUR_X + (POOL_B.0 + POOL_B.1) as f32 * 0.5, (WATER_TOP + 4) as f32);
            c.buoy = ctx.actors.spawn(Actor { half_width: 3.0, height: 6.0, ..Actor::at(at) });
            c.set_at = Some(self.tick);
        }
        if let Some(t) = ctx.world.terrain.as_mut() {
            // The bare dirt is damp from the start; the burnt ground once its fire is out, as
            // after rain.
            let burning = (FLOOR - 7..FLOOR).flat_map(|y| (BED.0..BED_GRASS).map(move |x| (x, y))).any(|(x, y)| t.material_at(o + x as i32, y as i32) == Some(Material::BurningGrass));
            if c.burnt_at.is_none() && !burning && c.set_at.is_some_and(|at| self.tick > at + 10) {
                c.burnt_at = Some(self.tick);
            }
            let from = if c.burnt_at.is_some() { BED.0 } else { BED_GRASS };
            for y in FLOOR - 6..FLOOR {
                for x in from..BED.1 {
                    if t.material_at(o + x as i32, y as i32) == Some(Material::Dirt) {
                        t.fields.set(Field::Moisture, o + x as i32, y as i32, 80);
                    }
                }
            }
        }
        for e in ctx.actors.sensed() {
            if let Sensed::Shocked(strength) = e.what
                && Some(e.actor) == c.slime
            {
                (c.shocks, c.shock, c.shocked_at) = (c.shocks + 1, strength, Some(self.tick));
            }
        }
        let peak = (HEAP.0 + HEAP.1) / 2;
        if c.struck_at.is_none() && c.set_at.is_some_and(|at| self.tick >= at + STRIKE_AFTER) {
            ctx.weather.strike(Vec2::new(CUR_X + peak as f32 + 0.5, 0.0));
            c.struck_at = Some(self.tick);
        }
        // Oil poured on the second pool floats; a while after, the room lights it, and then
        // throws water on it, which sinks under it.
        if let Some(t) = ctx.world.terrain.as_mut() {
            let mid = o + ((POOL_B.0 + POOL_B.1) / 2) as i32;
            if c.oil_at.is_none() && c.set_at.is_some() {
                let oil = (WATER_TOP - 8..FLOOR).flat_map(|y| (POOL_B.0..POOL_B.1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(o + x as i32, y as i32) == Some(Material::Oil)).count();
                if oil > 100 {
                    c.oil_at = Some(self.tick);
                }
            }
            if let Some(at) = c.oil_at
                && self.tick == at + OIL_LIT_AFTER
                && let Some(top) = (WATER_TOP - 10..FLOOR).find(|&y| t.material_at(mid, y as i32) == Some(Material::Oil))
            {
                t.ignite_circle(Vec2::new(mid as f32 + 0.5, top as f32 + 0.5), 2.5);
                c.oil_lit_at = Some(self.tick);
            }
            if let Some(at) = c.oil_lit_at
                && (at + DOUSED_AFTER..at + DOUSED_AFTER + 20).contains(&self.tick)
            {
                t.paint_material(Vec2::new(mid as f32 + 0.5, (WATER_TOP - 14) as f32), 1.5, [0x3a, 0x86, 0xd6, 255], Material::Water);
                c.doused_at.get_or_insert(self.tick);
            }
            if c.powder_at.is_none() && player_x >= CUR_X + CUP.0 as f32 - 20.0 {
                t.ignite_circle(Vec2::new(CUR_X + TRAIL.0 as f32 + 0.5, (POWDER_SHELF_Y - 1) as f32), 1.5);
                c.powder_at = Some(self.tick);
            }
        }
        // The strike lands on the heap's peak, the highest ground in its reach, and its own
        // heat is too little to melt sand; its current, followed down into the heap the tick
        // after, leaves the streak of glass.
        if c.struck_at.is_some_and(|at| self.tick == at + 1)
            && let Some(t) = ctx.world.terrain.as_mut()
            && let Some(top) = (FLOOR - HEAP_HIGH - 4..FLOOR).find(|&y| t.material_at(o + peak as i32, y as i32).is_some())
        {
            for (i, y) in (top..top + 12).enumerate() {
                t.discharge(Vec2::new(CUR_X + peak as f32 + 0.5 + (i as f32 * 0.7).sin() * 1.5, y as f32 + 0.5), 255);
            }
            t.wake_materials();
        }
    }

    /// The statue as a `Shatter`: its sprite where it stands.
    fn statue_pieces(&self) -> Shatter {
        Shatter::sprite(self.statue_sprite, STATUE).seed(self.shattered)
    }

    /// The feel exhibit's tick: `J` hits the dummy or breaks the statue when the player is
    /// close to one (and digs otherwise, which the caller does), the statue lies in pieces
    /// and then gathers itself again, and the brazier burns. Returns whether `J` was used.
    fn feel(&mut self, ctx: &mut Ctx, x: f32, strike: bool) -> bool {
        let mut used = false;
        if strike && (x - DUMMY.x).abs() < REACH {
            // One call: shockwave, flash, camera shake and hit-stop.
            ctx.impact(Impact::at(DUMMY - Vec2::new(0.0, 10.0)).power(0.8).color(Color::hex(0xf9b83a)));
            (self.dummy_hits, self.hit_at, used) = (self.dummy_hits + 1, Some(self.tick), true);
        } else if strike && (x - STATUE.x).abs() < REACH && self.statue == Statue::Whole {
            let what = self.statue_pieces().kind(K_SHARD).life(BROKEN_TICKS as f32 + 40.0);
            let origin = Vec2::new(x, STATUE.y - 10.0) - ctx.gfx.center_of(&what);
            ctx.gfx.shatter(what.impulse(Impulse::Explode { origin, speed: 2.6 }));
            ctx.fx.shake(1.5, 8);
            (self.statue, self.statue_since, self.shattered, used) = (Statue::Broken, self.tick, self.shattered + 1, true);
        }
        match self.statue {
            Statue::Broken if self.tick >= self.statue_since + BROKEN_TICKS => {
                // The pieces gather out of the air: the same motion as a shatter, backwards.
                let dust = self.statue_pieces().kind(K_DUST).impulse(Impulse::Explode { origin: Vec2::ZERO, speed: 2.4 });
                ctx.gfx.assemble(dust, MEND_TICKS as u32);
                (self.statue, self.statue_since) = (Statue::Mending, self.tick);
            }
            Statue::Mending if self.tick >= self.statue_since + MEND_TICKS => {
                (self.statue, self.mended) = (Statue::Whole, self.mended + 1);
            }
            _ => {}
        }
        // The brazier's fire, rising.
        for _ in 0..2 {
            let vel = Vec2::new(ctx.rng.range(-0.25, 0.25), ctx.rng.range(-1.0, -0.4));
            let rgb = [[0xf0, 0x7b, 0x23], [0xf9, 0xb8, 0x3a], [0xfd, 0xf0, 0x7a]][ctx.rng.below(3) as usize];
            let pos = BRAZIER - Vec2::new(ctx.rng.range(-3.0, 3.0), 7.0);
            ctx.gfx.particles.spawn(Spawn { pos, vel, rgb, life: ctx.sim.rng.range(14.0, 26.0), kind: K_FIRE });
        }
        used
    }

    /// The point the player's tools work at: a step ahead, at chest height.
    pub fn aim(&self, ctx: &Ctx) -> Option<Vec2> {
        let a = ctx.actors.get(self.player?)?;
        Some(a.pos + Vec2::new(self.facing * 12.0, -6.0))
    }

    /// Uses a tool at a point: what the tool key does, as a function for tests.
    pub fn use_tool(tool: Tool, ctx: &mut Ctx, at: Vec2, pressed: bool) {
        let (reach, heat) = torch(ctx);
        let Some(t) = ctx.world.terrain.as_mut() else { return };
        match tool {
            Tool::Torch if pressed => {
                t.ignite_circle(at, reach);
                t.heat_circle(at, reach, heat);
                // And what burns among the actors it touches: the dummy's straw.
                let near = |a: &Actor| {
                    let (min, max) = a.bounds();
                    at.x > min.x - 4.0 && at.x < max.x + 4.0 && at.y > min.y - 4.0 && at.y < max.y + 4.0
                };
                let touched: Vec<ActorId> = ctx.actors.iter().filter(|(_, a)| near(a)).map(|(id, _)| id).collect();
                for id in touched {
                    ctx.actors.ignite(id, 1800);
                }
            }
            Tool::Zap if pressed => {
                t.discharge(at, 255);
            }
            Tool::Blast if pressed => {
                t.explode(at, 10.0, 100, |_| {});
                ctx.fx.shockwave(at, 48.0, 4.0, 18);
                ctx.fx.shake(2.0, 10);
            }
            _ => {
                if let Some(m) = tool.liquid() {
                    t.paint_material(at, 2.0, colour(m), m);
                }
            }
        }
    }

    /// How the exhibit the player is in is lit. The light exhibit is dark but for what
    /// glows and its lamps, with its switches; the empty exhibits are lit evenly. A field of
    /// the look is assigned when it changes (an exhibit begins, a switch or the night turns),
    /// not every tick, so that a number changed in the tuning panel stays until the game
    /// changes that number: a switch changes only what it switches.
    fn light(&mut self, ctx: &mut Ctx) {
        // The far hills are on a parallax layer, which would show elsewhere too: only here.
        if let Some(map) = self.far_map.and_then(|i| ctx.world.tilemaps.get_mut(i)) {
            for l in &mut map.layers {
                l.visible = self.room == TILES;
            }
        }
        // The weather exhibit and the finale have a wind from the weather, the fire-and-air
        // exhibit one that leans its smoke and drives its fire.
        let wind = (self.room != 5 && self.room != FINALE).then(|| Vec2::new(if self.room == 2 { FIRE_WIND } else { 0.0 }, 0.0));
        let (mut ambient, gi, ramp_lighting, dither_hold) = if self.room == 0 {
            (
                Color::linear(0.03, 0.03, 0.05),
                if self.switches.gi { Gi::radiance_cascades() } else { Gi::Off },
                if self.switches.ramps { 1.0 } else { 0.0 },
                if self.switches.held_dither { 0.03 } else { 0.0 },
            )
        } else {
            (Color::linear(0.9, 0.9, 0.9), Gi::Off, 0.0, 0.0)
        };
        // The weather exhibit has a sky by day, and its own night; the weather tints both.
        let weathered = self.room == 5 || self.room == FINALE || self.room == DAY;
        let sky = match (weathered, self.weather.night) {
            (true, false) => (Color::hex(0x5f8fd0), Color::hex(0xa9c6e6)),
            (true, true) => (Color::hex(0x05060c), Color::hex(0x10141f)),
            _ => (Color::hex(0x141822), Color::hex(0x2a3040)),
        };
        if weathered && self.weather.night {
            ambient = Color::linear(0.05, 0.05, 0.08);
        }
        // Under the day clock the sun and the moon do the lighting: the ambient is low, and
        // darker at the foot of the view than at the top (the day clock tints it).
        let mut ambient_bottom = None;
        if self.room == DAY {
            ambient = Color::linear(0.3, 0.3, 0.36);
            ambient_bottom = Some(Color::linear(0.12, 0.12, 0.16));
        }
        // The fluid runs only in the tiles exhibit, where its smoke is, and on the title: the
        // renderer makes it the first time it runs, which takes a frame of 13 to 25 ms, and
        // keeps it, so it is made where a slow frame is not seen.
        let smoke = (self.room == TILES && self.phase == Phase::Play) || self.phase == Phase::Title;
        let look = Look { wind, ambient, ambient_bottom, gi, ramp_lighting, dither_hold, sky, smoke };
        let last = self.look.0.replace(look);
        macro_rules! changed {
            ($field:ident) => {
                last.is_none_or(|l| l.$field != look.$field)
            };
        }
        let s = &mut ctx.gfx.settings;
        if changed!(wind) && let Some(wind) = wind {
            s.wind = wind;
        }
        if changed!(ambient) {
            s.ambient = ambient;
        }
        if changed!(ambient_bottom) {
            s.ambient_bottom = ambient_bottom;
        }
        if changed!(gi) {
            s.gi = gi;
        }
        if changed!(ramp_lighting) {
            s.ramp_lighting = ramp_lighting;
        }
        if changed!(dither_hold) {
            s.dither_hold = dither_hold;
        }
        if changed!(sky) {
            (s.sky_top, s.sky_bottom) = sky;
        }
        if changed!(smoke) && smoke != s.fluid.is_some() {
            s.fluid = smoke.then(|| FluidSettings { look: FluidLook::smoke(), ..Default::default() });
        }
    }

    /// The sounds' tick. Sounds are heard from the player's chest. Each exhibit has its own
    /// music, which fades into the next at a door. In the weather and sound exhibit the
    /// waterfall plays at its place, heard through the hill's rock until the player is out of
    /// the cave, and water drips in the cave, which echoes; leaving the room stops them.
    fn sounds(&mut self, ctx: &mut Ctx) {
        if let Some(at) = self.player.and_then(|id| ctx.actors.get(id)).map(|a| a.pos) {
            ctx.audio.set_listener(at - Vec2::new(0.0, 6.0));
        }
        let s = &mut self.sound;
        if s.music_room != Some(self.room) {
            ctx.audio.play_music(Play::new(&self.music[self.room]).looped(true).volume(0.25), 1.0);
            s.music_room = Some(self.room);
        }
        if self.room == 5 {
            if s.waterfall.is_none() {
                s.waterfall = Some(ctx.audio.play_at(Play::new(&self.waterfall).looped(true).volume(0.8), WATERFALL));
            }
            if self.tick.is_multiple_of(DRIP_EVERY) {
                (s.drip, s.drips) = (Some(ctx.audio.play_at(Play::new(&self.drip).volume(0.7), DRIP)), s.drips + 1);
            }
            for i in 0..8 {
                let x = WATERFALL.x - 4.0 + ((self.tick * 5 + i * 3) % 9) as f32;
                let rgb = if (self.tick + i).is_multiple_of(3) { [230, 240, 255] } else { [90, 150, 220] };
                ctx.gfx.particles.spawn(Spawn { pos: Vec2::new(x, (HILL_TOP + 4) as f32 + (i % 4) as f32 * 3.0), vel: Vec2::new(0.0, 0.8), rgb, life: 30.0, kind: K_DROP });
            }
        } else if let Some(id) = s.waterfall.take() {
            ctx.audio.stop(id);
        }
    }

    /// The weather exhibit's and the finale's tick. When the player comes into either, the
    /// weather is turned on and held, and heard: clear by day in the weather exhibit, a storm
    /// on wet ground in the finale; when they leave, it is turned off. In the finale
    /// the beacon is lit when the player reaches it. The weather key forces the next
    /// state; so that a person need not wait minutes, the ground is made wet at once for rain
    /// and storm and dry for clear and cloud. The night key turns night on and off, and the
    /// strike key calls lightning down where the player aims, which lands on the highest
    /// ground in reach: the hut's roof, near it.
    fn weather_room(&mut self, ctx: &mut Ctx, keys: (bool, bool, bool), aim: Option<Vec2>) {
        let w = &mut self.weather;
        let here = self.room == 5 || self.room == FINALE || self.room == DAY;
        if w.on && (!here || w.room != self.room) {
            ctx.weather.day_off();
            ctx.weather.off();
            ctx.audio.weather = WeatherSounds::default();
            w.on = false;
        }
        if !here {
            return;
        }
        if !w.on {
            ctx.weather.set_climate(Climate::temperate());
            if self.room == FINALE {
                // The finale begins in a storm, the ground already wet.
                let mut r = ctx.weather.readings();
                r.wetness = 1.0;
                ctx.weather.set(r);
                ctx.weather.force(WeatherState::Storm, 1);
                (w.state, w.night) = (3, false);
            } else {
                ctx.weather.force(WeatherState::Clear, 1);
                (w.state, w.night) = (0, false);
            }
            ctx.weather.hold(true);
            // The day-and-night exhibit runs the day clock from late afternoon.
            if self.room == DAY {
                ctx.weather.set_day(DAY_START, DAY_TICKS);
            }
            ctx.audio.weather = WeatherSounds::made();
            (w.on, w.room) = (true, self.room);
        }
        ctx.weather.set_focus(Vec2::new((self.room as f32 + 0.5) * W as f32, H as f32 * 0.5));
        // The finale's beacon is lit when the player reaches it.
        if self.room == FINALE
            && w.beacon_lit_at.is_none()
            && self.player.and_then(|id| ctx.actors.get(id)).is_some_and(|a| a.pos.distance(BEACON) < 8.0)
        {
            w.beacon_lit_at = Some(self.tick);
        }
        let (next, night, strike) = keys;
        if next {
            // After the storm the weather turns cold: a snowfall, which is the rain's state in a
            // wintry climate, with the air set to -8 degrees at once.
            w.state = (w.state + 1) % (WeatherState::ALL.len() + 1);
            let snow = w.state == SNOWING;
            ctx.weather.set_climate(if snow { Climate::wintry() } else { Climate::temperate() });
            ctx.weather.rainfall = if snow { Rainfall { snow_chance: SNOW_CHANCE, drift: SNOW_DRIFT, ..Rainfall::default() } } else { Rainfall::default() };
            let mut r = ctx.weather.readings();
            r.wetness = if w.state >= 2 && !snow { 1.0 } else { 0.0 };
            r.cold = if snow { cold_of(-8.0) } else { cold_of(16.0) };
            ctx.weather.set(r);
            ctx.weather.force(if snow { WeatherState::Rain } else { WeatherState::ALL[w.state] }, 30);
            ctx.weather.hold(true);
        }
        w.night ^= night;
        if strike && let Some(at) = aim {
            ctx.weather.strike(at);
            w.struck_at = Some(self.tick);
        }
    }

    /// Digs a hole where the player aims.
    pub fn dig(ctx: &mut Ctx, at: Vec2) {
        if let Some(t) = ctx.world.terrain.as_mut() {
            t.carve_circle(at, 5.0, |_| {});
        }
    }
}

impl Showcase {
    pub fn new(ctx: &mut Ctx, asset_root: &str, start_room: usize) -> Self {
        let start_room = start_room.min(EXHIBITS.len() - 1);
        let asset = |name: &str| asset_in(asset_root, name);
        bind(ctx.input);
        let gfx = &mut *ctx.gfx;
        gfx.settings.sky_top = Color::hex(0x141822);
        gfx.settings.sky_bottom = Color::hex(0x2a3040);
        // The time controls go back through the terrain's edits: room for ten seconds of them.
        ctx.sim.world.keep_edits(EDITS);
        // The rewind exhibit's echo replays what the player pressed.
        ctx.input.keep_history(ECHO_HISTORY);
        let t = ctx.sim.world.create_terrain(W * EXHIBITS.len() as u32, H, Vec2::ZERO, 10);
        // Fire makes smoke and needs air, and sheds sparks.
        (t.fire.smoke, t.fire.needs_air, t.fire.sparks, t.fire.spark_kind) = (0.03, true, 0.04, K_SPARK);
        // Live water gives off arcs.
        (t.current.arcs, t.current.arc_kind) = (0.3, K_ARC);
        t.generate_materials(world);
        // The light exhibit's cave has a back wall of dark stone, which its glow lights, and so
        // has the cave in the sound exhibit's hill.
        let sound_cave = |x: u32, y: u32| (5 * W + HILL.0..5 * W + HILL.1).contains(&x) && (HILL_TOP..FLOOR).contains(&y);
        // The day-and-night exhibit has a garden wall of pale stone behind it, on which the
        // low sun throws the stones' shadows and the lamps and the searchlight shine; its top
        // is crenellated.
        let day_wall = |x: u32, y: u32| {
            let x = x.checked_sub(DAY as u32 * W).filter(|&x| (WALL..W - WALL).contains(&x));
            x.and_then(|x| {
                let top = if (x / 8) % 2 == 0 { DAY_WALL_TOP } else { DAY_WALL_TOP + 5 };
                (top..FLOOR).contains(&y).then(|| if y % 6 == 0 || (x + (y / 6) * 4) % 12 == 0 { [0x45, 0x54, 0x7a] } else { [0x6d, 0x7a, 0x99] })
            })
        };
        ctx.sim.world.terrain.as_mut().unwrap().generate_back(|x, y| {
            if ((10..150).contains(&x) && (86..FLOOR).contains(&y)) || sound_cave(x, y) {
                return Some([0x2d, 0x3a, 0x5c]);
            }
            day_wall(x, y)
        });
        let body = gfx.sprite_from_rows(&[" hh ", "hhhh", " ss ", "bbbb", "bbbb", "bbbb", "b  b", "l  l", "l  l", "l  l"], &[('h', 0xe8b04a), ('s', 0xf0c8a0), ('b', 0x3a7ad0), ('l', 0x2a2a3a)], (2, 10));
        // The fonts: the title's from an image grid, the signs' from a BMFont. Either falls
        // back to a built-in font if its file cannot be read.
        let title_font = ctx.assets.load_font(gfx, asset("title_font.png"), FontGrid::ascii(14, 16)).unwrap_or_else(|e| {
            eprintln!("the title font: {e}");
            FontId::BUILTIN
        });
        let sign_font = match ctx.assets.load_bmfont(gfx, "assets/fonts/small.fnt") {
            Ok(id) => id,
            Err(e) => {
                eprintln!("the signs' font: {e}");
                gfx.small_font()
            }
        };
        // A sign: a board with a dark edge, as wide as its longest line, hung high in the room
        // so that it hides nothing on the floor. The line of controls is as long as the
        // longer of what the keyboard and the pad make of it; a line wider than the board
        // can be wraps.
        let input = &*ctx.input;
        let font = gfx.font(sign_font);
        let (signs_made, sign_lines): (Vec<(usize, usize)>, Vec<[f32; 2]>) = EXHIBITS
            .iter()
            .map(|(name, what, keys)| {
                let lines = [name.to_string(), what.to_string()].into_iter().chain([InputDevice::Keyboard, InputDevice::Gamepad].map(|d| input.hint_on(keys, d)));
                let sizes: Vec<Vec2> = lines.map(|l| font.measure(&l, Some(SIGN_TEXT))).collect();
                let width = sizes.iter().map(|v| v.x).fold(0.0, f32::max).ceil() as usize + 6;
                let keys_high = sizes[2].y.max(sizes[3].y);
                let (what_at, keys_at) = (3.0 + sizes[0].y, 3.0 + sizes[0].y + sizes[1].y);
                ((width, (keys_at + keys_high) as usize + 2), [what_at, keys_at])
            })
            .unzip();
        let signs = signs_made
            .iter()
            .map(|&(width, high)| {
                let mut rows: Vec<String> = vec!["e".repeat(width)];
                rows.extend((0..high - 2).map(|_| format!("e{}e", "w".repeat(width - 2))));
                rows.push("e".repeat(width));
                let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
                gfx.sprite_from_rows(&rows, &[('w', 0x6a4e2c), ('e', 0x3a2a18), ('p', 0x4a3420)], (0, 0))
            })
            .collect();
        // The boards behind the title's and the end's text: dark, with a lighter edge.
        let mut panel = |w: usize, h: usize| {
            let mut rows: Vec<String> = vec!["e".repeat(w)];
            rows.extend((0..h - 2).map(|_| format!("e{}e", "d".repeat(w - 2))));
            rows.push("e".repeat(w));
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            gfx.sprite_from_rows(&rows, &[('d', 0x0b0d1a), ('e', 0x495273)], (0, 0))
        };
        let (title_panel, end_panel) = (panel(248, 118), panel(200, 56));
        // A door: a glowing frame round the opening in the wall.
        let mut door: Vec<String> = vec!["g".repeat(WALL as usize + 4)];
        door.extend((0..DOOR_HIGH).map(|_| format!("g{}g", " ".repeat(WALL as usize + 2))));
        let door: Vec<&str> = door.iter().map(String::as_str).collect();
        let door = gfx.sprite_from_rows(&door, &[('g', 0x9fe0ff)], ((WALL / 2 + 2) as i32, DOOR_HIGH as i32 + 1));
        let lamp = gfx.sprite_from_rows(&[" yy ", "yffy", "yffy", " yy "], &[('y', 0xf9b83a), ('f', 0xfff8d0)], (2, 2));
        gfx.set_palette(Some(palette()));
        gfx.settings.cycles = cycles();
        (gfx.settings.lighting, gfx.settings.dither, gfx.settings.dither_bias, gfx.settings.bloom) = (true, 0.55, 0.08, 0.6);
        let switches = Switches { gi: true, ramps: true, held_dither: true };
        // The feel exhibit: a straw dummy on a post, a stone statue, a brazier and the column of
        // heat haze over it (never seen: its alpha is how strongly each pixel bends the picture).
        let dummy = gfx.sprite_from_rows(&["  sss  ", " sssss ", " ssxss ", "sssssss", "sssssss", " sssss ", " sssss ", "  sss  ", "   p   ", "   p   ", "   p   ", "   p   ", "   p   ", "   p   ", "  ppp  ", " ppppp "], &[('s', 0xc8a060), ('x', 0x7a2e1e), ('p', 0x4a3628)], (3, 16));
        let statue_sprite = gfx.sprite_from_rows(
            &["   hhh   ", "  hhhhh  ", "  hhhhh  ", "   hhh   ", "  bbbbb  ", " bbbbbbb ", "bb bbb bb", "bb bbb bb", "b  bbb  b", "   bbb   ", "   bbb   ", "  bb bb  ", "  bb bb  ", "  bb bb  ", " bbb bbb ", "ppppppppp", "ppppppppp"],
            &[('h', 0x9aa7c0), ('b', 0x6d7a99), ('p', 0x45547a)],
            (4, 17),
        );
        let brazier = gfx.sprite_from_rows(&["oooooooooooo", " offffffffo ", "  oooooooo  ", "    oooo    ", "    oooo    ", "   oooooo   "], &[('o', 0x4a3628), ('f', 0xf9b83a)], (6, 6));
        let haze_px: Vec<u8> = (0..12 * 40).flat_map(|i| [255, 255, 255, ((i / 12) as f32 / 39.0 * 255.0) as u8]).collect();
        let haze = gfx.sprite_from_rgba(12, 40, &haze_px, (6, 40));
        let slime_sprite = gfx.sprite_from_rows(&["  gggg  ", " gggggg ", "gwgggwgg", "gkgggkgg", "gggggggg", " dddddd "], &[('g', 0x6fd05a), ('w', 0xffffff), ('k', 0x1e2a1e), ('d', 0x3f8a3a)], (4, 6));
        // The sprites exhibit's art. The figure's tunic and helmet are the colours its palette
        // swaps change: to moss green, and to crystal blue with a gold helmet.
        let figure = gfx.sprite_from_rows(
            &["  hhh  ", " hhhhh ", " hsssh ", "  sss  ", " ttttt ", "ttttttt", "s ttt s", "  ttt  ", "  b b  ", "  b b  ", " bb bb "],
            &[('h', HELMET), ('s', 0xf0c8a0), ('t', TUNIC), ('b', 0x2a2a3a)],
            (3, 11),
        );
        let swaps = [
            gfx.add_swap_set(&[(TUNIC, 0x2f7336)]).expect("a swap set"),
            gfx.add_swap_set(&[(TUNIC, 0x3a86d6), (HELMET, 0xf9b83a)]).expect("a swap set"),
        ];
        let plinth = gfx.sprite_from_rows(&["llllllllllllll", "mmmmmmmmmmmmmm", "dddddddddddddd"], &[('l', 0x9aa7c0), ('m', 0x6d7a99), ('d', 0x45547a)], (7, 3));
        let mut pillar: Vec<String> = vec![" llllllllllll ".to_string(), "lmmmmmmmmmmmml".to_string()];
        pillar.extend((0..40).map(|y| if y % 9 == 8 { "dddddddddddddd".to_string() } else { "dmmmmmmmmmmmld".to_string() }));
        pillar.push("dddddddddddddd".to_string());
        let pillar: Vec<&str> = pillar.iter().map(String::as_str).collect();
        let pillar = gfx.sprite_from_rows(&pillar, &[('l', 0x9aa7c0), ('m', 0x6d7a99), ('d', 0x45547a)], (7, 43));
        let ghost = gfx.sprite_from_rows(
            &["  pppp  ", " pppppp ", "ppkppkpp", "pppppppp", "pppppppp", "pbpppbpp", "pppppppp", "pp pp pp", "p   p  p"],
            &[('p', 0xc8f0ff), ('b', 0x73c8f0), ('k', 0x14305c)],
            (4, 9),
        );
        let crate_sprite = gfx.sprite_from_rows(
            &["eeeeeeeeee", "ewwwwwwwwe", "ewxwwwwxwe", "ewwxwwxwwe", "ewwwxxwwwe", "ewwwxxwwwe", "ewwxwwxwwe", "ewxwwwwxwe", "ewwwwwwwwe", "eeeeeeeeee"],
            &[('e', 0x4a3628), ('w', 0x8f6a4e), ('x', 0xc8a060)],
            (5, 5),
        );
        // The day-and-night exhibit's art: a standing stone, a lamp post with its head, and a
        // stone tower with the searchlight on top.
        let tall = |w: usize, h: usize, top: &str, body: &str| {
            let mut rows: Vec<String> = vec![top.to_string()];
            rows.extend((0..h - 1).map(|y| if y % 7 == 6 { "d".repeat(w) } else { body.to_string() }));
            rows
        };
        let rows = tall(6, 30, " llll ", "lmmmmd");
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let stone = gfx.sprite_from_rows(&rows, &[('l', 0x9aa7c0), ('m', 0x6d7a99), ('d', 0x45547a)], (3, 30));
        let mut post: Vec<&str> = vec!["kkkkk", "kyyyk", " kkk "];
        post.extend(std::iter::repeat_n("  k  ", 30));
        let lamp_post = gfx.sprite_from_rows(&post, &[('k', 0x2a2a3a), ('y', 0xfdf07a)], (2, 33));
        let rows = tall(12, 44, " yyyyyyyyyy ", "lmmmmmmmmmmd");
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let tower = gfx.sprite_from_rows(&rows, &[('l', 0x9aa7c0), ('m', 0x6d7a99), ('d', 0x45547a), ('y', 0xfff8d0)], (6, 44));
        let lantern = gfx.sprite_from_rows(&[" b ", "LLL", "LYL", "LLL"], &[('b', 0x3a3028), ('L', 0x6a5438), ('Y', 0xffd060)], (1, 0));
        gfx.particles.set_kind(K_DROP, ParticleKind { gravity: 0.15, emissive: 0.2, collide: false, layer: 44, ..Default::default() });
        let (music, waterfall, drip) = made_sounds();
        // Art and a map from files, which a development build reloads when they are saved.
        let banner = ctx.assets.load_png(gfx, asset("banner.png"), Pivot::BottomCenter).map_err(|e| eprintln!("the banner: {e}")).ok();
        let glow_map = ctx.assets.load_tiled(gfx, &mut ctx.sim.world, asset("light_glow.tmj"), GLOW_MAP_AT, GLOW_MAP_LAYER).map_err(|e| eprintln!("the light exhibit's tile map: {e}")).ok();
        let near_map = ctx.assets.load_tiled(gfx, &mut ctx.sim.world, asset("tiles_near.tmj"), NEAR_MAP_AT, TILES_LAYER).map_err(|e| eprintln!("the tiles exhibit's near map: {e}")).ok();
        let far_at = far_map_at(gfx.cfg.guard as f32);
        let far_map = ctx.assets.load_tiled(gfx, &mut ctx.sim.world, asset("tiles_far.tmj"), far_at, TILES_LAYER - 4).map_err(|e| eprintln!("the tiles exhibit's far map: {e}")).ok();
        // The hoppers' behaviour, from its file, which a development build reloads on save.
        #[cfg(feature = "lua")]
        if let Err(e) = ctx.scripts.load_file("hopper", HOPPER_SCRIPT) {
            eprintln!("the hoppers' script: {e}");
        }
        // Sounds are heard from the player, and the room round them sets the reverb: a cave
        // some 60 pixels across counts as large.
        ctx.audio.hearing.reverb = true;
        ctx.audio.hearing.room = 48.0;
        let tuft = gfx.sprite_from_rows(&["g g", "g g", "ggg", "GgG"], &[('g', 0x86c060), ('G', 0x4f8a3a)], (1, 4));
        let flame = gfx.sprite_from_rows(&["  y  ", " yoy ", " ooo ", "oOOOo", "OOOOO", " OOO "], &[('y', 0xfff0a0), ('o', 0xf9b83a), ('O', 0xf07b23)], (2, 6));
        let hopper_sprite = gfx.sprite_from_rows(&[" gg  ", "gkgg ", "ggggg", "g g g"], &[('g', 0x86c060), ('k', 0x1e2a1e)], (2, 4));
        let buoy_sprite = gfx.sprite_from_rows(&["  rr  ", " rrrr ", "wwwwww", "rrrrrr", " rrrr ", "  rr  "], &[('r', 0xd04a3a), ('w', 0xf0f0f0)], (3, 6));
        let stone_sprite = gfx.sprite_from_rows(&["  llll  ", " lmmmml ", "lmmmmmmd", "mmmmmmmd", "mmmmmmdd", "mdmmmddd", " dddddd "], &[('l', 0x9aa7c0), ('m', 0x6d7a99), ('d', 0x45547a)], (4, 7));
        let log_sprite = gfx.sprite_from_rows(
            &["eeeeeeeeeeeeeeeeeeeeeeee", "ewwwwwwwwwwwwwwwwwwwwwwe", "xwwwwwxwwwwwwwwwxwwwwwwx", "xwxwwwwwwwwxwwwwwwwwxwwx", "ewwwwwwwwwwwwwwwwwwwwwwe", "eeeeeeeeeeeeeeeeeeeeeeee"],
            &[('e', 0x4a3628), ('w', 0x8f6a4e), ('x', 0xc8a060)],
            (12, 6),
        );
        let plate_sprite = gfx.sprite_from_rows(&["yyyyyyyyyyyyyyyy", "dddddddddddddddd"], &[('y', 0xf9b83a), ('d', 0x7a2e1e)], (8, 2));
        gfx.particles.set_kind(K_SPRAY, ParticleKind { gravity: 0.12, drag: 0.02, emissive: 0.3, fade_ticks: 10.0, collide: false, layer: 46, ..Default::default() });
        gfx.particles.set_kind(K_ARC, ParticleKind { gravity: 0.0, emissive: 1.5, fade_ticks: 6.0, collide: false, layer: 46, ..Default::default() });
        gfx.particles.set_kind(K_SHARD, ParticleKind { gravity: 0.12, bounce: 0.3, friction: 0.4, collide: true, layer: 45, ..Default::default() });
        gfx.particles.set_kind(K_DUST, ParticleKind { gravity: 0.0, collide: false, layer: 45, ..Default::default() });
        gfx.particles.set_kind(K_SPARK, ParticleKind { gravity: -0.01, bounce: 0.0, emissive: 1.2, fade_ticks: 12.0, collide: false, wind: 1.0, layer: 44, ..Default::default() });
        gfx.particles.set_kind(K_FIRE, ParticleKind { gravity: -0.02, emissive: 0.8, fade_ticks: 12.0, collide: false, layer: 42, ..Default::default() });
        gfx.particles.set_kind(K_EMBER, ParticleKind { gravity: -0.14, emissive: 0.8, fade_ticks: 12.0, collide: false, wind: 0.25, layer: 42, ..Default::default() });
        gfx.settings.trail_ticks = 14.0;
        let mut game = Showcase {
            phase: Phase::Title,
            player: None,
            tool: 0,
            start_room,
            room: 0,
            reached: 0,
            cam: Camera::new(Vec2::new(W as f32, H as f32), exhibit(0).1 * 0.5).bounds(exhibit(0).0, exhibit(0).1).pixel_snap(true),
            tick: 0,
            ended_at: None,
            pending: None,
            paused_at: None,
            pauses: 0,
            switches,
            look: LookSet::default(),
            dummy_hits: 0,
            hit_at: None,
            dashes: 0,
            dash_left: 0,
            slow: false,
            statue: Statue::Whole,
            dummy_actor: None,
            dummy_burn: Burn::default(),
            dummy_lit: 0,
            dummy_doused: 0,
            statue_since: 0,
            shattered: 0,
            mended: 0,
            fires_lit_at: None,
            tools_used: 0,
            heat_set_at: None,
            current: CurrentRoom::default(),
            burning: BurningRoom::default(),
            buoyancy: BuoyancyRoom::default(),
            rewind: RewindRoom::default(),
            sun_up: 1.0,
            near_map,
            far_map,
            weather: WeatherRoom::default(),
            sound: SoundRoom::default(),
            time_struck_at: None,
            hoppers: [None; 3],
            hopper_at: [None; 3],
            facing: 1.0,
            drawn_at: START,
            slime_at: None,
            buoy_at: None,
            buoy_in: (None, 0.0),
            body,
            signs,
            sign_lines,
            title_font,
            sign_font,
            title_panel,
            end_panel,
            door,
            lamp,
            dummy,
            statue_sprite,
            brazier,
            haze,
            slime_sprite,
            buoy_sprite,
            stone_sprite,
            log_sprite,
            plate_sprite,
            splash_sound: MaterialSounds::made().splash().map(|s| s.sound.clone()),
            kind_sounds: {
                let made = MaterialSounds::made();
                MaterialEvent::ALL.iter().filter_map(|&kind| made.get(kind).map(|m| (kind, m.sound.clone()))).collect()
            },
            hopper_sprite,
            flame,
            banner,
            glow_map,
            lantern,
            figure,
            swaps,
            plinth,
            pillar,
            ghost,
            crate_sprite,
            stone,
            lamp_post,
            tower,
            tuft,
            music,
            waterfall,
            drip,
        };
        // The title's look is set now, so that it is what the tuning file's Save compares with.
        game.light(ctx);
        player_speed(ctx);
        player_jump(ctx);
        torch(ctx);
        ctx.tuning.leave_out_of_save(LOOK_SETTINGS);
        ctx.load_tuning(TUNING);
        game
    }
}

impl Showcase {
    /// The rewind exhibit: the plate, down while something is on it; the player's echo, a
    /// see-through blue copy; and a word at each of the three beats.
    fn draw_rewind_exhibit(&self, f: &mut Frame) {
        let r = self.rewind;
        let pressed = r.by_player || r.by_echo;
        let plate = Vec2::new(REWIND_X + PLATE as f32, FLOOR as f32);
        f.sprite(self.plate_sprite, plate + Vec2::new(0.0, if pressed { 1.0 } else { 0.0 })).layer(38).tint(if pressed { Color::hex(0x9bd66a) } else { Color::WHITE });
        let gate_x = REWIND_X + GATE.0 as f32 - 6.0;
        f.text(plate + Vec2::new(-12.0, -32.0), "PLATE", Color::hex(0xf0d0c0), 47);
        f.text(Vec2::new(gate_x - 4.0, FLOOR as f32 - 16.0), if r.gate_open { "OPEN" } else { "SHUT" }, if r.gate_open { Color::hex(0x9bd66a) } else { Color::hex(0xf07b23) }, 47);
        f.text(Vec2::new(REWIND_X + REWIND_PIT.0 as f32 + 4.0, FLOOR as f32 - 14.0), "PIT", Color::hex(0xf0d0c0), 47);
        if let Some(at) = r.echo_at {
            f.sprite(self.body, at.round()).layer(49).tint(Color::hex(0x73c8f0)).opacity(0.6);
            f.text(at.round() + Vec2::new(-8.0, -16.0), "ECHO", Color::hex(0x73c8f0), 47);
        }
        f.text(Vec2::new(REWIND_X + BUBBLE_BOX.0 as f32 + 4.0, 84.0), &format!("X{BUBBLE_RATE}"), Color::hex(0x73c8f0), 47);
        f.text(Vec2::new(REWIND_X + CONTROL.0 as f32, 84.0), "X1", Color::hex(0xf0d0c0), 47);
        if f.rewinding() {
            f.ui_text(Vec2::new(4.0, 22.0), "<< REWINDING", Color::hex(0xf9b83a));
        }
    }
}

impl Game for Showcase {
    fn update(&mut self, ctx: &mut Ctx) {
        // The dummy's fire, as the engine found it at the end of the last tick.
        if let Some(id) = self.dummy_actor {
            for e in ctx.actors.sensed().iter().filter(|e| e.actor == id) {
                match e.what {
                    Sensed::Ignited => self.dummy_lit += 1,
                    Sensed::Extinguished(PutOut::Liquid(_)) => self.dummy_doused += 1,
                    _ => {}
                }
            }
            self.dummy_burn = ctx.actors.get(id).map_or(Burn::default(), |a| a.burn);
        }
        self.play(ctx);
        self.sun_up = ctx.weather.time_of_day().map_or(1.0, sun_height);
        self.aim_camera(ctx);
    }

    fn rewound(&mut self, before: &Self) {
        let (r, was) = (&mut self.rewind, before.rewind);
        (r.rewinds, r.echoes, r.stood) = (was.rewinds, was.echoes, was.stood);
        // Back over the player standing on the plate: an echo of those ticks, from the moment
        // landed on up to the last of them. The input of the tick with `played` ticks played is
        // frame `played - 1` of the history.
        r.pending = was.stood.filter(|&t| t > r.played).map(|t| (r.played, t));
    }

    fn while_rewinding(&mut self, ctx: &mut Ctx) {
        if !ctx.input.down("rewind") {
            ctx.time.rewinding(false);
        }
    }

    fn draw(&self, f: &mut Frame) {
        let room = if self.phase == Phase::End { EXHIBITS.len() - 1 } else { self.room };
        f.camera(self.cam.at(f.alpha()));
        // The pause screen dims the picture and coarsens it, a little at a time.
        if let Some(at) = self.paused_at {
            let dim = (((self.tick - at) as f32 + f.alpha()) / PAUSE_DIM_TICKS as f32).min(1.0);
            f.transition(TransitionLook { fade: 0.6 * dim, mosaic: 1.0 + (3.0 * dim).round(), ..TransitionLook::NONE });
        }
        // Prompts name the keys, or the pad's buttons once the player picks up a pad.
        let input = f.input();
        let pad = input.device() == InputDevice::Gamepad;
        // Each exhibit's sign, with its name, what it shows and the controls to try. Only
        // the one in view is filled in: the others are off screen.
        for (k, (name, what, keys)) in EXHIBITS.iter().enumerate() {
            let at = Vec2::new(k as f32 * W as f32 + 40.0, 30.0);
            f.sprite(self.signs[k], at).layer(30);
            let [what_at, keys_at] = self.sign_lines[k];
            let line = |f: &mut Frame, y: f32, text: &str, colour: u32| {
                f.text_box(self.sign_font, at + Vec2::new(3.0, y), SIGN_TEXT, Align::Left, text).tint(Color::hex(colour)).layer(31).unlit();
            };
            line(f, 3.0, name, 0xfff0c0);
            line(f, what_at, what, 0xe0d0b0);
            if k == room {
                line(f, keys_at, &input.hint(keys), 0xa8c8e8);
            }
            // The door on the right: a glowing frame round the opening, and at the far end
            // the way out to the end screen.
            let x = if k + 1 < EXHIBITS.len() { (k as f32 + 1.0) * W as f32 } else { (k as f32 + 1.0) * W as f32 - WALL as f32 / 2.0 - 4.0 };
            f.sprite(self.door, Vec2::new(x, FLOOR as f32)).layer(29).emissive(1.0);
        }
        // The light exhibit's lamps: glowing sprites with point lights whose shadows are
        // soft, and which flicker a little, so that the held dither has something to hold.
        let (radius, glow, colour) = (f.tune("lamp.radius", 90.0, 10.0..=240.0), f.tune("lamp.intensity", 1.3, 0.0..=4.0), f.tune_color("lamp.color", Color::hex(0xf9b83a)));
        for (i, &at) in LAMPS.iter().enumerate() {
            let flicker = glow + 0.12 * ((self.tick as f32 * 0.31 + i as f32 * 2.0).sin() + (self.tick as f32 * 0.17).sin());
            f.sprite(self.lamp, at).layer(40).unlit().emissive(1.0);
            f.light(Light::point(at + Vec2::new(0.0, 3.0), radius).color(colour).intensity(flicker).shadow(Shadow::Soft(8.0)));
        }
        // The feel exhibit: the dummy, which flashes and rocks when hit; the statue while it is
        // whole; the brazier, glowing, with its light and the heat haze over it.
        let since_hit = self.hit_at.map_or(u64::MAX, |at| self.tick.saturating_sub(at));
        let rock = if since_hit < 30 { (since_hit as f32 * 0.9).sin() * 2.0 * (1.0 - since_hit as f32 / 30.0) } else { 0.0 };
        let flash = if since_hit < 8 { 0.8 } else { 0.0 };
        // Burning, its straw flickers toward the fire; put out, it is charred for a while.
        let b = self.dummy_burn;
        let tint = if b.burning() {
            Color::WHITE.lerp(Color::linear(1.0, 0.5, 0.25), 0.6 + 0.4 * ((b.ticks as f32 * 1.7).sin() * 0.5 + 0.5))
        } else {
            Color::WHITE.lerp(Color::linear(0.25, 0.22, 0.2), b.charred as f32 / 300.0)
        };
        f.sprite(self.dummy, DUMMY + Vec2::new(rock.round(), 0.0)).layer(40).flash(Color::WHITE, flash).tint(tint);
        if self.statue == Statue::Whole {
            f.sprite(self.statue_sprite, STATUE).layer(40);
        }
        f.sprite(self.brazier, BRAZIER).layer(43);
        let (radius, glow, colour) = (f.tune("brazier.radius", 70.0, 10.0..=200.0), f.tune("brazier.intensity", 1.2, 0.0..=4.0), f.tune_color("brazier.color", Color::hex(0xf07b23)));
        f.light(Light::point(BRAZIER - Vec2::new(0.0, 10.0), radius).color(colour).intensity(glow));
        f.distort(self.haze, BRAZIER - Vec2::new(0.0, 6.0), Distort::haze(1.6));
        // The light exhibit's banner, art from a file.
        if let Some(banner) = self.banner {
            f.sprite(banner, BANNER_AT).layer(20);
        }
        // The finale's beacon: a dark brazier on the hill's top, which blazes once lit.
        f.sprite(self.brazier, BEACON).layer(43);
        if self.weather.beacon_lit_at.is_some() {
            let flicker = 2.2 + 0.2 * (self.tick as f32 * 0.37).sin();
            f.sprite(self.flame, BEACON - Vec2::new(0.0, 6.0)).layer(44).unlit().emissive(1.5);
            f.light(Light::point(BEACON - Vec2::new(0.0, 10.0), 140.0).color(Color::hex(0xf9b83a)).intensity(flicker).shadow(Shadow::Soft(6.0)));
        }
        // The time exhibit's hoppers, and a plate that names the file their behaviour is in.
        for (at, flip) in self.hopper_at.into_iter().flatten() {
            f.sprite(self.hopper_sprite, at.round()).layer(41).flip_x(flip);
        }
        let plate = Vec2::new(TIME_X + 150.0, 66.0);
        f.text(plate, "THESE HOPPERS ARE LUA: EDIT AND SAVE", Color::hex(0xe0d0b0), 31);
        f.text(plate + Vec2::new(0.0, 6.0), HOPPER_SCRIPT, Color::hex(0xa8c8e8), 31);
        // The weather exhibit's lamp under the hut's eave, which lights the rain round it, and
        // its tufts of grass, which sway in the wind.
        f.sprite(self.lantern, HUT_LAMP).layer(30).emissive(1.0);
        let (radius, glow, colour) = (f.tune("weather.lamp_radius", 46.0, 10.0..=160.0), f.tune("weather.lamp_intensity", 1.6, 0.0..=4.0), f.tune_color("weather.lamp_color", Color::hex(0xffc860)));
        f.light(Light::point(HUT_LAMP + Vec2::new(0.0, 2.0), radius).color(colour).intensity(glow));
        f.sprite(self.lantern, GROUND_LANTERN - Vec2::new(0.0, 4.0)).layer(30).emissive(1.0);
        f.light(Light::point(GROUND_LANTERN - Vec2::new(0.0, 2.0), 24.0).color(Color::hex(0xffc860)).intensity(1.2));
        for x in TUFTS {
            f.sprite(self.tuft, Vec2::new(WEATHER_X + x as f32, (FLOOR - 2) as f32)).layer(40).sway(1.0);
        }
        // The current-and-growth exhibit's slime, which flashes when shocked and says how hard.
        let since_shock = self.current.shocked_at.map_or(u64::MAX, |at| self.tick.saturating_sub(at));
        // The buoy, and how much of it is under, in what.
        if let Some(at) = self.buoy_at {
            f.sprite(self.buoy_sprite, at.round()).layer(41);
            let name = match self.buoy_in.0 {
                Some(m) if m == Material::Oil => "OIL",
                Some(m) if m == Material::Water => "WATER",
                _ => "",
            };
            if !name.is_empty() {
                f.text(at.round() + Vec2::new(-20.0, -14.0), &format!("IN {name}: {:.0}% UNDER", self.buoy_in.1 * 100.0), Color::hex(0xf0d0c0), 47);
            }
        }
        if let Some(at) = self.slime_at {
            f.sprite(self.slime_sprite, at.round()).layer(41).flash(Color::hex(0xb4dcff), if since_shock < 6 { 0.9 } else { 0.0 });
            if since_shock < 60 {
                f.text(at.round() + Vec2::new(-22.0, -16.0), &format!("SHOCKED: {}", self.current.shock), Color::hex(0xb4dcff), 47);
            }
        }
        // The buoyancy exhibit: the crate, the stone and the log, each with how much of it is
        // under and what the liquid pushes it up with against what it weighs; and the player's
        // depth, as the engine reports it, once it is in the water.
        let b = &self.buoyancy;
        let sprites = [(self.crate_sprite, Vec2::new(0.0, -5.0)), (self.stone_sprite, Vec2::ZERO), (self.log_sprite, Vec2::ZERO)];
        // Each label's left edge and its two rows, above the floor.
        let labels = [(WATER_PIT.0 - 4, 84.0), (WATER_PIT.0 - 4, 68.0), (OIL_PIT.0 - 4, 68.0)];
        for (k, seen) in b.seen.iter().enumerate() {
            let Some((at, under, push)) = *seen else { continue };
            f.sprite(sprites[k].0, (at + sprites[k].1).round()).layer(41);
            let (left, up) = labels[k];
            let (name, _, _, density, _, _) = PROPS[k];
            let pos = Vec2::new(BUOY_X + left as f32, FLOOR as f32 - up);
            f.text(pos, &format!("{name}: {:.0}% UNDER", under * 100.0), Color::hex(0xf0d0c0), 47);
            f.text(pos + Vec2::new(0.0, 7.0), &format!("PUSH {push:.0} OF {density:.0}"), Color::hex(0xf0d0c0), 47);
        }
        for (pit, name) in [(WATER_PIT, "WATER"), (OIL_PIT, "OIL ON WATER")] {
            f.text(Vec2::new(BUOY_X + pit.0 as f32 + 2.0, PIT_BOTTOM as f32 + 1.0), name, Color::hex(0xc8f0ff), 47);
        }
        if self.room == BUOY && b.depth > 0 {
            let at = self.drawn_at.round() + Vec2::new(-14.0, -b.height - 18.0);
            let state = if b.depth as f32 >= b.height { "HEAD UNDER, NO JUMP" } else { "HEAD OUT" };
            f.text(at, &format!("DEPTH {}", b.depth), Color::hex(0xffffff), 47);
            f.text(at + Vec2::new(0.0, 7.0), state, Color::hex(0xc8f0ff), 47);
        }
        match self.phase {
            Phase::Title => {
                f.ui_sprite(self.title_panel, Vec2::new(36.0, 44.0)).opacity(0.85);
                f.ui_text_box(self.title_font, Vec2::new(0.0, 52.0), W as f32, Align::Center, "VOIDLITH");
                f.ui_text_box(self.title_font, Vec2::new(0.0, 69.0), W as f32, Align::Center, "SHOWCASE");
                f.ui_text_box(self.sign_font, Vec2::new(0.0, 92.0), W as f32, Align::Center, &input.hint("PRESS {start} TO BEGIN")).tint(Color::hex(0xc0c8d8));
                // The controls on the device in use. The mouse and the time controls are
                // named on the keyboard only: a pad has neither.
                let lines: &[&str] = if pad {
                    &["RUN {move}    JUMP {jump}", "DIG {dig}", "USE THE TOOL {use}", "CHANGE TOOL {next tool} {previous tool}"]
                } else {
                    &[
                        "RUN {move} OR LEFT/RIGHT    JUMP {jump}",
                        "DIG {dig} OR RIGHT MOUSE",
                        "USE THE TOOL {use} OR LEFT MOUSE",
                        "CHANGE TOOL {next tool} {previous tool}",
                        "F9 REWIND  F11 REPLAY  F5 GO ON",
                    ]
                };
                for (i, line) in lines.iter().enumerate() {
                    f.ui_text_box(self.sign_font, Vec2::new(0.0, 112.0 + i as f32 * 9.0), W as f32, Align::Center, &input.hint(line)).tint(Color::hex(0xa8c8e8));
                }
            }
            Phase::End => {
                f.ui_sprite(self.end_panel, Vec2::new(60.0, 52.0)).opacity(0.85);
                f.ui_text_box(self.title_font, Vec2::new(0.0, 60.0), W as f32, Align::Center, "THE END");
                if self.weather.beacon_lit_at.is_some() {
                    f.ui_text_box(self.sign_font, Vec2::new(0.0, 80.0), W as f32, Align::Center, "THE BEACON WAS LIT").tint(Color::hex(0xf9b83a));
                }
                f.ui_text_box(self.sign_font, Vec2::new(0.0, 92.0), W as f32, Align::Center, &input.hint("PRESS {start} TO PLAY AGAIN")).tint(Color::hex(0xc0c8d8));
            }
            Phase::Play => {
                // The player has no sprite sheet: it is drawn here, from where `update` left it.
                let trail = if self.dash_left > 0 { 0.9 } else { 0.0 };
                let player = f.sprite(self.body, self.drawn_at.round()).layer(50).flip_x(self.facing < 0.0).trail(trail);
                // In the tiles exhibit the player casts a shadow, which the smoke parts round.
                let player = if self.room == TILES { player.casts_shadow() } else { player };
                // Behind the sprites exhibit's pillar the player shows as a silhouette.
                if self.room == SPRITES {
                    player.silhouette(Color::hex(0x73c8f0));
                }
                if self.room == SPRITES {
                    self.draw_sprites_exhibit(f);
                }
                if self.room == BURN {
                    self.draw_burning_exhibit(f);
                }
                if self.room == DAY {
                    self.draw_day_exhibit(f);
                }
                if self.room == REWIND {
                    self.draw_rewind_exhibit(f);
                }
                if self.room == TILES {
                    let at = Vec2::new(TILES_X + SMOKE_AT, FLOOR as f32);
                    f.sprite(self.brazier, at).layer(43).casts_shadow();
                    f.light(Light::point(at - Vec2::new(0.0, 10.0), 60.0).color(Color::hex(0xf07b23)).intensity(1.1));
                }
                let tool = TOOLS[self.tool].name();
                let keys = input.hint("{next tool}/{previous tool} CHANGE   {use} USE   {dig} DIG   {pause} PAUSE");
                f.ui_text(Vec2::new(4.0, 4.0), &format!("TOOL: {tool}   {keys}"), Color::hex(0xffffff));
                f.ui_text(Vec2::new(4.0, 13.0), &format!("{} OF {}: {}", self.room + 1, EXHIBITS.len(), EXHIBITS[self.room].0), Color::hex(0xc0c8d8));
                if self.room == 0 {
                    let on = |b: bool| if b { "ON" } else { "OFF" };
                    let s = self.switches;
                    f.ui_text(Vec2::new(4.0, 22.0), &format!("GI {}  RAMPS {}  HELD DITHER {}", on(s.gi), on(s.ramps), on(s.held_dither)), Color::hex(0xf9b83a));
                }
                if self.room == 1 && self.slow {
                    f.ui_text(Vec2::new(4.0, 22.0), "SLOW MOTION", Color::hex(0x9fe0ff));
                }
                if self.paused_at.is_some() {
                    f.ui_text_box(self.title_font, Vec2::new(0.0, 66.0), W as f32, Align::Center, "PAUSED");
                    f.ui_text_box(self.sign_font, Vec2::new(0.0, 88.0), W as f32, Align::Center, &input.hint("PRESS {pause} TO GO ON")).tint(Color::hex(0xc0c8d8));
                }
            }
        }
    }
}

/// The showcase's sounds, made in code: a loop of music for each exhibit, an arpeggio of
/// eight notes in its own key and tempo; the waterfall, a loop of rushing noise; a drip.
fn made_sounds() -> (Vec<Sound>, Sound, Sound) {
    const RATE: u32 = 48_000;
    let mut seed = 0x9e37_79b9u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as f32 / 8_388_608.0 - 1.0
    };
    let semitone = |root: f32, n: i32| root * 2f32.powf(n as f32 / 12.0);
    let music = (0..EXHIBITS.len())
        .map(|k| {
            let root = semitone(196.0, [0, 5, 7, 3, 10, 2, 8, 4, 9, 1, 6, 11, 9, 12][k]);
            let pattern = [[0, 4, 7, 12, 7, 4, 0, 7], [0, 3, 7, 10, 7, 3, 12, 7]][k % 2];
            let note_len = (RATE as f32 * [0.25, 0.2, 0.18, 0.3, 0.22, 0.35, 0.28, 0.24, 0.2, 0.4, 0.26, 0.32, 0.27, 0.15][k]) as usize;
            let mut samples = Vec::with_capacity(note_len * 8);
            for &n in &pattern {
                let hz = semitone(root, n);
                for i in 0..note_len {
                    let t = i as f32 / RATE as f32;
                    // A soft triangle wave that dies away through the note.
                    let phase = (t * hz).fract();
                    let triangle = 4.0 * (phase - 0.5).abs() - 1.0;
                    let envelope = (1.0 - i as f32 / note_len as f32).powi(2) * (i as f32 / 200.0).min(1.0);
                    samples.push(triangle * envelope * 0.3);
                }
            }
            Sound::from_samples(RATE, 1, samples).expect("music")
        })
        .collect();
    // The waterfall: noise, darkened and swelling a little, two seconds that loop.
    let mut low = 0.0f32;
    let waterfall = (0..RATE as usize * 2)
        .map(|i| {
            low += (noise() - low) * 0.35;
            low * (0.8 + 0.2 * (i as f32 / RATE as f32 * std::f32::consts::TAU * 1.5).sin()) * 0.6
        })
        .collect();
    // A drip: a short note that falls in pitch and dies away.
    let drip = (0..RATE as usize / 6)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            (t * std::f32::consts::TAU * (1400.0 - 3000.0 * t)).sin() * (-t * 30.0).exp() * 0.5
        })
        .collect();
    (music, Sound::from_samples(RATE, 1, waterfall).expect("waterfall"), Sound::from_samples(RATE, 1, drip).expect("drip"))
}

/// The game with no window, at four times the view, as the scripted run and the tests use it.
pub fn headless() -> Result<HeadlessGame<Showcase>, String> {
    headless_in(DEFAULT_ASSET_ROOT, 0)
}

/// `headless` beginning play in exhibit `room` (0 is the first), as `--room` does.
pub fn headless_at(room: usize) -> Result<HeadlessGame<Showcase>, String> {
    headless_in(DEFAULT_ASSET_ROOT, room)
}

/// `headless` loading showcase files from `asset_root` and starting in exhibit `room`.
pub fn headless_in(asset_root: impl Into<String>, room: usize) -> Result<HeadlessGame<Showcase>, String> {
    let root = asset_root.into();
    let cfg = Config::new("Showcase").pixel_art(W, H).time_controls(HISTORY).rewind_ticks(REWIND_TICKS);
    HeadlessGame::new(&cfg, 4, move |ctx| Showcase::new(ctx, &root, room))
}

/// The sound output of a game with no window: the mixer, rendered a tick at a time, so that
/// sounds with a place are heard and what is heard of them can be logged.
pub struct Listening(voidlith::audio::AudioOutput);

impl Listening {
    /// Mixes the sound of one tick.
    fn tick(&mut self) {
        self.0.render(&mut [0.0; 1600]);
    }
}

/// `headless`, with its sound going to an output that the scripted run renders.
pub fn headless_listening() -> Result<(HeadlessGame<Showcase>, Listening), String> {
    let cfg = Config::new("Showcase").pixel_art(W, H).time_controls(HISTORY).rewind_ticks(REWIND_TICKS);
    let (audio, output) = Audio::offline(48_000);
    let h = HeadlessGame::with_audio(&cfg, 4, audio, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
    Ok((h, Listening(output)))
}

/// One number for the state of the whole showcase: the engine's and the game's own.
pub fn state_hash(h: &HeadlessGame<Showcase>) -> u64 {
    let g = &h.engine.game;
    let mut hash = StateHash::new();
    let s = g.switches;
    hash.write_pod(&[h.engine.state_hash(), g.phase as u64, g.tool as u64, g.room as u64, g.reached as u64, g.ended_at.unwrap_or(u64::MAX), s.gi as u64 + 2 * s.ramps as u64 + 4 * s.held_dither as u64]);
    hash.write_pod(&[g.fires_lit_at.unwrap_or(u64::MAX), g.tools_used as u64, g.heat_set_at.unwrap_or(u64::MAX)]);
    let c = g.current;
    hash.write_pod(&[c.set_at.unwrap_or(u64::MAX), c.zaps as u64, c.zapped_at.unwrap_or(u64::MAX), c.shocks as u64, c.shock as u64, c.shocked_at.unwrap_or(u64::MAX), c.struck_at.unwrap_or(u64::MAX), c.burnt_at.unwrap_or(u64::MAX)]);
    let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
    hash.write_pod(&[n(c.oil_at), n(c.oil_lit_at), n(c.doused_at), n(c.powder_at), n(c.blasted_at), n(c.acid_at)]);
    let b = g.buoyancy;
    hash.write_pod(&[n(b.set_at), n(b.dropped_at), b.splashes as u64, n(b.splash_at), b.depth as u64, n(b.jumped_at), b.props.iter().flatten().count() as u64]);
    let r = g.rewind;
    hash.write_pod(&[n(r.set_at), r.played, r.rewinds as u64, r.echoes as u64, n(r.fell_at), n(r.stood), n(r.pending.map(|p| p.0)), n(r.pending.map(|p| p.1)), n(r.echo.map(|id| id.to_number().to_bits())), r.gate_open as u64]);
    hash.write_pod(&[n(r.gate_changed_at), r.poured as u64, n(r.lit_at), r.slowed_ticks as u64, r.rate.to_bits() as u64, r.by_player as u64 + 2 * r.by_echo as u64]);
    hash.write_pod(&[n(g.time_struck_at), g.hoppers.iter().flatten().count() as u64]);
    let w = g.weather;
    hash.write_pod(&[w.on as u64, w.room as u64, w.state as u64, w.night as u64, n(w.struck_at), n(w.beacon_lit_at), n(w.thunder_at)]);
    hash.write_pod(&[g.dummy_hits as u64, g.hit_at.unwrap_or(u64::MAX), g.dashes as u64, g.dash_left as u64, g.slow as u64, g.statue as u64, g.statue_since, g.shattered as u64, g.mended as u64, g.dummy_lit as u64, g.dummy_doused as u64]);
    hash.finish()
}

/// Plays the showcase in place of a person: presses start at the title, then runs right
/// through every door, jumping when stuck. In the feel exhibit it breaks the statue, slows
/// time while the pieces fly and gather, and goes on once the statue is whole and time is
/// back to normal; then it hits the dummy and dashes on past it. In the fire-and-air exhibit
/// it lights the grass, waits, then lights the crate and puts it out with water; in the
/// heat-and-change exhibit it pours water on the dirt and lights the field.
#[derive(Default)]
pub struct Bot {
    /// A key pressed last frame, let go of this frame.
    pressed: Option<Key>,
    /// How far it is through the fire-and-air exhibit, and since which tick.
    fire_stage: u8,
    stage_at: u64,
    /// How far it is through the heat-and-change exhibit, and since which tick.
    heat_stage: u8,
    heat_at: u64,
    /// How far it is through the current-and-growth exhibit, and since which tick.
    cur_stage: u8,
    cur_at: u64,
    /// How far it is through the weather exhibit, and since which tick.
    weather_stage: u8,
    weather_at: u64,
    /// How far it is through the time exhibit, the frame that step began at, the frames
    /// driven so far, and the state hash and tick it rewinds from.
    time_stage: u8,
    time_at: u64,
    frames: u64,
    pub mark: Option<(u64, u64)>,
    /// Whether the replay after the rewind came back to the marked state.
    pub rewind_matched: Option<bool>,
    /// How far it is through the finale, and the frame that step began at.
    finale_stage: u8,
    finale_at: u64,
    /// The same in the buoyancy exhibit.
    buoy_stage: u8,
    buoy_at: u64,
    /// The same in the rewind exhibit.
    rewind_stage: u8,
    rewind_at: u64,
    /// The same in the burning exhibit.
    burn_stage: u8,
    burn_at: u64,
    /// The frame the bot stopped in the tiles exhibit's smoke, once it has.
    smoke_from: Option<u64>,
    /// The same in the light exhibit, and a mouse button clicked last frame, let go of now.
    light_stage: u8,
    light_at: u64,
    clicked: Option<MouseButton>,
}

/// Whether grass has grown on the current-and-growth exhibit's bare dirt, and begun to grow
/// back on its burnt ground: on some of the bed's left part, which growth reaches a region of
/// 16 pixels at a time.
pub fn grass_regrown(h: &HeadlessGame<Showcase>) -> bool {
    let o = CUR_X as u32;
    let y = (FLOOR - 7, FLOOR);
    count_in(h, Material::Grass, (o + BED.0, o + BED_GRASS), y) > 10 && count_in(h, Material::Grass, (o + BED_GRASS, o + BED.1), y) > 10
}

/// Whether the grass on the left part of the current-and-growth exhibit's bed has burnt.
pub fn grass_burnt(h: &HeadlessGame<Showcase>) -> bool {
    let o = CUR_X as u32;
    count_in(h, Material::Grass, (o + BED.0, o + BED_GRASS), (FLOOR - 7, FLOOR)) < 10
}

/// How many pixels of a material are in a box of the world, given in world pixels.
pub fn count_in(h: &HeadlessGame<Showcase>, m: Material, x: (u32, u32), y: (u32, u32)) -> usize {
    let t = h.engine.world.terrain.as_ref().unwrap();
    (y.0..y.1).flat_map(|y| (x.0..x.1).map(move |x| (x, y))).filter(|&(x, y)| t.material_at(x as i32, y as i32) == Some(m)).count()
}

/// The fire-and-air exhibit's boxes, in world pixels.
pub fn fire_box(x: (u32, u32), y: (u32, u32)) -> ((u32, u32), (u32, u32)) {
    let o = FIRE_X as u32;
    ((o + x.0, o + x.1), y)
}
pub const SEALED: ((u32, u32), (u32, u32)) = ((210, 242), (102, 124));

impl Bot {
    pub fn drive(&mut self, h: &mut HeadlessGame<Showcase>) {
        self.frames += 1;
        let mut resume = false;
        let g = &h.engine.game;
        let input = &mut h.engine.input;
        if let Some(key) = self.pressed.take() {
            input.set_key(key, false);
        }
        if let Some(button) = self.clicked.take() {
            input.set_mouse_button(button, false);
        }
        match g.phase {
            Phase::Title => input.set_key(Key::Space, h.engine.sim.time.tick.is_multiple_of(2)),
            Phase::End => {
                input.set_key(Key::Space, false);
                input.set_key(Key::D, false);
            }
            Phase::Play => {
                let player = g.player.and_then(|id| h.engine.sim.actors.get(id));
                let x = player.map_or(0.0, |a| a.pos.x);
                let (mut walk, mut press) = (true, None);
                // In the buoyancy exhibit: the jump key, which the swim sets itself, and the dive key.
                let (mut swim_space, mut dive): (Option<bool>, bool) = (None, false);
                // In the rewind exhibit: a running jump, and the rewind key held.
                let (mut hop, mut hold_rewind) = (false, false);
                let tick = h.engine.time.tick;
                if g.room == 2 {
                    // Light the dry grass with the torch and watch the fire go; then, once the
                    // sealed room's fire is out and the wall has caught, light the crate, and
                    // when it burns pour water on it; then go on.
                    let next = |bot: &mut Bot| (bot.fire_stage, bot.stage_at) = (bot.fire_stage + 1, tick);
                    match self.fire_stage {
                        0 if x >= FIRE_X + 4.0 => {
                            (walk, press) = (false, Some(Key::K));
                            next(self);
                        }
                        1 => {
                            walk = false;
                            let (sx, sy) = fire_box(SEALED.0, SEALED.1);
                            let (wx, wy) = fire_box(WALL_WOOD, (FLOOR - WALL_HIGH, FLOOR));
                            let sealed_out = g.fires_lit_at.is_some_and(|at| tick > at + 60) && count_in(h, Material::Fire, sx, sy) == 0;
                            let wall_caught = count_in(h, Material::Wood, wx, wy) < ((WALL_WOOD.1 - WALL_WOOD.0) * WALL_HIGH) as usize - 10;
                            if (sealed_out && wall_caught && tick > self.stage_at + 300) || tick > self.stage_at + 2400 {
                                next(self);
                            }
                        }
                        // Stop so that, after the slide, the aim is just left of the crate: the
                        // torch reaches its edge and the water runs down its side.
                        2 if x >= FIRE_X + CRATE.0 as f32 - 18.0 => {
                            (walk, press) = (false, Some(Key::K));
                            next(self);
                        }
                        3 => {
                            walk = false;
                            if tick == self.stage_at + 8 {
                                press = Some(Key::K);
                            }
                            if tick > self.stage_at + 50 {
                                next(self);
                            }
                        }
                        4 => {
                            walk = false;
                            if TOOLS[g.tool] == Tool::Water {
                                next(self);
                            } else if !h.engine.input.key_down(Key::Q) {
                                press = Some(Key::Q);
                            }
                        }
                        5 => {
                            walk = false;
                            h.engine.input.set_key(Key::K, tick < self.stage_at + 40);
                            if tick > self.stage_at + 100 {
                                next(self);
                            }
                        }
                        _ => {}
                    }
                }
                if g.room == 3 {
                    // Pour water on the dirt, change to the torch, light the field's dry end,
                    // and watch the scenes on the shelf until they have had their time.
                    let next = |bot: &mut Bot| (bot.heat_stage, bot.heat_at) = (bot.heat_stage + 1, tick);
                    let want = |bot: &mut Bot, tool: Tool, walk: &mut bool, press: &mut Option<Key>| {
                        *walk = false;
                        if TOOLS[g.tool] == tool {
                            next(bot);
                        } else if !h.engine.input.key_down(Key::Q) {
                            *press = Some(Key::Q);
                        }
                    };
                    match self.heat_stage {
                        0 if x >= HEAT_X + DIRT.0 as f32 + 6.0 => want(self, Tool::Water, &mut walk, &mut press),
                        1 => {
                            walk = false;
                            h.engine.input.set_key(Key::K, tick < self.heat_at + 60);
                            if tick > self.heat_at + 61 {
                                next(self);
                            }
                        }
                        2 => want(self, Tool::Torch, &mut walk, &mut press),
                        3 if x >= HEAT_X + FIELD.0 as f32 - 12.0 && player.is_some_and(|a| a.on_ground) => {
                            (walk, press) = (false, Some(Key::K));
                            next(self);
                        }
                        3 if x >= HEAT_X + FIELD.0 as f32 - 12.0 => walk = false,
                        4 => {
                            walk = false;
                            if tick > self.heat_at + 360 && g.heat_set_at.is_some_and(|at| tick > at + 900) {
                                next(self);
                            }
                        }
                        _ => {}
                    }
                }
                if g.room == 4 {
                    // Zap the first pool five times; from the pillar pour oil on the second;
                    // zap the wet plank until it catches; watch the grass grow back and the
                    // lightning strike; blast the bank from the pool at its foot; pour acid on
                    // the floor beside the cup; then wait for the powder and the oil to have
                    // had their time.
                    let next = |bot: &mut Bot| (bot.cur_stage, bot.cur_at) = (bot.cur_stage + 1, tick);
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    let px = (CUR_X as u32 + PLANK.0, CUR_X as u32 + PLANK.1);
                    let c = g.current;
                    // Stand still, pressing the tool key until the tool is `tool`.
                    let want = |bot: &mut Bot, tool: Tool, press: &mut Option<Key>| {
                        if TOOLS[g.tool] == tool {
                            next(bot);
                        } else if !h.engine.input.key_down(Key::Q) {
                            *press = Some(Key::Q);
                        }
                    };
                    // Past `at`, from the exhibit's left edge: stop, and once on the ground go on.
                    let past = |at: f32| x >= CUR_X + at;
                    match self.cur_stage {
                        0 if past(POOL_A.0 as f32 - 9.0) => {
                            walk = false;
                            if on_ground {
                                want(self, Tool::Zap, &mut press);
                            }
                        }
                        3 | 5 | 9 | 12 => {
                            walk = false;
                            let tool = match self.cur_stage {
                                3 => Tool::Oil,
                                5 => Tool::Zap,
                                9 => Tool::Blast,
                                _ => Tool::Acid,
                            };
                            want(self, tool, &mut press);
                        }
                        1 => {
                            walk = false;
                            if (tick - self.cur_at).is_multiple_of(8) && tick < self.cur_at + 40 {
                                press = Some(Key::K);
                            }
                            if tick > self.cur_at + 60 {
                                next(self);
                            }
                        }
                        // On the pillar between the pools, or past it in the second pool.
                        2 if past(POOL_A.1 as f32 + 1.0) => {
                            walk = false;
                            if on_ground {
                                next(self);
                            }
                        }
                        4 => {
                            walk = false;
                            h.engine.input.set_key(Key::K, tick < self.cur_at + 30);
                            if tick > self.cur_at + 31 {
                                next(self);
                            }
                        }
                        6 if past(PLANK.0 as f32 - 7.0) => {
                            walk = false;
                            if on_ground {
                                next(self);
                            }
                        }
                        7 => {
                            walk = false;
                            let alight = count_in(h, Material::Fire, px, (PLANK_TOP - 6, FLOOR)) >= 8;
                            if !alight && (tick - self.cur_at).is_multiple_of(5) {
                                press = Some(Key::K);
                            }
                            if alight || tick > self.cur_at + 600 {
                                next(self);
                            }
                        }
                        8 => {
                            walk = false;
                            let regrown = c.burnt_at.is_some() && grass_regrown(h);
                            if (regrown && c.struck_at.is_some_and(|at| tick > at + 60)) || tick > self.cur_at + 2000 {
                                next(self);
                            }
                        }
                        // In the pool at the bank's foot: blast where the water meets the sand.
                        10 if past(BANK_POOL.1 as f32 - 10.0) => {
                            walk = false;
                            if on_ground {
                                press = Some(Key::K);
                                next(self);
                            }
                        }
                        11 => {
                            walk = false;
                            if tick > self.cur_at + 40 {
                                next(self);
                            }
                        }
                        // Beside the cup: acid on the floor, the cup's glass beside it.
                        13 if past(CUP.0 as f32 - 19.0) => {
                            walk = false;
                            if on_ground {
                                next(self);
                            }
                        }
                        14 => {
                            walk = false;
                            h.engine.input.set_key(Key::K, tick < self.cur_at + 25);
                            let waited = |at: Option<u64>, n: u64| at.is_some_and(|at| tick > at + n);
                            if (tick > self.cur_at + 150 && waited(c.powder_at, 60) && waited(c.doused_at, 60)) || tick > self.cur_at + 1500 {
                                next(self);
                            }
                        }
                        _ => {}
                    }
                }
                if g.room == BUOY {
                    // Wait on the left floor until the crate, the stone and the log have come to
                    // rest, drop them again and wait for that; then walk into the first pit, dive
                    // to the bottom, and swim up and across, holding the jump key to stroke while
                    // the head is under and pressing it afresh at the far side with the head out.
                    // The second pit is swum across the same way.
                    let next = |bot: &mut Bot| (bot.buoy_stage, bot.buoy_at) = (bot.buoy_stage + 1, tick);
                    let (b, xr) = (g.buoyancy, x - BUOY_X);
                    let (depth, height, on_ground) = player.map_or((0, 10.0, false), |a| (a.contact.depth, a.height, a.on_ground));
                    let head_under = depth as f32 >= height;
                    // Across a pit: stroke while the head is under; near the far edge, with the
                    // head out, press afresh every other tick, so that each press is a jump.
                    let across = |edge: u32| Some(head_under || (depth > 0 && xr > edge as f32 - 8.0 && tick % 2 == 0));
                    match self.buoy_stage {
                        0 if xr > 40.0 => next(self),
                        1 => {
                            walk = false;
                            if b.set_at.is_some_and(|at| tick > at + 230) {
                                press = Some(Key::F);
                                next(self);
                            }
                        }
                        2 => {
                            walk = false;
                            if b.dropped_at.is_some_and(|at| tick > at + 230) {
                                next(self);
                            }
                        }
                        3 if depth > 0 => next(self),
                        4 => {
                            (walk, dive) = (false, true);
                            if depth as f32 >= height + 10.0 || on_ground {
                                next(self);
                            }
                        }
                        5 => {
                            swim_space = across(WATER_PIT.1);
                            if depth == 0 && on_ground && xr > WATER_PIT.1 as f32 + 4.0 {
                                next(self);
                            }
                        }
                        6 if depth > 0 => next(self),
                        7 => {
                            swim_space = across(OIL_PIT.1);
                            if depth == 0 && on_ground && xr > OIL_PIT.1 as f32 + 4.0 {
                                next(self);
                            }
                        }
                        _ => {}
                    }
                }
                if g.room == REWIND {
                    // Walk off the edge into the pit and stand a while; hold the rewind key until
                    // the player is back before the edge; jump the pit. Stand on the plate, then
                    // walk to the gate, which shuts behind: stand at it a while. Hold the rewind
                    // key back to before the plate, which leaves an echo of the player standing on
                    // it; walk to the gate again, which stays open, and on through the bubble.
                    // Timed in frames, since the tick goes back with each rewind.
                    let (xr, y, on_ground) = (x - REWIND_X, player.map_or(0.0, |a| a.pos.y), player.is_some_and(|a| a.on_ground));
                    let since = self.frames - self.rewind_at;
                    let mut done = false;
                    match self.rewind_stage {
                        0 => {
                            walk = !(y > FLOOR as f32 + 12.0 && on_ground);
                            done = !walk;
                        }
                        1 => {
                            walk = false;
                            done = since >= 40;
                        }
                        2 => {
                            walk = false;
                            done = xr < REWIND_PIT.0 as f32 - 14.0;
                            hold_rewind = !done;
                        }
                        3 => {
                            hop = on_ground && xr >= REWIND_PIT.0 as f32 - 4.0 && xr < REWIND_PIT.0 as f32;
                            done = on_ground && xr > REWIND_PIT.1 as f32 + 3.0;
                        }
                        4 => {
                            walk = xr < PLATE as f32;
                            done = !walk && on_ground;
                        }
                        5 => {
                            walk = false;
                            done = since >= 50;
                        }
                        6 => {
                            walk = xr < GATE.0 as f32 - 8.0;
                            done = !walk;
                        }
                        7 => {
                            walk = false;
                            done = since >= 20;
                        }
                        8 => {
                            walk = false;
                            done = xr < PLATE as f32 - 30.0;
                            hold_rewind = !done;
                        }
                        9 => {
                            walk = xr < GATE.0 as f32 - 8.0 || g.rewind.gate_open;
                            done = xr > GATE.1 as f32 + 6.0;
                        }
                        _ => {}
                    }
                    if done {
                        (self.rewind_stage, self.rewind_at) = (self.rewind_stage + 1, self.frames);
                    }
                }
                if g.room == 5 {
                    // The steps of `WEATHER_STEPS`, one after another.
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    let step = WEATHER_STEPS.get(self.weather_stage as usize).copied();
                    let done = match step {
                        Some(WeatherStep::Stop(at)) => {
                            walk = x < WEATHER_X + at;
                            !walk && on_ground
                        }
                        Some(WeatherStep::Wait(ticks)) => {
                            walk = false;
                            tick >= self.weather_at + ticks
                        }
                        Some(WeatherStep::Press(key)) => {
                            (walk, press) = (false, Some(key));
                            true
                        }
                        None => false,
                    };
                    if done {
                        (self.weather_stage, self.weather_at) = (self.weather_stage + 1, tick);
                    }
                }
                let timing = (1..TIME_STEPS.len()).contains(&(self.time_stage as usize));
                if g.room == 6 || timing {
                    // The steps of `TIME_STEPS`, one after another; frames, not ticks, since the
                    // game is paused while it is scrubbed back and after the replay. Once begun
                    // they go on wherever the rewind shows the player.
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    // Frames since this step began, counting this one: 1 on its first frame.
                    let since = self.frames - self.time_at;
                    let done = match TIME_STEPS.get(self.time_stage as usize).copied() {
                        Some(TimeStep::Stop(at)) => {
                            walk = x < TIME_X + at;
                            !walk && on_ground
                        }
                        Some(TimeStep::Hold(tool)) => {
                            walk = false;
                            if TOOLS[g.tool] != tool && !h.engine.input.key_down(Key::Q) {
                                press = Some(Key::Q);
                            }
                            TOOLS[g.tool] == tool
                        }
                        Some(TimeStep::Press(key)) => {
                            (walk, press) = (false, Some(key));
                            true
                        }
                        Some(TimeStep::Wait(frames)) => {
                            walk = false;
                            since >= frames
                        }
                        Some(TimeStep::Mark) => {
                            walk = false;
                            self.mark = Some((state_hash(h), tick));
                            true
                        }
                        Some(TimeStep::Rewind(frames)) => {
                            walk = false;
                            let held = since < frames;
                            h.engine.input.set_key(Key::F9, held);
                            h.engine.input.set_key(Key::Shift, held);
                            !held
                        }
                        Some(TimeStep::Replay) => {
                            walk = false;
                            if since == 1 {
                                press = Some(Key::F11);
                            }
                            since > 2 && !h.engine.replaying() && h.engine.timeline.controls.paused
                        }
                        Some(TimeStep::Check) => {
                            self.rewind_matched = Some(self.mark == Some((state_hash(h), tick)));
                            true
                        }
                        Some(TimeStep::Resume) => {
                            resume = true;
                            true
                        }
                        Some(TimeStep::Click(_)) | None => false,
                    };
                    if done {
                        (self.time_stage, self.time_at) = (self.time_stage + 1, self.frames);
                    }
                }
                if g.room == 0 {
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    let since = self.frames - self.light_at;
                    let done = match LIGHT_STEPS.get(self.light_stage as usize).copied() {
                        Some(TimeStep::Stop(at)) => {
                            walk = x < at;
                            !walk && on_ground
                        }
                        Some(TimeStep::Click(button)) => {
                            walk = false;
                            h.engine.input.set_mouse_button(button, true);
                            self.clicked = Some(button);
                            true
                        }
                        Some(TimeStep::Press(key)) => {
                            (walk, press) = (false, Some(key));
                            true
                        }
                        Some(TimeStep::Wait(frames)) => {
                            walk = false;
                            since >= frames
                        }
                        _ => false,
                    };
                    if done {
                        (self.light_stage, self.light_at) = (self.light_stage + 1, self.frames);
                    }
                }
                if g.room == BURN {
                    // The steps of `BURN_STEPS`: into the pen, the torch in hand, light the
                    // first patch, and wait while the fire goes from slime to slime and the
                    // pool puts them out.
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    let since = self.frames - self.burn_at;
                    let done = match BURN_STEPS.get(self.burn_stage as usize).copied() {
                        Some(TimeStep::Stop(at)) => {
                            walk = x < BURN_X + at;
                            !walk && on_ground
                        }
                        Some(TimeStep::Hold(tool)) => {
                            walk = false;
                            if TOOLS[g.tool] != tool && !h.engine.input.key_down(Key::Q) {
                                press = Some(Key::Q);
                            }
                            TOOLS[g.tool] == tool
                        }
                        Some(TimeStep::Press(key)) => {
                            (walk, press) = (false, Some(key));
                            true
                        }
                        Some(TimeStep::Wait(frames)) => {
                            walk = false;
                            since >= frames || (g.burning.put_out >= 3 && since > 60)
                        }
                        _ => false,
                    };
                    if done {
                        (self.burn_stage, self.burn_at) = (self.burn_stage + 1, self.frames);
                    }
                }
                if g.room == TILES {
                    // Stand in the smoke a while, past the brazier, then go on.
                    if x >= TILES_X + SMOKE_AT + 30.0 && self.smoke_from.is_none_or(|at| self.frames < at + SMOKE_WAIT) {
                        walk = false;
                        self.smoke_from.get_or_insert(self.frames);
                    }
                }
                if g.room == DAY {
                    // Stand by the first stone and watch the sun go down, until the night's
                    // searchlight has swept a while.
                    let night = h.engine.weather.time_of_day().is_some_and(|t| t >= DAY_NIGHT_AT + 0.02);
                    if x >= DAY_X + STONES[0] - 20.0 && !night {
                        walk = false;
                    }
                }
                if g.room == FINALE {
                    // The steps of `FINALE_STEPS`: up the hill, through the fort's wall with a
                    // blast, to the beacon, and on out.
                    let on_ground = player.is_some_and(|a| a.on_ground);
                    let since = self.frames - self.finale_at;
                    let done = match FINALE_STEPS.get(self.finale_stage as usize).copied() {
                        Some(TimeStep::Stop(at)) => {
                            walk = x < FINALE_X + at;
                            !walk && on_ground
                        }
                        Some(TimeStep::Hold(tool)) => {
                            walk = false;
                            if TOOLS[g.tool] != tool && !h.engine.input.key_down(Key::Q) {
                                press = Some(Key::Q);
                            }
                            TOOLS[g.tool] == tool
                        }
                        Some(TimeStep::Press(key)) => {
                            (walk, press) = (false, Some(key));
                            true
                        }
                        Some(TimeStep::Wait(frames)) => {
                            walk = false;
                            since >= frames
                        }
                        _ => false,
                    };
                    if done {
                        (self.finale_stage, self.finale_at) = (self.finale_stage + 1, self.frames);
                    }
                }
                let input = &mut h.engine.input;
                if g.room == 1 {
                    if g.shattered == 0 && x >= STATUE.x - 14.0 {
                        (walk, press) = (false, Some(Key::J));
                    } else if g.shattered > 0 && g.mended == 0 {
                        walk = false;
                        if !g.slow && g.statue == Statue::Broken {
                            press = Some(Key::T);
                        }
                    } else if g.slow {
                        (walk, press) = (false, Some(Key::T));
                    } else if g.dummy_hits == 0 && x >= DUMMY.x - 14.0 {
                        (walk, press) = (false, Some(Key::J));
                    } else if g.dummy_hits > 0 && g.dummy_doused == 0 {
                        // Light the dummy with the torch, let it burn for a second and a half,
                        // then pour water on it until it goes out.
                        walk = false;
                        let tool = if g.dummy_lit == 0 { Tool::Torch } else { Tool::Water };
                        let ready = g.dummy_lit == 0 || g.dummy_burn.ticks >= 90;
                        if TOOLS[g.tool] != tool {
                            if !input.key_down(Key::Q) {
                                press = Some(Key::Q);
                            }
                        } else if ready && !input.key_down(Key::K) {
                            press = Some(Key::K);
                        }
                    } else if g.dummy_doused > 0 && TOOLS[g.tool] != Tool::Torch {
                        // Back to the torch, which the next exhibit starts with.
                        walk = false;
                        if !input.key_down(Key::Q) {
                            press = Some(Key::Q);
                        }
                    } else if g.dummy_hits > 0 && g.dashes == 0 && x >= DUMMY.x + 6.0 {
                        press = Some(Key::Shift);
                    }
                }
                if let Some(key) = press {
                    input.set_key(key, true);
                    self.pressed = Some(key);
                }
                // Stuck against something: jump, letting go every few ticks so that each try is
                // a fresh press.
                let stuck = player.is_some_and(|a| a.hit_wall && a.on_ground);
                // In the fort's blasted doorway, matter the blast threw can be left standing in
                // the player's way; a jump there lands on the roof, so it blasts again instead,
                // the blast still in hand.
                let in_doorway = g.room == FINALE && self.finale_stage == 4;
                input.set_key(Key::D, walk || swim_space.is_some());
                input.set_key(Key::S, dive);
                input.set_key(Key::Space, swim_space.unwrap_or(hop || walk && stuck && !in_doorway && tick % 6 < 3));
                input.set_key(Key::Z, hold_rewind);
                if walk && stuck && in_doorway && self.pressed.is_none() && tick % 30 == 0 {
                    input.set_key(Key::K, true);
                    self.pressed = Some(Key::K);
                }
            }
        }
        if resume {
            h.engine.resume();
        }
    }
}

/// The heat-and-change exhibit's pictures, one for each of rows 9 to 17 of the elements' list.
pub const HEAT_SHOTS: [&str; 9] = ["steam_under_a_cold_ceiling", "lava_meets_water", "wood_beside_lava", "ice_near_heat", "water_in_the_cold", "metal_bar_heated_at_one_end", "sand_in_great_heat", "water_poured_on_dirt", "rain_on_a_field"];

/// The current-and-growth exhibit's pictures: one for each of rows 18 to 29 of the elements'
/// list, and more for a row that changes: the glass the strike left, the burnt ground before
/// the grass grows back on it, the buoy in water before the oil, the water thrown on the
/// burning oil, and the bank after the blast has settled.
pub const CURRENT_SHOTS: [&str; 17] = [
    "current_into_a_pool",
    "a_second_pool_stays_dead",
    "a_metal_fence_dipped_in_the_pool",
    "current_through_wet_wood",
    "lightning_hits_sand",
    "lightning_glass",
    "damp_dirt_burnt",
    "damp_dirt_grows_grass",
    "oil_on_water",
    "water_sinks_under_oil",
    "acid_on_rock",
    "a_trail_of_powder",
    "a_blast_in_a_sand_bank",
    "a_blast_in_a_sand_bank_settled",
    "an_actor_in_live_water",
    "an_actor_floats_in_water",
    "an_actor_floats_lower_in_oil",
];

/// How long the snow falls, in ticks.
const SNOWFALL: u64 = 480;
/// How long the clear weather after the snow waits, in ticks, for the warmth to melt it.
const THAW: u64 = 1200;

/// A step of the bot's way through the weather exhibit.
#[derive(Clone, Copy)]
enum WeatherStep {
    /// Walk until this far from the exhibit's left edge, and stand.
    Stop(f32),
    Wait(u64),
    Press(Key),
}

/// The bot's way through the weather and sound exhibit: stand by the hut in clear weather;
/// turn night on, and the weather on through cloud to rain, and stand under the lamp while
/// the ground is wet; on to a storm, and call lightning down near the hut; then the cold,
/// in the day, and a snowfall for `SNOWFALL` ticks; then clear, and a wait for the thaw; then
/// stand and listen in the open field, in the cave, and beside the waterfall.
const WEATHER_STEPS: [WeatherStep; 22] = {
    use WeatherStep::*;
    [
        Stop(44.0),
        Wait(40),
        Press(Key::N),
        Press(Key::V),
        Wait(6),
        Press(Key::V),
        Wait(150),
        Press(Key::V),
        Wait(90),
        Press(Key::L),
        Wait(60),
        Press(Key::V),
        Press(Key::N),
        Wait(SNOWFALL),
        Press(Key::V),
        Wait(THAW),
        // Then the sound: listen in the open field, in the cave, and beside the waterfall.
        Stop(150.0),
        Wait(90),
        Stop(248.0),
        Wait(150),
        Stop(296.0),
        Wait(60),
    ]
};

/// A step of the bot's way through the time exhibit.
#[derive(Clone, Copy)]
enum TimeStep {
    /// Walk until this far from the exhibit's left edge, and stand.
    Stop(f32),
    /// Change tools until this one is in hand.
    Hold(Tool),
    Press(Key),
    /// Click a mouse button.
    Click(MouseButton),
    /// Wait this many frames.
    Wait(u64),
    /// Note the state hash and the tick, to come back to.
    Mark,
    /// Hold the rewind key, fast, for this many frames: five ticks a frame.
    Rewind(u64),
    /// Press the replay key and wait until the replay has run out.
    Replay,
    /// Compare the state with the one marked.
    Check,
    /// Go on from here, as the go-on key does.
    Resume,
}

/// How many frames the bot holds the rewind key: 64 frames, 320 ticks, back past the fire
/// to while it stood waiting by the woodpile.
pub const REWIND_FRAMES: u64 = 64;

/// The bot's way through the time exhibit: stand a while by the woodpile, light it, blast the block, call
/// lightning down on the spire; wait; pause, so that the state it notes is the one the
/// rewind starts from; hold the rewind key back past all three, press replay, and see that
/// the replay comes back to the same state; then go on. The scripted
/// run's own recording of its input is what the replay plays, and the engine keeps it whole.
const TIME_STEPS: [TimeStep; 18] = {
    use TimeStep::*;
    [
        Stop(WOODPILE.0 as f32 - 12.0),
        Wait(90),
        Hold(Tool::Torch),
        Press(Key::K),
        Wait(40),
        Stop(BLOCK.0 as f32 - 12.0),
        Hold(Tool::Blast),
        Press(Key::K),
        Wait(40),
        Stop(TIME_SHELF.0 as f32 - 6.0),
        Press(Key::L),
        Wait(90),
        Press(Key::F5),
        Mark,
        Rewind(REWIND_FRAMES),
        Replay,
        Check,
        Resume,
    ]
};

/// The bot's way through the light exhibit: up to the boulder, and dig it with the right
/// mouse button, the mouse doing what the dig key does; then open the pause screen, wait,
/// and close it.
/// The pictures of the tiles-and-smoke exhibit: the animated tiles on two
/// frames, a frame of their animation apart; the parallax layer with the camera at each end of
/// its pan; and the smoke parting round the player.
pub const TILE_SHOTS: [&str; 5] = ["animated_tiles_a", "animated_tiles_b", "parallax_camera_left", "parallax_camera_right", "smoke_parts_round_the_player"];
/// The frames the bot stands in the smoke.
const SMOKE_WAIT: u64 = 150;

/// The pictures of the day-and-night exhibit, and the times of day they
/// are taken at: the low sun, the sun just under the horizon with the lamps coming on, and
/// the night with the searchlight.
pub const DAY_SHOTS: [(&str, f32); 3] = [("low_sun", 0.715), ("nightfall", 0.765), ("spot_lights_at_night", DAY_NIGHT_AT)];
pub const DAY_NIGHT_AT: f32 = 0.83;

/// The pictures of the burning exhibit.
/// The buoyancy exhibit's checks, each a moment of the scripted run at which what the rule says
/// is true of the actors, and a picture of it.
pub const BUOY_SHOTS: [&str; 9] = [
    "a_crate_lighter_than_water_floats_on_it",
    "a_stone_denser_than_water_sinks_slowly",
    "a_stone_denser_than_water_rests_on_the_bottom",
    "a_log_across_oil_and_water_rests_between_the_two",
    "a_splash_is_reported_when_something_falls_in",
    "depth_says_the_head_is_under",
    "the_player_cannot_jump_while_the_head_is_under",
    "the_player_jumps_out_at_the_surface",
    "the_splash_sound_is_on_only_in_this_exhibit",
];

/// The rewind exhibit's pictures: the player in the pit; time held going back; the player back
/// before the edge; the gate open on the player's weight and shut when it leaves; the echo on the
/// plate with the player in the open gate; and the player in the slow bubble under the sand and
/// the fire.
pub const REWIND_SHOTS: [&str; 7] = [
    "a_fall_into_the_pit",
    "time_held_going_back",
    "rewound_to_before_the_fall",
    "the_plate_opens_the_gate",
    "the_gate_shuts_when_the_plate_is_left",
    "the_echo_holds_the_gate_open",
    "the_slow_bubble_over_sand_and_fire",
];

/// The light exhibit's two pictures of the lava and the waterfall cycling, and how many ticks
/// into the exhibit each is taken: 30 ticks apart, three steps of the lava and four of the fall.
pub const CYCLE_SHOTS: [(&str, u64); 2] = [("lava_and_waterfall_cycling_a", 20), ("lava_and_waterfall_cycling_b", 50)];

/// How many pixels of the lava fall and of the waterfall differ between the two pictures.
fn cycled_pixels(a: &[u8], b: &[u8], width: u32) -> (usize, usize) {
    let scale = (width / W).max(1) as usize;
    let differing = |boxed: ((u32, u32), (u32, u32))| {
        (boxed.1.0 as usize * scale..boxed.1.1 as usize * scale)
            .flat_map(|y| (boxed.0.0 as usize * scale..boxed.0.1 as usize * scale).map(move |x| (y * width as usize + x) * 4))
            .filter(|&i| a[i..i + 3] != b[i..i + 3])
            .count()
    };
    (differing(LAVA_FALL), differing(FALL))
}

pub const BURN_SHOTS: [&str; 3] = ["enemy_catches", "fire_spreads", "put_out"];

/// The pictures of the sprites exhibit.
pub const SPRITE_SHOTS: [&str; 5] = ["outline", "palette_swap", "silhouette", "wobble", "transform"];

/// The pictures of the screens between the exhibits.
pub const SCREEN_SHOTS: [&str; 3] = ["transition_into_the_exhibits", "transition_to_the_end", "pause"];

const LIGHT_STEPS: [TimeStep; 9] = {
    use TimeStep::*;
    [Stop(BOULDER.0 as f32 - 13.0), Click(MouseButton::Right), Wait(12), Click(MouseButton::Right), Wait(20), Press(Key::P), Wait(24), Press(Key::P), Wait(10)]
};

/// The bot's way through the burning exhibit: over the pen's wall onto the first patch, the
/// torch in hand, light the grass ahead, and wait for the fire to go round and out.
const BURN_STEPS: [TimeStep; 4] = {
    use TimeStep::*;
    [Stop(PEN.0 as f32 + 10.0), Hold(Tool::Torch), Press(Key::K), Wait(900)]
};

/// The bot's way through the finale: up the hill to the fort, the blast in hand from the
/// time exhibit; blast a way through the front wall; up to the beacon, which lights; then on
/// to the way out.
const FINALE_STEPS: [TimeStep; 7] = {
    use TimeStep::*;
    [
        Stop(FORT_FRONT.0 as f32 - 15.0),
        Hold(Tool::Blast),
        Press(Key::K),
        Wait(40),
        Stop(BEACON.x - FINALE_X - 1.0),
        Wait(60),
        Stop(HILL_END as f32),
    ]
};

/// The finale's pictures: the storm over the hill as the player comes in, the fort's wall
/// blasted through, and the beacon lit.
pub const FINALE_SHOTS: [&str; 4] = ["storm_over_the_hill", "blast_parts_the_rain", "wall_blasted", "beacon_lit"];

/// The weather and sound exhibit's pictures: clear, rain at night under the lamp, wet ground
/// that mirrors, and a storm with a strike and its impact frame; the player in the cave, and
/// beside the waterfall.
pub const WEATHER_SHOTS: [&str; 10] = ["clear", "rain_at_night_under_the_lamp", "wet_ground_mirrors", "storm_strike", "impact_frame", "run_off_and_debris", "thunder_you_can_see", "snow_piled", "sound_cave", "sound_waterfall"];

/// The time exhibit's pictures: the hoppers, scripted actors; the room after the fire, the
/// blast and the strike; while it is scrubbed back; rewound to before them; and after the
/// replay, the same again.
pub const TIME_SHOTS: [&str; 5] = ["hoppers", "before_rewind", "scrubbing_back", "rewound", "replayed"];

/// What the scripted run did.
#[derive(Debug)]
pub struct RunReport {
    pub ended_at: u64,
    pub exhibits: usize,
    pub dummy_hits: u32,
    pub dashes: u32,
    pub shattered: u32,
    pub mended: u32,
    /// The tools used, by name.
    pub tools: Vec<&'static str>,
    /// How often the current-and-growth exhibit's slime was told it was shocked.
    pub shocks: u32,
    /// What was heard in the sound exhibit.
    pub heard: Heard,
    /// Whether the rewind in the time exhibit replayed to the state it left.
    pub rewind_matched: bool,
    /// Whether the finale's beacon was lit.
    pub beacon_lit: bool,
    /// The rewind exhibit: held rewinds, echoes made, whether the echo held the gate open with
    /// the player in it, and the ticks the player spent in the slow bubble.
    pub rewinds: u32,
    pub echoes: u32,
    pub echo_held_gate: bool,
    pub slowed_ticks: u32,
    /// The frame times in each exhibit.
    pub frames: FrameTimes,
    /// How often the pause screen was opened.
    pub pauses: u32,
    /// The pixels of the lava fall and of the waterfall that differ between the light exhibit's
    /// two pictures of them cycling.
    pub cycled: (usize, usize),
    /// The pixels of snow that lay in the weather exhibit after the snowfall.
    pub snow_laid: usize,
    /// The most material sounds playing at once in the elements' rooms.
    pub element_voices: usize,
}

/// How long the scripted run's frames took in each exhibit, on the CPU, a tick and the
/// recording of its frame, with the time controls on and the sound mixed, and the mean GPU
/// time of all passes: to see that every exhibit holds 60 frames a second.
#[derive(Debug, Default)]
pub struct FrameTimes {
    /// For each exhibit: frames, their sum and the worst, in milliseconds, and the mean GPU
    /// time of all passes in the frames measured there.
    pub rooms: [(u32, f64, f64, f32); 14],
    room: Option<usize>,
}

impl FrameTimes {
    fn add(&mut self, h: &mut HeadlessGame<Showcase>, ms: f64) {
        let g = &h.engine.game;
        if g.phase != Phase::Play {
            return;
        }
        if self.room != Some(g.room) {
            self.finish(h);
            self.room = Some(h.engine.game.room);
            h.engine.renderer.gpu_times.reset();
        }
        let r = &mut self.rooms[h.engine.game.room];
        (r.0, r.1, r.2) = (r.0 + 1, r.1 + ms, r.2.max(ms));
    }

    /// Takes the GPU time of the exhibit being measured.
    fn finish(&mut self, h: &mut HeadlessGame<Showcase>) {
        if let Some(room) = self.room {
            h.engine.renderer.flush_gpu_times();
            self.rooms[room].3 = h.engine.renderer.gpu_times.mean_total_ms();
        }
    }

    /// One line an exhibit: the mean and worst frame on the CPU, the GPU's mean, and whether
    /// the worst frame fits in a sixtieth of a second.
    pub fn report(&self) -> String {
        let mut out = String::from("Frame times in the scripted run, release build, at R1 (320 by 180), the time controls on and the sound mixed; the picture saves are not counted.\n");
        for (k, &(n, sum, worst, gpu)) in self.rooms.iter().enumerate() {
            let mean = sum / n.max(1) as f64;
            out += &format!("{:<26} {n:5} frames  CPU mean {mean:6.2} ms, worst {worst:6.2} ms  GPU mean {gpu:5.3} ms  {}\n", EXHIBITS[k].0.to_lowercase(), if worst + (gpu as f64) < 1000.0 / 60.0 { "holds 60 frames a second" } else { "DOES NOT hold 60 frames a second" });
        }
        out
    }

    /// Whether every exhibit's worst frame, CPU and GPU together, fits in a sixtieth of a second.
    pub fn all_hold_60(&self) -> bool {
        self.rooms.iter().all(|&(n, _, worst, gpu)| n > 0 && worst + (gpu as f64) < 1000.0 / 60.0)
    }
}

/// The features the showcase must show, each with the picture of the
/// scripted run (or of the light exhibit's own run) that shows it. `feature_pictures` copies
/// each to `feature_<name>.png`. Sound cannot be a picture: its features have the picture of
/// where the sound plays, and the sound log, `showcase_sound_log.txt`, has what was heard.
pub const FEATURES: [(&str, &str); 69] = [
    // Light.
    ("light_gi_from_glowing_terrain", "showcase_light_gi_on"),
    ("light_gi_from_glowing_tiles", "showcase_light_gi_on"),
    ("light_gi_from_sprites", "showcase_light_gi_on"),
    ("light_gi_from_particles", "showcase_light_gi_on"),
    ("light_gi_coloured_bounce", "showcase_light_gi_on"),
    ("light_point_lights_with_soft_shadows", "showcase_light_gi_off"),
    ("light_emissive_pixels_and_bloom", "showcase_finale_beacon_lit"),
    ("light_ramp_aware_lighting", "showcase_light_ramps_on"),
    ("light_stable_dither", "showcase_light_dither_held_changes"),
    ("light_palette_quantizer", "showcase_weather_impact_frame"),
    // Feel.
    ("feel_a_hit_in_one_call", "showcase_feel_hit"),
    ("feel_time_scale_and_slow_motion", "showcase_feel_slow_motion"),
    ("feel_trails_and_afterimages", "showcase_feel_dash_trail"),
    ("feel_shatter_and_assemble", "showcase_feel_assemble"),
    ("feel_heat_haze", "showcase_feel_heat_haze"),
    // World: the rows of the elements' list each have their own picture,
    // showcase_world_<row>.png.
    ("world_digging", "showcase_light_digging"),
    ("world_carving", "showcase_world_a_blast_in_a_sand_bank"),
    ("world_scorching", "showcase_time_before_rewind"),
    ("world_sand", "showcase_world_a_blast_in_a_sand_bank_settled"),
    ("world_water", "showcase_world_water_poured_on_dirt"),
    ("world_fire", "showcase_world_fire_in_the_wind"),
    ("world_heat", "showcase_world_lava_meets_water"),
    ("world_smoke_and_steam", "showcase_world_open_hut_smoke"),
    ("world_moisture_and_mud", "showcase_world_water_poured_on_dirt"),
    ("world_electricity", "showcase_world_a_metal_fence_dipped_in_the_pool"),
    ("world_growth", "showcase_world_damp_dirt_grows_grass"),
    ("world_oil", "showcase_world_oil_on_water"),
    ("world_acid", "showcase_world_acid_on_rock"),
    ("world_explosions_and_thrown_matter", "showcase_world_a_blast_in_a_sand_bank"),
    // Weather.
    ("weather_rain_lit_by_lamps", "showcase_weather_rain_at_night_under_the_lamp"),
    ("weather_impact_frames", "showcase_weather_impact_frame"),
    ("weather_rain_in_sheets", "showcase_finale_storm_over_the_hill"),
    ("weather_shockwaves_part_the_rain", "showcase_finale_blast_parts_the_rain"),
    ("weather_wet_ground_mirrors", "showcase_weather_wet_ground_mirrors"),
    ("weather_run_off_and_debris", "showcase_weather_run_off_and_debris"),
    ("weather_thunder_you_can_see", "showcase_weather_thunder_you_can_see"),
    ("weather_sway", "showcase_weather_clear"),
    // Sound: where it plays; the sound log says what was heard.
    ("sound_sounds_and_music", "showcase_weather_sound_cave"),
    ("sound_music_that_cross_fades_between_exhibits", "showcase_07_time_and_scripts"),
    ("sound_sounds_with_a_place", "showcase_weather_sound_waterfall"),
    ("sound_walls_that_muffle", "showcase_weather_sound_cave"),
    ("sound_reverb_from_the_size_of_the_room", "showcase_weather_sound_cave"),
    ("sound_rain_wind_and_thunder", "showcase_weather_storm_strike"),
    // Time and workflow.
    ("time_rewind_of_everything", "showcase_time_rewound"),
    ("time_controls_and_the_scrubber", "showcase_time_scrubbing_back"),
    ("time_input_recorded_and_replayed", "showcase_time_replayed"),
    ("time_lua_behaviours", "showcase_time_hoppers"),
    ("time_hot_reload_of_scripts", "showcase_time_hoppers"),
    ("time_hot_reload_of_art_and_maps_before", "showcase_reload_before"),
    ("time_hot_reload_of_art_and_maps_after", "showcase_reload_after"),
    // Tiles and smoke.
    ("tiles_animated_from_tiled", "showcase_tiles_animated_tiles_a"),
    ("tiles_parallax_layer", "showcase_tiles_parallax_camera_right"),
    ("fluid_smoke_parts_round_the_player", "showcase_tiles_smoke_parts_round_the_player"),
    // Day and night, and more kinds of light.
    ("light_low_sun_long_shadows", "showcase_day_low_sun"),
    ("light_nightfall", "showcase_day_nightfall"),
    ("light_spot_lights", "showcase_day_spot_lights_at_night"),
    // Enemies that burn.
    ("burning_enemy_catches_fire", "showcase_burning_enemy_catches"),
    ("burning_fire_spreads_between_enemies", "showcase_burning_fire_spreads"),
    ("burning_enemy_put_out", "showcase_burning_put_out"),
    // Sprites.
    ("sprites_outline", "showcase_sprites_outline"),
    ("sprites_palette_swap", "showcase_sprites_palette_swap"),
    ("sprites_silhouette", "showcase_sprites_silhouette"),
    ("sprites_wobble", "showcase_sprites_wobble"),
    ("sprites_transform", "showcase_sprites_transform"),
    // Input and tools.
    ("input_keyboard_mouse_and_gamepad", "showcase_00_title"),
    ("input_the_mouse_digs", "showcase_light_digging"),
    ("input_stats_overlay_with_gpu_time_per_pass", "showcase_light_stats"),
    ("input_buffer_inspector", "showcase_light_buffer_gi"),
    ("input_buffer_inspector_normals", "showcase_light_buffer_normal"),
];

/// Copies each feature's picture to `feature_<name>.png` in `dir`, where `run_headless` and
/// `light_pictures` saved them. Fails, naming it, if a picture is missing.
pub fn feature_pictures(dir: &str) -> Result<usize, String> {
    for (name, picture) in FEATURES {
        let from = format!("{dir}/{picture}.png");
        std::fs::copy(&from, format!("{dir}/feature_{name}.png")).map_err(|e| format!("feature {name}: {from}: {e}"))?;
    }
    Ok(FEATURES.len())
}

/// What the scripted run heard in the sound exhibit: the most reverb the room gave in the
/// open field and in the cave, and how muffled the waterfall was at its most from the field,
/// from the cave and beside it. The run's sound log has the rest.
#[derive(Debug, Default, Clone, Copy)]
pub struct Heard {
    pub field_reverb: f32,
    pub cave_reverb: f32,
    pub muffled_field: f32,
    pub muffled_cave: f32,
    pub muffled_beside: f32,
    music_room: Option<usize>,
    drips: u32,
}

impl Heard {
    /// Logs what this tick brought: music that started, and in the sound exhibit, every 15
    /// ticks and at every drip, where the player is, the room's reverb, and what is heard of
    /// the waterfall and the last drip; and notes the most of each in each place.
    fn listen(&mut self, h: &HeadlessGame<Showcase>, log: &mut Vec<String>) {
        let (g, audio, tick) = (&h.engine.game, &h.engine.audio, h.engine.time.tick);
        let s = g.sound;
        if s.music_room != self.music_room {
            self.music_room = s.music_room;
            if let Some(room) = s.music_room {
                log.push(format!("tick {tick:5}  music: the {} exhibit's loop starts, fading in over a second", EXHIBITS[room].0.to_lowercase()));
            }
        }
        // The sound exhibit is heard in clear weather: snow on the ground changes the room.
        if g.room != 5 || g.phase != Phase::Play || (g.weather.on && g.weather.state == SNOWING) {
            return;
        }
        let Some(x) = g.player.and_then(|id| h.engine.actors.get(id)).map(|a| a.pos.x - WEATHER_X) else { return };
        let place = match x {
            130.0..200.0 => "in the open field",
            _ if (CAVE.0 as f32..CAVE.1 as f32).contains(&x) => "in the cave",
            _ if x >= LEDGE.0 as f32 + 4.0 => "beside the waterfall",
            _ => "",
        };
        let (reverb, seconds) = audio.room_reverb();
        let muffled = s.waterfall.and_then(|id| audio.muffled(id)).unwrap_or(0.0);
        match place {
            "in the open field" => (self.field_reverb, self.muffled_field) = (self.field_reverb.max(reverb), self.muffled_field.max(muffled)),
            "in the cave" => (self.cave_reverb, self.muffled_cave) = (self.cave_reverb.max(reverb), self.muffled_cave.max(muffled)),
            "beside the waterfall" => self.muffled_beside = self.muffled_beside.max(muffled),
            _ => {}
        }
        let dripped = s.drips != self.drips;
        self.drips = s.drips;
        if place.is_empty() || !(tick.is_multiple_of(15) || dripped) {
            return;
        }
        let describe = |id: Option<VoiceId>| match id.and_then(|id| audio.heard_of(id).map(|heard| (heard, audio.muffled(id).unwrap_or(0.0)))) {
            Some((heard, m)) if heard.cutoff.is_finite() => format!("volume {:.2}, cut off above {:.0} Hz, muffled {:.2}", heard.volume, heard.cutoff, m),
            Some((heard, _)) => format!("volume {:.2}, not muffled", heard.volume),
            None => "not playing".to_string(),
        };
        let mut line = format!("tick {tick:5}  {place:<20}  reverb {reverb:.2} for {seconds:.2} s  waterfall: {}", describe(s.waterfall));
        if dripped {
            line += &format!("  drip: {}", describe(s.drip));
        }
        log.push(line);
    }
}

/// The scripted run: the bot plays from the title through every door to the end, with
/// its input recorded; then the recording is played back in a fresh game, which must reach
/// the end in the same tick with the same state. Saves a picture of the title, of each
/// exhibit as the player comes into it, and of the end screen.
pub fn run_headless(dir: &str) -> Result<RunReport, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (mut h, mut listening) = headless_listening()?;
    h.engine.record_input(20_000);
    let mut sound_log = Vec::new();
    let mut heard = Heard::default();
    let mut bot = Bot::default();
    let mut shown = 0;
    // The feel and fire-and-air exhibits' pictures, each taken the first time its moment comes.
    let mut feel_shots: Vec<&str> = Vec::new();
    let mut fire_shots: Vec<&str> = Vec::new();
    let mut grass_lit = None;
    let mut heat_shots: Vec<&str> = Vec::new();
    let mut field_lit = None;
    let mut poured_at = None;
    let mut cur_shots: Vec<&str> = Vec::new();
    let mut weather_shots: Vec<&str> = Vec::new();
    let mut snow_laid = 0;
    let mut cycle_shots: Vec<&str> = Vec::new();
    let mut cycle_frames: Vec<Vec<u8>> = Vec::new();
    let mut light_in: Option<u64> = None;
    let mut element_voices = 0;
    let mut time_shots: Vec<&str> = Vec::new();
    let mut finale_shots: Vec<&str> = Vec::new();
    let mut screen_shots: Vec<&str> = Vec::new();
    let mut sprite_shots: Vec<&str> = Vec::new();
    let mut burn_shots: Vec<&str> = Vec::new();
    let mut buoy_shots: Vec<&str> = Vec::new();
    let mut rewind_shots: Vec<&str> = Vec::new();
    let mut echo_door = false;
    let mut landed: [Option<u64>; 2] = [None; 2];
    let mut sand_from: Option<u64> = None;
    let mut last_room = 0;
    let mut day_shots: Vec<&str> = Vec::new();
    let mut tile_shots: Vec<&str> = Vec::new();
    let mut tiles_in: Option<u64> = None;
    let mut bed_burnt = false;
    h.render();
    h.save_output(format!("{dir}/showcase_00_title.png"))?;
    h.engine.renderer.settings.gpu_timings = true;
    let mut frames = FrameTimes::default();
    for _ in 0..20_000 {
        bot.drive(&mut h);
        let t0 = Instant::now();
        h.step();
        frames.add(&mut h, t0.elapsed().as_secs_f64() * 1000.0);
        listening.tick();
        heard.listen(&h, &mut sound_log);
        let g = &h.engine.game;
        if g.phase == Phase::Play && g.room >= shown && g.player.and_then(|id| h.engine.actors.get(id)).is_some_and(|a| a.pos.x > g.room as f32 * W as f32 + 60.0) {
            h.save_output(format!("{dir}/showcase_{:02}_{}.png", shown + 1, EXHIBITS[shown].0.to_lowercase().replace(' ', "_")))?;
            shown += 1;
        }
        let tick = h.engine.time.tick;
        let moments = [
            ("hit", g.hit_at.is_some_and(|at| tick == at + 1)),
            ("dash_trail", g.dash_left == DASH_TICKS / 2),
            ("slow_motion", g.slow && g.statue == Statue::Broken && tick >= g.statue_since + 12),
            ("assemble", g.statue == Statue::Mending && tick >= g.statue_since + MEND_TICKS / 2),
            ("heat_haze", g.mended > 0),
            ("dummy_burning", g.dummy_burn.burning() && g.dummy_burn.ticks == 60),
            ("dummy_put_out", g.dummy_doused > 0 && g.dummy_burn.charred + 20 == 300),
        ];
        for (name, now) in moments {
            if now && !feel_shots.contains(&name) {
                h.save_output(format!("{dir}/showcase_feel_{name}.png"))?;
                feel_shots.push(name);
            }
        }
        if g.room == 2 {
            let b = |x: (u32, u32), y: (u32, u32)| fire_box(x, y);
            let (dx, dy) = b(DRY_GRASS, (FLOOR - 3, FLOOR));
            let (wgx, wgy) = b(WET_GRASS, (FLOOR - 30, FLOOR));
            let (wx, wy) = b(WALL_WOOD, (FLOOR - WALL_HIGH, FLOOR));
            let (sx, sy) = b(SEALED.0, SEALED.1);
            let (cx, cy) = b((CRATE.0 - 16, CRATE.1 + 4), (FLOOR - 40, FLOOR));
            let burning_grass = count_in(&h, Material::BurningGrass, dx, dy) > 0;
            if burning_grass && grass_lit.is_none() {
                grass_lit = Some(tick);
            }
            let lit = g.fires_lit_at.unwrap_or(u64::MAX);
            let moments = [
                ("grass_catches", grass_lit.is_some_and(|at| tick == at + 8)),
                ("fire_in_the_wind", grass_lit.is_some_and(|at| tick == at + 40)),
                // Two pixels of steam at once: how much there is depends on when the fire
                // reaches the grass, and on the gusts then.
                ("wet_grass_steams", count_in(&h, Material::Steam, wgx, wgy) >= 2),
                ("wood_catches", count_in(&h, Material::Fire, wx, wy) > 3),
                ("fire_under_a_shelf", tick == lit.saturating_add(45)),
                ("open_hut_smoke", tick == lit.saturating_add(320)),
                ("sealed_room", tick > lit.saturating_add(60) && count_in(&h, Material::Fire, sx, sy) == 0),
                ("water_on_fire", count_in(&h, Material::Steam, cx, cy) > 3),
            ];
            for (name, now) in moments {
                if now && !fire_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_world_{name}.png"))?;
                    fire_shots.push(name);
                }
            }
        }
        if g.room == 3
            && let Some(set) = g.heat_set_at
        {
            let b = |x: (u32, u32), y: (u32, u32)| ((HEAT_X as u32 + x.0, HEAT_X as u32 + x.1), y);
            let (fx, fy) = b((FIELD.0, FIELD_WET), (FLOOR - 4, FLOOR));
            if field_lit.is_none() && count_in(&h, Material::BurningGrass, fx, fy) > 0 {
                field_lit = Some(tick);
            }
            let (bx, by) = b(BEAM.0, (BEAM.1.0 - 8, BEAM.1.1));
            let (dx, dy) = b(DIRT, (FLOOR - 12, FLOOR));
            let (px, py) = b(POND.0, POND.1);
            let since = |n: u64| tick == set + n;
            if poured_at.is_none() && bot.heat_stage >= 2 {
                poured_at = Some(tick);
            }
            let moments = [
                ("steam_under_a_cold_ceiling", since(30)),
                ("sand_in_great_heat", since(30)),
                ("lava_meets_water", since(60)),
                ("wood_beside_lava", tick > set + 100 && count_in(&h, Material::Fire, bx, by) > 3),
                ("ice_near_heat", since(400)),
                ("metal_bar_heated_at_one_end", since(500)),
                ("water_in_the_cold", tick > set + 850 && count_in(&h, Material::Ice, px, py) > 100),
                ("water_poured_on_dirt", poured_at.is_some_and(|at| tick > at + 90) && count_in(&h, Material::Mud, dx, dy) > 30),
                ("rain_on_a_field", field_lit.is_some_and(|at| tick == at + 120)),
            ];
            for (name, now) in moments {
                if now && !heat_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_world_{name}.png"))?;
                    heat_shots.push(name);
                }
            }
        }
        if g.room == 4 {
            let c = g.current;
            let o = CUR_X as u32;
            bed_burnt |= grass_burnt(&h);
            let fence_live = {
                let t = h.engine.world.terrain.as_ref().unwrap();
                t.fields.get(voidlith::world::fields::Field::Charge, (o + FENCE_END - 1) as i32, FENCE_Y as i32) > 0
            };
            let zapped = |n: u32| c.zaps == n && c.zapped_at.is_some_and(|at| tick == at + 1);
            let moments = [
                ("current_into_a_pool", zapped(1)),
                ("a_second_pool_stays_dead", zapped(3)),
                ("a_metal_fence_dipped_in_the_pool", c.zaps >= 2 && fence_live),
                ("an_actor_in_live_water", c.shocked_at.is_some_and(|at| tick == at + 2)),
                ("current_through_wet_wood", count_in(&h, Material::Fire, (o + PLANK.0, o + PLANK.1), (PLANK_TOP - 6, FLOOR)) >= 8),
                ("lightning_hits_sand", c.struck_at.is_some_and(|at| tick == at + 3)),
                ("lightning_glass", c.struck_at.is_some_and(|at| tick == at + 40)),
                ("damp_dirt_burnt", c.burnt_at.is_some_and(|at| tick == at + 20)),
                ("damp_dirt_grows_grass", bed_burnt && grass_regrown(&h)),
                ("an_actor_floats_in_water", c.set_at.is_some_and(|at| tick == at + 40)),
                ("an_actor_floats_lower_in_oil", c.oil_at.is_some_and(|at| tick == at + 15)),
                ("oil_on_water", c.oil_lit_at.is_some_and(|at| tick == at + 25)),
                ("water_sinks_under_oil", c.doused_at.is_some_and(|at| tick == at + 30)),
                ("a_trail_of_powder", c.powder_at.is_some_and(|at| tick == at + 3)),
                ("a_blast_in_a_sand_bank", c.blasted_at.is_some_and(|at| tick == at + 3)),
                ("a_blast_in_a_sand_bank_settled", c.blasted_at.is_some_and(|at| tick == at + 60)),
                ("acid_on_rock", c.acid_at.is_some_and(|at| tick == at + 80)),
            ];
            for (name, now) in moments {
                if now && !cur_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_world_{name}.png"))?;
                    cur_shots.push(name);
                }
            }
        }
        let splash_sound = h.engine.audio.materials.splash().is_some();
        // The sound follows the exhibit the player was in at the start of the tick.
        if splash_sound != (last_room == BUOY) {
            return Err(format!("at tick {tick} the splash sound was {} in exhibit {}", if splash_sound { "on" } else { "off" }, last_room + 1));
        }
        let materials_heard = h.engine.audio.materials.get(MaterialEvent::Burning).is_some();
        if materials_heard != ELEMENT_ROOMS.contains(&last_room) {
            return Err(format!("at tick {tick} the material sounds were {} in exhibit {}", if materials_heard { "on" } else { "off" }, last_room + 1));
        }
        last_room = g.room;
        if g.room == BUOY {
            let b = g.buoyancy;
            let actor = |k: usize| b.props[k].and_then(|id| h.engine.actors.get(id));
            if let (Some(crate_), Some(stone), Some(log)) = (actor(0), actor(1), actor(2)) {
                let player = g.player.and_then(|id| h.engine.actors.get(id));
                let since = tick.saturating_sub(b.dropped_at.unwrap_or(tick));
                let at_rest = |a: &Actor| a.vel.y.abs() < 0.05 && !a.on_ground;
                // How much slower than in the air the stone falls: half the speed it would have
                // fallen as far as it has, from where it was dropped.
                let air_speed = (2.0 * stone.gravity * (stone.pos.y - (FLOOR as f32 - PROPS[1].5)).max(0.0)).sqrt();
                let under = |a: &Actor, m: Material| a.contact.liquid_material == Some(m);
                let surfaced = |at: Option<u64>, n: u64| at.is_some_and(|at| tick == at + n);
                let moments = [
                    ("a_crate_lighter_than_water_floats_on_it", since >= 150 && at_rest(crate_) && under(crate_, Material::Water) && (0.5..=0.7).contains(&crate_.contact.liquid)),
                    ("a_stone_denser_than_water_sinks_slowly", (8..=14).contains(&stone.contact.depth) && !stone.on_ground && stone.vel.y > 0.0 && stone.vel.y < 0.5 * air_speed),
                    ("a_stone_denser_than_water_rests_on_the_bottom", surfaced(b.stone_rested_at, 10) && stone.on_ground && stone.pos.y == PIT_BOTTOM as f32 && stone.contact.depth >= 20),
                    (
                        "a_log_across_oil_and_water_rests_between_the_two",
                        since >= 150
                            && at_rest(log)
                            && (log.contact.displaced_density - PROPS[2].3).abs() < 4.0
                            && log.contact.liquid_drag > 0.13
                            && log.contact.liquid_drag < 0.24
                            && log.pos.y > FLOOR as f32 + PROPS[2].3 / 100.0 * PROPS[2].2 + 1.0
                            && log.pos.y < PIT_BOTTOM as f32 - 4.0,
                    ),
                    ("a_splash_is_reported_when_something_falls_in", b.splash_speed > 3.0 && surfaced(b.splash_at, 3)),
                    (
                        "depth_says_the_head_is_under",
                        player.is_some_and(|a| a.contact.depth as f32 >= a.height + 4.0 && (a.pos.y - FLOOR as f32 - a.contact.depth as f32).abs() <= 2.0),
                    ),
                    ("the_player_cannot_jump_while_the_head_is_under", b.pressed_under.is_some_and(|(at, up)| tick == at + 10 && up == SWIM_STROKE)),
                    ("the_player_jumps_out_at_the_surface", surfaced(b.jumped_at, 3) && player.is_some_and(|a| a.contact.depth == 0 && a.vel.y < 0.0)),
                    ("the_splash_sound_is_on_only_in_this_exhibit", splash_sound && surfaced(b.set_at, 40)),
                ];
                for (name, now) in moments {
                    if now && !buoy_shots.contains(&name) {
                        h.save_output(format!("{dir}/showcase_buoyancy_{name}.png"))?;
                        buoy_shots.push(name);
                    }
                }
            }
        }
        if g.room == REWIND {
            let (stage, since) = (bot.rewind_stage, bot.frames - bot.rewind_at);
            let r = g.rewind;
            let player = g.player.and_then(|id| h.engine.actors.get(id));
            let xr = player.map_or(0.0, |a| a.pos.x - REWIND_X);
            let in_gate = (GATE.0 as f32 - 2.0..GATE.1 as f32 + 2.0).contains(&xr);
            let by_echo = r.by_echo && !r.by_player && r.gate_open && in_gate;
            echo_door |= by_echo;
            // When the first grain from each spout reaches the shelf under it.
            let reached = |trough: (u32, u32)| count_in(&h, Material::Sand, (REWIND_X as u32 + trough.0 + 2, REWIND_X as u32 + trough.1 - 2), (SHELF_Y - 2, SHELF_Y)) > 0;
            // A rewind back over the first pour takes the sand away: it is timed again.
            if r.poured == 0 {
                (sand_from, landed) = (None, [None; 2]);
            } else if r.poured == 1 {
                sand_from.get_or_insert(tick);
            }
            for (k, trough) in [TROUGH, CONTROL].into_iter().enumerate() {
                if sand_from.is_some() && landed[k].is_none() && reached(trough) {
                    landed[k] = Some(tick);
                }
            }
            let moments = [
                ("a_fall_into_the_pit", stage == 1 && since == 30 && r.fell_at.is_some()),
                ("time_held_going_back", stage == 2 && since == 17 && h.engine.time.is_rewinding()),
                ("rewound_to_before_the_fall", stage == 3 && since == 1 && r.fell_at.is_none() && xr < REWIND_PIT.0 as f32),
                ("the_plate_opens_the_gate", stage == 5 && since == 30 && r.gate_open && r.by_player),
                ("the_gate_shuts_when_the_plate_is_left", stage == 7 && since == 15 && !r.gate_open),
                ("the_echo_holds_the_gate_open", stage == 9 && by_echo),
                ("the_slow_bubble_over_sand_and_fire", stage >= 10 && r.rate < 1.0 && (240.0..256.0).contains(&xr) && r.poured > 20 && r.lit_at.is_some()),
            ];
            for (name, now) in moments {
                if now && !rewind_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_rewind_{name}.png"))?;
                    rewind_shots.push(name);
                }
            }
        }
        if g.room == 5 {
            let (stage, at) = (bot.weather_stage, bot.weather_at);
            let struck = g.weather.struck_at;
            let moments = [
                ("clear", stage == 1 && tick == at + 30),
                ("rain_at_night_under_the_lamp", stage == 6 && tick == at + 90),
                ("wet_ground_mirrors", stage == 6 && tick == at + 140),
                ("storm_strike", struck.is_some_and(|s| tick >= s + 2) && !h.engine.renderer.impact_frame()),
                ("impact_frame", struck.is_some_and(|s| tick >= s) && h.engine.renderer.impact_frame()),
                ("run_off_and_debris", stage == 8 && tick == at + 60),
                ("thunder_you_can_see", g.weather.thunder_at.is_some_and(|t| tick == t + 3)),
                ("snow_piled", stage == 13 && tick == at + SNOWFALL - 2),
                ("sound_cave", stage == 19 && tick == at + 60),
                ("sound_waterfall", stage == 21 && tick == at + 30),
            ];
            for (name, now) in moments {
                if now && !weather_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_weather_{name}.png"))?;
                    weather_shots.push(name);
                    match name {
                        "snow_piled" => {
                            snow_laid = count_in(&h, Material::Snow, (5 * W, 6 * W), (0, H));
                        }
                        _ => {}
                    }
                }
            }
        }
        if g.room == 6 || bot.time_stage > 0 {
            let (stage, since) = (bot.time_stage as usize, bot.frames - bot.time_at);
            let at = |step: usize, frames: u64| stage == step && since == frames;
            let moments = [
                // After the frame in which a step began: 0 frames into it.
                ("hoppers", at(1, 60)),
                ("before_rewind", at(14, 0)),
                ("scrubbing_back", at(14, REWIND_FRAMES / 2)),
                ("rewound", at(15, 0)),
                ("replayed", at(17, 0)),
            ];
            for (name, now) in moments {
                if now && !time_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_time_{name}.png"))?;
                    time_shots.push(name);
                }
            }
        }
        if g.room == 0 && g.phase == Phase::Play {
            let since = tick - *light_in.get_or_insert(tick);
            for (name, at) in CYCLE_SHOTS {
                if since == at && !cycle_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_light_{name}.png"))?;
                    cycle_shots.push(name);
                    cycle_frames.push(h.read_output().2);
                }
            }
        }
        if ELEMENT_ROOMS.contains(&g.room) && g.phase == Phase::Play {
            element_voices = element_voices.max(h.engine.audio.material_voices());
        }
        if g.room == 0 && g.phase == Phase::Play && bot.light_stage == 4 && bot.frames - bot.light_at == 10 {
            h.save_output(format!("{dir}/showcase_light_digging.png"))?;
        }
        // The tiles-and-smoke exhibit.
        if g.room == TILES && g.phase == Phase::Play {
            let x = g.player.and_then(|id| h.engine.actors.get(id)).map_or(0.0, |a| a.pos.x - TILES_X);
            let entered = *tiles_in.get_or_insert(tick);
            let still = bot.smoke_from.map(|at| bot.frames - at);
            let moments = [
                ("animated_tiles_a", tick == entered + 20),
                ("animated_tiles_b", tick == entered + 29),
                ("parallax_camera_left", tick == entered + 2),
                ("smoke_parts_round_the_player", still == Some(SMOKE_WAIT - 10)),
                ("parallax_camera_right", x > W as f32 - 20.0),
            ];
            for (name, now) in moments {
                if now && !tile_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_tiles_{name}.png"))?;
                    tile_shots.push(name);
                }
            }
        }
        // The day-and-night exhibit: each picture at its time of day.
        if g.room == DAY && g.phase == Phase::Play
            && let Some(t) = h.engine.weather.time_of_day()
        {
            for (name, at) in DAY_SHOTS {
                if t >= at && !day_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_day_{name}.png"))?;
                    day_shots.push(name);
                }
            }
        }
        // The burning exhibit: the first slime alight, the fire caught by
        // another, and the first put out by the pool.
        if g.room == BURN && g.phase == Phase::Play {
            let b = &g.burning;
            let moments = [
                ("enemy_catches", b.first_lit_at.is_some_and(|at| tick == at + 20)),
                ("fire_spreads", b.spread_at.is_some_and(|at| tick == at + 20)),
                ("put_out", b.first_out_at.is_some_and(|at| tick == at + 6)),
            ];
            for (name, now) in moments {
                if now && !burn_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_burning_{name}.png"))?;
                    burn_shots.push(name);
                }
            }
        }
        // The sprites exhibit: each display as the player passes it, and
        // the silhouettes while the pillar hides the player.
        if g.room == SPRITES && g.phase == Phase::Play {
            let x = g.player.and_then(|id| h.engine.actors.get(id)).map_or(0.0, |a| a.pos.x - SPRITES_X);
            let moments = [
                ("outline", x > OUTLINE_AT + 12.0),
                ("palette_swap", x > SWAP_AT[2] + 12.0),
                ("silhouette", x > PILLAR.0 + 4.0 && x < PILLAR.1 - 4.0),
                ("wobble", x > WOBBLE_AT + 12.0),
                ("transform", x > TRANSFORM_AT + 12.0),
            ];
            for (name, now) in moments {
                if now && !sprite_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_sprites_{name}.png"))?;
                    sprite_shots.push(name);
                }
            }
        }
        // The screens: each transition half way, and the pause screen
        // once it has dimmed.
        let moments = [
            ("transition_into_the_exhibits", g.pending.is_some_and(|(p, at)| p == Pending::Begin && tick == at + (BEGIN_TICKS / 2) as u64)),
            ("transition_to_the_end", g.pending.is_some_and(|(p, at)| p == Pending::End && tick == at + (END_TICKS / 2) as u64)),
            ("pause", g.paused_at.is_some_and(|at| tick == at + PAUSE_DIM_TICKS as u64 + 4)),
        ];
        for (name, now) in moments {
            if now && !screen_shots.contains(&name) {
                h.save_output(format!("{dir}/showcase_screen_{name}.png"))?;
                screen_shots.push(name);
            }
        }
        if g.room == FINALE && g.phase == Phase::Play {
            let (stage, since) = (bot.finale_stage as usize, bot.frames - bot.finale_at);
            let x = g.player.and_then(|id| h.engine.actors.get(id)).map_or(0.0, |a| a.pos.x - FINALE_X);
            let moments = [
                ("storm_over_the_hill", x > 60.0),
                ("blast_parts_the_rain", stage == 3 && since == 2),
                ("wall_blasted", stage == 3 && since == 30),
                ("beacon_lit", g.weather.beacon_lit_at.is_some_and(|at| tick == at + 30)),
            ];
            for (name, now) in moments {
                if now && !finale_shots.contains(&name) {
                    h.save_output(format!("{dir}/showcase_finale_{name}.png"))?;
                    finale_shots.push(name);
                }
            }
        }
        if g.phase == Phase::End && g.ended_at.is_some_and(|at| h.engine.time.tick >= at + 20) {
            break;
        }
    }
    let fire_missing: Vec<&str> = ["grass_catches", "fire_in_the_wind", "wet_grass_steams", "wood_catches", "fire_under_a_shelf", "open_hut_smoke", "sealed_room", "water_on_fire"].into_iter().filter(|n| !fire_shots.contains(n)).collect();
    if !fire_missing.is_empty() {
        return Err(format!("the fire-and-air exhibit never showed: {fire_missing:?}"));
    }
    let heat_missing: Vec<&str> = HEAT_SHOTS.into_iter().filter(|n| !heat_shots.contains(n)).collect();
    if !heat_missing.is_empty() {
        return Err(format!("the heat-and-change exhibit never showed: {heat_missing:?}"));
    }
    let cur_missing: Vec<&str> = CURRENT_SHOTS.into_iter().filter(|n| !cur_shots.contains(n)).collect();
    if !cur_missing.is_empty() {
        return Err(format!("the current-and-growth exhibit never showed: {cur_missing:?}"));
    }
    frames.finish(&mut h);
    std::fs::write(format!("{dir}/showcase_frame_times.txt"), frames.report()).map_err(|e| e.to_string())?;
    std::fs::write(format!("{dir}/showcase_sound_log.txt"), sound_log.join("\n") + "\n").map_err(|e| e.to_string())?;
    if !(heard.cave_reverb > heard.field_reverb + 0.05 && heard.muffled_cave > 0.3 && heard.muffled_beside < 0.05 && heard.muffled_field >= heard.muffled_cave) {
        return Err(format!("the sound exhibit was not heard as it should be: {heard:?}"));
    }
    #[cfg(feature = "lua")]
    {
        let errors = h.engine.scripts.take_errors();
        if !errors.is_empty() {
            return Err(format!("the scripts went wrong: {errors:?}"));
        }
    }
    if bot.rewind_matched != Some(true) {
        return Err(format!("the rewind in the time exhibit did not replay to the state it left: {:?} against {:?}", bot.rewind_matched, bot.mark));
    }
    if h.engine.game.weather.beacon_lit_at.is_none() {
        return Err("the beacon in the finale was never lit".into());
    }
    let finale_missing: Vec<&str> = FINALE_SHOTS.into_iter().filter(|n| !finale_shots.contains(n)).collect();
    if !finale_missing.is_empty() {
        return Err(format!("the finale never showed: {finale_missing:?}"));
    }
    let tiles_missing: Vec<&str> = TILE_SHOTS.into_iter().filter(|n| !tile_shots.contains(n)).collect();
    if !tiles_missing.is_empty() {
        return Err(format!("the tiles-and-smoke exhibit never showed: {tiles_missing:?}"));
    }
    let day_missing: Vec<&str> = DAY_SHOTS.into_iter().map(|(n, _)| n).filter(|n| !day_shots.contains(n)).collect();
    if !day_missing.is_empty() {
        return Err(format!("the day-and-night exhibit never showed: {day_missing:?}"));
    }
    let buoy_missing: Vec<&str> = BUOY_SHOTS.into_iter().filter(|n| !buoy_shots.contains(n)).collect();
    if !buoy_missing.is_empty() {
        return Err(format!("the buoyancy exhibit never showed: {buoy_missing:?}"));
    }
    let rewind_missing: Vec<&str> = REWIND_SHOTS.into_iter().filter(|n| !rewind_shots.contains(n)).collect();
    if !rewind_missing.is_empty() {
        return Err(format!("the rewind exhibit never showed: {rewind_missing:?} ({:?}, stage {})", h.engine.game.rewind, bot.rewind_stage));
    }
    let r = h.engine.game.rewind;
    if r.rewinds < 2 || r.echoes != 1 || !echo_door || r.slowed_ticks < 30 {
        return Err(format!("the rewind exhibit was not played through: {r:?}, the echo held the gate {echo_door}"));
    }
    // The sand falls slower in the bubble: its first grain takes half as long again to reach the
    // shelf as one poured at the same moment from a spout outside it.
    let fall = |at: Option<u64>| at.zip(sand_from).map(|(a, p)| a.saturating_sub(p));
    match (fall(landed[0]), fall(landed[1])) {
        (Some(slow), Some(plain)) if slow * 2 >= plain * 3 => println!("rewind exhibit: the first sand took {slow} ticks to reach its shelf in the bubble and {plain} outside it"),
        falls => return Err(format!("the bubble's sand did not fall slower: ticks to land in the bubble and outside it {falls:?}")),
    }
    let burn_missing: Vec<&str> = BURN_SHOTS.into_iter().filter(|n| !burn_shots.contains(n)).collect();
    if !burn_missing.is_empty() {
        return Err(format!("the burning exhibit never showed: {burn_missing:?} ({:?})", h.engine.game.burning));
    }
    let sprites_missing: Vec<&str> = SPRITE_SHOTS.into_iter().filter(|n| !sprite_shots.contains(n)).collect();
    if !sprites_missing.is_empty() {
        return Err(format!("the sprites exhibit never showed: {sprites_missing:?}"));
    }
    let screens_missing: Vec<&str> = SCREEN_SHOTS.into_iter().filter(|n| !screen_shots.contains(n)).collect();
    if !screens_missing.is_empty() {
        return Err(format!("the run never showed the screens: {screens_missing:?}"));
    }
    if h.engine.game.pauses != 1 || h.engine.game.paused_at.is_some() {
        return Err(format!("the pause screen should have opened once and closed: {} pauses, open {:?}", h.engine.game.pauses, h.engine.game.paused_at));
    }
    let time_missing: Vec<&str> = TIME_SHOTS.into_iter().filter(|n| !time_shots.contains(n)).collect();
    if !time_missing.is_empty() {
        return Err(format!("the time exhibit never showed: {time_missing:?}"));
    }
    if cycle_frames.len() != CYCLE_SHOTS.len() {
        return Err(format!("the light exhibit's cycle pictures: {cycle_shots:?}"));
    }
    let cycled = cycled_pixels(&cycle_frames[0], &cycle_frames[1], h.read_output().0);
    let weather_missing: Vec<&str> = WEATHER_SHOTS.into_iter().filter(|n| !weather_shots.contains(n)).collect();
    if !weather_missing.is_empty() {
        return Err(format!("the weather exhibit never showed: {weather_missing:?}"));
    }
    let ended = h.engine.game.ended_at.ok_or("the run did not reach the end")?;
    h.save_output(format!("{dir}/showcase_99_end.png"))?;
    let log = h.engine.stop_recording().ok_or("the input was not recorded")?;
    log.save(format!("{dir}/showcase_input.rein"))?;
    let hash = state_hash(&h);
    println!("showcase: from the title to the end in {ended} ticks, through {} exhibits; input saved, state hash {hash:016x}", shown);
    // The recording, played back in a fresh game, nobody at the keys.
    let (again, replayed) = replay(log)?;
    if again != Some(ended) || replayed != hash {
        return Err(format!("the replay ended at {again:?} with hash {replayed:016x}, not at {ended} with {hash:016x}"));
    }
    println!("replay: the recorded input reaches the end at tick {ended} with the same state hash");
    let g = &h.engine.game;
    let tools = TOOLS.iter().enumerate().filter(|(i, _)| g.tools_used & (1 << i) != 0).map(|(_, t)| t.name()).collect();
    Ok(RunReport { ended_at: ended, exhibits: shown, dummy_hits: g.dummy_hits, dashes: g.dashes, shattered: g.shattered, mended: g.mended, tools, shocks: g.current.shocks, heard, rewind_matched: bot.rewind_matched == Some(true), beacon_lit: g.weather.beacon_lit_at.is_some(), rewinds: g.rewind.rewinds, echoes: g.rewind.echoes, echo_held_gate: echo_door, slowed_ticks: g.rewind.slowed_ticks, frames, pauses: g.pauses, cycled, snow_laid, element_voices })
}

/// What the light exhibit's pictures measured: for each switch, how many pixels of the
/// finished picture differ between on and off; and for the held dither, how many pixels
/// change colour from one frame to the next with it on and with it off.
#[derive(Debug)]
pub struct LightReport {
    pub gi: usize,
    pub ramps: usize,
    pub flicker_held: usize,
    pub flicker_plain: usize,
    pub views: usize,
    /// The GPU time of all passes, as the stats overlay shows it, in milliseconds.
    pub gpu_ms: f32,
    /// How many passes the overlay names a time for.
    pub passes: usize,
}

/// Presses an action's first key for one tick and lets it go.
fn press(h: &mut HeadlessGame<Showcase>, key: Key) {
    h.engine.input.set_key(key, true);
    h.step();
    h.engine.input.set_key(key, false);
    h.step();
}

/// What the reloading of art and maps changed on screen, in pixels: where the banner hangs,
/// and where the glowing tiles lie.
#[derive(Debug, Clone, Copy)]
pub struct Reloaded {
    pub banner: usize,
    pub tiles: usize,
}

/// Art and a map that reload: a game made on a copy of the showcase's files, which, while
/// it runs, saves a different banner (a blue one for the red) and a changed map (every other tile
/// gone) over the copies. Within 30 ticks the engine has loaded them again, with no restart:
/// pictures before and after, and how many pixels changed at the banner and at the tiles.
/// The files in `assets/showcase` are never touched.
pub fn reload_pictures(dir: &str) -> Result<Reloaded, String> {
    let copy = format!("{dir}/reload_assets");
    std::fs::create_dir_all(&copy).map_err(|e| e.to_string())?;
    for name in ["banner.png", "glow_tiles.png", "glow.tsj", "light_glow.tmj", "title_font.png", "tiles_room.png", "tiles_room.tsj", "tiles_near.tmj", "tiles_far.tmj"] {
        std::fs::copy(format!("assets/showcase/{name}"), format!("{copy}/{name}")).map_err(|e| format!("{name}: {e}"))?;
    }
    let mut h = headless_in(&copy, 0)?;
    h.engine.hot_reload.enabled = true;
    press(&mut h, Key::Space);
    h.engine.input.set_key(Key::D, true);
    while h.engine.game.player.and_then(|id| h.engine.actors.get(id)).is_some_and(|a| a.pos.x < 156.0) {
        h.step();
    }
    h.engine.input.set_key(Key::D, false);
    for _ in 0..40 {
        h.step();
    }
    h.save_output(format!("{dir}/showcase_reload_before.png"))?;
    let before = h.engine.renderer.read_final();
    // Saved over the copies, as an artist would: the banner blue, every other tile gone.
    std::thread::sleep(std::time::Duration::from_millis(50));
    // A blue banner, 16 by 12 as the red one, with a dark edge.
    let rgba: Vec<u8> = (0..12u32).flat_map(|y| (0..16u32).map(move |x| (x, y))).flat_map(|(x, y)| if x == 0 || x == 15 || y == 0 || y == 11 { [30, 30, 60, 255] } else { [40, 90, 200, 255] }).collect();
    voidlith::headless::save_png(format!("{copy}/banner.png"), 16, 12, &rgba)?;
    let map = std::fs::read_to_string(format!("{copy}/light_glow.tmj")).map_err(|e| e.to_string())?;
    let changed = map.replace("\"data\":[1,2,1,2,1,2]", "\"data\":[1,0,1,0,1,0]").replace("\"data\": [\n    1,\n    2,\n    1,\n    2,\n    1,\n    2\n   ]", "\"data\":[1,0,1,0,1,0]");
    if changed == map {
        return Err("the map's tile data was not where it was looked for".into());
    }
    std::fs::write(format!("{copy}/light_glow.tmj"), changed).map_err(|e| e.to_string())?;
    // The engine looks at the files every 30 ticks.
    for _ in 0..40 {
        h.step();
    }
    h.save_output(format!("{dir}/showcase_reload_after.png"))?;
    let after = h.engine.renderer.read_final();
    // Count the pixels that changed in each place, at the picture's scale.
    let scale = before.0 / W;
    let count = |x: (f32, f32), y: (f32, f32)| {
        let mut n = 0;
        for py in (y.0 as u32 * scale)..(y.1 as u32 * scale) {
            for px in (x.0 as u32 * scale)..(x.1 as u32 * scale) {
                let i = ((py * before.0 + px) * 4) as usize;
                n += usize::from(before.2[i..i + 3] != after.2[i..i + 3]);
            }
        }
        n
    };
    Ok(Reloaded {
        banner: count((BANNER_AT.x - 8.0, BANNER_AT.x + 8.0), (BANNER_AT.y - 12.0, BANNER_AT.y)),
        tiles: count((GLOW_MAP_AT.x, GLOW_MAP_AT.x + 48.0), (GLOW_MAP_AT.y, GLOW_MAP_AT.y + 8.0)),
    })
}

fn differ(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(p, q)| p != q).count()
}

/// The light exhibit, switch by switch: a picture with each switch on and with it off, and
/// for the held dither a picture of the pixels that change colour between two frames. Then
/// the buffer inspector's views, one press at a time, and the stats overlay with its GPU
/// time per pass.
pub fn light_pictures(dir: &str) -> Result<LightReport, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut h = headless()?;
    h.engine.renderer.settings.gpu_timings = true;
    // The lava and the waterfall cycle, which changes pixels from frame to frame: the dither's flicker is measured without them.
    h.engine.renderer.settings.cycles.clear();
    press(&mut h, Key::Space);
    // Into the middle of the exhibit, between the cave and the lamps, and let the light settle.
    h.engine.input.set_key(Key::D, true);
    while h.engine.game.player.and_then(|id| h.engine.actors.get(id)).is_some_and(|a| a.pos.x < 156.0) {
        h.step();
    }
    h.engine.input.set_key(Key::D, false);
    for _ in 0..60 {
        h.step();
    }
    let shot = |h: &mut HeadlessGame<Showcase>, name: &str| -> Result<Vec<u8>, String> {
        h.save_output(format!("{dir}/showcase_light_{name}.png"))?;
        Ok(h.engine.renderer.read_final().2)
    };
    let switch = |h: &mut HeadlessGame<Showcase>, key: Key, name: &str| -> Result<usize, String> {
        let on = shot(h, &format!("{name}_on"))?;
        press(h, key);
        for _ in 0..20 {
            h.step();
        }
        let off = shot(h, &format!("{name}_off"))?;
        press(h, key);
        for _ in 0..20 {
            h.step();
        }
        Ok(differ(&on, &off))
    };
    let gi = switch(&mut h, Key::G, "gi")?;
    let ramps = switch(&mut h, Key::R, "ramps")?;
    // The held dither: the lamps flicker, and without it the dither shimmers under them. The
    // pixels that change are counted right of the cave only, under the lamps: in the cave the
    // embers' sparks move whatever the dither does.
    let (w, ht, _) = h.engine.renderer.read_final();
    let lamps_from = (w * 150 / W) as usize;
    let flicker = |h: &mut HeadlessGame<Showcase>, name: &str| -> Result<usize, String> {
        let mut changed = vec![0u8; (w * ht * 4) as usize];
        let (mut last, mut total) = (h.engine.renderer.read_final().2, 0);
        for _ in 0..30 {
            h.step();
            let now = h.engine.renderer.read_final().2;
            for (i, (p, q)) in last.as_chunks::<4>().0.iter().zip(now.as_chunks::<4>().0).enumerate() {
                if p != q {
                    changed[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
                    total += usize::from(i % w as usize >= lamps_from);
                } else if changed[i * 4 + 3] == 0 {
                    changed[i * 4..i * 4 + 4].copy_from_slice(&[q[0] / 4, q[1] / 4, q[2] / 4, 255]);
                }
            }
            last = now;
        }
        voidlith::headless::save_png(format!("{dir}/showcase_light_dither_{name}_changes.png"), w, ht, &changed)?;
        Ok(total / 30)
    };
    let flicker_held = flicker(&mut h, "held")?;
    press(&mut h, Key::H);
    let flicker_plain = flicker(&mut h, "plain")?;
    press(&mut h, Key::H);
    // The buffer inspector, a view a press, round to the finished picture again.
    let mut views = 0;
    loop {
        press(&mut h, Key::B);
        let view = h.engine.renderer.settings.buffer_view;
        if view == BufferView::Off {
            break;
        }
        h.save_output(format!("{dir}/showcase_light_buffer_{}.png", view.name()))?;
        views += 1;
    }
    // The stats overlay, with the GPU time of each pass.
    press(&mut h, Key::F1);
    for _ in 0..30 {
        h.step();
    }
    h.save_output(format!("{dir}/showcase_light_stats.png"))?;
    h.engine.renderer.flush_gpu_times();
    let times = &h.engine.renderer.gpu_times;
    let (gpu_ms, passes) = (times.mean_total_ms(), times.to_string().lines().filter(|l| l.contains(" ms")).count());
    press(&mut h, Key::F1);
    Ok(LightReport { gi, ramps, flicker_held, flicker_plain, views, gpu_ms, passes })
}

/// What the tuning panel did in the light exhibit: the lamps' radius before and after a drag, what
/// the saved file holds, and how many pixels of the picture the change moved.
#[cfg(feature = "debug-overlay")]
#[derive(Debug)]
pub struct TuningReport {
    pub radius_before: f32,
    pub radius_after: f32,
    pub saved: f64,
    pub changed: usize,
    pub on_left: bool,
}

/// Where the panel drew the widget or heading `key` in the last frame.
#[cfg(feature = "debug-overlay")]
fn rect(h: &HeadlessGame<Showcase>, key: &str) -> Result<WidgetRect, String> {
    h.engine.tune_widget_rect(key).ok_or_else(|| format!("the panel drew no {key}"))
}

/// The mouse at `at` in the window with its left button down or up, for a tick.
#[cfg(feature = "debug-overlay")]
fn mouse(h: &mut HeadlessGame<Showcase>, at: Vec2, down: bool) {
    h.engine.input.mouse_window = at;
    h.engine.input.set_mouse_button(MouseButton::Left, down);
    h.step();
}

#[cfg(feature = "debug-overlay")]
fn click(h: &mut HeadlessGame<Showcase>, at: Vec2) {
    mouse(h, at, true);
    mouse(h, at, false);
}

/// The tuning panel in the light exhibit, as a person would use it with a mouse:
/// F3 opens it, its side row moves it off the lamps, the lamps' group unfolds, the radius is
/// dragged and Save is clicked. The file it saves is a copy of the game's, in `dir`.
#[cfg(feature = "debug-overlay")]
pub fn tuning_pictures(dir: &str) -> Result<TuningReport, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = format!("{dir}/showcase_tuning.json");
    std::fs::copy(TUNING, &file).map_err(|e| format!("{TUNING}: {e}"))?;
    let mut h = headless()?;
    h.engine.load_tuning(&file);
    press(&mut h, Key::Space);
    h.engine.input.set_key(Key::D, true);
    while h.engine.game.player.and_then(|id| h.engine.actors.get(id)).is_some_and(|a| a.pos.x < 156.0) {
        h.step();
    }
    h.engine.input.set_key(Key::D, false);
    for _ in 0..60 {
        h.step();
    }
    let shot = |h: &mut HeadlessGame<Showcase>, name: &str| -> Result<Vec<u8>, String> {
        h.save_output(format!("{dir}/showcase_tuning_{name}.png"))?;
        Ok(h.engine.renderer.read_final().2)
    };
    let closed = shot(&mut h, "1_closed")?;
    press(&mut h, Key::F3);
    if !h.engine.tune_panel_open() {
        return Err("F3 did not open the tuning panel".into());
    }
    shot(&mut h, "2_open_on_the_right")?;
    let side = rect(&h, "side")?;
    click(&mut h, side.min + Vec2::new(side.size.x * 0.75, side.size.y * 0.5));
    h.step();
    let on_left = h.engine.tune_side() == TuneSide::Left;
    let heading = rect(&h, "lamp.")?.centre();
    click(&mut h, heading);
    h.step();
    shot(&mut h, "3_on_the_left_lamp_group_open")?;
    let radius = |h: &HeadlessGame<Showcase>| match h.engine.tuning.get("lamp.radius") {
        Some(TuneValue::Number(v)) => Ok(v),
        _ => Err("lamp.radius is not a tuned number".to_string()),
    };
    let radius_before = radius(&h)?;
    let bar = rect(&h, "lamp.radius")?;
    let from = bar.centre();
    mouse(&mut h, from, true);
    mouse(&mut h, from + Vec2::new(bar.size.x * 0.25, 0.0), true);
    mouse(&mut h, from + Vec2::new(bar.size.x * 0.25, 0.0), false);
    h.step();
    let radius_after = radius(&h)?;
    let changed = differ(&closed, &shot(&mut h, "4_radius_dragged")?);
    let save = rect(&h, "save")?.centre();
    click(&mut h, save);
    h.step();
    shot(&mut h, "5_saved")?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
    let saved = serde_json::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string())?["tune"]["lamp.radius"].as_f64().ok_or("the saved file has no lamp.radius")?;
    Ok(TuningReport { radius_before, radius_after, saved, changed, on_left })
}

/// The wind dragged to the top of its bar in the tuning panel, where play begins, as a person
/// would test it: F3, the world group, the drag, F3 again. Returns the wind it set and how
/// many pixels differ, 60 ticks on, from a game in which only the drag was left out.
#[cfg(feature = "debug-overlay")]
pub fn wind_pictures(dir: &str) -> Result<(f32, usize), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let run = |drag: bool| -> Result<(f32, Vec<u8>), String> {
        let mut h = headless()?;
        press(&mut h, Key::Space);
        for _ in 0..30 {
            h.step();
        }
        press(&mut h, Key::F3);
        let heading = rect(&h, "world")?.centre();
        click(&mut h, heading);
        // Without the drag the mouse moves the same with its button up, so that both games run
        // as many ticks.
        let bar = rect(&h, "wind")?;
        let top = bar.centre() + Vec2::new(bar.size.x, 0.0);
        mouse(&mut h, bar.centre(), drag);
        mouse(&mut h, top, drag);
        mouse(&mut h, top, false);
        press(&mut h, Key::F3);
        for _ in 0..60 {
            h.step();
        }
        h.save_output(format!("{dir}/showcase_wind_{}.png", if drag { "dragged" } else { "still" }))?;
        Ok((h.engine.renderer.settings.wind.x, h.engine.renderer.read_final().2))
    };
    let (_, still) = run(false)?;
    let (wind, dragged) = run(true)?;
    Ok((wind, differ(&still, &dragged)))
}

/// Plays a recorded input log in a fresh game to its end. Returns the tick the end was
/// reached at and the state hash.
pub fn replay(log: InputLog) -> Result<(Option<u64>, u64), String> {
    let mut h = headless()?;
    h.engine.play_input(log);
    while h.engine.playing_input() {
        h.step();
    }
    Ok((h.engine.game.ended_at, state_hash(&h)))
}

/// The cost of a tick standing in an empty exhibit, against a game with nothing in it and
/// against a game with only the same terrain and one actor standing on it: what the
/// showcase adds is the difference from the second.
pub fn cost() -> Result<(), String> {
    #[derive(Clone)]
    struct Empty;
    impl Game for Empty {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    #[derive(Clone)]
    struct Bare;
    impl Game for Bare {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, _: &mut Frame) {}
    }
    let mut cfg = Config::new("cost");
    cfg = cfg.pixel_art(W, H);
    let best = |tick: &mut dyn FnMut()| {
        (0..7)
            .map(|_| {
                let t0 = Instant::now();
                for _ in 0..2000 {
                    tick();
                }
                t0.elapsed().as_secs_f64() * 1e6 / 2000.0
            })
            .fold(f64::INFINITY, f64::min)
    };
    let mut empty = HeadlessGame::new(&cfg, 1, |_| Empty)?;
    let empty_us = best(&mut || empty.engine.tick());
    let mut bare = HeadlessGame::new(&cfg, 1, |ctx| {
        ctx.world.create_terrain(W * EXHIBITS.len() as u32, H, Vec2::ZERO, 10).generate_materials(world);
        ctx.actors.spawn(Actor { half_width: 3.0, height: 10.0, ignores_liquid: true, ..Actor::at(START) });
        Bare
    })?;
    for _ in 0..120 {
        bare.engine.tick();
    }
    let bare_us = best(&mut || bare.engine.tick());
    let mut h = HeadlessGame::new(&cfg, 1, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
    h.engine.input.set_key(Key::Space, true);
    h.engine.tick();
    h.engine.input.set_key(Key::Space, false);
    for _ in 0..120 {
        h.engine.tick();
    }
    let showcase_us = best(&mut || h.engine.tick());
    println!("a tick of an empty game: {empty_us:.2} us; of the same terrain with one actor standing: {bare_us:.2} us; standing in the first exhibit: {showcase_us:.2} us");
    // The feel exhibit, standing between the statue and the dummy, its brazier burning: the
    // CPU a tick, and the GPU passes over 120 frames.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        (a.pos, a.prev) = (Vec2::new(STATUE.x + 20.0, FLOOR as f32), Vec2::new(STATUE.x + 20.0, FLOOR as f32));
    }
    for _ in 0..120 {
        h.engine.tick();
    }
    let feel_us = best(&mut || h.engine.tick());
    h.engine.renderer.settings.gpu_timings = true;
    for frame in 0..140 {
        h.step();
        if frame == 19 {
            h.engine.renderer.flush_gpu_times();
            h.engine.renderer.gpu_times.reset();
        }
    }
    h.engine.renderer.flush_gpu_times();
    println!("standing in the feel exhibit: {feel_us:.2} us a tick");
    print!("{}", h.engine.renderer.gpu_times);
    // The fire-and-air exhibit while its fires burn: the grass lit too, 600 ticks timed one
    // by one, each drawn, from the moment its fires are lit.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(FIRE_X + 4.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    h.engine.tick();
    if let Some(t) = h.engine.world.terrain.as_mut() {
        t.ignite_circle(Vec2::new(FIRE_X + DRY_GRASS.0 as f32 + 2.0, FLOOR as f32 - 2.0), 3.0);
    }
    h.engine.renderer.gpu_times.reset();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for _ in 0..600 {
        let t0 = Instant::now();
        h.engine.tick();
        let us = t0.elapsed().as_secs_f64() * 1e6;
        (total, worst) = (total + us, worst.max(us));
        h.render();
    }
    h.engine.renderer.flush_gpu_times();
    println!("the fire-and-air exhibit with its fires burning: {:.1} us a tick on average, {worst:.1} at worst", total / 600.0);
    print!("{}", h.engine.renderer.gpu_times);
    // The heat-and-change exhibit from the moment its scenes are set going: 600 ticks, each
    // drawn, with the field lit as well.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(HEAT_X + 4.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    h.engine.tick();
    if let Some(t) = h.engine.world.terrain.as_mut() {
        t.ignite_circle(Vec2::new(HEAT_X + FIELD.0 as f32 + 2.0, FLOOR as f32 - 2.0), 3.0);
    }
    h.engine.renderer.gpu_times.reset();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for _ in 0..600 {
        let t0 = Instant::now();
        h.engine.tick();
        let us = t0.elapsed().as_secs_f64() * 1e6;
        (total, worst) = (total + us, worst.max(us));
        h.render();
    }
    h.engine.renderer.flush_gpu_times();
    println!("the heat-and-change exhibit with its scenes going: {:.1} us a tick on average, {worst:.1} at worst", total / 600.0);
    print!("{}", h.engine.renderer.gpu_times);
    // The current-and-growth exhibit from the moment it is set going: 600 ticks, each drawn,
    // with the first pool zapped five times, the bed's grass burning, the slime swimming and
    // the lightning at tick 300.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(CUR_X + 4.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    h.engine.tick();
    h.engine.renderer.gpu_times.reset();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for i in 0..600 {
        if i < 40 && i % 8 == 0
            && let Some(t) = h.engine.world.terrain.as_mut()
        {
            t.discharge(Vec2::new(CUR_X + (POOL_A.0 + 8) as f32, (WATER_TOP + 6) as f32), 255);
        }
        let t0 = Instant::now();
        h.engine.tick();
        let us = t0.elapsed().as_secs_f64() * 1e6;
        (total, worst) = (total + us, worst.max(us));
        h.render();
    }
    h.engine.renderer.flush_gpu_times();
    println!("the current-and-growth exhibit: {:.1} us a tick on average, {worst:.1} at worst", total / 600.0);
    print!("{}", h.engine.renderer.gpu_times);
    // Then its second half: oil poured on the second pool, which the room lights; the bank
    // blasted where it meets its pool; acid poured beside the cup; the player at the cup, so
    // that the trail of powder is lit. 300 ticks, each drawn.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(CUR_X + CUP.0 as f32 - 18.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    if let Some(t) = h.engine.world.terrain.as_mut() {
        t.explode(Vec2::new(CUR_X + BANK_POOL.1 as f32 + 2.0, FLOOR as f32 - 6.0), 10.0, 100, |_| {});
    }
    h.engine.renderer.gpu_times.reset();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for i in 0..300 {
        if i < 30
            && let Some(t) = h.engine.world.terrain.as_mut()
        {
            t.paint_material(Vec2::new(CUR_X + (POOL_B.0 + 8) as f32, WATER_TOP as f32 - 8.0), 2.0, colour(Material::Oil), Material::Oil);
            t.paint_material(Vec2::new(CUR_X + CUP.0 as f32 - 6.0, FLOOR as f32 - 6.0), 2.0, colour(Material::Acid), Material::Acid);
        }
        let t0 = Instant::now();
        h.engine.tick();
        let us = t0.elapsed().as_secs_f64() * 1e6;
        (total, worst) = (total + us, worst.max(us));
        h.render();
    }
    h.engine.renderer.flush_gpu_times();
    println!("its oil, blast, acid and powder: {:.1} us a tick on average, {worst:.1} at worst", total / 300.0);
    print!("{}", h.engine.renderer.gpu_times);
    // The weather exhibit at night in a storm, its ground wet, the player calling lightning
    // down near the hut halfway through: 600 ticks, each drawn.
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(WEATHER_X + 44.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    h.engine.tick();
    for key in [Key::N, Key::V, Key::V, Key::V] {
        h.engine.input.set_key(key, true);
        h.engine.tick();
        h.engine.input.set_key(key, false);
        h.engine.tick();
    }
    h.engine.renderer.gpu_times.reset();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for i in 0..600 {
        h.engine.input.set_key(Key::L, i == 300);
        let t0 = Instant::now();
        h.engine.tick();
        let us = t0.elapsed().as_secs_f64() * 1e6;
        (total, worst) = (total + us, worst.max(us));
        h.render();
    }
    h.engine.renderer.flush_gpu_times();
    println!("the weather exhibit, a storm at night: {:.1} us a tick on average, {worst:.1} at worst", total / 600.0);
    print!("{}", h.engine.renderer.gpu_times);
    // The sound exhibit with its sound heard, in a fresh game: the player standing in the
    // cave, the waterfall and the drips heard through the rock and the music playing, 600
    // ticks; the game's tick (which looks at what is heard) and the mixer timed apart.
    let (mut h, mut listening) = headless_listening()?;
    h.engine.input.set_key(Key::Space, true);
    h.step();
    h.engine.input.set_key(Key::Space, false);
    if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
        let at = Vec2::new(WEATHER_X + 248.0, FLOOR as f32);
        (a.pos, a.prev) = (at, at);
    }
    for _ in 0..30 {
        h.engine.tick();
        listening.tick();
    }
    let (mut game, mut mixer) = (0.0f64, 0.0f64);
    for _ in 0..600 {
        let t0 = Instant::now();
        h.engine.tick();
        let t1 = Instant::now();
        listening.tick();
        (game, mixer) = (game + (t1 - t0).as_secs_f64() * 1e6, mixer + t1.elapsed().as_secs_f64() * 1e6);
    }
    println!("the sound exhibit, heard from the cave: {:.1} us a tick on the game thread, {:.1} us for the mixer's 800 frames", game / 600.0, mixer / 600.0);
    // The time controls: a tick standing in the first exhibit with them off and on, the
    // ring of snapshots full; then a scrub back by 300 ticks and the replay of those ticks.
    let mut cfg = Config::new("Showcase");
    cfg = cfg.pixel_art(W, H);
    let mut per_tick = [0.0f64; 2];
    for (k, on) in [false, true].into_iter().enumerate() {
        let run_cfg = if on { cfg.clone().time_controls(HISTORY) } else { cfg.clone() };
        let mut h = HeadlessGame::new(&run_cfg, 1, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
        h.engine.input.set_key(Key::Space, true);
        h.engine.tick();
        h.engine.input.set_key(Key::Space, false);
        for _ in 0..HISTORY + 100 {
            h.engine.tick();
        }
        let t0 = Instant::now();
        for _ in 0..600 {
            h.engine.tick();
        }
        per_tick[k] = t0.elapsed().as_secs_f64() * 1e6 / 600.0;
        if on {
            let t0 = Instant::now();
            h.engine.scrub_by(-300)?;
            let scrub = t0.elapsed().as_secs_f64() * 1e6;
            h.engine.replay_recorded()?;
            let t0 = Instant::now();
            let mut ticks = 0;
            while h.engine.replaying() {
                h.engine.tick();
                ticks += 1;
            }
            println!("time controls: scrubbing back 300 ticks takes {scrub:.0} us; replaying them {:.1} us a tick", t0.elapsed().as_secs_f64() * 1e6 / ticks.max(1) as f64);
        }
    }
    println!("time controls: a tick standing in the first exhibit takes {:.2} us with them off and {:.2} us on, the ring full", per_tick[0], per_tick[1]);
    // The finale in its storm, the player on the hill, the time controls off: 600 ticks, each
    // drawn.
    {
        let mut h = HeadlessGame::new(&cfg, 1, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
        h.engine.renderer.settings.gpu_timings = true;
        h.engine.input.set_key(Key::Space, true);
        h.engine.tick();
        h.engine.input.set_key(Key::Space, false);
        if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
            let at = Vec2::new(FINALE_X + 150.0, (FLOOR - hill(150)) as f32);
            (a.pos, a.prev) = (at, at);
        }
        for _ in 0..60 {
            h.engine.tick();
        }
        h.engine.renderer.gpu_times.reset();
        let (mut total, mut worst) = (0.0f64, 0.0f64);
        for _ in 0..600 {
            let t0 = Instant::now();
            h.engine.tick();
            let us = t0.elapsed().as_secs_f64() * 1e6;
            (total, worst) = (total + us, worst.max(us));
            h.render();
        }
        h.engine.renderer.flush_gpu_times();
        println!("the finale in its storm: {:.1} us a tick on average, {worst:.1} at worst", total / 600.0);
        print!("{}", h.engine.renderer.gpu_times);
    }
    // Standing in the time exhibit among its three scripted hoppers, the time controls off.
    {
        let mut h = HeadlessGame::new(&cfg, 1, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
        h.engine.input.set_key(Key::Space, true);
        h.engine.tick();
        h.engine.input.set_key(Key::Space, false);
        if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
            let at = Vec2::new(TIME_X + 150.0, FLOOR as f32);
            (a.pos, a.prev) = (at, at);
        }
        for _ in 0..60 {
            h.engine.tick();
        }
        let t0 = Instant::now();
        for _ in 0..600 {
            h.engine.tick();
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / 600.0;
        #[cfg(feature = "lua")]
        let t = h.engine.scripts.timing;
        #[cfg(feature = "lua")]
        println!("the time exhibit with its hoppers: {us:.2} us a tick, the scripts' last tick {:.1} us of Lua and {:.1} us copying", t.lua_ms * 1000.0, t.sync_ms * 1000.0);
        #[cfg(not(feature = "lua"))]
        println!("the time exhibit, no hoppers without Lua: {us:.2} us a tick");
    }
    // And in the heat-and-change exhibit, whose lava keeps much of its heat field awake,
    // which every snapshot copies.
    for on in [false, true] {
        let mut h = HeadlessGame::new(&cfg, 1, |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, 0))?;
        if on {
            h.engine.enable_time_controls(HISTORY);
        }
        h.engine.input.set_key(Key::Space, true);
        h.engine.tick();
        h.engine.input.set_key(Key::Space, false);
        if let Some(a) = h.engine.game.player.and_then(|id| h.engine.actors.get_mut(id)) {
            let at = Vec2::new(HEAT_X + 4.0, FLOOR as f32);
            (a.pos, a.prev) = (at, at);
        }
        for _ in 0..HISTORY + 100 {
            h.engine.tick();
        }
        let t0 = Instant::now();
        for _ in 0..300 {
            h.engine.tick();
        }
        println!("time controls {}: a tick in the heat-and-change exhibit, its scenes going, takes {:.0} us", if on { "on" } else { "off" }, t0.elapsed().as_secs_f64() * 1e6 / 300.0);
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = if let Some(i) = args.iter().position(|a| a == "--headless") {
        let dir = args.get(i + 1).map_or(".", String::as_str);
        run_headless(dir).and_then(|run| {
            println!("feel: the dummy hit {} times, {} dashes, the statue broken {} times and whole again {}", run.dummy_hits, run.dashes, run.shattered, run.mended);
            let light = light_pictures(dir)?;
            println!("light: GI changes {} pixels, ramps {}; the dither changes {} pixels a frame held and {} not; {} buffer views; GPU {:.3} ms over {} passes", light.gi, light.ramps, light.flicker_held, light.flicker_plain, light.views, light.gpu_ms, light.passes);
            #[cfg(feature = "debug-overlay")]
            {
                let t = tuning_pictures(dir)?;
                println!("tuning: the panel moved to the left ({}), the lamps' radius went from {:.1} to {:.1} and the saved file holds {}; the picture differs from the closed one in {} pixels", t.on_left, t.radius_before, t.radius_after, t.saved, t.changed);
            }
            let reloaded = reload_pictures(dir)?;
            println!("reload: saving the banner and the map changed {} and {} pixels with no restart", reloaded.banner, reloaded.tiles);
            println!("features: {} pictures named after what they show", feature_pictures(dir)?);
            print!("{}", run.frames.report());
            Ok(())
        })
    } else if args.iter().any(|a| a == "--cost") {
        cost()
    } else {
        // `--room N` begins play in exhibit N, counted from 1 as the line at the top counts.
        let room = match args.iter().position(|a| a == "--room") {
            None => Ok(None),
            Some(i) => match args.get(i + 1).and_then(|n| n.parse::<usize>().ok()) {
                Some(n) if (1..=EXHIBITS.len()).contains(&n) => Ok(Some(n - 1)),
                _ => Err(format!("--room takes an exhibit's number, 1 to {}: {}", EXHIBITS.len(), EXHIBITS.iter().enumerate().map(|(k, e)| format!("{} {}", k + 1, e.0)).collect::<Vec<_>>().join(", "))),
            },
        };
        room.and_then(|room| {
            let start_room = room.unwrap_or(0);
            let cfg = Config::new("Showcase").pixel_art(W, H).time_controls(HISTORY).rewind_ticks(REWIND_TICKS);
            voidlith::run(cfg, move |ctx| Showcase::new(ctx, DEFAULT_ASSET_ROOT, start_room))
        })
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
