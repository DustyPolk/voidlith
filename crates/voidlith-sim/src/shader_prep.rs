//! Pure-CPU WGSL source preparation shared between `voidlith-gfx` and `voidlith-cli`
//! (SPEC.md sections 10.2–10.4, ADR-0013).
//!
//! Handles `#include` expansion with line-origin mapping, `Params` uniform struct detection,
//! and custom pass / custom material full-source assembly with zero GPU or `wgpu` dependencies.

use crate::stamp::{Stamp, stamp};
use std::path::{Path, PathBuf};

/// A scene buffer (SPEC 9.1) a custom pass can read. Each one it names is bound in its
/// shader as `<name>_tex`, with a helper `<name>_at(scene)` that reads it at an internal pixel.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Buf {
    Albedo,
    Normal,
    Material,
    /// A depth texture: `depth_at` returns one number, 1 where nothing was drawn.
    Depth,
    /// The distance field. Naming it makes the frame work it out, even with lighting off.
    Sdf,
    Light,
    Lit,
    Final,
    /// Camera-aligned previous frame's HDR `lit` (**Frame History**). Readable at every stage;
    /// provides `history_at(scene: vec2i)` (world-locked) and `history_raw_at(scene: vec2i)` (screen-locked).
    History,
}

impl Buf {
    pub const ALL: [Buf; 9] = [Buf::Albedo, Buf::Normal, Buf::Material, Buf::Depth, Buf::Sdf, Buf::Light, Buf::Lit, Buf::Final, Buf::History];

    /// The name the shader knows it by.
    pub fn name(self) -> &'static str {
        match self {
            Buf::Albedo => "albedo",
            Buf::Normal => "normal",
            Buf::Material => "material",
            Buf::Depth => "depth",
            Buf::Sdf => "sdf",
            Buf::Light => "light",
            Buf::Lit => "lit",
            Buf::Final => "final",
            Buf::History => "history",
        }
    }

    /// The `@group(1)` binding slot assigned to this buffer in the custom pass prelude.
    pub fn binding(self) -> u32 {
        4 + self as u32
    }
}

/// A shader's text after its includes, and where each line came from.
pub struct Expanded {
    pub text: String,
    /// For each line of `text`, the file (an index into `names`) and its line there, from 1.
    lines: Vec<(u16, u32)>,
    /// How messages name each file: the shader's own name first, then each include's path.
    names: Vec<String>,
}

impl Expanded {
    /// The shader's name in messages.
    pub fn name(&self) -> &str {
        &self.names[0]
    }

    /// Texts laid end to end, each `(name, text)` followed by a line break, as the engine
    /// joins its own shader files; `label` is the whole's name in messages.
    pub fn joined(label: &str, parts: &[(&str, &str)]) -> Expanded {
        let mut out = Expanded { text: String::new(), lines: Vec::new(), names: vec![label.to_string()] };
        for (i, (name, text)) in parts.iter().enumerate() {
            out.names.push(name.to_string());
            for (at, line) in text.lines().enumerate() {
                out.text.push_str(line);
                out.text.push('\n');
                out.lines.push((i as u16 + 1, at as u32 + 1));
            }
        }
        out
    }

    /// The file and line that line `line` (from 1) of `text` came from, or `None` past the
    /// end of `text`, which is the engine's text after the game's.
    pub fn locate(&self, line: u32) -> Option<(&str, u32)> {
        let &(file, at) = self.lines.get((line as usize).checked_sub(1)?)?;
        Some((&self.names[file as usize], at))
    }
}

/// Replaces the `#include` lines of `source`, which messages call `name`, by the files they
/// name, relative to `dir`. Every file read, or tried, is pushed to `files`, stamped just
/// before it was read, so a save during the read is seen at the next look. An include that
/// cannot be read, or that names no file, is an error that gives the file and line of the
/// `#include`.
pub fn expand(name: &str, source: &str, dir: &Path, own: Option<&Path>, files: &mut Vec<(PathBuf, Stamp)>) -> Result<Expanded, String> {
    expand_inner(name, source, dir, own, false, files)
}

/// Like [`expand`], except `#include` paths (and their transitive includes) must stay inside
/// the working folder.
pub fn expand_confined(name: &str, source: &str, dir: &Path, own: Option<&Path>, files: &mut Vec<(PathBuf, Stamp)>) -> Result<Expanded, String> {
    expand_inner(name, source, dir, own, true, files)
}

