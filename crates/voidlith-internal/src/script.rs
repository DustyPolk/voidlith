//! Luau scripting for actors (SPEC.md section 14).
//!
//! A behaviour is a script that returns a table of optional hooks: `spawn(self)`,
//! `update(self)` once per tick, `run(self)` as a coroutine, and any others that
//! scripts call on each other with `actor:send("hook", ...)`.
//!
//! Speed comes from not crossing between Lua and Rust in the common path. Actor fields
//! live in a buffer that Lua reads and writes directly: rows are copied in before
//! scripts run and changed rows are copied out afterwards. Rust is only called for
//! rare operations (spawning, effects, queries).
//!
//! Of Lua's state, an engine snapshot holds each actor's `vars`, its behaviour and its
//! place in the run order (SPEC.md sections 14.2 and 15.2). Lua packs them into a second
//! buffer when a snapshot is taken and rebuilds its side from that buffer after a restore.

mod actors;
mod audio;
mod behaviours;
mod fx_time;
mod host;
mod input;
mod materials;
mod mirror;
#[cfg(feature = "save")]
pub mod save;
mod solids;
mod world;

#[cfg(feature = "save")]
pub use save::{ScriptActorSave, ScriptPropSave, ScriptSolidSave, ScriptVarSave, ScriptsSave};

use crate::actors::{ActorId, Actors, Broadcast, Hook, MAX_BROADCASTS, MAX_SENSED, Sensed, SensedEvent};
use crate::behaviour::{Behaviour, Behaviours, DirectRows, LuaSide};
#[cfg(feature = "rewind")]
use crate::behaviour::BehavioursSnapshot;
use crate::error_sink::{ErrorSink, Overflow};
use crate::hot_reload::{Stamp, stamp};
use crate::world::tilemap::Prop;
use crate::sim::StateHash;
use crate::solids::{Obstacle, SolidId};
use crate::world_ctx::WorldCtx;
use host::{HostCell, Names};
use mlua::{Function, Lua, ffi};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_int, c_void};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

struct Watched {
    name: String,
    path: PathBuf,
    stamp: Stamp,
}

/// The Lua part of an engine snapshot: every actor's `vars`, and with them which actors
/// have a behaviour and the order they run in. Empty while no script has stored anything.
#[cfg(feature = "rewind")]
#[derive(Default)]
pub(crate) struct ScriptsSnapshot {
    vars: Vec<u8>,
    rust: BehavioursSnapshot,
}

#[cfg(feature = "rewind")]
impl Clone for ScriptsSnapshot {
    fn clone(&self) -> Self {
        ScriptsSnapshot { vars: self.vars.clone(), rust: self.rust.clone() }
    }

    fn clone_from(&mut self, from: &Self) {
        self.vars.clone_from(&from.vars);
        self.rust.clone_from(&from.rust);
    }
}

pub struct Scripts {
    lua: Lua,
    host: HostCell,
    errors: Rc<RefCell<ErrorSink>>,
    define: Function,
    attach: Function,
    tick: Function,
    shared_tick: (Function, Function, Function),
    reserve: Function,
    detach: Function,
    count: Function,
    pack: Function,
    #[cfg_attr(not(any(feature = "save", feature = "rewind")), allow(dead_code))]
    restore: Function,
    #[cfg_attr(not(feature = "save"), allow(dead_code))]
    export_schema: Function,
    #[cfg_attr(not(feature = "save"), allow(dead_code))]
    import_var_layouts: Function,
    broadcast: Function,
    /// Runs a sensed event's hook on its actor.
    sensed: Function,
    attach_solid: Function,
    crush: Function,
    solids_tick: Function,
    #[cfg_attr(not(any(feature = "save", feature = "rewind")), allow(dead_code))]
    export_solids: Function,
    #[cfg_attr(not(any(feature = "save", feature = "rewind")), allow(dead_code))]
    restore_solids: Function,
    /// Whether some behaviour defines `crush` or `crushed`, so that a Crush report is worth a call.
    crush_hooks: Cell<bool>,
    /// Whether a behaviour was ever attached to a Moving Solid, by Rust or by `solids.add`.
    solid_scripts: Rc<Cell<bool>>,
    /// The broadcasts being delivered in this tick, taken from the actor pool.
    delivering: Vec<Broadcast>,
    /// The sensed events being delivered in this tick, taken from the actor pool.
    feeling: Vec<SensedEvent>,
    /// Names of all defined behaviours (in definition order), for O(1) validation on load.
    defined_behaviours: RefCell<Vec<String>>,
    rust_behaviours: RefCell<Vec<String>>,
    /// The Rust behaviours and their actors.
    pub(crate) rust: Rc<RefCell<Behaviours>>,
    ticking: bool,
    /// Every hook name that some behaviour defines, gathered as behaviours are defined.
    defined_hooks: RefCell<Vec<String>>,
    /// Per hook handle: 0 not yet looked up, 1 no behaviour defines it, 2 one does.
    listened: RefCell<Vec<u8>>,
    /// Each hook's name as a Lua string, made once.
    hook_strings: RefCell<Vec<Option<mlua::LuaString>>>,
    /// The two calls of the tuning panel's inspector (`api.inspect`, `api.set_var`).
    #[cfg(feature = "debug-overlay")]
    inspector: (Function, Function),
    files: Vec<Watched>,
    /// Shared Rust-to-Luau binary buffers and row sync state.
    mirror: mirror::Mirror,
    /// How many steps scripts may take in one call from Rust into Lua before being stopped. A
    /// step is a loop iteration, a function call or a return, and work those do not show (an
    /// engine function's, memory taken, a long table sorted) takes more steps the more of it
    /// there is (SPEC 14.7). A failed hook starts a fresh budget for the hooks after it. A call
    /// that uses a second of the thread's CPU time is stopped whatever its steps, unless the
    /// budget is `u64::MAX`, which is no limit.
    pub budget: u64,
    /// Where the last tick's time went.
    pub timing: ScriptTiming,
}

/// Milliseconds spent by the last script tick.
#[derive(Copy, Clone, Debug, Default)]
pub struct ScriptTiming {
    /// Copying actor fields into the shared buffer and changed fields back out.
    pub sync_ms: f32,
    /// Running Lua.
    pub lua_ms: f32,
}

thread_local! {
    static STEPS: Cell<u64> = const { Cell::new(0) };
    static DEADLINE: Cell<Option<u64>> = const { Cell::new(None) };
    /// The budget the deadline was last armed with, for re-arming after a failed hook.
    static BUDGET: Cell<u64> = const { Cell::new(0) };
    static CLOCK: Cell<Clock> = const { Cell::new(Clock::Unread) };
    static NEXT_LOOK: Cell<u64> = const { Cell::new(u64::MAX) };
}

const CPU_LIMIT: Duration = Duration::from_secs(1);
const LOOK_EVERY: u64 = 256;

#[derive(Clone, Copy)]
enum Clock {
    Unread,
    Read { at: Instant, cpu: Duration },
}

#[cfg(unix)]
fn cpu_time() -> Option<Duration> {
    // SAFETY: `timespec` is plain data, and `clock_gettime` writes only into it.
    unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        (libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) == 0).then(|| Duration::new(t.tv_sec as u64, t.tv_nsec as u32))
    }
}

/// Off Unix no CPU clock is read: the time on the clock, which counts time the OS takes from
/// the thread too.
#[cfg(not(unix))]
fn cpu_time() -> Option<Duration> {
    thread_local! {
        static FIRST: Instant = Instant::now();
    }
    Some(FIRST.with(Instant::elapsed))
}

