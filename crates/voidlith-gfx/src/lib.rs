//! The renderer. Owns every GPU resource and runs the pass list described in SPEC.md section 9.

pub mod atlas;
pub mod batch;
pub mod contact_shadow;
pub mod custom;
pub mod custom_material;
pub mod cycles;
pub(crate) mod debug_layer;
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub use debug_layer::MAX_DEBUG_BOXES;
pub(crate) mod engine_shaders;
pub(crate) mod gi_pass;
pub(crate) mod inspect_pass;
pub(crate) mod light_pass;
pub(crate) mod optional_pass;
pub(crate) mod pipelines;
pub(crate) mod quantize_pass;
pub(crate) mod sdf;
pub(crate) mod shader_source;
pub(crate) mod temporal;
pub(crate) mod trails_pass;
pub mod feedback;
pub mod film;
pub mod fluid;
pub mod fog;
pub mod font;
pub mod frame;
pub mod frame_plan;
pub mod gpu;
pub mod grass;
#[cfg(feature = "save")]
pub mod gpu_save;
pub mod menu;
pub mod paint;
pub mod palette;
pub mod palette_regions;
pub mod panel;
pub mod particles;
pub mod primitives;
pub mod raster;
pub mod rich_text;
mod split;
#[cfg(feature = "save")]
pub mod settings_save;
pub mod sim_draw;
mod solids_gpu;
mod terrain_gpu;
pub(crate) mod tilemap_gpu;
pub mod timing;
pub mod translucent;
#[doc(hidden)]
pub mod tuning;
pub mod volumetrics;
pub mod water;
#[cfg(feature = "sim-weather")]
pub mod weather_look;

pub use sim_draw::{RopeDraw, SpriteSheetUnload};

use voidlith_sim::bubbles::{BubbleRaw, MAX_BUBBLES};
use atlas::Atlas;
use bytemuck::Pod;
use engine_shaders::{Build, EngineShaders};
use frame::{FrameData, SpriteInstance};
use frame_plan::{BloomMode, CompiledFeatures, FilmMode, FinalSrc, FramePlan, FramePlanInput, Globals, StageWorldInput, UpscaleParams, ViewMap};
use optional_pass::OptionalPass;
use pipelines::{Layouts, LazyMask, Pipelines};
use glam::{UVec2, Vec2};
use gpu::{Gpu, Standins, Tex, color_attachment, tex_vram_bytes};
use paint::{MAX_PAINT_LAYERS, Paint, PaintLayers};
use particles::{Particles, Shatter};
use std::sync::atomic::{AtomicU8, Ordering};
use timing::GpuTimer;
use wgpu::TextureFormat as Fmt;

pub use voidlith_sim::color::Color;
pub use atlas::{Sprite, TextureFilter};
pub use font::{Font, FontId};
pub use frame::{Frame, Light, LightKind, Shadow, Sway};
pub use split::SpriteWriter;
pub use palette::Palette;

/// The side of a light tile in pixels, and the most lights one tile lists (SPEC 9.4).
pub use light_pass::{LIGHT_TILE, MAX_TILE_LIGHTS};
/// GPU Particle Burst types and per-frame limit.
pub use particles::{Burst, BurstShape, MAX_BURSTS};
/// Global illumination settings and cascade limit (SPEC 9.5).
pub use gi_pass::{Gi, MAX_CASCADES};
/// Scene buffer inspector view selection (SPEC 18.2).
pub use inspect_pass::BufferView;
/// Ordered-dither pattern and coordinate anchoring for the quantizer (SPEC 9.11).
pub use quantize_pass::{DitherAnchor, DitherPattern};
/// Particle colour-and-emissive lifetime ramps.
pub use particles::{MAX_RAMP_STOPS, ParticleRamp, ParticleRampStop};
/// Built-in HDR Feedback pass settings and blend modes.
pub use feedback::{Feedback, FeedbackBlend};
/// Hardware UI Clip limits for Pass 13 overlay scissor regions.
pub use frame::{MAX_UI_CLIP_DEPTH, MAX_UI_CLIPS};
/// Per-material Material Uniform byte limit (SPEC 10.3).
pub use custom_material::MATERIAL_UNIFORM_BYTES;
/// Rich Text markup style, metrics, and inline icon table limit.
pub use rich_text::{MAX_TEXT_ICONS, RichTextMetrics, RichTextStyle};
/// Immediate-mode Menu Kit types, style, and Frame scopes (ADR-0016).
pub use menu::{
    FrameMenu, InteractiveMenu, InteractiveMenuMut, KeyCaptureOutcome, ListResult, MAX_MENU_ITEMS,
    Menu, MenuDirection, MenuState, TextFieldResult, UiStyle,
};
/// Tall grass (ADR-0011).
pub use grass::{GrassLook, GrassSpring, GrassStats, MAX_MEADOWS, MAX_TREAD_MARKS, MAX_TREADERS, MeadowId};
/// GPU SDF Fog of War settings, live sight viewers, and per-frame limit (ADR-0003).
pub use fog::{FogSettings, FogViewer, MAX_FOG_VIEWERS};
/// World Save DTOs for renderer gameplay and visual [`Settings`].
#[cfg(feature = "save")]
pub use settings_save::{
    CycleSave, DitherAnchorSave, DitherPatternSave, FeedbackBlendSave, FeedbackSave, FluidLookSave, FluidSettingsSave, FogSettingsSave, GiSave, ScreenFiltersSave, SettingsSave,
    VolumetricSettingsSave,
};

/// Sizes and capacities fixed at start-up. Nothing grows during a frame.
#[derive(Clone, Debug)]
pub struct GfxConfig {
    /// With the guard band on every side, at most `MAX_INTERNAL_SIZE` pixels a side.
    pub virtual_size: (u32, u32),
    pub guard: u32,
    pub max_sprites: usize,
    pub max_overlay: usize,
    /// Rectangles and glyphs the debug layer (pass 15) holds in a frame; the rest are dropped.
    pub max_debug: usize,
    /// Most sprites recorded with `Frame::distort` in one frame.
    pub max_distort_sprites: usize,
    /// most translucent sprites in one frame (`SpriteBuilder::translucent`, SPEC 8.7): 16,384
    /// by default. Past it a sprite is drawn opaque and counted in `Renderer::dropped`.
    pub max_translucent: usize,
    /// Most sprites drawn with a custom material in one frame (`SpriteBuilder::material`,
    /// SPEC 10.3): 16,384 by default. Past it a sprite is drawn without its material and
    /// counted in `Renderer::dropped`.
    pub max_material_sprites: usize,
    /// Effect-table entries per frame. Sprites name their entry in 16 bits, so more than 65,536 is cut to 65,536.
    pub max_fx: usize,
    /// Point lights in one frame: 1,024 by default. The light pass bins them into tiles of
    /// 16 by 16 pixels, at most `MAX_TILE_LIGHTS` (64) in each (SPEC 9.4).
    pub max_lights: usize,
    pub max_sprite_ids: usize,
    pub max_particles: usize,
    /// Slots for particles of kinds with a `streak`, after the main ring of `max_particles`,
    /// with their own ring. 0 puts streak kinds in the main ring, drawn as points.
    pub max_streaks: usize,
    pub atlas_page_size: u32,
    pub atlas_pages: u32,
    /// Chunks of 256x256 pixels the paint layers keep in memory, all layers together
    /// (SPEC 13.2). Taken the first time something is painted, 256 KiB each.
    pub max_paint_chunks: usize,
    /// Paint stamps queued between two renders; more are dropped.
    pub max_paint_stamps: usize,
    /// Most primitive and ribbon vertices in one frame (`Frame::line`, `rect`, `circle`, `ribbon`, etc.): 65,536 by default.
    pub max_prim_verts: u32,
    /// Most primitive and ribbon triangle indices in one frame: 196,608 by default.
    pub max_prim_indices: u32,
    /// Threads `Frame::split_sprites` records on (SPEC 8.2), the calling one among them: 1, the
    /// default, records in turn on the calling thread and takes no memory; 0 is as many as the
    /// simulation uses (`sim::workers::threads()`); at most 8. Past 1, each thread, the calling
    /// one too, keeps its own effect table and mark lists, about `max_fx * 132 + (max_translucent
    /// + max_material_sprites) * 8` bytes, taken at start-up. A game that calls `split_sprites`
    /// sets 0: on one thread the call costs more than a `Frame::sprite` loop (SPEC 19.5).
    pub record_threads: usize,
    /// Tracks opaque sRGB pixel colour counts across user-owned sprites so `Renderer::palette_from_assets`
    /// and `Palette::from_assets` can build a palette on the CPU with zero GPU readbacks. `true` by default;
    /// set to `false` in true-color games to skip `BTreeMap` histogram work on every sprite upload.
    pub track_palette_colors: bool,
    /// The look the renderer starts with (`Renderer::settings`, which the game may change at any
    /// time after). `Settings::default()` here, `Settings::pixel_art()` in `GfxConfig::pixel_art`
    /// and `GfxConfig::compact`.
    pub settings: Settings,
}

impl GfxConfig {
    /// Tight capacities sized for single-screen games (far smaller GPU and CPU staging buffers
    /// than the stress-benchmark defaults in `GfxConfig::default`), at 320x180 with the
    /// pixel-art look (`Settings::pixel_art`: nearest filtering, `Integer`, pixel snap).
    pub fn compact() -> Self {
        GfxConfig {
            virtual_size: (320, 180),
            guard: 32,
            max_sprites: 2_048,
            max_overlay: 2_048,
            max_debug: 1_024,
            max_distort_sprites: 128,
            max_translucent: 1_024,
            max_material_sprites: 256,
            max_fx: 1_024,
            max_lights: 64,
            max_sprite_ids: 1_024,
            max_particles: 4_096,
            max_streaks: 0,
            atlas_page_size: 2_048,
            atlas_pages: 1,
            max_paint_chunks: 16,
            max_paint_stamps: 512,
            max_prim_verts: 4_096,
            max_prim_indices: 12_288,
            record_threads: 1,
            track_palette_colors: false,
            settings: Settings::pixel_art(),
        }
    }

    /// Minimal GPU and CPU staging capacities sized for fast headless unit and integration tests.
    /// Keeps every renderer feature usable (sprites, overlays, debug layer, lights, particles,
    /// streaks, distortion, translucency, custom materials, paint, and primitives) at low VRAM cost.
    pub fn headless_test(virtual_size: (u32, u32)) -> Self {
        GfxConfig {
            virtual_size,
            guard: 8,
            max_sprites: 512,
            max_overlay: 512,
            max_debug: 512,
            max_distort_sprites: 64,
            max_translucent: 256,
            max_material_sprites: 256,
            max_fx: 256,
            max_lights: 32,
            max_sprite_ids: 512,
            max_particles: 1_024,
            max_streaks: 256,
            atlas_page_size: 512,
            atlas_pages: 1,
            max_paint_chunks: 4,
            max_paint_stamps: 128,
            max_prim_verts: 2_048,
            max_prim_indices: 6_144,
            record_threads: 1,
            track_palette_colors: false,
            settings: Settings::default(),
        }
    }
    /// Low-resolution pixel-art preset: a 320×180 virtual viewport, 2048×2048 atlas pages, and the
    /// renderer starting with `Settings::pixel_art()` (integer scaling, pixel snapping, nearest filtering).
    pub fn pixel_art() -> Self {
        GfxConfig { virtual_size: (320, 180), atlas_page_size: 2048, settings: Settings::pixel_art(), ..Self::default() }
    }
}

impl Default for GfxConfig {
    fn default() -> Self {
        GfxConfig {
            virtual_size: (1920, 1080),
            guard: 32,
            max_sprites: 262_144,
            max_overlay: 8_192,
            max_debug: 8_192,
            max_distort_sprites: 1_024,
            max_translucent: 16_384,
            max_material_sprites: 16_384,
            max_fx: 16_384,
            max_lights: 1024,
            max_sprite_ids: 16_384,
            max_particles: 262_144,
            max_streaks: 16_384,
            atlas_page_size: 4096,
            atlas_pages: 2,
            max_paint_chunks: 64,
            max_paint_stamps: 4096,
            max_prim_verts: 65_536,
            max_prim_indices: 196_608,
            record_threads: 1,
            track_palette_colors: true,
            settings: Settings::default(),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Scaling {
    /// Largest whole-number scale that fits, letterboxed.
    Integer,
    /// Largest scale that fits, keeping the aspect ratio.
    Fit,
    /// Fill the window.
    Stretch,
}

/// Window-resolution screen filters applied in the final upscale pass (SPEC 9.12).
/// All strengths default to `0.0` (off, zero-cost fast path); `affect_ui` defaults to `true`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ScreenFilters {
    /// Virtual-row-aligned CRT scanlines (`0.0..=1.0`, default `0.0`).
    pub crt_scanlines: f32,
    /// 3-column RGB aperture-grille phosphor shadow mask (`0.0..=1.0`, default `0.0`).
    pub crt_mask: f32,
    /// Subtle CRT barrel curvature (`0.0..=1.0`, default `0.0`).
    pub crt_curvature: f32,
    /// Symmetric radial RGB chromatic aberration (`0.0..=1.0`, default `0.0`).
    pub chromatic_aberration: f32,
    /// Smooth radial vignette darkening toward corners (`0.0..=1.0`, default `0.0`).
    pub vignette: f32,
    /// Whether screen filters also affect the UI overlay (`ui_sprite`, `ui_text`). Default `true`.
    /// The debug overlay always draws razor sharp above screen filters.
    pub affect_ui: bool,
}

impl Default for ScreenFilters {
    fn default() -> Self {
        ScreenFilters {
            crt_scanlines: 0.0,
            crt_mask: 0.0,
            crt_curvature: 0.0,
            chromatic_aberration: 0.0,
            vignette: 0.0,
            affect_ui: true,
        }
    }
}

/// Look settings that can change at any time.
#[derive(Clone, Debug)]
pub struct Settings {
    pub scaling: Scaling,
    /// Snap sprites, camera, primitives, and upscale to the integer pixel grid (`false` by
    /// default for smooth sub-pixel HD rendering; `true` for crisp pixel art).
    pub pixel_snap: bool,
    /// Fallback texture filter for sprites that do not explicitly select `Nearest` (`Linear` by default).
    pub default_filter: TextureFilter,
    pub lighting: bool,
    pub ambient: Color,
    /// Ambient light as a vertical gradient: `ambient` at the top of the view and this at the
    /// bottom. `None`, the default, is flat. The weather's tint (`effective_sky`) applies to `ambient`, not to this (SPEC 9.4).
    pub ambient_bottom: Option<Color>,
    pub sky_top: Color,
    pub sky_bottom: Color,
    pub emissive_scale: f32,
    /// 0 = smooth light; otherwise the number of brightness steps.
    pub light_bands: f32,
    /// How many pixels light reaches into a solid surface.
    pub penetration: f32,
    /// 0..1; how much the quantizer dithers between palette colours. 0 = nearest colour only.
    pub dither: f32,
    /// How strongly the quantizer avoids dithering between colours that are far apart.
    /// Higher values give cleaner, flatter areas; lower values give smoother gradients.
    pub dither_bias: f32,
    /// Stable dither: a pixel keeps its palette colour until its target colour has moved this far
    /// (in OKLab, where about 0.02 is a just visible step) from the one it chose for, so that
    /// dither does not shimmer under slowly changing light. 0 is off: every pixel chooses afresh
    /// every frame. Needs a palette.
    pub dither_hold: f32,
    /// Ordered-dither pattern for the quantizer (SPEC 9.11). `Bayer4` by default.
    pub dither_pattern: DitherPattern,
    /// Coordinate space that anchors the quantizer's dither pattern (SPEC 9.11). `World` by default.
    pub dither_anchor: DitherAnchor,
    /// Glow added around bright and emissive pixels. 0 turns the pass off.
    pub bloom: f32,
    /// Brightness above which non-emissive pixels start to glow.
    pub bloom_threshold: f32,
    /// Show frame time and counts in the corner. Also turns on GPU pass timing.
    pub show_stats: bool,
    /// Measure GPU time per pass (`Renderer::gpu_times`) without showing the overlay.
    /// Costs nothing when off, and does nothing on adapters without timestamp queries.
    pub gpu_timings: bool,
    /// Buffer inspector: show one scene buffer in place of the finished image. `Off` costs nothing.
    pub buffer_view: BufferView,
    /// Global illumination: glowing pixels light the scene and light bounces off surfaces.
    /// Needs `lighting`. `Off` costs nothing.
    pub gi: Gi,
    /// The fluid (SPEC 12): `None`, off and free, by default.
    pub fluid: Option<fluid::FluidSettings>,
    /// Motion trails: how many ticks the trail of a sprite drawn with `.trail(1.0)` takes to fade.
    /// 0 turns trails off, which costs nothing.
    pub trail_ticks: f32,
    /// Ramp-aware lighting, 0..1: how far light moves a colour along its palette ramp instead of
    /// only darkening or brightening it, so that shadows and highlights shift hue the way a pixel
    /// artist paints them. 0 is plain lighting. Needs `lighting` and a palette; see `Palette::ramps`.
    pub ramp_lighting: f32,
    /// For players sensitive to flashing light: every lightning flash becomes one soft rise
    /// and fall at under half the brightness (SPEC 15.5). Off by default.
    pub reduce_flashes: bool,
    /// The wind for particles of a kind with `wind` above 0 (SPEC 11.1), and its x for the
    /// terrain's gases, fire and flying pixels (SPEC 13.3), in pixels a tick. Zero unless
    /// something sets it; the engine sets it from the weather while the weather runs.
    pub wind: Vec2,
    /// How much the wind varies round its mean, 0 to 1, in bands that travel with it.
    pub gust: f32,
    /// The width of a gust band in pixels. 160.
    pub gust_length: f32,
    /// How fast the bands travel, in band widths a tick. 0.01.
    pub gust_speed: f32,
    /// Colour cycles (SPEC 9.15): up to 8 ramps of the palette whose colours rotate where
    /// sprites, tile layers and terrain are painted with them, glow and all. Empty, the
    /// default, costs one test a pixel. Needs a palette.
    pub cycles: Vec<cycles::Cycle>,
    /// Volumetric SDF god rays (SPEC 9.4): optional shafts for lights with `.volumetric() > 0`.
    pub volumetrics: volumetrics::VolumetricSettings,
    /// Strength of 2.5D Blinn-Phong specular highlights on glossy surfaces (SPEC 9.4).
    pub specular_strength: f32,
    /// Specular exponent (`2.0..=128.0`); higher gives tighter metallic glints.
    pub specular_shininess: f32,
    /// Grazing-edge rim light strength (`0.0` = off by default).
    pub rim_strength: f32,
    /// Gloss automatically applied to exposed wet ground (`0.0..=1.0`, default `0.65`).
    pub wet_gloss: f32,
    /// Strength of SDF Cavity AO darkening near solid occluders (`0.0..=1.0`, default `0.0`, off and free).
    pub ao_strength: f32,
    /// Distance in pixels over which SDF Cavity AO fades out from solid occluders (`1.0..=32.0`, default `8.0`).
    pub ao_radius: f32,
    /// Directional pixel offset applied to SDF Cavity AO sampling (default `Vec2::ZERO`), e.g. `(0.0, -3.0)` to bias darkening underneath ceilings and overhangs.
    pub ao_bias: Vec2,
    /// Window-resolution screen filters applied in the final upscale pass (SPEC 9.12).
    pub screen_filters: ScreenFilters,
    /// Built-in HDR Feedback pass blending **Frame History** into `lit` before quantization.
    /// `Feedback::off()` by default (skipped at zero GPU cost).
    pub feedback: Feedback,
    /// Clean Rotation (`CleanEdge` exact-texel slope reconstruction) for non-axis-aligned
    /// transformed sprites. Off by default; per-sprite overrides via `SpriteBuilder::clean_rotation`.
    pub clean_rotation: bool,
    /// GPU SDF Fog of War settings (ADR-0003). Disabled by default (`enabled: false`),
    /// skipping Pass 9d at zero GPU cost.
    pub fog: FogSettings,
    /// Global scale for living **Terrain Liquid** surface waves, meniscus glints, and shimmer.
    /// `1.0` by default; `0.0` disables surface displacement and shimmer for mirror-still liquids.
    pub liquid_waves: f32,
}

impl Settings {
    /// Preset for crisp retro pixel-art rendering: integer scaling, pixel-snapped motion,
    /// and nearest-neighbour filtering.
    pub fn pixel_art() -> Self {
        Settings {
            scaling: Scaling::Integer,
            pixel_snap: true,
            default_filter: TextureFilter::Nearest,
            ..Self::default()
        }
    }

    /// How strongly terrain and tile glow light what `light_at` reads: the global
    /// illumination's strength, or the default cascades' strength while it is off.
    #[doc(hidden)]
    pub fn glow_strength(&self) -> f32 {
        match self.gi {
            Gi::RadianceCascades { strength, .. } => strength,
            Gi::Off => match Gi::radiance_cascades() {
                Gi::RadianceCascades { strength, .. } => strength,
                Gi::Off => 0.0,
            },
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scaling: Scaling::Fit,
            pixel_snap: false,
            default_filter: TextureFilter::Linear,
            lighting: false,
            ambient: Color::linear(0.25, 0.25, 0.3),
            ambient_bottom: None,
            sky_top: Color::BLACK,
            sky_bottom: Color::BLACK,
            emissive_scale: 1.0,
            light_bands: 0.0,
            penetration: 14.0,
            dither: 1.0,
            dither_bias: 0.03,
            dither_hold: 0.0,
            dither_pattern: DitherPattern::Bayer4,
            dither_anchor: DitherAnchor::World,
            bloom: 0.0,
            bloom_threshold: 1.2,
            show_stats: false,
            gpu_timings: false,
            buffer_view: BufferView::Off,
            gi: Gi::Off,
            fluid: None,
            trail_ticks: 0.0,
            ramp_lighting: 0.0,
            reduce_flashes: false,
            wind: Vec2::ZERO,
            gust: 0.0,
            gust_length: 160.0,
            gust_speed: 0.01,
            cycles: Vec::new(),
            volumetrics: volumetrics::VolumetricSettings::default(),
            specular_strength: 1.0,
            specular_shininess: 24.0,
            rim_strength: 0.0,
            wet_gloss: 0.65,
            ao_strength: 0.0,
            ao_radius: 8.0,
            ao_bias: Vec2::ZERO,
            screen_filters: ScreenFilters::default(),
            feedback: Feedback::off(),
            clean_rotation: false,
            fog: FogSettings::default(),
            liquid_waves: 1.0,
        }
    }
}

/// Largest side of the internal image (the virtual size plus the guard band). The distance
/// field keeps pixel coordinates in 16-bit floats, which hold whole numbers exactly up to 2048.
/// The rings uniform as the distortion pass reads it: a header and `MAX_DISTORT_RINGS` rings of 32 bytes.
const RINGS_BYTES: u64 = 16 + (frame::MAX_DISTORT_RINGS as u64) * 32;

pub const MAX_INTERNAL_SIZE: u32 = 2048;

/// Rows of the GPU timing report, in pipeline order. Passes that share a row are added together.
const PASS_NAMES: [&str; 24] = [
    "opaque", "sdf", "fluid", "particle sim", "particles", "light", "gi", "palette mask", "composite", "trails", "contact shadows", "translucent", "volumetrics", "water", "fog", "bloom", "distort", "raster", "feedback", "quantize", "inspect", "overlay", "upscale", "debug",
];
const P_OPAQUE: usize = 0;
const P_SDF: usize = 1;
const P_FLUID: usize = 2;
const P_PARTICLE_SIM: usize = 3;
const P_PARTICLES: usize = 4;
const P_LIGHT: usize = 5;
const P_GI: usize = 6;
const P_PALETTE_MASK: usize = 7;
const P_COMPOSITE: usize = 8;
#[cfg(feature = "gfx-trails")]
const P_TRAILS: usize = 9;
const P_CONTACT_SHADOWS: usize = 10;
const P_TRANSLUCENT: usize = 11;
const P_VOLUMETRICS: usize = 12;
const P_WATER: usize = 13;
const P_FOG: usize = 14;
const P_BLOOM: usize = 15;
const P_DISTORT: usize = 16;
const P_RASTER: usize = 17;
const P_FEEDBACK: usize = 18;
const P_QUANTIZE: usize = 19;
#[cfg(feature = "gfx-inspect")]
const P_INSPECT: usize = 20;
const P_OVERLAY: usize = 21;
const P_UPSCALE: usize = 22;
#[cfg(feature = "debug-overlay")]
const P_DEBUG: usize = 23;

/// Properties of one of the 256 layers.
#[derive(Copy, Clone, Debug)]
pub struct LayerCfg {
    /// 1 = moves with the world, 0 = fixed to the screen, between = distant background.
    pub parallax: Vec2,
    /// Sprites lower on the screen draw in front.
    pub y_sort: bool,
    /// The paint layer laid over this layer's pixels, 1 to `MAX_PAINT_LAYERS`, or 0 for none
    /// (SPEC 13.2).
    pub paint: u8,
}

impl Default for LayerCfg {
    fn default() -> Self {
        LayerCfg { parallax: Vec2::ONE, y_sort: false, paint: 0 }
    }
}

/// The scene buffers a custom pass can read, by `custom::Buf`.
#[cfg(feature = "gfx-custom-shaders")]
fn scene_views<'a>(t: &'a Targets, history: &'a feedback::FrameHistory, standins: &'a Standins, sampler: &'a wgpu::Sampler) -> custom::Views<'a> {
    custom::Views {
        bufs: [&t.albedo.view, &t.normal.view, &t.material.view, &t.depth.view, &t.sdf.view, &t.light.view, &t.lit[1].view, &t.final_.view],
        frame_history: history.views(standins),
        sampler,
        internal: (t.albedo.tex.width(), t.albedo.tex.height()),
    }
}

/// Core internal render targets. Optional pass targets (GI, trails, frame history, choices,
/// volumetrics, distortion, bloom, palette mask, fog, fluid) live inside their lazy adapters.
#[doc(hidden)]
pub struct Targets {
    #[doc(hidden)]
    pub albedo: Tex,
    #[doc(hidden)]
    pub normal: Tex,
    #[doc(hidden)]
    pub material: Tex,
    #[doc(hidden)]
    pub depth: Tex,
    #[doc(hidden)]
    pub seed: [Tex; 2],
    #[doc(hidden)]
    pub sdf: Tex,
    #[doc(hidden)]
    pub light: Tex,
    #[doc(hidden)]
    pub lit: [Tex; 2],
    /// Where the sky ends over each column of the internal image, world y: for wet ground.
    #[doc(hidden)]
    pub sky_line: Tex,
    #[doc(hidden)]
    pub final_: Tex,
    #[doc(hidden)]
    pub ui: Tex,
}

impl Targets {
    fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.albedo.tex)
            + tex_vram_bytes(&self.normal.tex)
            + tex_vram_bytes(&self.material.tex)
            + tex_vram_bytes(&self.depth.tex)
            + tex_vram_bytes(&self.seed[0].tex)
            + tex_vram_bytes(&self.seed[1].tex)
            + tex_vram_bytes(&self.sdf.tex)
            + tex_vram_bytes(&self.light.tex)
            + tex_vram_bytes(&self.lit[0].tex)
            + tex_vram_bytes(&self.lit[1].tex)
            + tex_vram_bytes(&self.sky_line.tex)
            + tex_vram_bytes(&self.final_.tex)
            + tex_vram_bytes(&self.ui.tex)
    }
}