fn expand_inner(name: &str, source: &str, dir: &Path, own: Option<&Path>, confined: bool, files: &mut Vec<(PathBuf, Stamp)>) -> Result<Expanded, String> {
    let mut out = Expanded { text: String::with_capacity(source.len()), lines: Vec::new(), names: vec![name.to_string()] };
    let mut seen: Vec<PathBuf> = own.map(identity).into_iter().collect();
    splice(&mut out, &mut seen, files, 0, source, dir, confined)?;
    Ok(out)
}

/// `path` with its `.` and `..` worked out, if it is relative and stays inside the working
/// folder. Links are not followed.
fn inside(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// Reads and `#include`-expands a shader file on disk.
pub fn expand_file(path: &Path) -> Result<Expanded, String> {
    let name = path.display().to_string();
    let source = crate::files::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
    let mut files = Vec::new();
    expand(&name, &source, path.parent().unwrap_or(Path::new("")), Some(path), &mut files)
}

/// What two paths to one file have in common, so a file is included once however it is named.
fn identity(path: &Path) -> PathBuf {
    crate::files::canonical(path)
}

fn splice(out: &mut Expanded, seen: &mut Vec<PathBuf>, files: &mut Vec<(PathBuf, Stamp)>, file: u16, source: &str, dir: &Path, confined: bool) -> Result<(), String> {
    for (i, line) in source.lines().enumerate() {
        let at = i as u32 + 1;
        let Some(rest) = line.trim_start().strip_prefix("#include") else {
            out.text.push_str(line);
            out.text.push('\n');
            out.lines.push((file, at));
            continue;
        };
        let here = || format!("{}:{at}", out.names[file as usize]);
        let target = include_target(rest).ok_or_else(|| format!("{}: #include wants a file name in double quotes", here()))?;
        let path = dir.join(target);
        if confined && inside(&path).is_none() {
            return Err(format!("{}: #include \"{target}\" leads out of the game's folder", here()));
        }
        let id = identity(&path);
        if seen.contains(&id) {
            out.text.push('\n');
            out.lines.push((file, at));
            continue;
        }
        files.push((path.clone(), stamp(&path)));
        let text = crate::files::read_to_string(&path).map_err(|e| format!("{}: cannot include {}: {e}", here(), path.display()))?;
        seen.push(id);
        let index = out.names.len() as u16;
        out.names.push(path.display().to_string());
        splice(out, seen, files, index, &text, path.parent().unwrap_or(Path::new("")), confined)?;
    }
    Ok(())
}

/// The file an `#include` line names, from what follows the word: `"file.wgsl"`, then
/// nothing but space or a `//` comment.
fn include_target(rest: &str) -> Option<&str> {
    if !rest.starts_with([' ', '\t', '"']) {
        return None;
    }
    let quoted = rest.trim_start().strip_prefix('"')?;
    let (target, after) = quoted.split_once('"')?;
    let after = after.trim();
    (!target.is_empty() && (after.is_empty() || after.starts_with("//"))).then_some(target)
}

/// Where a game's shader comes from, kept so it can be read again: its file, or the text the
/// game gave, and each file it read with how that file stood when it was read.
pub struct ShaderSource {
    name: String,
    /// The text the game gave; `None` for a shader read from the file `name`.
    text: Option<String>,
    /// A script's text, whose includes, and theirs, must stay in the game's folder.
    confined: bool,
    watched: Vec<(PathBuf, Stamp)>,
}

impl ShaderSource {
    pub fn file(path: &str) -> ShaderSource {
        ShaderSource { name: path.to_string(), text: None, confined: false, watched: Vec::new() }
    }

    pub fn text(name: &str, text: &str) -> ShaderSource {
        ShaderSource { name: name.to_string(), text: Some(text.to_string()), confined: false, watched: Vec::new() }
    }

    /// A script's text (SPEC 10.3): no file it reaches through `#include` lies outside the
    /// game's folder.
    pub fn script(name: &str, text: &str) -> ShaderSource {
        ShaderSource { confined: true, ..ShaderSource::text(name, text) }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reads the shader and the files it includes, and watches each of them from now, or
    /// says why it cannot. The files it tried are watched even then, so fixing one is seen.
    pub fn read(&mut self) -> Result<Expanded, String> {
        let mut files = Vec::new();
        let result = match &self.text {
            Some(text) => expand_inner(&self.name, text, Path::new(""), None, self.confined, &mut files),
            None => {
                let path = Path::new(&self.name);
                files.push((path.to_path_buf(), stamp(path)));
                match crate::files::read_to_string(path) {
                    Ok(text) => expand_inner(&self.name, &text, path.parent().unwrap_or(Path::new("")), Some(path), self.confined, &mut files),
                    Err(e) => Err(format!("{}: {e}", self.name)),
                }
            }
        };
        self.watched = files;
        result
    }

    /// Whether a file the shader read when last read was saved, made or deleted since.
    pub fn changed(&self) -> bool {
        self.watched.iter().any(|(p, s)| stamp(p) != *s)
    }
}

/// Whether `source` declares the whole identifier `ident` immediately after `keyword`
/// separated by whitespace (for example `"struct"` + `"Params"`, or `"fn"` + `"material"`).
pub fn has_ident_after(source: &str, keyword: &str, ident: &str) -> bool {
    let mut rest = source;
    while let Some(at) = rest.find(keyword) {
        let before_ok = at == 0 || (!rest.as_bytes()[at - 1].is_ascii_alphanumeric() && rest.as_bytes()[at - 1] != b'_');
        let after_raw = &rest[at + keyword.len()..];
        let after = after_raw.trim_start();
        let separated = after.len() < after_raw.len();
        if before_ok
            && separated
            && let Some(tail) = after.strip_prefix(ident)
            && tail.bytes().next().is_none_or(|c| !c.is_ascii_alphanumeric() && c != b'_')
        {
            return true;
        }
        rest = &rest[at + keyword.len()..];
    }
    false
}

/// Whether the game's shader defines `struct Params`, which the prelude then binds as `params`.
pub fn has_params(source: &str) -> bool {
    has_ident_after(source, "struct", "Params")
}

/// Hint appended when a custom pass fails inside the engine prelude.
#[cfg(any(test, feature = "shader-prep"))]
pub const CUSTOM_PASS_HINT: &str = "does the shader define `fn custom(in: PassIn) -> vec4f`?";

/// Hint appended when a custom material fails inside the engine prelude.
#[cfg(any(test, feature = "shader-prep"))]
pub const CUSTOM_MATERIAL_HINT: &str = "does the shader define `fn material(in: MaterialIn) -> MaterialOut`, and no name the sprite or tile shader uses?";

/// Which kind of WGSL file offline validation sees.
#[cfg(any(test, feature = "shader-prep"))]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShaderKind {
    CustomMaterial,
    CustomPass,
    Standalone,
}

/// Classifies an expanded WGSL file by its entry convention (`fn material`, `fn custom`, or standalone).
#[cfg(any(test, feature = "shader-prep"))]
pub fn classify_shader(source: &str) -> ShaderKind {
    if has_ident_after(source, "fn", "material") {
        ShaderKind::CustomMaterial
    } else if has_ident_after(source, "fn", "custom") {
        ShaderKind::CustomPass
    } else {
        ShaderKind::Standalone
    }
}

/// The engine pipeline target a custom material compiles against.
#[cfg(any(test, feature = "shader-prep"))]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MaterialTarget {
    Sprite,
    Tile,
}

