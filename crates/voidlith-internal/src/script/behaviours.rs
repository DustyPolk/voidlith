//! Engine functions for the Rust behaviours (SPEC 15.4): a script attaching one to an actor,
//! and a script reading and writing a Rust actor's vars. Each acts at once, as on a Lua actor.

use super::host::{Name, Registrar};
use super::mirror::{self, MirrorRows, RowMirror};
use super::{BUDGET, EnterGuard, pause_deadline, resume_deadline};
use crate::actors::ActorId;
use crate::behaviour::{Behaviours, LuaSide, RowStore, Value, vars};
use crate::error_sink::ErrorSink;
use crate::world_ctx::WorldCtx;
use mlua::{Function, Lua};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The registry key of the prelude's `api.attach`.
pub(super) const ATTACH: &str = "voidlith.attach";

/// Attaches what Rust hooks spawned, in the order they spawned it: a Rust behaviour here, any
/// other name through `lua`.
pub(super) fn attach_spawned(rust: &RefCell<Behaviours>, world: &mut WorldCtx, rows: &impl RowStore, lua: &mut impl LuaSide) {
    loop {
        let Some(spawned) = rust.borrow_mut().take_spawned() else { return };
        for s in spawned {
            if !rust.borrow_mut().attach(world, rows, s.id, &s.behaviour, lua, None) {
                lua.attach_lua(world, s.id, &s.behaviour);
            }
        }
    }
}

/// Lua's side while a script runs.
struct InScript<'a> {
    lua: &'a Lua,
    vars: &'a mlua::Buffer,
    epoch: u32,
    errors: &'a RefCell<ErrorSink>,
}

impl LuaSide for InScript<'_> {
    fn alloc_place(&mut self) -> Option<u32> {
        Some(mirror::alloc_place(self.vars))
    }

    fn detach(&mut self, _: ActorId) -> Option<u32> {
        None
    }

    fn attach_lua(&mut self, _: &mut WorldCtx, actor: ActorId, name: &str) {
        let _deadline = EnterGuard::deadline_only(BUDGET.with(Cell::get));
        let result = self.lua.named_registry_value::<Function>(ATTACH).and_then(|attach| attach.call::<()>((actor.to_number(), name, self.epoch, None::<u32>)));
        if let Err(e) = result {
            self.errors.borrow_mut().push(format!("attach {name}: {e}"));
        }
    }
}

type WireVar = (u8, f64, f64, f64);

fn to_wire(value: Value) -> WireVar {
    match value {
        Value::Unset => (0, 0.0, 0.0, 0.0),
        Value::Number(x) => (vars::TAG_NUMBER, x, 0.0, 0.0),
        Value::Bool(b) => (vars::TAG_BOOLEAN, f64::from(u8::from(b)), 0.0, 0.0),
        Value::Vector([x, y, z]) => (vars::TAG_VECTOR, f64::from(x), f64::from(y), f64::from(z)),
        Value::Actor(id) => (vars::TAG_ACTOR, id.to_number(), 0.0, 0.0),
    }
}

fn from_wire((kind, x, y, z): WireVar) -> Value {
    match kind {
        vars::TAG_NUMBER => Value::Number(x),
        vars::TAG_BOOLEAN => Value::Bool(x != 0.0),
        vars::TAG_VECTOR => Value::Vector([x as f32, y as f32, z as f32]),
        vars::TAG_ACTOR => Value::Actor(ActorId::from_number(x)),
        _ => Value::Unset,
    }
}

pub(super) fn register(r: &Registrar, rust: &Rc<RefCell<Behaviours>>, rows: &RowMirror, vars_buf: &mlua::Buffer, errors: &Rc<RefCell<ErrorSink>>) -> mlua::Result<()> {
    let (b, rm, vb, e) = (rust.clone(), rows.clone(), vars_buf.clone(), errors.clone());
    r.add_lua("attach_rust", move |lua, w, (id, name, place, epoch): (f64, Name, Option<u32>, u32)| {
        let left = pause_deadline();
        let rows = MirrorRows { rows: rm.clone(), epoch };
        let mut side = InScript { lua, vars: &vb, epoch, errors: &e };
        let attached = b.borrow_mut().attach(w, &rows, ActorId::from_number(id), &name, &mut side, place);
        attach_spawned(&b, w, &rows, &mut side);
        resume_deadline(left);
        Ok(attached)
    })?;
    let b = rust.clone();
    r.add_free("rust_var", move |_, (id, name): (f64, Name)| {
        Ok(to_wire(b.borrow().read_var(ActorId::from_number(id), &name).unwrap_or(Value::Unset)))
    })?;
    let b = rust.clone();
    r.add_free("rust_set_var", move |_, (id, name, kind, x, y, z): (f64, Name, u8, f64, f64, f64)| {
        Ok(match b.borrow_mut().write_var(ActorId::from_number(id), &name, from_wire((kind, x, y, z))) {
            None => (false, None),
            Some(result) => (true, result.err()),
        })
    })
}
