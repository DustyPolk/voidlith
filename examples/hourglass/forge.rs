//! Set piece 4, the Forge: the time piece. Three beats, left to right through
//! `assets/hourglass/forge.tmj`:
//!
//! 1. **The slow bubble.** A lavafall pours from a crack in the roof, through a hole in an
//!    iron grate bridge, into a pit. A time bubble hangs over it, drawn in the hourglass's
//!    cool colours: inside, the lava, its sparks and the hero run slow. The fall stops for a
//!    moment now and then, and the hero crosses in the gap.
//! 2. **The plate.** A gate stands open only while someone stands on a pressure plate, and it
//!    shuts before anyone walks from the plate to it. The hero stands on the plate and holds
//!    the hourglass; the rewind leaves an echo of the hero's past self, which walks back onto
//!    the plate and holds it while the hero goes through.
//! 3. **The cave-in.** In the hall beyond, the cracked roof falls on the hero as slabs of
//!    rock and timber, bursts on the floor and burns. Holding the hourglass turns all of it
//!    back up, the Forge in the hourglass's colours while time runs back, and the hero takes
//!    the other way out, down a hole in the floor and along the undercroft.
//!
//! The map gives the frame and the places; everything that moves is terrain, so that a
//! rewind turns it back: the ground is built from the map's ground tiles, pixel for pixel,
//! as bedrock, and the lava, the grate bridge and the roof are terrain made here. The gate
//! is a column of invisible solid tiles that the gate's picture is drawn over.
//!
//! `forge/map.rs` reads the map and says what each pixel of the terrain is made of;
//! `forge/pilot.rs` is the Forge's Autopilot section.

mod map;
mod pilot;

pub use map::Layout;
use map::{read_map, roof_bottom};
use pilot::ForgePilot;
use super::art;
use super::autopilot::Section;
use super::piece::{Past, SetPiece, Stage};
use super::player::{self, JUMP_SPEED, RUN_SPEED, Verb};
use voidlith::tiled::TiledMap;
use voidlith::world::tilemap::SOLID;
use voidlith::prelude::*;
use voidlith::gfx::palette_regions::PaletteId;
use voidlith::gfx::Gi;
use voidlith::gfx::frame::Distort;
use voidlith::gfx::particles::ParticleKind;
use voidlith::sim::bubbles::{BubbleShape, BubbleVisual};
use voidlith::world::materials::{MaterialDef, Phase, Reaction};
use voidlith::world::terrain::FragmentSettings;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};

/// The time bubble's number, and how fast time runs in it.
const BUBBLE: u32 = 4;
const BUBBLE_RATE: f32 = 0.3;
/// The lavafall pours for `POUR_TICKS` of every `POUR_EVERY` ticks, `POUR_PHASE` ticks into
/// a period at the piece's first tick. In the bubble lava falls `BUBBLE_RATE` pixels a tick,
/// so the gap between two pours is 72 pixels tall, enough to walk through, and the phase
/// brings one to the bridge soon after the hero comes to the lavafall.
const POUR_EVERY: i64 = 740;
const POUR_TICKS: i64 = 500;
const POUR_PHASE: i64 = 140;
/// Half the lavafall's width, in pixels.
const FALL_HALF: i32 = 3;
/// The time bubble's look, and the rewind's: palettes of the main palette's cool colours,
/// so that the rock and the hero turn the blue of the hourglass's light. In the bubble the
/// lava keeps its whole ramp; while time runs back only its brightest colours stay, so
/// that the rubble's embers glint in grey stone.
const BUBBLE_PALETTE: PaletteId = PaletteId(1);
const REWIND_PALETTE: PaletteId = PaletteId(2);
const COOL: [&[u32]; 2] = [&[0x0a0a12, 0x151627, 0x1c3a5a, 0x2a6080, 0x4a96b0, 0x8cd0dc, 0xeef0e8], &[0x151627, 0x50597a, 0x8a94ad, 0xeef0e8]];
const LAVA_RAMP: &[u32] = &[0x7a1c12, 0xc8401a, 0xf08a24, 0xffd166];
const EMBERS: &[u32] = &[0xf08a24, 0xffd166];
/// The gate: how far it rises, how fast it goes up and down, and how far up it must be
/// for the hero to pass under it.
const GATE_RISE: f32 = 52.0;
const GATE_UP: f32 = 1.2;
const GATE_DOWN: f32 = 2.5;
const GATE_CLEAR: f32 = 18.0;
/// The gate's height in tiles.
const GATE_CELLS: usize = 4;
/// How far from the plate's middle feet hold it down.
const PLATE_REACH: f32 = 8.0;
/// The layers props are drawn on: the gate behind the rock it slides into, the rest
/// behind the hero (60).
const GATE_LAYER: u8 = 15;
const PROP_LAYER: u8 = 55;
const ECHO_LAYER: u8 = 59;
/// How many crucibles hang in the Forge.
const CRUCIBLES: usize = 4;
/// The echo's look: the colour of the hourglass's light, broken up.
const ECHO_TINT: u32 = 0x8cd0dc;
/// Ticks of input kept for an echo's track.
const ECHO_HISTORY: usize = 900;
/// The cave-in: the hero this far under the cracked roof brings it down, and the prompt to
/// hold the hourglass comes `CAVE_PROMPT` ticks after the fall.
const CAVE_TRIGGER: f32 = 64.0;
const CAVE_PROMPT: u64 = 60;
/// How the roof comes down: how much of its rock is loose (the bedrock above stays up as a
/// ragged ceiling), the vertical seams that split the loose roof into three slabs of rock and
/// timber, and the tick offsets after landing for fire, the shot and the oil barrels.
pub(super) const ROOF_LOOSE: f32 = 20.0;
const CAVE_SEAMS: [f32; 2] = [48.0, 92.0];
const CAVE_BURN_LAG: u64 = 12;
const CAVE_SHOT_LAG: u64 = 4;
const CAVE_BARRELS_LAG: u64 = 22;
/// The rewind's picture is taken when the rewind is back to this many ticks after the
/// roof fell: the slabs back in the air, half way up.
const CAVE_PICTURE: u64 = 18;
/// How far short of the oil channel the hero is when the ember drops into it.
const DRIP_AHEAD: f32 = 110.0;
/// The oil barrels below the cracked roof: their left edges, past the roof's left edge.
const BARRELS: [f32; 2] = [96.0, 118.0];
/// The camera's lowest edge, by where the hero is: over the lava pit, in the hall, and in
/// the undercroft. It eases from one to the next this fast, in pixels a tick.
const VIEW_PIT: f32 = 330.0;
const VIEW_HALL: f32 = 244.0;
const VIEW_UNDER: f32 = 336.0;
const VIEW_EASE: f32 = 1.5;
/// How fast the view comes to rest on the cracked roof, and lets it go, a tick.
const VIEW_HOLD: f32 = 0.025;
/// Particle kinds of the Forge: sparks off the lava.
const K_SPARK: u8 = 48;
/// The palette's lava ramp, dark to light.
const LAVA: [[u8; 3]; 4] = [[0x7a, 0x1c, 0x12], [0xc8, 0x40, 0x1a], [0xf0, 0x8a, 0x24], [0xff, 0xd1, 0x66]];