#[cfg(any(test, feature = "shader-prep"))]
impl MaterialTarget {
    pub const ALL: [MaterialTarget; 2] = [MaterialTarget::Sprite, MaterialTarget::Tile];

    /// Short human-readable label for diagnostics (`"sprite"` or `"tilemap"`).
    pub fn label(self) -> &'static str {
        match self {
            MaterialTarget::Sprite => "sprite",
            MaterialTarget::Tile => "tilemap",
        }
    }

    /// The engine WGSL file name for this target (`"sprite.wgsl"` or `"tilemap.wgsl"`).
    pub fn shader_file(self) -> &'static str {
        match self {
            MaterialTarget::Sprite => "sprite.wgsl",
            MaterialTarget::Tile => "tilemap.wgsl",
        }
    }
}

/// Engine WGSL slices combined with a custom material shader.
#[cfg(any(test, feature = "shader-prep"))]
#[derive(Copy, Clone)]
pub struct MaterialEngineSources<'a> {
    pub common: &'a str,
    pub material: &'a str,
    pub paint_read: &'a str,
    pub target: &'a str,
}

#[cfg(any(test, feature = "shader-prep"))]
const SPRITE_ENTRY: &str = "
@fragment
fn fs_material(in: VsOut) -> GBuffer {
    return sprite_out(in, material(sprite_in(in)));
}
";

