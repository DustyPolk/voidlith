//! Reading a Tiled `.world` file as data (SPEC 8.8): which maps it places, and where.

use super::pattern::Pattern;
use glam::Vec2;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A Tiled `.world` file read as data (`TiledWorld::read`).
#[derive(Clone, Debug, PartialEq)]
pub struct TiledWorld {
    pub path: PathBuf,
    /// The maps it places: those listed under `maps`, in file order, then those a pattern
    /// matches, in file-name order.
    pub maps: Vec<WorldMap>,
    /// Tiled's `onlyShowAdjacentMaps`, read and not yet used.
    pub adjacent_only: bool,
}

/// One map of a `.world` file.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldMap {
    /// The map's file: the entry's `fileName`, joined to the `.world` file's folder.
    pub path: PathBuf,
    /// Where the map's cell (0, 0) lies in the world, in pixels: the entry's `x` and `y`.
    pub pos: Vec2,
    /// The map's size in pixels when the world says it: a listed map's `width` and `height`
    /// (both or neither), or a pattern's `mapWidth` and `mapHeight`.
    pub size: Option<Vec2>,
}

/// One entry of a `.world` file's `patterns`: the maps whose file name `regexp` matches, each
/// at `capture * multiplier + offset`.
struct WorldPattern {
    regexp: Pattern,
    multiplier: Vec2,
    offset: Vec2,
    /// The size of each map it places. Tiled defaults it to `multiplier` without its sign.
    map_size: Vec2,
}

impl WorldPattern {
    fn read(entry: &Value) -> Result<WorldPattern, String> {
        let source = entry.get("regexp").and_then(Value::as_str).ok_or("a pattern has no 'regexp'")?;
        let num = |key: &str| entry.get(key).and_then(Value::as_f64).map(|v| v as f32);
        let multiplier = Vec2::new(num("multiplierX").unwrap_or(1.0), num("multiplierY").unwrap_or(1.0));
        let offset = Vec2::new(num("offsetX").unwrap_or(0.0), num("offsetY").unwrap_or(0.0));
        let map_size = Vec2::new(num("mapWidth").unwrap_or(multiplier.x.abs()), num("mapHeight").unwrap_or(multiplier.y.abs()));
        let zero = [("multiplierX", multiplier.x), ("multiplierY", multiplier.y)].into_iter().filter(|&(_, v)| v == 0.0);
        let empty = [("mapWidth", map_size.x), ("mapHeight", map_size.y)].into_iter().filter(|&(_, v)| v <= 0.0);
        if let Some((key, value)) = zero.chain(empty).next() {
            return Err(format!("pattern '{source}' has a {key} of {value}"));
        }
        Ok(WorldPattern { regexp: Pattern::new(source)?, multiplier, offset, map_size })
    }

    fn place(&self, name: &str) -> Option<Result<Vec2, String>> {
        let captures = self.regexp.captures(name)?;
        let number = |text: &str| text.parse::<i32>().map_err(|_| format!("'{name}' matches a pattern but '{text}' is not a whole number"));
        Some(number(captures[0]).and_then(|x| Ok(Vec2::new(x as f32, number(captures[1])? as f32) * self.multiplier + self.offset)))
    }
}

impl TiledWorld {
    /// Reads a `.world` file. An error names the file. A world that places maps by `patterns`
    /// lists the file's folder for the names they match.
    pub fn read(path: impl AsRef<Path>) -> Result<TiledWorld, String> {
        let path = path.as_ref();
        let text = crate::files::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(path, &text)
    }

    /// Parses the `.world` text `text` as if it lived at `path` (joining each map's `fileName`
    /// to `path`'s folder, and listing that folder for `patterns`), so a world file can be
    /// validated before writing it to disk. A world with no patterns lists no folder.
    pub fn parse(path: impl AsRef<Path>, text: &str) -> Result<TiledWorld, String> {
        let path = path.as_ref();
        let err = |m: String| format!("{}: {m}", path.display());
        let world: Value = serde_json::from_str(text).map_err(|e| err(e.to_string()))?;
        let dir = path.parent().unwrap_or(Path::new(""));
        let mut maps = Vec::new();
        for entry in world.get("maps").and_then(Value::as_array).into_iter().flatten() {
            let file = entry.get("fileName").and_then(Value::as_str).filter(|f| !f.is_empty()).ok_or_else(|| err("a map has no 'fileName'".into()))?;
            let at = |key: &str| entry.get(key).and_then(Value::as_f64).map(|v| v as f32);
            let size = at("width").zip(at("height")).map(|(w, h)| Vec2::new(w, h));
            maps.push(WorldMap { path: dir.join(file), pos: Vec2::new(at("x").unwrap_or(0.0), at("y").unwrap_or(0.0)), size });
        }
        let patterns = world
            .get("patterns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|entry| WorldPattern::read(entry).map_err(err))
            .collect::<Result<Vec<_>, _>>()?;
        if !patterns.is_empty() {
            let mut placed: HashSet<PathBuf> = maps.iter().map(|m| crate::files::canonical(&m.path)).collect();
            for name in crate::files::list_dir(dir) {
                for pattern in &patterns {
                    let Some(pos) = pattern.place(&name) else { continue };
                    let file = dir.join(&name);
                    if placed.insert(crate::files::canonical(&file)) {
                        maps.push(WorldMap { path: file, pos: pos.map_err(err)?, size: Some(pattern.map_size) });
                    }
                    break;
                }
            }
        }
        if maps.is_empty() {
            let shown = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
            let searched = if patterns.is_empty() { String::new() } else { format!(" (no file in '{}' matches a pattern)", shown.display()) };
            return Err(err(format!("the world places no map{searched}")));
        }
        let adjacent_only = world.get("onlyShowAdjacentMaps").and_then(Value::as_bool).unwrap_or(false);
        Ok(TiledWorld { path: path.to_path_buf(), maps, adjacent_only })
    }
}
