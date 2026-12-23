// The engine's shader modules, declared once. `build.rs` reads this file with `include!` to
// embed the enabled shader files and to precompile SPIR-V; the crate reads it with `include!`
// in `src/engine_shaders.rs`. A module or file whose feature is off is not embedded.

/// One engine shader module: `common.wgsl` followed by `files`, compiled in when `feature`
/// (a Cargo feature of this crate) is on, or always when it is `None`.
pub(crate) struct ShaderModuleSpec {
    pub(crate) id: &'static str,
    pub(crate) feature: Option<&'static str>,
    pub(crate) files: &'static [&'static str],
}

/// A shader file that always-built modules include but that belongs to an optional feature.
/// With `feature` off the file is not embedded and `text` stands in for it.
pub(crate) struct ShaderStub {
    pub(crate) file: &'static str,
    pub(crate) feature: &'static str,
    pub(crate) text: &'static str,
}

/// The file every module starts with.
pub(crate) const COMMON_SHADER: &str = "common.wgsl";

pub(crate) const SHADER_MODULES: &[ShaderModuleSpec] = &[
    ShaderModuleSpec { id: "sprite", feature: None, files: &["material.wgsl", "paint_read.wgsl", "sprite.wgsl"] },
    ShaderModuleSpec { id: "grass", feature: None, files: &["material.wgsl", "paint_read.wgsl", "sprite.wgsl", "grass.wgsl"] },
    ShaderModuleSpec { id: "primitive", feature: None, files: &["primitive.wgsl"] },
    ShaderModuleSpec { id: "sdf", feature: None, files: &["sdf.wgsl"] },
    ShaderModuleSpec { id: "particle_sim", feature: None, files: &["particle_sim.wgsl"] },
    ShaderModuleSpec { id: "particle_spawn", feature: None, files: &["particle_spawn.wgsl"] },
    ShaderModuleSpec { id: "particle_draw", feature: None, files: &["particle_draw.wgsl"] },
    ShaderModuleSpec { id: "bloom", feature: None, files: &["bloom.wgsl"] },
    ShaderModuleSpec { id: "distort", feature: None, files: &["distort.wgsl"] },
    ShaderModuleSpec { id: "quantize", feature: None, files: &["film.wgsl", "palette_regions.wgsl", "quantize.wgsl"] },
    ShaderModuleSpec { id: "light", feature: None, files: &["light_cookie.wgsl", "light.wgsl"] },
    ShaderModuleSpec { id: "composite", feature: None, files: &["film.wgsl", "palette_regions.wgsl", "composite.wgsl"] },
    ShaderModuleSpec { id: "upscale", feature: None, files: &["upscale.wgsl"] },
    ShaderModuleSpec { id: "paint", feature: None, files: &["paint.wgsl"] },
    ShaderModuleSpec { id: "contact_shadow", feature: None, files: &["contact_shadow.wgsl"] },
    ShaderModuleSpec { id: "raster", feature: None, files: &["raster.wgsl"] },
    ShaderModuleSpec { id: "gi_scene", feature: Some("gfx-gi"), files: &["gi_scene.wgsl"] },
    ShaderModuleSpec { id: "gi_cascade", feature: Some("gfx-gi"), files: &["gi_cascade.wgsl"] },
    ShaderModuleSpec { id: "gi_gather", feature: Some("gfx-gi"), files: &["gi_gather.wgsl"] },
    ShaderModuleSpec { id: "fluid", feature: Some("gfx-fluid"), files: &["fluid.wgsl"] },
    ShaderModuleSpec { id: "fluid_draw", feature: Some("gfx-fluid"), files: &["fluid_draw.wgsl"] },
    ShaderModuleSpec { id: "water", feature: Some("gfx-water"), files: &["water.wgsl"] },
    ShaderModuleSpec { id: "fog", feature: Some("gfx-fog"), files: &["fog.wgsl"] },
    ShaderModuleSpec { id: "volumetrics", feature: Some("gfx-volumetrics"), files: &["light_cookie.wgsl", "volumetrics.wgsl"] },
    ShaderModuleSpec { id: "trails", feature: Some("gfx-trails"), files: &["trails.wgsl"] },
    ShaderModuleSpec { id: "feedback", feature: Some("gfx-feedback"), files: &["feedback.wgsl"] },
    ShaderModuleSpec { id: "terrain", feature: Some("gfx-world-mirrors"), files: &["paint_read.wgsl", "terrain.wgsl"] },
    ShaderModuleSpec { id: "solids", feature: Some("gfx-world-mirrors"), files: &["solids.wgsl"] },
    ShaderModuleSpec { id: "tilemap", feature: Some("gfx-world-mirrors"), files: &["material.wgsl", "paint_read.wgsl", "tilemap.wgsl"] },
    ShaderModuleSpec { id: "inspect", feature: Some("gfx-inspect"), files: &["inspect.wgsl"] },
    ShaderModuleSpec { id: "palette_mask", feature: Some("gfx-palette-regions"), files: &["palette_mask.wgsl"] },
    ShaderModuleSpec { id: "debug_layer", feature: Some("debug-overlay"), files: &["debug.wgsl"] },
];

pub(crate) const SHADER_STUBS: &[ShaderStub] = &[
    ShaderStub {
        file: "palette_regions.wgsl",
        feature: "gfx-palette-regions",
        text: "\
struct PaletteHit { pid: u32, on_rim: bool, rim_rgb: vec3f, cold: bool };
fn resolve_palette_region(p: vec2i, pos: vec2f) -> PaletteHit {
    let present = film_mark(p) == FILM_PRESENT;
    return PaletteHit(select(0u, film_palette(), present), false, vec3f(0.0), present && !film_has_palette());
}
",
    },
    ShaderStub {
        file: "film.wgsl",
        feature: "gfx-foresight",
        text: "\
const FILM_PRESENT: u32 = 1u;
const FILM_BAR_DARK: u32 = 2u;
const FILM_BAR_LIGHT: u32 = 3u;
fn film_mark(p: vec2i) -> u32 { return 0u; }
fn film_palette() -> u32 { return 0u; }
fn film_has_palette() -> bool { return false; }
fn film_cold(c: vec3f) -> vec3f { return c; }
",
    },
];