#[cfg(any(test, feature = "shader-prep"))]
const TILE_ENTRY: &str = "
@fragment
fn fs_material(@builtin(position) pos: vec4f) -> GBuffer {
    let t = tile_in(pos);
    return tile_out(t, material(t.m));
}
";

/// What every custom pass shader gets after its own text: the engine's common functions, its
/// bindings, `PassIn`, and the fragment entry point that calls `custom`.
#[cfg(any(test, feature = "shader-prep"))]
pub fn custom_pass_prelude(common: &str, bufs: &[Buf], params: bool) -> String {
    let mut s = String::from(common);
    s.push_str(
        "
// The custom pass prelude (SPEC 10.2).
struct PassInfo {
    size: vec2f,          // the target's size in pixels
    target_origin: vec2f, // target pixel to internal pixel:
    scale: vec2f,         //   (p - target_origin) * scale + scene_origin
    scene_origin: vec2f,
    history_shift: vec2f, // whole-pixel camera delta since previous Frame History capture
    history_valid: f32,   // 1.0 when Frame History holds the previous frame, 0.0 otherwise
    _history_pad: f32,
};
@group(1) @binding(0) var src_tex: texture_2d<f32>;
@group(1) @binding(1) var<uniform> pass_info: PassInfo;
@group(1) @binding(2) var lin: sampler;
",
    );
    if params {
        s.push_str("@group(1) @binding(3) var<uniform> params: Params;\n");
    }
    for b in bufs {
        let (n, i) = (b.name(), b.binding());
        if *b == Buf::Depth {
            s.push_str(&format!("@group(1) @binding({i}) var {n}_tex: texture_depth_2d;\n"));
            s.push_str(&format!("fn {n}_at(scene: vec2f) -> f32 {{ return textureLoad({n}_tex, scene_px(scene), 0); }}\n"));
        } else if *b == Buf::History {
            s.push_str(&format!("@group(1) @binding({i}) var {n}_tex: texture_2d<f32>;\n"));
            s.push_str(
                "fn history_at(scene: vec2i) -> vec4f {\n\
                 \x20   if (pass_info.history_valid < 0.5) { return vec4f(0.0); }\n\
                 \x20   let q = scene + vec2i(pass_info.history_shift);\n\
                 \x20   if (q.x < 0 || q.y < 0 || q.x >= i32(g.internal.x) || q.y >= i32(g.internal.y)) { return vec4f(0.0); }\n\
                 \x20   return textureLoad(history_tex, q, 0);\n\
                 }\n\
                 fn history_raw_at(scene: vec2i) -> vec4f {\n\
                 \x20   if (pass_info.history_valid < 0.5) { return vec4f(0.0); }\n\
                 \x20   if (scene.x < 0 || scene.y < 0 || scene.x >= i32(g.internal.x) || scene.y >= i32(g.internal.y)) { return vec4f(0.0); }\n\
                 \x20   return textureLoad(history_tex, scene, 0);\n\
                 }\n",
            );
        } else {
            s.push_str(&format!("@group(1) @binding({i}) var {n}_tex: texture_2d<f32>;\n"));
            s.push_str(&format!("fn {n}_at(scene: vec2f) -> vec4f {{ return textureLoad({n}_tex, scene_px(scene), 0); }}\n"));
        }
    }
    s.push_str(
        "
struct PassIn {
    pixel: vec2f,  // the centre of this pixel in the target
    uv: vec2f,     // 0 to 1 across the target
    scene: vec2f,  // the same point in the internal image, in pixels
    world: vec2f,  // and in the world
    color: vec4f,  // what the target holds here before this pass
};

// An internal pixel, kept inside the image.
fn scene_px(scene: vec2f) -> vec2i {
    return clamp(vec2i(floor(scene)), vec2i(0), vec2i(g.internal) - 1);
}

// The pass's own picture at a pixel of its target, kept inside it.
fn src_at(p: vec2i) -> vec4f {
    return textureLoad(src_tex, clamp(p, vec2i(0), vec2i(pass_info.size) - 1), 0);
}

@fragment
fn custom_fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    var i: PassIn;
    i.pixel = pos.xy;
    i.uv = pos.xy / pass_info.size;
    i.scene = (pos.xy - pass_info.target_origin) * pass_info.scale + pass_info.scene_origin;
    i.world = i.scene + g.origin;
    i.color = textureLoad(src_tex, vec2i(pos.xy), 0);
    return custom(i);
}
",
    );
    s
}

