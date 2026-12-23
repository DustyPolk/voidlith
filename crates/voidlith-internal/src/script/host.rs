//! How Luau engine functions reach the game: the host cell that points at the `WorldCtx`
//! while scripts run, the `Registrar` that adds engine functions to the prelude's `host`
//! table, typed parameter structs for the wide ones, and the functions every domain shares
//! (the budget, error reports, names and tuned values).

use super::rearm;
use crate::color::Color;
use crate::error_sink::ErrorSink;
use crate::tuning::TuneValue;
use crate::world_ctx::WorldCtx;
use mlua::{FromLuaMulti, IntoLuaMulti, Lua};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The `WorldCtx` scripts act on, set by `Scripts::enter` for the length of a call into Lua
/// and null otherwise.
pub(super) type HostCell = Rc<Cell<*mut WorldCtx<'static>>>;

pub(super) fn rt(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

pub(super) fn host_of<'a>(cell: &HostCell) -> mlua::Result<&'a mut WorldCtx<'static>> {
    let p = cell.get();
    if p.is_null() {
        return Err(rt("engine functions can only be called while the game is running"));
    }
    // SAFETY: the pointer is set by `Scripts::enter` for the duration of a call into Lua and
    // restored by its guard afterwards, even on unwind. Lua runs on this thread only, and
    // each engine function finishes using the reference before control returns to Lua.
    Ok(unsafe { &mut *p })
}

/// The text of every name the prelude has passed to engine functions (tags, keys, sounds,
/// buses), by its number (`host.name`). The prelude passes a name as its number, since
/// reading a Lua string's text in Rust allocates (`LuaString::to_str`) and copying it does too.
pub(super) struct Names(pub(super) Vec<Rc<str>>);

/// A name passed to an engine function, as its number in the Lua state's `Names`.
pub(super) struct Name(Rc<str>);

