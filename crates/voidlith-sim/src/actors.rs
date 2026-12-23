//! Actors: a fixed pool of game objects the engine moves, collides, animates and draws.
//! Optional; a game can keep its own data instead. Lua behaviours drive actors.

use crate::assets::{Anim, SheetId, SpriteSheet};
#[cfg(feature = "save")]
use crate::assets::AnimSave;
use crate::bubbles::Bubbles;
use crate::color::Color;
use crate::world::contact::Contact;
use crate::world::materials::Material;
use crate::world::terrain::Terrain;
use crate::input::{InputFrame, InputTrack};
#[cfg(feature = "save")]
use crate::input::{InputFrameSave, InputTrackSave};
use crate::noise::{Ear, NoiseState, Noises};
#[cfg(feature = "save")]
use crate::noise::{NoiseRulesSave, NoiseStateSave};
use crate::script_materials::{MAX_SCRIPT_MATERIALS, ScriptMaterials};
use crate::sim::StateHash;
use crate::time::Rng;
use crate::view::View;
use crate::types::{Light, ParticleKind, ParticleSink, Shadow, Spawn};
use crate::world::World;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "save")]
use std::collections::{HashMap, HashSet};

pub mod facing;
mod footprints;
#[doc(hidden)]
pub mod grid;
mod top_down;

pub use facing::Facing;

/// One draw command yielded by [`Actors::for_each_draw`] for `voidlith-gfx`.
#[doc(hidden)]
#[derive(Copy, Clone)]
pub enum ActorDrawCmd {
    Sprite {
        sprite: crate::types::Sprite,
        pos: Vec2,
        layer: u8,
        flip: bool,
        flash: f32,
        tint: Option<Color>,
        material: Option<u8>,
    },
    Light(Light),
}

/// One actor's script-visible fields, laid out for the buffer that Lua reads and
/// writes directly (see `script/mirror.rs`, which seeds the offsets into `script_prelude.luau`).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
#[doc(hidden)]
pub struct Row {
    generation: u32, // offset 0; `Row::FREE` when the slot is empty
    flags: u32,      // 4
    pos: [f32; 2],   // 8
    vel: [f32; 2],   // 16
    half_width: f32, // 24
    height: f32,     // 28
    gravity: f32,    // 32
    flash: f32,      // 36
    layer: f32,      // 40
    density: f32,    // 44
    /// Set by Lua to the current epoch whenever it writes a field. Offset 48.
    dirty: u32,
    health: f32, // 52
    flammability: f32, // 56
    /// Ticks burned so far, read only. Offset 60.
    burned: u32,
}

impl Row {
    pub const SIZE: usize = 64;
    pub const FREE: u32 = u32::MAX;
    #[doc(hidden)]
    pub const OFF_GEN: usize = std::mem::offset_of!(Row, generation);
    #[doc(hidden)]
    pub const OFF_FLAGS: usize = std::mem::offset_of!(Row, flags);
    #[doc(hidden)]
    pub const OFF_POS: usize = std::mem::offset_of!(Row, pos);
    #[doc(hidden)]
    pub const OFF_VEL: usize = std::mem::offset_of!(Row, vel);
    #[doc(hidden)]
    pub const OFF_HALF_WIDTH: usize = std::mem::offset_of!(Row, half_width);
    #[doc(hidden)]
    pub const OFF_HEIGHT: usize = std::mem::offset_of!(Row, height);
    #[doc(hidden)]
    pub const OFF_GRAVITY: usize = std::mem::offset_of!(Row, gravity);
    #[doc(hidden)]
    pub const OFF_FLASH: usize = std::mem::offset_of!(Row, flash);
    #[doc(hidden)]
    pub const OFF_LAYER: usize = std::mem::offset_of!(Row, layer);
    #[doc(hidden)]
    pub const OFF_DENSITY: usize = std::mem::offset_of!(Row, density);
    #[doc(hidden)]
    pub const OFF_DIRTY: usize = std::mem::offset_of!(Row, dirty);
    #[doc(hidden)]
    pub const OFF_HEALTH: usize = std::mem::offset_of!(Row, health);
    #[doc(hidden)]
    pub const OFF_FLAMMABILITY: usize = std::mem::offset_of!(Row, flammability);
    #[doc(hidden)]
    pub const OFF_BURNED: usize = std::mem::offset_of!(Row, burned);

    #[doc(hidden)]
    pub fn free() -> Row {
        Row { generation: Row::FREE, ..Zeroable::zeroed() }
    }

    #[doc(hidden)]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    #[doc(hidden)]
    pub fn flags(&self) -> u32 {
        self.flags
    }

    #[doc(hidden)]
    pub fn pos(&self) -> [f32; 2] {
        self.pos
    }

    #[doc(hidden)]
    pub fn height(&self) -> f32 {
        self.height
    }

    #[doc(hidden)]
    pub fn dirty(&self) -> u32 {
        self.dirty
    }

    #[doc(hidden)]
    pub const FLIP: u32 = 1;
    #[doc(hidden)]
    pub const VISIBLE: u32 = 2;
    #[doc(hidden)]
    pub const COLLIDES: u32 = 4;
    #[doc(hidden)]
    pub const ON_GROUND: u32 = 8;
    #[doc(hidden)]
    pub const HIT_WALL: u32 = 16;
    #[doc(hidden)]
    pub const SENSES: u32 = 32;
    #[doc(hidden)]
    pub const IGNORES_LIQUID: u32 = 64;
    /// Read only: set from the burn state, never written back.
    #[doc(hidden)]
    pub const BURNING: u32 = 128;
    /// Read only: the actor is driven by a recorded track (`Actors::set_input`).
    #[doc(hidden)]
    pub const ECHO: u32 = 256;
    /// Read only: how many steps the actor takes in this tick (`ActorTime::steps`), 0 to 4,
    /// in three bits from here.
    #[doc(hidden)]
    pub const STEPS_SHIFT: u32 = 9;
    #[doc(hidden)]
    pub const STEPS_BITS: u32 = 3;
    /// Read only: a time bubble sets the actor's rate to something other than 1, so that its
    /// coroutine's `wait` counts its own steps instead of the world's ticks.
    #[doc(hidden)]
    pub const TIMED: u32 = 4096;
    #[doc(hidden)]
    pub const FRAME_EVENTS: u32 = 8192;
    /// Read only: its animation has played every pass it repeats (`Anim::finished`).
    #[doc(hidden)]
    pub const ANIM_FINISHED: u32 = 16384;
    #[doc(hidden)]
    pub const SURVIVES_LEVEL: u32 = 32768;
    /// Read only: the way it faces (`Actors::facing`), the number of its `Facing` in three
    /// bits from here.
    #[doc(hidden)]
    pub const FACING_SHIFT: u32 = 16;
    #[doc(hidden)]
    pub const FACING_BITS: u32 = 3;
}

const _: () = assert!(std::mem::size_of::<Row>() == Row::SIZE);

/// A handle to an actor. Stays valid (and reports "gone") after the actor is removed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ActorId {
    index: u32,
    generation: u32,
}

impl ActorId {
    /// A number that identifies this handle exactly; used to pass handles through Lua.
    pub fn to_number(self) -> f64 {
        self.index as f64 + self.generation as f64 * 1_048_576.0
    }
    #[doc(hidden)]
    pub fn index(self) -> usize {
        self.index as usize
    }
    #[doc(hidden)]
    pub fn generation(self) -> u32 {
        self.generation
    }

    pub fn from_number(n: f64) -> ActorId {
        let n = n.max(0.0) as u64;
        ActorId { index: (n % 1_048_576) as u32, generation: (n / 1_048_576) as u32 }
    }

    #[doc(hidden)]
    pub fn from_parts(index: u32, generation: u32) -> ActorId {
        ActorId { index, generation }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Actor {
    /// Feet, centre.
    pub pos: Vec2,
    pub prev: Vec2,
    pub vel: Vec2,
    pub half_width: f32,
    pub height: f32,
    /// Added to the vertical speed every tick.
    pub gravity: f32,
    /// Blocked by solid terrain and tiles.
    pub collides: bool,
    /// Ledges up to this many pixels are climbed while walking, and a standing actor steps down
    /// ground up to this many pixels lower without leaving the ground. 0 turns off both.
    pub step_up: u8,
    pub on_ground: bool,
    /// Was stopped by a wall in any of its steps this tick (a fast time bubble gives it more
    /// than one); kept as it was through a tick it takes no step.
    pub hit_wall: bool,
    pub sheet: Option<SheetId>,
    pub anim: Anim,
    pub layer: u8,
    pub flip: bool,
    /// 0..1 white flash that fades by itself.
    pub flash: f32,
    pub visible: bool,
    /// Bit set of tags; see `Actors::tag`.
    pub tags: u32,
    /// A light carried by the actor. Radius 0 means none.
    pub light_radius: f32,
    pub light_color: Color,
    pub light_intensity: f32,
    /// Above 0, the carried light is a spot (SPEC 9.4): it shines along `light_dir` within
    /// this many radians of it, out to its radius. 0, the default, is a point light. A
    /// guard's lantern is a spot its script turns.
    pub light_angle: f32,
    /// Where a spot light points, a unit vector. (1, 0) by default.
    pub light_dir: Vec2,
    /// Feels the elements: each tick the engine takes what its box touches in the terrain
    /// (`contact`) and reports changes as `Sensed` events. Off by default; a Lua behaviour
    /// that defines `shocked`, `touched_fire`, `entered_liquid` or `left_liquid` turns it on.
    pub senses: bool,
    /// Feels no liquid. By default every actor is pushed up by the liquid round it, by the
    /// liquid's density over its own, and slowed by it; with this set it gets neither, and
    /// its contact is not taken unless it senses or can burn. Off by default.
    pub ignores_liquid: bool,
    /// Its density, on the scale of the material table (water 100, oil 80), for floating.
    /// 60 by default, so it floats with three fifths of it in water.
    pub density: f32,
    /// What its box touched in the terrain at the start of this tick, unless it ignores
    /// liquid and neither senses nor can burn; all zero then.
    pub contact: Contact,
    /// How much health it has, for the game to show or read: a number its script keeps
    /// (`self.health`). The engine itself does nothing with it. 0 by default.
    pub health: f32,
    /// How readily it catches fire, 0 to 1: the chance in each tick that touching burning
    /// terrain sets it alight, and how strongly it then burns. 0, the default, never burns:
    /// nothing sets it alight, `Actors::ignite` included.
    pub flammability: f32,
    /// The heat in its box, on the terrain's scale (`Field::Heat`), at which it catches
    /// fire whatever it touches. 48 by default, the heat wood catches at.
    pub ignition_heat: u8,
    /// How many ticks it burns once it catches, unless something puts it out. 240 by default.
    pub burn_ticks: u32,
    /// Whether it burns, how long it has left and how long it has burned.
    pub burn: Burn,
    /// Its own time, which time bubbles (`Time::bubble`) speed up or slow down.
    pub time: ActorTime,
    /// Reports its animation's frame events (`Anim::events`) as `Sensed::FrameEvent`, one
    /// for each event of each step it takes. Off by default; a Lua behaviour that defines
    /// `frame_event` turns it on.
    pub frame_events: bool,
    /// How faint a noise it hears (SPEC 15.4): above 0, it is told of the loudest noise
    /// that reaches it in a tick louder than this and the noise floor, by a `Sensed::Heard`
    /// event (Lua's `heard` hook). 0, the default, hears nothing and costs nothing. A
    /// behaviour that defines `heard` gives an actor with none `DEFAULT_HEARING` (0.25).
    pub hearing: f32,
    /// Survives a level change (`Ctx::enter_level`, SPEC 8.8): leaving a level removes every
    /// other actor, and entering one puts this actor's feet at the entry point asked for.
    /// Set it on the player and on whatever travels with it. Off by default.
    pub survives_level: bool,
}

/// An actor's own time (SPEC 15.4). Outside every time bubble it is the default: one step
/// a tick. Inside one, `count` grows by the bubble's rate each tick and the actor takes a
/// step, moving and running its behaviour, for each whole unit it gathers.
pub use crate::bubbles::{ActorTime, MAX_SPEED};
#[cfg(feature = "save")]
pub use crate::bubbles::ActorTimeSave;

/// An actor's fire (SPEC 15.4). Plain data, kept in snapshots and the state hash.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Burn {
    /// Ticks until it goes out by itself; 0 while it does not burn.
    pub ticks_left: u32,
    /// How fiercely it burns, 0 to 1: its flammability when it caught, 1 while in a liquid
    /// that burns. For the game's damage.
    pub strength: f32,
    /// Ticks it has burned since it last caught. Kept after it goes out.
    pub ticks: u32,
    /// Ticks left of the charred look after it went out (`BurnLook::charred_ticks`).
    pub charred: u32,
}

impl Burn {
    pub fn burning(&self) -> bool {
        self.ticks_left > 0
    }
}

/// How a burning actor looks and what its fire does round it (SPEC 15.4). One
/// for the whole pool, `Actors::burn_look`. None of it costs anything while nothing burns.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BurnLook {
    /// Flame and smoke particles rise from a burning actor's box. On.
    pub flames: bool,
    /// The particle kinds they use, set up by the engine when the first flame is made:
    /// 24 and 25 (the weather uses 26 to 31).
    pub flame_kind: u8,
    pub smoke_kind: u8,
    /// Flames and smoke a tick, at strength 1, for a box 8 pixels wide; a wider box makes
    /// more. 0.8 and 0.25.
    pub flame_rate: f32,
    pub smoke_rate: f32,
    /// The flames' colours, sRGB, picked from at random, and the smoke's.
    pub flame_colours: [[u8; 3]; 3],
    pub smoke_colour: [u8; 3],
    /// A burning actor carries a flickering light, on top of its own. On.
    pub light: bool,
    pub light_radius: f32,
    pub light_color: Color,
    pub light_intensity: f32,
    /// The tint its sprite flickers toward while it burns; `None` for none.
    pub tint: Option<Color>,
    /// The tint it has just after it goes out, fading over `charred_ticks`; `None` for none.
    pub charred: Option<Color>,
    pub charred_ticks: u32,
    /// Every this many ticks a burning actor sets alight what burns under its feet
    /// (`ignite_circle`), and heats the terrain there to `spread_heat`. 15, four times a
    /// second at 60 ticks; 0 for never.
    pub spread_every: u32,
    /// 0, the default, heats nothing. Heat keeps the terrain's heat moving wherever a burning
    /// actor stood, which costs: 100 burning actors heating rock to 50 cost 0.74 ms a tick
    /// against 0.02 ms without (SPEC 19.5).
    pub spread_heat: u8,
    /// Every this many ticks of burning, a `Sensed::Crackled` event (the Lua hook
    /// `crackled(self)`) for the game to play a sound with. 20; 0 for none. The engine
    /// makes no sound by itself.
    pub crackle_every: u32,
}