/// Assembles a complete custom pass WGSL module with the game's source first so line numbers
/// in diagnostics map directly back to `Expanded::locate`.
#[cfg(any(test, feature = "shader-prep"))]
pub fn assemble_custom_pass(source: &str, common: &str, bufs: &[Buf]) -> String {
    format!("{source}\n{}", custom_pass_prelude(common, bufs, has_params(source)))
}

/// Assembles a complete custom material WGSL module for `target` (`sprite.wgsl` or
/// `tilemap.wgsl`) with the game's source first so line numbers map directly back to
/// `Expanded::locate`.
#[cfg(any(test, feature = "shader-prep"))]
pub fn assemble_custom_material(source: &str, target: MaterialTarget, engine: MaterialEngineSources<'_>) -> String {
    let params_binding = if has_params(source) {
        "@group(3) @binding(0) var<uniform> params: Params;\n"
    } else {
        ""
    };
    let entry = match target {
        MaterialTarget::Sprite => SPRITE_ENTRY,
        MaterialTarget::Tile => TILE_ENTRY,
    };
    format!(
        "{source}\n{params_binding}{}\n{}\n{}\n{}\n{entry}",
        engine.common, engine.material, engine.paint_read, engine.target
    )
}

#[cfg(any(test, feature = "shader-prep-embedded"))]
pub const EMBEDDED_COMMON_WGSL: &str = include_str!("../../../shaders/common.wgsl");
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub const EMBEDDED_MATERIAL_WGSL: &str = include_str!("../../../shaders/material.wgsl");
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub const EMBEDDED_PAINT_READ_WGSL: &str = include_str!("../../../shaders/paint_read.wgsl");
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub const EMBEDDED_SPRITE_WGSL: &str = include_str!("../../../shaders/sprite.wgsl");
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub const EMBEDDED_TILEMAP_WGSL: &str = include_str!("../../../shaders/tilemap.wgsl");

/// Real embedded engine WGSL modules for offline custom material validation.
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub fn embedded_material_sources(target: MaterialTarget) -> MaterialEngineSources<'static> {
    MaterialEngineSources {
        common: EMBEDDED_COMMON_WGSL,
        material: EMBEDDED_MATERIAL_WGSL,
        paint_read: EMBEDDED_PAINT_READ_WGSL,
        target: match target {
            MaterialTarget::Sprite => EMBEDDED_SPRITE_WGSL,
            MaterialTarget::Tile => EMBEDDED_TILEMAP_WGSL,
        },
    }
}

/// One prepared WGSL compilation unit produced for offline `naga` validation.
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub struct PreparedShader {
    pub target: &'static str,
    pub hint: Option<&'static str>,
    pub source: String,
}

