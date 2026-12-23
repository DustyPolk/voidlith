//! Sounds with a place in the world (SPEC.md section 16.3): quieter with distance, to the
//! side they come from, and muffled by the solid ground between them and the listener. In a
//! time bubble (SPEC 6) a sound's pitch is scaled by the bubble's rate, and a frozen bubble
//! holds it.
//!
//! All of it happens on the game thread, once a tick: a ray through the terrain and the
//! tile maps on the CPU, and from it a volume, a pan and a low-pass cutoff that go to the
//! mixer as ordinary commands. Nothing is read back from the graphics card.

use super::output::AudioTransport;
use super::{Bus, Command, MAX_VOICES, Play, VoiceId};
use crate::bubbles::Bubbles;
use crate::sim_state::WorldSlot;
use glam::Vec2;
#[cfg(feature = "sim-world")]
use std::cell::OnceCell;
#[cfg(feature = "sim-world")]
use crate::world::paths::{FLOW_RADIUS, Flow, Paths};
#[cfg(feature = "sim-world")]
use crate::world::walk::{WALK_CELL, WalkMap};

/// How a sound with a place is heard. `ctx.audio.hearing`; all of it can be changed.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Hearing {
    /// Within this many pixels of the listener a sound has its full volume.
    pub near: f32,
    /// From this many pixels away a sound is silent. In between, the volume falls in a straight line.
    pub far: f32,
    /// A sound this many pixels to one side of the listener is wholly on that side.
    pub pan_width: f32,
    /// Do walls muffle? Off, no ray is cast and only distance and side count.
    pub walls: bool,
    /// This many pixels of solid ground on the way muffle a sound as far as it goes.
    pub wall: f32,
    /// The volume left of a sound that is muffled as far as it goes, from 0 to 1.
    pub wall_volume: f32,
    /// The low-pass cutoff of a sound that is muffled as far as it goes, in hertz.
    pub wall_cutoff: f32,
    /// Does the size of the space around the listener set the reverb? Off, no rays are
    /// cast for it and the reverb is left as the game set it.
    pub reverb: bool,
    /// Walls this many pixels from the listener, or further, make a room that counts as
    /// large. Walls more than twice as far away are not found: that way is open.
    pub room: f32,
    /// How much reverb is heard in a large room with walls all round, from 0 to 1.
    pub reverb_amount: f32,
    /// How long a sound takes to die away in a large room, in seconds.
    pub reverb_seconds: f32,
    /// The walk kind (an index into the kinds given to `World::enable_walk_map`) whose
    /// paths sound follows round corners, or `None` for sound that only goes through walls.
    /// With one named and the walk map on, a sound behind a wall is also heard by the way
    /// round, as loud as that way allows, if that is louder than through the wall.
    pub around: Option<usize>,
    /// This many pixels of way round, beyond the straight way, muffle a sound as far as
    /// `wall` pixels of solid ground do.
    pub bend: f32,
}

impl Default for Hearing {
    fn default() -> Hearing {
        Hearing {
            near: 48.0,
            far: 420.0,
            pan_width: 240.0,
            walls: true,
            wall: 16.0,
            wall_volume: 0.3,
            wall_cutoff: 500.0,
            reverb: false,
            room: 160.0,
            reverb_amount: 0.35,
            reverb_seconds: 1.8,
            around: None,
            bend: 160.0,
        }
    }
}

/// What reaches the listener of one sound.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Heard {
    /// From 0 to 1: the share of the sound's own volume that is left.
    pub volume: f32,
    /// From -1, left, to 1, right.
    pub pan: f32,
    /// The low-pass cutoff in hertz. Infinity when nothing is in the way.
    pub cutoff: f32,
}

/// The cutoff at which a low-pass filter no longer takes anything away.
const OPEN: f32 = 20_000.0;

impl Hearing {
    /// What a listener hears of a sound at `source`, with `blocked` saying how muffled it
    /// is: 0 with nothing in the way, 1 with `wall` pixels of solid ground or more.
    pub fn heard(&self, listener: Vec2, source: Vec2, blocked: f32) -> Heard {
        self.heard_along(listener, source, listener.distance(source), blocked)
    }