/// The Forge's own state that a rewind turns back, saves and hashes. The world (lava, roof,
/// actors) is in the engine.
#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    /// The moments photographed so far, by their place in `MOMENTS`. Carried across a
    /// rewind, so that each picture is taken once.
    shots: u8,
    /// How far the gate has risen, in pixels, and whether its cells block the way.
    gate: f32,
    gate_shut: bool,
    /// Someone stands on the plate.
    pressed: bool,
    /// Ticks played (`Time::played`) at this tick: an echo's track is cut by them.
    played: u64,
    /// The last tick played in which the hero stood on the plate. Carried across a rewind.
    stood: Option<u64>,
    /// An echo to make in the next tick: the ticks played from and to. Made by a rewind
    /// that went back over the hero standing on the plate.
    pending: Option<(u64, u64)>,
    /// Echoes made in the piece. Carried across a rewind.
    echoes: u32,
    /// The echo's animation tag, by its place in `ECHO_TAGS`.
    echo_tag: u8,
    /// The tick being played.
    tick: u64,
    /// The tick the ember fell from the corridor's roof into the oil.
    dripped: Option<u64>,
    /// The tick the roof fell, the tick the first slab landed, and how many Fragments were in
    /// the air in the previous tick.
    caved_at: Option<u64>,
    landed_at: Option<u64>,
    falling: u16,
    /// The camera's lowest edge, and how far it is held on the cracked roof, from 0 to 1.
    view_floor: f32,
    view_roof: f32,
    /// The map, the layer the gate's cells are on, and the cell values that make them solid.
    map: usize,
    gate_layer: usize,
    gate_cells: [u32; GATE_CELLS],
}

/// The actors the Forge made.
#[derive(Copy, Clone, Debug, Default)]
struct Ids {
    echo: Option<ActorId>,
    plate: Option<ActorId>,
    gate: Option<ActorId>,
    lever: Option<ActorId>,
    rat: Option<ActorId>,
}

impl Ids {
    fn to_save(self) -> [Option<f64>; 5] {
        [self.echo, self.plate, self.gate, self.lever, self.rat].map(|id| id.map(ActorId::to_number))
    }
    fn from_save(n: [Option<f64>; 5]) -> Ids {
        let [echo, plate, gate, lever, rat] = n.map(|n| n.map(ActorId::from_number));
        Ids { echo, plate, gate, lever, rat }
    }
}

/// How the echo is drawn this frame: where it was and is, and its picture.
#[derive(Copy, Clone, Debug)]
struct Ghost {
    prev: Vec2,
    at: Vec2,
    sprite: Sprite,
    flip: bool,
}

/// The sheets of the Forge's props.
#[derive(Copy, Clone, Debug)]
struct Sheets {
    plate: SheetId,
    lever: SheetId,
    rat: SheetId,
    /// The heat haze over the lava: never seen, its alpha is how much it bends the picture.
    haze: Sprite,
    /// The shimmer down the time bubble's sides, the same way: strongest at the edge.
    shimmer: Sprite,
}

#[derive(Clone)]
pub struct Forge {
    pub lay: Layout,
    st: State,
    ids: Ids,
    sheets: Option<Sheets>,
    ghost: Option<Ghost>,
    /// A moment named by `rewound`, for the journey to take.
    due: Option<&'static str>,
}

const MOMENTS: &[&str] = &["forge_bubble", "forge_echo_lever", "forge_cavein", "forge_rewind"];
const ECHO_TAGS: [&str; 4] = ["idle", "run", "jump", "fall"];

