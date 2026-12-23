//! Actor behaviours written in Rust (SPEC.md sections 14.2, 15.4 and 14.7).
//!
//! A Rust behaviour is the same thing to the engine as a Lua one: a name, hooks that run in
//! the actor's place in the run order, and up to 16 vars. A game with a hot behaviour can move
//! it from Lua to Rust and keep the same run order, state hash, snapshots, World Saves and
//! inspector.
//!
//! An actor's own state is one packed block in the layout of `Scripts`' vars buffer: its
//! generation, its behaviour's number, its place in the run order, whether a hook failed, and
//! 16 slots of 16 bytes. Hashing, snapshots and saves read those bytes. `Behaviours` keeps its
//! blocks apart from Lua's, and the hash takes each actor's block from whichever side owns it.

use crate::actors::{Actor, ActorId, Actors, Row};
use crate::error_sink::{ErrorSink, Overflow};
#[cfg(not(feature = "lua"))]
use crate::sim::StateHash;
use crate::world_ctx::WorldCtx;
use glam::Vec2;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// The layout of one actor's packed vars, shared by the Lua side (`script/mirror.rs`) and this
/// one. Both sides write the same bytes for the same state, so that equal vars hash alike.
pub(crate) mod vars {
    pub const HEAD: usize = 16;
    pub const BLOCK: usize = 272;
    pub const SLOT: usize = 16;
    pub const MAX_VARS: usize = 16;

    pub const HEAD_ORDER: usize = 0;
    pub const HEAD_IN_USE: usize = 4;

    pub const BLOCK_GEN: usize = 0;
    pub const BLOCK_BEHAVIOUR: usize = 4;
    pub const BLOCK_ORDER: usize = 8;
    pub const BLOCK_BROKEN: usize = 12;
    pub const BLOCK_VALUES: usize = 16;

    pub const TAG_NUMBER: u8 = 1;
    pub const TAG_BOOLEAN: u8 = 2;
    pub const TAG_VECTOR: u8 = 3;
    pub const TAG_ACTOR: u8 = 4;

    pub const VAL_TAG: usize = 0;
    pub const VAL_BOOL: usize = 4;
    pub const VAL_VEC_X: usize = 4;
    pub const VAL_VEC_Y: usize = 8;
    pub const VAL_VEC_Z: usize = 12;
    pub const VAL_NUMBER: usize = 8;
    pub const VAL_ACTOR: usize = 8;

    const _: () = assert!(BLOCK == BLOCK_VALUES + MAX_VARS * SLOT);
    const _: () = assert!(SLOT == 16 && VAL_NUMBER == 8 && VAL_ACTOR == 8);
    #[cfg(feature = "debug-overlay")]
    const _: () = assert!(MAX_VARS == crate::tuning::MAX_VARS);
}

use vars::{BLOCK, BLOCK_BEHAVIOUR, BLOCK_BROKEN, BLOCK_GEN, BLOCK_ORDER, BLOCK_VALUES, HEAD, HEAD_IN_USE, HEAD_ORDER, MAX_VARS, SLOT};

/// What the engine threads through ticks, snapshots, hashes and saves as "the scripts": Lua's
/// host with the Rust behaviours inside it, or, without `lua`, the Rust behaviours alone.
#[cfg(feature = "lua")]
pub(crate) type ScriptHost = crate::script::Scripts;
#[cfg(not(feature = "lua"))]
pub(crate) type ScriptHost = Behaviours;
#[cfg(all(feature = "lua", feature = "rewind"))]
pub(crate) type HostSnapshot = crate::script::ScriptsSnapshot;
#[cfg(all(not(feature = "lua"), feature = "rewind"))]
pub(crate) type HostSnapshot = BehavioursSnapshot;

/// One var of a Rust behaviour: its place in `Behaviour::VARS`, counted from 0.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Var(u8);

impl Var {
    /// The var named at place `index` of `Behaviour::VARS`.
    pub const fn at(index: u8) -> Var {
        Var(index)
    }
}

/// What a var holds: the four kinds a Lua `vars` entry holds.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Value {
    Unset,
    Number(f64),
    Bool(bool),
    Vector([f32; 3]),
    Actor(ActorId),
}