    /// What a listener hears of a sound at `source`, as `heard`, when the sound has
    /// `distance` pixels to go to reach the listener, which is the straight distance or
    /// the length of a way round. The pan is always from the straight offset.
    pub fn heard_along(&self, listener: Vec2, source: Vec2, distance: f32, blocked: f32) -> Heard {
        let offset = source - listener;
        let blocked = blocked.clamp(0.0, 1.0);
        Heard {
            volume: self.volume(distance, blocked),
            pan: (offset.x / self.pan_width.max(1.0)).clamp(-1.0, 1.0),
            // The cutoff comes down in equal steps of pitch, not of hertz.
            cutoff: if blocked == 0.0 { f32::INFINITY } else { OPEN * (self.wall_cutoff.clamp(20.0, OPEN) / OPEN).powf(blocked) },
        }
    }

    /// The share of its volume a sound keeps at `distance` pixels, before walls.
    fn reach(&self, distance: f32) -> f32 {
        ((self.far - distance) / (self.far - self.near).max(1.0)).clamp(0.0, 1.0)
    }

    /// The share of its volume a sound muffled as far as it goes loses.
    fn muffles(&self) -> f32 {
        1.0 - self.wall_volume.clamp(0.0, 1.0)
    }

    /// The share of its volume a sound keeps at `distance` pixels, muffled by `blocked`.
    fn volume(&self, distance: f32, blocked: f32) -> f32 {
        self.reach(distance) * (1.0 - blocked.clamp(0.0, 1.0) * self.muffles())
    }

    /// The muffling at which a sound at `distance` pixels keeps `volume` of its volume, if
    /// muffling changes it there.
    fn muffling_for(&self, volume: f32, distance: f32) -> Option<f32> {
        let (reach, muffles) = (self.reach(distance), self.muffles());
        (reach > 0.0 && muffles > 0.0).then(|| ((1.0 - volume / reach) / muffles).clamp(0.0, 1.0))
    }

    /// The pixels of detour that count as much as the whole muffling: `bend`, or the range
    /// of distances if that is less, so that a detour glides with `bend` infinite too.
    fn glide(&self) -> f32 {
        self.bend.max(1.0).min((self.far - self.near).max(1.0))
    }

    /// How muffled a sound is behind `solid` pixels of solid ground: 0 to 1.
    pub fn blocked(&self, solid: f32) -> f32 {
        if self.walls { (solid / self.wall.max(1.0)).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// The reverb of a room, from how far away its walls are in eight directions: how
    /// much of it is heard, and the seconds a sound takes to die away. `None` is a
    /// direction with no wall in reach. Both grow with the size of the room; open
    /// directions take from the amount, and with no wall at all there is no reverb.
    pub fn room_reverb(&self, walls: &[Option<f32>; ROOM_RAYS]) -> (f32, f32) {
        let room = self.room.max(1.0);
        let found = walls.iter().flatten().count();
        if found == 0 {
            return (0.0, SHORTEST_TAIL);
        }
        // The size of the room: how far away its walls are, against a large room's.
        let size = walls.iter().flatten().map(|&distance| (distance / room).clamp(0.0, 1.0)).sum::<f32>() / found as f32;
        let closed = found as f32 / ROOM_RAYS as f32;
        (self.reverb_amount.clamp(0.0, 1.0) * closed * size, SHORTEST_TAIL + (self.reverb_seconds - SHORTEST_TAIL).max(0.0) * size)
    }
}

/// The directions in which the room around the listener is measured.
pub const ROOM_RAYS: usize = 8;
/// How long a sound takes to die away in the smallest room, in seconds.
const SHORTEST_TAIL: f32 = 0.3;

/// What is known of the room around the listener.
#[derive(Default)]
struct Room {
    /// How far away the wall is in each direction, as last looked at.
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    walls: [Option<f32>; ROOM_RAYS],
    /// The direction to look in next: one a tick, in turn.
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    next: usize,
    /// Have all directions been looked in since the reverb was switched on?
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    known: bool,
    /// The amount and the seconds the mixer was last told.
    told: (f32, f32),
}

/// How fast the muffling of a playing sound may change, per tick: a wall that comes or
/// goes is heard over a sixth of a second, not as a jump.
const BLOCKED_STEP: f32 = 0.1;

#[cfg(feature = "sim-world")]
const FIELD_GRID: f32 = 16.0;
#[cfg(feature = "sim-world")]
const SNAP_SLACK: f32 = 2.0;
/// A cell whose cost in the field is within this many cells of the open-ground cost to
/// the target sees the target.
#[cfg(feature = "sim-world")]
const VIEW_SLACK: f32 = 0.5;

#[cfg(feature = "sim-world")]
fn octile(dx: f32, dy: f32) -> f32 {
    let (dx, dy) = (dx.abs(), dy.abs());
    dx.max(dy) + (std::f32::consts::SQRT_2 - 1.0) * dx.min(dy)
}

#[cfg(feature = "sim-world")]
fn octile_cells(a: (i32, i32), b: (i32, i32)) -> f32 {
    octile((a.0 - b.0) as f32, (a.1 - b.1) as f32)
}

#[cfg(feature = "sim-world")]
fn octile_between(a: Vec2, b: Vec2) -> f32 {
    octile(a.x - b.x, a.y - b.y)
}

#[cfg(feature = "sim-world")]
fn field_toward<'p>(paths: &'p Paths<'_>, kind: usize, listener: Vec2) -> Option<Flow<'p>> {
    let snapped = (listener / FIELD_GRID).round() * FIELD_GRID;
    let reaches_listener = |flow: &Flow<'_>| {
        let own = paths.cell_of(kind, listener)?;
        flow.cost(listener).filter(|&cost| cost <= octile_cells(own, flow.target()) + SNAP_SLACK)
    };
    paths.toward(kind, snapped).filter(|flow| reaches_listener(flow).is_some()).or_else(|| paths.toward(kind, listener))
}

/// Whether a straight line from `a` to `b`, points where actors stand, crosses no blocked
/// cell of the walk map. It is looked at half a cell up, in the cells the points stand in.
#[cfg(feature = "sim-world")]
fn open_between(map: &WalkMap, a: Vec2, b: Vec2) -> bool {
    let cell = WALK_CELL as f32;
    let (a, b) = (a - map.origin() - Vec2::Y * cell * 0.5, b - map.origin() - Vec2::Y * cell * 0.5);
    let steps = (a.distance(b) / (cell * 0.5)).ceil().max(1.0) as usize;
    (0..=steps).all(|i| {
        let p = a.lerp(b, i as f32 / steps as f32) / cell;
        !map.blocked(p.x.floor() as i32, p.y.floor() as i32)
    })
}

/// Which places on the walk map the listener is in open view of, kept for one tick.
#[cfg(feature = "sim-world")]
struct Sight {
    listener: Vec2,
    places: [(Vec2, bool); 128],
}

#[cfg(feature = "sim-world")]
impl Sight {
    fn new(listener: Vec2) -> Self {
        Self { listener, places: [(Vec2::NAN, false); 128] }
    }