impl Sheets {
    /// The props' sheets, by the names `setup` loads them under, and the haze made anew: a
    /// game loaded from a save has its world, and finds them again.
    fn find(ctx: &mut Ctx) -> Option<Sheets> {
        let (plate, lever, rat) = (ctx.assets.find("forge_plate")?, ctx.assets.find("forge_lever")?, ctx.assets.find("forge_rat")?);
        let haze: Vec<u8> = (0..32 * 24).flat_map(|i| [255, 255, 255, ((i / 32) as f32 / 23.0 * 200.0) as u8]).collect();
        let haze = ctx.gfx.sprite_from_rgba(32, 24, &haze, (16, 24));
        let shimmer: Vec<u8> = (0..16 * 32).flat_map(|i| [255, 255, 255, (255.0 * (1.0 - ((i % 16) as f32 - 7.5).abs() / 8.0).powi(2)) as u8]).collect();
        let shimmer = ctx.gfx.sprite_from_rgba(16, 32, &shimmer, (8, 0));
        Some(Sheets { plate, lever, rat, haze, shimmer })
    }
}

impl Forge {
    /// The echo of the hero, once made.
    pub fn echo(&self) -> Option<ActorId> {
        self.ids.echo
    }

    /// How many echoes the piece has made.
    pub fn echoes_made(&self) -> u32 {
        self.st.echoes
    }

    /// Has the roof fallen, in the world as it is now?
    pub fn caved(&self) -> bool {
        self.st.caved_at.is_some()
    }

    /// Is the gate up far enough to walk under?
    pub fn gate_open(&self) -> bool {
        !self.st.gate_shut
    }

    /// Takes the picture of moment `name` the first time it is asked for.
    fn shoot(&mut self, stage: &mut Stage, name: &'static str) {
        let bit = 1 << MOMENTS.iter().position(|&m| m == name).expect("a Forge moment");
        if self.st.shots & bit == 0 {
            self.st.shots |= bit;
            stage.moment(name);
        }
    }

    /// Frames the camera on where the hero is: the pit below the bridge, the hall's roof
    /// above the hero, the undercroft below the hall.
    fn frame_camera(&mut self, stage: &mut Stage) {
        let hero = stage.hero_at();
        let goal = if hero.y > self.lay.bridge.min[1] + 12.0 && hero.x > self.lay.hole.min[0] {
            VIEW_UNDER
        } else if hero.x < self.lay.bridge.max[0] + 40.0 {
            VIEW_PIT
        } else {
            VIEW_HALL
        };
        let f = &mut self.st.view_floor;
        *f = if *f == 0.0 { goal } else { *f + (goal - *f).clamp(-VIEW_EASE, VIEW_EASE) };
        // Under the cracked roof the view centres on it, so that its fall fills the picture.
        let roof = self.lay.cave_in;
        let held = goal == VIEW_HALL && hero.x >= roof.min[0] - 30.0;
        self.st.view_roof = (self.st.view_roof + if held { VIEW_HOLD } else { -VIEW_HOLD }).clamp(0.0, 1.0);
        let (min, max) = stage.bounds;
        let k = self.st.view_roof * self.st.view_roof * (3.0 - 2.0 * self.st.view_roof);
        let half = super::W as f32 * 0.5;
        let (left, right) = (min.x + (roof.center().x - half - min.x) * k, max.x + (roof.center().x + half - max.x) * k);
        stage.cam = stage.cam.bounds(Vec2::new(left, min.y), Vec2::new(right, *f));
    }

    /// The rat: back and forth along the hall's floor until the hero comes near, then away
    /// to the hall's far corner.
    fn tick_rat(&self, ctx: &mut Ctx, hero: Vec2) {
        let Some(rat) = self.ids.rat.and_then(|id| ctx.actors.get_mut(id)) else { return };
        let home = Vec2::from(self.lay.rat);
        let fleeing = hero.x > self.lay.gate.max[0] && (rat.pos.x - hero.x).abs() < 110.0 && (rat.pos.y - hero.y).abs() < 20.0;
        let speed = if fleeing {
            1.7
        } else {
            let turn = (rat.pos.x > home.x + 40.0 && rat.vel.x > 0.0) || (rat.pos.x < home.x - 40.0 && rat.vel.x < 0.0) || rat.hit_wall;
            let dir = if rat.vel.x == 0.0 { 1.0 } else { rat.vel.x.signum() * if turn { -1.0 } else { 1.0 } };
            dir * 0.7
        };
        rat.vel.x = if fleeing { speed * if rat.pos.x >= hero.x { 1.0 } else { -1.0 } } else { speed };
        if rat.hit_wall && fleeing {
            rat.vel.x = 0.0;
        }
        if rat.vel.x != 0.0 {
            rat.flip = rat.vel.x < 0.0;
        }
    }

    /// Before the roof falls, grit trickles from its cracks once the hero is in the hall.
    fn trickle(&self, terrain: &mut Terrain, tick: u64) {
        let roof = self.lay.cave_in;
        if !tick.is_multiple_of(9) {
            return;
        }
        let k = (tick / 9).wrapping_mul(2_654_435_761) % 1000;
        let x = roof.min[0] + 10.0 + (roof.max[0] - roof.min[0] - 20.0) * k as f32 / 1000.0;
        terrain.loosen_circle(Vec2::new(x, roof_bottom(x as u32, roof) - 5.5), 1.2);
    }

