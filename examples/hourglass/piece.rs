//! The interface every set piece implements, and what the journey lends it: the `Stage`.
//!
//! # Filling in a set piece
//!
//! Each piece lives in its own file (`clifftop.rs` holds `Clifftop` and `Dawn`, then
//! `shaft.rs`, `caverns.rs`, `forge.rs`) and is one type that implements `SetPiece`. The
//! journey already lists every piece (`journey::PIECES`), so filling one in edits only its
//! own file and its own test, `tests/hourglass_<piece>.rs`. Keep the type's name.
//!
//! - **`setup`** builds the piece's world in the level the engine has entered for it (its map,
//!   named in `art.rs`, is loaded: `ctx.world.level()`): what the map's terrain layers
//!   made into terrain (the piece adds to it, and must not replace it with its own), lights, weather, the
//!   look (`ctx.gfx.settings`), the hero's place (`stage.hero.place`), the camera's bounds
//!   (`stage.bounds`) and the hazards (`stage.hazards`). Entering the level removed the last
//!   piece's tile maps, terrain, actors and lights, and the journey reset the look and the
//!   weather. A piece that draws its back wall itself calls `tiled::clear_tiles`. The
//!   journey cuts the camera to the hero after `setup`.
//! - **`tick`** runs once a tick of play, after the hero has moved and before the camera
//!   follows it. Call `stage.need(verb)` the first time the piece needs a verb, so the key
//!   prompt fades in for a person, and `stage.moment(name)` at each striking moment.
//! - **`draw`** adds what the piece shows each frame beyond its actors, terrain and maps:
//!   lights given to `frame.light`, water volumes, glows. The camera is already set.
//! - **`done`** is the journey's test that the piece is over: when it first says yes, the
//!   journey fades to the next piece.
//! - **`moments`** names every moment the piece photographs. The headless run saves a
//!   picture, `hourglass_<nn>_<piece>_<moment>.png`, in the tick the piece calls
//!   `stage.moment(name)`; tests check that each was taken.
//! - **`warm`** (optional) does the slow work that depends only on the piece's own files
//!   (reading its map, making a back wall pixel by pixel) and keeps it for `setup`. The
//!   journey runs it on a worker thread when the fade into the piece begins, so the frame
//!   that sets the piece up stays inside a sixtieth of a second.
//! - **`pilot`** makes the piece's Autopilot section (`autopilot::Section`): the scripted
//!   player that plays it, pressing keys as a person would.
//! - **`leave`** (optional) runs just before the journey clears the world for the next
//!   piece: copy from the world into the piece's own fields whatever a later piece reads.
//!   The finished piece is kept in `Past`: Dawn reads the Clifftop with
//!   `past.find::<Clifftop>()` in its `setup` (`None` when Dawn was started directly).
//! - **`rewound`** (optional) runs after every step of a rewind with the piece as it was
//!   before the step: carry over what the rewind must not take back.
//! - **`hash_into`** (optional) writes the piece's own state into the state hash that replays
//!   are checked with. Hash everything `tick` changes that is not in the engine.
//! - **`save`** and **`load`** put the piece's own state into a save of the world and take
//!   it out again (`ActorId::to_number`, and arrays for `Vec2`, since neither is serde).
//!   A game loaded from a save must hash and play on the same as the one saved.
//!
//! The piece's own state is cloned into every snapshot (`#[derive(Clone)]`), so a rewind
//! turns it back with the world. Keep it small, and keep handles (`ActorId`, `LightId`), not
//! copies of the world.

use super::art::Art;
use super::autopilot::Section;
use super::player::{Hazard, Hero, Verb};
use super::prompts::Prompts;
use voidlith::prelude::*;
use voidlith::world::materials::Phase;
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};
use std::any::Any;

