//! The hero: the five verbs (move, jump, dig with the pick, throw a bomb, hold the
//! hourglass), their keys and pad buttons, and what hurts. Nothing kills the hero: a hazard
//! takes health down to one point at most and knocks the hero back, and health comes back.
//!
//! Holding the hourglass turns time back through the engine's rewind; the journey drives it
//! (`Journey::can_turn_back`, `Journey::while_rewinding`), because it decides where a rewind
//! may reach.

use super::art::{self, Art};
use voidlith::prelude::*;
use voidlith::input::{PadAxis, PadButton};
use voidlith::sim::StateHash;
use serde::{Deserialize, Serialize};

/// What the player does. Each has a named input action, bound to keys and pad buttons in
/// `bind`, with the layout of `examples/game`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verb {
    Move,
    Jump,
    Dig,
    Bomb,
    Hourglass,
}

pub const VERBS: [Verb; 5] = [Verb::Move, Verb::Jump, Verb::Dig, Verb::Bomb, Verb::Hourglass];

impl Verb {
    /// The input action's name.
    pub fn action(self) -> &'static str {
        match self {
            Verb::Move => "move",
            Verb::Jump => "jump",
            Verb::Dig => "dig",
            Verb::Bomb => "bomb",
            Verb::Hourglass => "hourglass",
        }
    }

    /// One bit for the verb, for sets of verbs.
    pub fn bit(self) -> u8 {
        1 << self as u8
    }

    /// The key the Autopilot presses for the verb. Moving uses `Key::A` and `Key::D`.
    pub fn key(self) -> Key {
        match self {
            Verb::Move => Key::D,
            Verb::Jump => Key::Space,
            Verb::Dig => Key::J,
            Verb::Bomb => Key::K,
            Verb::Hourglass => Key::R,
        }
    }

    /// The prompt for the verb, with the action in braces for `Input::hint`.
    pub fn hint(self) -> &'static str {
        match self {
            Verb::Move => "{move} MOVE",
            Verb::Jump => "{jump} JUMP",
            Verb::Dig => "{dig} DIG",
            Verb::Bomb => "{bomb} THROW A BOMB",
            Verb::Hourglass => "HOLD {hourglass} TO TURN TIME BACK",
        }
    }
}

/// Binds every verb on the keyboard and on a gamepad, as `examples/game` lays them out:
/// the bomb takes the sword's keys and button, the hourglass the rewind's.
pub fn bind(input: &mut Input) {
    input.bind_axis("move", Key::A, Key::D);
    input.bind_axis("move", Key::Left, Key::Right);
    input.bind_pad_axis("move", PadAxis::LeftX);
    input.bind_axis("move", PadButton::DPadLeft, PadButton::DPadRight);
    input.bind("jump", [Key::Space, Key::Up]);
    input.bind("jump", [PadButton::South]);
    input.bind("dig", [Key::J, Key::X]);
    input.bind("dig", [PadButton::West]);
    input.bind("bomb", [Key::K, Key::C]);
    input.bind("bomb", [PadButton::East]);
    input.bind("hourglass", [Key::R]);
    input.bind("hourglass", [PadButton::L1]);
}

/// Most health the hero has. A hazard never takes it below `MIN_HEALTH`.
pub const MAX_HEALTH: f32 = 5.0;
pub const MIN_HEALTH: f32 = 1.0;
/// Ticks after a hurt in which the hero cannot be hurt again and does not steer.
pub const HURT_TICKS: u64 = 40;
/// Ticks without a hurt before a point of health comes back.
const HEAL_TICKS: u64 = 180;
/// How fast the hero runs and jumps; an echo of the hero (the Forge's) runs the same.
pub const RUN_SPEED: f32 = 1.6;
pub const JUMP_SPEED: f32 = 3.6;
/// The knock-back: away from what hurt, and up.
const KNOCK: Vec2 = Vec2::new(2.4, -2.2);
/// Ticks a bomb's fuse burns.
pub const FUSE_TICKS: u32 = 75;
/// The blast's radius in pixels; it hurts the hero within twice that.
pub const BLAST_RADIUS: f32 = 14.0;
const DIG_RADIUS: f32 = 5.0;
/// Ticks between swings of the pick, and between throws.
const DIG_TICKS: u64 = 12;
const THROW_TICKS: u64 = 30;

