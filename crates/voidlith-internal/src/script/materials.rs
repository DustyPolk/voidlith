use super::host::{Name, Registrar, params, rt};
use crate::actors::ActorId;

const CHUNK: usize = 8;

params! {
    struct SetParams {
        slot: u8,
        offset: usize,
        count: usize,
        v0: Option<f32>,
        v1: Option<f32>,
        v2: Option<f32>,
        v3: Option<f32>,
        v4: Option<f32>,
        v5: Option<f32>,
        v6: Option<f32>,
        v7: Option<f32>,
    }
}

pub(super) fn register(r: &Registrar) -> mlua::Result<()> {
    r.add("material_load", |w, path: Name| Ok(slot_or_reason(w.actors.script_materials.load(&path))))?;
    r.add("material_wgsl", |w, (name, source): (Name, Name)| Ok(slot_or_reason(w.actors.script_materials.wgsl(&name, &source))))?;
    r.add_params("material_test", |w, p: SetParams| w.actors.script_materials.check(p.slot, p.offset, &numbers(&p)?[..p.count]).map_err(rt))?;
    r.add_params("material_set", |w, p: SetParams| w.actors.script_materials.set(p.slot, p.offset, &numbers(&p)?[..p.count]).map_err(rt))?;
    r.add("material_of", |w, n: f64| Ok(w.actors.material(ActorId::from_number(n)).map(f64::from)))?;
    r.add("set_material", |w, (n, slot): (f64, Option<u8>)| w.actors.set_material(ActorId::from_number(n), slot).map_err(rt))?;
    Ok(())
}

/// The first `count` numbers of a `material.set` call, at most `CHUNK`.
fn numbers(p: &SetParams) -> mlua::Result<[f32; CHUNK]> {
    if p.count > CHUNK {
        return Err(rt(format!("material.set writes {CHUNK} numbers a call at most")));
    }
    let values = [p.v0, p.v1, p.v2, p.v3, p.v4, p.v5, p.v6, p.v7];
    let mut block = [0.0f32; CHUNK];
    for (out, v) in block.iter_mut().zip(&values[..p.count]) {
        *out = v.ok_or_else(|| rt("material.set takes numbers"))?;
    }
    Ok(block)
}

fn slot_or_reason(made: Result<u8, String>) -> (Option<f64>, Option<String>) {
    match made {
        Ok(slot) => (Some(f64::from(slot)), None),
        Err(why) => (None, Some(why)),
    }
}