    fn open(&mut self, map: &WalkMap, at: Vec2) -> bool {
        let slot = (at.x.to_bits() ^ at.y.to_bits().rotate_left(16)).wrapping_mul(0x9e37_79b9) >> 25;
        let place = &mut self.places[slot as usize];
        if place.0 != at {
            *place = (at, open_between(map, at, self.listener));
        }
        place.1
    }
}

/// How many pixels longer than the straight way the way round from `source` to the
/// listener is. The way follows the field from the source and leaves it, straight for the
/// listener, at the first cell in open view of both the target and the listener.
///
/// It also gives the first cell on the way in open view of the target: a later call with
/// the same field and source passes it as `seen` and starts from there.
#[cfg(feature = "sim-world")]
fn way_round(paths: &Paths<'_>, flow: &Flow<'_>, kind: usize, sight: &mut Sight, source: Vec2, seen: Option<Vec2>) -> Way {
    let none = Way { extra: None, seen: None };
    let map = paths.walk_map();
    let Some(from) = paths.cell_of(kind, source) else { return none };
    let target = flow.target();
    if (from.0 - target.0).abs() > FLOW_RADIUS || (from.1 - target.1).abs() > FLOW_RADIUS {
        return none;
    }
    let start = map.point(kind, from.0, from.1);
    let Some(total) = flow.cost(start) else { return none };
    let (mut at, mut first_seen) = (seen.unwrap_or(start), seen);
    for _ in 0..=total as usize + 1 {
        let Some(left) = flow.cost(at) else { break };
        if first_seen.is_some() || left <= octile_cells(map.cell_at(kind, at), target) + VIEW_SLACK {
            first_seen.get_or_insert(at);
            if sight.open(map, at) {
                let length = (total - left) * WALK_CELL as f32 + octile_between(at, sight.listener);
                return Way { extra: Some((length - octile_between(start, sight.listener)).max(0.0)), seen: first_seen };
            }
        }
        match flow.next(at) {
            Some(next) if next != at => at = next,
            _ => break,
        }
    }
    Way { extra: None, seen: first_seen }
}

/// What `way_round` finds: the extra pixels of the way round, and the first cell on it in
/// open view of the field's target.
#[derive(Copy, Clone, PartialEq)]
#[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
struct Way {
    extra: Option<f32>,
    seen: Option<Vec2>,
}

/// What a way round depends on but the listener: with all of it the same, so are the
/// field and its first cell in view of the target.
#[derive(Copy, Clone, PartialEq)]
#[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
struct Asked {
    fields_made: u64,
    target: (i32, i32),
    kind: usize,
    source: Vec2,
    cost: Option<f32>,
}

/// The way round a sound was last found to have, and what it was found from.
#[derive(Copy, Clone, PartialEq)]
#[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
struct Found {
    asked: Asked,
    listener: Vec2,
    way: Way,
}

/// A sound with a place, while it plays.
struct Placed {
    id: VoiceId,
    pos: Vec2,
    bus: Bus,
    /// The sound's own volume, before distance and walls.
    volume: f32,
    /// The sound's own pitch, before time bubbles.
    pitch: f32,
    /// Paused by the game (`Audio::pause`).
    paused: bool,
    /// Held by a frozen time bubble.
    held: bool,
    /// The pitch the mixer was last told.
    told_pitch: f32,
    /// How to play it, until the tick's end, when it is sent with what is heard of it.
    unsent: Option<Play>,
    /// How muffled it is now, from 0 to 1.
    blocked: f32,
    detour: f32,
    #[cfg_attr(not(feature = "sim-world"), allow(dead_code))]
    found: Option<Found>,
    /// The volume, pan and cutoff the mixer was last told.
    told: (f32, f32, f32),
}

impl Placed {
    /// Moves the muffling toward `blocked` by `BLOCKED_STEP` a tick. With the detour
    /// changing too, it moves the detour toward `detour` in a straight line, the larger of
    /// the two by `BLOCKED_STEP` a tick (the detour counted in `Hearing::glide` pixels), and
    /// sets the muffling, still by `BLOCKED_STEP` a tick at most, so that the volume goes in
    /// a straight line as well. A sound not yet sent takes both at once.
    fn settle(&mut self, blocked: f32, detour: f32, hearing: &Hearing, straight: f32) {
        if self.unsent.is_some() {
            (self.blocked, self.detour) = (blocked, detour);
            return;
        }
        let db = blocked - self.blocked;
        if detour == self.detour {
            self.blocked += db.clamp(-BLOCKED_STEP, BLOCKED_STEP);
            return;
        }
        let de = detour - self.detour;
        let share = (BLOCKED_STEP / db.abs().max(de.abs() / hearing.glide())).min(1.0);
        let (from, to) = (hearing.volume(straight + self.detour, self.blocked), hearing.volume(straight + detour, blocked));
        self.detour += de * share;
        self.blocked = match hearing.muffling_for(from + (to - from) * share, straight + self.detour) {
            Some(even) if share < 1.0 => even.clamp(self.blocked - BLOCKED_STEP, self.blocked + BLOCKED_STEP),
            _ => self.blocked + db * share,
        };
    }
}

/// Encapsulated controller for placed spatial sounds, room-size reverb rays, and
/// time-bubble pitch/hold modulation.
#[derive(Default)]
pub(super) struct SpatialAudio {
    listener: Option<Vec2>,
    placed: Vec<Placed>,
    room: Room,
}

impl SpatialAudio {
    pub(super) fn set_listener(&mut self, pos: Vec2) {
        self.listener = Some(pos);
    }