/// A rectangle of the world that hurts the hero who touches it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Hazard {
    pub min: Vec2,
    pub max: Vec2,
    /// Health taken by one touch.
    pub damage: f32,
}

#[derive(Copy, Clone, Debug, PartialEq)]
struct Bomb {
    id: ActorId,
    fuse: u32,
}

/// The hero's state. Its body is an actor in `ctx.actors`; `id` names it.
#[derive(Clone, Debug)]
pub struct Hero {
    pub id: Option<ActorId>,
    pub health: f32,
    /// 1 facing right, -1 facing left.
    pub facing: f32,
    /// Where the hero's feet were at the end of its last tick.
    pub at: Vec2,
    /// The tick of the last hurt.
    pub hurt_at: Option<u64>,
    /// The tick of the last swing of the pick and the last throw.
    dug_at: Option<u64>,
    threw_at: Option<u64>,
    bombs: Vec<Bomb>,
    /// The animation tag shown, by its name in the hero's sheet.
    tag: &'static str,
    /// Hurts so far, and blasts.
    pub hurts: u32,
    pub blasts: u32,
}

impl Default for Hero {
    fn default() -> Hero {
        Hero {
            id: None,
            health: MAX_HEALTH,
            facing: 1.0,
            at: Vec2::ZERO,
            hurt_at: None,
            dug_at: None,
            threw_at: None,
            bombs: Vec::new(),
            tag: "idle",
            hurts: 0,
            blasts: 0,
        }
    }
}

impl Hero {
    /// Puts the hero's body in the world with its feet at `feet`, facing right, at full
    /// health. A body already there is taken away first.
    pub fn place(&mut self, ctx: &mut Ctx, art: &Art, feet: Vec2) {
        if let Some(id) = self.id.take() {
            ctx.actors.despawn(id);
        }
        for bomb in self.bombs.drain(..) {
            ctx.actors.despawn(bomb.id);
        }
        let anim = ctx.assets.sheet(art.hero).tag(art::hero_tag("idle"));
        // Never set alight (`flammability` 0): fire and lava hurt through `tick` instead.
        let body = Actor {
            half_width: 4.0,
            height: 14.0,
            gravity: 0.2,
            collides: true,
            step_up: 3,
            sheet: Some(art.hero),
            anim,
            layer: 60,
            senses: true,
            flammability: 0.0,
            ignores_liquid: true,
            ..Actor::at(feet)
        };
        self.id = ctx.actors.spawn(body);
        (self.health, self.facing, self.at, self.hurt_at, self.tag) = (MAX_HEALTH, 1.0, feet, None, "idle");
    }

    /// Forgets the body and the bombs without touching the world: the journey has cleared it.
    pub fn forget(&mut self) {
        self.id = None;
        self.bombs.clear();
    }