/// The CPU clock costs a system call, so a call reads it at its first look and then only once
/// `CPU_LIMIT` has passed on the clock, which never runs slower.
fn past_cpu_limit() -> bool {
    let now = Instant::now();
    match CLOCK.with(Cell::get) {
        Clock::Unread => {
            if let Some(cpu) = cpu_time() {
                CLOCK.with(|c| c.set(Clock::Read { at: now, cpu }));
            }
            false
        }
        Clock::Read { at, cpu } => now.duration_since(at) >= CPU_LIMIT && cpu_time().is_some_and(|t| t.saturating_sub(cpu) >= CPU_LIMIT),
    }
}

fn schedule_look(step: u64) {
    let look = DEADLINE.with(Cell::get).map_or(u64::MAX, |deadline| deadline.saturating_add(1).min(step + LOOK_EVERY));
    NEXT_LOOK.with(|l| l.set(look));
}

const PRELUDE: &str = "@prelude";

fn behaviour_chunk(name: &str) -> String {
    format!("={name}")
}

/// Work done for a script that Luau's interrupt does not see, each in its own unit.
pub(super) enum Work {
    Probes(u64),
    Scanned(u64),
    Copied(u64),
    Results(u64),
    DiscPixels(u64),
    BoxPixels(u64),
    Actors(u64),
    Lights(u64),
    Particles(u64),
    InputTicks(u64),
    PathCells(u64),
    Bytes(u64),
    Searched(u64),
    Moved(u64),
    MovedOneByOne(u64),
    Sorted(u64),
}

/// Counts the steps `work` is worth: one for as much of it as takes as long as a step of an
/// ordinary script, 50 to 90 ns on the reference desktop (SPEC 14.7).
pub(super) fn charge(work: Work) {
    let steps = match work {
        Work::DiscPixels(n) | Work::Actors(n) | Work::Lights(n) | Work::Particles(n) | Work::InputTicks(n) | Work::Searched(n) | Work::Probes(n) => n / 8,
        Work::MovedOneByOne(n) => n / 2,
        Work::Results(n) => n / 16,
        Work::Scanned(n) => n / 64,
        Work::Copied(n) => n / 1024,
        Work::BoxPixels(n) => n / 32,
        Work::PathCells(n) | Work::Sorted(n) => n,
        Work::Bytes(n) => n / 128,
        Work::Moved(n) => n / 64,
    };
    STEPS.with(|s| s.set(s.get() + steps));
}

pub(super) fn probing<R>(f: impl FnOnce() -> R) -> R {
    let before = crate::world::probes();
    let result = f();
    charge(Work::Probes(crate::world::probes() - before));
    result
}

const BIG_PIECE: usize = 1024;

unsafe extern "C-unwind" fn allocated(_: *mut ffi::lua_State, _: *mut c_void, old: usize, new: usize, _: u8, _: c_int, _: c_int) {
    if new >= BIG_PIECE && new > old {
        charge(Work::Bytes(new as u64));
    }
}

#[derive(PartialEq)]
enum Frame {
    Prelude,
    Script,
    Native,
}

/// Whose function runs at `level` of the Lua stack, 0 for the running one. `None` past the
/// bottom of the stack.
///
/// # Safety
/// `state` is a live Lua state.
unsafe fn frame(state: *mut ffi::lua_State, level: c_int) -> Option<Frame> {
    // SAFETY: `lua_getinfo` fills what "s" asks for and reads nothing else of `ar`; the two
    // strings it sets are static or owned by the function's prototype, alive while it runs.
    unsafe {
        let mut ar: ffi::lua_Debug = std::mem::zeroed();
        if ffi::lua_getinfo(state, level, c"s".as_ptr(), &mut ar) == 0 {
            return None;
        }
        Some(if CStr::from_ptr(ar.what) == c"C" {
            Frame::Native
        } else if CStr::from_ptr(ar.source).to_bytes() == PRELUDE.as_bytes() {
            Frame::Prelude
        } else {
            Frame::Script
        })
    }
}

unsafe extern "C-unwind" fn interrupt(state: *mut ffi::lua_State, gc: c_int) {
    if gc >= 0 {
        return;
    }
    let step = STEPS.with(|s| {
        let step = s.get() + 1;
        s.set(step);
        step
    });
    if step >= NEXT_LOOK.with(Cell::get) {
        // SAFETY: Luau calls the interrupt with the state that is running.
        unsafe { look(state, step) }
    }
}

/// # Safety
/// `state` is the running Lua state.
#[cold]
unsafe fn look(state: *mut ffi::lua_State, step: u64) {
    let Some(mut deadline) = DEADLINE.with(Cell::get) else { return schedule_look(step) };
    if step <= deadline {
        if deadline == u64::MAX || !past_cpu_limit() {
            return schedule_look(step);
        }
        deadline = step - 1;
        DEADLINE.with(|d| d.set(Some(deadline)));
        schedule_look(step);
    }
    // SAFETY: `state` is running.
    if unsafe { frame(state, 0) } == Some(Frame::Prelude) {
        // The prelude runs on for one more budget to report a stopped hook and re-arm. Once
        // stopped, the prelude that catches the stop gets a budget of its own for the same.
        if step <= deadline.saturating_add(BUDGET.with(Cell::get)) {
            return;
        }
        DEADLINE.with(|d| d.set(Some(step)));
    }
    // SAFETY: raising a Lua error from the interrupt is the documented way to stop a script.
    // Nothing with a destructor is alive in this frame.
    unsafe {
        ffi::lua_pushstring(state, c"script ran too long (possible infinite loop)".as_ptr());
        ffi::lua_error(state);
    }
}

/// Calls the function of Luau's library that a counting function stands in for, with the
/// arguments it was given.
///
/// # Safety
/// `state` runs a C closure whose first upvalue is that function.
unsafe fn library(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let args = ffi::lua_gettop(state);
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(1));
        ffi::lua_insert(state, 1);
        ffi::lua_call(state, args, ffi::LUA_MULTRET);
        ffi::lua_gettop(state)
    }
}

/// Counts the elements after the position in argument 2, which an insert or a remove there
/// moves by one. With no position, both work at the end of the table.
///
/// # Safety
/// `state` is a live Lua state.
unsafe fn shifts(state: *mut ffi::lua_State, has_position: bool) {
    let length = unsafe { length(state) };
    if has_position {
        let after = length as i64 - unsafe { ffi::lua_tointeger(state, 2) } as i64;
        charge(Work::Moved(after.max(0) as u64));
    }
}

/// The length of the table in argument 1. Not a table: the error the library function would
/// raise, raised here, where it still names the script's line.
///
/// # Safety
/// `state` is a live Lua state.
unsafe fn length(state: *mut ffi::lua_State) -> u64 {
    unsafe {
        ffi::luaL_checktype(state, 1, ffi::LUA_TTABLE);
        ffi::lua_objlen(state, 1) as u64
    }
}

// SAFETY, for each function below: Luau calls a C function with the state that is running,
// and `count_library_work` makes each a closure over the function it stands in for.

unsafe extern "C-unwind" fn searches(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = length(state);
        let from = if ffi::lua_gettop(state) >= 3 { ffi::lua_tointeger(state, 3).max(1) as u64 } else { 1 };
        let results = library(state);
        let found = ffi::lua_tointeger(state, 1) as u64;
        charge(Work::Searched((if found > 0 { found } else { length } + 1).saturating_sub(from)));
        results
    }
}

