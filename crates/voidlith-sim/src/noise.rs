//! Noises actors hear (SPEC 15.4): the game's state, not its sound.
//!
//! A sound (SPEC 16) is a look for the ear: it is not in snapshots and a replay need not
//! play it the same. A noise is the game's: `ctx.noise(pos, loudness)` makes one, the
//! materials make their own from what they report (13.3), and every actor whose `hearing`
//! is above 0 is told of the loudest noise that reached it in the tick, by a `Sensed::Heard`
//! event (Lua's `heard(self, x, y, loudness)` hook). The table is kept in engine snapshots
//! and the state hash, and the hearing is worked out from state alone, so a replay hears
//! the same.

use crate::actors::ActorId;
use crate::world::events::MaterialEvent;
use crate::sim::StateHash;
use crate::world::World;
use glam::Vec2;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};

/// The most noises in one tick, the materials' included. More are dropped and counted.
pub const MAX_NOISES: usize = 64;

/// The hearing a behaviour that defines a `heard` hook gives its actor when the actor has
/// none: it hears a footstep (loudness 1) up to 48 pixels away in the open.
pub const DEFAULT_HEARING: f32 = 0.25;

/// A noise: where, and how loud. A noise of loudness 1 is a footstep; it is heard at 1
/// where it is made and at nothing `NoiseRules::falloff` pixels away (64), in the open.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Noise {
    pub pos: Vec2,
    pub loudness: f32,
}

/// The noise one kind of material event makes (`NoiseRules::materials`): `loudness` for a
/// group of `full` pixels or more (blasts: blasts), less for fewer, as the square root of
/// the share. A loudness of 0 makes none.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MaterialNoise {
    pub loudness: f32,
    pub full: u32,
}

/// How noises carry and what drowns them (SPEC 15.4). Settings, like code: not in
/// snapshots.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NoiseRules {
    /// A noise loses one unit of loudness over this many pixels: one of loudness `L` reaches
    /// `L × falloff` pixels in the open. 64.
    pub falloff: f32,
    /// Solid ground between a noise and an ear muffles it. On.
    pub walls: bool,
    /// This many pixels of solid terrain or tile on the line muffle a noise as far as it
    /// goes (16, as a sound's `Hearing::wall`); less muffles in proportion.
    pub wall: f32,
    /// What a noise muffled as far as it goes keeps of its loudness: 0.3, as a sound's
    /// `Hearing::wall_volume`.
    pub wall_keep: f32,
    /// The floor rain raises: this times the weather's `rain` reading. 0.5.
    pub rain_floor: f32,
    /// The floor thunder raises when it arrives: this times its loudness (0.5 to 1), for
    /// `thunder_seconds`. 4, and 1 second.
    pub thunder_floor: f32,
    pub thunder_seconds: f32,
    /// The noise of each kind of material event, in the order of `MaterialEvent::ALL`.
    pub materials: [MaterialNoise; MaterialEvent::COUNT],
}

impl Default for NoiseRules {
    fn default() -> Self {
        let m = |loudness, full| MaterialNoise { loudness, full };
        NoiseRules {
            falloff: 64.0,
            walls: true,
            wall: 16.0,
            wall_keep: 0.3,
            rain_floor: 0.5,
            thunder_floor: 4.0,
            thunder_seconds: 1.0,
            // Catching fire, burning (a low murmur), flowing, landing (faint: a trickle of
            // four grains a tick is a footstep), boiling, freezing, acid, a blast (loud).
            materials: [m(1.5, 24), m(1.0, 160), m(0.75, 200), m(1.0, 4), m(1.5, 16), m(1.0, 16), m(0.75, 40), m(6.0, 1)],
        }
    }
}

impl NoiseRules {
    /// How loud a noise is `distance` pixels away in the open: its loudness less one unit
    /// every `falloff` pixels.
    pub fn open(&self, loudness: f32, distance: f32) -> f32 {
        loudness - distance / self.falloff
    }

    /// What is left of a loudness after `solid` pixels of solid ground on the line.
    pub fn muffled(&self, loudness: f32, solid: f32) -> f32 {
        let share = if self.wall > 0.0 { (solid / self.wall).min(1.0) } else { 1.0 };
        loudness * (1.0 - (1.0 - self.wall_keep) * share)
    }

    /// The noise a material event of `count` pixels makes, or 0.
    pub fn material(&self, kind: MaterialEvent, count: u32) -> f32 {
        let m = self.materials[kind as usize];
        if m.loudness <= 0.0 || count == 0 {
            return 0.0;
        }
        m.loudness * (count as f32 / m.full.max(1) as f32).sqrt().min(1.0)
    }
}

/// World Save DTO for one [`Noise`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseSave {
    pub pos: [f32; 2],
    pub loudness: f32,
}

/// World Save DTO for the deterministic state of [`Noises`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseStateSave {
    pub waiting: Vec<NoiseSave>,
    pub thunder: f32,
    pub thunder_left: u32,
    pub floor: f32,
}

/// World Save DTO for [`MaterialNoise`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialNoiseSave {
    pub loudness: f32,
    pub full: u32,
}