    /// The roof gives way: a cut along the bedrock line and two vertical seams free its loose
    /// rock and timber beam as three rigid Fragments that drop into the hall.
    fn cave_in(&mut self, ctx: &mut Ctx, tick: u64) {
        self.st.caved_at = Some(tick);
        let roof = self.lay.cave_in;
        if let Some(t) = ctx.world.terrain.as_mut() {
            let seam_y = roof.max[1] - 4.0 - ROOF_LOOSE;
            let mut x = roof.min[0];
            while x <= roof.max[0] {
                t.carve_circle(Vec2::new(x, seam_y), 2.5, |_| {});
                x += 3.0;
            }
            for dx in CAVE_SEAMS {
                let mut y = seam_y;
                while y <= roof.max[1] + 1.0 {
                    t.carve_circle(Vec2::new(roof.min[0] + dx, y), 1.6, |_| {});
                    y += 2.0;
                }
            }
        }
        ctx.fx.shake(1.5, 20);
        player::play(ctx, art::SFX_BOMB_NAME, 0.5);
    }

    /// The slab hits the floor: a blow that shakes the hall, and sparks.
    fn roof_lands(&self, ctx: &mut Ctx) {
        let roof = self.lay.cave_in;
        let mid = Vec2::new(roof.center().x, self.lay.plate[1] - 4.0);
        ctx.impact(Impact::at(mid).power(1.6).color(Color::hex(0xf08a24)).hitstop(5));
        ctx.fx.shake(5.0, 45);
        ctx.burst(mid + Vec2::new(-40.0, -4.0), 40, 2.8, LAVA[3], K_SPARK, 18.0);
        ctx.burst(mid + Vec2::new(36.0, -4.0), 40, 2.6, LAVA[2], K_SPARK, 18.0);
        player::play(ctx, art::SFX_BOMB_NAME, 1.0);
        player::play(ctx, art::SFX_THUNDER_NAME, 0.9);
    }

    /// Is the lavafall pouring in this tick of the piece (below 0 for the ticks before it)?
    fn pouring(ticks: i64) -> bool {
        (ticks + POUR_PHASE).rem_euclid(POUR_EVERY) < POUR_TICKS
    }

    /// Pours a tick's lava in at the top of the lavafall, if it is pouring.
    fn pour(&self, terrain: &mut Terrain, ticks: u64) {
        if Self::pouring(ticks as i64) {
            pour_lava(terrain, Vec2::new(self.lay.lavafall.center().x + 0.5, 3.0), ticks as i64);
        }
    }

    /// Does a body stand on the plate?
    fn on_plate(&self, body: &Actor) -> bool {
        let plate = Vec2::from(self.lay.plate);
        body.on_ground && (body.pos.x - plate.x).abs() <= PLATE_REACH && (body.pos.y - plate.y).abs() < 3.0
    }

    /// Makes the echo a rewind asked for, where the hero stands now: the hero's past self,
    /// driven by what the player pressed in those ticks.
    fn make_echo(&mut self, ctx: &mut Ctx, stage: &Stage, (from, to): (u64, u64)) {
        if let Some(old) = self.ids.echo.take() {
            ctx.actors.despawn(old);
        }
        let art = stage.art;
        let body = Actor {
            half_width: 4.0,
            height: 14.0,
            gravity: 0.2,
            collides: true,
            step_up: 3,
            sheet: Some(art.hero),
            anim: ctx.assets.sheet(art.hero).tag(art::hero_tag("idle")),
            layer: ECHO_LAYER,
            visible: false,
            flammability: 0.0,
            ignores_liquid: true,
            ..Actor::at(stage.hero_at())
        };
        if let Some(id) = ctx.sim.actors.spawn(body) {
            ctx.sim.actors.set_input(id, ctx.input.track(from, to));
            self.ids.echo = Some(id);
            self.st.echoes += 1;
            self.st.echo_tag = 0;
        }
    }

    /// One tick of the echo: it runs on its recorded keys, as the hero does on the live ones.
    fn drive_echo(&mut self, ctx: &mut Ctx, art: &art::Art) {
        self.ghost = None;
        let Some(id) = self.ids.echo else { return };
        if let Some(frame) = ctx.sim.actors.input(id) {
            let actors = &mut ctx.sim.actors;
            ctx.input.with_frame(&frame, |input| {
                if let Some(body) = actors.get_mut(id) {
                    steer(body, input);
                }
            });
        }
        let Some(body) = ctx.sim.actors.get_mut(id) else { return };
        let tag = match () {
            _ if !body.on_ground && body.vel.y < 0.0 => 2,
            _ if !body.on_ground => 3,
            _ if body.vel.x.abs() > 0.3 => 1,
            _ => 0,
        };
        let sheet = ctx.assets.sheet(art.hero);
        if tag != self.st.echo_tag {
            self.st.echo_tag = tag;
            body.anim = sheet.tag(art::hero_tag(ECHO_TAGS[tag as usize]));
        }
        self.ghost = Some(Ghost { prev: body.prev, at: body.pos, sprite: sheet.sprite(&body.anim), flip: body.flip });
    }