unsafe extern "C-unwind" fn moves(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let source = length(state) as i64;
        let (first, last, to) = (ffi::lua_tointeger(state, 2) as i64, ffi::lua_tointeger(state, 3) as i64, ffi::lua_tointeger(state, 4) as i64);
        let destination = if ffi::lua_type(state, 5) == ffi::LUA_TTABLE { ffi::lua_objlen(state, 5) as i64 } else { source };
        let elements = span(first, last);
        charge(if first >= 1 && last <= source && (1..=destination + 1).contains(&to) { Work::Moved(elements) } else { Work::MovedOneByOne(elements) });
        library(state)
    }
}

unsafe extern "C-unwind" fn sorts(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        charge(Work::Sorted(length(state)));
        library(state)
    }
}

unsafe extern "C-unwind" fn inserts(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        shifts(state, ffi::lua_gettop(state) == 3);
        library(state)
    }
}

unsafe extern "C-unwind" fn removes(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        shifts(state, ffi::lua_gettop(state) >= 2);
        library(state)
    }
}

/// The most values a C function can return in Luau (its `LUAI_MAXCSTACK`): asked for more,
/// `table.unpack` and `string.byte` raise an error instead.
const MOST_RESULTS: u64 = 8_000;

/// # Safety
/// `state` is a live Lua state.
unsafe fn int_or(state: *mut ffi::lua_State, at: c_int, default: i64) -> i64 {
    unsafe { if ffi::lua_isnumber(state, at) != 0 { ffi::lua_tointeger(state, at) as i64 } else { default } }
}

/// A position in a string as Luau reads one: from the end when negative.
fn position(at: i64, length: i64) -> i64 {
    if at < 0 { length + at + 1 } else { at }
}

fn span(first: i64, last: i64) -> u64 {
    (last - first + 1).max(0) as u64
}

/// `table.clear` keeps a table's room, and it and `table.maxn` go through all of it.
///
/// # Safety
/// `state` runs a counting closure.
unsafe fn room(state: *mut ffi::lua_State) -> u64 {
    unsafe {
        let length = length(state);
        ffi::lua_pushvalue(state, 1);
        ffi::lua_rawget(state, ffi::lua_upvalueindex(2));
        let held = ffi::lua_tointeger(state, -1).max(0) as u64;
        ffi::lua_pop(state, 1);
        if length > held {
            ffi::lua_pushvalue(state, 1);
            ffi::lua_pushinteger(state, length as ffi::lua_Integer);
            ffi::lua_rawset(state, ffi::lua_upvalueindex(2));
        }
        length.max(held)
    }
}

unsafe extern "C-unwind" fn clears(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        charge(Work::Moved(room(state)));
        library(state)
    }
}

unsafe extern "C-unwind" fn unpacks(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = length(state) as i64;
        let values = span(int_or(state, 2, 1), int_or(state, 3, length));
        charge(Work::Results(values.min(MOST_RESULTS)));
        library(state)
    }
}

unsafe extern "C-unwind" fn bytes(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = ffi::lua_objlen(state, 1) as i64;
        let first = position(int_or(state, 2, 1), length).max(1);
        let last = position(int_or(state, 3, first), length).min(length);
        charge(Work::Results(span(first, last).min(MOST_RESULTS)));
        library(state)
    }
}

/// `string.find` with a plain pattern, or one with no special character, searches with
/// `memchr` and `memcmp`: the bytes it went through. Matching a pattern calls the interrupt.
unsafe extern "C-unwind" fn finds(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = ffi::lua_objlen(state, 1) as i64;
        let from = position(int_or(state, 3, 1), length).max(1);
        let mut size = 0;
        let pattern = ffi::lua_tolstring(state, 2, &mut size);
        let plain = ffi::lua_toboolean(state, 4) != 0 || (!pattern.is_null() && !std::slice::from_raw_parts(pattern.cast::<u8>(), size).iter().any(|c| b"^$*+?.([%-".contains(c)));
        let results = library(state);
        if plain {
            let to = if ffi::lua_type(state, 1) == ffi::LUA_TNUMBER { ffi::lua_tointeger(state, 1) as i64 } else { length };
            charge(Work::Copied(span(from, to)));
        }
        results
    }
}

unsafe extern "C-unwind" fn utf8_lengths(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = ffi::lua_objlen(state, 1) as i64;
        charge(Work::Scanned(span(position(int_or(state, 2, 1), length), position(int_or(state, 3, -1), length))));
        library(state)
    }
}

unsafe extern "C-unwind" fn utf8_offsets(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = ffi::lua_objlen(state, 1) as u64;
        charge(Work::Scanned(length.min(int_or(state, 2, 0).unsigned_abs().saturating_mul(4))));
        library(state)
    }
}

unsafe extern "C-unwind" fn fills(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let length = ffi::lua_objlen(state, 1) as i64;
        charge(Work::Copied(int_or(state, 4, length - int_or(state, 2, 0)).max(0) as u64));
        library(state)
    }
}

unsafe extern "C-unwind" fn copies(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let source = ffi::lua_objlen(state, 3) as i64;
        charge(Work::Copied(int_or(state, 5, source - int_or(state, 4, 0)).max(0) as u64));
        library(state)
    }
}

unsafe extern "C-unwind" fn writes_strings(state: *mut ffi::lua_State) -> c_int {
    unsafe {
        let string = ffi::lua_objlen(state, 3) as i64;
        charge(Work::Copied(int_or(state, 4, string).max(0) as u64));
        library(state)
    }
}