impl std::ops::Deref for Name {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl mlua::FromLua for Name {
    fn from_lua(value: mlua::Value, lua: &Lua) -> mlua::Result<Name> {
        let at = usize::from_lua(value, lua)?;
        let names = lua.app_data_ref::<Names>().expect("Scripts::new sets the names");
        names.0.get(at).map(|text| Name(text.clone())).ok_or_else(|| rt(format!("there is no name number {at}")))
    }
}

/// The arguments of a wide engine function, named. Lua still passes them as a flat list,
/// read as the tuple `Lua` (which mlua reads straight off the Lua stack, without allocating)
/// and then moved into the struct.
pub(super) trait Params: Sized {
    type Lua: FromLuaMulti;
    fn from_lua(args: Self::Lua) -> Self;
}

/// Declares a parameter struct whose fields are the engine function's arguments, in the
/// order Lua passes them.
macro_rules! params {
    ($(#[$meta:meta])* struct $name:ident { $($(#[$fmeta:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        struct $name {
            $($(#[$fmeta])* $field: $ty,)*
        }

        impl $crate::script::host::Params for $name {
            type Lua = ($($ty,)*);
            fn from_lua(($($field,)*): Self::Lua) -> Self {
                $name { $($field,)* }
            }
        }
    };
}
pub(super) use params;

/// Adds engine functions to the table the prelude receives as `host`.
pub(super) struct Registrar<'l> {
    pub(super) lua: &'l Lua,
    table: mlua::Table,
    host: HostCell,
}

impl<'l> Registrar<'l> {
    pub(super) fn new(lua: &'l Lua, host: &HostCell) -> mlua::Result<Registrar<'l>> {
        Ok(Registrar { lua, table: lua.create_table()?, host: host.clone() })
    }

    pub(super) fn finish(self) -> mlua::Table {
        self.table
    }

    /// Registers `name` as an engine function that acts on the game while scripts run.
    pub(super) fn add<A, R>(&self, name: &str, f: impl Fn(&mut WorldCtx<'static>, A) -> mlua::Result<R> + 'static) -> mlua::Result<()>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let cell = self.host.clone();
        self.table.set(name, self.lua.create_function(move |_, args: A| f(host_of(&cell)?, args))?)
    }

    /// As `add`, for an engine function with many arguments, which it receives as `P`.
    pub(super) fn add_params<P, R>(&self, name: &str, f: impl Fn(&mut WorldCtx<'static>, P) -> mlua::Result<R> + 'static) -> mlua::Result<()>
    where
        P: Params,
        R: IntoLuaMulti,
    {
        self.add(name, move |world, args: P::Lua| f(world, P::from_lua(args)))
    }

    /// As `add`, for an engine function that makes Lua values and so needs the Lua state.
    pub(super) fn add_lua<A, R>(&self, name: &str, f: impl Fn(&Lua, &mut WorldCtx<'static>, A) -> mlua::Result<R> + 'static) -> mlua::Result<()>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let cell = self.host.clone();
        self.table.set(name, self.lua.create_function(move |lua, args: A| f(lua, host_of(&cell)?, args))?)
    }

    /// Registers a function that does not touch the game, callable at any time.
    pub(super) fn add_free<A, R>(&self, name: &str, f: impl Fn(&Lua, A) -> mlua::Result<R> + 'static) -> mlua::Result<()>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        self.table.set(name, self.lua.create_function(f)?)
    }
}

/// A tuned value as Lua sees it: a number, a boolean, or a colour as 0xRRGGBB.
fn tuned_to_lua(v: TuneValue) -> mlua::Value {
    match v {
        TuneValue::Number(x) => mlua::Value::Number(x as f64),
        TuneValue::Switch(on) => mlua::Value::Boolean(on),
        TuneValue::Color(c) => {
            let [r, g, b] = c.to_rgb8();
            mlua::Value::Integer(i32::from_be_bytes([0, r, g, b]).into())
        }
    }
}

/// What the prelude itself needs: re-arming the budget, reporting errors, numbering names,
/// and the game's tuned values (SPEC 18.4).
pub(super) fn register(r: &Registrar, errors: &Rc<RefCell<ErrorSink>>) -> mlua::Result<()> {
    // SAFETY: `rearm` reads the Lua stack and returns nothing, as a C function may.
    r.table.set("arm", unsafe { r.lua.create_c_function(rearm)? })?;
    let e = errors.clone();
    r.add_free("report", move |_, msg: String| {
        super::print_error(&msg);
        e.borrow_mut().push(msg);
        Ok(())
    })?;
    // Numbers a name for the prelude, which passes it as that number from then on.
    r.add_free("name", |lua, name: mlua::LuaString| {
        let mut names = lua.app_data_mut::<Names>().expect("Scripts::new sets the names");
        names.0.push(Rc::from(&*name.to_str()?));
        Ok(names.0.len() - 1)
    })?;

    // The prelude keeps what these return until a value changes. Each returns the value and
    // its place in the table, and the prelude reads it again by its place (`tuned`), which
    // skips looking the name up.
    r.add("tune", |w, (name, default, lo, hi): (Name, f32, f32, f32)| {
        let v = TuneValue::Number(w.tuning.tune(&name, default, lo..=hi));
        Ok((tuned_to_lua(v), w.tuning.index(&name, v)))
    })?;
    r.add("tune_bool", |w, (name, default): (Name, bool)| {
        let v = TuneValue::Switch(w.tuning.tune_bool(&name, default));
        Ok((tuned_to_lua(v), w.tuning.index(&name, v)))
    })?;
    r.add("tune_color", |w, (name, default): (Name, u32)| {
        let v = TuneValue::Color(w.tuning.tune_color(&name, Color::hex(default)));
        Ok((tuned_to_lua(v), w.tuning.index(&name, v)))
    })?;
    r.add("tuned", |w, at: usize| Ok(w.tuning.value_at(at).map(tuned_to_lua)))
}