    pub(super) fn listener(&self) -> Option<Vec2> {
        self.listener
    }

    pub(super) fn play_at(&mut self, id: VoiceId, play: Play, pos: Vec2) {
        // The list is as long as the mixer has voices. One more lets go of the oldest,
        // which plays on as it was last heard.
        if self.placed.len() >= MAX_VOICES {
            self.placed.remove(0);
        }
        let (volume, pitch, bus) = (play.volume, play.pitch, play.bus);
        self.placed.push(Placed {
            id,
            pos,
            bus,
            volume,
            pitch,
            paused: false,
            held: false,
            told_pitch: pitch,
            unsent: Some(play),
            blocked: 0.0,
            detour: 0.0,
            found: None,
            told: (0.0, 0.0, 0.0),
        });
    }

    pub(super) fn set_volume(&mut self, id: VoiceId, volume: f32) -> bool {
        self.placed.iter_mut().find(|p| p.id == id).map(|p| p.volume = volume).is_some()
    }

    pub(super) fn set_pitch(&mut self, id: VoiceId, pitch: f32) -> bool {
        self.placed.iter_mut().find(|p| p.id == id).map(|p| p.pitch = pitch).is_some()
    }

    pub(super) fn set_position(&mut self, id: VoiceId, pos: Vec2) {
        if let Some(placed) = self.placed.iter_mut().find(|p| p.id == id) {
            placed.pos = pos;
        }
    }

