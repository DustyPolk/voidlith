//! Engine functions about input: keys and named actions, and the range of kept input history.

use super::host::{Name, Registrar, rt};
use crate::input::Key;

pub(super) fn register(r: &Registrar) -> mlua::Result<()> {
    // A name is an action if the game bound one by that name, and a key otherwise.
    let unknown = |name: &str| rt(format!("unknown key or action '{name}'"));
    r.add("key_down", move |w, name: Name| {
        if w.input.has_action(&name) {
            return Ok(w.input.down(&name));
        }
        Ok(w.input.key_down(Key::from_name(&name).ok_or_else(|| unknown(&name))?))
    })?;
    r.add("key_pressed", move |w, name: Name| {
        if w.input.has_action(&name) {
            return Ok(w.input.pressed(&name));
        }
        Ok(w.input.key_pressed(Key::from_name(&name).ok_or_else(|| unknown(&name))?))
    })?;
    r.add("key_released", move |w, name: Name| {
        if w.input.has_action(&name) {
            return Ok(w.input.released(&name));
        }
        Ok(w.input.key_released(Key::from_name(&name).ok_or_else(|| unknown(&name))?))
    })?;
    r.add("action_value", |w, name: Name| {
        if w.input.has_action(&name) {
            return Ok(w.input.value(&name));
        }
        Err(rt(format!("there is no action named '{name}'")))
    })?;
    r.add("history_range", |w, ()| {
        let range = w.input.history_range();
        Ok((range.start as f64, range.end as f64))
    })
}