/// One stretch of the journey, built round one striking moment. See the module's doc.
pub trait SetPiece: PieceBox + 'static {
    /// Builds the piece's world. `past` holds the pieces finished before it.
    fn setup(ctx: &mut Ctx, stage: &mut Stage, past: &Past) -> Self
    where
        Self: Sized;
    /// Prepares what `setup` needs that depends on nothing but the piece's files, and keeps
    /// it (in a `tiled::Shared`) for `setup` to take; `setup` makes it itself if it is not there.
    /// Run on a worker thread while the fade into the piece covers the picture.
    fn warm()
    where
        Self: Sized,
    {
    }
    /// The names of the moments the piece photographs, each passed to `Stage::moment`.
    fn moments() -> &'static [&'static str]
    where
        Self: Sized;
    /// A new Autopilot section that plays the piece from its start.
    fn pilot() -> Box<dyn Section>
    where
        Self: Sized;
    /// One tick of play.
    fn tick(&mut self, ctx: &mut Ctx, stage: &mut Stage);
    /// What the piece draws beyond its actors, terrain and maps.
    fn draw(&self, frame: &mut Frame, stage: &Stage) {
        let _ = (frame, stage);
    }
    /// The piece is over, and the journey moves on.
    fn done(&self, stage: &Stage) -> bool;
    /// Runs before the journey clears the world for the next piece.
    fn leave(&mut self, ctx: &mut Ctx) {
        let _ = ctx;
    }
    /// After a rewind has put the piece back as it was, with the piece as it was before:
    /// copy over what must survive the rewind (an echo to make, say). Downcast `before`
    /// with `before.as_any().downcast_ref::<Self>()`.
    fn rewound(&mut self, before: &dyn SetPiece) {
        let _ = before;
    }
    /// A moment that happens while time goes back, named by `rewound`, taken once: the
    /// journey photographs it after that step of the rewind.
    fn rewound_moment(&mut self) -> Option<&'static str> {
        None
    }
    /// Writes the piece's own state into the state hash.
    fn hash_into(&self, hash: &mut StateHash) {
        let _ = hash;
    }
    /// The piece's own state as bytes, for a save of the world (`Game::save_state`; the
    /// clips draw from one). `voidlith::save::to_json` of a small struct does it.
    fn save(&self) -> Result<Vec<u8>, String>;
    /// The piece as `save` left it. The world comes back from the save by itself: touch
    /// nothing else.
    fn load(bytes: &[u8]) -> Result<Self, String>
    where
        Self: Sized;
}

/// Cloning and downcasting for boxed pieces. Every `Clone` piece has it: derive `Clone`.
pub trait PieceBox {
    fn clone_box(&self) -> Box<dyn SetPiece>;
    fn as_any(&self) -> &dyn Any;
}

impl<T: SetPiece + Clone> PieceBox for T {
    fn clone_box(&self) -> Box<dyn SetPiece> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Clone for Box<dyn SetPiece> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// The pieces finished so far, in order, each with its index in `journey::PIECES`.
#[derive(Clone, Default)]
pub struct Past {
    pub(crate) pieces: Vec<(usize, Box<dyn SetPiece>)>,
}

impl Past {
    /// The finished piece of type `T`, if it was played.
    pub fn find<T: SetPiece>(&self) -> Option<&T> {
        self.pieces.iter().find_map(|(_, p)| p.as_any().downcast_ref::<T>())
    }
}

/// What the journey lends each piece: the hero, the camera, the hazards, the prompts and
/// the moments. It outlives the pieces; the journey resets what is per piece.
#[derive(Clone)]
pub struct Stage {
    pub hero: Hero,
    pub cam: Camera,
    /// The world rectangle (top-left, bottom-right) the camera keeps to. Set in `setup`.
    pub bounds: (Vec2, Vec2),
    /// What hurts the hero by touch. Emptied between pieces.
    pub hazards: Vec<Hazard>,
    pub prompts: Prompts,
    pub art: Art,
    /// The tick being played, and the tick the piece began.
    pub tick: u64,
    pub began: u64,
    /// The moments named in this tick, as (piece, moment), for the headless run to
    /// photograph. Emptied at the start of every tick.
    pub moments: Vec<(&'static str, &'static str)>,
    /// The running piece's name and its declared moments.
    pub(crate) piece: &'static str,
    pub(crate) declared: &'static [&'static str],
}

impl Stage {
    pub fn new(art: Art, view: Vec2) -> Stage {
        Stage {
            hero: Hero::default(),
            cam: Camera::new(view, view * 0.5).pixel_snap(true),
            bounds: (Vec2::ZERO, view),
            hazards: Vec::new(),
            prompts: Prompts::default(),
            art,
            tick: 0,
            began: 0,
            moments: Vec::new(),
            piece: "",
            declared: &[],
        }
    }

