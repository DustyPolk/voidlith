//! Custom materials a script makes (SPEC 10.3, 14.3): up to `MAX_SCRIPT_MATERIALS` slots, each
//! a WGSL source and a 256-byte uniform block the script animates.

use crate::sim::StateHash;
#[cfg(feature = "save")]
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How many slots a world holds.
pub const MAX_SCRIPT_MATERIALS: usize = 16;
/// How many floats a slot's uniform block holds: 256 bytes.
pub const MATERIAL_FLOATS: usize = 64;
/// What the state hash writes before the slots, while there are any.
const SLOTS_TAG: u8 = 0x6d;

/// Where a slot's WGSL comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaterialSource {
    /// A file, which the renderer reads again when it is saved.
    Path(Arc<str>),
    /// A text the script holds, under a name that stands for it in messages.
    Wgsl { name: Arc<str>, source: Arc<str> },
}

/// One slot: where its shader is from and the uniform block its `Params` struct reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptMaterial {
    pub source: MaterialSource,
    pub uniform: [f32; MATERIAL_FLOATS],
}

/// The materials a world's scripts made. Empty in a game whose scripts make none, which then
/// hashes and saves nothing for them.
#[derive(Debug, Default, PartialEq)]
pub struct ScriptMaterials {
    slots: Vec<ScriptMaterial>,
}

impl Clone for ScriptMaterials {
    fn clone(&self) -> Self {
        Self { slots: self.slots.clone() }
    }

    /// Reuses the slots' storage, so recording a snapshot allocates nothing once it has held as many.
    fn clone_from(&mut self, from: &Self) {
        self.slots.clone_from(&from.slots);
    }
}

/// Why `path` cannot name a shader file: it must lie under the game's folder.
fn check_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("a material needs a file path".into());
    }
    let p = std::path::Path::new(path);
    if p.is_absolute() || path.starts_with(['/', '\\']) || p.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_))) {
        return Err(format!("material path '{path}' must be a relative path inside the game's folder, with no '..'"));
    }
    Ok(())
}

/// Why `text` cannot be a script's shader: an `#include` line in it names a file the way
/// `check_path` refuses. The renderer holds every file those files include to the same
/// folder when it reads them (SPEC 10.3).
fn check_includes(text: &str) -> Result<(), String> {
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("#include") else { continue };
        let Some((target, _)) = rest.trim_start().strip_prefix('"').and_then(|q| q.split_once('"')) else { continue };
        check_path(target).map_err(|_| format!("#include \"{target}\" must name a relative path inside the game's folder, with no '..'"))?;
    }
    Ok(())
}

