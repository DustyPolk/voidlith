//! World Save DTOs and capture, validation, and restore logic for Luau [`Scripts`].
//!
//! The pure-data DTO structs compile even without the `lua` feature so [`crate::save::CpuSave`]
//! can deserialize saves produced by a Lua-enabled build.

use serde::{Deserialize, Serialize};

/// World Save DTO for Luau actor and Moving Solid script state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptsSave {
    pub next_order: u32,
    /// Per-behaviour ordered var slot names (`""` for loose actor vars).
    pub var_layouts: Vec<(String, Vec<String>)>,
    pub actors: Vec<ScriptActorSave>,
    /// Left out when empty, so that a world with no scripted solid saves what format 5 did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solids: Vec<ScriptSolidSave>,
}

impl ScriptsSave {
    /// Approximate in-memory footprint in bytes.
    pub fn approx_bytes(&self) -> usize {
        self.actors.len() * std::mem::size_of::<ScriptActorSave>()
            + self.solids.iter().map(|d| std::mem::size_of::<ScriptSolidSave>() + d.props.len() * std::mem::size_of::<(String, ScriptPropSave)>()).sum::<usize>()
            + self.actors.iter().map(|a| a.vars.len() * std::mem::size_of::<(String, ScriptVarSave)>()).sum::<usize>()
    }
}

/// One scripted Moving Solid: its handle, its behaviour and its `self.props`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptSolidSave {
    pub slot: u32,
    pub generation: u32,
    pub behaviour: String,
    pub broken: bool,
    pub props: Vec<(String, ScriptPropSave)>,
}

/// World Save DTO for one Moving Solid script property value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ScriptPropSave {
    Number(f64),
    Bool(bool),
    Vector([f32; 3]),
    Text(String),
}

/// World Save DTO for one scripted actor's behaviour binding, run order, and `vars`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptActorSave {
    pub slot: u32,
    pub generation: u32,
    /// Empty string for an actor that has loose `vars` without a behaviour.
    pub behaviour: String,
    pub order: u32,
    pub broken: bool,
    pub vars: Vec<(String, ScriptVarSave)>,
}

/// World Save DTO for one actor script variable value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ScriptVarSave {
    Number(f64),
    Bool(bool),
    Vector([f32; 3]),
    Actor(u32, u32),
}

#[cfg(feature = "lua")]
mod imp {
    use super::{ScriptActorSave, ScriptPropSave, ScriptSolidSave, ScriptVarSave, ScriptsSave};
    use crate::actors::{ActorId, Actors};
    use crate::script::{Scripts, mirror};
    use crate::solids::{MovingSolids, SolidId};
    use mlua::Value;
    use std::collections::{HashMap, HashSet};

    impl Scripts {
        /// Captures all Lua behaviour bindings, run order, per-actor `vars`, and scripted Moving
        /// Solids for a World Save. Returns `Ok(None)` when no script state is in use.
        pub fn to_save(&self, actors: &Actors, solids: &MovingSolids) -> Result<Option<ScriptsSave>, String> {
            use mirror::vars;
            self.pack_vars();
            let saved_solids = self.export_solid_scripts(solids)?;
            if !self.mirror.vars_in_use() {
                return Ok((!saved_solids.is_empty()).then(|| ScriptsSave { solids: saved_solids, ..Default::default() }));
            }
            let (behaviour_names, var_layouts) = self.read_schema()?;
            let mut raw = Vec::new();
            self.mirror.save_vars(actors, &mut raw);
            let u32_at = |slice: &[u8], o: usize| u32::from_le_bytes(slice[o..o + 4].try_into().unwrap());
            let f32_at = |slice: &[u8], o: usize| f32::from_le_bytes(slice[o..o + 4].try_into().unwrap());
            let f64_at = |slice: &[u8], o: usize| f64::from_le_bytes(slice[o..o + 8].try_into().unwrap());
            let next_order = u32_at(&raw, vars::HEAD_ORDER);
            let mut saved_actors = Vec::new();
            for i in 0..actors.high_water() {
                let row_gen = actors.row(i).generation();
                if row_gen == crate::actors::Row::FREE {
                    continue;
                }
                let block = &raw[vars::HEAD + i * vars::BLOCK..vars::HEAD + (i + 1) * vars::BLOCK];
                if u32_at(block, vars::BLOCK_GEN) != row_gen {
                    continue;
                }
                let beh_num = u32_at(block, vars::BLOCK_BEHAVIOUR) as usize;
                let behaviour = if beh_num == 0 {
                    String::new()
                } else {
                    behaviour_names
                        .get(beh_num - 1)
                        .cloned()
                        .ok_or_else(|| format!("actor slot {i} references unknown behaviour index {beh_num}"))?
                };
                let order = u32_at(block, vars::BLOCK_ORDER);
                let broken = u32_at(block, vars::BLOCK_BROKEN) != 0;
                let mut actor_vars = Vec::new();
                if let Some((_, keys)) = var_layouts.iter().find(|(n, _)| n == &behaviour) {
                    for (slot_idx, key) in keys.iter().enumerate() {
                        let o = vars::BLOCK_VALUES + slot_idx * vars::SLOT;
                        let val = match block[o + vars::VAL_TAG] {
                            0 => continue,
                            vars::TAG_NUMBER => ScriptVarSave::Number(f64_at(block, o + vars::VAL_NUMBER)),
                            vars::TAG_BOOLEAN => ScriptVarSave::Bool(u32_at(block, o + vars::VAL_BOOL) != 0),
                            vars::TAG_VECTOR => ScriptVarSave::Vector([
                                f32_at(block, o + vars::VAL_VEC_X),
                                f32_at(block, o + vars::VAL_VEC_Y),
                                f32_at(block, o + vars::VAL_VEC_Z),
                            ]),
                            vars::TAG_ACTOR => {
                                let id = ActorId::from_number(f64_at(block, o + vars::VAL_ACTOR));
                                ScriptVarSave::Actor(id.index() as u32, id.generation())
                            }
                            _ => continue,
                        };
                        actor_vars.push((key.clone(), val));
                    }
                }
                saved_actors.push(ScriptActorSave { slot: i as u32, generation: row_gen, behaviour, order, broken, vars: actor_vars });
            }
            let mut saved = Some(ScriptsSave { next_order, var_layouts, actors: saved_actors, solids: saved_solids });
            self.rust.borrow().to_save(actors, &mut saved, Some(next_order));
            Ok(saved)
        }