/// The compiler must not call `table.unpack` directly (`compiler`).
fn count_library_work(lua: &Lua) -> mlua::Result<()> {
    let held = lua.create_table()?;
    held.set_metatable(Some(lua.create_table_from([("__mode", "k")])?))?;
    let counting: [(&str, &CStr, ffi::lua_CFunction); 15] = [
        ("table", c"sort", sorts),
        ("table", c"find", searches),
        ("table", c"move", moves),
        ("table", c"insert", inserts),
        ("table", c"remove", removes),
        ("table", c"clear", clears),
        ("table", c"maxn", clears),
        ("table", c"unpack", unpacks),
        ("string", c"byte", bytes),
        ("string", c"find", finds),
        ("utf8", c"len", utf8_lengths),
        ("utf8", c"offset", utf8_offsets),
        ("buffer", c"fill", fills),
        ("buffer", c"copy", copies),
        ("buffer", c"writestring", writes_strings),
    ];
    let globals = lua.globals();
    for (library, name, counts) in counting {
        let table: mlua::Table = globals.get(library)?;
        let key = name.to_str().expect("a library name is ASCII");
        // SAFETY: leaves one value, a closure over the function and the record passed in.
        let counted: Function = unsafe { lua.exec_raw((table.get::<Function>(key)?, &held), |state| ffi::lua_pushcclosurek(state, counts, name.as_ptr(), 2, None)) }?;
        table.set(key, counted.clone())?;
        if library == "table" && key == "unpack" {
            globals.set("unpack", counted)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Armed {
    deadline: Option<u64>,
    budget: u64,
    clock: Clock,
}

fn restore(armed: Armed) {
    DEADLINE.with(|d| d.set(armed.deadline));
    BUDGET.with(|b| b.set(armed.budget));
    CLOCK.with(|c| c.set(armed.clock));
    schedule_look(STEPS.with(Cell::get));
}

fn arm(budget: u64) {
    let deadline = STEPS.with(Cell::get).saturating_add(budget);
    restore(Armed { deadline: Some(deadline), budget, clock: Clock::Unread });
}

fn arm_scoped(budget: u64) -> Armed {
    let previous = Armed { deadline: DEADLINE.with(Cell::get), budget: BUDGET.with(Cell::get), clock: CLOCK.with(Cell::get) };
    arm(budget);
    previous
}

unsafe extern "C-unwind" fn rearm(state: *mut ffi::lua_State) -> c_int {
    // SAFETY: Luau calls a C function with the state that is running.
    let (in_a_coroutine, in_a_script) = unsafe { (ffi::lua_mainthread(state) != state, (1..).map_while(|level| frame(state, level)).any(|f| f == Frame::Script)) };
    if !in_a_coroutine && !in_a_script {
        arm(BUDGET.with(Cell::get));
    }
    0
}

#[derive(Clone, Copy)]
struct PausedDeadline {
    remaining: Option<u64>,
    clock: Option<Duration>,
}

/// Stops the deadline's step and CPU clocks while Rust behaviour hooks run.
fn pause_deadline() -> PausedDeadline {
    let step = STEPS.with(Cell::get);
    let remaining = DEADLINE.with(|d| d.take()).map(|d| d.saturating_sub(step));
    let clock = match CLOCK.with(|c| c.replace(Clock::Unread)) {
        Clock::Unread => None,
        Clock::Read { cpu, .. } => cpu_time().map(|t| t.saturating_sub(cpu)),
    };
    schedule_look(step);
    PausedDeadline { remaining, clock }
}

fn resume_deadline(paused: PausedDeadline) {
    let step = STEPS.with(Cell::get);
    if let Some(left) = paused.remaining {
        DEADLINE.with(|d| d.set(Some(step.saturating_add(left))));
    }
    if let Some(used) = paused.clock
        && let Some(now_cpu) = cpu_time()
    {
        let now = Instant::now();
        CLOCK.with(|c| c.set(Clock::Read { at: now.checked_sub(used).unwrap_or(now), cpu: now_cpu.saturating_sub(used) }));
    }
    schedule_look(step);
}

/// Restores the active host pointer and execution deadline when a call into Lua returns or
/// unwinds on panic.
struct EnterGuard<'a> {
    host: Option<(&'a HostCell, *mut WorldCtx<'static>)>,
    previous: Armed,
}

impl<'a> EnterGuard<'a> {
    fn new(host_cell: &'a HostCell, host: *mut WorldCtx<'static>, budget: u64) -> Self {
        let previous_host = host_cell.replace(host);
        Self { host: Some((host_cell, previous_host)), previous: arm_scoped(budget) }
    }

    fn deadline_only(budget: u64) -> Self {
        Self { host: None, previous: arm_scoped(budget) }
    }
}

impl Drop for EnterGuard<'_> {
    fn drop(&mut self) {
        restore(self.previous);
        if let Some((cell, previous)) = self.host {
            cell.set(previous);
        }
    }
}

/// The compiler every script goes through. `weather` is a mutable global: in a sandbox Luau
/// otherwise resolves a path like `weather.rain` once, when the script loads, and keeps that
/// value (its import optimization), and the weather changes every tick.
fn compiler() -> mlua::chunk::Compiler {
    mlua::chunk::Compiler::new().add_mutable_global("weather").set_disabled_builtins(["table.unpack", "unpack"])
}

fn print_error(msg: &str) {
    #[cfg(target_arch = "wasm32")]
    web_sys::console::error_1(&format!("voidlith script error: {msg}").into());
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("voidlith script error: {msg}");
}

impl Scripts {
    /// `capacity` is the most actors that can exist at once (the actor pool's size).
    pub fn new(capacity: usize) -> Result<Scripts, String> {
        #[cfg(target_arch = "wasm32")]
        crate::wasm_libc::start();
        let lua = Lua::new();
        lua.set_compiler(compiler());
        lua.set_app_data(Names(Vec::new()));
        let host: HostCell = Rc::new(Cell::new(std::ptr::null_mut()));
        let errors = Rc::new(RefCell::new(ErrorSink::new(64, Overflow::DropNew)));
        let solid_scripts = Rc::new(Cell::new(false));
        let rust = Rc::new(RefCell::new(Behaviours::new(capacity)));

        // SAFETY: installs plain function pointers in the VM's callback table.
        unsafe {
            lua.exec_raw::<()>((), |state| {
                (*ffi::lua_callbacks(state)).interrupt = Some(interrupt);
                (*ffi::lua_callbacks(state)).onallocate = Some(allocated);
            })
            .map_err(|e| e.to_string())?;
        }

        let mirror = mirror::Mirror::new(&lua, capacity).map_err(|e| e.to_string())?;
        let api = Self::build_api(&lua, &host, &errors, &mirror, &solid_scripts, &rust).map_err(|e| e.to_string())?;
        let layout = mirror::Mirror::layout_table(&lua).map_err(|e| e.to_string())?;
        let (row_buf, vars_buf, weather_buf, inspect_buf) = mirror.prelude_buffers();
        let prelude: mlua::Table = lua
            .load(include_str!("script_prelude.luau"))
            .set_name(PRELUDE)
            .call((api, row_buf, vars_buf, weather_buf, inspect_buf, layout))
            .map_err(|e| format!("script prelude failed: {e}"))?;
        let get = |name: &str| prelude.get::<Function>(name).map_err(|e| e.to_string());
        let (define, attach, tick, count) = (get("define")?, get("attach")?, get("tick")?, get("count")?);
        lua.set_named_registry_value(behaviours::ATTACH, &attach).map_err(|e| e.to_string())?;
        let shared_tick = (get("begin_tick")?, get("run_until")?, get("end_tick")?);
        let (reserve, detach) = (get("reserve")?, get("detach")?);
        let (pack, restore, broadcast, sensed) = (get("pack")?, get("restore")?, get("broadcast")?, get("sensed")?);
        let (attach_solid, crush, solids_tick) = (get("attach_solid")?, get("crush")?, get("solids_tick")?);
        let (export_schema, import_var_layouts) = (get("export_schema")?, get("import_var_layouts")?);
        let (export_solids, restore_solids) = (get("export_solids")?, get("restore_solids")?);
        #[cfg(feature = "debug-overlay")]
        let inspector = (get("inspect")?, get("set_var")?);
        count_library_work(&lua).map_err(|e| e.to_string())?;
        lua.sandbox(true).map_err(|e| e.to_string())?;
        Ok(Scripts {
            lua,
            host,
            errors,
            define,
            attach,
            tick,
            shared_tick,
            reserve,
            detach,
            count,
            pack,
            restore,
            export_schema,
            import_var_layouts,
            broadcast,
            sensed,
            attach_solid,
            crush,
            solids_tick,
            export_solids,
            restore_solids,
            crush_hooks: Cell::new(false),
            solid_scripts,
            delivering: Vec::with_capacity(MAX_BROADCASTS),
            feeling: Vec::with_capacity(MAX_SENSED),
            defined_behaviours: RefCell::new(Vec::new()),
            rust_behaviours: RefCell::new(Vec::new()),
            rust,
            ticking: false,
            defined_hooks: RefCell::new(Vec::new()),
            listened: RefCell::new(Vec::new()),
            hook_strings: RefCell::new(Vec::new()),
            #[cfg(feature = "debug-overlay")]
            inspector,
            files: Vec::new(),
            mirror,
            budget: 1_000_000,
            timing: ScriptTiming::default(),
        })
    }

    /// The `host` table the prelude wraps: every engine function, registered by domain.
    fn build_api(lua: &Lua, host: &HostCell, errors: &Rc<RefCell<ErrorSink>>, mirror: &mirror::Mirror, solid_scripts: &Rc<Cell<bool>>, rust: &Rc<RefCell<Behaviours>>) -> mlua::Result<mlua::Table> {
        let rows = &mirror.row_mirror();
        let r = host::Registrar::new(lua, host)?;
        host::register(&r, errors)?;
        actors::register(&r, rows)?;
        world::register(&r)?;
        solids::register(&r, solid_scripts)?;
        input::register(&r)?;
        fx_time::register(&r)?;
        materials::register(&r)?;
        audio::register(&r)?;
        behaviours::register(&r, rust, rows, &mirror.vars_buffer(), errors)?;
        Ok(r.finish())
    }

    fn enter<R>(&self, world: &mut WorldCtx, f: impl FnOnce() -> R) -> R {
        self.enter_raw((world as *mut WorldCtx).cast(), f)
    }

    fn enter_raw<R>(&self, host: *mut WorldCtx<'static>, f: impl FnOnce() -> R) -> R {
        let _guard = EnterGuard::new(&self.host, host, self.budget);
        f()
    }

    fn define_chunk(&self, name: &str, chunk: mlua::chunk::Chunk) -> Result<(), String> {
        if self.rust_behaviours.borrow().iter().any(|b| b == name) {
            let why = format!("{name}: a behaviour of that name is defined in Rust, and a name has one definition");
            self.report(why.clone());
            return Err(why);
        }
        let hooks = {
            let _guard = EnterGuard::deadline_only(self.budget);
            chunk.eval::<mlua::Table>()
        };
        let hooks = hooks.map_err(|e| format!("{name}: {e}"))?;
        {
            let mut defined = self.defined_hooks.borrow_mut();
            for key in hooks.pairs::<mlua::LuaString, mlua::Value>().filter_map(|pair| pair.ok().map(|(k, _)| k)) {
                let key = key.to_string_lossy();
                if !defined.contains(&key) {
                    defined.push(key);
                }
            }
            self.listened.borrow_mut().fill(0);
            self.crush_hooks.set(defined.iter().any(|k| k == "crush" || k == "crushed"));
        }
        self.define.call::<()>((name, hooks)).map_err(|e| format!("{name}: {e}"))?;
        let mut behaviours = self.defined_behaviours.borrow_mut();
        if !behaviours.iter().any(|b| b == name) {
            behaviours.push(name.to_string());
        }
        Ok(())
    }

    /// Whether a Lua behaviour named `name` has been loaded into this script host.
    pub fn has_behaviour(&self, name: &str) -> bool {
        self.defined_behaviours.borrow().iter().any(|b| b == name)
    }

    /// Defines a behaviour from source text, for scripts embedded with `include_str!`.
    pub fn load_source(&mut self, name: &str, source: &str) -> Result<(), String> {
        self.define_chunk(name, self.lua.load(source).set_name(behaviour_chunk(name)))
    }

    /// Defines a behaviour from bytecode made by `Scripts::compile`, for shipping without source.
    /// Bytecode from another compiler may read the `weather` table's numbers as they were
    /// when it loaded (see `compiler`).
    pub fn load_bytecode(&mut self, name: &str, bytecode: &[u8]) -> Result<(), String> {
        self.define_chunk(name, self.lua.load(bytecode).set_name(behaviour_chunk(name)).set_mode(mlua::chunk::ChunkMode::Binary))
    }

    /// Defines a behaviour from a file. With `HotReload::enabled` on, saving the file updates the running game.
    pub fn load_file(&mut self, name: &str, path: impl Into<PathBuf>) -> Result<(), String> {
        let path = path.into();
        let source = voidlith_sim::files::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let seen = stamp(&path);
        self.load_source(name, &source)?;
        self.files.retain(|f| f.name != name);
        self.files.push(Watched { name: name.to_string(), path, stamp: seen });
        Ok(())
    }

    /// Compiles source to Luau bytecode, e.g. from a build script.
    pub fn compile(source: &str) -> Result<Vec<u8>, String> {
        #[cfg(target_arch = "wasm32")]
        crate::wasm_libc::start();
        compiler().compile(source).map_err(|e| e.to_string())
    }

    /// Gives an actor a behaviour and runs its `spawn` hook.
    pub fn attach(&mut self, world: &mut WorldCtx, actor: ActorId, behaviour: &str) {
        self.attach_at(world, actor, behaviour, None);
    }

    /// `attach`, for an actor that keeps the place `place` in the run order, as one does that
    /// had a Rust behaviour.
    pub(crate) fn attach_at(&mut self, world: &mut WorldCtx, actor: ActorId, behaviour: &str, place: Option<u32>) {
        let epoch = self.mirror.next_epoch();
        // The hook may read or write any actor, and Rust may have moved them since the last tick.
        self.mirror.push_rows(&world.sim.actors);
        self.mirror.write_weather(&world.sim.weather, world.tuning);
        let result = self.enter(world, || self.attach.call::<()>((actor.to_number(), behaviour, epoch, place)));
        if let Err(e) = result {
            self.report(format!("attach {behaviour}: {e}"));
        }
        self.mirror.pull_rows(&mut world.sim.actors);
    }

    fn attach_in_tick(&mut self, world: &mut WorldCtx, actor: ActorId, behaviour: &str) {
        let epoch = self.mirror.epoch();
        let result = self.enter(world, || self.attach.call::<()>((actor.to_number(), behaviour, epoch, None::<u32>)));
        if let Err(e) = result {
            self.report(format!("attach {behaviour}: {e}"));
        }
    }

    /// Gives a Moving Solid a behaviour and runs its `spawn` hook. `props` are what the
    /// script reads as `self.props`.
    pub fn attach_solid(&mut self, world: &mut WorldCtx, solid: SolidId, behaviour: &str, props: &[(String, Prop)]) {
        let props = match solids::props_table(&self.lua, props) {
            Ok(table) => table,
            Err(e) => return self.report(format!("attach {behaviour}: {e}")),
        };
        let epoch = self.mirror.next_epoch();
        self.mirror.push_rows(&world.sim.actors);
        self.mirror.write_weather(&world.sim.weather, world.tuning);
        let result = self.enter(world, || self.attach_solid.call::<()>((solid.to_number(), behaviour, props, epoch)));
        if let Err(e) = result {
            self.report(format!("attach {behaviour}: {e}"));
        }
        self.mirror.pull_rows(&mut world.sim.actors);
    }

    /// Runs every scripted actor for one tick.
    pub fn tick(&mut self, world: &mut WorldCtx) {
        self.tick_with(world, false);
    }

    /// Runs every actor for one tick, Lua's and Rust's in one run order. Without a Rust actor
    /// it is `tick`.
    pub(crate) fn tick_actors(&mut self, world: &mut WorldCtx) {
        let shared = self.rust.borrow().has_actors();
        self.tick_with(world, shared);
    }

    /// Defines a behaviour written in Rust (see `Ctx::define_behaviour`). A name that a
    /// script defines is refused.
    pub(crate) fn define_behaviour<B: Behaviour>(&mut self, name: &str, value: B) -> Result<(), String> {
        self.rust.clone().borrow_mut().define(name, value, |name| self.reserve_number(name))
    }

    /// The number of the Rust behaviour `name` among all behaviours, in the order they are
    /// defined. A name that a script defines is refused.
    fn reserve_number(&self, name: &str) -> Result<Option<u32>, String> {
        if self.has_behaviour(name) {
            return Err(format!("{name}: a behaviour of that name is defined in Lua, and a name has one definition"));
        }
        let number = self.reserve.call::<u32>(name).map_err(|e| format!("{name}: {e}"))?;
        self.rust_behaviours.borrow_mut().push(name.to_string());
        Ok(Some(number))
    }

    /// Gives `actor` the behaviour `name`, Rust's if it has one of that name, else Lua's, and
    /// runs its `spawn` hook. The actor keeps its place in the run order if it had a behaviour.
    /// A name nobody defines is reported, and the actor keeps the behaviour it has.
    pub(crate) fn attach_named(&mut self, world: &mut WorldCtx, actor: ActorId, name: &str) {
        let rust = self.rust.clone();
        if rust.borrow_mut().attach(world, &DirectRows, actor, name, self, None) {
            behaviours::attach_spawned(&rust, world, &DirectRows, self);
            return;
        }
        let place = if self.has_behaviour(name) { rust.borrow_mut().release(actor) } else { None };
        self.attach_at(world, actor, name, place);
    }

    fn tick_with(&mut self, world: &mut WorldCtx, shared: bool) {
        let tick = world.sim.time.tick;
        let t0 = Instant::now();
        // Rust is the source of truth between ticks: refresh every row.
        self.mirror.push_rows(&world.sim.actors);
        self.mirror.write_weather(&world.sim.weather, world.tuning);

        let epoch = self.mirror.next_epoch();
        let t1 = Instant::now();
        self.deliver_broadcasts(world);
        self.deliver_sensed(world);
        self.deliver_crushes(world);
        let result = if shared { self.run_shared(world, tick, epoch) } else { self.enter(world, || self.tick.call::<()>((tick as f64, epoch))) };
        // After the actors, before the engine moves the solids, so a velocity set now moves the solid this tick.
        let result = result.and_then(|()| {
            if self.solid_scripts.get() && !world.sim.world.solids.is_empty() {
                self.enter(world, || self.solids_tick.call::<()>((tick as f64, epoch)))
            } else {
                Ok(())
            }
        });
        // An echo's hook that was stopped part way leaves its track in place of the live input.
        world.input.read_live();
        if let Err(e) = result {
            self.report(format!("tick: {e}"));
        }
        let t2 = Instant::now();
        self.mirror.pull_rows(&mut world.sim.actors);
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        self.timing = ScriptTiming { sync_ms: ms(t1 - t0) + ms(t2.elapsed()), lua_ms: ms(t2 - t1) };
    }

    /// The actors of one tick when some run Rust behaviours: each run of Lua actors goes to
    /// Lua in one call, and each Rust actor runs between them, in the order of their places.
    /// Actors attached during the tick wait for the next. The Lua actors share one deadline,
    /// whose clock stops while Rust actors run.
    fn run_shared(&mut self, world: &mut WorldCtx, tick: u64, epoch: u32) -> mlua::Result<()> {
        let rows = mirror::MirrorRows { rows: self.mirror.row_mirror(), epoch };
        let rust = self.rust.clone();
        self.ticking = true;
        let host = self.host.clone();
        let guard = EnterGuard::new(&host, (world as *mut WorldCtx).cast(), self.budget);
        let begun = self.shared_tick.0.call::<()>((tick as f64, epoch));
        if begun.is_err() {
            self.ticking = false;
            return begun;
        }
        let mut lua_next = 0u32;
        let mut failed = None;
        let mut paused = None;
        let count = rust.borrow().placed_len();
        let mut k = 0;
        while k < count {
            let Some((place, _)) = rust.borrow().placed(k) else { break };
            if lua_next < place {
                if let Some(left) = paused.take() {
                    resume_deadline(left);
                }
                match self.shared_tick.1.call::<u32>(place) {
                    Ok(next) => lua_next = next,
                    Err(e) => {
                        failed = Some(e);
                        lua_next = u32::MAX;
                    }
                }
            }
            if paused.is_none() {
                paused = Some(pause_deadline());
            }
            k = rust.borrow_mut().update_run(k, count, lua_next, world, &rows);
            behaviours::attach_spawned(&rust, world, &rows, self);
        }
        if let Some(left) = paused {
            resume_deadline(left);
        }
        if lua_next != u32::MAX
            && let Err(e) = self.shared_tick.1.call::<u32>(u32::MAX)
        {
            failed.get_or_insert(e);
        }
        rust.borrow_mut().compact(&world.sim.actors);
        self.ticking = false;
        let ended = self.shared_tick.2.call::<()>(tick as f64);
        drop(guard);
        ended?;
        failed.map_or(Ok(()), Err)
    }

    /// Runs each waiting broadcast on the actors whose behaviour defines its hook, in run
    /// order, before this tick's `update` hooks. A hook that no behaviour defines costs no
    /// call into Lua. Broadcasts sent while these run wait for the next tick.
    fn deliver_broadcasts(&mut self, world: &mut WorldCtx) {
        world.sim.actors.take_broadcasts(&mut self.delivering);
        if self.delivering.is_empty() {
            return;
        }
        let delivering = std::mem::take(&mut self.delivering);
        for b in &delivering {
            if !self.listens(&world.sim.actors, b.hook) {
                continue;
            }
            let name = match self.hook_string(&world.sim.actors, b.hook) {
                Ok(name) => name,
                Err(e) => {
                    self.report(format!("broadcast: {e}"));
                    continue;
                }
            };
            let mut enc = [(0u8, 0.0f64, 0.0f64); Broadcast::MAX_ARGS];
            for (slot, arg) in enc.iter_mut().zip(b.args()) {
                *slot = actors::encode(*arg);
            }
            let [(k1, x1, y1), (k2, x2, y2), (k3, x3, y3), (k4, x4, y4)] = enc;
            let tick = world.sim.time.tick as f64;
            let epoch = self.mirror.epoch();
            let result = self.enter(world, || self.broadcast.call::<()>((tick, epoch, name, k1, x1, y1, k2, x2, y2, k3, x3, y3, k4, x4, y4)));
            if let Err(e) = result {
                self.report(format!("broadcast: {e}"));
            }
        }
        self.delivering = delivering;
    }

    /// Runs each sensed event as a hook on its actor, if its behaviour defines it, after the
    /// broadcasts and before this tick's `update` hooks.
    fn deliver_sensed(&mut self, world: &mut WorldCtx) {
        world.sim.actors.take_sensed(&mut self.feeling);
        if self.feeling.is_empty() {
            return;
        }
        let feeling = std::mem::take(&mut self.feeling);
        let tick = world.sim.time.tick as f64;
        for e in &feeling {
            // A heard noise's hook takes three numbers: where it was made and how loud it was.
            let (mut y, mut loudness) = (None, None);
            let (arg, why) = match e.what {
                Sensed::Heard { pos, loudness: l } => {
                    (y, loudness) = (Some(pos.y as f64), Some(l as f64));
                    (Some(pos.x as f64), None)
                }
                Sensed::Shocked(strength) => (Some(strength as f64), None),
                Sensed::EnteredLiquid(material) => (Some(material.id() as f64), None),
                Sensed::Extinguished(out) => (None, Some(mlua::Either::Left(out.name()))),
                Sensed::FrameEvent(name) => match self.hook_string(&world.sim.actors, name) {
                    Ok(name) => (None, Some(mlua::Either::Right(name))),
                    Err(err) => {
                        self.report(format!("sensed: {err}"));
                        continue;
                    }
                },
                Sensed::TouchedFire | Sensed::LeftLiquid | Sensed::Ignited | Sensed::Crackled => (None, None),
            };
            let epoch = self.mirror.epoch();
            let result = self.enter(world, || self.sensed.call::<()>((tick, epoch, e.actor.to_number(), e.what.hook(), arg, why, y, loudness)));
            if let Err(e) = result {
                self.report(format!("sensed: {e}"));
            }
        }
        self.feeling = feeling;
    }

    fn deliver_crushes(&mut self, world: &mut WorldCtx) {
        if !self.crush_hooks.get() {
            return;
        }
        let tick = world.sim.time.tick as f64;
        for i in 0..world.sim.world.solids.crushes().len() {
            let Some(c) = world.sim.world.solids.crushes().get(i).copied() else { break };
            let (kind, against) = match c.against {
                Obstacle::World => (0u8, 0.0),
                Obstacle::Solid(id) => (1, id.to_number()),
            };
            let epoch = self.mirror.epoch();
            let result = self.enter(world, || self.crush.call::<()>((tick, epoch, c.solid.to_number(), c.actor.to_number(), c.dir.x, c.dir.y, kind, against)));
            if let Err(e) = result {
                self.report(format!("crush: {e}"));
            }
        }
    }

    /// Whether any behaviour defines `hook`. Looked up once per hook and behaviour change.
    fn listens(&self, actors: &Actors, hook: Hook) -> bool {
        let mut cache = self.listened.borrow_mut();
        let i = hook.index();
        if cache.len() <= i {
            cache.resize(i + 1, 0);
        }
        if cache[i] == 0 {
            let name = actors.hook_name(hook);
            cache[i] = if self.defined_hooks.borrow().iter().any(|n| n == name) { 2 } else { 1 };
        }
        cache[i] == 2
    }

    fn hook_string(&self, actors: &Actors, hook: Hook) -> mlua::Result<mlua::LuaString> {
        let mut strings = self.hook_strings.borrow_mut();
        let i = hook.index();
        if strings.len() <= i {
            strings.resize(i + 1, None);
        }
        if strings[i].is_none() {
            strings[i] = Some(self.lua.create_string(actors.hook_name(hook))?);
        }
        Ok(strings[i].clone().expect("made above"))
    }

    /// Has Lua copy every living actor's `vars` into the vars buffer.
    fn pack_vars(&self) {
        if let Err(e) = self.pack.call::<()>(()) {
            self.report(format!("saving vars: {e}"));
        }
    }

    /// Copies the Lua part of a snapshot into `into`, reusing its memory. A game that has
    /// never run a script saves nothing.
    #[cfg(feature = "rewind")]
    pub(crate) fn save(&self, actors: &Actors, into: &mut ScriptsSnapshot) {
        self.pack_vars();
        self.mirror.save_vars(actors, &mut into.vars);
        self.rust.borrow().save(actors, &mut into.rust);
    }

    /// Puts the Lua part of a snapshot back. Call it after the actors were restored;
    /// `rows_before` is how many actor slots were in use until then.
    ///
    /// Vars come back as they were. Behaviours are attached again to the actors that had
    /// one, in the order they ran in. A `run` coroutine cannot be saved: each one starts
    /// again from the top on the next tick. Lua variables outside `vars` are left as they are.
    #[cfg(feature = "rewind")]
    pub(crate) fn restore(&mut self, actors: &Actors, from: &ScriptsSnapshot, rows_before: usize) {
        self.rust.borrow_mut().restore(actors, &from.rust, rows_before);
        if !self.mirror.restore_vars(actors, &from.vars, rows_before) {
            return;
        }
        if let Err(e) = self.restore.call::<()>(actors.high_water()) {
            self.report(format!("restore: {e}"));
        }
    }

    /// Adds the vars of every living actor to a state hash, with the behaviour each one
    /// has and its place in the run order.
    pub(crate) fn hash_into(&self, actors: &Actors, hash: &mut StateHash) {
        self.pack_vars();
        self.mirror.hash_vars(actors, hash, &self.rust.borrow());
    }

    /// Reads `(behaviour_names, var_layouts)` from Lua without mutating VM state.
    #[cfg(feature = "save")]
    fn read_schema(&self) -> Result<(Vec<String>, Vec<(String, Vec<String>)>), String> {
        let (beh_tbl, lay_tbl): (mlua::Table, mlua::Table) = self.export_schema.call(()).map_err(|e| format!("export_schema: {e}"))?;
        let mut behaviour_names = Vec::new();
        for i in 1..=beh_tbl.raw_len() {
            let name: String = beh_tbl.raw_get(i).map_err(|e| format!("export_schema behaviour {i}: {e}"))?;
            behaviour_names.push(name);
        }
        let mut var_layouts = Vec::new();
        let read_list = |tbl: mlua::Table| -> Result<Vec<String>, String> {
            let mut keys = Vec::new();
            for i in 1..=tbl.raw_len() {
                let k: String = tbl.raw_get(i).map_err(|e| format!("export_schema var {i}: {e}"))?;
                keys.push(k);
            }
            Ok(keys)
        };
        if let Ok(loose_tbl) = lay_tbl.get::<mlua::Table>("") {
            let keys = read_list(loose_tbl)?;
            if !keys.is_empty() {
                var_layouts.push((String::new(), keys));
            }
        }
        for name in &behaviour_names {
            if let Ok(tbl) = lay_tbl.get::<mlua::Table>(name.as_str()) {
                let keys = read_list(tbl)?;
                if !keys.is_empty() {
                    var_layouts.push((name.clone(), keys));
                }
            }
        }
        Ok((behaviour_names, var_layouts))
    }

    /// Loads again every script file that changed on disk, now, not at the next check.
    pub fn reload_now(&mut self) {
        let _ = self.reload_changed();
    }

    pub(crate) fn reload_changed(&mut self) -> usize {
        let mut reloaded = 0;
        for i in 0..self.files.len() {
            let now = stamp(&self.files[i].path);
            if now == self.files[i].stamp {
                continue;
            }
            self.files[i].stamp = now;
            let (name, path) = (self.files[i].name.clone(), self.files[i].path.clone());
            match voidlith_sim::files::read_to_string(&path).map_err(|e| e.to_string()).and_then(|src| self.load_source(&name, &src)) {
                Ok(()) => {
                    reloaded += 1;
                    eprintln!("voidlith: reloaded {}", path.display());
                }
                // The previous version stays in place (rule R10).
                Err(e) => self.report(format!("reload failed, keeping the old version: {e}")),
            }
        }
        reloaded
    }

    fn report(&self, msg: String) {
        print_error(&msg);
        self.errors.borrow_mut().push(msg);
    }

    /// What the Lua side holds of `actor`: its behaviour's name and the vars set in it, read
    /// into `into` (SPEC 18.4). One call into Lua; empty for an actor Lua has not seen.
    #[cfg(feature = "debug-overlay")]
    pub fn inspect(&self, actor: ActorId, into: &mut crate::tuning::VarsView) {
        if self.rust.borrow().inspect(actor, into) {
            return;
        }
        into.clear("");
        if let Err(e) = self.inspector.0.call::<()>(actor.to_number()) {
            self.report(format!("inspect: {e}"));
            return;
        }
        self.mirror.read_inspect(into);
    }

    /// Sets var `name` of `actor` as a script would, through `vars` and its checks. A state edit
    /// (SPEC 18.4): the tuning panel makes it inside `Engine::edit_state`'s commit.
    #[cfg(feature = "debug-overlay")]
    pub(crate) fn set_var(&mut self, actor: ActorId, name: &str, value: crate::tuning::VarValue) {
        if self.rust.borrow_mut().set_var(actor, name, value) {
            return;
        }
        let (kind, x, y, z) = mirror::Mirror::encode_var_value(value);
        if let Err(e) = self.inspector.1.call::<()>((actor.to_number(), name, kind, x, y, z)) {
            self.report(format!("setting var {name}: {e}"));
        }
    }

    /// Number of actors that currently have a behaviour.
    pub fn scripted_actors(&self) -> usize {
        self.count.call::<usize>(()).unwrap_or(0) + self.rust.borrow().placed_alive(|actor| self.mirror.alive(actor))
    }

    /// Script errors reported since the last `take_errors`, without clearing them.
    pub fn errors(&self) -> Vec<String> {
        let mut all = self.errors.borrow().messages().to_vec();
        all.extend_from_slice(self.rust.borrow().errors());
        all
    }

    /// The sink behind `errors`, for the debug layer's error panel to keep a mark in.
    #[doc(hidden)]
    pub fn error_sink(&self) -> std::cell::Ref<'_, ErrorSink> {
        self.errors.borrow()
    }

    /// Script errors reported since the last call.
    pub fn take_errors(&mut self) -> Vec<String> {
        let mut all = self.errors.borrow_mut().take();
        all.extend(self.rust.borrow_mut().take_errors());
        all
    }
}