impl ScriptMaterials {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn get(&self, slot: u8) -> Option<&ScriptMaterial> {
        self.slots.get(slot as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ScriptMaterial> {
        self.slots.iter()
    }

    /// The slot for the file at `path`: the one already made for it, or a new one.
    pub fn load(&mut self, path: &str) -> Result<u8, String> {
        check_path(path)?;
        if let Some(i) = self.slots.iter().position(|m| matches!(&m.source, MaterialSource::Path(p) if &**p == path)) {
            return Ok(i as u8);
        }
        self.push(MaterialSource::Path(path.into()), path)
    }

    /// The slot named `name`, holding `source`: the one already made under that name, or a new
    /// one. A name made again with other text keeps its slot and takes the new text, which the
    /// renderer compiles in its place.
    pub fn wgsl(&mut self, name: &str, source: &str) -> Result<u8, String> {
        if name.is_empty() {
            return Err("a material made from WGSL needs a name".into());
        }
        let found = self.slots.iter().position(|m| matches!(&m.source, MaterialSource::Wgsl { name: n, .. } if &**n == name));
        if let Some(i) = found
            && let MaterialSource::Wgsl { source: old, .. } = &self.slots[i].source
            && **old == *source
        {
            return Ok(i as u8);
        }
        check_includes(source).map_err(|e| format!("material '{name}' refused: {e}"))?;
        match found {
            Some(i) => {
                if let MaterialSource::Wgsl { source: old, .. } = &mut self.slots[i].source {
                    *old = source.into();
                }
                Ok(i as u8)
            }
            None => self.push(MaterialSource::Wgsl { name: name.into(), source: source.into() }, name),
        }
    }

    fn push(&mut self, source: MaterialSource, key: &str) -> Result<u8, String> {
        if self.slots.len() == MAX_SCRIPT_MATERIALS {
            return Err(format!(
                "material '{key}' refused: a game holds at most {MAX_SCRIPT_MATERIALS} script materials, and the renderer's {MAX_SCRIPT_MATERIALS} custom materials are shared with the ones made in Rust"
            ));
        }
        self.slots.push(ScriptMaterial { source, uniform: [0.0; MATERIAL_FLOATS] });
        Ok((self.slots.len() - 1) as u8)
    }

    /// Checks a write of `values` from `offset` into `slot` without making it.
    pub fn check(&self, slot: u8, offset: usize, values: &[f32]) -> Result<(), String> {
        if self.slots.get(slot as usize).is_none() {
            return Err(format!("there is no material {slot}: {} made", self.slots.len()));
        }
        if offset.saturating_add(values.len()) > MATERIAL_FLOATS {
            return Err(format!("a material's block holds {MATERIAL_FLOATS} numbers: {} from number {offset} goes past it", values.len()));
        }
        if values.iter().any(|v| !v.is_finite()) {
            return Err("a material's numbers must be finite".into());
        }
        Ok(())
    }

    /// Writes `values` into slot `slot`'s block from float number `offset`. Allocates nothing.
    pub fn set(&mut self, slot: u8, offset: usize, values: &[f32]) -> Result<(), String> {
        self.check(slot, offset, values)?;
        self.slots[slot as usize].uniform[offset..offset + values.len()].copy_from_slice(values);
        Ok(())
    }

    /// Adds the slots to a state hash: nothing while there are none.
    pub fn hash_into(&self, hash: &mut StateHash) {
        if self.slots.is_empty() {
            return;
        }
        hash.write_pod(&[SLOTS_TAG, self.slots.len() as u8]);
        for m in &self.slots {
            match &m.source {
                MaterialSource::Path(p) => {
                    hash.write_pod(&[0_u8]);
                    hash.write_pod(&(p.len() as u32));
                    hash.write(p.as_bytes());
                }
                MaterialSource::Wgsl { name, source } => {
                    hash.write_pod(&[1_u8]);
                    hash.write_pod(&(name.len() as u32));
                    hash.write(name.as_bytes());
                    hash.write_pod(&(source.len() as u32));
                    hash.write(source.as_bytes());
                }
            }
            hash.write(bytemuck::cast_slice(&m.uniform));
        }
    }
}

/// World Save DTO for one slot.
#[cfg(feature = "save")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptMaterialSave {
    pub path: Option<String>,
    pub name: Option<String>,
    pub source: Option<String>,
    pub uniform: Vec<f32>,
}

#[cfg(feature = "save")]
impl ScriptMaterials {
    pub fn to_save(&self) -> Vec<ScriptMaterialSave> {
        self.slots
            .iter()
            .map(|m| {
                let (path, name, source) = match &m.source {
                    MaterialSource::Path(p) => (Some(p.to_string()), None, None),
                    MaterialSource::Wgsl { name, source } => (None, Some(name.to_string()), Some(source.to_string())),
                };
                ScriptMaterialSave { path, name, source, uniform: m.uniform.to_vec() }
            })
            .collect()
    }

    pub fn check_save(save: &[ScriptMaterialSave]) -> Result<(), String> {
        if save.len() > MAX_SCRIPT_MATERIALS {
            return Err(format!("the save holds {} script materials, and a world holds at most {MAX_SCRIPT_MATERIALS}", save.len()));
        }
        for (i, m) in save.iter().enumerate() {
            let named = match (&m.path, &m.name, &m.source) {
                (Some(p), None, None) => check_path(p).is_ok(),
                (None, Some(n), Some(text)) => {
                    check_includes(text).map_err(|e| format!("script material {i} in the save refused: {e}"))?;
                    !n.is_empty()
                }
                _ => false,
            };
            if !named {
                return Err(format!("script material {i} in the save has neither a path inside the game's folder nor a name and text"));
            }
            let clash = save[..i].iter().any(|o| match (&o.path, &m.path) {
                (Some(a), Some(b)) => a == b,
                _ => o.path.is_none() && m.path.is_none() && o.name == m.name,
            });
            if clash {
                return Err(format!("script material {i} in the save repeats an earlier one's path or name"));
            }
            if m.uniform.len() != MATERIAL_FLOATS || m.uniform.iter().any(|v| !v.is_finite()) {
                return Err(format!("script material {i} in the save has a block that is not {MATERIAL_FLOATS} finite numbers"));
            }
        }
        Ok(())
    }