impl Default for BurnLook {
    fn default() -> Self {
        BurnLook {
            flames: true,
            flame_kind: 24,
            smoke_kind: 25,
            flame_rate: 0.8,
            smoke_rate: 0.25,
            flame_colours: [[255, 226, 120], [255, 150, 40], [220, 70, 20]],
            smoke_colour: [70, 66, 64],
            light: true,
            light_radius: 40.0,
            light_color: Color::linear(1.0, 0.5, 0.15),
            light_intensity: 1.6,
            tint: Some(Color::linear(1.0, 0.55, 0.3)),
            charred: Some(Color::linear(0.3, 0.27, 0.25)),
            charred_ticks: 300,
            spread_every: 15,
            spread_heat: 0,
            crackle_every: 20,
        }
    }
}

/// A number from 0 to 1 mixed from three others, with no generator: for the looks of fire,
/// which must not change the game's random sequence.
fn mix01(a: u32, b: u32, c: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b) ^ c.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Why an actor's fire went out.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PutOut {
    /// Its burn time ran out.
    Time,
    /// It came into a liquid that does not burn: this one.
    Liquid(Material),
    /// Rain fell on it: its column is open to the sky and the rain is above
    /// `Actors::rain_puts_out`.
    Rain,
    /// The game or a script called `extinguish`.
    Called,
}

impl PutOut {
    /// The name Lua's `extinguished(self, why)` receives.
    pub fn name(self) -> &'static str {
        match self {
            PutOut::Time => "time",
            PutOut::Liquid(_) => "liquid",
            PutOut::Rain => "rain",
            PutOut::Called => "called",
        }
    }
}

impl Default for Actor {
    fn default() -> Self {
        Actor {
            pos: Vec2::ZERO,
            prev: Vec2::ZERO,
            vel: Vec2::ZERO,
            half_width: 3.0,
            height: 8.0,
            gravity: 0.22,
            collides: true,
            step_up: 2,
            on_ground: false,
            hit_wall: false,
            sheet: None,
            anim: Anim::default(),
            layer: 100,
            flip: false,
            flash: 0.0,
            visible: true,
            tags: 0,
            light_radius: 0.0,
            light_color: Color::WHITE,
            light_intensity: 1.0,
            light_angle: 0.0,
            light_dir: Vec2::X,
            senses: false,
            ignores_liquid: false,
            density: 60.0,
            contact: Contact::default(),
            health: 0.0,
            flammability: 0.0,
            ignition_heat: 48,
            burn_ticks: 240,
            burn: Burn::default(),
            time: ActorTime::default(),
            frame_events: false,
            hearing: 0.0,
            survives_level: false,
        }
    }
}

impl Actor {
    pub fn at(pos: Vec2) -> Actor {
        Actor { pos, prev: pos, ..Default::default() }
    }

    /// World-space box as (min, max).
    pub fn bounds(&self) -> (Vec2, Vec2) {
        (self.pos + Vec2::new(-self.half_width, -self.height), self.pos + Vec2::new(self.half_width, 0.0))
    }

    /// Centre of the body.
    pub fn center(&self) -> Vec2 {
        self.pos - Vec2::new(0.0, self.height * 0.5)
    }
}

#[derive(Copy, Clone)]
struct Slot {
    generation: u32,
    actor: Option<Actor>,
    /// The way the actor faces (`Actors::facing`). Beside the actor and not in it, so that
    /// `Actor` and its state hash are what they were before there was a facing.
    facing: Facing,
    /// How deep it presses snow (`Actors::set_press`). Beside the actor for the same reason.
    press: u8,
    material: Option<u8>,
}

impl Slot {
    fn never_used() -> Slot {
        Slot { generation: 0, actor: None, facing: Facing::default(), press: 0, material: None }
    }
}

/// A named hook that can be sent to every actor at once with `Actors::broadcast`. Made by
/// `Actors::hook`, which registers the name once; sending it later allocates nothing.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Hook(u16);

impl Hook {
    #[doc(hidden)]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One argument of a broadcast hook. Scripts receive a number, a vector or an actor handle.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum HookArg {
    Number(f64),
    Vector(Vec2),
    Actor(ActorId),
}

/// A hook waiting to be run on every actor whose behaviour defines it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Broadcast {
    pub hook: Hook,
    count: u8,
    args: [HookArg; Broadcast::MAX_ARGS],
}

impl Broadcast {
    /// The most arguments one broadcast can carry.
    pub const MAX_ARGS: usize = 4;

    pub fn args(&self) -> &[HookArg] {
        &self.args[..self.count as usize]
    }

    #[cfg(feature = "save")]
    fn from_parts(hook: Hook, args: &[HookArg]) -> Broadcast {
        let count = args.len().min(Broadcast::MAX_ARGS);
        let mut out = Broadcast { hook, count: count as u8, args: [HookArg::Number(0.0); Broadcast::MAX_ARGS] };
        out.args[..count].copy_from_slice(&args[..count]);
        out
    }
}

/// The most broadcasts that can wait at once. More are dropped and counted.
pub const MAX_BROADCASTS: usize = 64;

/// A change in what an actor that senses touches, found at the start of a tick.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Sensed {
    /// A discharge reached its box, with this charge: once in each tick a discharge did.
    Shocked(u8),
    /// It touched a burning pixel, having touched none.
    TouchedFire,
    /// It came into a liquid, having been in none: this one.
    EnteredLiquid(Material),
    /// It left the last liquid it was in.
    LeftLiquid,
    /// It caught fire. Sent for any actor, sensing or not.
    Ignited,
    /// Its fire went out, for this reason. Sent for any actor, sensing or not.
    Extinguished(PutOut),
    /// It burns on: every `BurnLook::crackle_every` ticks of its fire, for a sound.
    Crackled,
    /// Its animation reached a frame event: the user data text of a cel or a tag in its
    /// Aseprite file, by its name as a hook (`Actors::hook_name`). Sent for an actor with
    /// `frame_events` on, at the step that reached it.
    FrameEvent(Hook),
    /// A noise reached it, the loudest of its tick above its `hearing` and the noise floor:
    /// where the noise was made and how loud it was where the actor is (SPEC 15.4).
    Heard { pos: Vec2, loudness: f32 },
}

impl Sensed {
    /// The name of the Lua hook it runs.
    pub fn hook(self) -> &'static str {
        match self {
            Sensed::Shocked(_) => "shocked",
            Sensed::TouchedFire => "touched_fire",
            Sensed::EnteredLiquid(_) => "entered_liquid",
            Sensed::LeftLiquid => "left_liquid",
            Sensed::Ignited => "ignited",
            Sensed::Extinguished(_) => "extinguished",
            Sensed::Crackled => "crackled",
            Sensed::FrameEvent(_) => "frame_event",
            Sensed::Heard { .. } => "heard",
        }
    }
}

/// What an actor sensed.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SensedEvent {
    pub actor: ActorId,
    pub what: Sensed,
}

/// The most sensed events that can wait at once. More are dropped and counted.
pub const MAX_SENSED: usize = 256;

/// Whether an actor came into a liquid or left it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SplashKind {
    Entered,
    Left,
}

/// An actor crossed a liquid surface: where, how fast, and in which liquid. The game chooses
/// what is seen (`Actors::splashes`). A sound the game sets with
/// `ctx.audio.materials.set_splash` is played for every splash by the engine, louder the faster
/// the crossing; with none set the engine is silent.
///
/// Reported for every actor that feels liquid, whether it `senses` or not, and never for one
/// with `ignores_liquid`. It comes when the share of the actor's box in liquid goes from zero
/// to more than zero (`Entered`) or back (`Left`), and not while the actor bobs at the
/// surface with part of it under. There is no minimum speed: an actor spawned already in a
/// liquid reports `Entered` on its first tick with whatever velocity it has, so a game that
/// wants only real plunges filters by `vel`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Splash {
    pub actor: ActorId,
    pub kind: SplashKind,
    /// The actor's position, the centre of its feet, at the tick it crossed.
    pub pos: Vec2,
    /// The actor's velocity at that tick, in pixels per tick.
    pub vel: Vec2,
    /// The liquid it came into; for `Left`, the liquid it was in.
    pub liquid: Material,
}

/// The most splashes that can wait at once. More are dropped and counted.
pub const MAX_SPLASHES: usize = 64;

/// The most actors that can be driven by recorded input at once (`Actors::set_input`).
pub const MAX_ECHOES: usize = 32;

/// An actor driven by a track, and how far into it the actor is: its own tick, counted
/// from when it was given the track.
#[derive(Clone, Debug)]
struct Echo {
    actor: ActorId,
    track: InputTrack,
    at: u32,
    /// False for a track a script gave during the scripts' run, until that tick ends: the
    /// actor's hooks may have run already, so it reads its first frame in the next tick.
    started: bool,
}

/// World Save DTO for [`Actors`], including echoes, queues, and [`Noises`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActorsSave {
    pub tag_names: Vec<String>,
    pub hook_names: Vec<String>,
    pub slots: Vec<(u32, Option<ActorSave>)>,
    /// Free slot indices below `slots.len()`, in exact LIFO order.
    pub free_used: Vec<u32>,
    pub broadcasts: Vec<BroadcastSave>,
    pub sensed: Vec<SensedEventSave>,
    pub called: Vec<SensedEventSave>,
    pub splashes: Vec<SplashSave>,
    pub echoes: Vec<EchoSave>,
    pub noises: NoiseStateSave,
    pub noise_rules: NoiseRulesSave,
    pub rain_puts_out: f32,
    pub burn_look: BurnLookSave,
    /// The materials scripts made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script_materials: Vec<crate::script_materials::ScriptMaterialSave>,
}

#[cfg(feature = "save")]
impl ActorsSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.slots.len() * std::mem::size_of::<(u32, Option<ActorSave>)>()
            + self.free_used.len() * std::mem::size_of::<u32>()
            + self.echoes.iter().map(|e| e.track.frames.len() * std::mem::size_of::<InputFrameSave>()).sum::<usize>()
    }
}