/// Lazily allocated bloom targets and bind groups (`Settings::bloom > 0.0`).
/// `b` is allocated only when Pass 10 (`distort`) runs alongside bloom; distortion-free frames
/// add vertical bloom directly onto `t.lit[0]` via `bloom_v_add`.
struct BloomState {
    a: Tex,
    b: Option<Tex>,
    h_bg: wgpu::BindGroup,
    v_bg: wgpu::BindGroup,
}

/// The lazily allocated `distortion` target (Pass 10), an Optional Pass of one texture whose
/// pipelines are core ones.
struct DistortionTarget(Tex);

impl std::ops::Deref for DistortionTarget {
    type Target = Tex;
    fn deref(&self) -> &Tex {
        &self.0
    }
}

impl OptionalPass for DistortionTarget {
    fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.0.tex)
    }
}

impl OptionalPass for BloomState {
    fn vram_bytes(&self) -> u64 {
        BloomState::vram_bytes(self)
    }
}

impl BloomState {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, t: &Targets, internal: (u32, u32)) -> BloomState {
        let (iw, ih) = internal;
        let a = gpu.tex("bloom a", iw, ih, Fmt::Rgba16Float);
        let h_bg = gpu.bind("bloom h", layout, &[wgpu::BindingResource::TextureView(&t.lit[0].view), wgpu::BindingResource::TextureView(&t.material.view)]);
        let v_bg = gpu.bind("bloom v", layout, &[wgpu::BindingResource::TextureView(&a.view), wgpu::BindingResource::TextureView(&t.material.view)]);
        BloomState { a, b: None, h_bg, v_bg }
    }

    fn ensure_b(&mut self, gpu: &Gpu, internal: (u32, u32)) -> bool {
        if self.b.is_some() {
            return false;
        }
        let (iw, ih) = internal;
        self.b = Some(gpu.tex("bloom b", iw, ih, Fmt::Rgba16Float));
        true
    }

    fn b_view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        self.b.as_ref().map_or(&standins.rgba16f.view, |b| &b.view)
    }

    fn vram_bytes(&self) -> u64 {
        tex_vram_bytes(&self.a.tex) + self.b.as_ref().map_or(0, |b| tex_vram_bytes(&b.tex))
    }
}

/// How many Optional Passes `Renderer::passes` lists.
const OPTIONAL_PASSES: usize = 22;

/// An Optional Pass's address, which a hot reload checks to install each pass's own pipelines (zero-sized stand-ins may share one, and stage nothing).
#[cfg(feature = "gfx-hot-reload")]
fn pass_addr(pass: &dyn OptionalPass) -> *const () {
    pass as *const dyn OptionalPass as *const ()
}

/// Attenuates a presentation-time `FxPool` flash light's intensity when `reduce_flashes` is
/// active (either via author `Settings::reduce_flashes` or **Player Prefs**), leaving the
/// underlying `FxPool` simulation state untouched (ADR-0015).
#[inline]
pub(crate) fn attenuate_flash_intensity(intensity: f32) -> f32 {
    if intensity.is_finite() {
        (intensity.max(0.0) * 0.25).min(0.45)
    } else {
        0.0
    }
}

pub struct Renderer {
    pub gpu: Gpu,
    pub cfg: GfxConfig,
    pub settings: Settings,
    /// The format of the window's image, which the upscale and the debug layer draw into.
    #[cfg(feature = "gfx-hot-reload")]
    output_format: Fmt,
    /// What every core bind group and pipeline is built against, made once.
    layouts: Layouts,
    /// Core pipelines of the engine's own passes, plus lazy sub-variant slots (SPEC 10.4).
    pipes: Pipelines,
    /// The engine's shader text, and the folder it is read again from when saved.
    shaders: EngineShaders,
    pub atlas: Atlas,
    internal: (u32, u32),
    t: Targets,
    /// Shared 1×1 stand-in textures bound in place of unallocated optional targets.
    standins: Standins,

    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    /// Lazy 2D fluid solver adapter (SPEC 12): zero VRAM and zero pipelines until `Settings::fluid` is set.
    fluid: fluid::FluidAdapter,
    ui_globals_buf: wgpu::Buffer,
    ui_globals_bg: wgpu::BindGroup,

    layers: Vec<[f32; 4]>,
    layers_dirty: bool,
    layers_buf: wgpu::Buffer,

    silhouette_buf: wgpu::Buffer,
    /// Pass 9 (SPEC 8.7): the frame's translucent sprites, sorted and blended over the lit image.
    translucent: translucent::TranslucentPass,
    /// Pixel-perfect primitives and ribbons: Pass 1 opaque + Pass 9 translucent.
    prims: primitives::PrimPass,
    /// The game's own full-screen passes (SPEC 10.2).
    custom: custom::CustomPasses,
    /// Custom materials (SPEC 10.3), and this frame's sprites drawn with them.
    materials: custom_material::Materials,
    #[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
    script_materials: sim_draw::ScriptMaterialCache,
    sprite_bg: wgpu::BindGroup,
    atlas_linear: wgpu::Sampler,
    atlas_nearest: wgpu::Sampler,
    /// Push Field uniform for interactive `.sway()` foliage (`@group(1) @binding(6)`).
    pushes_buf: wgpu::Buffer,
    pushes_uploaded: bool,
    pushes_fluid_scale: u32,
    /// The palette swap sets (`add_swap_set`), and how many there are.
    swap_tex: wgpu::Texture,
    swap_view: wgpu::TextureView,
    swap_sets: u16,
    instance_buf: wgpu::Buffer,
    overlay_buf: wgpu::Buffer,
    /// The overlay image holds nothing: the last frame that drew it had no overlay sprites. A
    /// frame with none then leaves it as it is, and skips its pass.
    overlay_clear: bool,
    #[cfg(feature = "debug-overlay")]
    debug_layer: debug_layer::DebugLayer,
    fx_buf: wgpu::Buffer,

    /// Lazy GPU mirrors & pipelines for `World` (terrain, Moving Solids, tile maps), synced from `&World`
    /// during `render`. Collapse to zero-sized no-ops when `gfx-world-mirrors` is disabled.
    terrain: terrain_gpu::TerrainAdapter,
    solids: solids_gpu::SolidsAdapter,
    grass: grass::GrassPass,
    tilemaps: tilemap_gpu::TilemapAdapter,
    /// What a frame of Foresight's film marks for the composite and the quantizer (SPEC 6).
    film: film::FilmAdapter,
    /// Static batches (SPEC 8.6): scenery given to the graphics card once.
    batches: batch::Batches,
    /// Persistent paint layers (SPEC 13.2): `paint`, `clear_paint`.
    paint_layers: PaintLayers,
    /// How the weather looks: sky tint, rain/snow/drips/debris, lightning bolts, flashes,
    /// and impact frames (SPEC 15.5).
    #[cfg(feature = "sim-weather")]
    pub weather_look: weather_look::WeatherLook,
    /// The top-left world pixel of the last drawn frame's view, guard band included; rain is
    /// emitted above it.
    #[doc(hidden)]
    pub last_origin: Vec2,
    /// The sky line over each column of the internal image as last uploaded, for wet ground;
    /// uploaded again only when it changes.
    #[cfg(all(feature = "sim-world", feature = "sim-weather"))]
    sky_columns: Vec<f32>,

    /// Pass 2 (SPEC 9.3): jump-flooding signed distance field.
    sdf_pass: sdf::SdfPass,

    pub particles: Particles,
    /// Simulation steps to run on the next render (the timeline adds the ticks it ran).
    pub sim_steps: u32,
    /// Whether the uniform holds bubbles, so that a frame without any writes nothing.
    bubbles_uploaded: bool,
    psim_bg: wgpu::BindGroup,
    splat_keys: wgpu::Buffer,
    linear: wgpu::Sampler,
    psim_has_fluid: bool,
    pspawn_bg: wgpu::BindGroup,
    pburst_bg: wgpu::BindGroup,
    /// GPU Particle Bursts queued through `Renderer::burst` for the next rendered frame.
    pending_bursts: Vec<particles::Burst>,
    /// Bursts dropped by `Renderer::burst` before the next `render_with_bubbles`.
    pending_burst_dropped: u32,
    pdraw_bg: wgpu::BindGroup,

    /// Pass 5 (SPEC 9.4): CPU light tile binning and direct lighting pass.
    light_pass: light_pass::LightPass,

    /// Pass 6 (SPEC 9.5): lazy radiance-cascade global illumination adapter.
    gi: gi_pass::GiAdapter,
    frame_no: u64,

    composite_bg: wgpu::BindGroup,

    /// Pass 11b (SPEC 9.8): lazy camera-shifted motion trails adapter.
    trails: trails_pass::TrailsAdapter,

    /// Demand-gated Frame History targets & continuity state, separate from sprite `.trail()`.
    frame_history: feedback::FrameHistory,

    /// Optional depth-tested, sky-clipped Contact Shadows adapter.
    contact_shadows: contact_shadow::ContactShadowAdapter,

    /// Optional volumetric SDF god rays adapter (SPEC 9.4).
    volumetrics: volumetrics::VolumetricsAdapter,

    /// Optional low-res HDR 2D water volume adapter.
    water: water::WaterAdapter,

    /// Pass 9d (ADR-0003): lazy GPU SDF Fog of War adapter before bloom.
    fog: fog::FogAdapter,

    /// Lazy bloom ping-pong targets & bind groups (`Settings::bloom > 0.0`).
    bloom: Option<BloomState>,

    /// Lazy distortion accumulation target (`!d.distort.is_empty() || !d.distort_sprites.is_empty()`).
    distortion: Option<DistortionTarget>,
    distort_bg: wgpu::BindGroup,
    rings_buf: wgpu::Buffer,
    rings_bg: wgpu::BindGroup,
    distort_sprite_buf: wgpu::Buffer,
    /// The last frame in which anything wrote to the distortion buffer.
    distortion_frame: u64,

    /// Pass 10b (SPEC 9.9): lazy per-row raster effects adapter.
    raster: raster::RasterAdapter,

    /// Pass 10c: lazy built-in HDR Feedback adapter.
    feedback: feedback::FeedbackAdapter,

    /// Multi-palette registry (8 slots) and analytic region uniform buffer.
    palette_registry: palette_regions::PaletteRegistry,

    /// Pass 6b: lazy sprite palette-mask (`r8uint`) adapter.
    palette_mask: palette_regions::PaletteMaskAdapter,

    /// Pass 12 (SPEC 9.10, 9.14, 15.5): palette quantization, transitions, and lazy stable dither hold.
    quantize_pass: quantize_pass::QuantizePass,

    /// Buffer inspector adapter (SPEC 18.2): lazily initialized on first `Settings::buffer_view` or `read_buffer`.
    inspect: inspect_pass::InspectAdapter,

    /// Upscale bind groups for `[t.final_, t.lit[0], t.lit[1]]`.
    upscale_bgs: [wgpu::BindGroup; 3],
    upscale_buf: wgpu::Buffer,

    /// GPU time per pass, measured while `Settings::show_stats` or `Settings::gpu_timings` is on.
    pub gpu_times: GpuTimer,

    /// Non-blocking async GPU staging readback for World Save checkpoints (ADR-0004).
    #[cfg(feature = "save")]
    gpu_readback: crate::gpu_save::GpuReadback,

    data: FrameData,
    /// The built-in font with lower case, once something has asked for it.
    small_font: Option<font::FontId>,
    free_fonts: Vec<u16>,
    alpha: f32,
    tick: u64,
    /// The ticks the world has moved (`set_world_tick`): the clock for colour cycles,
    /// Terrain Liquid surface waves and the wind's gusts.
    world_tick: u64,
    /// The ms animated tiles show their frames by (`set_tile_clock`).
    tile_ms: u64,
    tick_rate: f32,
    last_view: ViewMap,
    window_size: UVec2,
    /// Active HDR buffer index (`0` = `t.lit[0]`, `1` = `t.lit[1]`) from the last rendered frame.
    last_lit_idx: usize,
    /// Where the last rendered frame's final image lives (`FinalSrc`); materialized into
    /// `t.final_` on demand by `read_final(&self)` when Pass 12 (`quantize`) was bypassed.
    last_final_src: AtomicU8,
    /// Whether Pass 10 (`distort`) ran on the last rendered frame.
    last_ran_distort: bool,
    /// Whether Pass 12 (`quantize`) ran on the last rendered frame.
    last_ran_quantize: bool,
    /// Number of GPU render and compute passes dispatched on the last rendered frame.
    last_pass_count: usize,
    /// Presentation-only comfort overrides from **Player Prefs** (ADR-0015), strictly outside
    /// `Settings` and **World Save**.
    comfort: voidlith_sim::prefs::ComfortPrefs,
}