/// Prepares an expanded WGSL file for offline `naga` validation against the exact same
/// preludes and engine modules that `voidlith-gfx` compiles at runtime.
///
/// Custom material shaders yield two targets (`sprite` and `tilemap`) so symbol collisions
/// against either runtime pipeline are caught offline.
#[cfg(any(test, feature = "shader-prep-embedded"))]
pub fn prepare_wgsl_for_check(expanded: &Expanded) -> Vec<PreparedShader> {
    match classify_shader(&expanded.text) {
        ShaderKind::CustomMaterial => MaterialTarget::ALL
            .into_iter()
            .map(|target| PreparedShader {
                target: target.label(),
                hint: Some(CUSTOM_MATERIAL_HINT),
                source: assemble_custom_material(&expanded.text, target, embedded_material_sources(target)),
            })
            .collect(),
        ShaderKind::CustomPass => vec![PreparedShader {
            target: "custom_pass",
            hint: Some(CUSTOM_PASS_HINT),
            source: assemble_custom_pass(&expanded.text, EMBEDDED_COMMON_WGSL, &Buf::ALL),
        }],
        ShaderKind::Standalone => vec![PreparedShader {
            target: "standalone",
            hint: None,
            source: expanded.text.clone(),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    use std::path::PathBuf;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("voidlith-shader-prep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn validate_wgsl(source: &str) -> Result<(), String> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::default());
        validator.validate(&module).map_err(|e| e.emit_to_string(source))?;
        Ok(())
    }

    #[test]
    fn an_include_is_replaced_by_its_file_and_lines_keep_their_origin() {
        let d = dir("splice");
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::write(d.join("lib/a.wgsl"), "fn a() {}\n#include \"b.wgsl\"\nfn a2() {}\n").unwrap();
        std::fs::write(d.join("lib/b.wgsl"), "fn b() {}\n").unwrap();
        let mut files = Vec::new();
        let e = expand("main.wgsl", "// main\n  #include \"lib/a.wgsl\" // shared\nfn main() {}", &d, None, &mut files).unwrap();
        assert_eq!(e.text, "// main\nfn a() {}\nfn b() {}\nfn a2() {}\nfn main() {}\n");
        assert_eq!(e.locate(1), Some(("main.wgsl", 1)));
        let (file, line) = e.locate(3).unwrap();
        assert!(file.ends_with("b.wgsl") && line == 1, "{file}:{line}");
        let (file, line) = e.locate(4).unwrap();
        assert!(file.ends_with("a.wgsl") && line == 3, "{file}:{line}");
        assert_eq!(e.locate(5), Some(("main.wgsl", 3)));
        assert_eq!(e.locate(6), None);
        assert_eq!(e.locate(0), None);
        assert_eq!(files.len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_is_included_once_and_a_cycle_ends() {
        let d = dir("once");
        std::fs::write(d.join("a.wgsl"), "#include \"b.wgsl\"\nfn a() {}\n").unwrap();
        std::fs::write(d.join("b.wgsl"), "#include \"a.wgsl\"\nfn b() {}\n").unwrap();
        let mut files = Vec::new();
        let e = expand("main", "#include \"a.wgsl\"\n#include \"./b.wgsl\"\n", &d, None, &mut files).unwrap();
        assert_eq!(e.text.matches("fn a()").count(), 1);
        assert_eq!(e.text.matches("fn b()").count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_confined_include_stays_in_the_working_folder() {
        assert_eq!(inside(Path::new("a/./b/../c.wgsl")), Some(PathBuf::from("a/c.wgsl")));
        for out in ["/etc/x.wgsl", "../x.wgsl", "a/../../x.wgsl"] {
            assert_eq!(inside(Path::new(out)), None, "{out}");
        }
        let d = dir("confined");
        std::fs::write(d.join("lib.wgsl"), "fn f() {}\n").unwrap();
        let text = format!("#include \"{}\"\n", d.join("lib.wgsl").display());
        let e = expand_confined("script", &text, Path::new(""), None, &mut Vec::new()).err().unwrap();
        assert!(e.starts_with("script:1: #include") && e.ends_with("leads out of the game's folder"), "{e}");
        assert!(expand("script", &text, Path::new(""), None, &mut Vec::new()).is_ok(), "a game's own text may");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_bad_include_names_its_file_and_line() {
        let d = dir("bad");
        let mut files = Vec::new();
        let missing = expand("m.wgsl", "\n#include \"nope.wgsl\"\n", &d, None, &mut files).err().unwrap();
        assert!(missing.starts_with("m.wgsl:2: cannot include") && missing.contains("nope.wgsl"), "{missing}");
        assert_eq!(files.len(), 1, "the missing file is watched, to see it made");
        for bad in ["#include nope.wgsl", "#include \"\"", "#include \"a\" x", "#includes \"a\""] {
            let e = expand("m.wgsl", bad, &d, None, &mut Vec::new()).err().unwrap();
            assert!(e.contains("m.wgsl:1: #include wants"), "{bad}: {e}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_source_sees_its_files_change() {
        let d = dir("watch");
        let main = d.join("main.wgsl");
        std::fs::write(&main, "#include \"lib.wgsl\"\n").unwrap();
        std::fs::write(d.join("lib.wgsl"), "fn f() {}\n").unwrap();
        let mut s = ShaderSource::file(main.to_str().unwrap());
        assert!(s.read().is_ok());
        assert!(!s.changed());
        std::fs::write(d.join("lib.wgsl"), "fn f() { }\n").unwrap();
        assert!(s.changed(), "an included file's save is seen");
        assert!(s.read().is_ok());
        assert!(!s.changed());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn params_are_found_only_as_a_whole_struct_name() {
        assert!(has_params("struct Params { a: f32 }"));
        assert!(has_params("// x\nstruct   Params{a: f32}"));
        assert!(!has_params("struct ParamsMore { a: f32 }"));
        assert!(!has_params("struct MyParams { a: f32 }"));
        assert!(!has_params("structParams { a: f32 }"));
        assert!(!has_params("fn f() {}"));
    }

    #[test]
    fn custom_pass_with_include_params_and_history_validates_through_naga() {
        let d = dir("custom_pass");
        std::fs::write(d.join("boost.wgsl"), "fn boost(c: vec3f, k: f32) -> vec3f { return c * k; }\n").unwrap();
        let pass = d.join("trail_tint.wgsl");
        std::fs::write(
            &pass,
            "#include \"boost.wgsl\"\n\
             struct Params { tint: vec4f };\n\
             fn custom(in: PassIn) -> vec4f {\n\
                 let prev = history_at(scene_px(in.scene));\n\
                 let raw = history_raw_at(scene_px(in.scene));\n\
                 let alb = albedo_at(in.scene);\n\
                 let dep = depth_at(in.scene);\n\
                 let c = boost(in.color.rgb + prev.rgb * 0.25 + raw.rgb * 0.1 + alb.rgb * dep, params.tint.x);\n\
                 return vec4f(c, in.color.a);\n\
             }\n",
        )
        .unwrap();

        let expanded = expand_file(&pass).unwrap();
        let prepared = prepare_wgsl_for_check(&expanded);
        assert_eq!(prepared.len(), 1);
        validate_wgsl(&prepared[0].source).expect("valid custom pass must pass naga validation");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn custom_material_using_paint_read_helpers_validates_against_sprite_and_tilemap() {
        let src = "\
            struct Params { factor: vec4f };\n\
            fn material(in: MaterialIn) -> MaterialOut {\n\
                var out = standard(in);\n\
                let p = vec2i(in.world);\n\
                let layered = painted(out.albedo, 1u, p);\n\
                let key = painted_key(layered);\n\
                let cyc = cycled(layered, p);\n\
                out.albedo = cyc.color * params.factor.rgb;\n\
                out.emissive = out.emissive * cyc.glow + f32(key & 1u) * 0.01;\n\
                return out;\n\
            }\n";
        let expanded = Expanded::joined("paint_mat.wgsl", &[("paint_mat.wgsl", src)]);
        let prepared = prepare_wgsl_for_check(&expanded);
        assert_eq!(prepared.len(), 2, "custom materials must validate against both sprite and tilemap targets");
        for item in &prepared {
            validate_wgsl(&item.source).unwrap_or_else(|e| panic!("target {} failed:\n{e}", item.target));
        }
    }

    #[test]
    fn custom_material_colliding_with_sprite_symbol_fails_naga_validation() {
        let src = "\
            fn sprite_in(x: f32) -> f32 { return x; }\n\
            fn material(in: MaterialIn) -> MaterialOut {\n\
                var out = standard(in);\n\
                out.emissive = sprite_in(out.emissive);\n\
                return out;\n\
            }\n";
        let expanded = Expanded::joined("collide_sprite.wgsl", &[("collide_sprite.wgsl", src)]);
        let prepared = prepare_wgsl_for_check(&expanded);
        let sprite = prepared.iter().find(|p| p.target == "sprite").expect("sprite target");
        assert!(
            validate_wgsl(&sprite.source).is_err(),
            "symbol collision against sprite.wgsl must fail naga validation"
        );
    }

    #[test]
    fn custom_material_colliding_with_tilemap_symbol_fails_naga_validation() {
        let src = "\
            fn tile_in(x: f32) -> f32 { return x; }\n\
            fn material(in: MaterialIn) -> MaterialOut {\n\
                var out = standard(in);\n\
                out.emissive = tile_in(out.emissive);\n\
                return out;\n\
            }\n";
        let expanded = Expanded::joined("collide_tile.wgsl", &[("collide_tile.wgsl", src)]);
        let prepared = prepare_wgsl_for_check(&expanded);
        let sprite = prepared.iter().find(|p| p.target == "sprite").expect("sprite target");
        let tile = prepared.iter().find(|p| p.target == "tilemap").expect("tilemap target");
        assert!(validate_wgsl(&sprite.source).is_ok(), "tile_in does not collide with sprite.wgsl");
        assert!(
            validate_wgsl(&tile.source).is_err(),
            "symbol collision against tilemap.wgsl must fail naga validation"
        );
    }
}