    pub(super) fn pause(&mut self, id: VoiceId, on: bool, transport: &mut AudioTransport) -> bool {
        let Some(placed) = self.placed.iter_mut().find(|p| p.id == id) else { return false };
        let (was, sent) = (placed.paused || placed.held, placed.unsent.is_none());
        placed.paused = on;
        if sent && was != (on || placed.held) {
            transport.send(Command::Pause { id, on });
        }
        true
    }

    pub(super) fn placed(&self) -> usize {
        self.placed.len()
    }

    pub(super) fn heard_of(&self, id: VoiceId) -> Option<Heard> {
        let placed = self.placed.iter().find(|p| p.id == id && p.unsent.is_none())?;
        let (volume, pan, cutoff) = placed.told;
        Some(Heard { volume, pan, cutoff })
    }

    pub(super) fn muffled(&self, id: VoiceId) -> Option<f32> {
        self.placed.iter().find(|p| p.id == id && p.unsent.is_none()).map(|p| p.blocked)
    }

    pub(super) fn room_reverb(&self) -> (f32, f32) {
        self.room.told
    }

    /// Sets the reverb send of a sound with a place that has not been sent to the mixer
    /// yet, which a command to the mixer would reach before the sound. False for any other.
    pub(super) fn set_unsent_reverb(&mut self, id: VoiceId, send: f32) -> bool {
        let unsent = self.placed.iter_mut().find(|p| p.id == id).and_then(|p| p.unsent.as_mut());
        unsent.map(|play| play.reverb = send).is_some()
    }

    /// Drops a sound with a place that has not been sent to the mixer yet. Says whether there was one.
    pub(super) fn forget_unsent(&mut self, id: VoiceId) -> bool {
        let unsent = self.placed.iter().position(|p| p.id == id && p.unsent.is_some());
        unsent.map(|at| self.placed.remove(at)).is_some()
    }

    /// Discards every buffered unsent `play_at` on `bus` and notifies `on_discarded` for each.
    pub(super) fn discard_unsent_bus(&mut self, bus: Bus, mut on_discarded: impl FnMut(VoiceId)) {
        self.placed.retain(|p| {
            if p.unsent.is_some() && p.bus == bus {
                on_discarded(p.id);
                false
            } else {
                true
            }
        });
    }

    /// Discards every buffered unsent `play_at` on every bus and notifies `on_discarded` for each.
    pub(super) fn discard_unsent_all(&mut self, mut on_discarded: impl FnMut(VoiceId)) {
        self.placed.retain(|p| {
            if p.unsent.is_some() {
                on_discarded(p.id);
                false
            } else {
                true
            }
        });
    }

    pub(super) fn on_retired(&mut self, id: VoiceId) {
        self.placed.retain(|p| p.id != id);
    }

    /// Measures the room around the listener, a direction a tick, and sets the reverb
    /// from it. With `hearing.reverb` off, or no listener, it casts no ray, and turns
    /// off a reverb it had turned on.
    #[cfg(feature = "sim-world")]
    fn hear_room(&mut self, hearing: Hearing, world: &WorldSlot, transport: &mut AudioTransport) {
        let (Some(listener), true) = (self.listener, hearing.reverb) else {
            if self.room.told.0 != 0.0 {
                transport.send(Command::Reverb { amount: 0.0, seconds: self.room.told.1 });
            }
            self.room = Room::default();
            return;
        };
        let look = |ray: usize| world.solid_ahead(listener, Vec2::from_angle(ray as f32 * std::f32::consts::TAU / ROOM_RAYS as f32), hearing.room * 2.0);
        if self.room.known {
            self.room.walls[self.room.next] = look(self.room.next);
            self.room.next = (self.room.next + 1) % ROOM_RAYS;
        } else {
            // The first time, all round at once, so that the room is right from the start.
            self.room.walls = std::array::from_fn(look);
            self.room.known = true;
        }
        let (amount, seconds) = hearing.room_reverb(&self.room.walls);
        // Only a change worth hearing is sent on.
        if (amount - self.room.told.0).abs() > 0.004 || (seconds - self.room.told.1).abs() > 0.02 {
            self.room.told = (amount, seconds);
            transport.send(Command::Reverb { amount, seconds });
        }
    }