impl Renderer {
    pub fn new(gpu: Gpu, mut cfg: GfxConfig, output_format: Fmt) -> Result<Renderer, String> {
        let (vw, vh) = cfg.virtual_size;
        let internal = (vw + cfg.guard * 2, vh + cfg.guard * 2);
        let (iw, ih) = internal;
        if iw.max(ih) > MAX_INTERNAL_SIZE {
            return Err(format!("the internal image would be {iw}x{ih} pixels (the virtual size and a guard band of {} on every side); it can be at most {MAX_INTERNAL_SIZE} a side", cfg.guard));
        }
        let max_tex = gpu.device.limits().max_texture_dimension_2d;
        if cfg.atlas_page_size == 0 || cfg.atlas_page_size > max_tex {
            return Err(format!("atlas_page_size ({}) must be between 1 and the GPU limit ({max_tex})", cfg.atlas_page_size));
        }
        cfg.max_fx = cfg.max_fx.min(1 << 16);

        let t = Targets {
            albedo: gpu.tex("albedo", iw, ih, Fmt::Rgba8UnormSrgb),
            normal: gpu.tex("normal", iw, ih, Fmt::Rgba8Unorm),
            sky_line: gpu.tex("sky line", iw, 1, Fmt::R32Float),
            material: gpu.tex("material", iw, ih, Fmt::Rgba8Unorm),
            depth: gpu.tex("depth", iw, ih, Fmt::Depth24Plus),
            seed: [gpu.tex("seed a", iw, ih, Fmt::Rgba16Float), gpu.tex("seed b", iw, ih, Fmt::Rgba16Float)],
            sdf: gpu.tex("sdf", iw, ih, Fmt::R16Float),
            light: gpu.tex("light", iw, ih, Fmt::Rgba16Float),
            lit: [gpu.tex("lit a", iw, ih, Fmt::Rgba16Float), gpu.tex("lit b", iw, ih, Fmt::Rgba16Float)],
            final_: gpu.tex("final", iw, ih, Fmt::Rgba8UnormSrgb),
            ui: gpu.tex("ui", vw, vh, Fmt::Rgba8UnormSrgb),
        };
        let standins = Standins::new(&gpu);

        let mut atlas = Atlas::new(&gpu, cfg.atlas_page_size, cfg.atlas_pages, cfg.max_sprite_ids);
        atlas.set_track_colors(cfg.track_palette_colors);

        // The core layouts, then core pipelines, built in one place from the engine's shaders
        // (`pipelines.rs`); optional passes compile lazily on first use (SPEC 10.4).
        let layouts = Layouts::new(&gpu);
        let shaders = EngineShaders::new();
        let pipes = Build::attempt(&gpu, &shaders, |b| Pipelines::build(b, &layouts, output_format, LazyMask::default()))
            .map_err(|e| format!("the engine's shaders do not compile: {e}"))?;

        // Globals: group 0 of every pass.
        let size = std::mem::size_of::<Globals>() as u64;
        let globals_buf = gpu.uniform_buffer("globals", size);
        let ui_globals_buf = gpu.uniform_buffer("ui globals", size);
        let globals_bg = gpu.bind("globals", &layouts.globals, &[globals_buf.as_entire_binding()]);
        let ui_globals_bg = gpu.bind("ui globals", &layouts.globals, &[ui_globals_buf.as_entire_binding()]);
        // Paint layers: group 2 of the passes that draw scene layers.
        let paint_layers = PaintLayers::new(&gpu, cfg.max_paint_chunks, cfg.max_paint_stamps, internal, &atlas, &layouts.paint, &layouts.paint_stamps);

        // Sprites.
        let layers_buf = gpu.uniform_buffer("layers", 256 * 16);
        let instance_buf = gpu.buffer("sprite instances", (cfg.max_sprites.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX);
        let overlay_buf = gpu.buffer("overlay instances", (cfg.max_overlay.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX);
        let distort_sprite_buf = gpu.buffer("distortion instances", (cfg.max_distort_sprites.max(1) * 16) as u64, wgpu::BufferUsages::VERTEX);
        let fx_buf = gpu.buffer("fx table", (cfg.max_fx.max(1) * frame::FX_ENTRY_BYTES) as u64, wgpu::BufferUsages::STORAGE);
        // Palette swap sets: a row each, a "from" colour and its "to" colour side by side.
        let swap_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("swap sets"),
            size: wgpu::Extent3d { width: 2 * frame::MAX_SWAP_PAIRS as u32, height: frame::MAX_SWAP_SETS as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Fmt::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let swap_view = swap_tex.create_view(&Default::default());
        let pushes_buf = gpu.uniform_buffer("pushes", std::mem::size_of::<voidlith_sim::sim::push::PushFieldUniform>() as u64);
        let atlas_linear = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: atlas.mip_level_count().saturating_sub(1) as f32,
            ..Default::default()
        });
        let atlas_nearest = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas nearest"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let sprite_bg = Self::make_sprite_bg(&gpu, &layouts.sprite, &atlas, &fx_buf, &layers_buf, &swap_view, &pushes_buf, &standins.rg32f.view, &atlas_linear, &atlas_nearest);
        let silhouette_buf = gpu.buffer("silhouette instances", (frame::MAX_SILHOUETTES * 16) as u64, wgpu::BufferUsages::VERTEX);
        let translucent = translucent::TranslucentPass::new(&gpu, &layouts.translucent_light, &t.light.view, cfg.max_translucent);
        let prims = primitives::PrimPass::new(&gpu, cfg.max_prim_verts, cfg.max_prim_indices);

        let linear = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // Distance field: init, log2(size) jump steps, resolve.
        let sdf_pass = sdf::SdfPass::new(&gpu, &layouts.sdf, &t, internal);
        let seeds_final = sdf_pass.seeds_final(&t);

        // Particles. The frame's distortion rings push wind-driven particles too.
        // After the rings, for the particle simulation alone: a header with the number of time
        // bubbles, and the bubbles (src/bubbles.rs).
        let rings_buf = gpu.uniform_buffer("rings", RINGS_BYTES + 16 + (MAX_BUBBLES * std::mem::size_of::<BubbleRaw>()) as u64);
        let particles = Particles::new(&gpu, cfg.max_particles, cfg.max_streaks);
        // A key for each pixel of the internal image. All are 0 between frames.
        let splat_keys = gpu.buffer("particle keys", (iw * ih * 4) as u64, wgpu::BufferUsages::STORAGE);
        let psim_bg = Self::make_psim_bg(&gpu, &layouts.psim, &particles, &t.sdf.view, &linear, &rings_buf, &splat_keys, &standins.rg32f.view);
        let pspawn_bg = Self::make_pspawn_bg(&gpu, &layouts.pspawn, &particles, &atlas);
        let pburst_bg = gpu.bind("particle burst", &layouts.pburst, &[particles.buf.as_entire_binding(), particles.burst_buf.as_entire_binding()]);
        let pdraw_bg = gpu.bind(
            "particle draw",
            &layouts.pdraw,
            &[particles.buf.as_entire_binding(), particles.kinds_buf.as_entire_binding(), splat_keys.as_entire_binding(), particles.ramps_buf.as_entire_binding()],
        );

        // Lighting: tile binner + GPU buffers and bind group (SPEC 9.4).
        let light_pass = light_pass::LightPass::new(&gpu, &layouts.light, &t, seeds_final, &linear, &atlas, internal, cfg.max_lights, &layouts.light_terrain, &standins);

        // Distortion bind group (uses 1×1 stand-ins for bloom and distortion until each activates).
        let rings_bg = gpu.bind("rings", &layouts.rings, &[rings_buf.as_entire_binding()]);
        let distort_bg = Self::make_distort_bg(&gpu, &layouts.distort, &rings_buf, &t, &standins.rgba16f.view, &standins.rgba16f.view);

        // Multi-palette registry (8 slots) shared by composite (ramps) and quantize (OKLab + sRGB).
        let palette_registry = palette_regions::PaletteRegistry::new(&gpu);
        let palette_mask = palette_regions::PaletteMaskAdapter::new(internal);

        // Composite: binds the 8-slot ramp storage buffer and palette region buffers in-place.
        let film = film::FilmAdapter::default();
        let composite_bg = Self::make_composite_bg(&gpu, &layouts.composite, &t, &palette_registry, palette_regions::MaskViews::of(&palette_mask, &film, &standins));

        // Quantizer: binds the 8-slot OKLab storage buffer, 256×8 sRGB palette texture, and regions.
        let quantize_pass = quantize_pass::QuantizePass::new(&gpu, &layouts.quant, &t, &palette_registry, palette_regions::MaskViews::of(&palette_mask, &film, &standins), &standins, internal);

        // Upscale: prebuilt bind groups for `t.final_`, `t.lit[0]`, and `t.lit[1]`.
        let upscale_buf = gpu.uniform_buffer("upscale", std::mem::size_of::<UpscaleParams>() as u64);
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let upscale_bgs = [&t.final_.view, &t.lit[0].view, &t.lit[1].view].map(|src_view| {
            gpu.bind(
                "upscale",
                &layouts.upscale,
                &[
                    upscale_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(src_view),
                    wgpu::BindingResource::Sampler(&sampler),
                    wgpu::BindingResource::TextureView(&t.ui.view),
                ],
            )
        });

        // Built-in font: 64 glyphs, 3x5 white pixels each.
        let mut font_base = 0;
        for (i, rows) in frame::FONT.iter().enumerate() {
            let mut px = [0u8; 3 * 5 * 4];
            for (y, row) in rows.iter().enumerate() {
                for x in 0..3 {
                    if row >> (2 - x) & 1 == 1 {
                        px[(y * 3 + x) * 4..][..4].copy_from_slice(&[255; 4]);
                    }
                }
            }
            let s = atlas.add_internal_nearest(&gpu, 3, 5, &px, None, (0, 0)).expect("atlas too small for the font");
            if i == 0 {
                font_base = s.0;
            }
        }
        atlas.protect();

        let mut layers = vec![[1.0, 1.0, 0.0, 0.0]; 256];
        layers[255] = [0.0, 0.0, 0.0, 0.0];
        let mut data = FrameData::new(
            cfg.max_sprites,
            cfg.max_overlay,
            cfg.max_fx,
            cfg.max_lights.clamp(1, 65_536),
            frame::MAX_DISTORT_RINGS,
            cfg.max_distort_sprites,
            cfg.max_debug,
            cfg.max_translucent,
            cfg.max_material_sprites,
            cfg.max_prim_verts,
            cfg.max_prim_indices,
        );
        data.fonts.push(font::Font::builtin(font_base));
        data.clip_virtual = cfg.virtual_size;
        data.lanes = split::Lanes::new(&cfg);
        let gpu_times = GpuTimer::new(&gpu, &PASS_NAMES);
        let custom = custom::CustomPasses::new(output_format, &globals_bg, &layouts.globals);
        #[cfg(feature = "gfx-custom-shaders")]
        let materials = custom_material::Materials::new(
            custom_material::Layouts {
                sprite: layouts.material_sprite_pl.clone(),
                #[cfg(feature = "gfx-world-mirrors")]
                tile: layouts.material_tile_pl.clone(),
            },
            layouts.material_params.clone(),
            cfg.max_material_sprites,
        );
        #[cfg(not(feature = "gfx-custom-shaders"))]
        let materials = custom_material::Materials;
        #[cfg(feature = "debug-overlay")]
        let debug_layer = debug_layer::DebugLayer::new(&gpu, &atlas, &layouts.debug, cfg.max_debug);

        let window_size = UVec2::new(cfg.virtual_size.0, cfg.virtual_size.1);
        // Until a frame is drawn, the view is the camera's default, at the world's origin.
        let last_origin = (-Vec2::new(cfg.virtual_size.0 as f32, cfg.virtual_size.1 as f32) * 0.5).floor() - Vec2::splat(cfg.guard as f32);
        let settings = cfg.settings.clone();
        Ok(Renderer {
            gpu,
            cfg,
            #[cfg(feature = "gfx-hot-reload")]
            output_format,
            layouts,
            pipes,
            shaders,
            settings,
            atlas,
            internal,
            t,
            standins,
            globals_buf,
            globals_bg,
            fluid: fluid::FluidAdapter::new(),
            ui_globals_buf,
            ui_globals_bg,
            layers,
            layers_dirty: true,
            paint_layers,
            layers_buf,
            silhouette_buf,
            translucent,
            prims,
            custom,
            materials,
            #[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
            script_materials: Default::default(),
            sprite_bg,
            atlas_linear,
            atlas_nearest,
            pushes_buf,
            pushes_uploaded: false,
            pushes_fluid_scale: 0,
            swap_tex,
            swap_view,
            swap_sets: 0,
            instance_buf,
            overlay_buf,
            overlay_clear: false,
            #[cfg(feature = "debug-overlay")]
            debug_layer,
            fx_buf,
            terrain: terrain_gpu::TerrainAdapter::default(),
            solids: solids_gpu::SolidsAdapter::default(),
            grass: grass::GrassPass::default(),
            tilemaps: tilemap_gpu::TilemapAdapter::default(),
            film,
            batches: Default::default(),
            #[cfg(feature = "sim-weather")]
            weather_look: weather_look::WeatherLook::default(),
            last_origin,
            #[cfg(all(feature = "sim-world", feature = "sim-weather"))]
            sky_columns: Vec::with_capacity(iw as usize),
            sdf_pass,
            particles,
            sim_steps: 0,
            bubbles_uploaded: false,
            psim_bg,
            splat_keys: splat_keys.clone(),
            linear: linear.clone(),
            psim_has_fluid: false,
            pspawn_bg,
            pburst_bg,
            pending_bursts: Vec::with_capacity(particles::MAX_BURSTS),
            pending_burst_dropped: 0,
            pdraw_bg,
            light_pass,
            gi: gi_pass::GiAdapter::new(internal),
            frame_no: 0,
            composite_bg,
            trails: trails_pass::TrailsAdapter::new(internal),
            frame_history: feedback::FrameHistory::new(internal),
            contact_shadows: contact_shadow::ContactShadowAdapter::new(),
            volumetrics: volumetrics::VolumetricsAdapter::new(internal),
            water: water::WaterAdapter::new(),
            fog: fog::FogAdapter::new(internal),
            bloom: None,
            distortion: None,
            distort_bg,
            rings_buf,
            rings_bg,
            distort_sprite_buf,
            distortion_frame: 0,
            raster: raster::RasterAdapter::new(),
            feedback: feedback::FeedbackAdapter::new(),
            palette_registry,
            palette_mask,
            quantize_pass,
            inspect: inspect_pass::InspectAdapter::new(),
            upscale_bgs,
            upscale_buf,
            gpu_times,
            #[cfg(feature = "save")]
            gpu_readback: crate::gpu_save::GpuReadback::new(),
            data,
            small_font: None,
            free_fonts: Vec::new(),
            alpha: 0.0,
            tick: 0,
            world_tick: 0,
            tile_ms: 0,
            tick_rate: 60.0,
            last_view: ViewMap::default(),
            window_size,
            last_lit_idx: 0,
            last_final_src: AtomicU8::new(FinalSrc::Final.as_u8()),
            last_ran_distort: false,
            last_ran_quantize: false,
            last_pass_count: 0,
            comfort: voidlith_sim::prefs::ComfortPrefs::default(),
        })
    }

    /// Total GPU render-target VRAM currently allocated in bytes (core targets plus any lazily
    /// materialized optional pass targets). Useful for diagnostics and budget verification.
    pub fn render_target_vram_bytes(&self) -> u64 {
        self.t.vram_bytes() + self.passes().iter().map(|p| p.vram_bytes()).sum::<u64>()
    }

    /// Total number of GPU render and compute pipelines currently compiled across core passes
    /// and lazily materialized optional pass adapters.
    pub fn compiled_pipeline_count(&self) -> usize {
        self.pipes.compiled_count() + self.passes().iter().map(|p| p.pipeline_count()).sum::<usize>()
    }

    /// Every **Optional Pass** (ADR-0008), in one fixed order that `passes_mut` repeats. The
    /// VRAM and pipeline totals and the shader hot reload ask each pass through it.
    fn passes(&self) -> [&dyn OptionalPass; OPTIONAL_PASSES] {
        [
            &self.gi, &self.trails, &self.frame_history, &self.feedback, &self.volumetrics, &self.water, &self.fog, &self.bloom, &self.distortion, &self.raster,
            &self.contact_shadows, &self.palette_mask, &self.quantize_pass, &self.inspect, &self.fluid, &self.terrain, &self.solids, &self.tilemaps, &self.custom, &self.materials, &self.grass, &self.film,
        ]
    }

    /// `passes`, mutably, in the same order.
    #[cfg(feature = "gfx-hot-reload")]
    fn passes_mut(&mut self) -> [&mut dyn OptionalPass; OPTIONAL_PASSES] {
        [
            &mut self.gi, &mut self.trails, &mut self.frame_history, &mut self.feedback, &mut self.volumetrics, &mut self.water, &mut self.fog, &mut self.bloom, &mut self.distortion, &mut self.raster,
            &mut self.contact_shadows, &mut self.palette_mask, &mut self.quantize_pass, &mut self.inspect, &mut self.fluid, &mut self.terrain, &mut self.solids, &mut self.tilemaps, &mut self.custom, &mut self.materials, &mut self.grass, &mut self.film,
        ]
    }

    /// Whether Pass 10 (`distort`) ran on the last rendered frame (`false` before the first frame).
    pub fn last_frame_ran_distort(&self) -> bool {
        self.last_ran_distort
    }

    /// Whether Pass 12 (`quantize`) ran on the last rendered frame (`false` before the first frame).
    pub fn last_frame_ran_quantize(&self) -> bool {
        self.last_ran_quantize
    }

    /// Number of GPU render and compute passes dispatched on the last rendered frame (`0` before the first frame).
    pub fn last_frame_pass_count(&self) -> usize {
        self.last_pass_count
    }

    /// Whether this renderer loads engine shader modules from build-time precompiled Vulkan
    /// SPIR-V blobs (`gfx-precompiled-spirv`) instead of compiling WGSL at runtime.
    pub fn uses_precompiled_spirv(&self) -> bool {
        #[cfg(feature = "gfx-precompiled-spirv")]
        {
            self.gpu.passthrough_shaders
        }
        #[cfg(not(feature = "gfx-precompiled-spirv"))]
        {
            false
        }
    }

    fn make_distort_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        rings_buf: &wgpu::Buffer,
        t: &Targets,
        bloom_view: &wgpu::TextureView,
        distortion_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let tv = wgpu::BindingResource::TextureView;
        gpu.bind(
            "distort",
            layout,
            &[
                rings_buf.as_entire_binding(),
                tv(&t.lit[0].view),
                tv(bloom_view),
                tv(distortion_view),
                tv(&t.normal.view),
                tv(&t.sky_line.view),
            ],
        )
    }

    fn rebuild_distort_bg(&mut self) {
        let bloom_view = self.bloom.as_ref().map_or(&self.standins.rgba16f.view, |b| b.b_view(&self.standins));
        let dist_view = self.distortion.as_ref().map_or(&self.standins.rgba16f.view, |d| &d.view);
        self.distort_bg = Self::make_distort_bg(&self.gpu, &self.layouts.distort, &self.rings_buf, &self.t, bloom_view, dist_view);
    }

    #[cfg(feature = "gfx-inspect")]
    fn inspect_views(&self) -> inspect_pass::InspectViews<'_> {
        inspect_pass::InspectViews {
            t: &self.t,
            gi: self.gi.gi_view(&self.standins),
            history: self.trails.history_views(&self.standins),
            distortion: self.distortion.as_ref().map_or(&self.standins.rgba16f.view, |d| &d.view),
            fluid_dye: self.fluid.dye_views(self.psim_has_fluid, &self.standins),
            volumetrics: self.volumetrics.view(&self.standins),
            frame_history: self.frame_history.views(&self.standins),
            fog: self.fog.view(&self.standins),
            linear: &self.linear,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_psim_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        particles: &Particles,
        sdf: &wgpu::TextureView,
        linear: &wgpu::Sampler,
        rings: &wgpu::Buffer,
        splat_keys: &wgpu::Buffer,
        fluid_vel: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        gpu.bind(
            "particle sim",
            layout,
            &[
                particles.buf.as_entire_binding(),
                particles.kinds_buf.as_entire_binding(),
                wgpu::BindingResource::TextureView(sdf),
                wgpu::BindingResource::Sampler(linear),
                rings.as_entire_binding(),
                particles.live_buf.as_entire_binding(),
                splat_keys.as_entire_binding(),
                wgpu::BindingResource::TextureView(fluid_vel),
            ],
        )
    }

    fn make_pspawn_bg(gpu: &Gpu, layout: &wgpu::BindGroupLayout, particles: &Particles, atlas: &Atlas) -> wgpu::BindGroup {
        gpu.bind(
            "particle spawn",
            layout,
            &[
                particles.buf.as_entire_binding(),
                particles.kinds_buf.as_entire_binding(),
                particles.shatter_buf.as_entire_binding(),
                atlas.table.as_entire_binding(),
                wgpu::BindingResource::TextureView(&atlas.view),
            ],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn make_sprite_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        atlas: &Atlas,
        fx: &wgpu::Buffer,
        layers: &wgpu::Buffer,
        swaps: &wgpu::TextureView,
        pushes: &wgpu::Buffer,
        fluid_vel: &wgpu::TextureView,
        atlas_linear: &wgpu::Sampler,
        atlas_nearest: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        gpu.bind(
            "sprites",
            layout,
            &[
                atlas.table.as_entire_binding(),
                fx.as_entire_binding(),
                wgpu::BindingResource::TextureView(&atlas.view),
                layers.as_entire_binding(),
                wgpu::BindingResource::TextureView(&atlas.aux_view),
                wgpu::BindingResource::TextureView(swaps),
                pushes.as_entire_binding(),
                wgpu::BindingResource::TextureView(fluid_vel),
                wgpu::BindingResource::Sampler(atlas_linear),
                wgpu::BindingResource::Sampler(atlas_nearest),
            ],
        )
    }

    fn make_composite_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        registry: &palette_regions::PaletteRegistry,
        masks: palette_regions::MaskViews<'_>,
    ) -> wgpu::BindGroup {
        gpu.bind_at(
            "composite",
            layout,
            &[
                (0, wgpu::BindingResource::TextureView(&t.albedo.view)),
                (1, wgpu::BindingResource::TextureView(&t.material.view)),
                (2, wgpu::BindingResource::TextureView(&t.light.view)),
                (3, registry.ramps_buf().as_entire_binding()),
                (4, wgpu::BindingResource::TextureView(&t.normal.view)),
                (5, wgpu::BindingResource::TextureView(&t.sky_line.view)),
                (6, registry.regions_buf().as_entire_binding()),
                (7, wgpu::BindingResource::TextureView(masks.palette)),
                (8, wgpu::BindingResource::TextureView(&t.sdf.view)),
                (film::MARKS_BINDING, wgpu::BindingResource::TextureView(masks.film)),
            ],
        )
    }

    /// Makes the bind groups of the composite and the quantizer again, when one of the
    /// images of `palette_regions::MaskViews` took the place of its stand-in.
    #[cfg(any(feature = "gfx-palette-regions", feature = "gfx-foresight"))]
    fn rebind_masks(&mut self) {
        let masks = palette_regions::MaskViews::of(&self.palette_mask, &self.film, &self.standins);
        self.composite_bg = Self::make_composite_bg(&self.gpu, &self.layouts.composite, &self.t, &self.palette_registry, masks);
        self.quantize_pass.rebind_masks(&self.gpu, &self.layouts.quant, &self.t, &self.palette_registry, masks, &self.standins);
    }

    /// Sets the image a mask wipe (`Wipe::Mask`) follows: `w` by `h` RGBA pixels, of which
    /// the red channel counts, stretched over the view. Dark pixels are covered first. A new
    /// texture is made here, never per frame.
    pub fn set_transition_mask(&mut self, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
        self.quantize_pass.set_transition_mask(
            &self.gpu,
            &self.layouts.quant,
            &self.t,
            &self.palette_registry,
            palette_regions::MaskViews::of(&self.palette_mask, &self.film, &self.standins),
            &self.standins,
            w,
            h,
            rgba,
        )
    }

    /// Sets the custom ordered-dither threshold texture used by `DitherPattern::Custom`:
    /// `w` by `h` RGBA pixels, of which the red channel counts (`0..=255` mapped into `(0, 1)`),
    /// tiled with Euclidean wrap over world or screen pixels. Rebuilds only the quantizer bind
    /// groups and invalidates temporal dither-hold state; never called per frame.
    pub fn set_dither_texture(&mut self, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
        self.quantize_pass.set_dither_texture(
            &self.gpu,
            &self.layouts.quant,
            &self.t,
            &self.palette_registry,
            palette_regions::MaskViews::of(&self.palette_mask, &self.film, &self.standins),
            &self.standins,
            w,
            h,
            rgba,
        )
    }

    /// Snaps all world rendering to this palette (slot `PaletteId::DEFAULT`), or turns default
    /// quantizing off with `None`. Updates GPU buffers and palette row in-place without recreating
    /// bind groups.
    pub fn set_palette(&mut self, palette: Option<Palette>) {
        self.palette_registry.set_default(&self.gpu, palette);
        self.quantize_pass.invalidate_temporal();
    }

    pub fn palette(&self) -> Option<&Palette> {
        self.palette_registry.default_palette()
    }

    /// Builds a deterministic palette from the opaque (`alpha >= 128`) sRGB pixels of all
    /// user-owned sprites currently in the atlas, clamping `max_colors` to `1..=256`.
    /// Built-in sprites (`Sprite::WHITE`, `Sprite::MISSING`, built-in fonts) and freed sprites
    /// are excluded. Runs purely on the CPU with zero GPU readbacks. Returns `Err` when
    /// `GfxConfig::track_palette_colors` is `false` or no user-owned sprites with opaque pixels are loaded.
    pub fn palette_from_assets(&self, max_colors: usize) -> Result<Palette, String> {
        if !self.atlas.tracks_colors() {
            return Err("palette_from_assets requires GfxConfig::track_palette_colors = true".into());
        }
        Palette::from_colors(self.atlas.color_counts().iter().map(|(&rgb, &count)| (rgb, count)), max_colors)
    }

    /// Extracts a palette from loaded user-owned sprites (`palette_from_assets`) and sets it as
    /// the active default palette (`PaletteId::DEFAULT`). Leaves the current palette untouched if
    /// extraction fails.
    pub fn set_palette_from_assets(&mut self, max_colors: usize) -> Result<(), String> {
        let palette = self.palette_from_assets(max_colors)?;
        self.set_palette(Some(palette));
        Ok(())
    }

    /// Registers an alternate palette in the first free slot (`1..MAX_PALETTES`) for use with
    /// analytic palette regions (`Frame::palette_circle`, `Frame::palette_rect`), sprite palette
    /// masks (`Frame::palette_mask`), and `BubbleVisual` overrides.
    pub fn register_palette(&mut self, palette: Palette) -> Result<palette_regions::PaletteId, String> {
        let id = self.palette_registry.register(&self.gpu, palette)?;
        self.quantize_pass.invalidate_temporal();
        Ok(id)
    }

    /// Replaces or populates palette slot `id` (`0..MAX_PALETTES`) in-place without recreating
    /// textures or bind groups.
    pub fn set_palette_slot(&mut self, id: palette_regions::PaletteId, palette: Palette) -> Result<(), String> {
        self.palette_registry.set_slot(&self.gpu, id, palette)?;
        self.quantize_pass.invalidate_temporal();
        Ok(())
    }

    /// Frees an alternate palette slot (`1..MAX_PALETTES`) so a future `register_palette` can
    /// reuse it. Returns `false` if `id` is `PaletteId::DEFAULT`, out of range, or empty.
    pub fn remove_palette(&mut self, id: palette_regions::PaletteId) -> bool {
        let removed = self.palette_registry.remove(&self.gpu, id);
        if removed {
            self.quantize_pass.invalidate_temporal();
        }
        removed
    }

    /// Returns the palette currently loaded in slot `id`, if any.
    pub fn palette_slot(&self, id: palette_regions::PaletteId) -> Option<&Palette> {
        self.palette_registry.get(id)
    }

    /// Takes tile map `index` away: its layers stop drawing and colliding, their graphics
    /// memory is freed, and so are the sprites the Tiled loader made for its tiles
    /// (`World::unload_tilemap` does the world's part and hands those sprites back). Its index
    /// stays in `world.tilemaps`, as an empty map whose `is_loaded` is false, so that every
    /// other map keeps its index; the next `add_tilemap` takes it. A map loaded through
    /// `Assets` is unloaded with `Assets::unload_tiled`, which also stops watching its files.
    /// Returns false, changing nothing, for an index that holds no map.
    #[cfg(feature = "sim-world")]
    pub fn unload_tilemap(&mut self, world: &mut voidlith_sim::world::World, index: usize) -> bool {
        let Some(tiles) = world.unload_tilemap(index) else { return false };
        self.free_unloaded_tilemap(index, tiles);
        true
    }

    /// Releases the GPU mirror and atlas sprites for a tilemap slot already unloaded from
    /// `World` (such as by `World::unmount_stream_map`), freeing sprites last-first so
    /// reloading the same map reuses identical sprite ids.
    #[cfg(feature = "sim-world")]
    pub fn free_unloaded_tilemap(&mut self, index: usize, tiles: Vec<atlas::Sprite>) {
        self.tilemaps.drop_slot(index);
        // Last first, so that the same map loaded again gets the same ids: the atlas hands
        // out the id freed last first, and a World Save's tile cells and the state hash hold ids.
        for s in tiles.into_iter().rev() {
            self.atlas.free(s);
        }
    }

    /// Releases every level-owned GPU resource: drops GPU mirrors and frees atlas sprites for
    /// each `(index, tiles)` unloaded by `SimState::leave_level` / `World::leave_level` (last
    /// sprite first per map so reloading the same map gets identical sprite ids), and clears
    /// particles, fluid, and paint.
    pub fn leave_level(&mut self, unloaded_tilemaps: impl IntoIterator<Item = (usize, Vec<atlas::Sprite>)>) {
        for (index, tiles) in unloaded_tilemaps {
            self.tilemaps.drop_slot(index);
            for s in tiles.into_iter().rev() {
                self.atlas.free(s);
            }
        }
        self.clear_particles();
        self.clear_fluid();
        self.clear_all_paint();
    }

    /// Moves the terrain's materials on by one tick under time `bubbles`
    /// (`World::simulate_materials`, with the wind of `settings.wind`), shows what the step
    /// gave off (`show_material_effects`) and drops the game's blasts, as `step_world` does.
    /// For code that drives a world itself: the engine moves the world with `step_world`. A
    /// test that only needs the world to move calls `World::simulate_materials`. Returns how
    /// many pixels changed.
    #[cfg(feature = "sim-world")]
    pub fn simulate_materials_with_effects(&mut self, world: &mut voidlith_sim::world::World, tick: u64, bubbles: &voidlith_sim::bubbles::Bubbles) -> u32 {
        let moved = world.simulate_materials(tick, self.settings.wind.x, bubbles);
        self.show_material_effects(world);
        if let Some(terrain) = &mut world.terrain {
            terrain.clear_explosions();
        }
        moved
    }