impl From<f64> for Value {
    fn from(n: f64) -> Value {
        Value::Number(n)
    }
}
impl From<f32> for Value {
    fn from(n: f32) -> Value {
        Value::Number(f64::from(n))
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}
impl From<Vec2> for Value {
    fn from(v: Vec2) -> Value {
        Value::Vector([v.x, v.y, 0.0])
    }
}
impl From<ActorId> for Value {
    fn from(id: ActorId) -> Value {
        Value::Actor(id)
    }
}

fn encode(value: Value, slot: &mut [u8]) {
    slot.fill(0);
    match value {
        Value::Unset => {}
        Value::Number(n) => {
            slot[vars::VAL_TAG] = vars::TAG_NUMBER;
            slot[vars::VAL_NUMBER..vars::VAL_NUMBER + 8].copy_from_slice(&n.to_le_bytes());
        }
        Value::Bool(b) => {
            slot[vars::VAL_TAG] = vars::TAG_BOOLEAN;
            slot[vars::VAL_BOOL..vars::VAL_BOOL + 4].copy_from_slice(&u32::from(b).to_le_bytes());
        }
        Value::Vector([x, y, z]) => {
            slot[vars::VAL_TAG] = vars::TAG_VECTOR;
            slot[vars::VAL_VEC_X..vars::VAL_VEC_X + 4].copy_from_slice(&x.to_le_bytes());
            slot[vars::VAL_VEC_Y..vars::VAL_VEC_Y + 4].copy_from_slice(&y.to_le_bytes());
            slot[vars::VAL_VEC_Z..vars::VAL_VEC_Z + 4].copy_from_slice(&z.to_le_bytes());
        }
        Value::Actor(id) => {
            slot[vars::VAL_TAG] = vars::TAG_ACTOR;
            slot[vars::VAL_ACTOR..vars::VAL_ACTOR + 8].copy_from_slice(&id.to_number().to_le_bytes());
        }
    }
}

fn decode(slot: &[u8]) -> Value {
    let f32_at = |o: usize| f32::from_le_bytes(slot[o..o + 4].try_into().unwrap());
    let f64_at = |o: usize| f64::from_le_bytes(slot[o..o + 8].try_into().unwrap());
    match slot[vars::VAL_TAG] {
        vars::TAG_NUMBER => Value::Number(f64_at(vars::VAL_NUMBER)),
        vars::TAG_BOOLEAN => Value::Bool(u32::from_le_bytes(slot[vars::VAL_BOOL..vars::VAL_BOOL + 4].try_into().unwrap()) != 0),
        vars::TAG_VECTOR => Value::Vector([f32_at(vars::VAL_VEC_X), f32_at(vars::VAL_VEC_Y), f32_at(vars::VAL_VEC_Z)]),
        vars::TAG_ACTOR => Value::Actor(ActorId::from_number(f64_at(vars::VAL_ACTOR))),
        _ => Value::Unset,
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn put_u32(bytes: &mut [u8], at: usize, v: u32) {
    bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// An actor behaviour written in Rust.
///
/// The value is per kind and read only: it holds what every actor of the kind shares, such as
/// tuning. An actor's own state lives in its vars, the same 16 slots a Lua actor has, so that
/// snapshots, World Saves, the inspector and `state_hash` treat both alike. `VARS` names them
/// in the order a Lua behaviour that this replaces first writes them: the hash of an actor
/// depends on that order. `run` coroutines stay with Lua; a behaviour that needs steps keeps
/// its step in a var.
pub trait Behaviour: 'static {
    /// The names of the behaviour's vars, at most 16. `Var::at(n)` is the one at place `n`.
    const VARS: &'static [&'static str];

    /// Runs once when the behaviour is attached.
    fn spawn(&self, _me: &mut Me) {}

    /// Runs once per step an actor takes in a tick, in its place in the run order.
    fn update(&self, _me: &mut Me) {}
}

trait Erased {
    fn spawn(&self, me: &mut Me);
    fn update(&self, me: &mut Me);
}

impl<B: Behaviour> Erased for B {
    fn spawn(&self, me: &mut Me) {
        Behaviour::spawn(self, me);
    }

    fn update(&self, me: &mut Me) {
        Behaviour::update(self, me);
    }
}

/// Where a Rust actor's row is read and written: the actor pool between ticks, or the row
/// buffer that Lua reads while the scripts run, so that the two sides see each other's writes
/// in the order the actors run.
pub(crate) trait RowStore {
    fn read(&self, actors: &Actors, index: usize) -> Row;
    fn write(&self, actors: &mut Actors, index: usize, row: &Row);
    fn despawn(&self, actors: &mut Actors, id: ActorId);
    fn spawned(&self, actors: &Actors, id: ActorId);
    fn nearest(&self, actors: &Actors, from: Vec2, tag: &str, radius: f32) -> Option<ActorId>;
}

/// The actor pool itself: for hooks that run outside the scripts' tick, and without Lua.
pub(crate) struct DirectRows;

impl RowStore for DirectRows {
    fn read(&self, actors: &Actors, index: usize) -> Row {
        actors.row(index)
    }

    fn write(&self, actors: &mut Actors, index: usize, row: &Row) {
        actors.apply_row(index, row);
    }

    fn despawn(&self, actors: &mut Actors, id: ActorId) {
        actors.despawn(id);
    }

    fn spawned(&self, _: &Actors, _: ActorId) {}

    fn nearest(&self, actors: &Actors, from: Vec2, tag: &str, radius: f32) -> Option<ActorId> {
        let bit = actors.tag_bit(tag)?;
        actors.nearest(from, bit, radius, None)
    }
}

/// What the Lua side does for Rust behaviours: hands out places in the run order, gives up
/// what it keeps for an actor, and attaches what is not a Rust behaviour. `()` is no Lua.
pub(crate) trait LuaSide {
    /// The next place in the run order, or `None` without Lua.
    fn alloc_place(&mut self) -> Option<u32>;
    /// Takes away what Lua keeps for `actor`. Returns the place its Lua behaviour had, if any.
    fn detach(&mut self, actor: ActorId) -> Option<u32>;
    /// Gives `actor` the Lua behaviour `name` and runs its `spawn` hook; a name Lua does not
    /// define is reported.
    #[cfg(feature = "lua")]
    fn attach_lua(&mut self, world: &mut WorldCtx, actor: ActorId, name: &str);
}

#[cfg(not(feature = "lua"))]
impl LuaSide for () {
    fn alloc_place(&mut self) -> Option<u32> {
        None
    }

    fn detach(&mut self, _: ActorId) -> Option<u32> {
        None
    }
}

struct Kind {
    name: String,
    vars: &'static [&'static str],
    number: u32,
    run: Box<dyn Erased>,
}

#[derive(Copy, Clone)]
struct Placed {
    place: u32,
    id: ActorId,
}

pub(crate) struct Spawned {
    pub(crate) id: ActorId,
    pub(crate) behaviour: String,
}

/// The Rust behaviours of a game, and the actors that run them.
pub struct Behaviours {
    kinds: Vec<Kind>,
    kind_at: Vec<u16>,
    next_number: u32,
    blocks: Vec<u8>,
    order: Vec<Placed>,
    compact_due: bool,
    pending: Vec<Spawned>,
    errors: ErrorSink,
    capacity: usize,
}

#[cfg(feature = "rewind")]
#[derive(Default)]
pub(crate) struct BehavioursSnapshot {
    blocks: Vec<u8>,
}

#[cfg(feature = "rewind")]
impl Clone for BehavioursSnapshot {
    fn clone(&self) -> Self {
        BehavioursSnapshot { blocks: self.blocks.clone() }
    }