    pub(super) fn hear(&mut self, hearing: Hearing, world: &WorldSlot, bubbles: &Bubbles, transport: &mut AudioTransport) {
        #[cfg(not(feature = "sim-world"))]
        let _ = world;
        #[cfg(feature = "sim-world")]
        if transport.connected() {
            self.hear_room(hearing, world, transport);
        }
        #[cfg(feature = "sim-world")]
        let (paths, flow, mut sight, heard_from) = (OnceCell::new(), OnceCell::new(), None, self.listener);
        #[cfg(feature = "sim-world")]
        let mut round = |source: Vec2, found: &mut Option<Found>| {
            let (kind, listener) = (hearing.around?, heard_from?);
            let paths = paths.get_or_init(|| world.paths()).as_ref()?;
            let flow = flow.get_or_init(|| field_toward(paths, kind, listener)).as_ref()?;
            let cost = paths.cell_of(kind, source).and_then(|(x, y)| flow.cost(paths.walk_map().point(kind, x, y)));
            let asked = Asked { fields_made: paths.counts().1, target: flow.target(), kind, source, cost };
            let same = found.filter(|f| f.asked == asked);
            if let Some(last) = same.filter(|f| f.listener == listener) {
                return last.way.extra;
            }
            let sight = sight.get_or_insert_with(|| Sight::new(listener));
            let way = way_round(paths, flow, kind, sight, source, same.and_then(|f| f.way.seen));
            *found = Some(Found { asked, listener, way });
            way.extra
        };
        for placed in &mut self.placed {
            let listener = self.listener.unwrap_or(placed.pos);
            // A sound too far away to be heard needs no ray.
            #[cfg(feature = "sim-world")]
            let solid = {
                let in_reach = hearing.walls && placed.pos.distance(listener) < hearing.far;
                if in_reach { world.solid_between_capped(placed.pos, listener, hearing.wall.max(1.0)) } else { 0.0 }
            };
            #[cfg(not(feature = "sim-world"))]
            let solid = 0.0;
            #[cfg_attr(not(feature = "sim-world"), allow(unused_mut))]
            let mut blocked = hearing.blocked(solid);
            let straight = placed.pos.distance(listener);
            #[cfg_attr(not(feature = "sim-world"), allow(unused_mut))]
            let mut detour = 0.0;
            #[cfg(feature = "sim-world")]
            if blocked > 0.0 && let Some(extra) = round(placed.pos, &mut placed.found) {
                let bent = (extra / hearing.bend.max(1.0)).clamp(0.0, 1.0);
                let through = hearing.heard_along(listener, placed.pos, straight, blocked).volume;
                if hearing.heard_along(listener, placed.pos, straight + extra, bent).volume > through {
                    (detour, blocked) = (extra, bent);
                }
            }
            // A sound starts as muffled as it is; one that is playing gets there in steps.
            placed.settle(blocked, detour, &hearing, straight);
            let heard = hearing.heard_along(listener, placed.pos, straight + placed.detour, placed.blocked);
            let (id, now, before) = (placed.id, (placed.volume * heard.volume, heard.pan, heard.cutoff), placed.told);
            placed.told = now;
            // Time bubbles: with none, the rate is 1 and the pitch the sound's own.
            let rate = bubbles.rate_at(placed.pos);
            let (held, was_held) = (rate == 0.0, placed.held);
            let pitch = if held { placed.told_pitch } else { placed.pitch * rate };
            let (pitch_changed, paused) = (pitch != placed.told_pitch, placed.paused);
            (placed.held, placed.told_pitch) = (held, pitch);
            match placed.unsent.take() {
                Some(mut play) => {
                    (play.volume, play.pan, play.lowpass, play.pitch) = (now.0, now.1, now.2, pitch);
                    transport.send_play(id, play);
                    if held || paused {
                        transport.send(Command::Pause { id, on: true });
                    }
                }
                None => {
                    if pitch_changed {
                        transport.send(Command::SetPitch { id, pitch });
                    }
                    if held != was_held && !paused {
                        transport.send(Command::Pause { id, on: held });
                    }
                    if now.0 != before.0 {
                        transport.send(Command::SetVolume { id, volume: now.0 });
                    }
                    if now.1 != before.1 {
                        transport.send(Command::SetPan { id, pan: now.1 });
                    }
                    if now.2 != before.2 {
                        transport.send(Command::SetLowpass { id, cutoff: now.2 });
                    }
                }
            }
        }
    }
}
