//! Timed effect objects (SPEC.md section 10.1). Spawn one in `update`; the engine advances it
//! every tick, draws it every frame, and removes it when it ends. An effect is plain data:
//! a few settings, each a `Tween` that says how the setting changes over the effect's life.

use crate::color::Color;
use crate::sim::StateHash;
use crate::transition::{Transition, TransitionLook};
#[cfg(feature = "save")]
use crate::transition::TransitionSave;
use crate::tween::{Ease, Tween, tween};
#[cfg(feature = "save")]
use crate::tween::{TweenColorSave, TweenF32Save, TweenVec2Save};
#[cfg(feature = "save")]
use crate::types::BurstShape;
#[cfg(feature = "save")]
use crate::types::Impulse;
use crate::types::{Burst as ParticleBurst, Light, MAX_BURSTS, Shadow, Shatter, Sprite};
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// One draw command yielded by [`FxPool::for_each_draw`] for `voidlith-gfx`.
#[doc(hidden)]
#[derive(Copy, Clone)]
#[cfg_attr(test, derive(Debug))]
pub enum FxDrawCmd<'a> {
    Transition(TransitionLook),
    Burst(ParticleBurst),
    DistortRing { pos: Vec2, radius: f32, width: f32, strength: f32 },
    Light(Light),
    Shake(Vec2),
    Prim(&'a ScriptPrim),
    Shatter(Shatter),
    Haze { sprite: Sprite, pos: Vec2, strength: f32, wavelength: f32, speed: f32 },
    Trail { sprite: Sprite, pos: Vec2, amount: f32, layer: u8 },
}

/// A ring that pushes the pixels of the picture outward (SPEC.md section 9.7).
#[derive(Copy, Clone, Debug)]
pub struct Shockwave {
    pub pos: Tween<Vec2>,
    /// Radius of the ring's crest in pixels.
    pub radius: Tween<f32>,
    /// Width of the ring's band in pixels.
    pub width: Tween<f32>,
    /// The push at the crest in pixels.
    pub strength: Tween<f32>,
}

impl Shockwave {
    /// A ring 5 pixels wide. It lasts as long as its longest tween.
    pub fn new(pos: impl Into<Tween<Vec2>>, radius: impl Into<Tween<f32>>, strength: impl Into<Tween<f32>>) -> Shockwave {
        Shockwave { pos: pos.into(), radius: radius.into(), width: 5.0.into(), strength: strength.into() }
    }

    pub fn width(mut self, width: impl Into<Tween<f32>>) -> Shockwave {
        self.width = width.into();
        self
    }
}

/// A point light that exists for the length of the effect.
#[derive(Copy, Clone, Debug)]
pub struct Flash {
    pub pos: Tween<Vec2>,
    pub radius: Tween<f32>,
    pub color: Tween<Color>,
    pub intensity: Tween<f32>,
    pub shadow: Shadow,
}

impl Flash {
    /// A light with soft shadows. It lasts as long as its longest tween.
    pub fn new(pos: impl Into<Tween<Vec2>>, radius: impl Into<Tween<f32>>, color: impl Into<Tween<Color>>, intensity: impl Into<Tween<f32>>) -> Flash {
        Flash { pos: pos.into(), radius: radius.into(), color: color.into(), intensity: intensity.into(), shadow: Shadow::Soft(6.0) }
    }

    pub fn shadow(mut self, shadow: Shadow) -> Flash {
        self.shadow = shadow;
        self
    }

    /// The light it gives `t` ticks after it started.
    fn light(&self, t: f32) -> Light {
        Light::point(self.pos.at(t), self.radius.at(t)).color(self.color.at(t)).intensity(self.intensity.at(t)).shadow(self.shadow)
    }
}

/// Camera shake: the view jumps to a new offset every tick.
#[derive(Copy, Clone, Debug)]
pub struct Shake {
    /// The furthest the view moves, in pixels.
    pub amplitude: Tween<f32>,
}

impl Shake {
    pub fn new(amplitude: impl Into<Tween<f32>>) -> Shake {
        Shake { amplitude: amplitude.into() }
    }
}

/// Timed GPU Particle Burst effect: emits one or repeating Particle Bursts along a tweened
/// position (SPEC.md section 10.1).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BurstFx {
    /// World position over the effect's lifetime.
    pub pos: Tween<Vec2>,
    /// Particle Burst template emitted on each due tick (`pos` and `seed` are overridden).
    pub burst: ParticleBurst,
    /// `0` = one-shot on tick 0; `> 0` = emits on tick 0 and every `every_ticks` ticks for the
    /// effect's duration.
    pub every_ticks: u32,
    /// Lifetime in ticks (`0` defaults to `pos.ticks.max(1)`).
    pub duration: u32,
    /// Base seed; emission `k` uses `seed.wrapping_add(k)`.
    pub seed: u32,
}

impl BurstFx {
    /// A one-shot timed Particle Burst at `pos` lasting `pos.ticks.max(1)` ticks.
    pub fn new(pos: impl Into<Tween<Vec2>>, burst: ParticleBurst) -> BurstFx {
        let pos = pos.into();
        let duration = pos.ticks.max(1);
        let seed = burst.seed;
        BurstFx { pos, burst, every_ticks: 0, duration, seed }
    }

    pub fn every_ticks(mut self, ticks: u32) -> BurstFx {
        self.every_ticks = ticks;
        self
    }

    pub fn duration(mut self, ticks: u32) -> BurstFx {
        self.duration = ticks;
        self
    }

    pub fn seed(mut self, seed: u32) -> BurstFx {
        self.seed = seed;
        self
    }
}

/// Alias matching the module-qualified name `fx::Burst` (`Effect::Burst`).
pub type Burst = BurstFx;

/// A ring that bends the picture round a point that stays put, as a drop does landing in water
/// (SPEC.md section 9.7). It is drawn as a `Shockwave` is.
#[derive(Copy, Clone, Debug)]
pub struct Ripple {
    pub center: Vec2,
    /// Radius of the ring's crest in pixels.
    pub radius: Tween<f32>,
    /// Width of the ring's band in pixels.
    pub width: f32,
    /// The push at the crest in pixels.
    pub strength: Tween<f32>,
}

impl Ripple {
    /// A ring 3 pixels wide. It lasts as long as its longer tween.
    pub fn new(center: Vec2, radius: impl Into<Tween<f32>>, strength: impl Into<Tween<f32>>) -> Ripple {
        Ripple { center, radius: radius.into(), width: 3.0, strength: strength.into() }
    }

    pub fn width(mut self, width: f32) -> Ripple {
        self.width = width;
        self
    }
}

/// Heat haze inside a sprite's shape (SPEC.md section 9.7): the picture there wobbles sideways
/// in waves that rise. The sprite is not drawn. Its alpha is how much haze each pixel gets.
#[derive(Copy, Clone, Debug)]
pub struct HeatHaze {
    pub sprite: Sprite,
    pub pos: Tween<Vec2>,
    /// The furthest a pixel is pushed, in pixels.
    pub strength: Tween<f32>,
    /// Height of one wave in pixels.
    pub wavelength: f32,
    /// Waves that pass a point per second.
    pub speed: f32,
}

impl HeatHaze {
    /// Waves 6 pixels high, one and a half passing a second, as `Distort::haze` makes. It lasts
    /// as long as its longer tween, so a steady haze takes `Tween::hold(strength, ticks)`.
    pub fn new(sprite: Sprite, pos: impl Into<Tween<Vec2>>, strength: impl Into<Tween<f32>>) -> HeatHaze {
        HeatHaze { sprite, pos: pos.into(), strength: strength.into(), wavelength: 6.0, speed: 1.5 }
    }

    pub fn waves(mut self, wavelength: f32, speed: f32) -> HeatHaze {
        (self.wavelength, self.speed) = (wavelength, speed);
        self
    }
}

/// A sprite that moves along `pos` and leaves a fading trail, as one drawn with
/// `.trail(amount)` does (SPEC.md section 9.8). While `Settings::trail_ticks` is 0 it moves
/// with no trail.
#[derive(Copy, Clone, Debug)]
pub struct Trail {
    pub sprite: Sprite,
    pub pos: Tween<Vec2>,
    /// How solid the trail starts out, 0 to 1.
    pub amount: f32,
    /// The sprite's layer. The trail shows only over layers behind it, not over its own.
    pub layer: u8,
}

impl Trail {
    /// On layer 0. It lasts as long as `pos` takes.
    pub fn new(sprite: Sprite, pos: impl Into<Tween<Vec2>>, amount: f32) -> Trail {
        Trail { sprite, pos: pos.into(), amount, layer: 0 }
    }

    pub fn layer(mut self, layer: u8) -> Trail {
        self.layer = layer;
        self
    }
}

/// Any timed effect. `FxPool::spawn` takes one of these, or any of the structs above.
#[derive(Copy, Clone, Debug)]
pub enum Effect {
    Shockwave(Shockwave),
    Flash(Flash),
    Shake(Shake),
    Burst(BurstFx),
    /// Breaks a sprite into particles once, on its start tick (SPEC.md section 11.3).
    Shatter(Shatter),
    Ripple(Ripple),
    HeatHaze(HeatHaze),
    Trail(Trail),
}

impl From<Shockwave> for Effect {
    fn from(e: Shockwave) -> Effect {
        Effect::Shockwave(e)
    }
}

impl From<Flash> for Effect {
    fn from(e: Flash) -> Effect {
        Effect::Flash(e)
    }
}

impl From<Shake> for Effect {
    fn from(e: Shake) -> Effect {
        Effect::Shake(e)
    }
}

impl From<BurstFx> for Effect {
    fn from(e: BurstFx) -> Effect {
        Effect::Burst(e)
    }
}

impl From<Shatter> for Effect {
    fn from(e: Shatter) -> Effect {
        Effect::Shatter(e)
    }
}

impl From<Ripple> for Effect {
    fn from(e: Ripple) -> Effect {
        Effect::Ripple(e)
    }
}

impl From<HeatHaze> for Effect {
    fn from(e: HeatHaze) -> Effect {
        Effect::HeatHaze(e)
    }
}

impl From<Trail> for Effect {
    fn from(e: Trail) -> Effect {
        Effect::Trail(e)
    }
}

impl Effect {
    fn emits_on_start(&self) -> bool {
        matches!(self, Effect::Burst(_) | Effect::Shatter(_))
    }