    fn clone_from(&mut self, from: &Self) {
        self.blocks.clone_from(&from.blocks);
    }
}

impl Default for Behaviours {
    fn default() -> Self {
        Behaviours::new(0)
    }
}

impl Behaviours {
    /// `capacity` is the most actors that can exist at once.
    pub fn new(capacity: usize) -> Behaviours {
        Behaviours {
            kinds: Vec::new(),
            kind_at: Vec::new(),
            next_number: 1,
            blocks: Vec::new(),
            order: Vec::new(),
            compact_due: false,
            pending: Vec::new(),
            errors: ErrorSink::new(64, Overflow::DropNew),
            capacity,
        }
    }

    /// Defines the behaviour `name`. `reserve` gives a new name its number among all
    /// behaviours, `None` without Lua, or refuses a name that Lua defines, with a message here
    /// and in the error list. Defining a name again replaces the behaviour, keeping its number.
    pub(crate) fn define<B: Behaviour>(&mut self, name: &str, value: B, reserve: impl FnOnce(&str) -> Result<Option<u32>, String>) -> Result<(), String> {
        let refuse = |this: &mut Self, why: String| {
            this.errors.push(why.clone());
            Err(why)
        };
        if B::VARS.len() > MAX_VARS {
            return refuse(self, format!("behaviour '{name}' names {} vars; an actor keeps at most {MAX_VARS}", B::VARS.len()));
        }
        if let Some(i) = B::VARS.iter().enumerate().find_map(|(i, v)| B::VARS[..i].contains(v).then_some(i)) {
            return refuse(self, format!("behaviour '{name}' names the var '{}' twice", B::VARS[i]));
        }
        if let Some(at) = self.kind_index(name) {
            self.kinds[at].run = Box::new(value);
            self.kinds[at].vars = B::VARS;
            return Ok(());
        }
        let number = match reserve(name) {
            Ok(Some(number)) => number,
            Ok(None) => {
                let n = self.next_number;
                self.next_number += 1;
                n
            }
            Err(e) => return refuse(self, e),
        };
        let at = self.kinds.len();
        self.kinds.push(Kind { name: name.to_string(), vars: B::VARS, number, run: Box::new(value) });
        if self.kind_at.len() <= number as usize {
            self.kind_at.resize(number as usize + 1, 0);
        }
        self.kind_at[number as usize] = at as u16 + 1;
        Ok(())
    }

    fn kind_index(&self, name: &str) -> Option<usize> {
        self.kinds.iter().position(|k| k.name == name)
    }

    /// Whether the Rust behaviour `name` is defined.
    pub fn has_behaviour(&self, name: &str) -> bool {
        self.kind_index(name).is_some()
    }

    fn kind_of_number(&self, number: u32) -> Option<usize> {
        match self.kind_at.get(number as usize) {
            Some(&k) if k > 0 => Some(usize::from(k) - 1),
            _ => None,
        }
    }

    pub(crate) fn errors(&self) -> &[String] {
        self.errors.messages()
    }

    #[cfg(feature = "lua")]
    pub(crate) fn take_errors(&mut self) -> Vec<String> {
        self.errors.take()
    }

    pub(crate) fn report(&mut self, message: String) {
        eprintln!("voidlith behaviour error: {message}");
        self.errors.push(message);
    }

    fn in_use(&self) -> bool {
        self.blocks.len() >= HEAD && u32_at(&self.blocks, HEAD_IN_USE) != 0
    }

    #[cfg(feature = "lua")]
    pub(crate) fn has_actors(&self) -> bool {
        !self.order.is_empty()
    }

    fn ensure_blocks(&mut self) {
        if self.blocks.is_empty() {
            self.blocks = vec![0; HEAD + self.capacity * BLOCK];
        }
        put_u32(&mut self.blocks, HEAD_IN_USE, 1);
    }

    fn block_range(index: usize) -> std::ops::Range<usize> {
        let start = HEAD + index * BLOCK;
        start..start + BLOCK
    }

    /// The block of the Rust actor at slot `index` when its generation is `generation`.
    pub(crate) fn block_for(&self, index: usize, generation: u32) -> Option<&[u8; BLOCK]> {
        let block = self.blocks.get(Self::block_range(index))?;
        (u32_at(block, BLOCK_GEN) == generation && u32_at(block, BLOCK_BEHAVIOUR) != 0).then(|| block.try_into().expect("a block is BLOCK bytes"))
    }

    fn kind_of(&self, actor: ActorId) -> Option<usize> {
        let block = self.block_for(actor.index(), actor.generation())?;
        self.kind_of_number(u32_at(block, BLOCK_BEHAVIOUR))
    }

    fn alloc_place(&mut self, lua: &mut impl LuaSide) -> u32 {
        lua.alloc_place().unwrap_or_else(|| {
            let place = u32_at(&self.blocks, HEAD_ORDER) + 1;
            put_u32(&mut self.blocks, HEAD_ORDER, place);
            place
        })
    }

    fn insert_placed(&mut self, placed: Placed) {
        let at = self.order.partition_point(|p| p.place < placed.place);
        self.order.insert(at, placed);
    }