    /// Ticks since the piece began.
    pub fn ticks(&self) -> u64 {
        self.tick.saturating_sub(self.began)
    }

    /// A striking moment of the running piece happens in this tick: the headless run takes
    /// its picture. The name must be one of the piece's `moments`.
    pub fn moment(&mut self, name: &'static str) {
        assert!(self.declared.contains(&name), "{}: the moment {name} is not in its `moments`", self.piece);
        self.moments.push((self.piece, name));
    }

    /// The piece needs `verb` now: its key prompt fades in, if the player has never used it.
    pub fn need(&mut self, verb: Verb) {
        self.prompts.need(verb);
    }

    /// The hero's feet at the end of its last tick.
    pub fn hero_at(&self) -> Vec2 {
        self.hero.at
    }
}

/// Falling rock breaks on whoever it comes down on. A Fragment that an actor holds up rests
/// on it for good, and the engine only reports the Crush: here the Fragment crumbles to sand
/// where it is, and the hero under it is hurt. In a piece whose terrain makes no Fragments
/// there is no Crush to read.
pub fn rock_breaks_on_actors(ctx: &mut Ctx, stage: &mut Stage) {
    // Check hero crushes before removing any solid, so a Fragment that crushes another actor
    // earlier in the list still hurts the hero.
    let mut hero_hit = None;
    for crush in ctx.world.solids.crushes() {
        if Some(crush.actor) == stage.hero.id
            && let Some(rock) = ctx.world.solids.get(crush.solid).filter(|s| s.fragment)
        {
            let (min, max) = rock.bounds();
            hero_hit.get_or_insert((min + max) * 0.5);
        }
    }
    for k in 0..ctx.world.solids.crushes().len() {
        let crush = ctx.world.solids.crushes()[k];
        let World { solids, terrain, .. } = &mut ctx.world;
        let (Some(rock), Some(terrain)) = (solids.get(crush.solid).filter(|s| s.fragment), terrain.as_mut()) else { continue };
        let corner = rock.pos - terrain.origin.round().as_ivec2();
        for (at, pixel) in solids.pixels(crush.solid) {
            let (x, y) = (corner.x + at.x as i32, corner.y + at.y as i32);
            if x >= 0 && y >= 0 {
                let def = terrain.material_def(pixel.material);
                let loose = if def.phase == Phase::Static && def.burn_heat == 0 { Material::Sand } else { pixel.material };
                terrain.remake_pixel(x as u32, y as u32, Some((pixel.rgba, loose)));
            }
        }
        solids.remove(crush.solid);
    }
    if let Some(at) = hero_hit {
        stage.hero.hurt(ctx, at, 1.0);
    }
}

/// What a save keeps of the stage. The art is the game's own; the piece's name comes back
/// with the journey's phase.
#[derive(Serialize, Deserialize)]
pub struct StageSave {
    hero: super::player::HeroSave,
    cam: Camera,
    bounds: ([f32; 2], [f32; 2]),
    hazards: Vec<([f32; 2], [f32; 2], f32)>,
    prompts: Prompts,
    tick: u64,
    began: u64,
}

impl Stage {
    pub fn to_save(&self) -> StageSave {
        StageSave {
            hero: self.hero.to_save(),
            cam: self.cam,
            bounds: (self.bounds.0.into(), self.bounds.1.into()),
            hazards: self.hazards.iter().map(|h| (h.min.into(), h.max.into(), h.damage)).collect(),
            prompts: self.prompts,
            tick: self.tick,
            began: self.began,
        }
    }

    pub fn load_save(&mut self, save: StageSave) {
        self.hero = Hero::from_save(save.hero);
        self.cam = save.cam;
        self.bounds = (save.bounds.0.into(), save.bounds.1.into());
        self.hazards = save
            .hazards
            .into_iter()
            .map(|(min, max, damage)| Hazard {
                min: min.into(),
                max: max.into(),
                damage,
            })
            .collect();
        self.prompts = save.prompts;
        (self.tick, self.began) = (save.tick, save.began);
        self.moments.clear();
    }
}