/// World Save DTO for one [`Actor`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActorSave {
    pub pos: [f32; 2],
    pub prev: [f32; 2],
    pub vel: [f32; 2],
    pub half_width: f32,
    pub height: f32,
    pub gravity: f32,
    pub collides: bool,
    pub step_up: u8,
    pub on_ground: bool,
    pub hit_wall: bool,
    pub sheet: Option<String>,
    pub anim: AnimSave,
    pub layer: u8,
    pub flip: bool,
    pub flash: f32,
    pub visible: bool,
    pub tags: Vec<String>,
    pub light_radius: f32,
    pub light_color: [f32; 3],
    pub light_intensity: f32,
    pub light_angle: f32,
    pub light_dir: [f32; 2],
    pub senses: bool,
    pub ignores_liquid: bool,
    pub density: f32,
    pub contact: ContactSave,
    pub health: f32,
    pub flammability: f32,
    pub ignition_heat: u8,
    pub burn_ticks: u32,
    pub burn: BurnSave,
    pub time: ActorTimeSave,
    pub frame_events: bool,
    pub hearing: f32,
    /// Absent in a save made before levels (and left out when false, so that a game with no level saves what format 5 did): such an actor does not survive.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub survives_level: bool,
    /// The way it faces (`Actors::facing`). Left out while it is the default, which it is for every actor of a side-view game that never calls `Actors::face`, so that such a game saves what it did before there was a facing.
    #[serde(default, skip_serializing_if = "Facing::is_default")]
    pub facing: Facing,
    /// How deep it presses snow (`Actors::press`). Left out while 0, so that a game that never presses saves what it did before footprints.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub press: u8,
    /// The script material it is drawn with (`Actors::material`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<u8>,
}

#[cfg(feature = "save")]
fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// World Save DTO for [`Contact`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContactSave {
    pub liquid: f32,
    pub liquid_material: Option<u8>,
    pub liquid_density: u8,
    pub displaced_density: f32,
    pub liquid_drag: f32,
    pub depth: u8,
    pub burning: bool,
    pub heat: u8,
    pub charge: u8,
    pub struck: u8,
    pub gas: Option<u8>,
}

/// World Save DTO for [`Burn`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurnSave {
    pub ticks_left: u32,
    pub strength: f32,
    pub ticks: u32,
    pub charred: u32,
}

/// World Save DTO for [`BurnLook`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurnLookSave {
    pub flames: bool,
    pub flame_kind: u8,
    pub smoke_kind: u8,
    pub flame_rate: f32,
    pub smoke_rate: f32,
    pub flame_colours: [[u8; 3]; 3],
    pub smoke_colour: [u8; 3],
    pub light: bool,
    pub light_radius: f32,
    pub light_color: [f32; 3],
    pub light_intensity: f32,
    pub tint: Option<[f32; 3]>,
    pub charred: Option<[f32; 3]>,
    pub charred_ticks: u32,
    pub spread_every: u32,
    pub spread_heat: u8,
    pub crackle_every: u32,
}

/// World Save DTO for [`HookArg`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum HookArgSave {
    Number(f64),
    Vector([f32; 2]),
    Actor(u32, u32),
}

/// World Save DTO for [`Broadcast`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BroadcastSave {
    pub hook: String,
    pub args: Vec<HookArgSave>,
}

/// World Save DTO for [`PutOut`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PutOutSave {
    Time,
    Liquid(u8),
    Rain,
    Called,
}

/// World Save DTO for [`Sensed`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SensedSave {
    Shocked(u8),
    TouchedFire,
    EnteredLiquid(u8),
    LeftLiquid,
    Ignited,
    Extinguished(PutOutSave),
    Crackled,
    FrameEvent(String),
    Heard { pos: [f32; 2], loudness: f32 },
}

/// World Save DTO for [`SensedEvent`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SensedEventSave {
    pub actor: (u32, u32),
    pub what: SensedSave,
}

/// World Save DTO for [`Splash`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplashSave {
    pub actor: (u32, u32),
    pub entered: bool,
    pub pos: [f32; 2],
    pub vel: [f32; 2],
    pub liquid: u8,
}

/// World Save DTO for one active actor echo track.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EchoSave {
    pub actor: (u32, u32),
    pub track: InputTrackSave,
    pub at: u32,
    pub started: bool,
}

/// What the state hash writes before a facing that is not the default.
const FACING_TAG: u8 = 0xfa;
/// What the state hash writes before a press depth that is not 0.
const PRESS_TAG: u8 = 0xf0;
const MATERIAL_TAG: u8 = 0xfb;

/// The fastest an actor moves on each axis, in pixels per tick. Movement goes one pixel at a time.
/// A velocity that is not a number counts as none, and each axis is held to `MAX_SPEED`.
fn tame(v: Vec2) -> Vec2 {
    let axis = |x: f32| if x.is_finite() { x.clamp(-MAX_SPEED, MAX_SPEED) } else { 0.0 };
    Vec2::new(axis(v.x), axis(v.y))
}

/// A copy of the actor pool's state, for `Engine::save`. It holds only the slots that were
/// ever used, so a game with fifty actors saves fifty slots, whatever the pool's size.
#[derive(Default)]
#[doc(hidden)]
pub struct ActorsSnapshot {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: usize,
    broadcasts: Vec<Broadcast>,
    sensed: Vec<SensedEvent>,
    called: Vec<SensedEvent>,
    splashes: Vec<Splash>,
    echoes: Vec<Echo>,
    noises: NoiseState,
    script_materials: ScriptMaterials,
}

impl Clone for ActorsSnapshot {
    fn clone(&self) -> Self {
        let mut out = ActorsSnapshot::default();
        out.clone_from(self);
        out
    }

    fn clone_from(&mut self, from: &Self) {
        self.slots.clone_from(&from.slots);
        self.free.clone_from(&from.free);
        self.live = from.live;
        self.broadcasts.clone_from(&from.broadcasts);
        self.sensed.clone_from(&from.sensed);
        self.called.clone_from(&from.called);
        self.splashes.clone_from(&from.splashes);
        self.echoes.clone_from(&from.echoes);
        self.noises = from.noises;
        self.script_materials.clone_from(&from.script_materials);
    }
}

pub struct Actors {
    slots: Vec<Slot>,
    free: Vec<u32>,
    tag_names: Vec<String>,
    live: usize,
    /// One past the highest slot ever used; scripts only mirror this many rows.
    high_water: usize,
    hook_names: Vec<String>,
    /// Broadcasts waiting for the scripts' next run. Never grows past `MAX_BROADCASTS`.
    broadcasts: Vec<Broadcast>,
    dropped_broadcasts: u32,
    /// What actors sensed, waiting for the scripts' next run. Never grows past `MAX_SENSED`.
    sensed: Vec<SensedEvent>,
    dropped_sensed: u32,
    /// Fires set or put out by `ignite` and `extinguish`, waiting for the next `sense` to
    /// join `sensed`, so that Rust sees them in the next `update` and the scripts in their
    /// next run, whenever in the tick they were called.
    called: Vec<SensedEvent>,
    /// Liquid surfaces actors crossed, for the next `update`. Never grows past `MAX_SPLASHES`.
    splashes: Vec<Splash>,
    dropped_splashes: u32,
    /// Rain above this (the weather's `rain` reading) puts out an actor whose column is open
    /// to the sky, and keeps it from catching. 0.3 by default.
    pub rain_puts_out: f32,
    /// How burning actors look and what their fire does round them.
    pub burn_look: BurnLook,
    /// Whether any actor burned at the last `sense`, so that `burn_world` costs nothing
    /// while none does.
    any_burning: bool,
    /// The actors driven by recorded input instead of the live input. Never grows past
    /// `MAX_ECHOES`.
    echoes: Vec<Echo>,
    /// Whether an actor's time may differ from the default, so that `clock` puts every
    /// actor's back once the last bubble is gone, and costs nothing after.
    timed: bool,
    /// How many living actors press snow, so that `press_snow` costs nothing while none
    /// does. Not saved: `restore` and `load_save` count it again.
    pressing: usize,
    /// How many living actors are drawn with each script material, so that
    /// `material_slots_in_use` reads 16 counts instead of the pool. Not saved: `restore` and
    /// `load_save` count it again.
    wearers: [u32; MAX_SCRIPT_MATERIALS],
    /// The noises of this tick, which actors with `hearing` hear at its end (SPEC 15.4).
    pub noises: Noises,
    /// The materials scripts made (SPEC 14.3): snapshotted, saved and hashed with the actors.
    pub script_materials: ScriptMaterials,
}

/// The handle for a hook name, registering it on first use.
fn intern(names: &mut Vec<String>, name: &str) -> Hook {
    match names.iter().position(|n| n == name) {
        Some(i) => Hook(i as u16),
        None => {
            assert!(names.len() < u16::MAX as usize, "too many hook names");
            names.push(name.to_string());
            Hook((names.len() - 1) as u16)
        }
    }
}

/// Queues a sensed event, or counts it dropped when the queue is full.
fn queue(sensed: &mut Vec<SensedEvent>, dropped: &mut u32, actor: ActorId, what: Sensed) {
    if sensed.len() == MAX_SENSED {
        *dropped += 1;
    } else {
        sensed.push(SensedEvent { actor, what });
    }
}

impl Actors {
    pub fn new(capacity: usize) -> Actors {
        Actors {
            slots: (0..capacity).map(|_| Slot::never_used()).collect(),
            free: (0..capacity as u32).rev().collect(),
            tag_names: Vec::new(),
            live: 0,
            high_water: 0,
            hook_names: Vec::new(),
            broadcasts: Vec::with_capacity(MAX_BROADCASTS),
            dropped_broadcasts: 0,
            sensed: Vec::with_capacity(MAX_SENSED),
            dropped_sensed: 0,
            called: Vec::with_capacity(MAX_SENSED),
            splashes: Vec::with_capacity(MAX_SPLASHES),
            dropped_splashes: 0,
            rain_puts_out: 0.3,
            burn_look: BurnLook::default(),
            any_burning: false,
            echoes: Vec::with_capacity(MAX_ECHOES),
            timed: false,
            pressing: 0,
            wearers: [0; MAX_SCRIPT_MATERIALS],
            noises: Noises::new(capacity),
            script_materials: ScriptMaterials::default(),
        }
    }

    /// Adds an actor. Returns `None` when the pool is full.
    pub fn spawn(&mut self, mut actor: Actor) -> Option<ActorId> {
        let index = self.free.pop()?;
        actor.prev = actor.pos;
        let slot = &mut self.slots[index as usize];
        slot.actor = Some(actor);
        slot.facing = Facing::default();
        slot.press = 0;
        slot.material = None;
        self.live += 1;
        self.high_water = self.high_water.max(index as usize + 1);
        Some(ActorId { index, generation: slot.generation })
    }

    pub fn despawn(&mut self, id: ActorId) {
        if self.alive(id) {
            let slot = &mut self.slots[id.index as usize];
            slot.actor = None;
            slot.generation += 1;
            self.pressing -= usize::from(slot.press != 0);
            slot.press = 0;
            if let Some(m) = slot.material.take() {
                self.wearers[usize::from(m)] -= 1;
            }
            self.echoes.retain(|e| e.actor != id);
            self.free.push(id.index);
            self.live -= 1;
        }
    }

    /// Removes what a level owns of the actors (SPEC 8.8): every actor not marked
    /// `survives_level`, and what waits to be told of that level, its places and its actors:
    /// broadcasts, sensed events and splashes.
    #[doc(hidden)]
    pub fn leave_level(&mut self) {
        for index in 0..self.high_water {
            let slot = &self.slots[index];
            if slot.actor.as_ref().is_some_and(|a| !a.survives_level) {
                self.despawn(ActorId { index: index as u32, generation: slot.generation });
            }
        }
        self.broadcasts.clear();
        self.sensed.clear();
        self.called.clear();
        self.splashes.clear();
    }

    /// Puts the feet of every actor marked `survives_level` at `at`, at rest.
    #[doc(hidden)]
    pub fn place_survivors(&mut self, at: Vec2) {
        for a in self.slots[..self.high_water].iter_mut().filter_map(|s| s.actor.as_mut()).filter(|a| a.survives_level) {
            (a.pos, a.prev, a.vel) = (at, at, Vec2::ZERO);
        }
    }

    pub fn alive(&self, id: ActorId) -> bool {
        self.slots.get(id.index as usize).is_some_and(|s| s.generation == id.generation && s.actor.is_some())
    }

    pub fn get(&self, id: ActorId) -> Option<&Actor> {
        self.slots.get(id.index as usize).filter(|s| s.generation == id.generation)?.actor.as_ref()
    }