    /// Gives `actor` the Rust behaviour `name` and runs its `spawn` hook. The actor keeps its
    /// place in the run order if it had a behaviour, Lua's or Rust's. False when `name` is not
    /// a Rust behaviour.
    pub(crate) fn attach<R: RowStore>(&mut self, world: &mut WorldCtx, rows: &R, actor: ActorId, name: &str, lua: &mut impl LuaSide, given: Option<u32>) -> bool {
        let Some(kind) = self.kind_index(name) else { return false };
        if !world.sim.actors.alive(actor) {
            return true;
        }
        self.ensure_blocks();
        let index = actor.index();
        let had_rust = self.block_for(index, actor.generation()).map(|b| u32_at(b, BLOCK_ORDER));
        let place = match had_rust.or(given).or_else(|| lua.detach(actor)) {
            Some(place) if place != 0 => place,
            _ => self.alloc_place(lua),
        };
        if had_rust.is_none() {
            self.insert_placed(Placed { place, id: actor });
        }
        let block = &mut self.blocks[Self::block_range(index)];
        block.fill(0);
        put_u32(block, BLOCK_GEN, actor.generation());
        put_u32(block, BLOCK_BEHAVIOUR, self.kinds[kind].number);
        put_u32(block, BLOCK_ORDER, place);
        self.run_hook(world, rows, actor, false);
        true
    }

    #[cfg(feature = "lua")]
    /// Takes the Rust behaviour away from `actor`, returning the place it had, for a Lua
    /// behaviour that replaces it.
    pub(crate) fn release(&mut self, actor: ActorId) -> Option<u32> {
        let block = self.block_for(actor.index(), actor.generation())?;
        let place = u32_at(block, BLOCK_ORDER);
        self.blocks[Self::block_range(actor.index())].fill(0);
        self.order.retain(|p| p.id != actor);
        Some(place)
    }

    fn run_hook<R: RowStore>(&mut self, world: &mut WorldCtx, rows: &R, actor: ActorId, update: bool) {
        let index = actor.index();
        let Some(kind) = self.kind_of(actor).filter(|_| world.sim.actors.alive(actor)) else {
            self.compact_due = true;
            return;
        };
        let Behaviours { kinds, blocks, errors, pending, compact_due, .. } = self;
        let (kind, block) = (&kinds[kind], &mut blocks[Self::block_range(index)]);
        if u32_at(block, BLOCK_BROKEN) != 0 {
            return;
        }
        let row = rows.read(&world.sim.actors, index);
        let mut left = if update { (row.flags() >> Row::STEPS_SHIFT) & ((1 << Row::STEPS_BITS) - 1) } else { 1 };
        let mut me = Me { world, rows, id: actor, row, row_written: false, block, names: kind.vars, behaviour: &kind.name, errors, pending, gone: false };
        while left > 0 {
            left -= 1;
            let result = catch_unwind(AssertUnwindSafe(|| if update { kind.run.update(&mut me) } else { kind.run.spawn(&mut me) }));
            if let Err(panic) = result {
                let why = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned()).unwrap_or_default();
                let message = format!("{}.{}: panicked: {why}", kind.name, if update { "update" } else { "spawn" });
                eprintln!("voidlith behaviour error: {message}");
                me.errors.push(message);
                put_u32(me.block, BLOCK_BROKEN, 1);
                return;
            }
            if me.gone {
                *compact_due = true;
                return;
            }
            if std::mem::take(&mut me.row_written) {
                rows.write(&mut me.world.sim.actors, index, &me.row);
            }
        }
    }

    #[cfg(feature = "lua")]
    pub(crate) fn placed(&self, k: usize) -> Option<(u32, ActorId)> {
        self.order.get(k).map(|p| (p.place, p.id))
    }

    #[cfg(feature = "lua")]
    pub(crate) fn placed_len(&self) -> usize {
        self.order.len()
    }

    /// Counts the actors in the run order that `alive` accepts; a gone actor stays in the order
    /// until `compact`.
    #[cfg(feature = "lua")]
    pub(crate) fn placed_alive(&self, alive: impl Fn(ActorId) -> bool) -> usize {
        self.order.iter().filter(|p| alive(p.id)).count()
    }

    /// Runs `update` from position `from` of the run order up to `to`, stopping before an actor
    /// placed after `lua_next` and after any hook that spawned. Returns where it stopped.
    pub(crate) fn update_run<R: RowStore>(&mut self, from: usize, to: usize, lua_next: u32, world: &mut WorldCtx, rows: &R) -> usize {
        let mut k = from;
        while k < to {
            let Some(p) = self.order.get(k).copied() else { return to };
            if k > from && lua_next < p.place {
                break;
            }
            self.run_hook(world, rows, p.id, true);
            k += 1;
            if !self.pending.is_empty() {
                break;
            }
        }
        k
    }

    /// What the hooks that ran since the last call spawned, in the order they spawned it, to
    /// attach; `None` for nothing.
    #[cfg(feature = "lua")]
    pub(crate) fn take_spawned(&mut self) -> Option<Vec<Spawned>> {
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }

    #[cfg(not(feature = "lua"))]
    fn attach_spawned(&mut self, world: &mut WorldCtx, rows: &DirectRows) {
        while !self.pending.is_empty() {
            for s in std::mem::take(&mut self.pending) {
                if !self.attach(world, rows, s.id, &s.behaviour, &mut (), None) {
                    self.report(format!("there is no behaviour named '{}'", s.behaviour));
                }
            }
        }
    }

    #[cfg(not(feature = "lua"))]
    pub(crate) fn define_behaviour<B: Behaviour>(&mut self, name: &str, value: B) -> Result<(), String> {
        self.define(name, value, |_| Ok(None))
    }