    /// How long the effect lasts: as long as its longest tween, and at least one tick.
    pub fn ticks(&self) -> u32 {
        let longest = match self {
            Effect::Shockwave(e) => e.pos.ticks.max(e.radius.ticks).max(e.width.ticks).max(e.strength.ticks),
            Effect::Flash(e) => e.pos.ticks.max(e.radius.ticks).max(e.color.ticks).max(e.intensity.ticks),
            Effect::Shake(e) => e.amplitude.ticks,
            Effect::Burst(e) => e.duration.max(e.pos.ticks),
            Effect::Shatter(_) => 1,
            Effect::Ripple(e) => e.radius.ticks.max(e.strength.ticks),
            Effect::HeatHaze(e) => e.pos.ticks.max(e.strength.ticks),
            Effect::Trail(e) => e.pos.ticks,
        };
        longest.max(1)
    }
}

/// One heavy hit: a shockwave, a flash of light, camera shake and hit-stop, started together,
/// and optionally a sprite broken into pieces at the same moment. `Ctx::impact` and
/// `WorldCtx::impact` play it.
#[derive(Copy, Clone, Debug)]
pub struct Impact {
    pub pos: Vec2,
    /// How far the shockwave grows, in pixels. The flash reaches two and a half times as far.
    pub radius: f32,
    /// The push of the shockwave in pixels.
    pub strength: f32,
    /// Colour and starting brightness of the flash.
    pub color: Color,
    pub intensity: f32,
    /// How far the camera shakes, in pixels. The shake keeps real time in slow motion.
    pub shake: f32,
    /// Ticks the game freezes for.
    pub hitstop: u32,
    /// How long the shockwave and the flash last. The shake lasts three quarters of it.
    pub ticks: u32,
    /// A sprite to shatter as the blow lands.
    pub shatter: Option<Shatter>,
}

impl Impact {
    /// A solid blow at `pos`: a ring to 48 pixels, a warm flash, 3 pixels of shake, 3 ticks of hit-stop.
    pub fn at(pos: Vec2) -> Impact {
        Impact { pos, radius: 48.0, strength: 5.0, color: Color::hex(0xfff0c8), intensity: 4.0, shake: 3.0, hitstop: 3, ticks: 24, shatter: None }
    }

    /// Scales the whole hit: 0.5 is a light tap, 2 a blast. Size, push, brightness and shake
    /// grow in proportion; hit-stop and length grow with its square root.
    pub fn power(mut self, k: f32) -> Impact {
        let k = k.max(0.0);
        self.radius *= k;
        self.strength *= k;
        self.intensity *= k;
        self.shake *= k;
        self.hitstop = (self.hitstop as f32 * k.sqrt()).round() as u32;
        self.ticks = (self.ticks as f32 * k.sqrt()).round().max(1.0) as u32;
        self
    }
    pub fn color(mut self, color: Color) -> Impact {
        self.color = color;
        self
    }
    pub fn shake(mut self, pixels: f32) -> Impact {
        self.shake = pixels;
        self
    }
    pub fn hitstop(mut self, ticks: u32) -> Impact {
        self.hitstop = ticks;
        self
    }
    /// Also break this sprite into pieces. Stop drawing it from this tick on.
    pub fn shatter(mut self, what: Shatter) -> Impact {
        self.shatter = Some(what);
        self
    }
}

#[derive(Copy, Clone)]
struct Active {
    effect: Effect,
    age: u32,
    duration: u32,
    /// Runs on real time: `Time::set_scale` does not slow it.
    unscaled: bool,
    /// Started in a tick, since real time last moved. Real time moves after the game's
    /// ticks in a frame, and the first time it does, an effect that began in one of them
    /// is not aged: it is drawn once as it began.
    fresh: bool,
    /// Number of Particle Bursts scheduled so far by this effect (`Effect::Burst`), and 1 once
    /// a `Effect::Shatter` has been handed to the renderer.
    emitted: u32,
}

#[derive(Copy, Clone)]
struct Waiting {
    active: Active,
    start: u64,
}

#[derive(Copy, Clone)]
enum Placed {
    Running,
    Waiting,
    Refused { after: u32 },
}

/// The effect that was just spawned, for settings that apply to any effect.
pub struct Spawned<'a> {
    pool: &'a mut FxPool,
    placed: Placed,
    /// A Particle Burst or a Shatter of this effect waits in the pool's queue for the renderer.
    queued: bool,
}

impl Spawned<'_> {
    /// Keeps the effect at full speed whatever the time scale is (`Time::set_scale`). For things
    /// that belong to the screen and not to the world, such as camera shake during slow motion.
    /// It then counts against the effects on real time, not those on game time.
    pub fn unscaled(self) -> Self {
        let pool = &mut *self.pool;
        let room = pool.on_clock(true) < EFFECTS_PER_CLOCK;
        let (placed, queued) = match (self.placed, room) {
            (Placed::Running, true) => {
                pool.items.last_mut().unwrap().unscaled = true;
                (Placed::Running, self.queued)
            }
            (Placed::Running, false) => {
                let gone = pool.items.pop().unwrap();
                if self.queued {
                    pool.pop_pending(&gone.effect);
                }
                (Placed::Refused { after: 0 }, false)
            }
            (Placed::Waiting, room) => {
                let w = pool.unwait_last();
                if room {
                    let left = w.start - pool.clocks[w.active.unscaled as usize];
                    pool.wait(Active { unscaled: true, ..w.active }, left);
                    (Placed::Waiting, false)
                } else {
                    (Placed::Refused { after: 0 }, false)
                }
            }
            (Placed::Refused { after }, true) => {
                let active = Active { unscaled: true, ..pool.scratch };
                if after > 0 {
                    pool.wait(active, ticks_to_start_after(after));
                    (Placed::Waiting, false)
                } else {
                    let pushed = pool.push_pending(&active.effect, 0, 0);
                    pool.items.push(active);
                    (Placed::Running, pushed)
                }
            }
            (refused @ Placed::Refused { .. }, false) => (refused, false),
        };
        Spawned { pool, placed, queued }
    }

    /// Starts the effect `ticks` ticks from now, counted on the clock it runs on, game time or
    /// (after `.unscaled()`) real time. It does not age, draw, light or emit until then, and
    /// then it plays as if it had been spawned that tick. It holds its place in the pool
    /// meanwhile. `after(0)` changes nothing.
    pub fn after(self, ticks: u32) -> Self {
        if ticks == 0 {
            return self;
        }
        let pool = &mut *self.pool;
        let left = ticks_to_start_after(ticks);
        let placed = match self.placed {
            Placed::Running => {
                let active = pool.items.pop().unwrap();
                if self.queued {
                    pool.pop_pending(&active.effect);
                }
                pool.wait(active, left);
                Placed::Waiting
            }
            Placed::Waiting => {
                let w = pool.unwait_last();
                pool.wait(w.active, left);
                Placed::Waiting
            }
            Placed::Refused { .. } => Placed::Refused { after: ticks },
        };
        Spawned { pool, placed, queued: false }
    }
}

/// The ticks of its clock until an effect spawned `.after(ticks)` starts, counting the one it
/// starts in: it starts on the `ticks`th tick after the one it was spawned in, as a spawn then
/// would.
fn ticks_to_start_after(ticks: u32) -> u64 {
    u64::from(ticks.saturating_add(1))
}

/// How many effects can run at once on each clock, game time and real time. A spawn beyond
/// that is ignored. The two are counted apart so that whether an effect on game time starts
/// never depends on how many frames were shown, which is what real time follows.
pub const EFFECTS_PER_CLOCK: usize = 64;

/// Written to a state hash before the delay of an effect that waits.
const DELAY_MARK: u32 = u32::MAX;

/// How many shattered sprites wait in `FxPool` for the next draw. The renderer takes 16 a frame.
pub const MAX_PENDING_SHATTERS: usize = 16;

/// How many script-queued primitives can live in `FxPool` at once. Beyond this, new pushes
/// drop silently with zero heap allocation.
pub const MAX_SCRIPT_PRIMS: usize = 512;

/// Shape drawn by a script-queued primitive (`FxPool::push_prim`, Lua `draw.*`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ScriptPrimKind {
    Line,
    Circle,
    Ring,
    Rect,
}

/// One pixel-perfect primitive queued during a tick (e.g. from Lua `draw.*`), kept in
/// `FxPool` on game time, snapshotted, and hashed with the simulation.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ScriptPrim {
    pub kind: ScriptPrimKind,
    /// Start point (`Line`), center (`Circle`, `Ring`), or top-left corner (`Rect`).
    pub a: Vec2,
    /// End point (`Line`), `[radius, 0]` (`Circle`), `[radius, thickness]` (`Ring`), or size (`Rect`).
    pub b: Vec2,
    /// Line thickness in pixels (used by `Line`).
    pub width: f32,
    pub color: Color,
    pub layer: u8,
    pub emissive: f32,
    pub gloss: f32,
    pub opacity: f32,
    pub unlit: bool,
    pub casts_shadow: bool,
    pub age: u32,
    pub duration: u32,
}

/// A transition under way (`FxPool::transition`).
#[derive(Copy, Clone, Debug)]
struct Running {
    transition: Transition,
    age: u32,
    /// Runs on real time, as an effect marked `unscaled` does.
    unscaled: bool,
    /// Started in a tick since real time last moved: see `Active::fresh`.
    fresh: bool,
    /// Ticks of its clock left before it starts, counting the one it starts in (`ticks_to_start_after`).
    delay: u32,
}

/// World Save DTO for [`Shadow`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ShadowSave {
    None,
    Hard,
    Soft(f32),
}

#[cfg(feature = "save")]
impl ShadowSave {
    pub fn from_shadow(s: Shadow) -> ShadowSave {
        match s {
            Shadow::None => ShadowSave::None,
            Shadow::Hard => ShadowSave::Hard,
            Shadow::Soft(r) => ShadowSave::Soft(r),
        }
    }

    pub fn to_shadow(&self) -> Shadow {
        match *self {
            ShadowSave::None => Shadow::None,
            ShadowSave::Hard => Shadow::Hard,
            ShadowSave::Soft(r) => Shadow::Soft(r),
        }
    }
}

/// World Save DTO for [`BurstShape`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BurstShapeSave {
    Point,
    Circle { radius: f32 },
    Ring { radius: f32 },
    Cone { angle: f32, spread: f32 },
    Box { half: [f32; 2] },
}

/// World Save DTO for a particle [`ParticleBurst`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurstSave {
    pub pos: [f32; 2],
    pub count: u32,
    pub kind: u8,
    pub shape: BurstShapeSave,
    pub speed: (f32, f32),
    pub life: (f32, f32),
    pub rgb: [u8; 3],
    pub seed: u32,
    pub fluid_push: f32,
    pub distortion: f32,
}

/// World Save DTO for [`BurstFx`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BurstFxSave {
    pub pos: TweenVec2Save,
    pub burst: BurstSave,
    pub every_ticks: u32,
    pub duration: u32,
    pub seed: u32,
}

