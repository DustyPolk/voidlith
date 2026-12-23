//! Host calls behind the prelude's `solids` table (SPEC 14.3, 15.3).

use super::host::Registrar;
use crate::world::tilemap::Prop;
use crate::solids::{Blocker, SolidId};
use glam::{IVec2, UVec2, Vec2};
use mlua::{Lua, Table};
use std::cell::Cell;
use std::rc::Rc;

/// What a script reads as `self.props`: a colour is its number 0xRRGGBB, a file its path as
/// text, an object the id of the object; a class property is left out.
pub(super) fn props_table(lua: &Lua, props: &[(String, Prop)]) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, prop) in props {
        match prop {
            Prop::Bool(b) => table.set(name.as_str(), *b)?,
            Prop::Number(n) => table.set(name.as_str(), *n)?,
            Prop::Text(t) => table.set(name.as_str(), t.as_str())?,
            Prop::Color([r, g, b, _]) => table.set(name.as_str(), u32::from_be_bytes([0, *r, *g, *b]))?,
            Prop::File(f) => table.set(name.as_str(), f.to_string_lossy().as_ref())?,
            Prop::Object(id) => table.set(name.as_str(), *id)?,
            Prop::Class(_) => {}
        }
    }
    Ok(table)
}

fn blocker_code(b: Option<Blocker>) -> u8 {
    match b {
        None => 0,
        Some(Blocker::World) => 1,
        Some(Blocker::Solid(_)) => 2,
        Some(Blocker::Actor(_)) => 3,
    }
}

pub(super) fn register(r: &Registrar, scripted: &Rc<Cell<bool>>) -> mlua::Result<()> {
    let id = SolidId::from_number;

    let flag = scripted.clone();
    r.add_free("solids_scripted", move |_, ()| Ok(flag.set(true)))?;

    r.add("solid_add", |w, (x, y, width, height): (f32, f32, f32, f32)| {
        let pos = IVec2::new(x.round() as i32, y.round() as i32);
        let size = UVec2::new(width.round().max(0.0) as u32, height.round().max(0.0) as u32);
        Ok(match w.world.solids.add_box(pos, size) {
            Ok(made) => (Some(made.to_number()), None),
            Err(e) => (None, Some(e.to_string())),
        })
    })?;
    r.add("solid_remove", move |w, n: f64| Ok(w.world.solids.remove(id(n))))?;
    r.add("solid_alive", move |w, n: f64| Ok(w.world.solids.get(id(n)).is_some()))?;

    // Each read gives nil first for a solid that is gone.
    r.add("solid_pos", move |w, n: f64| {
        let s = w.world.solids.get(id(n));
        Ok((s.map(|s| s.pos.x), s.map_or(0, |s| s.pos.y)))
    })?;
    r.add("solid_size", move |w, n: f64| {
        let s = w.world.solids.get(id(n));
        Ok((s.map(|s| s.size.x), s.map_or(0, |s| s.size.y)))
    })?;
    r.add("solid_vel", move |w, n: f64| {
        let s = w.world.solids.get(id(n));
        Ok((s.map(|s| s.vel.x), s.map_or(0.0, |s| s.vel.y)))
    })?;
    r.add("solid_set_vel", move |w, (n, x, y): (f64, f32, f32)| {
        let solids = &mut w.world.solids;
        Ok(solids.get(id(n)).is_some().then(|| solids.set_velocity(id(n), Vec2::new(x, y))))
    })?;
    r.add("solid_blocked", move |w, n: f64| {
        let s = w.world.solids.get(id(n));
        Ok((s.map(|s| blocker_code(s.blocked_x)), s.map_or(0, |s| blocker_code(s.blocked_y))))
    })?;
    r.add("solid_pixels", move |w, n: f64| Ok(w.world.solids.get(id(n)).map(|s| s.pixels)))?;
    r.add("solid_steps", move |w, n: f64| Ok(w.world.solids.get(id(n)).map(|s| s.time.steps)))?;
    r.add("solid_layer", move |w, n: f64| Ok(w.world.solids.get(id(n)).map(|s| s.layer)))?;
    r.add("solid_set_layer", move |w, (n, layer): (f64, f64)| Ok(w.world.solids.set_layer(id(n), layer.clamp(0.0, 255.0) as u8)))?;
    r.add("solid_color", move |w, n: f64| Ok(w.world.solids.get(id(n)).map(|s| u32::from_be_bytes([0, s.color[0], s.color[1], s.color[2]]))))?;
    r.add("solid_set_color", move |w, (n, rgb): (f64, u32)| {
        let [_, r, g, b] = rgb.to_be_bytes();
        Ok(w.world.solids.set_color(id(n), [r, g, b]))
    })
}