impl LuaSide for Scripts {
    fn alloc_place(&mut self) -> Option<u32> {
        Some(self.mirror.alloc_place())
    }

    fn detach(&mut self, actor: ActorId) -> Option<u32> {
        let place = self.mirror.lua_place(actor);
        if let Err(e) = self.detach.call::<()>(actor.to_number()) {
            self.report(format!("detach: {e}"));
        }
        place
    }

    fn attach_lua(&mut self, world: &mut WorldCtx, actor: ActorId, name: &str) {
        if self.ticking {
            self.attach_in_tick(world, actor, name);
        } else {
            self.attach_at(world, actor, name, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn enter_clears_host_and_disarms_deadline_on_panic_unwind() {
        let scripts = Scripts::new(4).unwrap();
        let host_cell = scripts.host.clone();
        let boom = scripts
            .lua
            .create_function(move |_, ()| -> mlua::Result<()> {
                assert!(!host_cell.get().is_null(), "host pointer must be active inside callback");
                assert!(DEADLINE.with(|d| d.get().is_some()), "deadline must be armed inside callback");
                panic!("host callback boom");
            })
            .unwrap();
        scripts.lua.globals().set("boom", boom).unwrap();

        let fake_host = std::ptr::dangling_mut::<WorldCtx<'static>>();
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            scripts.enter_raw(fake_host, || scripts.lua.load("boom()").exec())
        }));

        assert!(panicked.is_err(), "panic should unwind out of enter");
        assert!(scripts.host.get().is_null(), "host pointer must be cleared after unwind");
        assert!(host::host_of(&scripts.host).is_err(), "host_of must reject calls after unwind");
        assert!(DEADLINE.with(|d| d.get().is_none()), "deadline must be disarmed after unwind");
        assert_eq!(scripts.lua.load("return 40 + 2").eval::<i32>().unwrap(), 42);
    }