        /// A prop that is not a number, boolean, vector or text is reported and not saved, as a var of an actor is.
        fn export_solid_scripts(&self, solids: &MovingSolids) -> Result<Vec<ScriptSolidSave>, String> {
            if !self.solid_scripts.get() {
                return Ok(Vec::new());
            }
            let list: mlua::Table = self.export_solids.call(()).map_err(|e| format!("export_solids: {e}"))?;
            let mut saved = Vec::new();
            for entry in list.sequence_values::<mlua::Table>() {
                let entry = entry.map_err(|e| e.to_string())?;
                let id = SolidId::from_number(entry.raw_get("id").map_err(|e| e.to_string())?);
                if solids.get(id).is_none() {
                    continue;
                }
                let behaviour: String = entry.raw_get("_name").map_err(|e| e.to_string())?;
                let props: mlua::Table = entry.raw_get("props").map_err(|e| e.to_string())?;
                let mut kept = Vec::new();
                for pair in props.pairs::<String, Value>() {
                    let (key, value) = pair.map_err(|e| e.to_string())?;
                    let value = match value {
                        Value::Number(n) => ScriptPropSave::Number(n),
                        Value::Integer(n) => ScriptPropSave::Number(n as f64),
                        Value::Boolean(b) => ScriptPropSave::Bool(b),
                        Value::Vector(v) => ScriptPropSave::Vector([v.x(), v.y(), v.z()]),
                        Value::String(t) => ScriptPropSave::Text(t.to_string_lossy().to_string()),
                        other => {
                            self.report(format!("{behaviour}: props hold numbers, booleans, vectors and text; '{key}' holds a {} and is not saved", other.type_name()));
                            continue;
                        }
                    };
                    kept.push((key, value));
                }
                kept.sort_by(|a, b| a.0.cmp(&b.0));
                saved.push(ScriptSolidSave {
                    slot: u32::from(id.index()),
                    generation: id.generation(),
                    behaviour,
                    broken: entry.raw_get("_broken").map_err(|e| e.to_string())?,
                    props: kept,
                });
            }
            Ok(saved)
        }

        /// Makes `saved` the only scripts bound to Moving Solids, after a load put the solids back.
        pub fn restore_solids(&self, saved: &[ScriptSolidSave]) {
            if saved.is_empty() && !self.solid_scripts.get() {
                return;
            }
            let build = || -> mlua::Result<mlua::Table> {
                let list = self.lua.create_table_with_capacity(saved.len(), 0)?;
                for s in saved {
                    let entry = self.lua.create_table()?;
                    entry.raw_set("id", SolidId::from_parts(s.slot as u16, s.generation).to_number())?;
                    entry.raw_set("name", s.behaviour.as_str())?;
                    entry.raw_set("broken", s.broken)?;
                    let props = self.lua.create_table()?;
                    for (key, value) in &s.props {
                        match *value {
                            ScriptPropSave::Number(n) => props.raw_set(key.as_str(), n)?,
                            ScriptPropSave::Bool(b) => props.raw_set(key.as_str(), b)?,
                            ScriptPropSave::Vector([x, y, z]) => props.raw_set(key.as_str(), mlua::Vector::new(x, y, z))?,
                            ScriptPropSave::Text(ref t) => props.raw_set(key.as_str(), t.as_str())?,
                        }
                    }
                    entry.raw_set("props", props)?;
                    list.raw_push(entry)?;
                }
                Ok(list)
            };
            if !saved.is_empty() {
                self.solid_scripts.set(true);
            }
            if let Err(e) = build().and_then(|list| self.restore_solids.call::<()>(list)) {
                self.report(format!("restore_solids: {e}"));
            }
        }