    /// Gives `actor` the behaviour `name` and runs its `spawn` hook. Without Lua, a name that
    /// is not a Rust behaviour is reported.
    #[cfg(not(feature = "lua"))]
    pub(crate) fn attach_named(&mut self, world: &mut WorldCtx, actor: ActorId, name: &str) {
        if self.attach(world, &DirectRows, actor, name, &mut (), None) {
            self.attach_spawned(world, &DirectRows);
        } else {
            self.report(format!("there is no behaviour named '{name}'"));
        }
    }

    /// Drops the Rust actors that are gone from the run order, once a hook has found one gone.
    pub(crate) fn compact(&mut self, actors: &Actors) {
        if !std::mem::take(&mut self.compact_due) {
            return;
        }
        let blocks = &self.blocks;
        self.order.retain(|p| {
            actors.alive(p.id)
                && blocks.get(Self::block_range(p.id.index())).is_some_and(|b| u32_at(b, BLOCK_GEN) == p.id.generation() && u32_at(b, BLOCK_BEHAVIOUR) != 0)
        });
    }

    #[cfg(not(feature = "lua"))]
    pub(crate) fn tick_actors(&mut self, world: &mut WorldCtx) {
        let count = self.order.len();
        let mut k = 0;
        while k < count {
            k = self.update_run(k, count, u32::MAX, world, &DirectRows);
            self.attach_spawned(world, &DirectRows);
        }
        self.compact(&world.sim.actors);
    }

    #[cfg(not(feature = "lua"))]
    pub(crate) fn hash_into(&self, actors: &Actors, hash: &mut StateHash) {
        if !self.in_use() {
            return;
        }
        hash.write(&self.blocks[HEAD_ORDER..HEAD_ORDER + 4]);
        for i in 0..actors.high_water() {
            let generation = actors.row(i).generation();
            if generation != Row::FREE
                && let Some(block) = self.block_for(i, generation)
            {
                hash.write_pod(&(i as u32));
                hash.write(block);
            }
        }
    }

    /// Copies the blocks into `into`, reusing its memory. Clears it when no behaviour was attached.
    #[cfg(feature = "rewind")]
    pub(crate) fn save(&self, actors: &Actors, into: &mut BehavioursSnapshot) {
        if self.in_use() {
            into.blocks.resize(HEAD + actors.high_water() * BLOCK, 0);
            into.blocks.copy_from_slice(&self.blocks[..HEAD + actors.high_water() * BLOCK]);
        } else {
            into.blocks.clear();
        }
    }

    /// Puts a snapshot back, after the actors were restored. `rows_before` is how many actor
    /// slots were in use until then.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore(&mut self, actors: &Actors, from: &BehavioursSnapshot, rows_before: usize) {
        if from.blocks.is_empty() && !self.in_use() {
            return;
        }
        self.ensure_blocks();
        let end = HEAD + rows_before.max(actors.high_water()) * BLOCK;
        let saved = from.blocks.len();
        self.blocks[..saved].copy_from_slice(&from.blocks);
        self.blocks[saved..end.max(saved)].fill(0);
        if from.blocks.is_empty() {
            self.blocks[..HEAD].fill(0);
        }
        self.rebuild_order(actors);
    }

    fn rebuild_order(&mut self, actors: &Actors) {
        self.order.clear();
        for i in 0..actors.high_water() {
            let generation = actors.row(i).generation();
            if generation == Row::FREE {
                continue;
            }
            if let Some(block) = self.block_for(i, generation)
                && self.kind_of_number(u32_at(block, BLOCK_BEHAVIOUR)).is_some()
            {
                let place = u32_at(block, BLOCK_ORDER);
                self.order.push(Placed { place, id: ActorId::from_parts(i as u32, generation) });
            }
        }
        self.order.sort_by_key(|p| p.place);
    }
}

#[cfg(any(feature = "lua", feature = "debug-overlay"))]
impl Behaviours {
    fn named_var(&self, actor: ActorId, name: &str) -> Option<(usize, Option<std::ops::Range<usize>>)> {
        let kind = self.kind_of(actor)?;
        let values = Self::block_range(actor.index()).start + BLOCK_VALUES;
        let n = self.kinds[kind].vars.iter().position(|v| *v == name);
        Some((kind, n.map(|n| values + n * SLOT..values + (n + 1) * SLOT)))
    }

    /// The var `name` of `actor`, as a script reads `vars.name`: `Unset` for a name its
    /// behaviour does not name. `None` when no Rust behaviour is attached to `actor`.
    #[cfg(feature = "lua")]
    pub(crate) fn read_var(&self, actor: ActorId, name: &str) -> Option<Value> {
        let (_, at) = self.named_var(actor, name)?;
        Some(at.map_or(Value::Unset, |at| decode(&self.blocks[at])))
    }

    /// Sets the var `name` of `actor`, as a script sets `vars.name`. An error for a name its
    /// behaviour does not name. `None` when no Rust behaviour is attached to `actor`.
    pub(crate) fn write_var(&mut self, actor: ActorId, name: &str, value: Value) -> Option<Result<(), String>> {
        let (kind, at) = self.named_var(actor, name)?;
        let Some(at) = at else { return Some(Err(format!("behaviour '{}' names no var '{name}'", self.kinds[kind].name))) };
        encode(value, &mut self.blocks[at]);
        Some(Ok(()))
    }
}

#[cfg(feature = "save")]
mod save {
    use super::*;
    use crate::save::cpu::{ScriptActorSave, ScriptVarSave, ScriptsSave};
    use std::collections::HashSet;