/// World Save DTO for [`Effect`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EffectSave {
    Shockwave {
        pos: TweenVec2Save,
        radius: TweenF32Save,
        width: TweenF32Save,
        strength: TweenF32Save,
    },
    Flash {
        pos: TweenVec2Save,
        radius: TweenF32Save,
        color: TweenColorSave,
        intensity: TweenF32Save,
        shadow: ShadowSave,
    },
    Shake {
        amplitude: TweenF32Save,
    },
    Burst(BurstFxSave),
    Shatter(ShatterSave),
    Ripple {
        center: [f32; 2],
        radius: TweenF32Save,
        width: f32,
        strength: TweenF32Save,
    },
    HeatHaze {
        sprite: SpriteRefSave,
        pos: TweenVec2Save,
        strength: TweenF32Save,
        wavelength: f32,
        speed: f32,
    },
    Trail {
        sprite: SpriteRefSave,
        pos: TweenVec2Save,
        amount: f32,
        layer: u8,
    },
}

#[cfg(feature = "save")]
impl EffectSave {
    fn sprite(&self) -> Option<&SpriteRefSave> {
        match self {
            EffectSave::Shatter(s) => Some(&s.sprite),
            EffectSave::HeatHaze { sprite, .. } | EffectSave::Trail { sprite, .. } => Some(sprite),
            _ => None,
        }
    }
}

/// World Save DTO for [`Impulse`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ImpulseSave {
    Explode { origin: [f32; 2], speed: f32 },
    Slice { dir: [f32; 2], speed: f32 },
    Crumble { row_delay: f32 },
    BlowAway { wind: [f32; 2] },
}

/// World Save DTO for the sprite an effect uses: the one a [`Shatter`] breaks, a [`HeatHaze`]'s
/// mask, a [`Trail`]'s sprite. A sprite id holds only in the engine
/// that gave it out, so a frame of a named sprite sheet is saved by the sheet's name, which a
/// game that loads its sheets in another order finds again, and any other sprite by its id.
/// A load that does not find the sprite is refused.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SpriteRefSave {
    Sheet { sheet: String, frame: u16 },
    Id(u16),
}

#[cfg(feature = "save")]
impl SpriteRefSave {
    /// The sprite where there are no sprite sheets to look in, as for a `SimSave`: an id as
    /// it is, and no sheet's frame.
    pub fn by_id(&self) -> Option<Sprite> {
        match self {
            SpriteRefSave::Id(id) => Some(Sprite(*id)),
            SpriteRefSave::Sheet { .. } => None,
        }
    }
}

#[cfg(feature = "save")]
impl std::fmt::Display for SpriteRefSave {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpriteRefSave::Sheet { sheet, frame } => write!(f, "frame {frame} of sprite sheet '{sheet}'"),
            SpriteRefSave::Id(id) => write!(f, "sprite {id}"),
        }
    }
}

/// World Save DTO for [`Shatter`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShatterSave {
    pub sprite: SpriteRefSave,
    pub pos: [f32; 2],
    pub impulse: ImpulseSave,
    pub kind: u8,
    pub life: f32,
    pub seed: u32,
    pub flip_x: bool,
    pub flip_y: bool,
}

#[cfg(feature = "save")]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// World Save DTO for one active timed effect entry in [`FxPool`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectActiveSave {
    pub effect: EffectSave,
    pub age: u32,
    pub duration: u32,
    pub unscaled: bool,
    pub fresh: bool,
    pub emitted: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay: u32,
}

/// World Save DTO for [`ScriptPrimKind`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ScriptPrimKindSave {
    Line,
    Circle,
    Ring,
    Rect,
}

/// World Save DTO for [`ScriptPrim`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptPrimSave {
    pub kind: ScriptPrimKindSave,
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub width: f32,
    pub color: [f32; 3],
    pub layer: u8,
    pub emissive: f32,
    pub gloss: f32,
    pub opacity: f32,
    pub unlit: bool,
    pub casts_shadow: bool,
    pub age: u32,
    pub duration: u32,
}

/// World Save DTO for a running [`Transition`] in [`FxPool`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionRunningSave {
    pub transition: TransitionSave,
    pub age: u32,
    pub unscaled: bool,
    pub fresh: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay: u32,
}

/// World Save DTO for [`FxPool`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxSave {
    pub items: Vec<EffectActiveSave>,
    pub prims: Vec<ScriptPrimSave>,
    pub fresh_prims: usize,
    pub pending_bursts: Vec<BurstSave>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_shatters: Vec<ShatterSave>,
    pub transition: Option<TransitionRunningSave>,
    pub half_way: bool,
    pub done: bool,
}

#[cfg(feature = "save")]
impl FxSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.items.len() * std::mem::size_of::<EffectActiveSave>()
            + self.prims.len() * std::mem::size_of::<ScriptPrimSave>()
            + self.pending_bursts.len() * std::mem::size_of::<BurstSave>()
            + self.pending_shatters.len() * std::mem::size_of::<ShatterSave>()
    }
}

#[cfg(feature = "save")]
fn sprite_to_save<'a>(sprite: Sprite, sheet_frame: &impl Fn(Sprite) -> Option<(&'a str, u16)>) -> SpriteRefSave {
    match sheet_frame(sprite) {
        Some((sheet, frame)) => SpriteRefSave::Sheet { sheet: sheet.to_string(), frame },
        None => SpriteRefSave::Id(sprite.0),
    }
}

#[cfg(feature = "save")]
fn sprite_from_save(sprite: &SpriteRefSave, find_sprite: &impl Fn(&SpriteRefSave) -> Option<Sprite>) -> Sprite {
    find_sprite(sprite).unwrap_or(Sprite::MISSING)
}

#[cfg(feature = "save")]
fn shatter_to_save<'a>(s: Shatter, sheet_frame: &impl Fn(Sprite) -> Option<(&'a str, u16)>) -> ShatterSave {
    ShatterSave {
        sprite: sprite_to_save(s.sprite, sheet_frame),
        pos: s.pos.into(),
        impulse: match s.impulse {
            Impulse::Explode { origin, speed } => ImpulseSave::Explode { origin: origin.into(), speed },
            Impulse::Slice { dir, speed } => ImpulseSave::Slice { dir: dir.into(), speed },
            Impulse::Crumble { row_delay } => ImpulseSave::Crumble { row_delay },
            Impulse::BlowAway { wind } => ImpulseSave::BlowAway { wind: wind.into() },
        },
        kind: s.kind,
        life: s.life,
        seed: s.seed,
        flip_x: s.flip_x,
        flip_y: s.flip_y,
    }
}

#[cfg(feature = "save")]
fn shatter_from_save(s: &ShatterSave, find_sprite: &impl Fn(&SpriteRefSave) -> Option<Sprite>) -> Shatter {
    Shatter {
        sprite: sprite_from_save(&s.sprite, find_sprite),
        pos: s.pos.into(),
        impulse: match s.impulse {
            ImpulseSave::Explode { origin, speed } => Impulse::Explode { origin: origin.into(), speed },
            ImpulseSave::Slice { dir, speed } => Impulse::Slice { dir: dir.into(), speed },
            ImpulseSave::Crumble { row_delay } => Impulse::Crumble { row_delay },
            ImpulseSave::BlowAway { wind } => Impulse::BlowAway { wind: wind.into() },
        },
        kind: s.kind,
        life: s.life,
        seed: s.seed,
        flip_x: s.flip_x,
        flip_y: s.flip_y,
    }
}

#[cfg(feature = "save")]
fn burst_to_save(b: ParticleBurst) -> BurstSave {
    BurstSave {
        pos: b.pos.into(),
        count: b.count,
        kind: b.kind,
        shape: match b.shape {
            BurstShape::Point => BurstShapeSave::Point,
            BurstShape::Circle { radius } => BurstShapeSave::Circle { radius },
            BurstShape::Ring { radius } => BurstShapeSave::Ring { radius },
            BurstShape::Cone { angle, spread } => BurstShapeSave::Cone { angle, spread },
            BurstShape::Box { half } => BurstShapeSave::Box { half: half.into() },
        },
        speed: b.speed,
        life: b.life,
        rgb: b.rgb,
        seed: b.seed,
        fluid_push: b.fluid_push,
        distortion: b.distortion,
    }
}

#[cfg(feature = "save")]
fn burst_from_save(b: &BurstSave) -> ParticleBurst {
    ParticleBurst {
        pos: b.pos.into(),
        count: b.count,
        kind: b.kind,
        shape: match b.shape {
            BurstShapeSave::Point => BurstShape::Point,
            BurstShapeSave::Circle { radius } => BurstShape::Circle { radius },
            BurstShapeSave::Ring { radius } => BurstShape::Ring { radius },
            BurstShapeSave::Cone { angle, spread } => BurstShape::Cone { angle, spread },
            BurstShapeSave::Box { half } => BurstShape::Box { half: half.into() },
        },
        speed: b.speed,
        life: b.life,
        rgb: b.rgb,
        seed: b.seed,
        fluid_push: b.fluid_push,
        distortion: b.distortion,
    }
}

/// The running effects, script-queued primitives, and the transition, if one runs.
#[derive(Clone)]
pub struct FxPool {
    items: Vec<Active>,
    /// An effect spawned with no room on game time, kept for an `.unscaled()` that may follow.
    scratch: Active,
    /// Primitives queued during ticks (`push_prim`, Lua `draw.*`), preallocated to `MAX_SCRIPT_PRIMS`.
    prims: Vec<ScriptPrim>,
    /// Count of primitives appended at the tail of `prims` during the current tick (`in_tick`).
    /// Not aged on that tick's trailing `tick(false)` so `duration = 1` renders on the frame
    /// immediately following the tick it was queued in and expires on the next tick.
    fresh_prims: usize,
    /// Due Particle Bursts scheduled by `Effect::Burst`, drained once per `draw` so multiple
    /// display frames per tick never duplicate bursts. Preallocated to `MAX_BURSTS`.
    pending_bursts: Vec<ParticleBurst>,
    pending_shatters: Vec<Shatter>,
    /// Effects spawned with `.after(n)` that have not started, in the order they were
    /// spawned. They count against `EFFECTS_PER_CLOCK` with the running ones.
    waiting: Vec<Waiting>,
    /// Ticks counted on game time and on real time (indexed by `unscaled`), the clocks a
    /// `Waiting::start` is on. Only differences from them are saved or hashed.
    clocks: [u64; 2],
    /// The earliest `Waiting::start` on each clock, or `u64::MAX` with none waiting on it.
    next_start: [u64; 2],
    /// A tick of the game is running: the engine sets this round `update` and the scripts.
    in_tick: bool,
    transition: Option<Running>,
    /// The transition reached half way, or ended, since the last `update`: told to the next one.
    half_way: bool,
    done: bool,
}