    /// The plate, the lever and the gate: the gate rises while anyone stands on the plate
    /// and drops when nobody does, but never onto someone under it.
    fn tick_gate(&mut self, ctx: &mut Ctx, stage: &Stage) {
        let bodies = [stage.hero.id, self.ids.echo];
        let pressed = bodies.iter().flatten().filter_map(|&id| ctx.actors.get(id)).any(|b| self.on_plate(b));
        let gate = self.lay.gate;
        let under = bodies.iter().flatten().filter_map(|&id| ctx.actors.get(id)).any(|b| b.pos.x + 5.0 > gate.min[0] && b.pos.x - 5.0 < gate.max[0]);
        if pressed && stage.hero.id.and_then(|id| ctx.actors.get(id)).is_some_and(|b| self.on_plate(b)) {
            self.st.stood = Some(self.st.played);
        }
        if pressed != self.st.pressed {
            self.st.pressed = pressed;
            if let Some(sheets) = self.sheets {
                for (id, sheet, tag) in [(self.ids.plate, sheets.plate, if pressed { "down" } else { "up" }), (self.ids.lever, sheets.lever, if pressed { "pull" } else { "up" })] {
                    if let Some(a) = id.and_then(|id| ctx.sim.actors.get_mut(id)) {
                        a.anim = ctx.assets.sheet(sheet).tag(tag);
                    }
                }
            }
        }
        self.st.gate = if pressed {
            (self.st.gate + GATE_UP).min(GATE_RISE)
        } else if under && self.st.gate <= GATE_CLEAR {
            self.st.gate
        } else {
            (self.st.gate - GATE_DOWN).max(0.0)
        };
        let shut = self.st.gate < GATE_CLEAR;
        if shut != self.st.gate_shut {
            self.st.gate_shut = shut;
            let tm = &mut ctx.world.tilemaps[self.st.map];
            let (col, top) = ((gate.center().x / 16.0) as i32, (gate.min[1] / 16.0) as i32);
            for (k, &cell) in self.st.gate_cells.iter().enumerate() {
                tm.set_cell(self.st.gate_layer, col, top + k as i32, if shut { cell } else { 0 });
            }
        }
        if let Some(a) = self.ids.gate.and_then(|id| ctx.actors.get_mut(id)) {
            a.pos = Vec2::new(gate.center().x, gate.max[1] - self.st.gate);
        }
    }
}

/// Moves a body the way the hero runs and jumps, from whichever input it is handed: the live
/// keys or an echo's recorded ones.
fn steer(body: &mut Actor, input: &Input) {
    let run = input.value(Verb::Move.action());
    body.vel.x += (run * RUN_SPEED - body.vel.x) * 0.3;
    if run != 0.0 {
        body.flip = run < 0.0;
    }
    if input.pressed(Verb::Jump.action()) && body.on_ground {
        body.vel.y = -JUMP_SPEED;
    }
}

/// Puts the time palettes in their slots: in `setup`, and again in a game loaded from a save.
fn time_palettes(ctx: &mut Ctx) {
    for (slot, lava) in [(BUBBLE_PALETTE, LAVA_RAMP), (REWIND_PALETTE, EMBERS)] {
        let ramps = [COOL[0], COOL[1], lava];
        let mut all: Vec<u32> = Vec::new();
        for c in ramps.concat() {
            if !all.contains(&c) {
                all.push(c);
            }
        }
        let palette = Palette::from_hex(&all).with_ramps(&ramps);
        ctx.gfx.set_palette_slot(slot, palette).expect("palette slots 1 and 2 are free in the Forge");
    }
}

/// One tick's pour of the lavafall at `at`, in streaks: white-hot down the middle, darker
/// to the sides, flickering from tick to tick. Colour by colour, the streaks fall as they
/// were poured.
fn pour_lava(terrain: &mut Terrain, at: Vec2, tick: i64) {
    for dx in -FALL_HALF..=FALL_HALF {
        let flicker = ((tick as u32 / 3).wrapping_add((dx as u32).wrapping_mul(7))).wrapping_mul(2_654_435_761) >> 30;
        let k = (3 - dx.unsigned_abs().min(3) as usize + (flicker == 0) as usize).saturating_sub((flicker == 3) as usize).min(3);
        let [r, g, b] = LAVA[k.max(1)];
        terrain.paint_material(at + Vec2::new(dx as f32, 0.0), 0.8, [r, g, b, 255], Material::Lava);
    }
}

/// A prop: an actor that stands where it is put and plays `tag`.
fn prop(ctx: &mut Ctx, sheet: SheetId, tag: &str, at: Vec2, layer: u8) -> Option<ActorId> {
    let anim = ctx.assets.sheet(sheet).tag(tag);
    ctx.actors.spawn(Actor { gravity: 0.0, collides: false, sheet: Some(sheet), anim, layer, ignores_liquid: true, ..Actor::at(at) })
}