    impl Behaviours {
        /// Adds the Rust actors, their var layouts and the run order counter to a World Save.
        /// `next_order` is Lua's counter when Lua is compiled in, which is the one shared.
        pub(crate) fn to_save(&self, actors: &Actors, into: &mut Option<ScriptsSave>, next_order: Option<u32>) {
            if !self.in_use() {
                return;
            }
            let save = into.get_or_insert_with(ScriptsSave::default);
            save.next_order = next_order.unwrap_or_else(|| u32_at(&self.blocks, HEAD_ORDER));
            let mut mine = Vec::new();
            for i in 0..actors.high_water() {
                let generation = actors.row(i).generation();
                if generation == Row::FREE {
                    continue;
                }
                let Some(block) = self.block_for(i, generation) else { continue };
                let Some(kind) = self.kind_of_number(u32_at(block, BLOCK_BEHAVIOUR)) else { continue };
                let kind = &self.kinds[kind];
                let vars = kind
                    .vars
                    .iter()
                    .enumerate()
                    .filter_map(|(n, name)| {
                        let at = BLOCK_VALUES + n * SLOT;
                        let value = match decode(&block[at..at + SLOT]) {
                            Value::Unset => return None,
                            Value::Number(x) => ScriptVarSave::Number(x),
                            Value::Bool(b) => ScriptVarSave::Bool(b),
                            Value::Vector(v) => ScriptVarSave::Vector(v),
                            Value::Actor(id) => ScriptVarSave::Actor(id.index() as u32, id.generation()),
                        };
                        Some((name.to_string(), value))
                    })
                    .collect();
                mine.push(ScriptActorSave {
                    slot: i as u32,
                    generation,
                    behaviour: kind.name.clone(),
                    order: u32_at(block, BLOCK_ORDER),
                    broken: u32_at(block, BLOCK_BROKEN) != 0,
                    vars,
                });
            }
            let slots: HashSet<u32> = mine.iter().map(|a| a.slot).collect();
            save.actors.retain(|a| !slots.contains(&a.slot));
            save.actors.extend(mine);
            save.actors.sort_by_key(|a| a.slot);
            for kind in &self.kinds {
                if !save.var_layouts.iter().any(|(n, _)| *n == kind.name) {
                    save.var_layouts.push((kind.name.clone(), kind.vars.iter().map(|v| v.to_string()).collect()));
                }
            }
        }

        /// Splits a World Save in two: what Lua loads, and what this side does. The Rust
        /// actors are left out of the first, with the layouts of the Rust behaviours.
        pub(crate) fn split_save(&self, save: &ScriptsSave) -> (ScriptsSave, Vec<ScriptActorSave>) {
            let mut lua = save.clone();
            lua.actors.retain(|a| !self.has_behaviour(&a.behaviour));
            lua.var_layouts.retain(|(name, _)| !self.has_behaviour(name));
            let mine = save.actors.iter().filter(|a| self.has_behaviour(&a.behaviour)).cloned().collect();
            (lua, mine)
        }

        /// Puts the Rust actors of a World Save back, as `ScriptsSave` holds them. `own_counter`
        /// is true when no Lua keeps the counter of places in the run order.
        pub(crate) fn load_scripts_save(&mut self, actors: &Actors, save: Option<&ScriptsSave>, own_counter: bool) {
            let (next, mine) = match save {
                Some(s) => (s.next_order, self.split_save(s).1),
                None => (0, Vec::new()),
            };
            self.load_save(actors, &mine, next, own_counter);
        }

        /// Whether the Rust actors of a World Save fit: each var is one its behaviour names.
        pub(crate) fn check_save(&self, actors: &[ScriptActorSave], capacity: usize) -> Result<(), String> {
            for a in actors {
                if a.slot as usize >= capacity {
                    return Err(format!("world save script actor slot {} exceeds actor pool capacity {capacity}", a.slot));
                }
                let kind = &self.kinds[self.kind_index(&a.behaviour).expect("split by name")];
                if let Some((name, _)) = a.vars.iter().find(|(name, _)| !kind.vars.contains(&name.as_str())) {
                    return Err(format!("world save gives behaviour '{}' the var '{name}', which it does not name", a.behaviour));
                }
            }
            Ok(())
        }

        /// Puts the Rust actors of a World Save back, after the actors were. Call it with no
        /// actors when a save holds none, so that what was here goes.
        pub(crate) fn load_save(&mut self, actors: &Actors, saved: &[ScriptActorSave], next_order: u32, uses_own_counter: bool) {
            if saved.is_empty() && !self.in_use() {
                return;
            }
            self.ensure_blocks();
            self.blocks.fill(0);
            self.blocks[HEAD_IN_USE] = 1;
            if uses_own_counter {
                put_u32(&mut self.blocks, HEAD_ORDER, next_order);
            }
            for a in saved {
                let Some(kind) = self.kind_index(&a.behaviour) else { continue };
                let block = &mut self.blocks[Self::block_range(a.slot as usize)];
                put_u32(block, BLOCK_GEN, a.generation);
                put_u32(block, BLOCK_BEHAVIOUR, self.kinds[kind].number);
                put_u32(block, BLOCK_ORDER, a.order);
                put_u32(block, BLOCK_BROKEN, u32::from(a.broken));
                for (name, value) in &a.vars {
                    let Some(n) = self.kinds[kind].vars.iter().position(|v| v == name) else { continue };
                    let value = match *value {
                        ScriptVarSave::Number(x) => Value::Number(x),
                        ScriptVarSave::Bool(b) => Value::Bool(b),
                        ScriptVarSave::Vector(v) => Value::Vector(v),
                        ScriptVarSave::Actor(i, g) => Value::Actor(ActorId::from_parts(i, g)),
                    };
                    let at = BLOCK_VALUES + n * SLOT;
                    encode(value, &mut block[at..at + SLOT]);
                }
            }
            self.rebuild_order(actors);
        }
    }
}