        /// Pre-validates saved Lua state without mutating live state (rule R10).
        pub fn check_save(&self, save: Option<&ScriptsSave>, actor_capacity: usize) -> Result<(), String> {
            let Some(whole) = save else { return Ok(()) };
            let (lua, mine) = self.rust.borrow().split_save(whole);
            self.rust.borrow().check_save(&mine, actor_capacity)?;
            let s = &lua;
            let (_, existing_layouts) = self.read_schema()?;
            let mut key_sets: HashMap<String, HashSet<String>> = existing_layouts
                .into_iter()
                .map(|(beh, keys)| (beh, keys.into_iter().collect()))
                .collect();
            for (beh, keys) in &s.var_layouts {
                if beh.is_empty() || self.has_behaviour(beh) {
                    let set = key_sets.entry(beh.clone()).or_default();
                    for k in keys {
                        set.insert(k.clone());
                    }
                }
            }
            for solid in &s.solids {
                if solid.slot > u32::from(u16::MAX) {
                    return Err(format!("world save script solid slot {} is not a Moving Solid slot", solid.slot));
                }
                if !self.has_behaviour(&solid.behaviour) {
                    return Err(format!("world save references missing Lua behaviour '{}'", solid.behaviour));
                }
            }
            for a in &s.actors {
                if a.slot as usize >= actor_capacity {
                    return Err(format!("world save script actor slot {} exceeds actor pool capacity {}", a.slot, actor_capacity));
                }
                if !a.behaviour.is_empty() && !self.has_behaviour(&a.behaviour) {
                    return Err(format!("world save references missing Lua behaviour '{}'", a.behaviour));
                }
                let set = key_sets.entry(a.behaviour.clone()).or_default();
                for (k, _) in &a.vars {
                    set.insert(k.clone());
                }
            }
            for (beh, keys) in &key_sets {
                if keys.len() > mirror::vars::MAX_VARS {
                    return Err(format!(
                        "world save requires {} vars on behaviour '{}' (max {})",
                        keys.len(),
                        beh,
                        mirror::vars::MAX_VARS
                    ));
                }
            }
            Ok(())
        }