/// World Save DTO for [`NoiseRules`].
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseRulesSave {
    pub falloff: f32,
    pub walls: bool,
    pub wall: f32,
    pub wall_keep: f32,
    pub rain_floor: f32,
    pub thunder_floor: f32,
    pub thunder_seconds: f32,
    pub materials: [MaterialNoiseSave; MaterialEvent::COUNT],
}

/// The part of `Noises` that is game state: the table of this tick's noises and the
/// thunder still drowning them. Plain data, copied whole by a snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
#[doc(hidden)]
pub struct NoiseState {
    table: [Noise; MAX_NOISES],
    len: u8,
    /// The floor thunder raised, and for how many more ticks it holds.
    thunder: f32,
    thunder_left: u32,
    /// The floor of the last tick heard.
    floor: f32,
}

impl Default for NoiseState {
    fn default() -> Self {
        NoiseState { table: [Noise::default(); MAX_NOISES], len: 0, thunder: 0.0, thunder_left: 0, floor: 0.0 }
    }
}

/// An actor that hears, while a tick's noises are heard: where its ear is, the least it
/// hears, and the loudest noise heard so far.
#[derive(Copy, Clone)]
pub(crate) struct Ear {
    pub(crate) actor: ActorId,
    pub(crate) at: Vec2,
    pub(crate) hearing: f32,
    best: f32,
    from: Vec2,
}

impl Ear {
    pub(crate) fn new(actor: ActorId, at: Vec2, hearing: f32) -> Ear {
        Ear { actor, at, hearing, best: 0.0, from: Vec2::ZERO }
    }
}

/// The noises of the tick (`Actors::noises`), and the rules they carry by.
pub struct Noises {
    state: NoiseState,
    dropped: u32,
    pub rules: NoiseRules,
    /// The actors that hear, gathered each tick. Its memory is kept, so hearing allocates
    /// nothing once it has held as many as there are actors.
    pub(crate) ears: Vec<Ear>,
}

impl Noises {
    #[doc(hidden)]
    pub fn new(actors: usize) -> Noises {
        Noises { state: NoiseState::default(), dropped: 0, rules: NoiseRules::default(), ears: Vec::with_capacity(actors) }
    }

    /// Makes a noise at `pos`, heard at the end of this tick by the actors it reaches
    /// louder than their hearing and the floor. False, and nothing is made, when
    /// `MAX_NOISES` are waiting (the noise is counted in `dropped`) or the loudness is not
    /// a number above 0.
    pub fn make(&mut self, pos: Vec2, loudness: f32) -> bool {
        if !(loudness > 0.0 && loudness.is_finite() && pos.is_finite()) {
            return false;
        }
        let s = &mut self.state;
        if s.len as usize == MAX_NOISES {
            self.dropped += 1;
            return false;
        }
        s.table[s.len as usize] = Noise { pos, loudness };
        s.len += 1;
        true
    }

    /// The noises waiting to be heard at the end of this tick, oldest first.
    pub fn waiting(&self) -> &[Noise] {
        &self.state.table[..self.state.len as usize]
    }

    /// How many noises were dropped because the table was full, since the start.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// The noise floor of the last tick heard: what rain and thunder drowned. A noise must
    /// reach an actor louder than this, and than its hearing, to be heard.
    pub fn floor(&self) -> f32 {
        self.state.floor
    }

    /// Hears this tick's noises: the floor from `rain` and the loudness of each thunder that
    /// arrived, the materials' noises from their events, then, for each ear, the loudest
    /// noise that reaches it above its hearing and the floor, passed to `heard`. The table
    /// is then emptied. Each noise is tested only against the ears within its reach, and
    /// casts a ray only to an ear it could still be heard by, louder than what that ear has.
    #[doc(hidden)]
    pub fn hear(&mut self, world: &World, rain: f32, thunder: impl Iterator<Item = f32>, tick_rate: u32, mut heard: impl FnMut(ActorId, Noise)) {
        let rules = self.rules;
        let s = &mut self.state;
        for loudness in thunder {
            let floor = rules.thunder_floor * loudness;
            s.thunder = if s.thunder_left > 0 { s.thunder.max(floor) } else { floor };
            s.thunder_left = (rules.thunder_seconds * tick_rate as f32).round().max(1.0) as u32;
        }
        let floor = rules.rain_floor * rain.max(0.0) + if s.thunder_left > 0 { s.thunder } else { 0.0 };
        s.floor = floor;
        if !self.ears.is_empty() {
            // The materials' noises, after the game's, while there is room.
            if let Some(events) = world.terrain.as_ref().map(|t| t.events())
                && !events.is_empty()
            {
                for kind in MaterialEvent::ALL {
                    for g in events.groups(kind) {
                        let loudness = rules.material(kind, g.count);
                        if loudness <= 0.0 {
                            continue;
                        }
                        if (s.len as usize) < MAX_NOISES {
                            s.table[s.len as usize] = Noise { pos: g.middle, loudness };
                            s.len += 1;
                        } else {
                            self.dropped += 1;
                        }
                    }
                }
            }
            for noise in &s.table[..s.len as usize] {
                if noise.loudness <= floor {
                    continue;
                }
                let reach = noise.loudness * rules.falloff;
                for ear in self.ears.iter_mut() {
                    let distance = noise.pos.distance(ear.at);
                    if distance >= reach {
                        continue;
                    }
                    let open = rules.open(noise.loudness, distance);
                    let least = floor.max(ear.hearing).max(ear.best);
                    if open <= least {
                        continue;
                    }
                    let at = if rules.walls { rules.muffled(open, world.solid_between_capped(noise.pos, ear.at, rules.wall)) } else { open };
                    if at > least {
                        (ear.best, ear.from) = (at, noise.pos);
                    }
                }
            }
            for ear in &self.ears {
                if ear.best > 0.0 {
                    heard(ear.actor, Noise { pos: ear.from, loudness: ear.best });
                }
            }
        }
        s.len = 0;
        s.thunder_left = s.thunder_left.saturating_sub(1);
        if s.thunder_left == 0 {
            s.thunder = 0.0;
        }
    }