    /// Shows what the last step of the terrain's materials gave off
    /// (`World::simulate_materials`): every spark and arc becomes a particle, blasts push
    /// the fluid, and while the fluid is on, where the liquid flowed (`MaterialEvents::flow`)
    /// is uploaded for the fluid to be carried by. It leaves the world as it is, so a second
    /// call before the next step shows the same sparks, arcs and blasts again. The engine
    /// calls it once a tick, between the world's own steps (`step_world`); code that drives
    /// a world itself calls `simulate_materials_with_effects`, which steps the materials,
    /// shows what they gave off and drops the game's blasts.
    #[cfg(feature = "sim-world")]
    pub fn show_material_effects(&mut self, world: &voidlith_sim::world::World) {
        if let Some(terrain) = &world.terrain {
            // Blasts, the game's and the powder's, push the fluid out and leave a hot puff.
            if self.settings.fluid.is_some() {
                for b in terrain.fluid_blasts() {
                    for s in [fluid::FluidSplat::Burst { pos: b.pos, speed: 2.0, radius: b.radius * 2.5 }, fluid::FluidSplat::Emit { pos: b.pos, dye: [1.5, 1.0, 0.0, 0.0], radius: b.radius }] {
                        self.fluid.push_pending(true, s);
                    }
                }

                let events = terrain.events();
                let moving = events.total(voidlith_sim::world::events::MaterialEvent::Flowed) > 0;
                self.fluid.show_flow(&self.gpu, events.regions_across(), bytemuck::cast_slice(events.flow()), moving);
            }
            let fire = terrain.fire;
            for spark in terrain.sparks() {
                self.particles.spawn(particles::Spawn { pos: spark.pos, vel: Vec2::new(spark.lean * fire.spark_rise * 0.5, -fire.spark_rise), rgb: spark.rgb, life: fire.spark_life, kind: fire.spark_kind });
            }
            let current = terrain.current;
            for arc in terrain.arcs() {
                self.particles.spawn(particles::Spawn { pos: arc.pos, vel: Vec2::new(arc.lean * current.arc_speed, -current.arc_speed * 0.5), rgb: arc.rgb, life: current.arc_life, kind: current.arc_kind });
            }
        }
    }

    /// Turns y-sorting on for an engine layer (SPEC 8.3), keeping its parallax and paint.
    #[doc(hidden)]
    pub fn y_sort_layer(&mut self, layer: u8) {
        self.layers[layer as usize][2] = 1.0;
        self.layers_dirty = true;
    }

    /// The ambient light, top sky and bottom sky (untinted `self.settings` when `sim-weather`
    /// is disabled).
    #[cfg(not(feature = "sim-weather"))]
    pub fn effective_sky(&self) -> [Color; 3] {
        [self.settings.ambient, self.settings.sky_top, self.settings.sky_bottom]
    }

    /// The ambient light (untinted `self.settings.ambient` when `sim-weather` is disabled).
    #[cfg(not(feature = "sim-weather"))]
    pub fn effective_ambient(&self) -> Color {
        self.settings.ambient
    }

    /// Reads the light at a world point on the CPU (`LightSources::light_at_with_tile_glow`),
    /// combining `world`, live weather/day/flash ambient from `effective_sky`, and tile
    /// sprite glow from `self.atlas`.
    #[allow(clippy::too_many_arguments)]
    #[doc(hidden)]
    pub fn light_at(
        &self,
        world: &voidlith_sim::sim_state::WorldSlot,
        lights: &voidlith_sim::lights::Lights,
        actors: &voidlith_sim::sim_state::ActorsSlot,
        fx: &voidlith_sim::fx::FxPool,
        weather: &voidlith_sim::sim_state::WeatherSlot,
        tick: u64,
        at: Vec2,
    ) -> Color {
        #[cfg(feature = "sim-weather")]
        let ambient = {
            let readings = weather.is_on().then(|| weather.readings());
            let day = weather.day_look();
            weather_look::effective_sky(&self.settings, &self.weather_look, readings.as_ref(), day.map(|d| d.sky), self.flash_level(tick))[0]
        };
        #[cfg(not(feature = "sim-weather"))]
        let ambient = {
            let _ = tick;
            self.settings.ambient
        };
        let sources = voidlith_sim::lights::LightSources {
            world,
            lights,
            actors,
            fx,
            weather,
            ambient,
            gi_strength: self.settings.glow_strength(),
            emissive_scale: self.settings.emissive_scale,
        };
        #[cfg(feature = "sim-world")]
        {
            sources.light_at_with_tile_glow(at, self.atlas.glow_generation, |s| self.atlas.tile_glow(s))
        }
        #[cfg(not(feature = "sim-world"))]
        {
            sources.light_at(at)
        }
    }

    pub fn set_layer(&mut self, layer: u8, cfg: LayerCfg) {
        let paint = if cfg.paint <= MAX_PAINT_LAYERS { cfg.paint } else { 0 };
        self.layers[layer as usize] = [cfg.parallax.x, cfg.parallax.y, if cfg.y_sort { 1.0 } else { 0.0 }, paint as f32];
        self.layers_dirty = true;
    }

    /// Stamps a sprite into paint layer `layer` (1 to `MAX_PAINT_LAYERS`; others are ignored),
    /// where it stays until erased, cleared or evicted (SPEC 13.2). Call it from `update`, not
    /// `draw`: `draw` can run zero or several times a tick, so a stamp there would be lost or
    /// repeated. Stamps are drawn at the next render, in the order they were made.
    pub fn paint(&mut self, layer: u8, stamp: Paint) {
        self.paint_layers.queue(layer, stamp);
    }

    /// Forgets everything painted into paint layer `layer`, and the stamps for it not yet drawn.
    pub fn clear_paint(&mut self, layer: u8) {
        self.paint_layers.clear(layer);
    }

    /// Paint stamps, or pieces of stamps where they cross chunk edges, dropped at the last
    /// render because `max_paint_stamps` or the chunk pool was full.
    pub fn paint_dropped(&self) -> u32 {
        self.paint_layers.dropped()
    }