impl SetPiece for Forge {
    fn setup(ctx: &mut Ctx, stage: &mut Stage, _past: &Past) -> Self {
        let tiled = TiledMap::read(art::FORGE.map).expect("the Forge's map");
        let lay = read_map(&tiled).expect("the Forge's map");
        let map = ctx.world.level().and_then(|l| l.maps.first()).map(|m| m.index).expect("the Forge's level is entered");
        let tm = &ctx.world.tilemaps[map];
        let layer = |name: &str| tm.layers.iter().position(|l| l.name == name).unwrap_or_else(|| panic!("the Forge's map has no {name} layer"));
        let (back, gate_layer) = (layer("back"), layer("decor"));
        // The gate's cells, on the decor layer: the back wall's own tile there, made solid,
        // so that the closed gate blocks the way and the picture does not change.
        let gate_col = (lay.gate.center().x / 16.0) as i32;
        let gate_cells = std::array::from_fn(|k| tm.cell(back, gate_col, (lay.gate.min[1] / 16.0) as i32 + k as i32) | SOLID);

        // The ground is the map's terrain layers: the level made it on entry.
        let sim = &mut *ctx.sim;
        let terrain = sim.world.terrain.as_mut().expect("the Forge's map has terrain layers");
        // Lava here never crusts: the forge keeps it molten. It glows less than lava does
        // out of doors, or a pool of it lights itself white.
        let lava = *terrain.material_def(Material::Lava);
        terrain.redefine_material(Material::Lava, MaterialDef { cold_at: 0, glow: 0.45, heat: 0, ..lava });
        // The pit's overflow: rock at the pool's brim that swallows lava, so the pool keeps
        // its level however long the lavafall pours. The map's tiles of the `drain` material
        // become this row once this returns.
        let drain = terrain.define_material(MaterialDef { hardness: 255, ..MaterialDef::new("drain", Phase::Static, 200) }).expect("room for a material");
        terrain.add_reaction(Reaction { a: Material::Lava, b: drain, chance: 0.6, a_becomes: None, b_becomes: Some(drain) });
        // The level made its lava at the heat of the built-in row: make it again with the Forge's.
        let (w, h) = terrain.size();
        for y in 0..h {
            for x in 0..w {
                if terrain.material_at(x as i32, y as i32) == Some(Material::Lava) {
                    terrain.remake_pixel(x, y, terrain.pixel(x as i32, y as i32).map(|c| (c, Material::Lava)));
                }
            }
        }
        (terrain.fire.sparks, terrain.fire.spark_kind) = (0.06, K_SPARK);
        (terrain.fire.smoke, terrain.fire.smoke_colour) = (0.04, [0x2b, 0x27, 0x33]);
        terrain.set_fragments(Some(FragmentSettings::default()));
        let st = State { gate_shut: false, map, gate_layer, gate_cells, ..State::default() };
        let mut forge = Forge { lay, st, ids: Ids::default(), sheets: None, ghost: None, due: None };
        let (a, b) = (lay.bubble.min(), lay.bubble.max());
        sim.time.bubble(BUBBLE, BubbleShape::rect(a, b), BUBBLE_RATE);
        sim.time.bubble_visual(BUBBLE, BubbleVisual { palette: Some(BUBBLE_PALETTE), rim: None, feather: 10.0 });
        // The lava poured before the piece opens is already on its way down: what poured
        // `n` ticks ago has fallen `n * BUBBLE_RATE` pixels.
        let x = lay.lavafall.center().x + 0.5;
        let mut n = 1;
        while 3.0 + n as f32 * BUBBLE_RATE < lay.pool.min[1] {
            if Self::pouring(-n) {
                pour_lava(terrain, Vec2::new(x, 3.0 + n as f32 * BUBBLE_RATE), -n);
            }
            n += 1;
        }

        time_palettes(ctx);
        let gfx = &mut *ctx.gfx;
        gfx.particles.set_kind(K_SPARK, ParticleKind { gravity: 0.05, bounce: 0.3, emissive: 1.6, fade_ticks: 8.0, collide: true, layer: 70, ..Default::default() });
        let s = &mut gfx.settings;
        s.lighting = true;
        s.gi = Gi::RadianceCascades { cascades: 5, interval: 1.0, strength: 1.2, bounce: 0.6 };
        s.ambient = Color::linear(0.85, 0.8, 0.9);
        s.bloom = 0.35;
        s.ramp_lighting = 1.0;
        s.emissive_scale = 0.7;
        s.bloom_threshold = 1.6;
        (s.sky_top, s.sky_bottom) = (Color::hex(0x0a0a12), Color::hex(0x151627));

        // The props.
        let sheet = |ctx: &mut Ctx, name: &str, path: &str| ctx.assets.load_sheet(ctx.gfx, name, path, Pivot::BottomCenter).unwrap_or_else(|e| panic!("{path}: {e}"));
        for (name, path) in [("forge_plate", art::FORGE_PLATE), ("forge_lever", art::FORGE_LEVER), ("forge_rat", art::FORGE_RAT)] {
            sheet(ctx, name, path);
        }
        let sheets = Sheets::find(ctx).expect("the Forge's sheets, just loaded");
        let (gate, furnace, anvil) = (sheet(ctx, "forge_gate", art::FORGE_GATE), sheet(ctx, "forge_furnace", art::FORGE_FURNACE), sheet(ctx, "forge_anvil", art::FORGE_ANVIL));
        forge.sheets = Some(sheets);
        forge.ids.plate = prop(ctx, sheets.plate, "up", Vec2::from(lay.plate) + Vec2::new(0.0, 1.0), PROP_LAYER);
        forge.ids.lever = prop(ctx, sheets.lever, "up", lay.lever.into(), PROP_LAYER);
        forge.ids.gate = prop(ctx, gate, "shut", Vec2::new(lay.gate.center().x, lay.gate.max[1]), GATE_LAYER);
        if let Some(id) = prop(ctx, furnace, "burn", lay.furnace.into(), PROP_LAYER)
            && let Some(a) = ctx.actors.get_mut(id)
        {
            (a.light_radius, a.light_color, a.light_intensity) = (110.0, Color::hex(0xf08a24), 1.1);
        }
        prop(ctx, anvil, "idle", lay.anvil.into(), PROP_LAYER);
        // The rat: it scurries about the hall, runs from the hero, and burns in the fire.
        let anim = ctx.assets.sheet(sheets.rat).tag("run");
        forge.ids.rat = ctx.actors.spawn(Actor {
            half_width: 4.0,
            height: 6.0,
            gravity: 0.2,
            collides: true,
            sheet: Some(sheets.rat),
            anim,
            layer: PROP_LAYER + 2,
            senses: true,
            flammability: 1.0,
            ignores_liquid: true,
            ..Actor::at(lay.rat.into())
        });

        // The echo replays the keys of ticks before a rewind: keep a rewind's worth, and more.
        ctx.input.keep_history(ECHO_HISTORY);
        stage.bounds = (Vec2::ZERO, Vec2::new(lay.size[0], lay.size[1] - 48.0));
        let art = stage.art;
        stage.hero.place(ctx, &art, lay.start.into());
        forge
    }

