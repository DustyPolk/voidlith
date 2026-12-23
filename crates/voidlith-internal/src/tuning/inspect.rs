//! The tuning panel's actor inspector (SPEC 18.4): the selected actor's fields and its Lua
//! `vars`, each edited as state.

use super::panel::{Active, Domain, Panel, Ui, widget_id};
use super::visit::{Visitor, free_step, visit_actor};
use crate::actors::{Actor, ActorId, Actors};
use crate::gfx::frame::StackStr;
use crate::input::MouseButton;
use glam::Vec2;
use std::fmt::Write;

/// The most vars an actor keeps (SPEC 14.2), and so the most an inspection holds.
pub const MAX_VARS: usize = 16;
/// The longest var or behaviour name an inspection holds whole, in bytes.
pub const MAX_NAME: usize = 32;

/// The value of an actor's Lua var.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum VarValue {
    Number(f64),
    Switch(bool),
    /// A Luau vector; `vec2` leaves the third part 0.
    Vector([f32; 3]),
    Actor(ActorId),
}

#[derive(Copy, Clone)]
struct Var {
    name: StackStr<MAX_NAME>,
    /// False when the name is longer than `MAX_NAME`: shown cut short, and not edited.
    whole: bool,
    value: VarValue,
}

/// What `Scripts::inspect` found of one actor on the Lua side: its behaviour's name and the
/// vars set in it, in the order the behaviour first named them. Fixed size: filling it again
/// allocates nothing.
#[derive(Copy, Clone)]
pub struct VarsView {
    behaviour: StackStr<MAX_NAME>,
    vars: [Var; MAX_VARS],
    len: usize,
}

impl Default for VarsView {
    fn default() -> Self {
        let none = Var { name: StackStr::new(), whole: true, value: VarValue::Number(0.0) };
        VarsView { behaviour: StackStr::new(), vars: [none; MAX_VARS], len: 0 }
    }
}

impl VarsView {
    /// The actor's behaviour, empty for none.
    pub fn behaviour(&self) -> &str {
        self.behaviour.as_str()
    }

    /// Each var set in the actor, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, VarValue)> {
        self.vars[..self.len].iter().map(|v| (v.name.as_str(), v.value))
    }

    /// The var `name`, if it is set in the actor.
    pub fn get(&self, name: &str) -> Option<VarValue> {
        self.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    pub(crate) fn clear(&mut self, behaviour: &str) {
        self.behaviour = StackStr::new();
        let _ = self.behaviour.write_str(behaviour);
        self.len = 0;
    }

    pub(crate) fn push(&mut self, name: &str, whole: bool, value: VarValue) {
        if self.len < MAX_VARS {
            let mut short = StackStr::new();
            let _ = short.write_str(name);
            self.vars[self.len] = Var { name: short, whole, value };
            self.len += 1;
        }
    }

    /// Each var whose value differs from `before`'s: the ones an edit changed.
    pub(crate) fn changed_from<'a>(&'a self, before: &'a VarsView) -> impl Iterator<Item = (&'a str, VarValue)> {
        self.vars[..self.len].iter().zip(&before.vars[..before.len]).filter(|(a, b)| a.value != b.value).map(|(a, _)| (a.name.as_str(), a.value))
    }
}

/// The selected actor as the panel edits it this frame: copies, written back if changed.
#[derive(Copy, Clone)]
pub(crate) struct Inspected {
    pub id: ActorId,
    pub actor: Actor,
    pub vars: VarsView,
}

impl Ui<'_, '_> {
    /// The inspector's rows: a title, the actor's fields, then its vars.
    pub(super) fn inspector(&mut self, sel: &mut Inspected, actors: &Actors) {
        let (salt, domain) = (self.salt, self.domain);
        self.domain = Domain::Actor;
        let mut title = StackStr::<48>::new();
        let _ = write!(title, "actor {} {}", sel.id.index(), sel.vars.behaviour());
        self.title(title.as_str());
        self.salt = widget_id("actor.");
        visit_actor(&mut sel.actor, actors, self);
        self.domain = Domain::Var;
        self.salt = widget_id("var.");
        for var in &mut sel.vars.vars[..sel.vars.len] {
            let name = var.name;
            let name = name.as_str();
            match &mut var.value {
                value if !var.whole => self.show(name, format_args!("{value:?}")),
                VarValue::Number(n) => {
                    let mut x = *n as f32;
                    let step = free_step(x);
                    self.free(name, &mut x, step);
                    if x != *n as f32 {
                        *n = x as f64;
                    }
                }
                VarValue::Switch(on) => self.switch(name, on),
                VarValue::Vector(v) => {
                    let parts = if v[2] == 0.0 { 2 } else { 3 };
                    for (i, axis) in ["x", "y", "z"].into_iter().enumerate().take(parts) {
                        let mut key = StackStr::<{ MAX_NAME + 2 }>::new();
                        let _ = write!(key, "{name}.{axis}");
                        let step = free_step(v[i]);
                        self.free(key.as_str(), &mut v[i], step);
                    }
                }
                VarValue::Actor(id) => self.show(name, format_args!("actor {}", id.index())),
            }
        }
        (self.salt, self.domain) = (salt, domain);
        self.y += 2.0 * self.unit;
    }
}

impl Panel {
    /// While a move lasts, how far the selected actor follows the mouse in the world this frame
    /// (`mouse_world`, `None` outside the window). It ends when the button is let go or the actor
    /// is gone (`selected` false).
    pub(super) fn move_selected(&mut self, selected: bool, mouse_world: Option<Vec2>) -> Vec2 {
        let Active::Move { last } = &mut self.active else { return Vec2::ZERO };
        let step = mouse_world.filter(|_| selected).map_or(Vec2::ZERO, |at| at - std::mem::replace(last, at));
        if !selected || !self.glance.down(MouseButton::Left) {
            self.active = Active::None;
        }
        step
    }
}