    /// Adds an image to the atlas. `rgba` is `w * h * 4` bytes, top row first.
    /// When the atlas is full this prints the reason and returns the placeholder; use `add_sprite` to get the error.
    pub fn sprite_from_rgba(&mut self, w: u32, h: u32, rgba: &[u8], pivot: (i32, i32)) -> Sprite {
        match self.add_sprite(w, h, rgba, None, pivot) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("voidlith: {e}");
                Sprite::MISSING
            }
        }
    }

    /// Adds an image to the atlas, with optional per-pixel aux data of the same size:
    /// `rg` = normal (128 = flat; y points down the screen), `b` = emissive strength, `a` = occluder.
    pub fn add_sprite(&mut self, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<Sprite, String> {
        self.atlas.add(&self.gpu, w, h, rgba, aux, pivot)
    }

    /// Adds an image to the atlas with an explicit per-sprite [`TextureFilter`] (`Linear` or `Nearest`).
    pub fn add_sprite_with_filter(&mut self, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32), filter: TextureFilter) -> Result<Sprite, String> {
        self.atlas.add_with_filter(&self.gpu, w, h, rgba, aux, pivot, filter)
    }

    /// Changes the per-sprite texture filter mode (`Linear` or `Nearest`).
    pub fn set_sprite_filter(&mut self, sprite: Sprite, filter: TextureFilter) {
        self.atlas.set_filter(sprite, filter);
    }

    /// Returns the per-sprite texture filter mode.
    pub fn sprite_filter(&self, sprite: Sprite) -> TextureFilter {
        self.atlas.filter(sprite)
    }

    /// Gives a sprite new pixels, size and pivot. Its id, and so everything that draws it, stays valid.
    pub fn replace_sprite(&mut self, sprite: Sprite, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<(), String> {
        self.atlas.replace(&self.gpu, sprite, w, h, rgba, aux, pivot)
    }

    /// Gives a list of sprites to the graphics card once, to be drawn every frame with no
    /// work on the CPU for each sprite, until `remove_batch` (SPEC 8.6). For scenery: the
    /// sprites do not move, but keep every setting they were recorded with, and the effects
    /// that move with time or wind still do. The batch is sorted into chunks of
    /// `BATCH_CHUNK` pixels, and a frame draws only the chunks that touch the view. At most
    /// `MAX_BATCHES`; an error, not a crash, when they are all in use or the batch is too
    /// large. Where a batched sprite and a frame's sprite have the same depth, the frame's
    /// sprite wins.
    pub fn static_batch(&mut self, sprites: &batch::StaticBatch) -> Result<batch::BatchId, String> {
        let fv = self.fluid.vel_view(self.psim_has_fluid, &self.standins);
        let (gpu, layout, atlas, layers, swaps, pushes, al, an) = (
            &self.gpu,
            &self.layouts.sprite,
            &self.atlas,
            &self.layers_buf,
            &self.swap_view,
            &self.pushes_buf,
            &self.atlas_linear,
            &self.atlas_nearest,
        );
        self.batches.add(gpu, atlas, sprites, |fx| Self::make_sprite_bg(gpu, layout, atlas, fx, layers, swaps, pushes, fv, al, an))
    }

    /// Stops drawing a batch and frees its memory. False if it was removed already.
    pub fn remove_batch(&mut self, id: batch::BatchId) -> bool {
        self.batches.remove(id)
    }

    /// Adds a custom pass (SPEC 10.2): a full-screen pass written in WGSL, run at `pass.stage`
    /// in every frame that asks for it with `Frame::pass`. The shader file defines
    /// `fn custom(in: PassIn) -> vec4f`. A file that cannot be read or a shader that does not
    /// compile is refused (rule R10): the message is returned, printed, and kept for the
    /// screen (`shader_errors`), and the game goes on without the pass. At most
    /// `MAX_CUSTOM_PASSES`.
    pub fn custom_pass(&mut self, pass: custom::CustomPass) -> Result<custom::PassId, String> {
        #[cfg(feature = "gfx-custom-shaders")]
        {
            self.add_custom_pass(shader_source::ShaderSource::file(pass.shader), pass.stage, pass.reads)
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            let _ = pass;
            Err("custom passes require the `gfx-custom-shaders` feature".into())
        }
    }

    /// The same with the shader's text at hand, for shaders built into the game. `name`
    /// stands for the file in messages and names the pass's row in the GPU timings. Its
    /// `#include`s are found from the working folder.
    pub fn custom_pass_wgsl(&mut self, name: &str, source: &str, stage: custom::Stage, reads: &[custom::Buf]) -> Result<custom::PassId, String> {
        #[cfg(feature = "gfx-custom-shaders")]
        {
            self.add_custom_pass(shader_source::ShaderSource::text(name, source), stage, reads)
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            let _ = (name, source, stage, reads);
            Err("custom passes require the `gfx-custom-shaders` feature".into())
        }
    }

    #[cfg(feature = "gfx-custom-shaders")]
    fn add_custom_pass(&mut self, src: shader_source::ShaderSource, stage: custom::Stage, reads: &[custom::Buf]) -> Result<custom::PassId, String> {
        if reads.contains(&custom::Buf::History) && self.frame_history.ensure(&self.gpu) {
            self.inspect.mark_dirty();
        }
        let views = scene_views(&self.t, &self.frame_history, &self.standins, &self.linear);
        self.custom.add(&self.gpu, self.shaders.get("common.wgsl"), &mut self.gpu_times, src, stage, reads, &views)
    }

    /// How many custom passes the renderer holds.
    pub fn custom_pass_count(&self) -> usize {
        self.custom.len()
    }

    /// Adds a custom material (SPEC 10.3), or returns the one already compiled from this
    /// file. The WGSL file defines `fn material(in: MaterialIn) -> MaterialOut`, which takes
    /// the place of the body of the sprite fragment shader for sprites drawn with
    /// `SpriteBuilder::material`, and of the tile shader's for tile layers with
    /// `TileLayer::material`. A file that cannot be read or a shader that does not compile is
    /// refused as a custom pass is (rule R10): the message is returned, printed, and kept for
    /// the screen (`shader_errors`), and what would use it is drawn as it would be without.
    /// At most `MAX_MATERIALS`.
    pub fn material(&mut self, path: impl AsRef<std::path::Path>) -> Result<custom_material::MaterialId, String> {
        #[cfg(feature = "gfx-custom-shaders")]
        {
            let name = path.as_ref().to_string_lossy();
            if let Some(id) = self.materials.find(&name) {
                return Ok(id);
            }
            self.add_material(shader_source::ShaderSource::file(&name))
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            let _ = path;
            Err("custom materials require the `gfx-custom-shaders` feature".into())
        }
    }

    /// The same with the shader's text at hand, for materials built into the game. `name`
    /// stands for the file in messages. Each call compiles a new material. Its `#include`s
    /// are found from the working folder.
    pub fn material_wgsl(&mut self, name: &str, source: &str) -> Result<custom_material::MaterialId, String> {
        #[cfg(feature = "gfx-custom-shaders")]
        {
            self.add_material(shader_source::ShaderSource::text(name, source))
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            let _ = (name, source);
            Err("custom materials require the `gfx-custom-shaders` feature".into())
        }
    }

    /// Sets the 256-byte Material Uniform (`Params` at `@group(3) @binding(0)`) for custom
    /// material `id` immediately (SPEC 10.3). Persists across frames until overwritten by
    /// another `set_material_uniform` or `Frame::material_uniform` call. Out-of-range ids are
    /// ignored.
    pub fn set_material_uniform<T: Pod>(&mut self, id: custom_material::MaterialId, value: T) {
        const { assert!(std::mem::size_of::<T>() <= custom_material::MATERIAL_UNIFORM_BYTES, "a material's uniform holds at most 256 bytes") };
        self.materials.set_uniform_bytes(&self.gpu, id, bytemuck::bytes_of(&value));
    }

    #[cfg(feature = "gfx-custom-shaders")]
    fn add_material(&mut self, src: shader_source::ShaderSource) -> Result<custom_material::MaterialId, String> {
        let name = src.name().to_string();
        self.materials.add(&self.gpu, &self.shaders, src).map_err(|e| self.custom.refuse(&name, e))
    }

    /// Compiles again every custom pass and material whose file, or a file it includes, was
    /// saved since it was last compiled (SPEC 10.4). One that compiles takes the place of the
    /// old one at once, with the same id, and its earlier messages leave the screen; one that
    /// does not keeps its old pipelines, and the message, with the file and line, is printed
    /// and kept for the screen (`shader_errors`) and returned. `HotReload` polls this every 30
    /// displayed frames (through `Assets::reload_changed`) while `HotReload::enabled` is on. Looking costs
    /// a `(mtime, len)` stamp for each file a shader read.
    ///
    /// The engine's own shaders are looked at too, in the checkout's `shaders/` folder or the
    /// one `set_engine_shader_dir` gives (SPEC 10.4). When one of them was saved, the core
    /// engine pipelines and every already-materialized lazy pipeline are built again from the
    /// new text, and the custom passes and materials built on what changed are compiled again
    /// after them. A mistake keeps every old pipeline, and the text that built them, and is
    /// reported as a game's shader is.
    pub fn reload_shaders(&mut self) -> custom::ShaderReload {
        #[cfg(not(feature = "gfx-hot-reload"))]
        {
            custom::ShaderReload::default()
        }
        #[cfg(feature = "gfx-hot-reload")]
        {
            let mut out = custom::ShaderReload::default();
            let mut failed = Vec::new();
            let engine = self.reload_engine_shaders(&mut out.reloaded, &mut failed);
            #[cfg(feature = "gfx-custom-shaders")]
            {
                let common = engine.contains(&"common.wgsl");
                let under_materials = engine.iter().any(|f| matches!(*f, "common.wgsl" | "material.wgsl" | "paint_read.wgsl" | "sprite.wgsl" | "tilemap.wgsl"));
                self.custom.reload(&self.gpu, self.shaders.get("common.wgsl"), common, &mut out.reloaded, &mut failed);
                self.materials.reload(&self.gpu, &self.shaders, under_materials, &mut out.reloaded, &mut failed);
                #[cfg(feature = "sim-actors")]
                self.script_materials.retry_saved_files();
            }
            #[cfg(not(feature = "gfx-custom-shaders"))]
            let _ = engine;
            for name in &out.reloaded {
                self.custom.forget(name);
            }
            for (name, msg) in failed {
                out.errors.push(self.custom.refuse(&name, msg));
            }
            out
        }
    }

    /// Rebuilds the core engine pipelines and every already-materialized lazy pipeline if one
    /// of the engine's shader files was saved with a new text, and returns the names of the
    /// files that changed, or none if nothing changed or the new text does not compile. Each
    /// changed file's path goes to `done`; a failure goes to `failed`, under one name, and
    /// leaves the old pipelines and text.
    #[cfg(feature = "gfx-hot-reload")]
    fn reload_engine_shaders(&mut self, done: &mut Vec<String>, failed: &mut Vec<(String, String)>) -> Vec<&'static str> {
        const OWNER: &str = "the engine's shaders";
        let changes = self.shaders.look();
        if changes.is_empty() {
            return Vec::new();
        }
        let names: Vec<&'static str> = changes.iter().map(|c| c.0).collect();
        let next = self.shaders.with(changes);
        let mask = self.pipes.lazy_mask();
        let rebuilt = Build::attempt(&self.gpu, &next, |b| {
            let pipes = Pipelines::build(b, &self.layouts, self.output_format, mask);
            // Each pass's address goes with what it staged, so installing cannot hand one pass
            // another's pipelines should `passes` and `passes_mut` ever disagree.
            let staged: Vec<(*const (), optional_pass::Staged)> = self.passes().into_iter().map(|p| (pass_addr(p), p.rebuild_pipes(b, &self.layouts))).collect();
            (pipes, staged)
        });
        match rebuilt {
            Ok((pipes, staged)) => {
                self.pipes = pipes;
                for (pass, (addr, pipes)) in self.passes_mut().into_iter().zip(staged) {
                    assert_eq!(pass_addr(pass), addr, "passes and passes_mut list the Optional Passes in the same order");
                    pass.install_pipes(pipes);
                }
            }
            Err(e) => {
                failed.push((OWNER.to_string(), format!("engine shaders not reloaded, the old ones stay: {e}")));
                return Vec::new();
            }
        }
        self.custom.forget(OWNER);
        done.extend(names.iter().map(|f| next.path(f)));
        self.shaders = next;
        names
    }

    /// Reads the engine's own shaders from `dir` when they are saved, in place of the
    /// checkout's `shaders/` folder, or from no folder with `None`. The next `reload_shaders`
    /// reads every file there and builds the engine's pipelines again if any differs from the
    /// text in use. For tools and tests that work on a copy of the engine's shaders.
    pub fn set_engine_shader_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.shaders.set_dir(dir);
    }

    /// The folder the engine's own shaders are read again from, if there is one: the
    /// checkout's `shaders/` while the engine was built from a checkout that still has it.
    pub fn engine_shader_dir(&self) -> Option<&std::path::Path> {
        self.shaders.dir()
    }

    /// How many custom materials the renderer holds.
    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    /// How many sprites the last frame drew with a custom material.
    pub fn material_sprite_count(&self) -> usize {
        self.materials.count()
    }

    /// Name of the active GPU adapter (e.g. for diagnostics and bug reports).
    pub fn adapter_name(&self) -> &str {
        &self.gpu.info.name
    }

    /// Custom passes and materials refused, or not reloaded, since the last
    /// `take_shader_errors`, at most eight, newest last.
    /// The engine shows them on the debug layer while there are any.
    pub fn shader_errors(&self) -> &[String] {
        self.custom.errors()
    }

    /// The sink behind `shader_errors`, for the debug layer's error panel to keep a mark in.
    #[doc(hidden)]
    pub fn shader_error_sink(&self) -> &voidlith_sim::error_sink::ErrorSink {
        self.custom.error_sink()
    }

    /// Takes the refusals, which also clears them from the screen.
    pub fn take_shader_errors(&mut self) -> Vec<String> {
        self.custom.take_errors()
    }

    /// How many static batches the renderer keeps.
    /// How many translucent sprites (`SpriteBuilder::translucent`) the last frame drew.
    pub fn translucent_count(&self) -> usize {
        self.translucent.count()
    }

    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }

    /// The chunks of static batches that held a sprite and were drawn in the last frame,
    /// and the draw calls they took: one for each run of chunks in a row.
    pub fn batch_chunks_drawn(&self) -> (u32, u32) {
        (self.batches.chunks_drawn, self.batches.draws)
    }

    /// Frees a sprite so its atlas space and id can be reused. See `Atlas::free`.
    pub fn free_sprite(&mut self, sprite: Sprite) -> bool {
        self.atlas.free(sprite)
    }

    /// Keeps a palette swap set and returns it, for sprites to name with `.swap(set)`: up to
    /// `MAX_SWAP_PAIRS` pairs of colours as `0xRRGGBB`, each "from" colour shown as its "to"
    /// colour. A sprite's pixels are matched exactly, so give the colours the art uses. At
    /// most `MAX_SWAP_SETS` sets.
    pub fn add_swap_set(&mut self, pairs: &[(u32, u32)]) -> Result<frame::SwapSet, String> {
        if self.swap_sets as usize >= frame::MAX_SWAP_SETS {
            return Err(format!("all {} palette swap sets are taken", frame::MAX_SWAP_SETS));
        }
        let set = frame::SwapSet(self.swap_sets);
        self.set_swap_set(set, pairs)?;
        self.swap_sets += 1;
        Ok(set)
    }

    /// Gives a swap set new pairs. Every sprite that names it shows them from the next frame.
    pub fn set_swap_set(&mut self, set: frame::SwapSet, pairs: &[(u32, u32)]) -> Result<(), String> {
        if pairs.len() > frame::MAX_SWAP_PAIRS {
            return Err(format!("a palette swap set holds at most {} pairs, not {}", frame::MAX_SWAP_PAIRS, pairs.len()));
        }
        if set.0 as usize >= frame::MAX_SWAP_SETS {
            return Err(format!("there is no swap set {}", set.0));
        }
        let mut row = [0u8; 2 * frame::MAX_SWAP_PAIRS * 4];
        let rgb = |v: u32| [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255];
        for (i, &(from, to)) in pairs.iter().enumerate() {
            row[i * 8..i * 8 + 4].copy_from_slice(&rgb(from));
            row[i * 8 + 4..i * 8 + 8].copy_from_slice(&rgb(to));
        }
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &self.swap_tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: set.0 as u32, z: 0 }, aspect: wgpu::TextureAspect::All },
            &row,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row.len() as u32), rows_per_image: None },
            wgpu::Extent3d { width: 2 * frame::MAX_SWAP_PAIRS as u32, height: 1, depth_or_array_layers: 1 },
        );
        Ok(())
    }

    /// Keeps a font for `frame.text_in` and returns its id: the slot of a font `remove_font`
    /// removed, if there is one, else a new one.
    pub fn add_font(&mut self, font: font::Font) -> font::FontId {
        if let Some(slot) = self.free_fonts.pop() {
            self.data.fonts[slot as usize] = font;
            return font::FontId(slot);
        }
        self.data.fonts.push(font);
        font::FontId((self.data.fonts.len() - 1) as u16)
    }

    /// `add_font`, returning the lease that `remove_font` takes.
    pub fn add_font_leased(&mut self, font: font::Font) -> font::FontLease {
        font::FontLease(self.add_font(font))
    }

    /// Forgets the font `lease` was made for: from then on `font(id)` is the built-in font, as
    /// for an id that never was, and the next `add_font` takes the slot. Its glyph sprites stay
    /// in the atlas until freed (`Assets::unload_font` does both). A font from `add_font`,
    /// `font_from_rgba`, `font_from_bmfont` or `small_font` has no lease, so it stays.
    ///
    /// A bare `FontId` does not remove a font:
    ///
    /// ```compile_fail
    /// # fn f(r: &mut voidlith_gfx::Renderer) {
    /// r.remove_font(voidlith_gfx::font::FontId(1));
    /// # }
    /// ```
    pub fn remove_font(&mut self, lease: font::FontLease) {
        let slot = lease.id().0;
        self.data.fonts[slot as usize] = self.data.fonts[0].clone();
        self.free_fonts.push(slot);
    }

    /// The font `id`, or the built-in one if there is no such font.
    pub fn font(&self, id: font::FontId) -> &font::Font {
        self.data.fonts.get(id.0 as usize).unwrap_or(&self.data.fonts[0])
    }

    /// Registers or updates an inline **Rich Text** sprite icon named `name` (1..=32 UTF-8 bytes),
    /// usable inside `{icon:name}` markup tags. Up to `MAX_TEXT_ICONS` icons may be registered.
    pub fn register_icon(&mut self, name: &str, sprite: Sprite) -> Result<(), String> {
        let Some((size, pivot)) = self.atlas.extent(sprite) else {
            return Err(format!("sprite {} is not in the atlas", sprite.0));
        };
        self.data.icons.register(name, sprite, size, pivot)
    }

    /// Removes all registered inline **Rich Text** icons (`register_icon`). Does not clear
    /// button-icon sheets registered via `set_button_icons`.
    pub fn clear_icons(&mut self) {
        self.data.icons.clear();
    }

    /// Registers a button-icon sprite sheet whose tags name controls per pad family (e.g.
    /// `xbox_south`/`xbox_a`, `playstation_south`/`ps_cross`, `nintendo_south`/`nintendo_b`,
    /// `generic_south`, shared `dpad`/`ls`/`rs`, `key_space`, `mouse_left`) for inline
    /// **Rich Text** button pictures. Returns the pure-CPU `ButtonIconSet` bitmask to pass
    /// to `Input::set_button_icons` (or use `Ctx::set_button_icons` / `Engine::set_button_icons`
    /// to wire both in one call). Validates every matching tag before mutating state.
    pub fn set_button_icons(&mut self, sheet: &voidlith_sim::assets::SpriteSheet) -> Result<voidlith_sim::input::ButtonIconSet, String> {
        use voidlith_sim::input::{ButtonIconSet, ButtonIconSlot, ButtonIconTag, PadFamily, parse_button_icon_tag};

        let mut next = rich_text::ButtonIcons::new();
        let mut set = ButtonIconSet::EMPTY;

        // Pass 1: shared family-agnostic pad tags fill all four families as fallbacks.
        for tag in &sheet.tags {
            let Some(ButtonIconTag::SharedPad(icon)) = parse_button_icon_tag(&tag.name) else {
                continue;
            };
            let &sprite = sheet
                .frames
                .get(tag.from)
                .ok_or_else(|| format!("button icon tag {:?} references missing frame {}", tag.name, tag.from))?;
            let (size, pivot) = self
                .atlas
                .extent(sprite)
                .ok_or_else(|| format!("sprite {} for button icon tag {:?} is not in the atlas", sprite.0, tag.name))?;
            for family in PadFamily::ALL {
                let slot = ButtonIconSlot::Pad(family, icon);
                next.set(slot, sprite, size, pivot);
                set.insert(slot);
            }
        }

        // Pass 2: specific family, keyboard, and mouse tags override any shared fallback.
        for tag in &sheet.tags {
            let Some(ButtonIconTag::Slot(slot)) = parse_button_icon_tag(&tag.name) else {
                continue;
            };
            let &sprite = sheet
                .frames
                .get(tag.from)
                .ok_or_else(|| format!("button icon tag {:?} references missing frame {}", tag.name, tag.from))?;
            let (size, pivot) = self
                .atlas
                .extent(sprite)
                .ok_or_else(|| format!("sprite {} for button icon tag {:?} is not in the atlas", sprite.0, tag.name))?;
            next.set(slot, sprite, size, pivot);
            set.insert(slot);
        }

        self.data.icons.set_button_icons(next);
        Ok(set)
    }

    /// Removes all button icons registered via `set_button_icons`.
    pub fn clear_button_icons(&mut self) {
        self.data.icons.clear_button_icons();
    }

    /// Measures **Rich Text** layout purely on the CPU (no GPU work): strips markup tags,
    /// counts each registered `{icon:name}` as 1 visible character with its sprite width, and
    /// wraps within `width` pixels (`width <= 0.0` or non-finite breaks only on `\n`).
    pub fn measure_rich_text(&self, font: font::FontId, width: f32, text: &str) -> RichTextMetrics {
        rich_text::measure(self.font(font), &self.data.icons, width, text)
    }

    /// Measures a formatted `input` hint template through **Rich Text** with zero heap allocations.
    pub fn measure_hint(&self, input: &voidlith_sim::input::Input, font: font::FontId, width: f32, template: &str) -> RichTextMetrics {
        let mut buf = voidlith_sim::types::StackStr::<512>::new();
        input.write_hint(template, &mut buf);
        self.measure_rich_text(font, width, buf.as_str())
    }

    /// Puts a font in place of font `id`, for a reload: text drawn from then on uses it.
    #[doc(hidden)]
    pub fn set_font(&mut self, id: font::FontId, font: font::Font) {
        if let Some(f) = self.data.fonts.get_mut(id.0 as usize) {
            *f = font;
        }
    }

    /// Makes a font from an image of `w` by `h` straight-alpha RGBA pixels laid out as `grid`
    /// says, one sprite per glyph. Not watched; `Assets::load_font` loads one from a file that is.
    pub fn font_from_rgba(&mut self, w: u32, h: u32, rgba: &[u8], grid: &font::FontGrid) -> Result<font::FontId, String> {
        let glyphs = font::cut_grid(w, h, rgba, grid)?;
        let drawn = self.upload_glyphs(&glyphs, &mut Vec::new())?;
        let f = font::Font::assemble(&glyphs, &drawn, grid.line(), &grid.kerning);
        Ok(self.add_font(f))
    }

    /// Makes a font from the bytes of a BMFont `.fnt` file (text, XML or binary form) and its
    /// page images, in page order, as straight-alpha RGBA. Not watched; `Assets::load_bmfont`
    /// loads one from files that are.
    pub fn font_from_bmfont(&mut self, fnt: &[u8], pages: &[(u32, u32, Vec<u8>)]) -> Result<font::FontId, String> {
        let bm = font::parse_bmfont(fnt)?;
        if pages.len() < bm.pages.len() {
            return Err(format!("the font has {} pages but {} images were given", bm.pages.len(), pages.len()));
        }
        let glyphs = font::cut_bmfont(&bm, pages)?;
        let drawn = self.upload_glyphs(&glyphs, &mut Vec::new())?;
        Ok(self.add_font(font::Font::assemble(&glyphs, &drawn, bm.line_height, &bm.kerning)))
    }

    /// The built-in font with lower case: printable ASCII, proportional, in cells of 6 by 7,
    /// lines 8 apart, with a little kerning (`font::SMALL_KERNING`). Its picture,
    /// `assets/fonts/small.png`, is built into the library, and its glyphs go into the atlas
    /// the first time this is called; later calls return the same id. If the atlas has no
    /// room, the error is printed and the 3×5 font is returned instead.
    pub fn small_font(&mut self) -> font::FontId {
        if let Some(id) = self.small_font {
            return id;
        }
        let made = voidlith_sim::assets::decode_png_bytes(font::SMALL_PNG).and_then(|(w, h, rgba)| {
            let grid = font::small_grid();
            let glyphs = font::cut_grid(w, h, &rgba, &grid)?;
            let drawn = self.upload_glyphs_inner(&glyphs, &mut Vec::new(), false)?;
            let f = font::Font::assemble(&glyphs, &drawn, grid.line(), &grid.kerning);
            Ok(self.add_font(f))
        });
        let id = made.unwrap_or_else(|e| {
            eprintln!("voidlith: the built-in small font did not fit: {e}");
            font::FontId::BUILTIN
        });
        self.small_font = Some(id);
        id
    }

    /// Puts glyphs in the atlas. Glyph `i` rewrites `sprites[i]` in place when it has one; a
    /// glyph whose cell is now empty keeps its old sprite (so its id stays valid) but draws
    /// nothing. On an error, sprites added by this call are freed.
    #[doc(hidden)]
    pub fn upload_glyphs(&mut self, glyphs: &[font::GlyphImage], sprites: &mut Vec<Option<Sprite>>) -> Result<Vec<Option<Sprite>>, String> {
        self.upload_glyphs_inner(glyphs, sprites, true)
    }

    fn upload_glyphs_inner(&mut self, glyphs: &[font::GlyphImage], sprites: &mut Vec<Option<Sprite>>, track_colors: bool) -> Result<Vec<Option<Sprite>>, String> {
        let (mut drawn, mut added) = (Vec::with_capacity(glyphs.len()), Vec::new());
        let mut fail = None;
        for (i, g) in glyphs.iter().enumerate() {
            if g.w == 0 {
                drawn.push(None);
                continue;
            }
            let result = match sprites.get(i).copied().flatten() {
                Some(s) => self.replace_sprite(s, g.w, g.h, &g.rgba, None, (0, 0)).map(|()| s),
                None => {
                    let res = if track_colors {
                        self.add_sprite(g.w, g.h, &g.rgba, None, (0, 0))
                    } else {
                        self.atlas.add_internal(&self.gpu, g.w, g.h, &g.rgba, None, (0, 0))
                    };
                    res.inspect(|&s| added.push((i, s)))
                }
            };
            match result {
                Ok(s) => drawn.push(Some(s)),
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = fail {
            for (_, s) in added {
                self.free_sprite(s);
            }
            return Err(e);
        }
        sprites.resize(glyphs.len().max(sprites.len()), None);
        for (i, s) in added {
            sprites[i] = Some(s);
        }
        Ok(drawn)
    }

    /// Breaks a sprite into particles, one for every opaque texel, each in its texel's colour.
    /// Give it the sprite and position that were drawn, and stop drawing the sprite: the pieces
    /// take its place from the next frame. They are ordinary particles of `Shatter::kind`, so
    /// they are lit, bounce off whatever is solid and fade out at the end of their life.
    /// Returns the number of pieces, or 0 if nothing was spawned: at most 16 sprites per
    /// frame, and none with more texels than there are particles.
    ///
    /// The position is taken as on a layer that scrolls with the camera (parallax 1).
    pub fn shatter(&mut self, s: Shatter) -> u32 {
        self.queue_shatter(s, 0)
    }

    /// The reverse of `shatter`: pieces fly in along the path they would have left by and
    /// build the sprite, which is whole after `ticks` ticks. Start drawing the sprite then:
    /// the pieces last exactly that long. With the seed and kind a sprite was shattered with,
    /// it comes back the way it went, except that flying in the pieces pass through solids.
    /// Returns the number of pieces, as `shatter` does.
    pub fn assemble(&mut self, s: Shatter, ticks: u32) -> u32 {
        self.queue_shatter(s, ticks.max(1))
    }

    /// The world position of the middle of the sprite a `Shatter` describes. An explosion's
    /// `origin` is measured from here, so `hit - gfx.center_of(&what)` throws the pieces away
    /// from the point `hit`.
    pub fn center_of(&self, s: &Shatter) -> Vec2 {
        let (w, h) = self.atlas.size(s.sprite);
        self.shatter_top_left(s) + Vec2::new(w as f32, h as f32) * 0.5
    }

    /// Where the sprite shader puts the sprite's first texel (shaders/sprite.wgsl).
    fn shatter_top_left(&self, s: &Shatter) -> Vec2 {
        let size = self.atlas.size(s.sprite);
        let mut pivot = self.atlas.pivot(s.sprite);
        if s.flip_x {
            pivot.0 = size.0 as i32 - pivot.0;
        }
        if s.flip_y {
            pivot.1 = size.1 as i32 - pivot.1;
        }
        (s.pos + 0.5).floor() - Vec2::new(pivot.0 as f32, pivot.1 as f32)
    }

    fn queue_shatter(&mut self, s: Shatter, ticks: u32) -> u32 {
        let top_left = self.shatter_top_left(&s);
        self.particles.queue_shatter(&s, top_left, self.atlas.size(s.sprite), self.atlas.opaque_texels(s.sprite), ticks)
    }

    /// Emits a GPU-expanded Particle Burst on the next rendered frame. Up to
    /// `MAX_BURSTS` per frame (shared with `Frame::burst`); excess bursts are dropped and
    /// counted in `Renderer::dropped`. When `fluid_push > 0` or `distortion > 0`, also couples
    /// a radial fluid blast and/or distortion ring. A burst with `count == 0` is a no-op.
    pub fn burst(&mut self, b: particles::Burst) {
        if b.count == 0 {
            return;
        }
        if self.pending_bursts.len() < self.pending_bursts.capacity() {
            self.pending_bursts.push(b);
        } else {
            self.pending_burst_dropped += 1;
        }
    }

    /// Builds a sprite from rows of characters, like ASCII art. `legend` maps a character
    /// to `0xRRGGBB`; any character not in the legend is transparent.
    pub fn sprite_from_rows(&mut self, rows: &[&str], legend: &[(char, u32)], pivot: (i32, i32)) -> Sprite {
        let h = rows.len() as u32;
        let w = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0) as u32;
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (y, row) in rows.iter().enumerate() {
            for (x, ch) in row.chars().enumerate() {
                if let Some(&(_, rgb)) = legend.iter().find(|(c, _)| *c == ch) {
                    let i = (y * w as usize + x) * 4;
                    px[i..i + 4].copy_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]);
                }
            }
        }
        self.sprite_from_rgba(w, h, &px, pivot)
    }

    /// Writes where the sky ends over each column of the internal image into the sky line
    /// texture, for wet ground, when it differs from what was written last. A column with no
    /// ground in it gets a height below anything drawn.
    #[cfg(all(feature = "sim-world", feature = "sim-weather"))]
    fn upload_sky_columns(&mut self, world: &voidlith_sim::world::World, origin: Vec2) {
        let w = self.internal.0 as usize;
        let mut changed = self.sky_columns.len() != w;
        if changed {
            self.sky_columns.clear();
            self.sky_columns.resize(w, f32::NAN);
        }
        for x in 0..w {
            let y = world.sky_y(origin.x + x as f32 + 0.5);
            let y = if y.is_finite() { y } else { 1.0e9 };
            if self.sky_columns[x] != y {
                self.sky_columns[x] = y;
                changed = true;
            }
        }
        if changed {
            self.gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &self.t.sky_line.tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                bytemuck::cast_slice(&self.sky_columns),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w as u32 * 4), rows_per_image: None },
                wgpu::Extent3d { width: w as u32, height: 1, depth_or_array_layers: 1 },
            );
        }
    }

    /// The view of the last drawn frame: its centre in world pixels, and half its size (the
    /// visible world size at the last frame's zoom, without the guard band).
    pub fn last_view(&self) -> (Vec2, Vec2) {
        let view = if self.last_view.world_size.x > 0.0 && self.last_view.world_size.y > 0.0 { self.last_view.world_size } else { self.virtual_size() };
        let half = view * 0.5;
        let zoom = self.data.camera_zoom.max(1e-3);
        (self.last_origin + Vec2::splat(self.cfg.guard as f32 / zoom) + half, half)
    }

    /// View geometry snapshot for pure-CPU [`weather_look::WeatherLook`] presentation.
    #[cfg(feature = "sim-weather")]
    fn weather_view(&self) -> weather_look::WeatherView {
        let (centre, half) = self.last_view();
        weather_look::WeatherView {
            origin: self.last_origin,
            centre,
            half,
            internal: self.internal,
            tick_rate: self.tick_rate,
        }
    }

    /// The ambient light, top sky and bottom sky after the last weather update's cover,
    /// storm, day clock and lightning flash (SPEC 9.4, 15.5), derived from `self.settings`
    /// without mutating it.
    #[cfg(feature = "sim-weather")]
    pub fn effective_sky(&self) -> [Color; 3] {
        self.weather_look.effective_sky(&self.settings)
    }

    /// The ambient light after the last weather update's cover, storm, day clock and
    /// lightning flash, derived from `self.settings` without mutating it.
    #[cfg(feature = "sim-weather")]
    pub fn effective_ambient(&self) -> Color {
        self.weather_look.effective_ambient(&self.settings)
    }

    /// How bright the flash of lightning is at `tick`: 0 none, 1 a full ground strike.
    #[cfg(feature = "sim-weather")]
    pub fn flash_level(&self, tick: u64) -> f32 {
        self.weather_look.flash_level(tick)
    }

    /// Presentation-only player comfort overrides currently applied to this renderer (ADR-0015).
    pub fn comfort(&self) -> voidlith_sim::prefs::ComfortPrefs {
        self.comfort
    }

    /// Updates presentation-only player comfort overrides (clamping `shake_scale` to `0.0..=1.0`).
    /// Never mutates author `Settings`, `WorldSave`, or simulation state.
    pub fn set_comfort(&mut self, mut comfort: voidlith_sim::prefs::ComfortPrefs) {
        comfort.shake_scale = voidlith_sim::prefs::clamp_unit(comfort.shake_scale);
        self.comfort = comfort;
    }

    /// Effective flash reduction evaluated at presentation time as
    /// `author_settings.reduce_flashes || player_prefs.comfort.reduce_flashes` (ADR-0015).
    pub fn effective_reduce_flashes(&self) -> bool {
        self.settings.reduce_flashes || self.comfort.reduce_flashes
    }

    /// Whether the frames of this tick are drawn as impact frames, in the four flash colours.
    #[cfg(feature = "sim-weather")]
    pub fn impact_frame(&self) -> bool {
        !self.effective_reduce_flashes() && self.weather_look.is_impact() && self.palette().is_some()
    }

    /// How many drips, steam and debris started in the last tick.
    #[cfg(feature = "sim-weather")]
    pub fn effects_spawned(&self) -> u32 {
        self.weather_look.effects_spawned()
    }

    /// Shows a lightning strike that happened at `tick`, forwarding to `WeatherLook::lightning_with_reduce`.
    #[cfg(feature = "sim-weather")]
    pub fn lightning(&mut self, pos: Vec2, ground: bool, tick: u64) {
        let view = self.weather_view();
        let reduce = self.effective_reduce_flashes();
        self.weather_look.lightning_with_reduce(pos, ground, tick, view, reduce, &mut self.particles);
    }

    /// Shows purely visual weather presentation for one tick of `weather` (bolts, sky tint,
    /// wetness, impact frames, rain/snow/drips/debris) without emitting deterministic `FxPool`
    /// impulses (which `step_sim` already queued).
    #[cfg(feature = "sim-weather")]
    pub fn present_weather_visuals(&mut self, world: &mut voidlith_sim::sim_state::WorldSlot, weather: &voidlith_sim::weather::WeatherSim, tick: u64) {
        let view = self.weather_view();
        let reduce = self.effective_reduce_flashes();
        self.weather_look.present_with_reduce(world, weather, tick, view, &self.settings, reduce, &mut self.particles);
    }

    /// Storm `FxPool` strengths derived from `self.weather_look` and `self.settings.reduce_flashes`.
    #[cfg(feature = "sim-weather")]
    pub fn storm_fx(&self) -> voidlith_sim::weather::StormFx {
        let look = &self.weather_look;
        voidlith_sim::weather::StormFx {
            thunder_ring: look.thunder_ring,
            thunder_ticks: look.thunder_ticks,
            thunder_shake: look.thunder_shake,
            flash_colour: look.flash_colour,
            flash_intensity: if self.settings.reduce_flashes { 0.9 } else { 1.8 },
        }
    }

    /// Shows one tick of `weather` for standalone callers outside `Engine`: emits thunder and
    /// ground-strike `FxPool` impulses and forwards visual presentation to `WeatherLook::present_with_reduce`.
    #[cfg(feature = "sim-weather")]
    pub fn present_weather(&mut self, world: &mut voidlith_sim::sim_state::WorldSlot, weather: &voidlith_sim::weather::WeatherSim, tick: u64, fx: &mut voidlith_sim::fx::FxPool) {
        let view = self.weather_view();
        let reduce = self.effective_reduce_flashes();
        voidlith_sim::weather::emit_storm_fx_with(weather, view.centre, view.half, self.storm_fx(), fx);
        self.weather_look.present_with_reduce(world, weather, tick, view, &self.settings, reduce, &mut self.particles);
    }

    /// Shows weather `readings` alone at `tick`, forwarding to `WeatherLook::apply_with_reduce`.
    #[cfg(feature = "sim-weather")]
    pub fn apply_weather(&mut self, world: &mut voidlith_sim::sim_state::WorldSlot, readings: Option<&voidlith_sim::weather::Readings>, tick: u64) {
        let view = self.weather_view();
        let reduce = self.effective_reduce_flashes();
        self.weather_look.apply_with_reduce(world, readings, tick, view, &self.settings, reduce, &mut self.particles);
    }

    /// The camera centre passed to `Frame::camera` on the last drawn frame (`Vec2::ZERO` before the first frame).
    pub fn last_camera(&self) -> Vec2 {
        self.data.camera
    }

    /// Output upscale ratio (`dst / virtual`) of the last drawn frame, or `1.0` before the first frame.
    pub fn last_scale(&self) -> f32 {
        self.last_view.scale()
    }

    /// Where the last drawn frame's virtual picture sits in the window: its top-left corner and its size,
    /// in window pixels. Zero before the first frame.
    #[doc(hidden)]
    pub fn last_output_rect(&self) -> (Vec2, Vec2) {
        (self.last_view.dst_origin, self.last_view.dst_size)
    }

    /// Number of lights rendered on the last drawn frame (placed, actor-carried, map, weather, FX, and `Frame::light`).
    pub fn last_light_count(&self) -> usize {
        self.data.lights.len()
    }

    /// How many pixels a frame that shows `film` in place of `world` draws as the film's,
    /// from the last drawn frame's camera (SPEC 6). It runs the work a frame does to mark
    /// them, in the memory the renderer keeps for it, so a test can count that work's
    /// allocations without wgpu's.
    #[cfg(feature = "gfx-foresight")]
    #[doc(hidden)]
    pub fn film_marks(&mut self, world: &voidlith_sim::world::World, film: film::Future<'_>) -> usize {
        let view = film::View { origin: self.last_origin, internal: self.internal, guard: self.cfg.guard, virt: self.cfg.virtual_size, layers: &self.layers };
        self.film.mark(view, world, film.world, film::Playing { run: film.run, tick: film.tick, ticks: film.ticks })
    }

    /// How many Moving Solids are in view now, from the last drawn frame's camera (SPEC 15.3). It runs the work a frame
    /// does to pick them, on the stack, so a test can count that work's allocations without wgpu's.
    #[cfg(feature = "sim-world")]
    pub fn moving_solids_in_view(&self, world: &voidlith_sim::world::World) -> usize {
        solids_gpu::in_view(&world.solids, &self.layers, self.last_origin, self.internal)
    }

    pub fn virtual_size(&self) -> Vec2 {
        Vec2::new(self.cfg.virtual_size.0 as f32, self.cfg.virtual_size.1 as f32)
    }

    pub fn internal_size(&self) -> (u32, u32) {
        self.internal
    }

    /// Sets the time the next frame is drawn at: the tick, how far into it, and ticks a
    /// second. The engine does this every frame; call it when drawing by hand with
    /// `Headless`, to draw time-driven effects (wobble, haze, wind) at a chosen moment.
    /// It sets the world's tick (`set_world_tick`) to `tick` as well, and animated tiles'
    /// clock (`set_tile_clock`) to the time `tick` and `alpha` come to.
    pub fn set_time(&mut self, tick: u64, alpha: f32, tick_rate: f32) {
        self.tick = tick;
        self.world_tick = tick;
        self.alpha = alpha;
        self.tick_rate = tick_rate;
        self.tile_ms = ((tick as f64 + alpha as f64) * 1000.0 / tick_rate as f64) as u64;
    }

    /// Sets the ticks the world has moved, which stand still while it is held
    /// (`Time::pause_world`) and go back with a rewind: the clock the colour cycles
    /// (`Settings::cycles`) and Terrain Liquid surface waves turn by and the wind's gusts
    /// blow by (for particles and sway). The engine sets it from `Time::world_ticks` after
    /// `set_time` every frame.
    pub fn set_world_tick(&mut self, tick: u64) {
        self.world_tick = tick;
    }

    /// Sets the time, in ms, animated tiles show their frames by, tile layers and tile
    /// objects alike. The engine sets it every frame, after `set_time`, to the clock
    /// collision sees them by (`Time::tile_clock_ms`), with no alpha, so a tile is drawn in
    /// exactly the frame it is solid by, held world or not; its frames change on ticks, as
    /// its solidity does.
    pub fn set_tile_clock(&mut self, ms: u64) {
        self.tile_ms = ms;
    }

    #[doc(hidden)]
    pub fn set_window_size(&mut self, out_size: (u32, u32)) {
        self.window_size = UVec2::new(out_size.0, out_size.1);
    }

    /// Starts recording a frame.
    pub fn begin_frame(&mut self) -> Frame<'_> {
        let reduce_flashes = self.effective_reduce_flashes();
        self.data.clear();
        self.data.reduce_flashes = reduce_flashes;
        self.data.prims.pixel_snap = self.settings.pixel_snap;
        self.data.clip_virtual = self.cfg.virtual_size;
        self.data.window = self.window_size;
        let virt = self.virtual_size();
        let time = (self.tick as f32 + self.alpha) / self.tick_rate;
        Frame { d: &mut self.data, alpha: self.alpha, virt, guard: self.cfg.guard, time, tick: self.tick as u32, input: None, tuning: None, locale: None, rewinding: false }
    }

    /// Converts a window position in physical pixels to a world position, using the last frame's view.
    pub fn window_to_world(&self, px: Vec2) -> Vec2 {
        self.last_view.to_world(px)
    }

    /// Converts a window position in physical pixels to virtual screen pixels (`0..virtual_size`),
    /// using the last frame's letterboxed view (or the current window size before the first frame).
    pub fn window_to_screen(&self, px: Vec2) -> Vec2 {
        if self.last_view.dst_size.x > 0.0 && self.last_view.dst_size.y > 0.0 {
            return self.last_view.to_screen(px);
        }
        let out_size = (self.window_size.x.max(1), self.window_size.y.max(1));
        frame_plan::compute_view(
            self.cfg.virtual_size,
            self.cfg.guard,
            out_size,
            Vec2::ZERO,
            1.0,
            Vec2::ZERO,
            self.settings.pixel_snap,
            self.settings.scaling,
        )
        .view
        .to_screen(px)
    }

    /// Pushes the fluid from the tick (`update`, scripts, effects): adds `velocity`, pixels a
    /// tick, in a disc. It reaches the grid in the next frame. Nothing while the fluid is off.
    pub fn fluid_impulse(&mut self, pos: Vec2, velocity: Vec2, radius: f32) {
        self.pend_fluid(fluid::FluidSplat::Impulse { pos, velocity, radius });
    }

    /// Adds dye to the fluid from the tick: density, temperature and two free channels.
    pub fn fluid_emit(&mut self, pos: Vec2, dye: [f32; 4], radius: f32) {
        self.pend_fluid(fluid::FluidSplat::Emit { pos, dye, radius });
    }

    /// Pushes the fluid outward from `pos` at `speed`, pixels a tick, in a disc: what an
    /// `Impact` and an explosion do while the fluid is on.
    pub fn fluid_burst(&mut self, pos: Vec2, speed: f32, radius: f32) {
        self.pend_fluid(fluid::FluidSplat::Burst { pos, speed, radius });
    }

    fn pend_fluid(&mut self, s: fluid::FluidSplat) {
        self.fluid.push_pending(self.settings.fluid.is_some(), s);
    }

    /// How many times `show_material_effects` uploaded where the terrain's liquid flowed:
    /// never while the fluid is off.
    #[doc(hidden)]
    pub fn fluid_flow_uploads(&self) -> u64 {
        self.fluid.flow_uploads()
    }

    /// The fluid's grid as the last frame left it, read back from the graphics card, or
    /// `None` while the fluid is off. Slow; for tests and tools.
    pub fn read_fluid(&self) -> Option<fluid::FluidState> {
        self.fluid.read(&self.gpu, self.settings.fluid)
    }

    /// Light-in-tile entries left out of the last frame because a tile of 16 by 16 pixels
    /// already had `MAX_TILE_LIGHTS` (64): the lights added last lose out there (SPEC 9.4).
    pub fn light_tile_overflow(&self) -> u32 {
        self.light_pass.overflow()
    }

    /// What was dropped last frame because a buffer was full: sprites, glyphs, lights and
    /// distortion rings, and sprites whose effect settings found the effect table full.
    pub fn dropped(&self) -> u32 {
        self.data.dropped
    }

    /// Every living particle as it is on the graphics card: place, speed, life left and
    /// kind. Slow; for tests.
    pub fn read_particles(&self) -> Vec<particles::ParticleState> {
        self.particles.read_back(&self.gpu)
    }

    /// The quantized low-resolution image, for screenshots and tests. Slow.
    /// While `Settings::buffer_view` is on, this is the buffer that was shown.
    /// It holds no HUD (`ui_text`, `ui_sprite`): the overlay joins in the upscale, so what the
    /// player sees is `Headless::read_output`.
    /// When the last frame bypassed Pass 12 (`quantize`), materializes `t.final_` on demand from
    /// the active HDR `lit` target so callers receive identical sRGB bytes transparently.
    pub fn read_final(&self) -> (u32, u32, Vec<u8>) {
        let src = self.last_final_src.load(Ordering::Relaxed);
        if src != FinalSrc::Final.as_u8() {
            let lit_idx = usize::from(src == FinalSrc::Lit1.as_u8());
            let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("quantize readback") });
            Self::fullscreen_pass(&mut enc, "quantize readback", None, &self.t.final_.view, &self.pipes.quant, &self.globals_bg, self.quantize_pass.plain_bg(lit_idx));
            self.gpu.queue.submit([enc.finish()]);
            self.last_final_src.store(FinalSrc::Final.as_u8(), Ordering::Relaxed);
        }
        self.read_visible(&self.t.final_.tex)
    }

    /// Which Frame History ping-pong texture the buffer inspector should show for `frame_no`:
    /// `1` (`frame_history[0]`), `2` (`frame_history[1]`), or `0` if Frame History was not captured.
    #[doc(hidden)]
    pub fn frame_history_slot_on(&self, frame_no: u64) -> u32 {
        self.frame_history.slot_on(frame_no)
    }

    /// Number of dirty-tracked `sim::FogMap` GPU texture uploads performed since renderer creation.
    pub fn fog_map_uploads(&self) -> u64 {
        self.fog.upload_count()
    }

    /// One scene buffer of the last rendered frame, drawn the way the buffer inspector shows it,
    /// at virtual size. Works whatever `Settings::buffer_view` is and changes nothing on screen. Slow.
    /// The `Sdf` view is black after a frame that did not work out the distance field (`FramePlan::sdf_read`).
    #[cfg(feature = "gfx-inspect")]
    fn inspect_flags(&self) -> inspect_pass::InspectFlags {
        let (fluid_slot, fluid_scale) = self.fluid.inspect_info(self.frame_no);
        inspect_pass::InspectFlags::from_passes(
            &self.sdf_pass,
            &self.gi,
            &self.trails,
            self.volumetrics.ran_on(self.frame_no),
            self.distortion_frame,
            self.fluid.last_frame(),
            fluid_slot,
            fluid_scale,
            self.frame_history_slot_on(self.frame_no),
            self.fog.ran_on(self.frame_no),
            self.frame_no,
        )
    }

    pub fn read_buffer(&self, view: BufferView) -> (u32, u32, Vec<u8>) {
        if view == BufferView::Off {
            return self.read_final();
        }
        #[cfg(feature = "gfx-inspect")]
        {
            let flags = self.inspect_flags();
            let views = self.inspect_views();
            match self.inspect.render_scratch(&self.gpu, &self.shaders, &self.layouts.globals, &self.globals_bg, self.internal, &views, self.last_lit_idx, view, flags) {
                Some(scratch) => self.read_visible(&scratch.tex),
                None => {
                    let (vw, vh) = self.cfg.virtual_size;
                    (vw, vh, [0, 0, 0, 255].repeat((vw * vh) as usize))
                }
            }
        }
        #[cfg(not(feature = "gfx-inspect"))]
        {
            let (vw, vh) = self.cfg.virtual_size;
            (vw, vh, [0, 0, 0, 255].repeat((vw * vh) as usize))
        }
    }

    /// How many pixels of terrain the mirror of Foresight's film holds on the graphics card:
    /// 0 before the first film, and once the terrain it was made for is replaced or removed.
    #[cfg(all(feature = "gfx-foresight", feature = "gfx-world-mirrors"))]
    #[doc(hidden)]
    pub fn film_terrain_pixels(&self) -> usize {
        self.terrain.film_pixels()
    }

    /// Reads an internal-size RGBA8 target and cuts the guard band off.
    fn read_visible(&self, tex: &wgpu::Texture) -> (u32, u32, Vec<u8>) {
        let (iw, _) = self.internal;
        let (vw, vh) = self.cfg.virtual_size;
        let g = self.cfg.guard;
        let full = self.gpu.read_rgba8(tex);
        let mut out = Vec::with_capacity((vw * vh * 4) as usize);
        for y in 0..vh {
            let start = (((y + g) * iw + g) * 4) as usize;
            out.extend_from_slice(&full[start..start + (vw * 4) as usize]);
        }
        (vw, vh, out)
    }

    /// Draws the recorded frame into `out`, which is `out_size` physical pixels, with no time
    /// bubbles. To apply active time bubbles to GPU particles, fluid, and `BubbleVisual` palette
    /// regions/rims, use `render_with_bubbles`.
    pub fn render(&mut self, out: &wgpu::TextureView, out_size: (u32, u32), world: &voidlith_sim::sim_state::WorldSlot) {
        self.render_with_bubbles(out, out_size, world, &voidlith_sim::bubbles::Bubbles::EMPTY);
    }

    /// Draws the recorded frame into `out`, which is `out_size` physical pixels, synchronizing
    /// GPU mirrors from `world` and passing `bubbles` to GPU particle and fluid passes and
    /// emitting `BubbleVisual` palette regions/rims.
    pub fn render_with_bubbles(&mut self, out: &wgpu::TextureView, out_size: (u32, u32), world: &voidlith_sim::sim_state::WorldSlot, bubbles: &voidlith_sim::bubbles::Bubbles) {
        self.render_world(out, out_size, world, world, film::Shot::Off, bubbles);
    }

    /// `render_with_bubbles` for a frame of a world held for Foresight's film (SPEC 6): the
    /// present in its own palette or a cold tint, and, while the film is shown, the film's
    /// world in place of `world`, with what it changed in the colours of any frame. The
    /// film's world is drawn from mirrors of its own on the graphics card: the live world's
    /// are left as they are, so the frame after the film draws the live world with nothing
    /// to upload.
    #[cfg(feature = "gfx-foresight")]
    pub fn render_film(&mut self, out: &wgpu::TextureView, out_size: (u32, u32), world: &voidlith_sim::world::World, bubbles: &voidlith_sim::bubbles::Bubbles, film: film::Film<'_>) {
        let playing = film.future.map(|f| film::Playing { run: f.run, tick: f.tick, ticks: f.ticks });
        self.render_world(out, out_size, world, film.future.map_or(world, |f| f.world), film::Shot::Held { present: film.present, playing }, bubbles);
    }

    /// Draws the recorded frame with `world` as the world in it. `live` is the simulation's
    /// world, which `world` is unless `shot` says the frame shows a film's.
    fn render_world(
        &mut self,
        out: &wgpu::TextureView,
        out_size: (u32, u32),
        live: &voidlith_sim::sim_state::WorldSlot,
        world: &voidlith_sim::sim_state::WorldSlot,
        shot: film::Shot,
        bubbles: &voidlith_sim::bubbles::Bubbles,
    ) {
        #[cfg(not(feature = "gfx-foresight"))]
        let _ = live;
        self.window_size = UVec2::new(out_size.0, out_size.1);

        // 1. Pure-CPU view geometry & world staging into `self.data`.
        let effective_shake = self.data.shake * self.comfort.shake_scale;
        let geom = frame_plan::compute_view(
            self.cfg.virtual_size,
            self.cfg.guard,
            out_size,
            self.data.camera,
            self.data.camera_zoom,
            effective_shake,
            self.settings.pixel_snap,
            self.settings.scaling,
        );
        let origin = geom.origin;
        let zoom = geom.zoom;
        let view = geom.view;
        self.last_origin = origin;
        self.last_view = view;

        // Animated tiles of a film's frame show the frame the film's world has them solid by:
        // the clock its last tick set, not the held present's.
        #[cfg(feature = "sim-world")]
        let tile_ms = match shot {
            #[cfg(feature = "gfx-foresight")]
            film::Shot::Held { playing: Some(_), .. } => world.tile_clock().unwrap_or(self.tile_ms),
            _ => self.tile_ms,
        };
        #[cfg(not(feature = "sim-world"))]
        let tile_ms = self.tile_ms;

        let _stage = frame_plan::stage_world(
            &mut self.data,
            world,
            bubbles,
            StageWorldInput {
                internal: self.internal,
                origin,
                tile_ms,
                pixel_snap: self.settings.pixel_snap,
                layers: &self.layers,
                any_soft_alpha: self.atlas.any_soft_alpha(),
                palette_regions_enabled: cfg!(feature = "gfx-palette-regions"),
            },
            |s| self.atlas.extent(s),
            |s| self.atlas.has_soft_alpha(s),
        );

        // 2. Sync CPU-staged frame data and world mirrors into GPU buffers.
        self.light_pass.prepare(&self.gpu, self.settings.lighting, &self.data.lights, origin);
        // Queue frame bursts and pending renderer bursts into `particles` (up to `MAX_BURSTS`),
        // coupling accepted bursts into `fluid_splats` (when fluid is active) and `distort`.
        let fluid_active = cfg!(feature = "gfx-fluid") && self.settings.fluid.is_some();
        self.data.dropped += self.pending_burst_dropped;
        self.pending_burst_dropped = 0;
        for i in 0..self.data.bursts.len() {
            let b = self.data.bursts[i];
            if self.particles.queue_burst(&b) {
                self.data.apply_burst_coupling(&b, fluid_active);
            } else {
                self.data.dropped += 1;
            }
        }
        for i in 0..self.pending_bursts.len() {
            let b = self.pending_bursts[i];
            if self.particles.queue_burst(&b) {
                self.data.apply_burst_coupling(&b, fluid_active);
            } else {
                self.data.dropped += 1;
            }
        }
        self.pending_bursts.clear();
        for i in 0..self.data.shatters.len() {
            let s = self.data.shatters[i];
            if self.queue_shatter(s, 0) == 0 && self.atlas.opaque_texels(s.sprite) > 0 {
                self.data.dropped += 1;
            }
        }
        // The ticks' fluid splats join the frame's, as far as there is room.
        self.fluid.drain_pending_into(&mut self.data.fluid_splats);
        // Wet ground needs the sky line over every column of the internal image.
        #[cfg(all(feature = "sim-world", feature = "sim-weather"))]
        if self.weather_look.wetness > 0.0 {
            self.upload_sky_columns(world, origin);
        }
        // Upload analytic palette regions and lazily allocate/upload sprite palette masks.
        #[cfg(feature = "gfx-palette-regions")]
        {
            let mask_active = !self.data.palette_masks.is_empty();
            self.palette_registry.upload_regions(&self.gpu, &self.data.palette_regions, mask_active);
            if mask_active && self.palette_mask.ensure_and_upload(&self.gpu, &self.shaders, &self.layouts.sprite_pl, &self.data.palette_masks) {
                self.rebind_masks();
            }
        }
        // Foresight's film (SPEC 6): the present's palette, and the marks of what the film changed.
        let film_mode = match shot {
            film::Shot::Off => FilmMode::Off,
            #[cfg(feature = "gfx-foresight")]
            film::Shot::Held { present, playing } => FilmMode::Held {
                present_palette: present.filter(|id| self.palette_registry.get(*id).is_some()).map(|id| id.0),
                playing: playing.is_some(),
            },
        };
        #[cfg(feature = "gfx-foresight")]
        if let film::Shot::Held { playing: Some(playing), .. } = shot {
            let view = film::View { origin, internal: self.internal, guard: self.cfg.guard, virt: self.cfg.virtual_size, layers: &self.layers };
            self.film.mark(view, live, world, playing);
            if self.film.upload(&self.gpu) {
                self.rebind_masks();
            }
        }

        // An impact frame of lightning (SPEC 15.5): the four flash colours' palette indices go to each active palette slot.
        let effective_reduce = self.effective_reduce_flashes();
        #[cfg(feature = "sim-weather")]
        let impact = self.palette_registry.prepare_impact(&self.gpu, !effective_reduce && self.weather_look.is_impact(), self.weather_look.impact_colours);
        #[cfg(not(feature = "sim-weather"))]
        let impact = 0.0;
        let any_palette = self.palette_registry.any_palette();
        let effective_sky = self.effective_sky();
        #[cfg(feature = "sim-weather")]
        let wet = [self.weather_look.wetness, self.weather_look.soak, self.weather_look.wet_darkening, if self.weather_look.wetness > 0.0 && self.weather_look.rain.detail >= 0.5 { 1.0 } else { 0.0 }];
        #[cfg(not(feature = "sim-weather"))]
        let wet = [0.0; 4];

        // The colour cycles' table, written when it changes: with no cycle, never after the first frame.
        let mut table = [0u8; cycles::TABLE_SIZE];
        cycles::write_table(&self.settings.cycles, self.palette_registry.default_palette(), self.world_tick, self.tick_rate, effective_reduce, &mut table);
        if self.paint_layers.cycles[..] != table[..] {
            self.gpu.queue.write_buffer(&self.paint_layers.cycles_buf, 0, &table);
            self.paint_layers.cycles.copy_from_slice(&table);
        }
        if self.layers_dirty {
            self.gpu.queue.write_buffer(&self.layers_buf, 0, bytemuck::cast_slice(&self.layers));
            self.layers_dirty = false;
        }
        self.flush_atlas_and_rebind();
        #[cfg(feature = "debug-overlay")]
        debug_layer::place_boxes(&mut self.data, |at| view.to_window(at));
        self.grass.prepare(&self.gpu, &mut self.data, &self.atlas, &self.layers, origin, self.internal, self.tick_rate);
        #[cfg(feature = "debug-overlay")]
        self.grass.place_debug_lines(&mut self.data, origin, |at| view.to_window(at));

        // Silhouettes, Contact Shadows, translucent & custom-material sprite preparation, UI clips.
        {
            let gpu = &self.gpu;
            let d = &mut self.data;
            d.silhouette_instances.clear();
            for &i in &d.silhouettes {
                d.silhouette_instances.push(d.sprites[i as usize]);
            }
            gpu.queue.write_buffer(&self.silhouette_buf, 0, bytemuck::cast_slice(&d.silhouette_instances));
            // Resolve sprite-attached Contact Shadows BEFORE translucent/material passes zero sprite opacities.
            d.marks.contact_shadows.resolve(&d.sprites, &d.fx, &self.atlas, &self.layers, origin);
            // Translucent sprites leave the opaque pass for their own, sorted back to front.
            self.translucent.prepare(gpu, &mut d.sprites, &d.marks.translucent, &self.atlas, &self.layers, origin, self.internal.1 as f32, zoom, self.settings.pixel_snap);
            // Sprites with a custom material leave the frame's draw for their material's.
            self.materials.prepare(gpu, &mut d.sprites, &d.marks.materials);
            if d.has_ui_clips {
                d.finalize_ui_clips(self.cfg.virtual_size.0, self.cfg.virtual_size.1);
            }
        }
        let custom_summary = self.custom.summary(self.data.passes.asked());
        #[cfg(feature = "gfx-custom-shaders")]
        if custom_summary.live_mask != 0 {
            self.custom.upload(&self.gpu, &self.data.passes);
        }
        {
            let gpu = &self.gpu;
            let d = &self.data;
            gpu.queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(&d.sprites));
            self.prims.upload(gpu, &d.prims);
            self.materials.upload(gpu, &d.material_uniforms);
            gpu.queue.write_buffer(&self.overlay_buf, 0, bytemuck::cast_slice(&d.overlay));
            gpu.queue.write_buffer(&self.fx_buf, 0, bytemuck::cast_slice(&d.fx));
            let push_count = d.push_count.min(voidlith_sim::sim::MAX_PUSHES);
            let sprite_fluid_scale = if self.settings.fluid.is_some() && self.psim_has_fluid { self.fluid.scale() } else { 0 };
            if push_count > 0 || self.pushes_uploaded || sprite_fluid_scale != self.pushes_fluid_scale {
                gpu.queue.write_buffer(&self.pushes_buf, 0, bytemuck::cast_slice(&[push_count as u32, sprite_fluid_scale, 0, 0]));
                if push_count > 0 {
                    gpu.queue.write_buffer(&self.pushes_buf, 16, bytemuck::cast_slice(&d.pushes[..push_count]));
                }
                self.pushes_uploaded = push_count > 0;
                self.pushes_fluid_scale = sprite_fluid_scale;
            }
        }
        // Spawned particles first, so that the slots they take count in `FramePlan`.
        self.particles.flush(&self.gpu);
        self.particles.slowest = bubbles.slowest();
        #[cfg(feature = "gfx-world-mirrors")]
        {
            let gpu = &self.gpu;
            // A film's world is drawn from mirrors of its own, at the tick it has reached.
            let film: Option<(&voidlith_sim::sim_state::WorldSlot, u64, u64)> = match shot {
                #[cfg(feature = "gfx-foresight")]
                film::Shot::Held { playing: Some(playing), .. } => Some((world, playing.run, self.world_tick + playing.tick as u64)),
                _ => None,
            };
            self.tilemaps.sync(gpu, &self.shaders, &self.layouts.tilemap, &self.layouts.tilemap_pl, &self.atlas, &self.layers, origin, self.internal, &live.tilemaps, film.map(|(world, run, _)| (&world.tilemaps[..], run)));
            let rate = self.tick_rate;
            let (now, then) = (terrain_gpu::Shown::of(live, self.world_tick, rate), film.map(|(world, run, tick)| (terrain_gpu::Shown::of(world, tick, rate), run)));
            self.terrain.sync(gpu, &self.shaders, &self.layouts.terrain, &self.layouts.terrain_pl, now, then, &self.layers, self.settings.liquid_waves);
            self.light_pass.bind_terrain(gpu, &self.layouts.light_terrain, &self.standins, self.terrain.material_bindings());
            self.solids.sync(gpu, &self.shaders, &self.layouts.solids, &self.layouts.solids_pl, &live.solids, film.map(|(world, _, _)| &world.solids), &self.layers, origin, self.internal);
        }

        // Static batches: the chunks in view, for the parallax each layer has now and the
        // most the wind can sway a row.
        let internal = Vec2::new(self.internal.0 as f32, self.internal.1 as f32);
        let wind = self.settings.wind.x.abs() * (1.0 + self.settings.gust.abs());
        self.batches.cull(origin, internal, zoom, &self.layers, wind);

        // 3. Build the immutable pure-CPU FramePlan once all staging & culling is finalized.
        let plan = FramePlan::build(&FramePlanInput {
            settings: &self.settings,
            virtual_size: self.cfg.virtual_size,
            guard: self.cfg.guard,
            internal: self.internal,
            out_size,
            camera: self.data.camera,
            camera_zoom: self.data.camera_zoom,
            shake: effective_shake,
            tick: self.tick,
            world_tick: self.world_tick,
            tile_ms,
            alpha: self.alpha,
            tick_rate: self.tick_rate,
            effective_sky,
            wet,
            impact,
            any_palette,
            film: film_mode,
            atlas_page_size: self.atlas.page_size(),
            transition: self.data.transition,
            has_distort_rings: !self.data.distort.is_empty(),
            has_distort_sprites: !self.data.distort_sprites.is_empty(),
            has_palette_regions: !self.data.palette_regions.is_empty(),
            has_palette_masks: !self.data.palette_masks.is_empty(),
            has_vol_lights: !self.data.vol_lights.is_empty(),
            has_water: !self.data.water.is_empty(),
            raster_active: self.data.raster.active,
            frame_feedback: self.data.feedback,
            has_silhouettes: !self.data.silhouettes.is_empty(),
            batches_has_silhouettes: self.batches.draws > 0 && self.batches.has_silhouettes(),
            has_overlay: !self.data.overlay.is_empty(),
            overlay_clear: self.overlay_clear,
            sim_steps: self.sim_steps,
            particles_any_live: self.particles.any_live(),
            custom: custom_summary,
            features: CompiledFeatures::CURRENT,
        });

        // 4. Upload planned uniform buffers & lazily compile required pipelines/targets.
        {
            let gpu = &self.gpu;
            let d = &self.data;
            gpu.queue.write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&plan.globals));
            gpu.queue.write_buffer(&self.ui_globals_buf, 0, bytemuck::bytes_of(&plan.ui_globals));
            gpu.queue.write_buffer(&self.upscale_buf, 0, bytemuck::bytes_of(&plan.upscale));
            let capacity = self.particles.capacity() as u32;
            let fluid_scale = if self.settings.fluid.is_some() { self.fluid.scale() } else { 0 };
            gpu.queue.write_buffer(&self.rings_buf, 0, bytemuck::cast_slice(&[d.distort.len() as u32, plan.distorts as u32, fluid_scale, capacity]));
            gpu.queue.write_buffer(&self.distort_sprite_buf, 0, bytemuck::cast_slice(&d.distort_sprites));
            gpu.queue.write_buffer(&self.rings_buf, 16, bytemuck::cast_slice(&d.distort));
            let bubble_count = bubbles.len() as u32;
            if bubble_count > 0 || self.bubbles_uploaded {
                gpu.queue.write_buffer(&self.rings_buf, RINGS_BYTES, bytemuck::cast_slice(&[bubble_count, 0, 0, 0]));
                gpu.queue.write_buffer(&self.rings_buf, RINGS_BYTES + 16, bytemuck::cast_slice(&bubbles.raw()));
                self.bubbles_uploaded = bubble_count > 0;
            }
        }

        self.frame_no += 1;
        let fh_step = if plan.frame_history_needed {
            if self.frame_history.ensure(&self.gpu) {
                self.inspect.mark_dirty();
            }
            Some(self.frame_history.step(self.frame_no, origin))
        } else {
            None
        };
        #[cfg(feature = "gfx-custom-shaders")]
        self.custom.prepare_history(&self.gpu, plan.custom_passes, self.internal, fh_step);

        // Lazily compile any core sub-variant pipelines needed by this frame before opening passes.
        if plan.need_silhouette {
            self.pipes.ensure_silhouette(&self.gpu, &self.shaders, &self.layouts);
        }
        if self.paint_layers.has_pending_stamps() {
            self.pipes.ensure_paint(&self.gpu, &self.shaders, &self.layouts);
        }
        if self.particles.shatter_texels > 0 {
            self.pipes.ensure_pspawn(&self.gpu, &self.shaders, &self.layouts);
        }
        if self.particles.burst_count() > 0 {
            self.pipes.ensure_pburst(&self.gpu, &self.shaders, &self.layouts);
        }
        if self.particles.any_live() && self.particles.has_opaque_streaks() {
            self.pipes.ensure_pdraw_line(&self.gpu, &self.shaders, &self.layouts);
        }
        if self.particles.has_additive_live() && self.particles.has_additive_streaks_live() {
            self.pipes.ensure_pdraw_additive_lines(&self.gpu, &self.shaders, &self.layouts);
        }
        let mut distort_rebind = false;
        match plan.bloom_mode {
            BloomMode::Off => {}
            BloomMode::ToBloomB => {
                if self.bloom.is_none() {
                    self.bloom = Some(BloomState::new(&self.gpu, &self.layouts.bloom, &self.t, self.internal));
                }
                self.pipes.ensure_bloom(&self.gpu, &self.shaders, &self.layouts);
                if self.bloom.as_mut().unwrap().ensure_b(&self.gpu, self.internal) {
                    distort_rebind = true;
                }
            }
            BloomMode::AddToLit => {
                if self.bloom.is_none() {
                    self.bloom = Some(BloomState::new(&self.gpu, &self.layouts.bloom, &self.t, self.internal));
                }
                self.pipes.ensure_bloom_add(&self.gpu, &self.shaders, &self.layouts);
            }
        }
        if plan.distorts {
            if !self.data.distort.is_empty() {
                self.pipes.ensure_rings(&self.gpu, &self.shaders, &self.layouts);
            }
            if !self.data.distort_sprites.is_empty() {
                self.pipes.ensure_distort_sprite(&self.gpu, &self.shaders, &self.layouts);
            }
            if self.distortion.is_none() {
                let (iw, ih) = self.internal;
                self.distortion = Some(DistortionTarget(self.gpu.tex("distortion", iw, ih, Fmt::Rgba16Float)));
                distort_rebind = true;
                self.inspect.mark_dirty();
            }
        }
        if distort_rebind {
            self.rebuild_distort_bg();
        }

        // 5. Encode GPU passes strictly from `&plan`.
        self.gpu_times.begin(&self.gpu, self.settings.show_stats || self.settings.gpu_timings);
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: crate::gpu::pass_label("frame") });
        let mut pass_count: usize = 0;

        // Paint stamps queued since the last frame, into their chunks. Part of pass 1 (SPEC 9.2),
        // and timed with it. Always runs when the pool exists (e.g. after `load_gpu_state`) so the
        // camera view grid stays uploaded even on frames with no new stamps.
        self.paint_layers.flush(&self.gpu, self.pipes.paint.as_ref(), &self.atlas, &self.layers, &self.globals_bg, origin, self.frame_no, &mut enc, &mut self.gpu_times, P_OPAQUE);

        // 1. Opaque sprites into the scene buffers.
        pass_count += 1;
        {
            let t = &self.t;
            let d = &self.data;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("opaque"),
                color_attachments: &[
                    color_attachment(&t.albedo.view, Some(wgpu::Color::TRANSPARENT)),
                    color_attachment(&t.normal.view, Some(wgpu::Color { r: 0.5, g: 0.5, b: 0.0, a: 0.0 })),
                    color_attachment(&t.material.view, Some(wgpu::Color::TRANSPARENT)),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.gpu_times.pass(P_OPAQUE),
                ..Default::default()
            });
            pass.set_bind_group(2, &self.paint_layers.bind, &[]);
            #[cfg(feature = "sim-world")]
            {
                self.terrain.draw(&mut pass, &self.globals_bg);
                self.solids.draw(&mut pass, &self.globals_bg);
                // Each tile layer's chunks in view, each drawn over its own rectangle (SPEC 8.8).
                self.tilemaps.draw(&mut pass, &world.tilemaps, &self.materials, &self.globals_bg, self.internal);
            }
            // Static batches before the frame's sprites, which win where the depth is equal.
            if self.batches.draws > 0 {
                pass.set_pipeline(&self.pipes.sprite);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                self.batches.draw(&mut pass, false, &self.materials, &self.pipes.sprite);
            }
            if !d.sprites.is_empty() {
                pass.set_pipeline(&self.pipes.sprite);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &self.sprite_bg, &[]);
                pass.set_vertex_buffer(0, self.instance_buf.slice(..));
                pass.draw(0..4, 0..d.sprites.len() as u32);
                // Then each material's sprites, one draw call per material.
                self.materials.draw(&mut pass);
            }
            if !d.silhouettes.is_empty() {
                pass.set_pipeline(self.pipes.silhouette.as_ref().unwrap());
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &self.sprite_bg, &[]);
                pass.set_vertex_buffer(0, self.silhouette_buf.slice(..));
                pass.draw(0..4, 0..d.silhouettes.len() as u32);
            }
            if self.batches.draws > 0 && self.batches.has_silhouettes() {
                pass.set_pipeline(self.pipes.silhouette.as_ref().unwrap());
                pass.set_bind_group(0, &self.globals_bg, &[]);
                self.batches.draw(&mut pass, true, &self.materials, &self.pipes.sprite);
            }
            self.grass.draw(&mut pass, &self.globals_bg, &self.sprite_bg);
            if !d.prims.opaque_indices.is_empty() {
                self.prims.draw_opaque(&mut pass, &self.pipes.prim_opaque, &self.globals_bg, &self.sprite_bg, &d.prims);
            }
        }

        // 2. Distance field from the occluder mask, in a frame that reads it.
        if plan.sdf_read {
            self.sdf_pass.encode(&mut enc, &mut self.gpu_times, P_SDF, &self.pipes, &self.globals_bg, &self.t, self.frame_no);
            pass_count += 1;
        }

        // 2a. The fluid (SPEC 12), while it is on: shifted with the camera, the frame's
        // splats, and a step for each tick that passed, at most three.
        if plan.run_fluid {
            pass_count += 1;
        }
        if self.fluid.run(
            &self.gpu,
            &self.shaders,
            &self.layouts.globals,
            &mut enc,
            &mut self.gpu_times,
            P_FLUID,
            &self.globals_bg,
            &self.t.sdf.view,
            &self.t.light.view,
            self.internal,
            self.settings.fluid,
            origin,
            &self.data.fluid_splats,
            self.sim_steps.min(3),
            bubbles,
            self.frame_no,
            self.terrain.material_bindings(),
            &self.standins,
        ) {
            self.psim_has_fluid = false;
        }

        // The particle simulation reads the fluid's velocity while the fluid runs, and the
        // GI scene and buffer inspector read its dye textures; all fall back to stand-ins when off.
        self.sync_fluid_bindings();

        // 3a. Shattered sprites become particles, before the simulation so that they take
        // part in this frame's steps. Only in a frame where something was shattered.
        if self.particles.shatter_texels > 0 {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: crate::gpu::pass_label("particle spawn"),
                timestamp_writes: self.gpu_times.compute_pass(P_PARTICLE_SIM),
            });
            pass.set_pipeline(self.pipes.pspawn.as_ref().unwrap());
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(1, &self.pspawn_bg, &[]);
            pass.dispatch_workgroups(self.particles.shatter_texels.div_ceil(64), 1, 1);
            pass_count += 1;
        }

        // 3b. Particle Bursts expand on the GPU right beside shattered sprites; skipped when empty.
        if self.particles.burst_count() > 0 {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: crate::gpu::pass_label("particle burst"),
                timestamp_writes: self.gpu_times.compute_pass(P_PARTICLE_SIM),
            });
            pass.set_pipeline(self.pipes.pburst.as_ref().unwrap());
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(1, &self.pburst_bg, &[]);
            pass.dispatch_workgroups(self.particles.burst_count().div_ceil(64), 1, 1);
            pass_count += 1;
        }

        // 3. Particle simulation: one compute step per elapsed tick.
        // Trails fade by the ticks that passed, all of them; the particle simulation catches up at most three.
        #[cfg(feature = "gfx-trails")]
        let ticks = self.sim_steps;
        let steps = self.sim_steps.min(3);
        self.sim_steps = 0;
        let groups = self.particles.sim_groups();
        if plan.particles_simulate {
            self.particles.stepped(steps);
        }
        // Splatted points are keyed by the frame's last step, which has each particle at hand
        // as the draw will find it, or by a pass of their own in a frame without a step.
        // Computed after `stepped(steps)` so chunks that expire this frame turn splatting off on time.
        let splat = self.particles.splats();
        if splat {
            if plan.particles_simulate {
                self.pipes.ensure_psim_splat(&self.gpu, &self.shaders, &self.layouts);
            } else {
                self.pipes.ensure_psplat(&self.gpu, &self.shaders, &self.layouts);
            }
            self.pipes.ensure_presolve(&self.gpu, &self.shaders, &self.layouts);
        }
        self.particles.splatted = splat;
        if plan.particles_simulate || splat {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: crate::gpu::pass_label(if plan.particles_simulate { "particle sim" } else { "particle splat" }),
                timestamp_writes: self.gpu_times.compute_pass(if plan.particles_simulate { P_PARTICLE_SIM } else { P_PARTICLES }),
            });
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(1, &self.psim_bg, &[]);
            if plan.particles_simulate {
                pass.set_pipeline(&self.pipes.psim);
                for _ in 0..steps - splat as u32 {
                    pass.dispatch_workgroups(groups, 1, 1);
                }
            }
            if splat {
                pass.set_pipeline(if plan.particles_simulate { self.pipes.psim_splat.as_ref().unwrap() } else { self.pipes.psplat.as_ref().unwrap() });
                pass.dispatch_workgroups(groups, 1, 1);
            }
            pass_count += 1;
        }

        // 4. Particles into the scene buffers.
        if self.particles.any_live() {
            pass_count += 1;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("particles"),
                color_attachments: &[
                    color_attachment(&self.t.albedo.view, None),
                    color_attachment(&self.t.normal.view, None),
                    color_attachment(&self.t.material.view, None),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.t.depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.gpu_times.pass(P_PARTICLES),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals_bg, &[]);
            pass.set_bind_group(1, &self.pdraw_bg, &[]);
            if splat {
                pass.set_pipeline(self.pipes.presolve.as_ref().unwrap());
                pass.draw(0..3, 0..1);
            } else {
                pass.set_pipeline(&self.pipes.pdraw);
                for run in self.particles.live_runs(0) {
                    pass.draw(run, 0..1);
                }
            }
            let mut streaks = false;
            if self.particles.has_opaque_streaks() {
                for run in self.particles.live_runs(self.particles.capacity() as u32) {
                    if !streaks {
                        pass.set_pipeline(self.pipes.pdraw_line.as_ref().unwrap());
                        streaks = true;
                    }
                    pass.draw(run.start * 2..run.end * 2, 0..1);
                }
            }
            self.particles.streaks_drawn = streaks;
        } else {
            self.particles.streaks_drawn = false;
        }

        // Custom passes over the albedo, once the scene buffers are complete.
        #[cfg(feature = "gfx-custom-shaders")]
        if custom_summary.any_after_opaque {
            self.custom.encode(&mut enc, &mut self.gpu_times, plan.custom_passes, custom::Stage::AfterOpaque, &self.t.albedo, &self.t.lit[0]);
            pass_count += self.custom.count_at(plan.custom_passes, custom::Stage::AfterOpaque);
        }

        // 5. Direct lighting.
        if self.settings.lighting {
            self.light_pass.encode(&mut enc, &mut self.gpu_times, P_LIGHT, &self.pipes.light, &self.globals_bg, &self.t);
            pass_count += 1;
        }

        // 6. Global illumination, added to the light.
        if self.settings.lighting {
            let fluid_gi = self.fluid.gi_info(self.settings.fluid, self.frame_no);
            let dye_views = self.fluid.dye_views(self.psim_has_fluid, &self.standins);
            if self.gi.encode(
                &self.gpu,
                &self.shaders,
                &self.layouts.globals,
                &self.layouts.sdf,
                &self.layouts.light_terrain,
                &mut enc,
                &mut self.gpu_times,
                P_GI,
                &self.pipes,
                &self.globals_bg,
                self.light_pass.terrain_bg(),
                self.terrain.material_bindings().is_some_and(|shown| shown.dims_light),
                &self.sdf_pass,
                &self.t,
                dye_views,
                &self.linear,
                self.settings.gi,
                fluid_gi,
                origin,
                self.frame_no,
            ) {
                self.inspect.mark_dirty();
            }
            if self.gi.ran_on(self.frame_no) {
                pass_count += 1;
            }
        }

        // Custom passes over the light, while there is light to change.
        #[cfg(feature = "gfx-custom-shaders")]
        if self.settings.lighting && custom_summary.any_after_lighting {
            self.custom.encode(&mut enc, &mut self.gpu_times, plan.custom_passes, custom::Stage::AfterLighting, &self.t.light, &self.t.lit[0]);
            pass_count += self.custom.count_at(plan.custom_passes, custom::Stage::AfterLighting);
        }

        // 6b. Optional sprite palette-mask pass (`r8uint`), skipped at zero GPU cost when empty (Rule R9).
        if plan.mask_active {
            self.palette_mask.encode(
                &mut enc,
                &mut self.gpu_times,
                P_PALETTE_MASK,
                &self.globals_bg,
                &self.sprite_bg,
                self.data.palette_masks.len().min(palette_regions::MAX_PALETTE_MASKS) as u32,
            );
            pass_count += 1;
        }

        // 7. Composite into the lit image, or into a stand-in for it while trails are on.
        #[cfg(feature = "gfx-trails")]
        if plan.run_trails {
            let (pre_trails, created) = self.trails.ensure_pre_trails(&self.gpu, &self.shaders, &self.layouts.globals, &self.t);
            Self::fullscreen_pass(&mut enc, "composite", self.gpu_times.pass(P_COMPOSITE), pre_trails, &self.pipes.composite, &self.globals_bg, &self.composite_bg);
            if created {
                self.inspect.mark_dirty();
            }
            // 11b. Trails: carries the history on, adds what was drawn with `.trail(..)`, and writes the lit image.
            self.trails.encode(&self.gpu, &mut enc, &mut self.gpu_times, P_TRAILS, &self.globals_bg, &self.t, origin, ticks, self.settings.trail_ticks, self.frame_no);
            pass_count += 2;
        } else {
            Self::fullscreen_pass(&mut enc, "composite", self.gpu_times.pass(P_COMPOSITE), &self.t.lit[0].view, &self.pipes.composite, &self.globals_bg, &self.composite_bg);
            pass_count += 1;
        }
        #[cfg(not(feature = "gfx-trails"))]
        {
            Self::fullscreen_pass(&mut enc, "composite", self.gpu_times.pass(P_COMPOSITE), &self.t.lit[0].view, &self.pipes.composite, &self.globals_bg, &self.composite_bg);
            pass_count += 1;
        }

        // 7b. Depth-tested, sky-clipped Contact Shadows onto `lit[0]`, skipped at zero GPU cost when empty (Rule R9).
        let contact_shadows = self.data.marks.contact_shadows.resolved();
        if !contact_shadows.is_empty() {
            self.contact_shadows.encode(&self.gpu, &self.shaders, &self.layouts.globals, &mut enc, &mut self.gpu_times, P_CONTACT_SHADOWS, &self.globals_bg, &self.t, contact_shadows);
            pass_count += 1;
        }

        // 8. The fluid's dye over the lit image, by its look (SPEC 12), so bloom takes its glow.
        if plan.run_fluid {
            pass_count += 1;
        }
        self.fluid.draw(&self.gpu, &mut enc, &mut self.gpu_times, P_FLUID, &self.globals_bg, &self.t.lit[0].view, self.settings.fluid);

        // 9. Translucent sprites, primitives, and additive particles over the lit image, in a frame that has any.
        let trans_sprites = self.translucent.count() > 0;
        let trans_prims = self.data.prims.has_translucent();
        let add_parts = self.particles.has_additive_live();
        self.particles.additive_drawn = add_parts;
        if trans_sprites || trans_prims || add_parts {
            pass_count += 1;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("translucent"),
                color_attachments: &[color_attachment(&self.t.lit[0].view, None)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.t.depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: self.gpu_times.pass(P_TRANSLUCENT),
                ..Default::default()
            });
            if trans_sprites {
                self.translucent.draw(&mut pass, &self.pipes.translucent, &self.globals_bg, &self.sprite_bg);
            }
            if trans_prims {
                self.prims.draw_translucent(&mut pass, &self.pipes.prim_trans_alpha, &self.pipes.prim_trans_mul, &self.globals_bg, &self.sprite_bg, self.translucent.light_bg(), &self.data.prims);
            }
            if add_parts {
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &self.pdraw_bg, &[]);
                pass.set_pipeline(&self.pipes.pdraw_additive_points);
                for run in self.particles.live_runs(0) {
                    pass.draw(run, 0..1);
                }
                if self.particles.has_additive_streaks_live() {
                    let mut add_streaks = false;
                    for run in self.particles.live_runs(self.particles.capacity() as u32) {
                        if !add_streaks {
                            pass.set_pipeline(self.pipes.pdraw_additive_lines.as_ref().unwrap());
                            add_streaks = true;
                        }
                        pass.draw(run.start * 2..run.end * 2, 0..1);
                    }
                    if add_streaks {
                        self.particles.streaks_drawn = true;
                    }
                }
            }
        }

        // 9b. Volumetric SDF god rays.
        if plan.volumetrics_run {
            if self.volumetrics.encode(
                &self.gpu,
                &self.shaders,
                &self.layouts.globals,
                &mut enc,
                &mut self.gpu_times,
                P_VOLUMETRICS,
                &self.globals_bg,
                &self.t,
                &self.linear,
                &self.atlas,
                self.settings.volumetrics,
                &self.data.vol_lights,
                self.frame_no,
            ) {
                self.inspect.mark_dirty();
            }
            pass_count += 1;
        }

        // 9c. Low-res HDR 2D water volumes: skipped completely when empty (Rule R9).
        if plan.run_water {
            self.water.encode(&self.gpu, &self.shaders, &self.layouts.globals, &mut enc, &mut self.gpu_times, P_WATER, &self.globals_bg, &self.t, &self.data.water);
            pass_count += 1;
        }

        // 9d. GPU SDF Fog of War (ADR-0003): skipped completely when disabled (Rule R9).
        if plan.run_fog {
            if self.fog.encode(
                &self.gpu,
                &self.shaders,
                &self.layouts.globals,
                &mut enc,
                &mut self.gpu_times,
                P_FOG,
                &self.globals_bg,
                &self.t,
                &self.linear,
                self.settings.fog,
                &self.data.fog_viewers[..self.data.fog_viewer_count],
                self.data.fog_map.as_ref(),
                self.frame_no,
            ) {
                self.inspect.mark_dirty();
            }
            pass_count += 1;
        }

        // 11a. Bloom: blur glowing pixels.
        if plan.bloom_mode != BloomMode::Off
            && let Some(bloom) = &self.bloom
        {
            let bloom_h = self.pipes.bloom_h.as_ref().unwrap();
            Self::fullscreen_pass(&mut enc, "bloom h", self.gpu_times.pass(P_BLOOM), &bloom.a.view, bloom_h, &self.globals_bg, &bloom.h_bg);
            if plan.bloom_mode == BloomMode::ToBloomB {
                let bloom_v = self.pipes.bloom_v.as_ref().unwrap();
                let bloom_b = bloom.b.as_ref().unwrap();
                Self::fullscreen_pass(&mut enc, "bloom v", self.gpu_times.pass(P_BLOOM), &bloom_b.view, bloom_v, &self.globals_bg, &bloom.v_bg);
            } else {
                let bloom_v_add = self.pipes.bloom_v_add.as_ref().unwrap();
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: crate::gpu::pass_label("bloom v add"),
                    color_attachments: &[color_attachment(&self.t.lit[0].view, None)],
                    timestamp_writes: self.gpu_times.pass(P_BLOOM),
                    ..Default::default()
                });
                pass.set_pipeline(bloom_v_add);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &bloom.v_bg, &[]);
                pass.draw(0..3, 0..1);
            }
            pass_count += 2;
        }

        // 10. Distortion & wet ground mirror.
        let mut lit_idx: usize = 0;
        if plan.run_distort {
            if plan.distorts {
                let dist_tex = self.distortion.as_ref().unwrap();
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: crate::gpu::pass_label("distortion sources"),
                    color_attachments: &[color_attachment(&dist_tex.view, Some(wgpu::Color::TRANSPARENT))],
                    timestamp_writes: self.gpu_times.pass(P_DISTORT),
                    ..Default::default()
                });
                pass.set_bind_group(0, &self.globals_bg, &[]);
                if !self.data.distort.is_empty() {
                    pass.set_pipeline(self.pipes.rings.as_ref().unwrap());
                    pass.set_bind_group(1, &self.rings_bg, &[]);
                    pass.draw(0..3, 0..1);
                }
                if !self.data.distort_sprites.is_empty() {
                    pass.set_pipeline(self.pipes.distort_sprite.as_ref().unwrap());
                    pass.set_bind_group(1, &self.sprite_bg, &[]);
                    pass.set_vertex_buffer(0, self.distort_sprite_buf.slice(..));
                    pass.draw(0..4, 0..self.data.distort_sprites.len() as u32);
                }
                drop(pass);
                self.distortion_frame = self.frame_no;
                pass_count += 1;
            }
            Self::fullscreen_pass(&mut enc, "distort", self.gpu_times.pass(P_DISTORT), &self.t.lit[1].view, &self.pipes.distort, &self.globals_bg, &self.distort_bg);
            lit_idx = 1;
            pass_count += 1;
        }

        // 10b. Per-row raster effects (SPEC 9.9), skipped completely when inactive (Rule R9).
        if plan.run_raster {
            lit_idx = self.raster.encode(&self.gpu, &self.shaders, &self.layouts.globals, &mut enc, &mut self.gpu_times, P_RASTER, &self.globals_bg, &self.t, lit_idx, self.data.raster.active_slice(self.internal.1 as usize));
            pass_count += 1;
        }

        // 10c. Built-in HDR Feedback pass, skipped completely when decay <= 0 (Rule R9).
        if plan.feedback_active
            && let Some(step) = fh_step
        {
            lit_idx = self.feedback.encode(&self.gpu, &self.shaders, &self.layouts.globals, &mut enc, &mut self.gpu_times, P_FEEDBACK, &self.globals_bg, &self.t, lit_idx, &self.frame_history, &self.standins, plan.feedback, step);
            pass_count += 1;
        }

        // Custom passes bind `Buf::Lit` to `t.lit[1]`; copy `t.lit[0]` -> `t.lit[1]` once if planned.
        #[cfg(feature = "gfx-custom-shaders")]
        {
            if plan.copy_lit0_to_lit1_for_custom {
                enc.copy_texture_to_texture(self.t.lit[0].tex.as_image_copy(), self.t.lit[1].tex.as_image_copy(), self.t.lit[0].tex.size());
                lit_idx = 1;
            }
            if custom_summary.any_before_quantize {
                self.custom.encode(&mut enc, &mut self.gpu_times, plan.custom_passes, custom::Stage::BeforeQuantize, &self.t.lit[1], &self.t.lit[0]);
                pass_count += self.custom.count_at(plan.custom_passes, custom::Stage::BeforeQuantize);
            }
        }
        debug_assert_eq!(lit_idx, plan.expected_lit_idx, "GPU lit_idx diverged from FramePlan::expected_lit_idx");

        // Capture Frame History right after BeforeQuantize custom passes (and right before Pass 12).
        if let Some(step) = fh_step {
            self.frame_history.capture(&mut enc, &self.t.lit[lit_idx], step.write);
        }

        // 12. Quantize to the palette, show one scene buffer in its place, or bypass directly
        // into HDR `upscale` on true-color non-transition frames without `AfterQuantize`/`Buf::Final`.
        if plan.inspect_active {
            #[cfg(feature = "gfx-inspect")]
            {
                let ts_slot = self.gpu_times.reserve(P_INSPECT);
                let flags = self.inspect_flags();
                let views = self.inspect_views();
                self.inspect.encode(&self.gpu, &self.shaders, &self.layouts.globals, &mut enc, self.gpu_times.render_writes(ts_slot), &self.globals_bg, &views, lit_idx, self.settings.buffer_view, flags);
                pass_count += 1;
            }
        } else if plan.run_quantize {
            self.quantize_pass.encode(
                &self.gpu,
                &self.shaders,
                &self.layouts.globals,
                &self.layouts.quant,
                &mut enc,
                &mut self.gpu_times,
                P_QUANTIZE,
                &self.pipes,
                &self.globals_bg,
                &self.t,
                lit_idx,
                &self.palette_registry,
                palette_regions::MaskViews::of(&self.palette_mask, &self.film, &self.standins),
                &self.standins,
                self.settings.dither_hold,
                self.settings.dither_pattern,
                self.settings.dither_anchor,
                any_palette,
                origin,
                self.frame_no,
            );
            pass_count += 1;
        }

        // Custom passes over the quantized picture.
        #[cfg(feature = "gfx-custom-shaders")]
        if custom_summary.any_after_quantize {
            self.custom.encode(&mut enc, &mut self.gpu_times, plan.custom_passes, custom::Stage::AfterQuantize, &self.t.final_, &self.t.lit[0]);
            pass_count += self.custom.count_at(plan.custom_passes, custom::Stage::AfterQuantize);
        }

        // 13. Overlay sprites, in screen pixels: in a frame with none, only while the image still
        // holds the last frame's.
        if plan.run_overlay {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: crate::gpu::pass_label("overlay"),
                color_attachments: &[color_attachment(&self.t.ui.view, Some(wgpu::Color::TRANSPARENT))],
                timestamp_writes: self.gpu_times.pass(P_OVERLAY),
                ..Default::default()
            });
            if !self.data.overlay.is_empty() {
                pass.set_pipeline(&self.pipes.overlay);
                pass.set_bind_group(0, &self.ui_globals_bg, &[]);
                pass.set_bind_group(1, &self.sprite_bg, &[]);
                pass.set_vertex_buffer(0, self.overlay_buf.slice(..));
                if !self.data.has_ui_clips {
                    pass.draw(0..4, 0..self.data.overlay.len() as u32);
                } else {
                    for run in &self.data.overlay_clips {
                        if run.end > run.start && run.rect[2] > 0 && run.rect[3] > 0 {
                            pass.set_scissor_rect(run.rect[0], run.rect[1], run.rect[2], run.rect[3]);
                            pass.draw(0..4, run.start..run.end);
                        }
                    }
                }
            }
            pass_count += 1;
        }
        self.overlay_clear = self.data.overlay.is_empty();

        // 14. Upscale to the window, or to a copy of it that custom passes then draw into the window.
        let upscale_bg = &self.upscale_bgs[plan.upscale_idx()];
        #[cfg(feature = "gfx-custom-shaders")]
        if custom_summary.any_screen {
            let views = scene_views(&self.t, &self.frame_history, &self.standins, &self.linear);
            let map = [view.dst_origin.x, view.dst_origin.y, view.virt.x / view.dst_size.x, view.virt.y / view.dst_size.y, plan.upscale.src_origin[0], plan.upscale.src_origin[1]];
            let target = self.custom.screen_target(&self.gpu, plan.custom_passes, out_size, map, &views);
            Self::fullscreen_pass(&mut enc, "upscale", self.gpu_times.pass(P_UPSCALE), target, &self.pipes.upscale, &self.globals_bg, upscale_bg);
            self.custom.encode_screen(&mut enc, &mut self.gpu_times, plan.custom_passes, out);
            pass_count += 1 + self.custom.count_at(plan.custom_passes, custom::Stage::Screen);
        } else {
            Self::fullscreen_pass(&mut enc, "upscale", self.gpu_times.pass(P_UPSCALE), out, &self.pipes.upscale, &self.globals_bg, upscale_bg);
            pass_count += 1;
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            Self::fullscreen_pass(&mut enc, "upscale", self.gpu_times.pass(P_UPSCALE), out, &self.pipes.upscale, &self.globals_bg, upscale_bg);
            pass_count += 1;
        }

        #[cfg(feature = "debug-overlay")]
        {
            if !self.data.debug.is_empty() {
                pass_count += 1;
            }
            self.debug_layer.encode(&self.gpu, &self.pipes.debug, &mut enc, out, self.window_size, &self.data.debug, &mut self.gpu_times, P_DEBUG);
        }

        self.last_lit_idx = lit_idx;
        self.last_final_src.store(plan.final_src.as_u8(), Ordering::Relaxed);
        self.last_ran_distort = plan.run_distort;
        self.last_ran_quantize = plan.run_quantize;
        self.last_pass_count = pass_count;

        self.gpu_times.resolve(&mut enc);
        self.gpu.queue.submit([enc.finish()]);
        self.gpu_times.end();
    }

    /// Waits for GPU timings still on their way back, so `gpu_times` covers every frame rendered so far.
    /// For benchmarks and headless runs; it blocks until the GPU is idle.
    pub fn flush_gpu_times(&mut self) {
        self.gpu_times.flush(&self.gpu);
    }

    /// Flushes atlas uploads and rebinds every pass that samples the atlas if it grew.
    fn flush_atlas_and_rebind(&mut self) {
        let gpu = &self.gpu;
        self.atlas.flush(gpu);
        if self.atlas.take_rebind() {
            let fv = self.fluid.vel_view(self.psim_has_fluid, &self.standins);
            self.sprite_bg = Self::make_sprite_bg(gpu, &self.layouts.sprite, &self.atlas, &self.fx_buf, &self.layers_buf, &self.swap_view, &self.pushes_buf, fv, &self.atlas_linear, &self.atlas_nearest);
            let (layout, atlas, layers, swaps, pushes, al, an) = (&self.layouts.sprite, &self.atlas, &self.layers_buf, &self.swap_view, &self.pushes_buf, &self.atlas_linear, &self.atlas_nearest);
            self.batches.rebind(|fx| Self::make_sprite_bg(gpu, layout, atlas, fx, layers, swaps, pushes, fv, al, an));
            #[cfg(feature = "gfx-world-mirrors")]
            self.tilemaps.rebind(gpu, &self.layouts.tilemap, &self.atlas);
            self.pspawn_bg = Self::make_pspawn_bg(gpu, &self.layouts.pspawn, &self.particles, &self.atlas);
            self.paint_layers.rebind_stamps(gpu, &self.layouts.paint_stamps, &self.atlas);
            #[cfg(feature = "debug-overlay")]
            self.debug_layer.rebind(gpu, &self.layouts.debug, &self.atlas);
            let seeds_final = self.sdf_pass.seeds_final(&self.t);
            self.light_pass.rebind_atlas(gpu, &self.layouts.light, &self.t, seeds_final, &self.linear, &self.atlas);
            self.volumetrics.rebind_atlas(gpu, &self.t, &self.linear, &self.atlas);
        }
    }

    /// Rebinds particle simulation, sprite sway, GI, and buffer inspector bind groups whenever
    /// fluid transitions between active and inactive (or after fluid textures are recreated).
    fn sync_fluid_bindings(&mut self) {
        let fluid_on = self.fluid.is_active(self.settings.fluid);
        if fluid_on == self.psim_has_fluid {
            return;
        }
        let gpu = &self.gpu;
        let t = &self.t;
        let fv = self.fluid.vel_view(fluid_on, &self.standins);
        let dye_views = self.fluid.dye_views(fluid_on, &self.standins);
        self.psim_bg = Self::make_psim_bg(gpu, &self.layouts.psim, &self.particles, &t.sdf.view, &self.linear, &self.rings_buf, &self.splat_keys, fv);
        self.sprite_bg = Self::make_sprite_bg(gpu, &self.layouts.sprite, &self.atlas, &self.fx_buf, &self.layers_buf, &self.swap_view, &self.pushes_buf, fv, &self.atlas_linear, &self.atlas_nearest);
        let (layout, atlas, layers, swaps, pushes, al, an) = (&self.layouts.sprite, &self.atlas, &self.layers_buf, &self.swap_view, &self.pushes_buf, &self.atlas_linear, &self.atlas_nearest);
        self.batches.rebind(|fx| Self::make_sprite_bg(gpu, layout, atlas, fx, layers, swaps, pushes, fv, al, an));
        self.gi.bind_fluid(gpu, t, dye_views, &self.linear);
        self.inspect.mark_dirty();
        self.psim_has_fluid = fluid_on;
    }

    /// Flushes any CPU-queued particles, shatters, bursts, or paint stamps into GPU buffers/textures
    /// before reading them back. Returns a command encoder only if GPU passes were recorded.
    #[cfg(feature = "save")]
    fn prepare_gpu_save(&mut self) -> Option<wgpu::CommandEncoder> {
        let mut enc: Option<wgpu::CommandEncoder> = None;

        if !self.pending_bursts.is_empty() {
            for i in 0..self.pending_bursts.len() {
                let b = self.pending_bursts[i];
                let _ = self.particles.queue_burst(&b);
            }
            self.pending_bursts.clear();
            self.pending_burst_dropped = 0;
        }

        if self.particles.has_pending() {
            if self.particles.has_pending_shatters() {
                self.flush_atlas_and_rebind();
            }
            self.particles.flush(&self.gpu);
            if self.particles.shatter_texels > 0 {
                let pspawn = self.pipes.ensure_pspawn(&self.gpu, &self.shaders, &self.layouts);
                let e = enc.get_or_insert_with(|| self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gpu save flush") }));
                let mut pass = e.begin_compute_pass(&wgpu::ComputePassDescriptor { label: crate::gpu::pass_label("particle spawn"), timestamp_writes: None });
                pass.set_pipeline(pspawn);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &self.pspawn_bg, &[]);
                pass.dispatch_workgroups(self.particles.shatter_texels.div_ceil(64), 1, 1);
            }
            if self.particles.burst_count() > 0 {
                let pburst = self.pipes.ensure_pburst(&self.gpu, &self.shaders, &self.layouts);
                let e = enc.get_or_insert_with(|| self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gpu save flush") }));
                let mut pass = e.begin_compute_pass(&wgpu::ComputePassDescriptor { label: crate::gpu::pass_label("particle burst"), timestamp_writes: None });
                pass.set_pipeline(pburst);
                pass.set_bind_group(0, &self.globals_bg, &[]);
                pass.set_bind_group(1, &self.pburst_bg, &[]);
                pass.dispatch_workgroups(self.particles.burst_count().div_ceil(64), 1, 1);
            }
        }

        if self.paint_layers.has_pending_stamps() {
            self.flush_atlas_and_rebind();
            self.pipes.ensure_paint(&self.gpu, &self.shaders, &self.layouts);
            let paint_pipes = self.pipes.paint.as_ref().unwrap();
            let e = enc.get_or_insert_with(|| self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("gpu save flush") }));
            self.paint_layers.flush(
                &self.gpu,
                Some(paint_pipes),
                &self.atlas,
                &self.layers,
                &self.globals_bg,
                self.last_origin,
                self.frame_no,
                e,
                &mut self.gpu_times,
                P_OPAQUE,
            );
        }

        enc
    }

    /// Synchronously captures visuals-only GPU state (`Particles`, `PaintLayers`, `Fluid`) for
    /// `WorldSave` (ADR-0004). Skips GPU submission completely when all three subsystems are idle.
    #[cfg(feature = "save")]
    pub fn save_gpu_state(&mut self) -> crate::gpu_save::GpuSave {
        let enc = self.prepare_gpu_save();
        let active_fluid = self.fluid.active_ref(self.settings.fluid);
        let plan = crate::gpu_save::plan_capture(&self.particles, &self.paint_layers, active_fluid);
        crate::gpu_save::capture_sync(&self.gpu, &self.particles, &self.paint_layers, active_fluid, enc, plan)
    }

    /// Starts a non-blocking async GPU readback for rolling checkpoints (ADR-0004). Returns a
    /// token if started, or `None` if another async readback is already in flight. Does not block
    /// on `device.poll`; retrieve the finished `GpuSave` via [`Renderer::poll_gpu_save`].
    #[cfg(feature = "save")]
    pub fn begin_gpu_save(&mut self) -> Option<u64> {
        if self.gpu_readback.is_pending() {
            return None;
        }
        let enc = self.prepare_gpu_save();
        let active_fluid = self.fluid.active_ref(self.settings.fluid);
        let plan = crate::gpu_save::plan_capture(&self.particles, &self.paint_layers, active_fluid);
        self.gpu_readback.begin(&self.gpu, &self.particles, &self.paint_layers, active_fluid, enc, plan)
    }

    /// Non-blocking poll (`PollType::Poll`) for an in-flight async GPU readback started by
    /// [`Renderer::begin_gpu_save`]. Returns `Some((token, gpu_save))` once ready, else `None`.
    #[cfg(feature = "save")]
    pub fn poll_gpu_save(&mut self) -> Option<(u64, crate::gpu_save::GpuSave)> {
        self.gpu_readback.poll(&self.gpu)
    }

    /// Whether an async GPU readback started by [`Renderer::begin_gpu_save`] is currently in flight.
    #[cfg(feature = "save")]
    pub fn has_pending_gpu_save(&self) -> bool {
        self.gpu_readback.is_pending()
    }

    /// Whether the async GPU readback staging buffer has been allocated (zero until first non-empty async capture).
    #[cfg(feature = "save")]
    pub fn has_gpu_save_staging(&self) -> bool {
        self.gpu_readback.has_staging()
    }

    /// Validates a `GpuSave` atomically before mutating live GPU state (rule R10).
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn validate_gpu_state(&self, gpu: &crate::gpu_save::GpuSave, expected_fluid_half: Option<bool>) -> Result<(), String> {
        crate::gpu_save::validate_gpu_save(&self.particles, &self.paint_layers, self.internal, expected_fluid_half, gpu)
    }

    /// Atomically validates and uploads visuals-only GPU state (`Particles`, `PaintLayers`, `Fluid`).
    /// On error, leaves live GPU state untouched (rule R10).
    #[cfg(feature = "save")]
    pub fn load_gpu_state(&mut self, gpu: &crate::gpu_save::GpuSave) -> Result<(), String> {
        self.validate_gpu_state(gpu, self.settings.fluid.map(|f| f.half))?;
        self.apply_gpu_state_validated(gpu);
        Ok(())
    }

    /// Uploads a pre-validated `GpuSave` into `Particles`, `PaintLayers`, and `Fluid`.
    #[cfg(feature = "save")]
    #[doc(hidden)]
    pub fn apply_gpu_state_validated(&mut self, gpu: &crate::gpu_save::GpuSave) {
        self.pending_bursts.clear();
        self.pending_burst_dropped = 0;
        self.fluid.clear_pending();
        self.sim_steps = 0;

        match &gpu.particles {
            Some(ps) => self.particles.restore_from_save(&self.gpu, ps),
            None => self.particles.clear_all(&self.gpu),
        }

        match &gpu.paint {
            Some(paint) => {
                let max_used = self.paint_layers.restore_from_save(&self.gpu, paint);
                self.frame_no = self.frame_no.max(max_used);
            }
            None => self.paint_layers.clear_all(&self.gpu),
        }

        if self.fluid.restore_from_save(&self.gpu, &self.t.sdf.view, &self.t.light.view, self.internal, gpu.fluid.as_ref(), self.settings.fluid, self.frame_no, &self.standins) {
            self.psim_has_fluid = false;
        }
        self.sync_fluid_bindings();
    }

    /// Clears stale GPU-resident simulation visuals (`Particles`, `PaintLayers`, `Fluid`), e.g. when
    /// loading a CPU-only `WorldSave` whose `gpu` field is `None`.
    pub fn clear_gpu_sim_state(&mut self) {
        self.sim_steps = 0;
        self.clear_particles();
        self.clear_all_paint();
        self.clear_fluid();
    }

    /// Removes every particle, and the bursts waiting to become particles. Particle kinds stay.
    #[doc(hidden)]
    pub fn clear_particles(&mut self) {
        self.pending_bursts.clear();
        self.pending_burst_dropped = 0;
        self.particles.clear_all(&self.gpu);
    }

    /// Forgets everything painted into every paint layer, and the stamps not yet drawn.
    #[doc(hidden)]
    pub fn clear_all_paint(&mut self) {
        self.paint_layers.clear_all(&self.gpu);
    }

    /// Removes the fluid and the splats waiting to join it. While `Settings::fluid` is on,
    /// the next render makes an empty one.
    #[doc(hidden)]
    pub fn clear_fluid(&mut self) {
        self.fluid.clear();
        self.sync_fluid_bindings();
    }

    fn fullscreen_pass(
        enc: &mut wgpu::CommandEncoder,
        label: &str,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
        target: &wgpu::TextureView,
        pipe: &wgpu::RenderPipeline,
        globals: &wgpu::BindGroup,
        bg: &wgpu::BindGroup,
    ) {
        gpu::fullscreen_pass(enc, label, timestamp_writes, target, pipe, globals, bg);
    }
}