    /// One tick of play: reads the verbs, moves, digs, throws, and is hurt by `hazards`, by
    /// fire and lava in the terrain, and by blasts. Returns the verbs used in this tick, as
    /// bits (`Verb::bit`). The hourglass is not handled here.
    pub fn tick(&mut self, ctx: &mut Ctx, art: &Art, hazards: &[Hazard]) -> u8 {
        let tick = ctx.time.tick;
        let input = &*ctx.input;
        let (run, jump, dig, bomb) = (input.value("move"), input.pressed("jump"), input.pressed("dig"), input.pressed("bomb"));
        let mut used = 0;
        let stunned = self.hurt_at.is_some_and(|at| tick < at + HURT_TICKS / 2);
        let Some(body) = self.id.and_then(|id| ctx.actors.get_mut(id)) else { return 0 };
        if !stunned {
            body.vel.x += (run * RUN_SPEED - body.vel.x) * 0.3;
            if run != 0.0 {
                self.facing = run.signum();
                body.flip = run < 0.0;
                used |= Verb::Move.bit();
            }
            if jump && body.on_ground {
                body.vel.y = -JUMP_SPEED;
                used |= Verb::Jump.bit();
            }
        }
        let (pos, center, on_ground, vy) = (body.pos, body.center(), body.on_ground, body.vel.y);
        let touched_heat = body.contact.burning || body.contact.liquid_material == Some(Material::Lava);
        self.at = pos;
        if dig && !stunned && self.dug_at.is_none_or(|at| tick >= at + DIG_TICKS) {
            self.dug_at = Some(tick);
            used |= Verb::Dig.bit();
            ctx.carve(center + Vec2::new(self.facing * 7.0, 2.0), DIG_RADIUS, None);
            play(ctx, art::SFX_PICK_NAME, 0.6);
        }
        if bomb && !stunned && self.threw_at.is_none_or(|at| tick >= at + THROW_TICKS) {
            self.threw_at = Some(tick);
            used |= Verb::Bomb.bit();
            let thrown = Actor {
                half_width: 2.0,
                height: 4.0,
                gravity: 0.15,
                collides: true,
                sheet: Some(art.bomb),
                anim: ctx.assets.sheet(art.bomb).all(),
                layer: 61,
                vel: Vec2::new(self.facing * 2.2, -2.4),
                ignores_liquid: true,
                ..Actor::at(center)
            };
            if let Some(id) = ctx.actors.spawn(thrown) {
                self.bombs.push(Bomb { id, fuse: FUSE_TICKS });
            }
        }
        self.tick_bombs(ctx);
        // What hurts: a hazard's box, burning ground and lava.
        let (min, max) = (pos - Vec2::new(4.0, 14.0), pos + Vec2::new(4.0, 0.0));
        if let Some(h) = hazards.iter().find(|h| h.min.x < max.x && h.max.x > min.x && h.min.y < max.y && h.max.y > min.y) {
            self.hurt(ctx, (h.min + h.max) * 0.5, h.damage);
        } else if touched_heat {
            self.hurt(ctx, pos + Vec2::new(0.0, 4.0), 1.0);
        }
        if self.health < MAX_HEALTH && self.hurt_at.is_none_or(|at| tick >= at + HEAL_TICKS) && tick.is_multiple_of(HEAL_TICKS) {
            self.health = (self.health + 1.0).min(MAX_HEALTH);
        }
        let hurt = self.hurt_at.is_some_and(|at| tick < at + HURT_TICKS / 2);
        let swinging = self.dug_at.is_some_and(|at| tick < at + 10);
        let throwing = self.threw_at.is_some_and(|at| tick < at + 12);
        let tag = match () {
            _ if hurt => "hurt",
            _ if swinging => "dig",
            _ if throwing => "throw",
            _ if !on_ground && vy < 0.0 => "jump",
            _ if !on_ground => "fall",
            _ if run != 0.0 => "run",
            _ => "idle",
        };
        self.show(ctx, art, tag);
        used
    }

    /// Plays the animation with the hero sheet's tag name `tag`, from its start when it changes.
    pub fn show(&mut self, ctx: &mut Ctx, art: &Art, tag: &'static str) {
        if tag != self.tag
            && let Some(body) = self.id.and_then(|id| ctx.sim.actors.get_mut(id))
        {
            body.anim = ctx.assets.sheet(art.hero).tag(art::hero_tag(tag));
            self.tag = tag;
        }
    }

    /// Hurts the hero by `damage`, from `from`: a white flash and a knock-back away from
    /// it, then a short time in which nothing hurts. Health never drops below `MIN_HEALTH`.
    pub fn hurt(&mut self, ctx: &mut Ctx, from: Vec2, damage: f32) {
        let tick = ctx.time.tick;
        if self.hurt_at.is_some_and(|at| tick < at + HURT_TICKS) {
            return;
        }
        let Some(body) = self.id.and_then(|id| ctx.actors.get_mut(id)) else { return };
        let away = if body.pos.x >= from.x { 1.0 } else { -1.0 };
        body.vel = Vec2::new(KNOCK.x * away, KNOCK.y);
        body.flash = 1.0;
        self.health = (self.health - damage).max(MIN_HEALTH);
        self.hurt_at = Some(tick);
        self.hurts += 1;
        ctx.fx.shake(2.0, 8);
        play(ctx, art::SFX_HURT_NAME, 0.7);
    }