        /// Pre-builds the raw Lua vars mirror buffer before any live engine or `Game` state is
        /// mutated (rule R10). Returns `Ok(None)` when `save` is `None` or has no actor vars.
        pub fn prepare_load(&self, save: Option<&ScriptsSave>, high_water: usize) -> Result<Option<Vec<u8>>, String> {
            use mirror::vars;
            let Some(whole) = save else {
                return Ok(None);
            };
            let lua = self.rust.borrow().split_save(whole).0;
            let s = &lua;
            if s.actors.is_empty() && s.var_layouts.is_empty() && s.next_order == 0 {
                return Ok(None);
            }
            // Collect per-behaviour ordered var key lists (saved schema order first, plus any extra keys from actors).
            let mut combined: HashMap<&str, Vec<&str>> = HashMap::new();
            for (beh, keys) in &s.var_layouts {
                if beh.is_empty() || self.has_behaviour(beh) {
                    let entry = combined.entry(beh.as_str()).or_default();
                    for k in keys {
                        if !entry.contains(&k.as_str()) {
                            entry.push(k.as_str());
                        }
                    }
                }
            }
            for a in &s.actors {
                let entry = combined.entry(a.behaviour.as_str()).or_default();
                for (k, _) in &a.vars {
                    if !entry.contains(&k.as_str()) {
                        entry.push(k.as_str());
                    }
                }
            }
            let layouts_tbl = self.lua.create_table().map_err(|e| e.to_string())?;
            for (beh, keys) in &combined {
                let list = self.lua.create_table().map_err(|e| e.to_string())?;
                for (idx, &k) in keys.iter().enumerate() {
                    list.raw_set(idx + 1, k).map_err(|e| e.to_string())?;
                }
                layouts_tbl.set(*beh, list).map_err(|e| e.to_string())?;
            }
            let (beh_nums_tbl, offsets_tbl): (mlua::Table, mlua::Table) = self
                .import_var_layouts
                .call(layouts_tbl)
                .map_err(|e| format!("import_var_layouts: {e}"))?;

            let mut buf = vec![0u8; vars::HEAD + high_water * vars::BLOCK];
            buf[vars::HEAD_ORDER..vars::HEAD_ORDER + 4].copy_from_slice(&s.next_order.to_le_bytes());
            buf[vars::HEAD_IN_USE..vars::HEAD_IN_USE + 4].copy_from_slice(&1u32.to_le_bytes());
            for a in &s.actors {
                let slot = a.slot as usize;
                if slot >= high_water {
                    continue;
                }
                let beh_num: u32 = if a.behaviour.is_empty() {
                    0
                } else {
                    beh_nums_tbl
                        .get::<u32>(a.behaviour.as_str())
                        .map_err(|e| format!("missing behaviour '{}': {e}", a.behaviour))?
                };
                let var_offsets: mlua::Table = offsets_tbl
                    .get(a.behaviour.as_str())
                    .map_err(|e| format!("missing var layout for '{}': {e}", a.behaviour))?;
                let o = vars::HEAD + slot * vars::BLOCK;
                buf[o + vars::BLOCK_GEN..o + vars::BLOCK_GEN + 4].copy_from_slice(&a.generation.to_le_bytes());
                buf[o + vars::BLOCK_BEHAVIOUR..o + vars::BLOCK_BEHAVIOUR + 4].copy_from_slice(&beh_num.to_le_bytes());
                buf[o + vars::BLOCK_ORDER..o + vars::BLOCK_ORDER + 4].copy_from_slice(&a.order.to_le_bytes());
                buf[o + vars::BLOCK_BROKEN..o + vars::BLOCK_BROKEN + 4].copy_from_slice(&(u32::from(a.broken)).to_le_bytes());
                for (key, val) in &a.vars {
                    let at: usize = var_offsets.get(key.as_str()).map_err(|e| format!("var '{key}' offset: {e}"))?;
                    let p = o + at;
                    match *val {
                        ScriptVarSave::Number(n) => {
                            buf[p + vars::VAL_TAG] = vars::TAG_NUMBER;
                            buf[p + vars::VAL_NUMBER..p + vars::VAL_NUMBER + 8].copy_from_slice(&n.to_le_bytes());
                        }
                        ScriptVarSave::Bool(b) => {
                            buf[p + vars::VAL_TAG..p + vars::VAL_TAG + 4].copy_from_slice(&(vars::TAG_BOOLEAN as u32).to_le_bytes());
                            buf[p + vars::VAL_BOOL..p + vars::VAL_BOOL + 4].copy_from_slice(&(u32::from(b)).to_le_bytes());
                        }
                        ScriptVarSave::Vector([x, y, z]) => {
                            buf[p + vars::VAL_TAG..p + vars::VAL_TAG + 4].copy_from_slice(&(vars::TAG_VECTOR as u32).to_le_bytes());
                            buf[p + vars::VAL_VEC_X..p + vars::VAL_VEC_X + 4].copy_from_slice(&x.to_le_bytes());
                            buf[p + vars::VAL_VEC_Y..p + vars::VAL_VEC_Y + 4].copy_from_slice(&y.to_le_bytes());
                            buf[p + vars::VAL_VEC_Z..p + vars::VAL_VEC_Z + 4].copy_from_slice(&z.to_le_bytes());
                        }
                        ScriptVarSave::Actor(idx, generation) => {
                            let num = ActorId::from_parts(idx, generation).to_number();
                            buf[p + vars::VAL_TAG] = vars::TAG_ACTOR;
                            buf[p + vars::VAL_ACTOR..p + vars::VAL_ACTOR + 8].copy_from_slice(&num.to_le_bytes());
                        }
                    }
                }
            }
            Ok(Some(buf))
        }

        /// Commits a pre-validated Lua vars buffer built by [`Self::prepare_load`] after
        /// actors have been restored.
        pub fn commit_load(&mut self, actors: &Actors, prepared: Option<&[u8]>, rows_before: usize) {
            self.commit_load_with(actors, prepared, rows_before, None);
        }

        /// `commit_load`, and the Rust actors of `save` put back too.
        pub(crate) fn commit_load_with(&mut self, actors: &Actors, prepared: Option<&[u8]>, rows_before: usize, save: Option<&ScriptsSave>) {
            self.rust.borrow_mut().load_scripts_save(actors, save, false);
            let bytes = prepared.unwrap_or(&[]);
            if self.mirror.restore_vars(actors, bytes, rows_before)
                && let Err(e) = self.restore.call::<()>(actors.high_water())
            {
                self.report(format!("restore: {e}"));
            }
        }
    }
}