    #[doc(hidden)]
    pub fn save_state(&self) -> NoiseState {
        self.state
    }

    #[doc(hidden)]
    pub fn restore_state(&mut self, state: NoiseState) {
        self.state = state;
    }

    /// Captures queued noises, thunder floor state, and noise propagation rules for a World Save.
    #[cfg(feature = "save")]
    pub fn to_save(&self) -> (NoiseStateSave, NoiseRulesSave) {
        let ns = &self.state;
        let nr = &self.rules;
        let state = NoiseStateSave {
            waiting: ns.table[..ns.len as usize].iter().map(|n| NoiseSave { pos: n.pos.into(), loudness: n.loudness }).collect(),
            thunder: ns.thunder,
            thunder_left: ns.thunder_left,
            floor: ns.floor,
        };
        let rules = NoiseRulesSave {
            falloff: nr.falloff,
            walls: nr.walls,
            wall: nr.wall,
            wall_keep: nr.wall_keep,
            rain_floor: nr.rain_floor,
            thunder_floor: nr.thunder_floor,
            thunder_seconds: nr.thunder_seconds,
            materials: nr.materials.map(|m| MaterialNoiseSave { loudness: m.loudness, full: m.full }),
        };
        (state, rules)
    }

    /// Validates saved noise state and rules without mutating live state (rule R10).
    #[cfg(feature = "save")]
    pub fn check_save(state: &NoiseStateSave, rules: &NoiseRulesSave) -> Result<(), String> {
        if state.waiting.len() > MAX_NOISES {
            return Err(format!("world save has {} waiting noises (max {})", state.waiting.len(), MAX_NOISES));
        }
        if !state.thunder.is_finite() || !state.floor.is_finite() {
            return Err("world save noise state has a non-finite floor or thunder value".into());
        }
        for (i, n) in state.waiting.iter().enumerate() {
            if !n.pos[0].is_finite() || !n.pos[1].is_finite() || !n.loudness.is_finite() {
                return Err(format!("world save waiting noise {i} has a non-finite position or loudness"));
            }
        }
        if !rules.falloff.is_finite() || !rules.wall.is_finite() || !rules.wall_keep.is_finite() || !rules.rain_floor.is_finite() || !rules.thunder_floor.is_finite() || !rules.thunder_seconds.is_finite() {
            return Err("world save noise rules contain a non-finite value".into());
        }
        Ok(())
    }

    /// Atomically restores validated noise state and rules.
    #[cfg(feature = "save")]
    pub fn load_save(&mut self, state: &NoiseStateSave, rules: &NoiseRulesSave) {
        let mut next = NoiseState {
            table: [Noise::default(); MAX_NOISES],
            len: state.waiting.len() as u8,
            thunder: state.thunder,
            thunder_left: state.thunder_left,
            floor: state.floor,
        };
        for (dst, src) in next.table.iter_mut().zip(&state.waiting) {
            *dst = Noise { pos: src.pos.into(), loudness: src.loudness };
        }
        self.state = next;
        self.rules = NoiseRules {
            falloff: rules.falloff,
            walls: rules.walls,
            wall: rules.wall,
            wall_keep: rules.wall_keep,
            rain_floor: rules.rain_floor,
            thunder_floor: rules.thunder_floor,
            thunder_seconds: rules.thunder_seconds,
            materials: std::array::from_fn(|i| MaterialNoise { loudness: rules.materials[i].loudness, full: rules.materials[i].full }),
        };
    }

    /// Nothing while no noise was ever made and no thunder heard, so hashes from before
    /// noises are unchanged.
    #[doc(hidden)]
    pub fn hash_into(&self, hash: &mut StateHash) {
        let s = &self.state;
        if s.len == 0 && s.thunder_left == 0 && s.floor == 0.0 {
            return;
        }
        hash.write_pod(&[5u32, s.len as u32, s.thunder_left]);
        hash.write_pod(&[s.thunder, s.floor]);
        for n in self.waiting() {
            hash.write_pod(&[n.pos.x, n.pos.y, n.loudness]);
        }
    }
}