    fn moments() -> &'static [&'static str] {
        MOMENTS
    }

    fn pilot() -> Box<dyn Section> {
        Box::new(ForgePilot::default())
    }

    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage) {
        let hero = stage.hero_at();
        let art = stage.art;
        if self.sheets.is_none() {
            self.sheets = Sheets::find(ctx);
            time_palettes(ctx);
        }
        ctx.audio.set_listener(hero);
        (self.st.played, self.st.tick) = (ctx.time.played(), stage.tick);
        self.frame_camera(stage);
        if let Some(track) = self.st.pending.take() {
            self.make_echo(ctx, stage, track);
        }
        self.drive_echo(ctx, &art);
        self.tick_gate(ctx, stage);

        let fall = self.lay.lavafall;
        if let Some(t) = ctx.world.terrain.as_mut() {
            self.pour(t, stage.ticks());
        }
        // Sparks where the lavafall meets the pool.
        let splash = Vec2::new(fall.center().x, self.lay.pool.min[1] - 2.0);
        if stage.tick.is_multiple_of(2) && ctx.world.terrain.as_ref().is_some_and(|t| t.liquid(splash - Vec2::new(0.0, 3.0))) {
            let colour = if stage.tick.is_multiple_of(6) { LAVA[2] } else { LAVA[3] };
            ctx.burst(splash, 4, 2.0, colour, K_SPARK, 20.0);
        }
        if self.lay.bubble.contains(hero) && hero.x >= fall.center().x - 6.0 {
            self.shoot(stage, "forge_bubble");
        }
        let echo_on_plate = self.ids.echo.and_then(|id| ctx.actors.get(id)).is_some_and(|b| self.on_plate(b));
        if echo_on_plate && self.st.gate >= GATE_RISE && hero.x > self.lay.plate[0] + 60.0 {
            self.shoot(stage, "forge_echo_lever");
        }

        self.tick_rat(ctx, hero);
        // An ember drops from a crack in the corridor's roof into the oil as the hero comes.
        if self.st.dripped.is_none() && hero.x >= self.lay.trough.min[0] - DRIP_AHEAD && hero.x < self.lay.trough.min[0] {
            self.st.dripped = Some(stage.tick);
            if let Some(t) = ctx.world.terrain.as_mut() {
                let at = Vec2::from(self.lay.drip) + Vec2::new(0.0, 3.0);
                t.paint_material(at, 1.6, [0xff, 0xd1, 0x66, 255], Material::Sand);
                t.heat_circle(at, 2.5, 200);
            }
        }

        let roof = self.lay.cave_in;
        let in_hall = hero.y <= self.lay.bridge.min[1] + 1.0 && hero.x > self.lay.gate.max[0];
        match self.st.caved_at {
            None if in_hall && hero.x >= roof.min[0] + CAVE_TRIGGER => self.cave_in(ctx, stage.tick),
            None if in_hall => {
                if let Some(t) = ctx.world.terrain.as_mut() {
                    self.trickle(t, stage.tick);
                }
            }
            Some(at) => {
                let since = stage.tick - at;
                // Detect landing from the real Fragments: when the count of falling pieces drops,
                // the first slab has struck the hero or the floor.
                let falling = ctx.world.solids.iter().filter(|(_, s)| s.fragment).count() as u16;
                if self.st.landed_at.is_none() && falling < self.st.falling {
                    self.st.landed_at = Some(stage.tick);
                    self.roof_lands(ctx);
                }
                self.st.falling = falling;
                if let Some(landed) = self.st.landed_at {
                    let after = stage.tick - landed;
                    // Once the slabs are down, their timber beams catch in the heap.
                    if after == CAVE_BURN_LAG
                        && let Some(t) = ctx.world.terrain.as_mut()
                    {
                        for dx in [-56.0, -18.0, 22.0, 60.0] {
                            t.ignite_circle(Vec2::new(roof.center().x + dx, self.lay.plate[1] - 6.0), 9.0);
                        }
                    }
                    if after == CAVE_SHOT_LAG {
                        self.shoot(stage, "forge_cavein");
                    }
                    // Burning rubble lands in the oil barrels.
                    if after == CAVE_BARRELS_LAG
                        && let Some(t) = ctx.world.terrain.as_mut()
                    {
                        for left in BARRELS.map(|dx| roof.min[0] + dx) {
                            t.ignite_circle(Vec2::new(left + 6.0, self.lay.plate[1] - 12.0), 4.0);
                        }
                    }
                }
                if since == CAVE_PROMPT {
                    stage.need(Verb::Hourglass);
                }
            }
            None => {}
        }
    }

    fn draw(&self, frame: &mut Frame, _stage: &Stage) {
        // While time runs back the whole Forge takes the time bubble's colours.
        if frame.rewinding() {
            frame.palette_rect(Vec2::ZERO, Vec2::from(self.lay.size), REWIND_PALETTE);
        }
        if let Some(g) = self.ghost {
            let at = g.prev.lerp(g.at, frame.alpha());
            frame.sprite(g.sprite, at).layer(ECHO_LAYER).flip_x(g.flip).flash(Color::hex(ECHO_TINT), 0.6).dissolve(0.25).unlit();
        }
        // The crucibles light the walls round them.
        for &[x, y] in &self.lay.crucibles {
            frame.light(Light::point(Vec2::new(x, y - 6.0), 90.0).color(Color::hex(0xf08a24)).intensity(0.9));
        }
        // The cave-in's fire: a flash as the slab lands, then the glow of the burning rubble
        // and barrels, dying down. Drawn from the piece's state, so a rewind plays it back.
        if let Some(at) = self.st.caved_at {
            let since = self.st.tick.saturating_sub(at) as f32;
            let roof = self.lay.cave_in;
            let flash = self.st.landed_at.map_or(0.0, |l| (1.0 - self.st.tick.saturating_sub(l) as f32 / 40.0).max(0.0) * 2.2);
            let embers = 0.5 + 0.7 * (since / 60.0).min(1.0) * (1.0 - (since - 240.0).max(0.0) / 400.0).max(0.0);
            frame.light(Light::point(Vec2::new(roof.center().x, roof.max[1] + 20.0), 160.0).color(Color::hex(0xf08a24)).intensity(flash));
            frame.light(Light::point(Vec2::new(roof.min[0] + BARRELS[1], self.lay.plate[1] - 18.0), 120.0).color(Color::hex(0xc8401a)).intensity(embers));
        }
        // Heat haze over the lava pool, the lavafall and the crucibles.
        if let Some(sheets) = self.sheets {
            let pool = self.lay.pool;
            let mut x = pool.min[0] + 16.0;
            while x < pool.max[0] {
                frame.distort(sheets.haze, Vec2::new(x, pool.min[1]), Distort::haze(1.2));
                x += 32.0;
            }
            for &[x, y] in &self.lay.crucibles {
                frame.distort(sheets.haze, Vec2::new(x, y - 6.0), Distort::haze(0.8));
            }
            // The time bubble's sides bend the light: slow waves, as time runs there.
            let bubble = self.lay.bubble;
            let mut y = bubble.min[1];
            while y < bubble.max[1] {
                for x in [bubble.min[0], bubble.max[0]] {
                    frame.distort(sheets.shimmer, Vec2::new(x, y), Distort::Haze { strength: 1.5, wavelength: 11.0, speed: 0.35 });
                }
                y += 32.0;
            }
        }
    }

    fn done(&self, stage: &Stage) -> bool {
        self.lay.exit.contains(stage.hero_at())
    }

    fn leave(&mut self, ctx: &mut Ctx) {
        ctx.time.pop_bubble(BUBBLE);
        ctx.gfx.remove_palette(BUBBLE_PALETTE);
        ctx.gfx.remove_palette(REWIND_PALETTE);
        ctx.input.keep_history(0);
    }

    fn rewound(&mut self, before: &dyn SetPiece) {
        let Some(was) = before.as_any().downcast_ref::<Forge>() else { return };
        (self.st.shots, self.st.stood, self.st.echoes) = (was.st.shots, was.st.stood, was.st.echoes);
        // A rewind back over the hero standing on the plate leaves an echo of those ticks.
        let to = was.st.pending.map_or(was.st.played, |p| p.1);
        self.st.pending = was.st.stood.filter(|&t| t > self.st.played).map(|_| (self.st.played + 1, to));
        // Half way back up, the rewind of the cave-in is photographed.
        let bit = 1 << MOMENTS.iter().position(|&m| m == "forge_rewind").expect("a Forge moment");
        if self.st.shots & bit == 0 && self.st.caved_at.is_some_and(|at| self.st.tick <= at + CAVE_PICTURE) {
            self.st.shots |= bit;
            self.due = Some("forge_rewind");
        }
    }

    fn rewound_moment(&mut self) -> Option<&'static str> {
        self.due.take()
    }

    fn hash_into(&self, hash: &mut StateHash) {
        let st = &self.st;
        let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
        hash.write_pod(&[st.gate.to_bits() as u64, st.gate_shut as u64, st.pressed as u64, n(st.stood), st.echoes as u64, st.echo_tag as u64, st.shots as u64]);
        hash.write_pod(&[st.tick, n(st.caved_at), n(st.landed_at), st.falling as u64, n(st.dripped), st.view_floor.to_bits() as u64, st.view_roof.to_bits() as u64]);
        hash.write_pod(&[n(st.pending.map(|p| p.0)), n(st.pending.map(|p| p.1)), n(self.ids.echo.map(|id| id.to_number().to_bits()))]);
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        voidlith::save::to_json(&ForgeSave { lay: self.lay, st: self.st, ids: self.ids.to_save() })
    }

    fn load(bytes: &[u8]) -> Result<Self, String> {
        let s: ForgeSave = voidlith::save::from_json(bytes)?;
        Ok(Forge { lay: s.lay, st: s.st, ids: Ids::from_save(s.ids), sheets: None, ghost: None, due: None })
    }
}

/// What a save keeps of the Forge.
#[derive(Serialize, Deserialize)]
struct ForgeSave {
    lay: Layout,
    st: State,
    ids: [Option<f64>; 5],
}