/// The transition just started, for `.unscaled()` and `.after()`.
pub struct StartedTransition<'a> {
    pool: &'a mut FxPool,
}

impl StartedTransition<'_> {
    /// Runs the transition on real time, so that slow motion or hit-stop does not hold it up.
    pub fn unscaled(self) -> Self {
        if let Some(r) = &mut self.pool.transition {
            r.unscaled = true;
        }
        self
    }

    /// Starts the transition `ticks` ticks from now, counted on the clock it runs on. It
    /// holds the transition's place meanwhile, so it replaces one already running at once:
    /// the picture is clear, `transition_amount` is 0 and `transition_half_way` is quiet
    /// until it starts. `after(0)` changes nothing.
    pub fn after(self, ticks: u32) -> Self {
        if ticks > 0
            && let Some(r) = &mut self.pool.transition
        {
            r.delay = ticks.saturating_add(1);
        }
        self
    }
}

impl FxPool {
    pub fn new() -> FxPool {
        let scratch = Active { effect: Effect::Shake(Shake::new(0.0)), age: 0, duration: 1, unscaled: false, fresh: false, emitted: 0 };
        FxPool {
            items: Vec::with_capacity(2 * EFFECTS_PER_CLOCK),
            scratch,
            prims: Vec::with_capacity(MAX_SCRIPT_PRIMS),
            fresh_prims: 0,
            pending_bursts: Vec::with_capacity(MAX_BURSTS),
            pending_shatters: Vec::with_capacity(MAX_PENDING_SHATTERS),
            waiting: Vec::with_capacity(2 * EFFECTS_PER_CLOCK),
            clocks: [0; 2],
            next_start: [u64::MAX; 2],
            in_tick: false,
            transition: None,
            half_way: false,
            done: false,
        }
    }

    fn push_pending_burst(&mut self, b: &BurstFx, age: u32, emission_index: u32) -> bool {
        if b.burst.count == 0 || self.pending_bursts.len() >= self.pending_bursts.capacity() {
            return false;
        }
        let mut cmd = b.burst;
        cmd.pos = b.pos.at(age as f32);
        cmd.seed = b.seed.wrapping_add(emission_index);
        self.pending_bursts.push(cmd);
        true
    }

    fn push_pending_shatter(&mut self, s: Shatter) -> bool {
        if self.pending_shatters.len() >= self.pending_shatters.capacity() {
            return false;
        }
        self.pending_shatters.push(s);
        true
    }

    fn push_pending(&mut self, effect: &Effect, age: u32, emission_index: u32) -> bool {
        match effect {
            Effect::Burst(b) => self.push_pending_burst(b, age, emission_index),
            Effect::Shatter(s) => self.push_pending_shatter(*s),
            _ => false,
        }
    }

    /// Takes back what `push_pending` queued last for this effect.
    fn pop_pending(&mut self, effect: &Effect) {
        match effect {
            Effect::Burst(_) => {
                self.pending_bursts.pop();
            }
            Effect::Shatter(_) => {
                self.pending_shatters.pop();
            }
            _ => {}
        }
    }

    fn wait(&mut self, active: Active, left: u64) {
        let clock = active.unscaled as usize;
        let start = self.clocks[clock] + left;
        self.next_start[clock] = self.next_start[clock].min(start);
        self.waiting.push(Waiting { active: Active { emitted: 0, ..active }, start });
    }

    fn ticks_to_start(&self, w: &Waiting) -> u32 {
        (w.start - self.clocks[w.active.unscaled as usize]) as u32
    }

    fn unwait_last(&mut self) -> Waiting {
        let w = self.waiting.pop().unwrap();
        self.find_next_start(w.active.unscaled);
        w
    }

    fn find_next_start(&mut self, unscaled: bool) {
        let starts = self.waiting.iter().filter(|w| w.active.unscaled == unscaled).map(|w| w.start);
        self.next_start[unscaled as usize] = starts.min().unwrap_or(u64::MAX);
    }

    fn start_waiting(&mut self, unscaled: bool) {
        let now = self.clocks[unscaled as usize];
        let mut i = 0;
        while i < self.waiting.len() {
            let w = self.waiting[i];
            if w.active.unscaled != unscaled || w.start > now {
                i += 1;
                continue;
            }
            self.waiting.remove(i);
            self.push_pending(&w.active.effect, 0, 0);
            let emitted = w.active.effect.emits_on_start() as u32;
            self.items.push(Active { emitted, ..w.active });
        }
        self.find_next_start(unscaled);
    }

    /// Queues a pixel-perfect primitive for `prim.duration.max(1)` game ticks. Drops silently
    /// past `MAX_SCRIPT_PRIMS` with zero allocation, returning `false`.
    pub fn push_prim(&mut self, mut prim: ScriptPrim) -> bool {
        if self.prims.len() >= MAX_SCRIPT_PRIMS {
            return false;
        }
        prim.duration = prim.duration.max(1);
        self.prims.push(prim);
        self.fresh_prims = (self.fresh_prims + 1).min(self.prims.len());
        true
    }

    /// Number of currently active script-queued primitives.
    pub fn active_prims(&self) -> usize {
        self.prims.len()
    }

    /// Marks whether a game tick (`update` + scripts) is currently running so newly spawned
    /// effects and primitives are not aged on the same tick's trailing `tick(false)`.
    #[doc(hidden)]
    pub fn set_in_tick(&mut self, in_tick: bool) {
        self.in_tick = in_tick;
    }

    /// The currently active script-queued primitives, in queued order.
    pub fn prims(&self) -> &[ScriptPrim] {
        &self.prims
    }

    fn on_clock(&self, unscaled: bool) -> usize {
        self.items.iter().filter(|e| e.unscaled == unscaled).count() + self.waiting.iter().filter(|w| w.active.unscaled == unscaled).count()
    }