    fn tick_bombs(&mut self, ctx: &mut Ctx) {
        let mut k = 0;
        while k < self.bombs.len() {
            let bomb = &mut self.bombs[k];
            bomb.fuse = bomb.fuse.saturating_sub(1);
            let Some(at) = ctx.actors.get(bomb.id).map(Actor::center) else {
                self.bombs.swap_remove(k);
                continue;
            };
            if bomb.fuse > 0 {
                k += 1;
                continue;
            }
            ctx.actors.despawn(bomb.id);
            self.bombs.swap_remove(k);
            self.blasts += 1;
            if let Some(t) = ctx.world.terrain.as_mut() {
                t.explode(at, BLAST_RADIUS, 120, |_| {});
            }
            ctx.impact(Impact::at(at).power(0.9));
            play(ctx, art::SFX_BOMB_NAME, 0.9);
            if self.at.distance(at) < BLAST_RADIUS * 2.0 {
                self.hurt(ctx, at, 1.0);
            }
        }
    }

    /// The hero's part of the state hash.
    pub fn hash_into(&self, hash: &mut StateHash) {
        let n = |v: Option<u64>| v.unwrap_or(u64::MAX);
        hash.write_pod(&[
            self.health.to_bits() as u64,
            self.facing.to_bits() as u64,
            n(self.hurt_at),
            n(self.dug_at),
            n(self.threw_at),
            self.bombs.len() as u64,
            self.hurts as u64,
            self.blasts as u64,
        ]);
    }
}

/// The animation tags the hero shows, by the hero sheet's names.
const TAGS: [&str; 8] = ["idle", "run", "jump", "fall", "dig", "throw", "hold_glass", "hurt"];

/// What a save keeps of the hero.
#[derive(Serialize, Deserialize)]
pub struct HeroSave {
    id: Option<f64>,
    health: f32,
    facing: f32,
    at: [f32; 2],
    hurt_at: Option<u64>,
    dug_at: Option<u64>,
    threw_at: Option<u64>,
    bombs: Vec<(f64, u32)>,
    tag: String,
    hurts: u32,
    blasts: u32,
}

impl Hero {
    pub fn to_save(&self) -> HeroSave {
        HeroSave {
            id: self.id.map(ActorId::to_number),
            health: self.health,
            facing: self.facing,
            at: self.at.into(),
            hurt_at: self.hurt_at,
            dug_at: self.dug_at,
            threw_at: self.threw_at,
            bombs: self.bombs.iter().map(|b| (b.id.to_number(), b.fuse)).collect(),
            tag: self.tag.to_string(),
            hurts: self.hurts,
            blasts: self.blasts,
        }
    }

    pub fn from_save(s: HeroSave) -> Hero {
        Hero {
            id: s.id.map(ActorId::from_number),
            health: s.health,
            facing: s.facing,
            at: s.at.into(),
            hurt_at: s.hurt_at,
            dug_at: s.dug_at,
            threw_at: s.threw_at,
            bombs: s.bombs.into_iter().map(|(id, fuse)| Bomb { id: ActorId::from_number(id), fuse }).collect(),
            tag: TAGS.into_iter().find(|&t| t == s.tag).unwrap_or("idle"),
            hurts: s.hurts,
            blasts: s.blasts,
        }
    }
}

/// Plays a sound added under `name`, if there is one.
pub fn play(ctx: &mut Ctx, name: &str, volume: f32) {
    if let Some(sound) = ctx.audio.sound(name).cloned() {
        ctx.audio.play(Play::new(&sound).volume(volume));
    }
}