// Re-exported so games can build instances by hand, for `StaticBatch::raw`.
pub use frame::SpriteInstance as RawSprite;
const _: () = assert!(std::mem::size_of::<SpriteInstance>() == 16);

#[cfg(test)]
mod feature_gate_tests {
    #[allow(unused_imports)]
    use super::*;
    #[allow(unused_imports)]
    use std::mem::size_of;

    #[test]
    fn disabled_pass_adapters_collapse_to_zero_sized_types() {
        #[cfg(not(feature = "gfx-gi"))]
        assert_eq!(size_of::<gi_pass::GiAdapter>(), 0);
        #[cfg(not(feature = "gfx-fluid"))]
        assert_eq!(size_of::<fluid::FluidAdapter>(), 0);
        #[cfg(not(feature = "gfx-water"))]
        {
            assert_eq!(size_of::<water::WaterAdapter>(), 0);
            assert_eq!(size_of::<water::WaterBatch>(), 0);
        }
        #[cfg(not(feature = "gfx-fog"))]
        assert_eq!(size_of::<fog::FogAdapter>(), 0);
        #[cfg(not(feature = "gfx-volumetrics"))]
        assert_eq!(size_of::<volumetrics::VolumetricsAdapter>(), 0);
        #[cfg(not(feature = "gfx-trails"))]
        assert_eq!(size_of::<trails_pass::TrailsAdapter>(), 0);
        #[cfg(not(feature = "gfx-feedback"))]
        assert_eq!(size_of::<feedback::FeedbackAdapter>(), 0);
        #[cfg(not(any(feature = "gfx-feedback", feature = "gfx-custom-shaders")))]
        assert_eq!(size_of::<feedback::FrameHistory>(), 0);
        #[cfg(not(feature = "gfx-world-mirrors"))]
        {
            assert_eq!(size_of::<terrain_gpu::TerrainAdapter>(), 0);
            assert_eq!(size_of::<solids_gpu::SolidsAdapter>(), 0);
            assert_eq!(size_of::<tilemap_gpu::TilemapAdapter>(), 0);
        }
        #[cfg(not(feature = "gfx-custom-shaders"))]
        {
            assert_eq!(size_of::<custom::CustomPasses>(), 0);
            assert_eq!(size_of::<custom::PassRequests>(), 0);
            assert_eq!(size_of::<custom_material::Materials>(), 0);
            assert_eq!(size_of::<frame::MaterialUniformRequests>(), 0);
        }
        #[cfg(not(feature = "gfx-inspect"))]
        assert_eq!(size_of::<inspect_pass::InspectAdapter>(), 0);
        #[cfg(not(feature = "gfx-hot-reload"))]
        assert_eq!(size_of::<engine_shaders::EngineShaders>(), 0);
        #[cfg(not(feature = "gfx-palette-regions"))]
        assert_eq!(size_of::<palette_regions::PaletteMaskAdapter>(), 0);
        #[cfg(not(feature = "gfx-foresight"))]
        assert_eq!(size_of::<film::FilmAdapter>(), 0);
    }
}