    /// Starts an effect on game time. Returns it for settings such as `.unscaled()`.
    pub fn spawn(&mut self, effect: impl Into<Effect>) -> Spawned<'_> {
        let effect = effect.into();
        let emitted = effect.emits_on_start() as u32;
        let active = Active { effect, age: 0, duration: effect.ticks(), unscaled: false, fresh: self.in_tick, emitted };
        let kept = self.on_clock(false) < EFFECTS_PER_CLOCK;
        let mut queued = false;
        if kept {
            queued = self.push_pending(&effect, 0, 0);
            self.items.push(active);
        } else {
            self.scratch = active;
        }
        let placed = if kept { Placed::Running } else { Placed::Refused { after: 0 } };
        Spawned { pool: self, placed, queued }
    }

    /// Emits a one-shot GPU Particle Burst on game time.
    pub fn burst(&mut self, burst: ParticleBurst) -> Spawned<'_> {
        self.spawn(BurstFx::new(burst.pos, burst))
    }

    /// Breaks a sprite into particles as an effect: on this tick, or after `.after(n)` ticks.
    pub fn shatter(&mut self, what: Shatter) -> Spawned<'_> {
        self.spawn(what)
    }

    /// An expanding ring that pushes pixels outward and dies away. `strength` is the push in pixels.
    pub fn shockwave(&mut self, pos: Vec2, max_radius: f32, strength: f32, ticks: u32) -> Spawned<'_> {
        let radius = tween(4.0, 4.0 + max_radius, ticks).ease(Ease::OutQuad);
        self.spawn(Shockwave::new(pos, radius, tween(strength, 0.0, ticks)).width((max_radius * 0.12).max(5.0)))
    }

    /// A light that starts bright and fades out.
    pub fn flash(&mut self, pos: Vec2, radius: f32, color: Color, intensity: f32, ticks: u32) -> Spawned<'_> {
        self.spawn(Flash::new(pos, radius, color, tween(intensity, 0.0, ticks).ease(Ease::OutQuad)))
    }

    /// Shakes the camera, decaying to nothing. `amplitude` is in pixels.
    pub fn shake(&mut self, amplitude: f32, ticks: u32) -> Spawned<'_> {
        self.spawn(Shake::new(tween(amplitude, 0.0, ticks)))
    }

    /// A ring that spreads evenly from `center` to `radius` pixels while its push dies away
    /// from `strength`.
    pub fn ripple(&mut self, center: Vec2, radius: f32, strength: f32, ticks: u32) -> Spawned<'_> {
        self.spawn(Ripple::new(center, tween(0.0, radius, ticks), tween(strength, 0.0, ticks)))
    }

    /// Steady heat haze of `strength` pixels inside `sprite` at `pos`, for `ticks` ticks.
    pub fn haze(&mut self, sprite: Sprite, pos: Vec2, strength: f32, ticks: u32) -> Spawned<'_> {
        self.spawn(HeatHaze::new(sprite, pos, Tween::hold(strength, ticks)))
    }

    /// `sprite` moving evenly from `from` to `to` in `ticks` ticks on layer 0, leaving a trail
    /// that starts `amount` solid.
    pub fn trail(&mut self, sprite: Sprite, from: Vec2, to: Vec2, ticks: u32, amount: f32) -> Spawned<'_> {
        self.spawn(Trail::new(sprite, tween(from, to, ticks), amount))
    }

    /// Starts a transition on game time (SPEC 9.10): it covers the picture, holds, and
    /// uncovers it. A transition already running is replaced. `transition_half_way` says when
    /// the picture is fully covered, the moment to swap rooms, and `transition_done` when it
    /// is clear again.
    pub fn transition(&mut self, transition: Transition) -> StartedTransition<'_> {
        self.transition = Some(Running { transition, age: 0, unscaled: false, fresh: self.in_tick, delay: 0 });
        StartedTransition { pool: self }
    }

    /// A transition is running.
    pub fn transition_running(&self) -> bool {
        self.transition.is_some()
    }

    /// The running transition reached half way, fully covered, since the last `update`: true
    /// in exactly one `update`.
    pub fn transition_half_way(&self) -> bool {
        self.half_way
    }

    /// The transition ended, the picture clear again, since the last `update`: true in
    /// exactly one `update`.
    pub fn transition_done(&self) -> bool {
        self.done
    }

    /// How covered the picture is now, 0 to 1: 0 with no transition.
    pub fn transition_amount(&self) -> f32 {
        self.transition.map_or(0.0, |r| r.transition.amount(r.age as f32))
    }

    /// The engine calls this after `update`, which has seen the events.
    #[doc(hidden)]
    pub fn clear_transition_events(&mut self) {
        (self.half_way, self.done) = (false, false);
    }

    /// Ends every timed effect, and forgets the primitives and the bursts that wait. The
    /// transition runs on.
    #[doc(hidden)]
    pub fn clear_effects(&mut self) {
        self.items.clear();
        self.prims.clear();
        self.fresh_prims = 0;
        self.pending_bursts.clear();
        self.pending_shatters.clear();
        self.waiting.clear();
        self.next_start = [u64::MAX; 2];
    }

    /// The effects in the pool, those that wait to start included.
    pub fn active(&self) -> usize {
        self.items.len() + self.waiting.len()
    }

    /// The effects in the pool: those running, oldest first, then those that wait to start
    /// (`.after(n)`), in the order they were spawned.
    pub fn effects(&self) -> impl Iterator<Item = &Effect> + '_ {
        self.items.iter().chain(self.waiting.iter().map(|w| &w.active)).map(|a| &a.effect)
    }

    /// Copies the pool's effects, primitives, queues and transition into `into`, reusing its
    /// memory. For `Engine::save`.
    #[doc(hidden)]
    pub fn save(&self, into: &mut FxPool) {
        into.items.clear();
        into.items.extend_from_slice(&self.items);
        into.prims.clear();
        into.prims.extend_from_slice(&self.prims);
        into.fresh_prims = self.fresh_prims;
        into.pending_bursts.clear();
        into.pending_bursts.extend_from_slice(&self.pending_bursts);
        into.pending_shatters.clear();
        into.pending_shatters.extend_from_slice(&self.pending_shatters);
        into.waiting.clear();
        into.waiting.extend_from_slice(&self.waiting);
        (into.clocks, into.next_start) = (self.clocks, self.next_start);
        (into.transition, into.half_way, into.done) = (self.transition, self.half_way, self.done);
    }

    /// Captures all running and waiting effects, script primitives, pending bursts, and
    /// transitions for a World Save. `sheet_frame` names a shattered sprite by the sprite sheet
    /// and frame it is, if it is one (`SpriteRefSave`).
    #[cfg(feature = "save")]
    pub fn to_save<'a>(&self, sheet_frame: impl Fn(Sprite) -> Option<(&'a str, u16)>) -> FxSave {
        FxSave {
            items: self
                .items
                .iter()
                .map(|a| (a, 0))
                .chain(self.waiting.iter().map(|w| (&w.active, self.ticks_to_start(w))))
                .map(|(a, delay)| EffectActiveSave {
                    effect: match a.effect {
                        Effect::Shockwave(s) => EffectSave::Shockwave {
                            pos: s.pos.to_save(),
                            radius: s.radius.to_save(),
                            width: s.width.to_save(),
                            strength: s.strength.to_save(),
                        },
                        Effect::Flash(f) => EffectSave::Flash {
                            pos: f.pos.to_save(),
                            radius: f.radius.to_save(),
                            color: f.color.to_save(),
                            intensity: f.intensity.to_save(),
                            shadow: ShadowSave::from_shadow(f.shadow),
                        },
                        Effect::Shake(s) => EffectSave::Shake { amplitude: s.amplitude.to_save() },
                        Effect::Burst(b) => EffectSave::Burst(BurstFxSave {
                            pos: b.pos.to_save(),
                            burst: burst_to_save(b.burst),
                            every_ticks: b.every_ticks,
                            duration: b.duration,
                            seed: b.seed,
                        }),
                        Effect::Shatter(s) => EffectSave::Shatter(shatter_to_save(s, &sheet_frame)),
                        Effect::Ripple(r) => EffectSave::Ripple {
                            center: r.center.into(),
                            radius: r.radius.to_save(),
                            width: r.width,
                            strength: r.strength.to_save(),
                        },
                        Effect::HeatHaze(h) => EffectSave::HeatHaze {
                            sprite: sprite_to_save(h.sprite, &sheet_frame),
                            pos: h.pos.to_save(),
                            strength: h.strength.to_save(),
                            wavelength: h.wavelength,
                            speed: h.speed,
                        },
                        Effect::Trail(t) => EffectSave::Trail {
                            sprite: sprite_to_save(t.sprite, &sheet_frame),
                            pos: t.pos.to_save(),
                            amount: t.amount,
                            layer: t.layer,
                        },
                    },
                    age: a.age,
                    duration: a.duration,
                    unscaled: a.unscaled,
                    fresh: a.fresh,
                    emitted: a.emitted,
                    delay,
                })
                .collect(),
            prims: self
                .prims
                .iter()
                .map(|p| ScriptPrimSave {
                    kind: match p.kind {
                        ScriptPrimKind::Line => ScriptPrimKindSave::Line,
                        ScriptPrimKind::Circle => ScriptPrimKindSave::Circle,
                        ScriptPrimKind::Ring => ScriptPrimKindSave::Ring,
                        ScriptPrimKind::Rect => ScriptPrimKindSave::Rect,
                    },
                    a: p.a.into(),
                    b: p.b.into(),
                    width: p.width,
                    color: [p.color.r, p.color.g, p.color.b],
                    layer: p.layer,
                    emissive: p.emissive,
                    gloss: p.gloss,
                    opacity: p.opacity,
                    unlit: p.unlit,
                    casts_shadow: p.casts_shadow,
                    age: p.age,
                    duration: p.duration,
                })
                .collect(),
            fresh_prims: self.fresh_prims,
            pending_bursts: self.pending_bursts.iter().copied().map(burst_to_save).collect(),
            pending_shatters: self.pending_shatters.iter().map(|s| shatter_to_save(*s, &sheet_frame)).collect(),
            transition: self.transition.map(|r| TransitionRunningSave {
                transition: r.transition.to_save(),
                age: r.age,
                unscaled: r.unscaled,
                fresh: r.fresh,
                delay: r.delay,
            }),
            half_way: self.half_way,
            done: self.done,
        }
    }

    /// Validates an [`FxSave`] without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(save: &FxSave, find_sprite: impl Fn(&SpriteRefSave) -> Option<Sprite>) -> Result<(), String> {
        if save.prims.len() > MAX_SCRIPT_PRIMS {
            return Err(format!("world save has {} script primitives (max {})", save.prims.len(), MAX_SCRIPT_PRIMS));
        }
        if save.fresh_prims > save.prims.len() {
            return Err(format!("world save fresh_prims ({}) exceeds prim count ({})", save.fresh_prims, save.prims.len()));
        }
        if save.pending_bursts.len() > MAX_BURSTS {
            return Err(format!("world save has {} pending particle bursts (max {})", save.pending_bursts.len(), MAX_BURSTS));
        }
        if save.pending_shatters.len() > MAX_PENDING_SHATTERS {
            return Err(format!("world save has {} pending shatters (max {})", save.pending_shatters.len(), MAX_PENDING_SHATTERS));
        }
        let scaled_fx = save.items.iter().filter(|e| !e.unscaled).count();
        let unscaled_fx = save.items.len() - scaled_fx;
        if scaled_fx > EFFECTS_PER_CLOCK || unscaled_fx > EFFECTS_PER_CLOCK {
            return Err(format!("world save exceeds effect pool limit ({EFFECTS_PER_CLOCK} per clock)"));
        }
        let used = save.items.iter().filter_map(|a| a.effect.sprite());
        match used.chain(save.pending_shatters.iter().map(|s| &s.sprite)).find(|sprite| find_sprite(sprite).is_none()) {
            Some(missing) => Err(format!("world save has an effect that uses {missing}, which this game does not have")),
            None => Ok(()),
        }
    }

    /// Atomically restores a validated [`FxSave`].
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, save: &FxSave, find_sprite: impl Fn(&SpriteRefSave) -> Option<Sprite>) {
        self.items.clear();
        self.waiting.clear();
        for (a, active) in save.items.iter().map(|a| (a, Active {
            effect: match &a.effect {
                EffectSave::Shockwave { pos, radius, width, strength } => Effect::Shockwave(Shockwave {
                    pos: Tween::<Vec2>::from_save(pos),
                    radius: Tween::<f32>::from_save(radius),
                    width: Tween::<f32>::from_save(width),
                    strength: Tween::<f32>::from_save(strength),
                }),
                EffectSave::Flash { pos, radius, color, intensity, shadow } => Effect::Flash(Flash {
                    pos: Tween::<Vec2>::from_save(pos),
                    radius: Tween::<f32>::from_save(radius),
                    color: Tween::<Color>::from_save(color),
                    intensity: Tween::<f32>::from_save(intensity),
                    shadow: shadow.to_shadow(),
                }),
                EffectSave::Shake { amplitude } => Effect::Shake(Shake { amplitude: Tween::<f32>::from_save(amplitude) }),
                EffectSave::Burst(b) => Effect::Burst(BurstFx {
                    pos: Tween::<Vec2>::from_save(&b.pos),
                    burst: burst_from_save(&b.burst),
                    every_ticks: b.every_ticks,
                    duration: b.duration,
                    seed: b.seed,
                }),
                EffectSave::Shatter(s) => Effect::Shatter(shatter_from_save(s, &find_sprite)),
                EffectSave::Ripple { center, radius, width, strength } => Effect::Ripple(Ripple {
                    center: (*center).into(),
                    radius: Tween::<f32>::from_save(radius),
                    width: *width,
                    strength: Tween::<f32>::from_save(strength),
                }),
                EffectSave::HeatHaze { sprite, pos, strength, wavelength, speed } => Effect::HeatHaze(HeatHaze {
                    sprite: sprite_from_save(sprite, &find_sprite),
                    pos: Tween::<Vec2>::from_save(pos),
                    strength: Tween::<f32>::from_save(strength),
                    wavelength: *wavelength,
                    speed: *speed,
                }),
                EffectSave::Trail { sprite, pos, amount, layer } => Effect::Trail(Trail {
                    sprite: sprite_from_save(sprite, &find_sprite),
                    pos: Tween::<Vec2>::from_save(pos),
                    amount: *amount,
                    layer: *layer,
                }),
            },
            age: a.age,
            duration: a.duration,
            unscaled: a.unscaled,
            fresh: a.fresh,
            emitted: a.emitted,
        })) {
            match a.delay {
                0 => self.items.push(active),
                left => self.waiting.push(Waiting { active, start: self.clocks[a.unscaled as usize] + u64::from(left) }),
            }
        }
        self.find_next_start(false);
        self.find_next_start(true);
        self.prims.clear();
        self.prims.extend(save.prims.iter().map(|p| ScriptPrim {
            kind: match p.kind {
                ScriptPrimKindSave::Line => ScriptPrimKind::Line,
                ScriptPrimKindSave::Circle => ScriptPrimKind::Circle,
                ScriptPrimKindSave::Ring => ScriptPrimKind::Ring,
                ScriptPrimKindSave::Rect => ScriptPrimKind::Rect,
            },
            a: p.a.into(),
            b: p.b.into(),
            width: p.width,
            color: Color::linear(p.color[0], p.color[1], p.color[2]),
            layer: p.layer,
            emissive: p.emissive,
            gloss: p.gloss,
            opacity: p.opacity,
            unlit: p.unlit,
            casts_shadow: p.casts_shadow,
            age: p.age,
            duration: p.duration,
        }));
        self.fresh_prims = save.fresh_prims.min(self.prims.len());
        self.pending_bursts.clear();
        self.pending_bursts.extend(save.pending_bursts.iter().map(burst_from_save));
        self.pending_shatters.clear();
        self.pending_shatters.extend(save.pending_shatters.iter().map(|s| shatter_from_save(s, &find_sprite)));
        self.in_tick = false;
        self.transition = save.transition.as_ref().map(|r| Running {
            transition: Transition::from_save(&r.transition),
            age: r.age,
            unscaled: r.unscaled,
            fresh: r.fresh,
            delay: r.delay,
        });
        self.half_way = save.half_way;
        self.done = save.done;
    }

    /// Adds every running effect on game time to a state hash. Those on real time are left
    /// out: they age with the frames shown, not the ticks run, so a replay that matches the
    /// game tick for tick can still differ in them.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut StateHash) {
        let waiting = self.waiting.iter().map(|w| (&w.active, self.ticks_to_start(w)));
        for (e, delay) in self.items.iter().map(|e| (e, 0)).chain(waiting).filter(|(e, _)| !e.unscaled) {
            hash.write_pod(&[e.age, e.duration]);
            if delay > 0 {
                hash.write_pod(&[DELAY_MARK, delay]);
            }
            if e.effect.emits_on_start() {
                hash.write_pod(&[e.emitted, e.fresh as u32]);
            }
            hash.write_debug(&e.effect);
        }
        if let Some(r) = self.transition.filter(|r| !r.unscaled) {
            hash.write_pod(&[r.age, self.half_way as u32, self.done as u32]);
            if r.delay > 0 {
                hash.write_pod(&[DELAY_MARK, r.delay]);
            }
            hash.write_debug(&r.transition);
        }
        if !self.prims.is_empty() {
            hash.write_pod(&[self.prims.len() as u32, self.fresh_prims as u32]);
            for p in &self.prims {
                let flags = (p.kind as u32) | ((p.layer as u32) << 8) | ((p.unlit as u32) << 16) | ((p.casts_shadow as u32) << 17);
                hash.write_pod(&[flags, p.age, p.duration]);
                hash.write_pod(&[
                    p.a.x.to_bits(),
                    p.a.y.to_bits(),
                    p.b.x.to_bits(),
                    p.b.y.to_bits(),
                    p.width.to_bits(),
                    p.color.r.to_bits(),
                    p.color.g.to_bits(),
                    p.color.b.to_bits(),
                    p.emissive.to_bits(),
                    p.gloss.to_bits(),
                    p.opacity.to_bits(),
                ]);
            }
        }
    }

    /// One tick for the effects on game time (`unscaled` false) or for those on real time.
    #[doc(hidden)]
    pub fn tick(&mut self, unscaled: bool) {
        let clock = unscaled as usize;
        self.clocks[clock] += 1;
        if self.next_start[clock] <= self.clocks[clock] {
            self.start_waiting(unscaled);
        }
        let mut i = 0;
        while i < self.items.len() {
            if self.items[i].unscaled == unscaled {
                if self.items[i].fresh && (unscaled || matches!(self.items[i].effect, Effect::Burst(_))) {
                    self.items[i].fresh = false;
                } else {
                    self.items[i].age += 1;
                    let e = self.items[i];
                    if let Effect::Burst(b) = e.effect
                        && e.age < e.duration
                        && b.every_ticks > 0
                        && e.age.is_multiple_of(b.every_ticks)
                    {
                        let idx = e.emitted;
                        self.items[i].emitted = idx.wrapping_add(1);
                        self.push_pending_burst(&b, e.age, idx);
                    }
                }
            }
            i += 1;
        }
        self.items.retain(|e| e.age < e.duration);
        if !unscaled {
            let old_len = self.prims.len().saturating_sub(self.fresh_prims);
            for p in &mut self.prims[..old_len] {
                p.age += 1;
            }
            self.fresh_prims = 0;
            self.prims.retain(|p| p.age < p.duration);
        }
        if let Some(r) = &mut self.transition
            && r.unscaled == unscaled
        {
            r.delay = r.delay.saturating_sub(1);
            if r.delay == 0 && unscaled && r.fresh {
                r.fresh = false;
            } else if r.delay == 0 {
                r.age += 1;
                if r.age == r.transition.half_way() {
                    self.half_way = true;
                }
                if r.age >= r.transition.ticks() {
                    self.done = true;
                    self.transition = None;
                }
            }
        }
    }

    /// The light of every running flash as it is at this tick, with none of a frame's
    /// blending (SPEC 9.4): what `light_at` reads.
    #[doc(hidden)]
    pub fn each_light(&self, mut f: impl FnMut(Light)) {
        for e in &self.items {
            if let Effect::Flash(flash) = e.effect {
                f(flash.light((e.age as f32).min(e.duration as f32)));
            }
        }
    }

    /// Feeds active transitions, pending bursts, timed effects, and script primitives to
    /// rendering in `voidlith-gfx`. `real_alpha` is how far real time is into its current
    /// tick; effects on game time use `game_alpha`.
    #[doc(hidden)]
    pub fn for_each_draw(&mut self, game_alpha: f32, real_alpha: f32, mut emit: impl FnMut(FxDrawCmd<'_>)) {
        if let Some(r) = self.transition.as_ref().filter(|r| r.delay == 0) {
            let t = r.age as f32 + if r.unscaled { real_alpha } else { game_alpha };
            emit(FxDrawCmd::Transition(r.transition.look(t.min(r.transition.ticks() as f32))));
        }
        for i in 0..self.pending_bursts.len() {
            emit(FxDrawCmd::Burst(self.pending_bursts[i]));
        }
        self.pending_bursts.clear();
        for i in 0..self.pending_shatters.len() {
            emit(FxDrawCmd::Shatter(self.pending_shatters[i]));
        }
        self.pending_shatters.clear();
        for (i, e) in self.items.iter().enumerate() {
            let t = (e.age as f32 + if e.unscaled { real_alpha } else { game_alpha }).min(e.duration as f32);
            match e.effect {
                Effect::Shockwave(s) => {
                    emit(FxDrawCmd::DistortRing { pos: s.pos.at(t), radius: s.radius.at(t), width: s.width.at(t), strength: s.strength.at(t) });
                }
                Effect::Flash(f) => emit(FxDrawCmd::Light(f.light(t))),
                Effect::Shake(s) => {
                    // A new pseudo-random direction every tick.
                    let n = (e.age.wrapping_mul(2_654_435_761).wrapping_add(i as u32 * 97)) as f32 * 0.001;
                    let dir = Vec2::new(n.sin(), (n * 1.7).cos());
                    emit(FxDrawCmd::Shake((dir * s.amplitude.at(t)).round()));
                }
                Effect::Ripple(r) => {
                    emit(FxDrawCmd::DistortRing { pos: r.center, radius: r.radius.at(t), width: r.width, strength: r.strength.at(t) });
                }
                Effect::HeatHaze(h) => {
                    emit(FxDrawCmd::Haze { sprite: h.sprite, pos: h.pos.at(t), strength: h.strength.at(t), wavelength: h.wavelength, speed: h.speed });
                }
                Effect::Trail(tr) => emit(FxDrawCmd::Trail { sprite: tr.sprite, pos: tr.pos.at(t), amount: tr.amount, layer: tr.layer }),
                Effect::Burst(_) | Effect::Shatter(_) => {}
            }
        }
        for p in &self.prims {
            emit(FxDrawCmd::Prim(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_alloc::alloc_count;
    use crate::types::Sprite;

    fn sample_prim(kind: ScriptPrimKind, duration: u32) -> ScriptPrim {
        ScriptPrim {
            kind,
            a: Vec2::new(4.0, 6.0),
            b: match kind {
                ScriptPrimKind::Line => Vec2::new(20.0, 6.0),
                ScriptPrimKind::Circle => Vec2::new(5.0, 0.0),
                ScriptPrimKind::Ring => Vec2::new(7.0, 2.0),
                ScriptPrimKind::Rect => Vec2::new(8.0, 6.0),
            },
            width: 2.0,
            color: Color::hex(0xff8040),
            layer: 128,
            emissive: 0.5,
            gloss: 0.25,
            opacity: 1.0,
            unlit: true,
            casts_shadow: false,
            age: 0,
            duration,
        }
    }

    #[test]
    fn queuing_saving_and_hashing_script_prims_and_bursts_does_not_allocate() {
        let mut fx = FxPool::new();
        let mut snap = FxPool::new();
        let b = ParticleBurst::new(Vec2::ZERO, 16).fluid_push(2.0).distortion(3.0);

        // Warm-up.
        fx.in_tick = true;
        assert!(fx.push_prim(sample_prim(ScriptPrimKind::Line, 0)));
        fx.spawn(BurstFx::new(tween(Vec2::ZERO, Vec2::new(32.0, 0.0), 4), b).every_ticks(2).seed(9));
        fx.in_tick = false;
        fx.tick(false);
        fx.save(&mut snap);
        for _ in 0..5 {
            fx.tick(false);
        }
        assert_eq!(fx.active(), 0);
        assert_eq!(fx.active_prims(), 0);

        let kinds = [ScriptPrimKind::Line, ScriptPrimKind::Circle, ScriptPrimKind::Ring, ScriptPrimKind::Rect];
        let before = alloc_count();
        for round in 0..4usize {
            fx.in_tick = true;
            for i in 0..(MAX_SCRIPT_PRIMS + 8) {
                let _ = fx.push_prim(sample_prim(kinds[(i + round) & 3], 1));
            }
            for i in 0..(MAX_BURSTS + 4) {
                fx.spawn(BurstFx::new(tween(Vec2::ZERO, Vec2::new(20.0, 0.0), 2), b).seed((round * 100 + i) as u32));
            }
            fx.in_tick = false;
            for _ in 0..3 {
                fx.tick(false);
                fx.save(&mut snap);
                let mut h = StateHash::new();
                fx.hash_into(&mut h);
                let _ = std::hint::black_box(h.finish());
                fx.for_each_draw(0.0, 0.0, |_| {});
            }
            assert_eq!(fx.active(), 0);
            assert_eq!(fx.active_prims(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "FxPool steady state allocated {} times", after - before);
    }

    #[cfg(feature = "save")]
    #[test]
    fn fx_save_round_trips_mid_life_effects_prims_bursts_and_transitions_and_rejects_invalid() {
        let mut src = FxPool::new();
        src.in_tick = true;
        src.shockwave(Vec2::new(10.0, 20.0), 40.0, 6.0, 12);
        src.flash(Vec2::new(5.0, 8.0), 32.0, Color::hex(0xffcc66), 2.5, 10);
        src.shake(4.0, 8).unscaled();
        let mut b = ParticleBurst::new(Vec2::new(3.0, 4.0), 8);
        b.seed = 42;
        src.spawn(BurstFx::new(tween(Vec2::new(3.0, 4.0), Vec2::new(15.0, 4.0), 10), b).every_ticks(2).duration(10));
        src.push_prim(sample_prim(ScriptPrimKind::Ring, 5));
        src.transition(Transition::wipe(4, crate::transition::Wipe::Circle(Vec2::new(16.0, 12.0))).hold(2).and_fade());
        src.in_tick = false;

        // Advance to mid-life so age, emitted, fresh_prims, half_way, and pending_bursts are all exercised.
        for _ in 0..4 {
            src.tick(false);
        }
        src.tick(true);
        assert!(src.transition_half_way());

        let save = src.to_save(|_| None);
        let json = serde_json::to_string(&save).unwrap();
        let decoded: FxSave = serde_json::from_str(&json).unwrap();
        FxPool::check_save(&decoded, SpriteRefSave::by_id).unwrap();

        let mut dst = FxPool::new();
        dst.load_save(&decoded, SpriteRefSave::by_id);
        assert_eq!(dst.to_save(|_| None), save);
        assert!(dst.transition_half_way());
        assert_eq!(dst.active(), src.active());
        assert_eq!(dst.active_prims(), src.active_prims());

        let hash_of = |pool: &FxPool| {
            let mut h = StateHash::new();
            pool.hash_into(&mut h);
            h.finish()
        };
        assert_eq!(hash_of(&dst), hash_of(&src));

        // Invalid payloads are rejected without mutating `dst`.
        let before = dst.to_save(|_| None);
        let mut bad_fresh = save.clone();
        bad_fresh.fresh_prims = bad_fresh.prims.len() + 1;
        assert!(FxPool::check_save(&bad_fresh, SpriteRefSave::by_id).is_err());

        let mut bad_bursts = save.clone();
        bad_bursts.pending_bursts = vec![burst_to_save(b); MAX_BURSTS + 1];
        assert!(FxPool::check_save(&bad_bursts, SpriteRefSave::by_id).is_err());

        let mut bad_items = save.clone();
        bad_items.items = vec![save.items[0].clone(); EFFECTS_PER_CLOCK + 1];
        for item in &mut bad_items.items {
            item.unscaled = false;
        }
        assert!(FxPool::check_save(&bad_items, SpriteRefSave::by_id).is_err());
        assert_eq!(dst.to_save(|_| None), before);
    }

    fn drawn(fx: &mut FxPool) -> String {
        let mut out = String::new();
        fx.for_each_draw(0.0, 0.0, |cmd| out.push_str(&format!("{cmd:?};")));
        out
    }

    fn step(fx: &mut FxPool, update: impl FnOnce(&mut FxPool)) {
        fx.set_in_tick(true);
        update(fx);
        fx.set_in_tick(false);
        fx.tick(false);
        fx.tick(true);
    }

    fn hash_of(fx: &FxPool) -> u64 {
        let mut h = StateHash::new();
        fx.hash_into(&mut h);
        h.finish()
    }

    fn a_shatter() -> Shatter {
        Shatter::sprite(Sprite(7), Vec2::new(10.0, 12.0)).seed(3)
    }

    fn one_of_each() -> Vec<(&'static str, Effect)> {
        let mut burst = ParticleBurst::new(Vec2::new(4.0, 4.0), 8);
        burst.seed = 5;
        vec![
            ("shockwave", Shockwave::new(Vec2::new(8.0, 8.0), tween(2.0, 20.0, 12), 4.0).into()),
            ("flash", Flash::new(Vec2::new(8.0, 8.0), 20.0, Color::WHITE, tween(3.0, 0.0, 12)).into()),
            ("shake", Shake::new(tween(5.0, 0.0, 12)).into()),
            ("burst", BurstFx::new(tween(Vec2::ZERO, Vec2::new(30.0, 0.0), 12), burst).every_ticks(3).into()),
            ("shatter", a_shatter().into()),
            ("ripple", Ripple::new(Vec2::new(8.0, 8.0), tween(0.0, 20.0, 12), tween(4.0, 0.0, 12).ease(Ease::OutCubic)).into()),
            ("haze", HeatHaze::new(Sprite(7), tween(Vec2::ZERO, Vec2::new(0.0, -6.0), 12), Tween::hold(3.0, 12)).into()),
            ("trail", Trail::new(Sprite(9), tween(Vec2::ZERO, Vec2::new(30.0, 0.0), 12), 0.8).into()),
        ]
    }

    #[cfg(feature = "save")]
    fn new_effects() -> Vec<Effect> {
        one_of_each().into_iter().filter(|(name, _)| ["ripple", "haze", "trail"].contains(name)).map(|(_, e)| e).collect()
    }

    #[test]
    fn delayed_effects_start_on_their_tick() {
        const AFTER: u32 = 6;
        for unscaled in [false, true] {
            for (name, effect) in one_of_each() {
                let spawn = |fx: &mut FxPool, delay: u32| {
                    let spawned = fx.spawn(effect);
                    if unscaled {
                        spawned.unscaled().after(delay);
                    } else {
                        spawned.after(delay);
                    }
                };
                let (mut waiting, mut late, mut blank) = (FxPool::new(), FxPool::new(), FxPool::new());
                for t in 0..AFTER + 14 {
                    step(&mut waiting, |fx| if t == 0 { spawn(fx, AFTER) });
                    step(&mut late, |fx| if t == AFTER { spawn(fx, 0) });
                    step(&mut blank, |_| {});
                    let (w, l) = (drawn(&mut waiting), drawn(&mut late));
                    if t < AFTER {
                        assert_eq!(w, drawn(&mut blank), "{name} unscaled={unscaled}: drew on tick {t}, before its start");
                        assert_eq!(waiting.active(), 1, "{name}: a waiting effect holds its place");
                    } else {
                        assert_eq!(w, l, "{name} unscaled={unscaled}: draws differently from a spawn on its start tick, tick {t}");
                        if t == AFTER {
                            assert!(!w.is_empty(), "{name} unscaled={unscaled}: nothing drawn on its start tick");
                        }
                        assert_eq!(waiting.active(), late.active(), "{name}: tick {t}");
                        if !unscaled {
                            assert_eq!(hash_of(&waiting), hash_of(&late), "{name}: state hash on tick {t}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_delayed_transition_starts_on_its_tick() {
        const AFTER: u32 = 9;
        for unscaled in [false, true] {
            let start = |fx: &mut FxPool, delay: u32| {
                let started = fx.transition(Transition::wipe(8, crate::transition::Wipe::Circle(Vec2::new(8.0, 8.0))).hold(2));
                if unscaled {
                    started.unscaled().after(delay);
                } else {
                    started.after(delay);
                }
            };
            let (mut waiting, mut late) = (FxPool::new(), FxPool::new());
            let (mut half_ways, mut dones) = (0, 0);
            for t in 0..AFTER + 30 {
                step(&mut waiting, |fx| if t == 0 { start(fx, AFTER) });
                step(&mut late, |fx| if t == AFTER { start(fx, 0) });
                if t < AFTER {
                    assert_eq!(waiting.transition_amount(), 0.0, "unscaled={unscaled} tick {t}");
                    assert!(waiting.transition_running(), "a waiting transition holds the slot");
                    assert!(!waiting.transition_half_way() && !waiting.transition_done());
                    assert_eq!(drawn(&mut waiting), "");
                } else {
                    assert_eq!(drawn(&mut waiting), drawn(&mut late), "unscaled={unscaled} tick {t}");
                    assert_eq!(waiting.transition_amount(), late.transition_amount());
                    assert_eq!((waiting.transition_half_way(), waiting.transition_done()), (late.transition_half_way(), late.transition_done()));
                    if t == AFTER && !unscaled {
                        assert!(waiting.transition_amount() > 0.0, "the picture starts to close on tick {t}");
                    }
                }
                half_ways += waiting.transition_half_way() as u32;
                dones += waiting.transition_done() as u32;
                waiting.clear_transition_events();
                late.clear_transition_events();
            }
            assert_eq!((half_ways, dones), (1, 1), "half way and done each fire once");
        }
    }

    #[test]
    fn delay_counts_on_the_unscaled_clock_when_asked() {
        let mut fx = FxPool::new();
        fx.shake(3.0, 10).after(4);
        fx.shake(3.0, 10).unscaled().after(4);
        fx.transition(Transition::fade(10)).after(4);
        for _ in 0..5 {
            fx.tick(true);
        }
        let mut shakes = 0;
        fx.for_each_draw(0.0, 0.0, |cmd| shakes += matches!(cmd, FxDrawCmd::Shake(_)) as u32);
        assert_eq!(shakes, 1, "only the unscaled shake counted real time down");
        assert_eq!(fx.transition_amount(), 0.0);
        for _ in 0..5 {
            fx.tick(false);
        }
        let mut shakes = 0;
        fx.for_each_draw(0.0, 0.0, |cmd| shakes += matches!(cmd, FxDrawCmd::Shake(_)) as u32);
        assert_eq!(shakes, 2);
    }

    #[test]
    fn after_and_unscaled_commute_and_after_zero_changes_nothing() {
        for fill in [false, true] {
            let mut states = Vec::new();
            for order in 0..3 {
                let mut fx = FxPool::new();
                if fill {
                    for _ in 0..EFFECTS_PER_CLOCK {
                        fx.shake(1.0, 50);
                    }
                }
                fx.set_in_tick(true);
                let burst = BurstFx::new(Vec2::ZERO, ParticleBurst::new(Vec2::ZERO, 4));
                match order {
                    0 => drop(fx.spawn(burst).after(3).unscaled()),
                    1 => drop(fx.spawn(burst).unscaled().after(3)),
                    _ => drop(fx.spawn(burst).unscaled().after(3).after(0)),
                }
                fx.set_in_tick(false);
                let mut log = String::new();
                for _ in 0..8 {
                    fx.tick(false);
                    fx.tick(true);
                    log += &format!("{}|{};", drawn(&mut fx).replace("Shake", ""), fx.active());
                }
                states.push(log);
            }
            assert_eq!(states[0], states[1], "fill={fill}");
            assert_eq!(states[0], states[2], "fill={fill}");
        }
        let (mut plain, mut zero) = (FxPool::new(), FxPool::new());
        step(&mut plain, |fx| drop(fx.shockwave(Vec2::ZERO, 20.0, 3.0, 10)));
        step(&mut zero, |fx| drop(fx.shockwave(Vec2::ZERO, 20.0, 3.0, 10).after(0)));
        assert_eq!(hash_of(&plain), hash_of(&zero));
    }

    #[test]
    fn a_waiting_effect_counts_against_the_pool_and_stays_dark() {
        let mut fx = FxPool::new();
        fx.set_in_tick(true);
        for _ in 0..EFFECTS_PER_CLOCK + 1 {
            fx.flash(Vec2::ZERO, 10.0, Color::WHITE, 2.0, 10).after(5);
        }
        assert_eq!(fx.active(), EFFECTS_PER_CLOCK, "the 65th is refused as it is with no delay");
        let mut lights = 0;
        fx.each_light(|_| lights += 1);
        assert_eq!(lights, 0, "a waiting flash lights nothing");
        assert_eq!(drawn(&mut fx), "");
    }

    #[test]
    fn delay_is_hashed() {
        let hash_with = |delay: u32| {
            let mut fx = FxPool::new();
            step(&mut fx, |fx| drop(fx.shake(2.0, 10).after(delay)));
            hash_of(&fx)
        };
        assert_ne!(hash_with(5), hash_with(6));
        assert_ne!(hash_with(5), hash_with(0));
    }

    #[cfg(feature = "save")]
    #[test]
    fn delay_is_saved() {
        let mut src = FxPool::new();
        step(&mut src, |fx| {
            fx.flash(Vec2::new(4.0, 4.0), 20.0, Color::WHITE, 3.0, 10).after(8);
            fx.spawn(a_shatter()).after(8);
            fx.transition(Transition::fade(6)).after(8);
        });
        step(&mut src, |_| {});
        let save = src.to_save(|_| None);
        let json = serde_json::to_string(&save).unwrap();
        let mut dst = FxPool::new();
        dst.load_save(&serde_json::from_str(&json).unwrap(), SpriteRefSave::by_id);
        assert_eq!(dst.to_save(|_| None), save);
        assert_eq!(hash_of(&dst), hash_of(&src));
        for t in 0..16 {
            step(&mut src, |_| {});
            step(&mut dst, |_| {});
            assert_eq!(drawn(&mut src), drawn(&mut dst), "tick {t} after the load");
            assert_eq!(hash_of(&dst), hash_of(&src), "tick {t} after the load");
        }
    }

    #[cfg(feature = "save")]
    #[test]
    fn new_effects_round_trip_through_a_save() {
        let sheet_frame = |s: Sprite| (s == Sprite(7)).then_some(("lava", 2));
        let found = |s: &SpriteRefSave| match s {
            SpriteRefSave::Sheet { sheet, frame: 2 } if sheet == "lava" => Some(Sprite(40)),
            SpriteRefSave::Id(9) => Some(Sprite(9)),
            _ => None,
        };
        let mut src = FxPool::new();
        step(&mut src, |fx| {
            for (i, e) in new_effects().into_iter().enumerate() {
                fx.spawn(e);
                fx.spawn(e).after(3 + i as u32);
            }
        });
        step(&mut src, |_| {});
        let save = src.to_save(sheet_frame);
        let json = serde_json::to_string(&save).unwrap();
        assert!(json.contains(r#""sheet":"lava","frame":2"#) && json.contains(r#""Id":9"#), "{json}");
        let decoded: FxSave = serde_json::from_str(&json).unwrap();
        FxPool::check_save(&decoded, found).unwrap();
        let mut dst = FxPool::new();
        dst.load_save(&decoded, found);
        assert_eq!(dst.to_save(|s| (s == Sprite(40)).then_some(("lava", 2))), save, "the loaded pool saves as the one saved");
        let relabel = |fx: &mut FxPool| drawn(fx).replace("Sprite(40)", "Sprite(7)");
        for t in 0..16 {
            step(&mut src, |_| {});
            step(&mut dst, |_| {});
            assert_eq!(relabel(&mut dst), drawn(&mut src), "tick {t} after the load");
        }
    }

    #[cfg(feature = "save")]
    #[test]
    fn a_save_whose_haze_or_trail_sprite_is_missing_is_refused() {
        for e in new_effects().into_iter().filter(|e| !matches!(e, Effect::Ripple(_))) {
            for delay in [0, 5] {
                let mut src = FxPool::new();
                step(&mut src, |fx| drop(fx.spawn(e).after(delay)));
                let save = src.to_save(|_| None);
                let err = FxPool::check_save(&save, |_| None).unwrap_err();
                assert!(err.contains("which this game does not have"), "{err}");
            }
        }
    }

    #[test]
    fn new_effects_hash_their_tweens() {
        let hash = |e: Effect| {
            let mut fx = FxPool::new();
            step(&mut fx, |fx| drop(fx.spawn(e)));
            hash_of(&fx)
        };
        let ripple = Ripple::new(Vec2::new(8.0, 8.0), tween(0.0, 20.0, 12), tween(4.0, 0.0, 12));
        let haze = HeatHaze::new(Sprite(7), Vec2::ZERO, Tween::hold(3.0, 12));
        let trail = Trail::new(Sprite(9), tween(Vec2::ZERO, Vec2::new(30.0, 0.0), 12), 0.8);
        let variants: [(&str, Effect, Effect); 10] = [
            ("ripple radius", ripple.into(), Ripple { radius: tween(0.0, 21.0, 12), ..ripple }.into()),
            ("ripple strength ease", ripple.into(), Ripple { strength: ripple.strength.ease(Ease::OutCubic), ..ripple }.into()),
            ("ripple width", ripple.into(), ripple.width(4.0).into()),
            ("haze strength", haze.into(), HeatHaze { strength: Tween::hold(3.5, 12), ..haze }.into()),
            ("haze pos", haze.into(), HeatHaze { pos: tween(Vec2::ZERO, Vec2::Y, 12), ..haze }.into()),
            ("haze sprite", haze.into(), HeatHaze { sprite: Sprite(8), ..haze }.into()),
            ("trail pos", trail.into(), Trail { pos: tween(Vec2::ZERO, Vec2::new(31.0, 0.0), 12), ..trail }.into()),
            ("trail amount", trail.into(), Trail { amount: 0.7, ..trail }.into()),
            ("trail sprite", trail.into(), Trail { sprite: Sprite(10), ..trail }.into()),
            ("trail layer", trail.into(), trail.layer(2).into()),
        ];
        for (what, a, b) in variants {
            assert_eq!(hash(a), hash(a), "{what}: the same effect hashes the same");
            assert_ne!(hash(a), hash(b), "{what} is not in the state hash");
        }
    }

    #[cfg(feature = "save")]
    #[test]
    fn old_saves_load_with_no_delay() {
        let mut src = FxPool::new();
        step(&mut src, |fx| {
            fx.shockwave(Vec2::ZERO, 20.0, 3.0, 10);
            fx.transition(Transition::fade(6));
        });
        let json = serde_json::to_string(&src.to_save(|_| None)).unwrap();
        assert!(!json.contains("delay") && !json.contains("pending_shatters"), "a save with nothing waiting reads as it did: {json}");
        let old: FxSave = serde_json::from_str(&json).unwrap();
        FxPool::check_save(&old, SpriteRefSave::by_id).unwrap();
        let mut dst = FxPool::new();
        dst.load_save(&old, SpriteRefSave::by_id);
        assert_eq!(hash_of(&dst), hash_of(&src));
        assert_eq!(dst.to_save(|_| None), src.to_save(|_| None));
    }

    #[test]
    #[ignore = "run by hand: cargo test --release -p voidlith-sim fx_cost -- --ignored --nocapture"]
    fn fx_cost() {
        const FOREVER: u32 = 2_000_000_000;
        let run = |pool: &str| {
            let mut fx = FxPool::new();
            fx.set_in_tick(true);
            for i in 0..EFFECTS_PER_CLOCK {
                let at = Vec2::new(i as f32, 8.0);
                let spawned = match (pool.starts_with("new"), i % 3) {
                    (true, 0) => fx.ripple(at, 20.0, 2.0, FOREVER),
                    (true, 1) => fx.haze(Sprite(7), at, 2.0, FOREVER),
                    (true, _) => fx.trail(Sprite(9), at, at + Vec2::X, FOREVER, 1.0),
                    _ => fx.flash(at, 20.0, Color::WHITE, 2.0, FOREVER),
                };
                if pool.ends_with("delayed") {
                    spawned.after(FOREVER);
                }
            }
            fx.set_in_tick(false);
            let mut sink = 0usize;
            let t0 = std::time::Instant::now();
            for _ in 0..100_000u32 {
                fx.tick(false);
                fx.tick(true);
                fx.for_each_draw(0.25, 0.5, |cmd| {
                    std::hint::black_box(&cmd);
                    sink += 1;
                });
            }
            std::hint::black_box(sink);
            t0.elapsed().as_secs_f64() * 1e6 / 100_000.0
        };
        let report = |pool: &str| {
            let mut runs: Vec<f64> = (0..15).map(|_| run(pool)).collect();
            runs.sort_by(f64::total_cmp);
            println!("fx_cost {pool} min {:.4} median {:.4} us/tick", runs[0], runs[7]);
        };
        report("running");
        report("delayed");
        report("new");
        report("new delayed");
    }

    #[test]
    fn a_delayed_transition_replaces_the_running_one_at_once() {
        let mut fx = FxPool::new();
        step(&mut fx, |fx| drop(fx.transition(Transition::fade(6))));
        step(&mut fx, |_| {});
        assert!(fx.transition_amount() > 0.0);
        step(&mut fx, |fx| drop(fx.transition(Transition::fade(6)).after(4)));
        assert!(fx.transition_running());
        assert_eq!(fx.transition_amount(), 0.0, "the old one is gone and the new one has not begun");
    }

    #[test]
    fn shatters_past_the_queue_are_dropped() {
        let mut fx = FxPool::new();
        fx.set_in_tick(true);
        for _ in 0..MAX_PENDING_SHATTERS + 4 {
            fx.spawn(a_shatter());
        }
        fx.set_in_tick(false);
        let mut shatters = 0;
        fx.for_each_draw(0.0, 0.0, |cmd| shatters += matches!(cmd, FxDrawCmd::Shatter(_)) as usize);
        assert_eq!(shatters, MAX_PENDING_SHATTERS);
    }
}