    #[test]
    fn nested_enter_restores_outer_host_and_deadline_after_caught_panic() {
        let scripts = Scripts::new(4).unwrap();
        let outer = std::ptr::without_provenance_mut::<WorldCtx<'static>>(0x1000);
        let inner = std::ptr::without_provenance_mut::<WorldCtx<'static>>(0x2000);

        scripts.enter_raw(outer, || {
            let outer_deadline = DEADLINE.with(|d| d.get());
            assert!(outer_deadline.is_some());

            let inner_panicked = catch_unwind(AssertUnwindSafe(|| {
                scripts.enter_raw(inner, || {
                    assert_eq!(scripts.host.get(), inner);
                    assert!(DEADLINE.with(|d| d.get().is_some()));
                    panic!("inner boom");
                });
            }));
            assert!(inner_panicked.is_err());
            assert_eq!(scripts.host.get(), outer, "outer host pointer must be restored");
            assert_eq!(DEADLINE.with(|d| d.get()), outer_deadline, "outer deadline must be restored");
        });

        assert!(scripts.host.get().is_null());
        assert!(DEADLINE.with(|d| d.get().is_none()));
    }

    #[test]
    fn define_chunk_disarms_deadline_on_panic_unwind() {
        let mut scripts = Scripts::new(4).unwrap();
        let boom = scripts
            .lua
            .create_function(|_, ()| -> mlua::Result<()> {
                assert!(DEADLINE.with(|d| d.get().is_some()));
                panic!("load boom");
            })
            .unwrap();
        scripts.lua.globals().set("boom", boom).unwrap();

        let panicked = catch_unwind(AssertUnwindSafe(|| {
            let _ = scripts.load_source("panic_load", "boom(); return {}");
        }));

        assert!(panicked.is_err());
        assert!(DEADLINE.with(|d| d.get().is_none()), "deadline must be disarmed after define_chunk unwind");
        scripts.load_source("ok_after", "return {}").unwrap();
    }