#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
impl Behaviours {
    /// What the inspector shows of a Rust actor: its behaviour's name and the vars set in it.
    /// False when a Rust behaviour is not attached to `actor`.
    pub(crate) fn inspect(&self, actor: ActorId, into: &mut crate::tuning::VarsView) -> bool {
        use crate::tuning::VarValue;
        let (Some(kind), Some(block)) = (self.kind_of(actor), self.block_for(actor.index(), actor.generation())) else {
            into.clear("");
            return false;
        };
        let kind = &self.kinds[kind];
        into.clear(&kind.name);
        for (n, name) in kind.vars.iter().enumerate() {
            let at = BLOCK_VALUES + n * SLOT;
            let value = match decode(&block[at..at + SLOT]) {
                Value::Unset => continue,
                Value::Number(x) => VarValue::Number(x),
                Value::Bool(b) => VarValue::Switch(b),
                Value::Vector(v) => VarValue::Vector(v),
                Value::Actor(id) => VarValue::Actor(id),
            };
            into.push(name, name.len() <= crate::tuning::MAX_NAME, value);
        }
        true
    }

    /// Sets var `name` of a Rust actor from the inspector. False when `actor` has none.
    pub(crate) fn set_var(&mut self, actor: ActorId, name: &str, value: crate::tuning::VarValue) -> bool {
        use crate::tuning::VarValue;
        let value = match value {
            VarValue::Number(x) => Value::Number(x),
            VarValue::Switch(b) => Value::Bool(b),
            VarValue::Vector(v) => Value::Vector(v),
            VarValue::Actor(id) => Value::Actor(id),
        };
        match self.write_var(actor, name, value) {
            None => false,
            Some(result) => {
                if let Err(e) = result {
                    self.report(e);
                }
                true
            }
        }
    }
}

/// What a Rust hook acts on: the actor that runs it, and the world it is in. The same things a
/// Lua `self` and the engine's functions give a script.
pub struct Me<'a, 'w> {
    world: &'a mut WorldCtx<'w>,
    rows: &'a dyn RowStore,
    id: ActorId,
    row: Row,
    row_written: bool,
    block: &'a mut [u8],
    names: &'static [&'static str],
    behaviour: &'a str,
    errors: &'a mut ErrorSink,
    pending: &'a mut Vec<Spawned>,
    gone: bool,
}

impl Me<'_, '_> {
    fn f32_of(&self, at: usize) -> f32 {
        f32::from_le_bytes(bytemuck::bytes_of(&self.row)[at..at + 4].try_into().unwrap())
    }

    fn put_f32(&mut self, at: usize, v: f32) {
        bytemuck::bytes_of_mut(&mut self.row)[at..at + 4].copy_from_slice(&v.to_le_bytes());
        self.row_written = true;
    }

    fn flag(&self, bit: u32) -> bool {
        self.row.flags() & bit != 0
    }

    fn put_flag(&mut self, bit: u32, on: bool) {
        let flags = if on { self.row.flags() | bit } else { self.row.flags() & !bit };
        bytemuck::bytes_of_mut(&mut self.row)[Row::OFF_FLAGS..Row::OFF_FLAGS + 4].copy_from_slice(&flags.to_le_bytes());
        self.row_written = true;
    }

    /// The actor this hook runs on.
    pub fn id(&self) -> ActorId {
        self.id
    }

    /// Where its feet are.
    pub fn pos(&self) -> Vec2 {
        Vec2::new(self.f32_of(Row::OFF_POS), self.f32_of(Row::OFF_POS + 4))
    }

    pub fn set_pos(&mut self, pos: Vec2) {
        self.put_f32(Row::OFF_POS, pos.x);
        self.put_f32(Row::OFF_POS + 4, pos.y);
    }

    pub fn vel(&self) -> Vec2 {
        Vec2::new(self.f32_of(Row::OFF_VEL), self.f32_of(Row::OFF_VEL + 4))
    }

    pub fn set_vel(&mut self, vel: Vec2) {
        self.put_f32(Row::OFF_VEL, vel.x);
        self.put_f32(Row::OFF_VEL + 4, vel.y);
    }

    pub fn gravity(&self) -> f32 {
        self.f32_of(Row::OFF_GRAVITY)
    }

    pub fn set_gravity(&mut self, gravity: f32) {
        self.put_f32(Row::OFF_GRAVITY, gravity);
    }

    pub fn health(&self) -> f32 {
        self.f32_of(Row::OFF_HEALTH)
    }

    pub fn set_health(&mut self, health: f32) {
        self.put_f32(Row::OFF_HEALTH, health);
    }

    pub fn flip(&self) -> bool {
        self.flag(Row::FLIP)
    }

    pub fn set_flip(&mut self, on: bool) {
        self.put_flag(Row::FLIP, on);
    }

    pub fn visible(&self) -> bool {
        self.flag(Row::VISIBLE)
    }

    pub fn set_visible(&mut self, on: bool) {
        self.put_flag(Row::VISIBLE, on);
    }

    pub fn collides(&self) -> bool {
        self.flag(Row::COLLIDES)
    }

    pub fn set_collides(&mut self, on: bool) {
        self.put_flag(Row::COLLIDES, on);
    }

    pub fn on_ground(&self) -> bool {
        self.flag(Row::ON_GROUND)
    }

    /// The game's tick count.
    pub fn tick(&self) -> u64 {
        self.world.sim.time.tick
    }