    /// Takes a checked save's slots in place of these.
    pub fn load_save(&mut self, save: &[ScriptMaterialSave]) {
        self.slots.clear();
        for m in save {
            let source = match (&m.path, &m.name, &m.source) {
                (Some(p), _, _) => MaterialSource::Path(p.as_str().into()),
                (None, Some(n), Some(s)) => MaterialSource::Wgsl { name: n.as_str().into(), source: s.as_str().into() },
                _ => unreachable!("check_save refuses a material with neither a path nor a name and text"),
            };
            let mut uniform = [0.0; MATERIAL_FLOATS];
            uniform.copy_from_slice(&m.uniform);
            self.slots.push(ScriptMaterial { source, uniform });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn making_the_same_material_again_returns_its_slot() {
        let mut m = ScriptMaterials::default();
        assert_eq!(m.wgsl("glow", "a"), Ok(0));
        assert_eq!(m.load("x.wgsl"), Ok(1));
        assert_eq!(m.wgsl("glow", "a"), Ok(0));
        assert_eq!(m.load("x.wgsl"), Ok(1));
        assert_eq!(m.wgsl("glow", "b"), Ok(0));
        assert_eq!(m.get(0).unwrap().source, MaterialSource::Wgsl { name: "glow".into(), source: "b".into() });
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn a_path_must_stay_inside_the_game_folder() {
        let mut m = ScriptMaterials::default();
        for bad in ["", "/etc/passwd", "../x.wgsl", "a/../../x.wgsl", "\\x.wgsl"] {
            assert!(m.load(bad).is_err(), "{bad}");
        }
        assert!(m.is_empty());
        assert_eq!(m.load("assets/shaders/x.wgsl"), Ok(0));
        for bad in ["#include \"/etc/x.wgsl\"", "  #include \"../x.wgsl\" // up", "fn a() {}\n#include \"a/../../x.wgsl\""] {
            assert!(m.wgsl("inc", bad).unwrap_err().contains("game's folder"), "{bad}");
        }
        assert_eq!(m.wgsl("inc", "#include \"assets/shaders/lib.wgsl\""), Ok(1));
        assert!(m.wgsl("inc", "#include \"/etc/x.wgsl\"").is_err(), "nor in a text given again");
        assert_eq!(m.get(1).unwrap().source, MaterialSource::Wgsl { name: "inc".into(), source: "#include \"assets/shaders/lib.wgsl\"".into() });
    }

    #[test]
    fn clone_from_keeps_the_slots_storage() {
        let mut a = ScriptMaterials::default();
        a.wgsl("a", "x").unwrap();
        a.wgsl("b", "y").unwrap();
        let mut b = a.clone();
        let cap = b.slots.capacity();
        a.set(1, 0, &[3.0]).unwrap();
        b.clone_from(&a);
        assert_eq!(b, a);
        assert_eq!(b.slots.capacity(), cap);
    }

    #[test]
    fn the_seventeenth_is_refused_and_set_checks_its_range() {
        let mut m = ScriptMaterials::default();
        for i in 0..MAX_SCRIPT_MATERIALS {
            assert_eq!(m.wgsl(&format!("m{i}"), ""), Ok(i as u8));
        }
        assert!(m.wgsl("one_more", "").unwrap_err().contains("at most 16"));
        assert!(m.set(0, 62, &[1.0, 2.0, 3.0]).is_err());
        assert!(m.set(0, 0, &[f32::NAN]).is_err());
        assert!(m.set(16, 0, &[1.0]).is_err());
        m.set(3, 62, &[1.0, 2.0]).unwrap();
        assert_eq!(m.get(3).unwrap().uniform[63], 2.0);
    }
}