    #[test]
    fn the_largest_budget_is_no_limit() {
        let mut scripts = Scripts::new(4).unwrap();
        scripts.load_source("first", "for i = 1, 10 do end return {}").unwrap();
        scripts.budget = u64::MAX;
        assert_eq!(scripts.load_source("long", "for i = 1, 100000 do end return {}"), Ok(()));
    }

    #[test]
    fn a_script_the_os_holds_off_the_cpu_is_not_stopped() {
        let mut scripts = Scripts::new(4).unwrap();
        let stall = scripts
            .lua
            .create_function(|_, ()| {
                std::thread::sleep(Duration::from_millis(120));
                Ok(())
            })
            .unwrap();
        scripts.lua.globals().set("stall", stall).unwrap();
        let loaded = scripts.load_source("patient", "stall() for i = 1, 10000 do end return {}");
        assert_eq!(loaded, Ok(()), "120 ms off the CPU and 10,000 loop steps are not a stuck script");
    }

    #[test]
    fn a_stuck_loop_stops_within_the_budget_at_the_same_step_however_long_the_os_stalls_it() {
        let stopped_after = |stall_ms: u64| {
            let mut scripts = Scripts::new(4).unwrap();
            scripts.budget = 10_000;
            let stall = scripts
                .lua
                .create_function(move |_, ()| {
                    std::thread::sleep(Duration::from_millis(stall_ms));
                    Ok(())
                })
                .unwrap();
            let laps = Rc::new(Cell::new(0u64));
            let counted = laps.clone();
            let lap = scripts
                .lua
                .create_function(move |_, ()| {
                    counted.set(counted.get() + 1);
                    Ok(())
                })
                .unwrap();
            scripts.lua.globals().set("stall", stall).unwrap();
            scripts.lua.globals().set("lap", lap).unwrap();
            let loaded = scripts.load_source("stuck", "stall() while true do lap() end");
            assert!(loaded.is_err_and(|e| e.contains("ran too long")), "a loop with no end is stopped");
            laps.get()
        };
        let laps = stopped_after(0);
        assert!((2_500..=10_000).contains(&laps), "stopped within its 10,000 steps, after {laps} laps");
        assert_eq!(stopped_after(120), laps, "120 ms off the CPU does not move the step it stops at");
    }

    #[test]
    fn a_loop_round_work_the_steps_miss_is_stopped_by_the_cpu_time_it_takes() {
        let mut scripts = Scripts::new(4).unwrap();
        let burn = scripts
            .lua
            .create_function(|_, ()| {
                let start = cpu_time().unwrap();
                while cpu_time().unwrap() - start < Duration::from_millis(1) {}
                Ok(())
            })
            .unwrap();
        scripts.lua.globals().set("burn", burn).unwrap();
        let start = cpu_time().unwrap();
        let loaded = scripts.load_source("stuck", "while true do burn() end");
        let used = cpu_time().unwrap() - start;
        assert!(loaded.is_err_and(|e| e.contains("ran too long")), "a loop with no end is stopped though each lap takes a few steps");
        assert!(used >= CPU_LIMIT && used < CPU_LIMIT + Duration::from_millis(500), "stopped after {used:?} of CPU time");
    }
}