    pub fn get_mut(&mut self, id: ActorId) -> Option<&mut Actor> {
        self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation)?.actor.as_mut()
    }

    /// The way it faces: the way it last moved in a world seen from above, or was last told
    /// to face (`face`). `Facing::South` until then. In a side view no movement turns it
    /// (`Actor::flip` is the side view's facing), so it stays as it was set.
    pub fn facing(&self, id: ActorId) -> Option<Facing> {
        self.slots.get(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()).map(|s| s.facing)
    }

    /// Turns it without moving it: a guard placed looking west. Its next movement in a
    /// world seen from above turns it again. Does nothing for an actor that is gone.
    pub fn face(&mut self, id: ActorId, facing: Facing) {
        if let Some(slot) = self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()) {
            slot.facing = facing;
        }
    }

    /// How many pixels deep it presses snow as it walks (SPEC 13.3): 0, the default, presses
    /// none. `None` for an actor that is gone.
    pub fn press(&self, id: ActorId) -> Option<u8> {
        self.slots.get(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()).map(|s| s.press)
    }

    /// Sets how many pixels deep it presses snow: a footprint is that deep where its feet
    /// were. Kept in snapshots and World Saves. Does nothing for an actor that is gone.
    pub fn set_press(&mut self, id: ActorId, depth: u8) {
        if let Some(slot) = self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()) {
            self.pressing = self.pressing + usize::from(depth != 0) - usize::from(slot.press != 0);
            slot.press = depth;
        }
    }

    /// The script material slot it is drawn with (`ScriptMaterials`), or `None` for the plain
    /// sprite. `None` too for an actor that is gone.
    pub fn material(&self, id: ActorId) -> Option<u8> {
        self.slots.get(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()).and_then(|s| s.material)
    }

    /// Draws it with script material `slot`, or plain with `None`. Kept in snapshots, World
    /// Saves and the state hash. A slot `script_materials` does not hold is refused, so every
    /// World Save loads. Does nothing for an actor that is gone.
    pub fn set_material(&mut self, id: ActorId, slot: Option<u8>) -> Result<(), String> {
        if let Some(m) = slot
            && usize::from(m) >= self.script_materials.len()
        {
            return Err(format!("there is no material {m}: {} made, with material.load or material.wgsl", self.script_materials.len()));
        }
        if let Some(s) = self.slots.get_mut(id.index as usize).filter(|s| s.generation == id.generation && s.actor.is_some()) {
            if let Some(old) = std::mem::replace(&mut s.material, slot) {
                self.wearers[usize::from(old)] -= 1;
            }
            if let Some(new) = slot {
                self.wearers[usize::from(new)] += 1;
            }
        }
        Ok(())
    }

    /// The script material slots some live actor is drawn with, one bit each: the renderer
    /// compiles only these. Costs the same whatever the size of the pool.
    pub fn material_slots_in_use(&self) -> u16 {
        self.wearers.iter().enumerate().filter(|(_, n)| **n != 0).fold(0, |bits, (m, _)| bits | 1 << m)
    }

    /// Presses footprints into the snow where actors that press walked in the last tick
    /// (SPEC 13.3), through the terrain's edit log. Costs nothing while none presses, in a
    /// world seen from above or in one without terrain.
    pub fn press_snow(&self, world: &mut World) {
        if self.pressing == 0 || world.view() == View::TopDown {
            return;
        }
        let Some(terrain) = &mut world.terrain else { return };
        for slot in &self.slots[..self.high_water] {
            if let (Some(a), depth @ 1..) = (&slot.actor, slot.press) {
                footprints::press(a, depth, terrain);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = (ActorId, &Actor)> {
        self.slots[..self.high_water].iter().enumerate().filter_map(|(i, s)| Some((ActorId { index: i as u32, generation: s.generation }, s.actor.as_ref()?)))
    }

    /// Finds the tag of every live actor on `id` again by name after the sheet reloaded
    /// (`Anim::refind_tag`): `old` are its tag names before, `sheet` the sheet now. Returns
    /// the names that are gone and that some actor played, once each.
    pub fn refind_tags(&mut self, id: SheetId, old: &[String], sheet: &SpriteSheet) -> Vec<String> {
        let mut missing: Vec<String> = Vec::new();
        for actor in self.slots[..self.high_water].iter_mut().filter_map(|s| s.actor.as_mut()).filter(|a| a.sheet == Some(id)) {
            if let Err(name) = actor.anim.refind_tag(old, sheet)
                && !missing.iter().any(|m| m == name)
            {
                missing.push(name.to_string());
            }
        }
        missing
    }

    /// The bit for a named tag, registering the name on first use. At most 32 tags.
    pub fn tag(&mut self, name: &str) -> u32 {
        self.try_tag(name).expect("at most 32 actor tags are supported")
    }

    /// The bit for a named tag, registering the name on first use, or `None` when 32 names
    /// are taken already.
    pub fn try_tag(&mut self, name: &str) -> Option<u32> {
        if let Some(bit) = self.tag_bit(name) {
            return Some(bit);
        }
        if self.tag_names.len() == 32 {
            return None;
        }
        self.tag_names.push(name.to_string());
        Some(1 << (self.tag_names.len() - 1))
    }

    /// The bit for a tag name already registered. A name never registered is on no actor.
    pub fn tag_bit(&self, name: &str) -> Option<u32> {
        self.tag_names.iter().position(|n| n == name).map(|i| 1 << i)
    }

    /// The name of tag number `index` (0 to 31: the bit `1 << index`), if one was registered.
    pub fn tag_name(&self, index: u32) -> Option<&str> {
        self.tag_names.get(index as usize).map(String::as_str)
    }

    #[doc(hidden)]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// One past the highest slot ever used.
    #[doc(hidden)]
    pub fn used(&self) -> usize {
        self.high_water
    }

    /// The actor in a slot, with its handle.
    #[doc(hidden)]
    pub fn at_slot(&self, slot: u32) -> Option<(ActorId, &Actor)> {
        let s = self.slots.get(slot as usize)?;
        Some((ActorId { index: slot, generation: s.generation }, s.actor.as_ref()?))
    }

    #[doc(hidden)]
    pub fn at_slot_mut(&mut self, slot: u32) -> Option<(ActorId, &mut Actor)> {
        let s = self.slots.get_mut(slot as usize)?;
        Some((ActorId { index: slot, generation: s.generation }, s.actor.as_mut()?))
    }

    /// Captures all actor slots, tags, hooks, queues, echoes, and noises for a World Save.
    /// `sheet_name` resolves a [`SheetId`] to its asset name so `Actors` stays decoupled from `Assets`.
    #[cfg(feature = "save")]
    pub fn to_save<'a>(&self, sheet_name: impl Fn(SheetId) -> Option<&'a str>) -> Result<ActorsSave, String> {
        let mut slots = Vec::with_capacity(self.high_water);
        for (slot_idx, slot) in self.slots[..self.high_water].iter().enumerate() {
            let actor_save = match &slot.actor {
                None => None,
                Some(a) => {
                    let sheet = match a.sheet {
                        None => None,
                        Some(sid) => {
                            let name = sheet_name(sid)
                                .ok_or_else(|| format!("actor slot {slot_idx} references unloaded or unknown sprite sheet id {}", sid.0))?;
                            Some(name.to_string())
                        }
                    };
                    let mut tags = Vec::new();
                    for bit in 0..32u32 {
                        if a.tags & (1 << bit) != 0 {
                            let name = self
                                .tag_name(bit)
                                .ok_or_else(|| format!("actor slot {slot_idx} carries unregistered tag bit {bit}"))?;
                            tags.push(name.to_string());
                        }
                    }
                    Some(ActorSave {
                        pos: a.pos.into(),
                        prev: a.prev.into(),
                        vel: a.vel.into(),
                        half_width: a.half_width,
                        height: a.height,
                        gravity: a.gravity,
                        collides: a.collides,
                        step_up: a.step_up,
                        on_ground: a.on_ground,
                        hit_wall: a.hit_wall,
                        sheet,
                        anim: a.anim.to_save(),
                        layer: a.layer,
                        flip: a.flip,
                        flash: a.flash,
                        visible: a.visible,
                        tags,
                        light_radius: a.light_radius,
                        light_color: [a.light_color.r, a.light_color.g, a.light_color.b],
                        light_intensity: a.light_intensity,
                        light_angle: a.light_angle,
                        light_dir: a.light_dir.into(),
                        senses: a.senses,
                        ignores_liquid: a.ignores_liquid,
                        density: a.density,
                        contact: ContactSave {
                            liquid: a.contact.liquid,
                            liquid_material: a.contact.liquid_material.map(Material::id),
                            liquid_density: a.contact.liquid_density,
                            displaced_density: a.contact.displaced_density,
                            liquid_drag: a.contact.liquid_drag,
                            depth: a.contact.depth,
                            burning: a.contact.burning,
                            heat: a.contact.heat,
                            charge: a.contact.charge,
                            struck: a.contact.struck,
                            gas: a.contact.gas.map(Material::id),
                        },
                        health: a.health,
                        flammability: a.flammability,
                        ignition_heat: a.ignition_heat,
                        burn_ticks: a.burn_ticks,
                        burn: BurnSave { ticks_left: a.burn.ticks_left, strength: a.burn.strength, ticks: a.burn.ticks, charred: a.burn.charred },
                        time: ActorTimeSave { rate: a.time.rate, count: a.time.count, steps: a.time.steps },
                        frame_events: a.frame_events,
                        hearing: a.hearing,
                        survives_level: a.survives_level,
                        facing: slot.facing,
                        press: slot.press,
                        material: slot.material,
                    })
                }
            };
            slots.push((slot.generation, actor_save));
        }

        let encode_sensed = |ev: &SensedEvent| SensedEventSave {
            actor: (ev.actor.index() as u32, ev.actor.generation()),
            what: match ev.what {
                Sensed::Shocked(s) => SensedSave::Shocked(s),
                Sensed::TouchedFire => SensedSave::TouchedFire,
                Sensed::EnteredLiquid(m) => SensedSave::EnteredLiquid(m.id()),
                Sensed::LeftLiquid => SensedSave::LeftLiquid,
                Sensed::Ignited => SensedSave::Ignited,
                Sensed::Extinguished(out) => SensedSave::Extinguished(match out {
                    PutOut::Time => PutOutSave::Time,
                    PutOut::Liquid(m) => PutOutSave::Liquid(m.id()),
                    PutOut::Rain => PutOutSave::Rain,
                    PutOut::Called => PutOutSave::Called,
                }),
                Sensed::Crackled => SensedSave::Crackled,
                Sensed::FrameEvent(h) => SensedSave::FrameEvent(self.hook_name(h).to_string()),
                Sensed::Heard { pos, loudness } => SensedSave::Heard { pos: pos.into(), loudness },
            },
        };

        let hw = self.high_water as u32;
        let free_used: Vec<u32> = self.free.iter().copied().filter(|&idx| idx < hw).collect();
        let (noises, noise_rules) = self.noises.to_save();
        let bl = self.burn_look;
        Ok(ActorsSave {
            tag_names: self.tag_names.clone(),
            hook_names: self.hook_names.clone(),
            slots,
            free_used,
            broadcasts: self
                .broadcasts
                .iter()
                .map(|b| BroadcastSave {
                    hook: self.hook_name(b.hook).to_string(),
                    args: b
                        .args()
                        .iter()
                        .map(|a| match *a {
                            HookArg::Number(n) => HookArgSave::Number(n),
                            HookArg::Vector(v) => HookArgSave::Vector(v.into()),
                            HookArg::Actor(id) => HookArgSave::Actor(id.index() as u32, id.generation()),
                        })
                        .collect(),
                })
                .collect(),
            sensed: self.sensed.iter().map(encode_sensed).collect(),
            called: self.called.iter().map(encode_sensed).collect(),
            splashes: self
                .splashes
                .iter()
                .map(|s| SplashSave {
                    actor: (s.actor.index() as u32, s.actor.generation()),
                    entered: s.kind == SplashKind::Entered,
                    pos: s.pos.into(),
                    vel: s.vel.into(),
                    liquid: s.liquid.id(),
                })
                .collect(),
            echoes: self
                .echoes
                .iter()
                .map(|e| EchoSave {
                    actor: (e.actor.index() as u32, e.actor.generation()),
                    track: e.track.to_save(),
                    at: e.at,
                    started: e.started,
                })
                .collect(),
            noises,
            noise_rules,
            rain_puts_out: self.rain_puts_out,
            burn_look: BurnLookSave {
                flames: bl.flames,
                flame_kind: bl.flame_kind,
                smoke_kind: bl.smoke_kind,
                flame_rate: bl.flame_rate,
                smoke_rate: bl.smoke_rate,
                flame_colours: bl.flame_colours,
                smoke_colour: bl.smoke_colour,
                light: bl.light,
                light_radius: bl.light_radius,
                light_color: [bl.light_color.r, bl.light_color.g, bl.light_color.b],
                light_intensity: bl.light_intensity,
                tint: bl.tint.map(|c| [c.r, c.g, c.b]),
                charred: bl.charred.map(|c| [c.r, c.g, c.b]),
                charred_ticks: bl.charred_ticks,
                spread_every: bl.spread_every,
                spread_heat: bl.spread_heat,
                crackle_every: bl.crackle_every,
            },
            script_materials: self.script_materials.to_save(),
        })
    }

    /// Validates an [`ActorsSave`] against this pool's capacity, registered tags, and loaded
    /// sprite sheets without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(&self, save: &ActorsSave, find_sheet: impl Fn(&str) -> Option<SheetId>) -> Result<(), String> {
        let cap = self.slots.len();
        let slots = &save.slots;
        ScriptMaterials::check_save(&save.script_materials)?;
        if slots.len() > cap {
            return Err(format!(
                "world save needs {} actor slots, but this engine's actor pool holds at most {}",
                slots.len(),
                cap
            ));
        }
        let mut empty_slots = vec![false; slots.len()];
        let mut all_tags: HashSet<&str> = self.tag_names.iter().map(String::as_str).collect();
        for name in &save.tag_names {
            all_tags.insert(name.as_str());
        }
        for (i, (_, actor_opt)) in slots.iter().enumerate() {
            match actor_opt {
                None => empty_slots[i] = true,
                Some(a) => {
                    if let Some(sheet_name) = &a.sheet
                        && find_sheet(sheet_name).is_none()
                    {
                        return Err(format!("world save references missing sprite sheet '{sheet_name}' (actor slot {i})"));
                    }
                    Anim::check_save(&a.anim)?;
                    if let Some(m) = a.material
                        && usize::from(m) >= save.script_materials.len()
                    {
                        return Err(format!("world save draws actor slot {i} with script material {m}, and the save holds {}", save.script_materials.len()));
                    }
                    for tag in &a.tags {
                        all_tags.insert(tag.as_str());
                    }
                }
            }
        }
        if all_tags.len() > 32 {
            return Err(format!("world save requires {} actor tags, exceeding the 32-tag limit", all_tags.len()));
        }
        let mut seen_free = vec![false; slots.len()];
        for &idx in &save.free_used {
            let i = idx as usize;
            if i >= slots.len() {
                return Err(format!("world save actor free list index {idx} is out of range (slots: {})", slots.len()));
            }
            if seen_free[i] {
                return Err(format!("world save actor free list contains duplicate index {idx}"));
            }
            if !empty_slots[i] {
                return Err(format!("world save actor free list references living slot {idx}"));
            }
            seen_free[i] = true;
        }
        for (i, (&is_empty, &is_free)) in empty_slots.iter().zip(&seen_free).enumerate() {
            if is_empty && !is_free {
                return Err(format!("world save empty actor slot {i} is missing from free list"));
            }
        }
        if save.broadcasts.len() > MAX_BROADCASTS {
            return Err(format!("world save has {} broadcasts (max {})", save.broadcasts.len(), MAX_BROADCASTS));
        }
        for b in &save.broadcasts {
            if b.args.len() > Broadcast::MAX_ARGS {
                return Err(format!("world save broadcast '{}' has {} arguments (max {})", b.hook, b.args.len(), Broadcast::MAX_ARGS));
            }
        }
        if save.sensed.len() > MAX_SENSED {
            return Err(format!("world save has {} sensed events (max {})", save.sensed.len(), MAX_SENSED));
        }
        if save.called.len() > MAX_SENSED {
            return Err(format!("world save has {} queued fire events (max {})", save.called.len(), MAX_SENSED));
        }
        if save.splashes.len() > MAX_SPLASHES {
            return Err(format!("world save has {} splashes (max {})", save.splashes.len(), MAX_SPLASHES));
        }
        if save.echoes.len() > MAX_ECHOES {
            return Err(format!("world save has {} echoes (max {})", save.echoes.len(), MAX_ECHOES));
        }
        Noises::check_save(&save.noises, &save.noise_rules)?;
        Ok(())
    }

    /// Atomically restores a validated [`ActorsSave`].
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &ActorsSave, find_sheet: impl Fn(&str) -> Option<SheetId>) {
        // Pre-register saved tag and hook names in saved order so fresh engines get identical bit/hook IDs.
        for tag in &save.tag_names {
            let _ = self.try_tag(tag);
        }
        for hook in &save.hook_names {
            let _ = self.hook(hook);
        }
        let mut tag_bits: HashMap<&str, u32> = HashMap::new();
        for tag in &save.tag_names {
            if let Some(bit) = self.try_tag(tag) {
                tag_bits.insert(tag.as_str(), bit);
            }
        }
        for (_, actor_opt) in &save.slots {
            if let Some(a) = actor_opt {
                for tag in &a.tags {
                    if !tag_bits.contains_key(tag.as_str())
                        && let Some(bit) = self.try_tag(tag)
                    {
                        tag_bits.insert(tag.as_str(), bit);
                    }
                }
            }
        }

        let saved = save.slots.len();
        let cap = self.slots.len();
        let mut live = 0usize;
        let mut any_burning = false;
        for (i, (generation, actor_opt)) in save.slots.iter().enumerate() {
            let actor = actor_opt.as_ref().map(|a| {
                let sheet = a.sheet.as_deref().and_then(&find_sheet);
                let tags = a.tags.iter().fold(0u32, |mask, name| mask | tag_bits.get(name.as_str()).copied().unwrap_or(0));
                let built = Actor {
                    pos: a.pos.into(),
                    prev: a.prev.into(),
                    vel: a.vel.into(),
                    half_width: a.half_width,
                    height: a.height,
                    gravity: a.gravity,
                    collides: a.collides,
                    step_up: a.step_up,
                    on_ground: a.on_ground,
                    hit_wall: a.hit_wall,
                    sheet,
                    anim: Anim::from_save(&a.anim),
                    layer: a.layer,
                    flip: a.flip,
                    flash: a.flash,
                    visible: a.visible,
                    tags,
                    light_radius: a.light_radius,
                    light_color: Color::linear(a.light_color[0], a.light_color[1], a.light_color[2]),
                    light_intensity: a.light_intensity,
                    light_angle: a.light_angle,
                    light_dir: a.light_dir.into(),
                    senses: a.senses,
                    ignores_liquid: a.ignores_liquid,
                    density: a.density,
                    contact: Contact {
                        liquid: a.contact.liquid,
                        liquid_material: a.contact.liquid_material.map(Material::from_number),
                        liquid_density: a.contact.liquid_density,
                        displaced_density: a.contact.displaced_density,
                        liquid_drag: a.contact.liquid_drag,
                        depth: a.contact.depth,
                        burning: a.contact.burning,
                        heat: a.contact.heat,
                        charge: a.contact.charge,
                        struck: a.contact.struck,
                        gas: a.contact.gas.map(Material::from_number),
                    },
                    health: a.health,
                    flammability: a.flammability,
                    ignition_heat: a.ignition_heat,
                    burn_ticks: a.burn_ticks,
                    burn: Burn { ticks_left: a.burn.ticks_left, strength: a.burn.strength, ticks: a.burn.ticks, charred: a.burn.charred },
                    time: ActorTime { rate: a.time.rate, count: a.time.count, steps: a.time.steps },
                    frame_events: a.frame_events,
                    hearing: a.hearing,
                    survives_level: a.survives_level,
                };
                live += 1;
                any_burning |= built.burn.burning();
                built
            });
            let (facing, press) = actor_opt.as_ref().map_or((Facing::default(), 0), |a| (a.facing, a.press));
            let material = actor_opt.as_ref().and_then(|a| a.material);
            self.slots[i] = Slot { generation: *generation, actor, facing, press, material };
        }
        for slot in &mut self.slots[saved..self.high_water.max(saved)] {
            *slot = Slot::never_used();
        }
        self.free.clear();
        self.free.extend((saved as u32..cap as u32).rev());
        self.free.extend_from_slice(&save.free_used);
        self.live = live;
        self.high_water = saved;
        self.recount();

        let broadcasts: Vec<Broadcast> = save
            .broadcasts
            .iter()
            .map(|b| {
                let hook = self.hook(&b.hook);
                let args: Vec<HookArg> = b
                    .args
                    .iter()
                    .map(|a| match *a {
                        HookArgSave::Number(n) => HookArg::Number(n),
                        HookArgSave::Vector(v) => HookArg::Vector(v.into()),
                        HookArgSave::Actor(i, g) => HookArg::Actor(ActorId::from_parts(i, g)),
                    })
                    .collect();
                Broadcast::from_parts(hook, &args)
            })
            .collect();

        let decode_sensed = |hook_names: &mut Vec<String>, ev: &SensedEventSave| SensedEvent {
            actor: ActorId::from_parts(ev.actor.0, ev.actor.1),
            what: match &ev.what {
                SensedSave::Shocked(s) => Sensed::Shocked(*s),
                SensedSave::TouchedFire => Sensed::TouchedFire,
                SensedSave::EnteredLiquid(m) => Sensed::EnteredLiquid(Material::from_number(*m)),
                SensedSave::LeftLiquid => Sensed::LeftLiquid,
                SensedSave::Ignited => Sensed::Ignited,
                SensedSave::Extinguished(out) => Sensed::Extinguished(match *out {
                    PutOutSave::Time => PutOut::Time,
                    PutOutSave::Liquid(m) => PutOut::Liquid(Material::from_number(m)),
                    PutOutSave::Rain => PutOut::Rain,
                    PutOutSave::Called => PutOut::Called,
                }),
                SensedSave::Crackled => Sensed::Crackled,
                SensedSave::FrameEvent(name) => Sensed::FrameEvent(intern(hook_names, name)),
                SensedSave::Heard { pos, loudness } => Sensed::Heard { pos: (*pos).into(), loudness: *loudness },
            },
        };
        let sensed: Vec<SensedEvent> = save.sensed.iter().map(|e| decode_sensed(&mut self.hook_names, e)).collect();
        let called: Vec<SensedEvent> = save.called.iter().map(|e| decode_sensed(&mut self.hook_names, e)).collect();
        let splashes: Vec<Splash> = save
            .splashes
            .iter()
            .map(|s| Splash {
                actor: ActorId::from_parts(s.actor.0, s.actor.1),
                kind: if s.entered { SplashKind::Entered } else { SplashKind::Left },
                pos: s.pos.into(),
                vel: s.vel.into(),
                liquid: Material::from_number(s.liquid),
            })
            .collect();
        let echoes: Vec<Echo> = save
            .echoes
            .iter()
            .map(|e| Echo {
                actor: ActorId::from_parts(e.actor.0, e.actor.1),
                track: InputTrack::from_save(&e.track),
                at: e.at,
                started: e.started,
            })
            .collect();

        let bl = &save.burn_look;
        self.broadcasts = broadcasts;
        self.sensed = sensed;
        self.called = called;
        self.splashes = splashes;
        self.echoes = echoes;
        self.noises.load_save(&save.noises, &save.noise_rules);
        self.rain_puts_out = save.rain_puts_out;
        self.burn_look = BurnLook {
            flames: bl.flames,
            flame_kind: bl.flame_kind,
            smoke_kind: bl.smoke_kind,
            flame_rate: bl.flame_rate,
            smoke_rate: bl.smoke_rate,
            flame_colours: bl.flame_colours,
            smoke_colour: bl.smoke_colour,
            light: bl.light,
            light_radius: bl.light_radius,
            light_color: Color::linear(bl.light_color[0], bl.light_color[1], bl.light_color[2]),
            light_intensity: bl.light_intensity,
            tint: bl.tint.map(|[r, g, b]| Color::linear(r, g, b)),
            charred: bl.charred.map(|[r, g, b]| Color::linear(r, g, b)),
            charred_ticks: bl.charred_ticks,
            spread_every: bl.spread_every,
            spread_heat: bl.spread_heat,
            crackle_every: bl.crackle_every,
        };
        self.script_materials.load_save(&save.script_materials);
        self.any_burning = any_burning;
        self.timed = true;
    }

    /// The frontmost living actor whose box (`Actor::bounds`) holds the world point `at`: the
    /// one on the highest layer, and of those the one drawn last. For the tuning panel's
    /// inspector (SPEC 18.4); it looks at every actor.
    #[cfg(feature = "debug-overlay")]
    pub fn pick(&self, at: Vec2) -> Option<ActorId> {
        self.iter()
            .filter(|(_, a)| {
                let (min, max) = a.bounds();
                at.cmpge(min).all() && at.cmple(max).all()
            })
            .max_by_key(|(id, a)| (a.layer, id.index))
            .map(|(id, _)| id)
    }

    /// The handle for a named hook, registering the name on first use, as `tag` does.
    pub fn hook(&mut self, name: &str) -> Hook {
        intern(&mut self.hook_names, name)
    }

    /// The name a hook was registered with.
    pub fn hook_name(&self, hook: Hook) -> &str {
        &self.hook_names[hook.0 as usize]
    }

    /// Runs `hook` on every actor whose behaviour defines it, in the order scripted actors
    /// run, with up to `Broadcast::MAX_ARGS` arguments. Actors without the hook are skipped.
    ///
    /// The broadcast waits for the scripts' next run: later in this tick when sent from
    /// `Game::update`, which runs before the scripts, and in the next tick when sent after
    /// them. Until then it is listed by `broadcasts`, which is how Rust code sees it. It is
    /// part of engine snapshots, so a rewind replays it. Returns false, and counts it in
    /// `dropped_broadcasts`, when `MAX_BROADCASTS` are already waiting.
    pub fn broadcast(&mut self, hook: Hook, args: &[HookArg]) -> bool {
        assert!(args.len() <= Broadcast::MAX_ARGS, "a broadcast carries at most {} arguments", Broadcast::MAX_ARGS);
        if self.broadcasts.len() == MAX_BROADCASTS {
            self.dropped_broadcasts += 1;
            return false;
        }
        let mut b = Broadcast { hook, count: args.len() as u8, args: [HookArg::Number(0.0); Broadcast::MAX_ARGS] };
        b.args[..args.len()].copy_from_slice(args);
        self.broadcasts.push(b);
        true
    }

    /// The broadcasts waiting for the scripts' next run, oldest first.
    pub fn broadcasts(&self) -> &[Broadcast] {
        &self.broadcasts
    }

    /// How many broadcasts were dropped because the queue was full, since the start.
    pub fn dropped_broadcasts(&self) -> u32 {
        self.dropped_broadcasts
    }

    /// Forgets the waiting broadcasts. A build without scripts calls this after `update`.
    #[doc(hidden)]
    pub fn clear_broadcasts(&mut self) {
        self.broadcasts.clear();
    }

    /// Moves the waiting broadcasts into `into`, emptying the queue, for delivery.
    #[doc(hidden)]
    pub fn take_broadcasts(&mut self, into: &mut Vec<Broadcast>) {
        into.clear();
        into.append(&mut self.broadcasts);
    }

    /// What actors that sense the elements sensed, oldest first, waiting for the scripts'
    /// next run, which runs each as a hook on its actor: `shocked(self, strength)`,
    /// `touched_fire(self)`, `entered_liquid(self, material)` (the material's number) and
    /// `left_liquid(self)`. Found at the start of a tick, after `update` and the scripts,
    /// so Rust code sees them in the next `update`. Part of engine snapshots.
    pub fn sensed(&self) -> &[SensedEvent] {
        &self.sensed
    }

    /// How many sensed events were dropped because the queue was full, since the start.
    pub fn dropped_sensed(&self) -> u32 {
        self.dropped_sensed
    }

    /// Forgets the waiting sensed events. A build without scripts calls this after `update`.
    pub fn clear_sensed(&mut self) {
        self.sensed.clear();
    }

    /// Moves the waiting sensed events into `into`, emptying the queue, for delivery.
    #[doc(hidden)]
    pub fn take_sensed(&mut self, into: &mut Vec<SensedEvent>) {
        into.clear();
        into.append(&mut self.sensed);
    }

    /// The liquid surfaces actors crossed, oldest first, found at the start of a tick like
    /// `sensed` (after `update` and the scripts, so Rust code sees them in the next `update`)
    /// and gone after that `update`. Part of engine snapshots.
    pub fn splashes(&self) -> &[Splash] {
        &self.splashes
    }

    /// How many splashes were dropped because the list was full, since the start.
    pub fn dropped_splashes(&self) -> u32 {
        self.dropped_splashes
    }

    /// Forgets the waiting splashes. The engine calls this after `update` has seen them.
    pub fn clear_splashes(&mut self) {
        self.splashes.clear();
    }

    /// Sets an actor alight for at least `ticks` ticks, as a torch or a fire weapon does.
    /// Returns false, and does nothing, for an actor that is gone or has flammability 0.
    /// One already burning burns on for the longer of the two times.
    pub fn ignite(&mut self, id: ActorId, ticks: u32) -> bool {
        let Some(a) = self.get_mut(id) else { return false };
        if a.flammability <= 0.0 || ticks == 0 {
            return false;
        }
        let was = a.burn.burning();
        a.burn.ticks_left = a.burn.ticks_left.max(ticks);
        if !was {
            a.burn.strength = a.flammability.min(1.0);
            a.burn.ticks = 0;
            a.burn.charred = 0;
            queue(&mut self.called, &mut self.dropped_sensed, id, Sensed::Ignited);
        }
        true
    }

    /// Puts out an actor's fire. Returns false when it was not burning.
    pub fn extinguish(&mut self, id: ActorId) -> bool {
        let charred = self.burn_look.charred_ticks;
        let Some(a) = self.get_mut(id) else { return false };
        if !a.burn.burning() {
            return false;
        }
        a.burn.ticks_left = 0;
        a.burn.charred = charred;
        queue(&mut self.called, &mut self.dropped_sensed, id, Sensed::Extinguished(PutOut::Called));
        true
    }

    /// The actors on fire, for a game that applies damage.
    /// Drives an actor by recorded input instead of the live input: an echo (SPEC 15.4).
    /// While its Lua behaviour runs, `input` reads the track at the actor's own tick,
    /// counted from now; Rust code reads the same frame with `input(id)` and
    /// `Input::with_frame`. When a track that does not loop ends, the actor's input is
    /// empty. Giving an actor a new track starts it from its first frame. Returns false
    /// when the actor is gone, or when `MAX_ECHOES` actors already have a track.
    pub fn set_input(&mut self, id: ActorId, track: InputTrack) -> bool {
        self.give_track(id, track, true)
    }

    /// `set_input` from a script: the actor reads the track's first frame in the next tick.
    #[doc(hidden)]
    pub fn set_input_next_tick(&mut self, id: ActorId, track: InputTrack) -> bool {
        self.give_track(id, track, false)
    }

    fn give_track(&mut self, id: ActorId, track: InputTrack, started: bool) -> bool {
        if !self.alive(id) {
            return false;
        }
        if let Some(e) = self.echoes.iter_mut().find(|e| e.actor == id) {
            (e.track, e.at, e.started) = (track, 0, started);
            return true;
        }
        if self.echoes.len() == MAX_ECHOES {
            return false;
        }
        self.echoes.push(Echo { actor: id, track, at: 0, started });
        true
    }

    /// Gives an actor back to the live input. Returns false when it had no track.
    pub fn clear_input(&mut self, id: ActorId) -> bool {
        let before = self.echoes.len();
        self.echoes.retain(|e| e.actor != id);
        self.echoes.len() != before
    }

    /// The input an actor driven by a track reads in this tick, or `None` for one driven
    /// by the live input (or gone).
    pub fn input(&self, id: ActorId) -> Option<InputFrame> {
        self.input_at_step(id, 0)
    }

    /// The input an actor driven by a track reads in step `step` of this tick, counted from
    /// 0: for an echo in a fast time bubble, which takes more than one step a tick
    /// (`ActorTime::steps`) and reads a frame of its track for each.
    pub fn input_at_step(&self, id: ActorId, step: u32) -> Option<InputFrame> {
        self.echoes.iter().find(|e| e.actor == id && e.started).map(|e| e.track.frame(e.at.saturating_add(step)))
    }

    /// The track an actor is driven by and how many of its ticks it has played, or `None`.
    pub fn track(&self, id: ActorId) -> Option<(&InputTrack, u32)> {
        self.echoes.iter().find(|e| e.actor == id).map(|e| (&e.track, e.at))
    }

    /// Every actor driven by a track, in the order they were given one.
    pub fn echoes(&self) -> impl Iterator<Item = ActorId> + '_ {
        self.echoes.iter().map(|e| e.actor)
    }

    pub fn burning(&self) -> impl Iterator<Item = (ActorId, &Actor)> {
        self.iter().filter(|(_, a)| a.burn.burning())
    }

    /// Hears this tick's noises (SPEC 15.4): every actor with `hearing` above 0 gets a
    /// `Sensed::Heard` for the loudest noise that reached it above its hearing and the
    /// floor, which `rain` and the loudness of each thunder that arrived raise. After the
    /// actors and the materials have moved, so that ears are where the actors now stand
    /// and the materials' events are this tick's. Its ear is the middle of its box. The
    /// engine calls it at the end of every tick that moves the world; a benchmark may call
    /// it by hand. The noises waiting are used up.
    pub fn hear(&mut self, world: &World, rain: f32, thunder: impl Iterator<Item = f32>, tick_rate: u32) {
        let Actors { slots, noises, sensed, dropped_sensed, high_water, .. } = self;
        noises.ears.clear();
        for (i, slot) in slots[..*high_water].iter().enumerate() {
            if let Some(a) = &slot.actor
                && a.hearing > 0.0
            {
                let id = ActorId { index: i as u32, generation: slot.generation };
                noises.ears.push(Ear::new(id, a.pos - Vec2::new(0.0, a.height * 0.5), a.hearing));
            }
        }
        noises.hear(world, rain, thunder, tick_rate, |actor, n| queue(sensed, dropped_sensed, actor, Sensed::Heard { pos: n.pos, loudness: n.loudness }));
    }

    /// Takes what each actor that feels liquid, senses or can burn touches in the terrain, queues
    /// what changed for those that sense, and moves fires on: an actor catches from burning
    /// terrain (by its flammability, drawn from `rng`), from heat, or from lava, and goes
    /// out in a liquid that does not burn, in `rain` under open sky, or when its time is up.
    /// The engine calls this once a tick, after `update` and the scripts and before the
    /// terrain moves on, so that discharges made in this tick are felt.
    pub fn sense(&mut self, world: &World, rain: f32, rng: &mut Rng) {
        for e in self.called.drain(..) {
            queue(&mut self.sensed, &mut self.dropped_sensed, e.actor, e.what);
        }
        let terrain = world.terrain.as_ref();
        let raining = rain > self.rain_puts_out;
        let look = self.burn_look;
        let mut any_burning = false;
        for i in 0..self.high_water {
            let slot = &mut self.slots[i];
            let Some(a) = &mut slot.actor else { continue };
            let burns = a.flammability > 0.0 || a.burn.burning() || a.burn.charred > 0;
            if a.ignores_liquid && !a.senses && !burns {
                a.contact = Contact::default();
                continue;
            }
            let (min, max) = a.bounds();
            let c = terrain.map_or(Contact::default(), |t| t.contact(min, max));
            let was = std::mem::replace(&mut a.contact, c);
            let id = ActorId { index: i as u32, generation: slot.generation };
            if !a.ignores_liquid {
                let crossed = match (was.liquid > 0.0, c.liquid > 0.0) {
                    (false, true) => Some((SplashKind::Entered, c.liquid_material)),
                    (true, false) => Some((SplashKind::Left, was.liquid_material)),
                    _ => None,
                };
                if let Some((kind, liquid)) = crossed {
                    if self.splashes.len() == MAX_SPLASHES {
                        self.dropped_splashes += 1;
                    } else {
                        self.splashes.push(Splash { actor: id, kind, pos: a.pos, vel: a.vel, liquid: liquid.unwrap_or_default() });
                    }
                }
            }
            if burns {
                if let Some(what) = Self::fire(a, &c, terrain, raining && world.sky_y(a.pos.x) >= min.y, &look, rng) {
                    queue(&mut self.sensed, &mut self.dropped_sensed, id, what);
                }
                any_burning |= a.burn.burning();
            }
            if !a.senses {
                continue;
            }
            let mut feel = |what| queue(&mut self.sensed, &mut self.dropped_sensed, id, what);
            if c.struck > 0 {
                feel(Sensed::Shocked(c.struck));
            }
            if c.burning && !was.burning {
                feel(Sensed::TouchedFire);
            }
            match (was.liquid > 0.0, c.liquid > 0.0) {
                (false, true) => feel(Sensed::EnteredLiquid(c.liquid_material.unwrap_or_default())),
                (true, false) => feel(Sensed::LeftLiquid),
                _ => {}
            }
        }
        self.any_burning = any_burning;
    }

    /// One tick of an actor's fire, from what its box touches now and whether rain falls on
    /// it. Returns the event when it caught or went out.
    fn fire(a: &mut Actor, c: &Contact, terrain: Option<&Terrain>, rained_on: bool, look: &BurnLook, rng: &mut Rng) -> Option<Sensed> {
        // The liquid it is in: one that burns (oil) feeds the fire, lava sets it alight,
        // any other (water) puts it out.
        let liquid = c.liquid_material.filter(|_| c.liquid > 0.0);
        let feeds = liquid.is_some_and(|m| m == Material::Lava || terrain.is_some_and(|t| t.material_def(m).ignite_at > 0 || t.material_def(m).burn_heat > 0));
        let douses = liquid.filter(|_| !feeds);
        if a.burn.burning() {
            a.burn.ticks += 1;
            let out = if let Some(m) = douses {
                Some(PutOut::Liquid(m))
            } else if feeds {
                a.burn.ticks_left = a.burn.ticks_left.max(a.burn_ticks.max(1));
                a.burn.strength = 1.0;
                None
            } else if rained_on {
                Some(PutOut::Rain)
            } else {
                a.burn.ticks_left -= 1;
                (a.burn.ticks_left == 0).then_some(PutOut::Time)
            };
            if out.is_some() {
                a.burn.ticks_left = 0;
                a.burn.charred = look.charred_ticks;
            } else if look.crackle_every > 0 && a.burn.ticks % look.crackle_every == 0 {
                return Some(Sensed::Crackled);
            }
            return out.map(Sensed::Extinguished);
        }
        a.burn.charred = a.burn.charred.saturating_sub(1);
        // Nothing that would put it out at once lets it catch, so it does not flicker.
        if a.flammability <= 0.0 || douses.is_some() || rained_on {
            return None;
        }
        let lava = liquid == Some(Material::Lava);
        let catches = lava || c.heat >= a.ignition_heat || (c.burning && rng.chance(a.flammability));
        if !catches {
            return None;
        }
        a.burn = Burn { ticks_left: a.burn_ticks.max(1), strength: if feeds { 1.0 } else { a.flammability.min(1.0) }, ticks: 0, charred: 0 };
        Some(Sensed::Ignited)
    }

    /// What burning actors do round them, once a tick after `sense`: each sets alight the
    /// flammable actors whose boxes overlap its own (by their flammability, drawn from `rng`,
    /// unless they are in a liquid or in rain under open sky), heats and sets alight what
    /// burns under its feet every `BurnLook::spread_every` ticks, and gives off flames and
    /// smoke. Costs a pass over the pool, and nothing more, while nothing burns.
    pub fn burn_world(&mut self, world: &mut World, mut particles: Option<&mut dyn ParticleSink>, tick: u64, rain: f32, rng: &mut Rng) {
        if !self.any_burning {
            return;
        }
        let look = self.burn_look;
        let raining = rain > self.rain_puts_out;
        let mut kinds_set = false;
        for i in 0..self.high_water {
            if !self.slots[i].actor.as_ref().is_some_and(|a| a.burn.burning()) {
                continue;
            }
            let a = self.slots[i].actor.unwrap();
            let (amin, amax) = a.bounds();
            // To the actors it touches.
            for j in 0..self.high_water {
                let slot = &mut self.slots[j];
                let Some(b) = slot.actor.as_mut() else { continue };
                if j == i || b.flammability <= 0.0 || b.burn.burning() || b.contact.liquid > 0.0 {
                    continue;
                }
                let (bmin, bmax) = b.bounds();
                if !(amin.x < bmax.x && bmin.x < amax.x && amin.y < bmax.y && bmin.y < amax.y) {
                    continue;
                }
                if (raining && world.sky_y(b.pos.x) >= bmin.y) || !rng.chance(b.flammability) {
                    continue;
                }
                b.burn = Burn { ticks_left: b.burn_ticks.max(1), strength: b.flammability.min(1.0), ticks: 0, charred: 0 };
                let id = ActorId { index: j as u32, generation: slot.generation };
                queue(&mut self.sensed, &mut self.dropped_sensed, id, Sensed::Ignited);
            }
            // To the ground under its feet.
            let feet = a.pos + Vec2::new(0.0, 1.0);
            if look.spread_every > 0 && (tick + i as u64) % look.spread_every as u64 == 0
                && let Some(t) = world.terrain.as_mut()
            {
                let r = a.half_width.clamp(1.0, 4.0);
                if look.spread_heat > 0 {
                    t.heat_circle(feet, r, look.spread_heat);
                }
                t.ignite_circle(feet, r);
            }
            // Flames and smoke, from places in its box mixed from the tick and the slot.
            if look.flames
                && let Some(particles) = particles.as_deref_mut()
            {
                if !kinds_set {
                    particles.set_kind(look.flame_kind, ParticleKind { gravity: -0.05, drag: 0.08, bounce: 0.0, emissive: 1.6, fade_ticks: 8.0, collide: false, layer: 120, wind: 0.3, ..Default::default() });
                    particles.set_kind(look.smoke_kind, ParticleKind { gravity: -0.02, drag: 0.03, bounce: 0.0, emissive: 0.0, fade_ticks: 30.0, collide: false, layer: 119, wind: 0.6, ..Default::default() });
                    kinds_set = true;
                }
                let size = (a.half_width / 4.0).max(0.25) * a.burn.strength;
                let (t, k) = (tick as u32, i as u32);
                for (rate, smoke, salt) in [(look.flame_rate, false, 0u32), (look.smoke_rate, true, 1000)] {
                    let n = (rate * size + mix01(t, k, salt)) as u32;
                    for m in 0..n {
                        let r = |x: u32| mix01(t, k, salt + m * 8 + x);
                        let pos = Vec2::new(amin.x + (amax.x - amin.x) * r(1), amin.y + (amax.y - amin.y) * (0.3 + 0.7 * r(2)));
                        let vel = Vec2::new((r(3) - 0.5) * 0.3, -0.3 - 0.4 * r(4));
                        let (rgb, life, kind) = if smoke {
                            (look.smoke_colour, 50.0 + 30.0 * r(5), look.smoke_kind)
                        } else {
                            (look.flame_colours[(r(5) * 3.0) as usize % 3], 12.0 + 10.0 * r(6), look.flame_kind)
                        };
                        particles.spawn(Spawn { pos, vel, rgb, life, kind });
                    }
                }
            }
        }
    }

    /// The closest actor carrying any of `tags` within `radius` of `pos`.
    pub fn nearest(&self, pos: Vec2, tags: u32, radius: f32, exclude: Option<ActorId>) -> Option<ActorId> {
        self.iter()
            .filter(|(id, a)| a.tags & tags != 0 && Some(*id) != exclude)
            .map(|(id, a)| (id, a.center().distance(pos)))
            .filter(|(_, d)| *d <= radius)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Do two actors' boxes overlap?
    pub fn overlap(&self, a: ActorId, b: ActorId) -> bool {
        let (Some(a), Some(b)) = (self.get(a), self.get(b)) else { return false };
        let ((amin, amax), (bmin, bmax)) = (a.bounds(), b.bounds());
        amin.x < bmax.x && bmin.x < amax.x && amin.y < bmax.y && bmin.y < amax.y
    }

    /// Counts again what `pressing` and `wearers` keep, after the slots were put back.
    fn recount(&mut self) {
        self.pressing = 0;
        self.wearers = [0; MAX_SCRIPT_MATERIALS];
        for slot in self.slots[..self.high_water].iter().filter(|s| s.actor.is_some()) {
            self.pressing += usize::from(slot.press != 0);
            if let Some(m) = slot.material {
                self.wearers[usize::from(m)] += 1;
            }
        }
    }

    #[doc(hidden)]
    pub fn high_water(&self) -> usize {
        self.high_water
    }

    /// Copies the pool's state into `into`, reusing its memory.
    #[doc(hidden)]
    pub fn save(&self, into: &mut ActorsSnapshot) {
        into.slots.clear();
        into.slots.extend_from_slice(&self.slots[..self.high_water]);
        into.free.clone_from(&self.free);
        into.live = self.live;
        into.broadcasts.clone_from(&self.broadcasts);
        into.sensed.clone_from(&self.sensed);
        into.called.clone_from(&self.called);
        into.splashes.clone_from(&self.splashes);
        into.echoes.clone_from(&self.echoes);
        into.noises = self.noises.save_state();
        into.script_materials.clone_from(&self.script_materials);
    }

    /// Puts a saved state back. Handles made before the snapshot work again. Handles to
    /// actors spawned after it are dead only until a spawn reuses their slot: generations
    /// come from the snapshot alone, so that every replay from it agrees with the run that
    /// was recorded, and so a replay hands out the same handles again in the same order.
    /// Tag and hook names are not rewound: a name keeps its bit or its handle. Broadcasts
    /// that were waiting at the snapshot wait again.
    #[doc(hidden)]
    pub fn restore(&mut self, from: &ActorsSnapshot) {
        let saved = from.slots.len();
        self.slots[..saved].copy_from_slice(&from.slots);
        // Slots first used after the snapshot go back to never used.
        for slot in &mut self.slots[saved..self.high_water.max(saved)] {
            *slot = Slot::never_used();
        }
        self.free.clone_from(&from.free);
        self.live = from.live;
        self.high_water = saved;
        self.recount();
        self.broadcasts.clone_from(&from.broadcasts);
        self.sensed.clone_from(&from.sensed);
        self.called.clone_from(&from.called);
        self.splashes.clone_from(&from.splashes);
        self.echoes.clone_from(&from.echoes);
        self.noises.restore_state(from.noises);
        self.script_materials.clone_from(&from.script_materials);
        // The snapshot may hold actors in a bubble; `clock` checks.
        self.timed = true;
    }

    /// Adds every actor to a state hash: its slot, its generation and all of its fields.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut StateHash) {
        for (i, slot) in self.slots[..self.high_water].iter().enumerate() {
            hash.write_pod(&[i as u32, slot.generation]);
            if let Some(actor) = &slot.actor {
                hash.write_debug(actor);
                // Nothing while it faces the default, so hashes from before facings are unchanged.
                if slot.facing != Facing::default() {
                    hash.write_pod(&[FACING_TAG, slot.facing as u8]);
                }
                // Likewise nothing while it presses no snow.
                if slot.press != 0 {
                    hash.write_pod(&[PRESS_TAG, slot.press]);
                }
                if let Some(m) = slot.material {
                    hash.write_pod(&[MATERIAL_TAG, m]);
                }
            }
        }
        hash.write_pod(&(self.free.len() as u32));
        hash.write(bytemuck::cast_slice(&self.free));
        hash.write_pod(&(self.broadcasts.len() as u32));
        for b in &self.broadcasts {
            hash.write_debug(b);
        }
        // Nothing while nothing was sensed, so hashes from before sensing are unchanged.
        if !self.sensed.is_empty() {
            hash.write_pod(&(self.sensed.len() as u32));
            for e in &self.sensed {
                hash.write_debug(e);
            }
        }
        if !self.called.is_empty() {
            hash.write_pod(&(self.called.len() as u32));
            for e in &self.called {
                hash.write_debug(e);
            }
        }
        if !self.splashes.is_empty() {
            hash.write_pod(&(self.splashes.len() as u32));
            for e in &self.splashes {
                hash.write_debug(e);
            }
        }
        // Nothing without echoes, so hashes from before them are unchanged.
        if !self.echoes.is_empty() {
            hash.write_pod(&(self.echoes.len() as u32));
            for e in &self.echoes {
                hash.write_pod(&[e.actor.index, e.actor.generation, e.at, e.started as u32, e.track.is_looped() as u32, e.track.len() as u32]);
                hash.write(bytemuck::cast_slice(e.track.frames()));
            }
        }
        self.noises.hash_into(hash);
        self.script_materials.hash_into(hash);
    }

    /// The script-visible fields of a slot.
    #[doc(hidden)]
    pub fn row(&self, index: usize) -> Row {
        let slot = &self.slots[index];
        let Some(a) = &slot.actor else { return Row { generation: Row::FREE, ..Row::zeroed() } };
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        Row {
            generation: slot.generation,
            flags: flag(a.flip, Row::FLIP)
                | flag(a.visible, Row::VISIBLE)
                | flag(a.collides, Row::COLLIDES)
                | flag(a.on_ground, Row::ON_GROUND)
                | flag(a.hit_wall, Row::HIT_WALL)
                | flag(a.senses, Row::SENSES)
                | flag(a.ignores_liquid, Row::IGNORES_LIQUID)
                | flag(a.burn.burning(), Row::BURNING)
                | (a.time.steps as u32) << Row::STEPS_SHIFT
                | flag(a.time.rate != 1.0, Row::TIMED)
                | flag(a.frame_events, Row::FRAME_EVENTS)
                | flag(a.anim.finished(), Row::ANIM_FINISHED)
                | flag(a.survives_level, Row::SURVIVES_LEVEL)
                | (slot.facing as u32) << Row::FACING_SHIFT,
            pos: a.pos.into(),
            vel: a.vel.into(),
            half_width: a.half_width,
            height: a.height,
            gravity: a.gravity,
            flash: a.flash,
            layer: a.layer as f32,
            density: a.density,
            health: a.health,
            flammability: a.flammability,
            burned: a.burn.ticks,
            ..Row::zeroed()
        }
    }

    #[doc(hidden)]
    pub fn fill_rows(&self, rows: &mut [Row]) {
        for (i, row) in rows.iter_mut().enumerate() {
            *row = self.row(i);
        }
        for e in self.echoes.iter().filter(|e| e.started) {
            if let Some(row) = rows.get_mut(e.actor.index()) {
                row.flags |= Row::ECHO;
            }
        }
    }

    /// Writes back the fields a script changed, if the row still belongs to the same actor.
    #[doc(hidden)]
    pub fn apply_row(&mut self, index: usize, row: &Row) {
        let slot = &mut self.slots[index];
        if slot.generation != row.generation {
            return;
        }
        let Some(a) = &mut slot.actor else { return };
        a.pos = row.pos.into();
        a.vel = row.vel.into();
        a.half_width = row.half_width;
        a.height = row.height;
        a.gravity = row.gravity;
        a.flash = row.flash;
        a.layer = row.layer.clamp(0.0, 255.0) as u8;
        a.flip = row.flags & Row::FLIP != 0;
        a.visible = row.flags & Row::VISIBLE != 0;
        a.collides = row.flags & Row::COLLIDES != 0;
        a.senses = row.flags & Row::SENSES != 0;
        a.ignores_liquid = row.flags & Row::IGNORES_LIQUID != 0;
        a.frame_events = row.flags & Row::FRAME_EVENTS != 0;
        a.survives_level = row.flags & Row::SURVIVES_LEVEL != 0;
        a.density = row.density;
        a.health = row.health;
        a.flammability = row.flammability;
    }

    /// Runs each actor's clock for this tick, before the scripts: how many steps it takes,
    /// from the rate of the time bubbles round its centre. With no bubbles every actor takes
    /// one step, and this costs nothing once their clocks are back to the default.
    pub fn clock(&mut self, bubbles: &Bubbles) {
        if bubbles.is_empty() {
            if std::mem::take(&mut self.timed) {
                for a in self.slots[..self.high_water].iter_mut().filter_map(|s| s.actor.as_mut()) {
                    a.time = ActorTime::default();
                }
            }
            return;
        }
        self.timed = true;
        for a in self.slots[..self.high_water].iter_mut().filter_map(|s| s.actor.as_mut()) {
            // Coming into still time it stops, and is drawn where it stands.
            if a.time.advance(bubbles.rate_at(a.center())) {
                a.prev = a.pos;
            }
        }
    }

    /// Moves every actor one tick: gravity, collision with the world, animation. An actor
    /// takes as many steps as its clock says (`ActorTime::steps`): none, one or more. In a
    /// world seen from above (`World::view`) it has no gravity, walks eight ways, and turns
    /// its `facing` to its velocity as the tick starts, if it has one.
    pub fn step(&mut self, world: &World, sheets: &[SpriteSheet], dt_ms: f32) {
        // Each echo is a step further into its track for each step its actor takes; a
        // looped one wraps, so that equal states count equal.
        for e in &mut self.echoes {
            if !e.started {
                e.started = true;
                continue;
            }
            let steps = self.slots[e.actor.index()].actor.as_ref().map_or(1, |a| a.time.steps);
            e.at = e.at.saturating_add(steps as u32);
            if e.track.is_looped() && e.at as usize >= e.track.len() {
                e.at %= e.track.len().max(1) as u32;
            }
        }
        let Actors { slots, hook_names, sensed, dropped_sensed, .. } = self;
        for (index, slot) in slots[..self.high_water].iter_mut().enumerate() {
            let Some(a) = slot.actor.as_mut() else { continue };
            // Drawn from where it was before its first step in this tick; one that takes no
            // step keeps both, and is drawn part way between them (`ActorTime::blend`).
            if a.time.steps == 0 {
                continue;
            }
            a.prev = a.pos;
            let id = ActorId { index: index as u32, generation: slot.generation };
            let events = a.sheet.and_then(|s| sheets.get(s.0 as usize)).filter(|s| a.frame_events && s.has_events());
            // Seen from above it faces the way the game sends it this tick, read before a
            // wall takes an axis away, so that the number of steps it takes does not matter.
            if world.view() == View::TopDown {
                slot.facing = Facing::of(tame(a.vel)).unwrap_or(slot.facing);
            }
            // `hit_wall` says it hit a wall in any of its steps this tick: a later step, with
            // no speed left toward the wall, must not clear what an earlier one found.
            a.hit_wall = false;
            for _ in 0..a.time.steps {
                match world.view() {
                    View::Side => Self::step_one(a, world, sheets, dt_ms),
                    View::TopDown => top_down::step(a, world, sheets, dt_ms),
                }
                for name in events.iter().flat_map(|sheet| a.anim.events(sheet)) {
                    queue(sensed, dropped_sensed, id, Sensed::FrameEvent(intern(hook_names, name)));
                }
            }
        }
    }

    /// One step of one actor in a side view. Seen from above it is `top_down::step`.
    fn step_one(a: &mut Actor, world: &World, sheets: &[SpriteSheet], dt_ms: f32) {
        a.vel = tame(a.vel);
        a.vel.y = (a.vel.y + a.gravity).min(6.0);
        // Floating: every liquid in the box pushes it up by the density it displaces over the
        // actor's own, and slows it by its drag, each in proportion to its pixels.
        let c = a.contact;
        if !a.ignores_liquid && c.displaced_density > 0.0 {
            a.vel.y -= a.gravity * c.displaced_density / a.density.max(1.0);
            a.vel *= 1.0 - c.liquid_drag;
        }
        a.vel = tame(a.vel);
        a.flash = (a.flash - 0.08).max(0.0);
        if let Some(sheet) = a.sheet.and_then(|s| sheets.get(s.0 as usize)) {
            a.anim.tick(sheet, dt_ms);
        }
        if !a.collides {
            a.pos += a.vel;
            return;
        }
        let hits = |feet: Vec2| world.solid_box(feet + Vec2::new(-a.half_width, -a.height), feet + Vec2::new(a.half_width, 0.0));

        // An actor in solid ground, terrain that came to rest in it (thrown matter landing,
        // a pour, a paint) or was there when it spawned, is lifted to the first free place
        // above, up to its own height: otherwise every move would hit and it could never
        // move again.
        if hits(a.pos)
            && let Some(up) = (1..=a.height.ceil() as u32).find(|&up| !hits(a.pos - Vec2::new(0.0, up as f32)))
        {
            a.pos.y -= up as f32;
        }

        // Horizontal, one pixel at a time, stepping up small ledges. `hit_wall` is cleared
        // once a tick, in `step`, and only set here.
        let mut dx = a.vel.x;
        let mut stands = a.on_ground && a.vel.y >= 0.0 && dx.abs() > 0.001 && hits(a.pos + Vec2::Y);
        while dx.abs() > 0.001 {
            let s = dx.clamp(-1.0, 1.0);
            let next = a.pos + Vec2::new(s, 0.0);
            if !hits(next) {
                a.pos = next;
                if stands {
                    match (0..=a.step_up).find(|&down| hits(next + Vec2::new(0.0, down as f32 + 1.0))) {
                        Some(down) => a.pos.y += down as f32,
                        None => stands = false,
                    }
                }
            } else if let Some(up) = (1..=a.step_up).find(|&up| !hits(next - Vec2::new(0.0, up as f32))) {
                a.pos = next - Vec2::new(0.0, up as f32);
            } else {
                a.vel.x = 0.0;
                a.hit_wall = true;
                break;
            }
            dx -= s;
        }
        // Vertical.
        a.on_ground = false;
        let mut dy = a.vel.y;
        while dy.abs() > 0.001 {
            let s = dy.clamp(-1.0, 1.0);
            let next = a.pos + Vec2::new(0.0, s);
            if hits(next) {
                a.on_ground = s > 0.0;
                a.vel.y = 0.0;
                // Close the last fraction of a pixel so feet rest exactly on the surface.
                let snapped = Vec2::new(a.pos.x, if s > 0.0 { a.pos.y.ceil() } else { a.pos.y.floor() });
                if !hits(snapped) {
                    a.pos = snapped;
                }
                break;
            }
            a.pos = next;
            dy -= s;
        }
    }

    /// Iterates living actors with their interpolated draw position, optional sprite/tint, and
    /// lights for rendering in `voidlith-gfx`.
    #[doc(hidden)]
    pub fn for_each_draw(
        &self,
        alpha: f32,
        sheets: &[SpriteSheet],
        mut emit: impl FnMut(ActorDrawCmd),
    ) {
        let look = &self.burn_look;
        for (i, (a, material)) in self.slots[..self.high_water].iter().enumerate().filter_map(|(i, s)| Some((i, (s.actor.as_ref()?, s.material)))) {
            let p = a.prev.lerp(a.pos, a.time.blend(alpha));
            let burning = a.burn.burning();
            // A flicker that changes every tick of the fire, the same at every frame rate.
            let flicker = if burning { mix01(a.burn.ticks, i as u32, 7) } else { 0.0 };
            if a.visible
                && let Some(sheet) = a.sheet.and_then(|s| sheets.get(s.0 as usize))
            {
                let tint = if burning && let Some(c) = look.tint {
                    Some(Color::WHITE.lerp(c, 0.55 + 0.45 * flicker))
                } else if a.burn.charred > 0 && let Some(c) = look.charred {
                    Some(Color::WHITE.lerp(c, a.burn.charred as f32 / look.charred_ticks.max(1) as f32))
                } else {
                    None
                };
                emit(ActorDrawCmd::Sprite { sprite: sheet.sprite(&a.anim), pos: p, layer: a.layer, flip: a.flip, flash: a.flash, tint, material });
            }
            for light in self.lights_of(i, a, p).into_iter().flatten() {
                emit(ActorDrawCmd::Light(light));
            }
        }
    }

    /// The lights actor `a`, in slot `i`, gives off standing at `p`: the one it carries, and
    /// its fire's while it burns.
    fn lights_of(&self, i: usize, a: &Actor, p: Vec2) -> [Option<Light>; 2] {
        let carried = (a.light_radius > 0.0).then(|| {
            let at = p - Vec2::new(0.0, a.height * 0.6);
            let light = if a.light_angle > 0.0 { Light::spot(at, a.light_radius, a.light_dir, a.light_angle) } else { Light::point(at, a.light_radius) };
            light.color(a.light_color).intensity(a.light_intensity).shadow(Shadow::Soft(8.0))
        });
        let look = &self.burn_look;
        let fire = (a.burn.burning() && look.light).then(|| {
            // A flicker that changes every tick of the fire, the same at every frame rate.
            let flicker = mix01(a.burn.ticks, i as u32, 7);
            let at = p - Vec2::new(0.0, a.height * 0.5);
            let k = 0.5 + 0.5 * a.burn.strength;
            let light = Light::point(at, look.light_radius * (0.9 + 0.2 * flicker)).color(look.light_color).intensity(look.light_intensity * k * (0.75 + 0.5 * flicker));
            light.shadow(Shadow::Soft(8.0))
        });
        [carried, fire]
    }

    /// Every light the living actors give off where they are at this tick (SPEC 9.4): what
    /// `light_at` reads.
    #[doc(hidden)]
    pub fn each_light(&self, mut f: impl FnMut(Light)) {
        for (i, a) in self.slots[..self.high_water].iter().enumerate().filter_map(|(i, s)| Some((i, s.actor.as_ref()?))) {
            for light in self.lights_of(i, a, a.pos).into_iter().flatten() {
                f(light);
            }
        }
    }
}