    /// The next number of the world's random stream, 0 up to 1: the one Lua's `math.random`
    /// and `rng.range` draw from, widened to a double as they are.
    pub fn random(&mut self) -> f64 {
        f64::from(self.world.sim.rng.f32())
    }

    /// A number from `lo` up to `hi` of the world's random stream, worked out as Lua's
    /// `rng.range` does.
    pub fn random_range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.random()
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        let actors = &self.world.sim.actors;
        actors.tag_bit(tag).is_some_and(|bit| actors.get(self.id).is_some_and(|a| a.tags & bit != 0))
    }

    /// Gives the actor a tag. Reported when 32 tags are in use.
    pub fn add_tag(&mut self, tag: &str) {
        let Some(bit) = self.world.sim.actors.try_tag(tag) else {
            self.errors.push(format!("{}: cannot add the tag '{tag}': at most 32 actor tags are supported", self.behaviour));
            return;
        };
        if let Some(a) = self.world.sim.actors.get_mut(self.id) {
            a.tags |= bit;
        }
    }

    /// Plays the animation tag `tag` of the actor's sheet. The one it plays already goes on.
    pub fn play(&mut self, tag: &str) {
        let world = &mut *self.world;
        if let Some(a) = world.sim.actors.get_mut(self.id)
            && let Some(sheet) = a.sheet
        {
            let next = world.assets.sheet(sheet).tag(tag);
            if (next.tag, next.from, next.to) != (a.anim.tag, a.anim.from, a.anim.to) {
                a.anim = next;
            }
        }
    }

    /// Removes the actor. Nothing it changed in this hook is kept.
    pub fn despawn(&mut self) {
        self.rows.despawn(&mut self.world.sim.actors, self.id);
        self.gone = true;
    }

    /// The living actor with `tag` nearest to `from`, within `radius`, as `world.nearest` finds
    /// it: by where the actors are now in this tick, whichever side moved them.
    pub fn nearest(&self, from: Vec2, tag: &str, radius: f32) -> Option<ActorId> {
        self.rows.nearest(&self.world.sim.actors, from, tag, radius)
    }

    /// Where actor `id` is now in this tick, if it is alive.
    pub fn pos_of(&self, id: ActorId) -> Option<Vec2> {
        if !self.world.sim.actors.alive(id) {
            return None;
        }
        let row = self.rows.read(&self.world.sim.actors, id.index());
        let [x, y] = row.pos();
        Some(Vec2::new(x, y))
    }

    /// Spawns an actor and attaches the behaviour `behaviour`, Rust's or Lua's, whose `spawn`
    /// hook runs when this hook returns. Its `update` first runs in the next tick. `None` when
    /// the actor pool is full.
    pub fn spawn(&mut self, behaviour: &str, actor: Actor) -> Option<ActorId> {
        let id = self.world.sim.actors.spawn(actor)?;
        self.rows.spawned(&self.world.sim.actors, id);
        self.pending.push(Spawned { id, behaviour: behaviour.to_string() });
        Some(id)
    }

    fn slot(&mut self, var: Var) -> Option<std::ops::Range<usize>> {
        let n = usize::from(var.0);
        if n >= self.names.len() {
            self.errors.push(format!("{}: var {n} is not named in VARS, which names {}", self.behaviour, self.names.len()));
            return None;
        }
        let at = BLOCK_VALUES + n * SLOT;
        Some(at..at + SLOT)
    }

    /// What `var` holds.
    pub fn var(&mut self, var: Var) -> Value {
        match self.slot(var) {
            Some(at) => decode(&self.block[at]),
            None => Value::Unset,
        }
    }

    /// What `var` holds as a number, 0 when it holds none.
    pub fn number(&mut self, var: Var) -> f64 {
        match self.var(var) {
            Value::Number(n) => n,
            _ => 0.0,
        }
    }

    pub fn set_var(&mut self, var: Var, value: impl Into<Value>) {
        if let Some(at) = self.slot(var) {
            encode(value.into(), &mut self.block[at]);
        }
    }
}

#[cfg(all(test, feature = "debug-overlay"))]
mod tests {
    use super::*;
    use crate::headless::HeadlessSim;
    use crate::tuning::{VarValue, VarsView};

    struct Counter;

    impl Behaviour for Counter {
        const VARS: &'static [&'static str] = &["phase", "n"];

        fn update(&self, me: &mut Me) {
            let n = me.number(Var::at(1));
            me.set_var(Var::at(1), n + 1.0);
        }
    }

    #[test]
    fn the_inspector_shows_and_sets_the_vars_of_a_rust_actor() {
        let mut sim = HeadlessSim::new(60, 1, 8);
        sim.define_behaviour("counter", Counter).unwrap();
        let id = sim.spawn_scripted("counter", Actor::at(glam::Vec2::ZERO)).unwrap();
        for _ in 0..3 {
            sim.step();
        }
        let mut view = VarsView::default();
        sim.scripts.inspect(id, &mut view);
        assert_eq!(view.behaviour(), "counter");
        assert_eq!(view.get("n"), Some(VarValue::Number(3.0)));
        assert_eq!(view.get("phase"), None, "never written, so not shown");
        sim.scripts.set_var(id, "n", VarValue::Number(41.0));
        sim.step();
        sim.scripts.inspect(id, &mut view);
        assert_eq!(view.get("n"), Some(VarValue::Number(42.0)));
        sim.scripts.set_var(id, "phase", VarValue::Vector([1.0, 2.0, 0.0]));
        sim.scripts.inspect(id, &mut view);
        assert_eq!(view.get("phase"), Some(VarValue::Vector([1.0, 2.0, 0.0])));
    }
}
