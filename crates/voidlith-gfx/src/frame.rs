//! The per-frame draw recorder. Everything here is plain data in reused buffers.

use super::atlas::{Sprite, TextureFilter};
use super::contact_shadow::{ContactShadowBatch, ContactShadowBuilder};
use super::grass::{GrassFrame, TreadMarks};
use super::fog::{FogViewer, MAX_FOG_VIEWERS};
use super::font::{Align, Font, FontId};
use super::custom_material::{MATERIAL_UNIFORM_BYTES, MAX_MATERIALS, MaterialId, MaterialMark};
use super::palette_regions::{MAX_PALETTE_MASKS, MAX_PALETTE_REGIONS, PaletteId, PaletteMaskBuilder, PaletteMaskInstance, PaletteRegionBuilder, PaletteRegionRaw};
use super::primitives::{PrimBatch, PrimBuilder, RibbonPoint};
use super::raster::{RasterPreset, RasterRow, RasterTable};
use super::rich_text::{RichTextStyle, TextIcons};
use super::translucent::{Blend, Marked};
use super::water::{WaterBatch, WaterBuilder};
use voidlith_sim::transition::TransitionLook;
use voidlith_sim::color::Color;
use voidlith_sim::input::Input;
use voidlith_sim::sim::push::PushRaw;
use voidlith_sim::sim::{MAX_PUSHES, PushField};
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

pub const FLIP_X: u8 = 1;
pub const FLIP_Y: u8 = 2;
/// The effect entry's `more.yzw` say how the sprite wobbles (SPEC 8.4).
pub const WOBBLE: u8 = 4;
/// The effect entry's `transform` turns and scales the sprite (SPEC 8.4).
pub const TRANSFORM: u8 = 8;
pub const UNLIT: u8 = 16;
pub const SHADOW: u8 = 32;
/// The sprite sways in the wind: its effect entry's fourth parameter is the amount.
pub const SWAY: u8 = 64;
/// The effect entry's `outline` says how to outline the sprite (SPEC 8.4).
pub const OUTLINE: u8 = 128;

/// The 16-byte record the GPU receives for each sprite.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct SpriteInstance {
    pub pos: [f32; 2],
    pub sprite: u16,
    pub fx: u16,
    pub layer: u8,
    pub order: u8,
    pub flags: u8,
    pub opacity: u8,
}

/// Extra parameters for sprites that use effects. Entry 0 is the identity.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct FxEntry {
    pub tint: [f32; 4],
    pub flash: [f32; 4],
    pub params: [f32; 4], // emissive, dissolve, trail, sway
    /// rgb the outline's colour, linear; w 1 inner, 2 outer, 0 none (SPEC 8.4).
    pub outline: [f32; 4],
    /// x the palette swap set plus 1, 0 for none; y, z, w the wobble's amplitude in
    /// pixels, frequency in waves a row and speed in waves a second (SPEC 8.4).
    pub more: [f32; 4],
    /// rgb the silhouette's colour, linear, where the sprite is hidden (SPEC 8.4); w a swaying sprite's
    /// stir and stiffness as the whole number `stir + 256 × stiffness`, each in 256ths of its
    /// range (`Sway`), 0.0 for none.
    pub silhouette: [f32; 4],
    /// The 2×2 matrix a, b, c, d that takes a point of the sprite, from its pivot, to the
    /// screen: (a x + b y, c x + d y) (SPEC 8.4). Identity when not transformed.
    pub transform: [f32; 4],
    /// xy the top-left width and height shown in pixels, 0 for all of it (`SpriteBuilder::crop`);
    /// z per-sprite gloss (0..1, `SpriteBuilder::gloss`); w per-sprite Clean Rotation override
    /// (0 inherit `Settings::clean_rotation`, 1 force on, -1 force off).
    pub crop: [f32; 4],
}

const STIR: f32 = 2.0;

/// How a swaying sprite answers the wind (SPEC 8.4).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Sway {
    /// As `SpriteBuilder::sway`: the top row's shift per pixel-a-tick of wind. Negative leans against it.
    pub amount: f32,
    /// How far the sprite's own stir moves it, 0 to 1, the same motion and scale as `GrassLook::variation` gives a tuft. 0 none.
    pub stir: f32,
    /// How the shift grows up the sprite: the row k rows above the base of h moves by (k / (h - 1))^stiffness of the top row's. 1 to 4; 1 is linear, as `.sway()`.
    pub stiffness: f32,
}

impl Sway {
    /// The sway of `SpriteBuilder::sway(amount)`: no stir, a linear bend.
    pub const fn new(amount: f32) -> Sway {
        Sway { amount, stir: 0.0, stiffness: 1.0 }
    }
    /// A tree or a bush: the stir of a tuft of grass and a trunk that stays planted while the crown moves.
    pub const fn plant(amount: f32) -> Sway {
        Sway { amount, stir: 0.3, stiffness: 2.0 }
    }
    fn sanitized(self) -> Sway {
        let pick = |v: f32, lo: f32, hi: f32, default: f32| if v.is_finite() { v.clamp(lo, hi) } else { default };
        let d = Sway::new(0.0);
        Sway { amount: self.amount, stir: pick(self.stir, 0.0, 1.0, d.stir), stiffness: pick(self.stiffness, 1.0, 4.0, d.stiffness) }
    }
    pub(crate) fn reach(e: &FxEntry) -> f32 {
        let stir = (e.silhouette[3] as u32 & 255) as f32 / 255.0;
        e.params[3].abs() * (1.0 + STIR * stir)
    }
    fn packed(self) -> f32 {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round();
        byte(self.stir) + 256.0 * byte((self.stiffness - 1.0) / 3.0)
    }
}

impl FxEntry {
    pub const IDENTITY: FxEntry = FxEntry { tint: [1.0, 1.0, 1.0, 0.0], flash: [0.0; 4], params: [0.0; 4], outline: [0.0; 4], more: [0.0; 4], silhouette: [0.0; 4], transform: [1.0, 0.0, 0.0, 1.0], crop: [0.0; 4] };
}

/// A palette swap set: up to `MAX_SWAP_PAIRS` colour pairs, kept by the renderer
/// (`Renderer::add_swap_set`) and named by sprites with `.swap(set)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SwapSet(pub u16);

/// How many sprites a frame can draw silhouettes of; more are dropped and counted.
pub const MAX_SILHOUETTES: usize = 1024;

/// How many swap sets the renderer keeps, and how many colour pairs a set holds.
pub const MAX_SWAP_SETS: usize = 256;
pub const MAX_SWAP_PAIRS: usize = 16;

/// The size of an effect entry on the GPU, in bytes.
pub const FX_ENTRY_BYTES: usize = std::mem::size_of::<FxEntry>();

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct LightRaw {
    pub pos: [f32; 2],
    pub height: f32,
    pub radius: f32,
    pub color: [f32; 3],
    pub softness: f32, // 0 = no shadow
    /// The way the light shines, normalized: a spot's axis, or the way a directional light's
    /// rays travel. Zero for a point light.
    pub dir: [f32; 2],
    /// A spot's cone as the cosines of its outer and inner half-angles; -2 for none.
    pub cone: [f32; 2],
    /// Light Cookie transform: `[cos(angle), sin(angle), scale, 0.0]`.
    pub cookie_xform: [f32; 4],
    /// Light Cookie offset (UV offset for Point/Spot; world-pixel scroll for Directional).
    pub cookie_offset: [f32; 2],
    /// `0` = no cookie; `sprite.0 as u32 + 1` = atlas sprite index (`Sprite::WHITE == Sprite(0)`).
    pub cookie_id: u32,
    pub _cookie_pad: u32,
}

const _: () = assert!(std::mem::size_of::<LightRaw>() == 80);

pub use voidlith_sim::types::{Light, LightKind, Shadow, StackStr, spot_cone};

/// Most lights that can opt into volumetric SDF god rays in one frame.
pub const MAX_VOLUMETRIC_LIGHTS: usize = 32;

/// Compact GPU record for a light that opted into volumetric SDF god rays (`shaders/volumetrics.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct VolLightRaw {
    /// xy world position, z radius (0 for directional), w volumetric strength.
    pub pos_rad_str: [f32; 4],
    /// rgb linear colour * intensity, w unused.
    pub color: [f32; 4],
    /// xy normalized direction, zw spot cone cosines (-2 for none).
    pub dir_cone: [f32; 4],
    /// Light Cookie transform: `[cos(angle), sin(angle), scale, 0.0]`.
    pub cookie_xform: [f32; 4],
    /// Light Cookie offset (UV offset for Point/Spot; world-pixel scroll for Directional).
    pub cookie_offset: [f32; 2],
    /// `0` = no cookie; `sprite.0 as u32 + 1` = atlas sprite index (`Sprite::WHITE == Sprite(0)`).
    pub cookie_id: u32,
    pub _cookie_pad: u32,
}

const _: () = assert!(std::mem::size_of::<VolLightRaw>() == 80);

/// Most distortion rings a frame can hold; more are dropped and counted.
pub const MAX_DISTORT_RINGS: usize = 16;

/// A ring that pushes pixels outward: shockwaves and ripples.
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct DistortRaw {
    pub center: [f32; 2],
    pub radius: f32,
    pub width: f32,
    pub strength: f32,
    pub _pad: [f32; 3],
}

/// How a sprite bends the picture when it is recorded with `Frame::distort`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Distort {
    /// Heat haze: inside the sprite's shape the picture wobbles sideways, in waves that rise.
    Haze {
        /// The furthest a pixel is pushed, in pixels.
        strength: f32,
        /// Height of one wave in pixels.
        wavelength: f32,
        /// Waves that pass a point per second.
        speed: f32,
    },
    /// The sprite's own image says where to push: red above 128 pushes right, below 128 left;
    /// green above 128 pushes down, below 128 up. `strength` is the push in pixels at full red or green.
    Map { strength: f32 },
}

impl Distort {
    /// Heat haze with waves 6 pixels high, one and a half passing per second.
    pub fn haze(strength: f32) -> Distort {
        Distort::Haze { strength, wavelength: 6.0, speed: 1.5 }
    }
    pub fn map(strength: f32) -> Distort {
        Distort::Map { strength }
    }
}

/// Most distinct UI Clip scissor runs a single frame's Pass 13 overlay can record;
/// additional runs are dropped and counted in `Renderer::dropped`.
pub const MAX_UI_CLIPS: usize = 128;

/// Maximum nesting depth for `Frame::ui_clip` / `Frame::with_ui_clip` scissor regions;
/// deeper pushes are counted in `Renderer::dropped` and inherit the innermost active clip.
pub const MAX_UI_CLIP_DEPTH: usize = 8;

/// A contiguous range of `FrameData::overlay` instances rendered under one Pass 13 UI Clip
/// scissor rectangle `[x, y, w, h]` in virtual `t.ui` pixel coordinates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct OverlayClip {
    pub start: u32,
    pub end: u32,
    pub rect: [u32; 4],
}

fn clamp_ui_clip(min: Vec2, size: Vec2, vw: u32, vh: u32) -> [u32; 4] {
    if !min.is_finite() || !size.is_finite() || size.x <= 0.0 || size.y <= 0.0 || vw == 0 || vh == 0 {
        return [0, 0, 0, 0];
    }
    let max_x = min.x + size.x;
    let max_y = min.y + size.y;
    let wf = vw as f32;
    let hf = vh as f32;
    let x0 = min.x.floor().clamp(0.0, wf) as u32;
    let y0 = min.y.floor().clamp(0.0, hf) as u32;
    let x1 = max_x.floor().clamp(0.0, wf) as u32;
    let y1 = max_y.floor().clamp(0.0, hf) as u32;
    if x1 <= x0 || y1 <= y0 {
        [0, 0, 0, 0]
    } else {
        [x0, y0, x1 - x0, y1 - y0]
    }
}

fn intersect_ui_clip(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = a[0].saturating_add(a[2]).min(b[0].saturating_add(b[2]));
    let y1 = a[1].saturating_add(a[3]).min(b[1].saturating_add(b[3]));
    if x1 <= x0 || y1 <= y0 {
        [0, 0, 0, 0]
    } else {
        [x0, y0, x1 - x0, y1 - y0]
    }
}

pub struct FrameData {
    pub sprites: Vec<SpriteInstance>,
    pub overlay: Vec<SpriteInstance>,
    /// Sprites that bend the picture instead of being drawn.
    pub distort_sprites: Vec<SpriteInstance>,
    /// Pushes and dye for the fluid this frame (SPEC 12), at most `MAX_FLUID_SPLATS`.
    pub fluid_splats: Vec<super::fluid::FluidSplat>,
    /// Deterministic CPU Push Field entries for interactive `.sway()` foliage (ADR-0002).
    #[doc(hidden)]
    pub pushes: [PushRaw; MAX_PUSHES],
    #[doc(hidden)]
    pub push_count: usize,
    /// GPU Particle Bursts recorded this frame, at most `MAX_BURSTS`.
    pub bursts: Vec<super::particles::Burst>,
    /// Sprites to break into particles this frame, at most `MAX_SHATTERS`.
    pub shatters: Vec<super::particles::Shatter>,
    pub fx: Vec<FxEntry>,
    pub lights: Vec<LightRaw>,
    /// Opt-in lights that cast volumetric SDF god rays (at most `MAX_VOLUMETRIC_LIGHTS`).
    pub vol_lights: Vec<VolLightRaw>,
    pub distort: Vec<DistortRaw>,
    /// World-space analytic palette regions for this frame (at most `MAX_PALETTE_REGIONS`).
    pub(crate) palette_regions: Vec<PaletteRegionRaw>,
    /// Sprite palette mask instances for this frame (at most `MAX_PALETTE_MASKS`).
    pub(crate) palette_masks: Vec<PaletteMaskInstance>,
    pub camera: Vec2,
    pub camera_zoom: f32,
    pub shake: Vec2,
    /// Presentation-time flash reduction flag (`author || player`, ADR-0015), set by `Renderer::begin_frame`.
    pub(crate) reduce_flashes: bool,
    pub dropped: u32,
    #[doc(hidden)]
    pub window: glam::UVec2,
    #[cfg(feature = "debug-overlay")]
    #[doc(hidden)]
    pub debug: Vec<super::debug_layer::DebugInstance>,
    #[cfg(feature = "debug-overlay")]
    #[doc(hidden)]
    pub debug_boxes: Vec<super::debug_layer::DebugBox>,
    #[cfg(feature = "debug-overlay")]
    #[doc(hidden)]
    pub debug_labels: Vec<super::debug_layer::DebugLabel>,
    /// Every font the renderer holds, by `FontId`; the first is the built-in one.
    pub fonts: Vec<Font>,
    /// Fixed-capacity inline sprite icon table for Rich Text (`{icon:name}`).
    pub(crate) icons: TextIcons,
    /// The sprites, by their index in `sprites`, drawn a second time where they are hidden
    /// (`SpriteBuilder::silhouette`), and room to copy their instances for the GPU.
    pub silhouettes: Vec<u32>,
    #[doc(hidden)]
    pub silhouette_instances: Vec<SpriteInstance>,
    /// The sprites drawn by a pass of their own: translucent ones and ones with a material.
    pub(crate) marks: Marks,
    pub(crate) grass: GrassFrame,
    /// Pixel-perfect primitives and ribbons recorded this frame.
    pub(crate) prims: PrimBatch,
    /// Per-row raster effects staged for this frame (SPEC 9.9).
    pub(crate) raster: RasterTable,
    /// Optional per-frame override for the built-in HDR Feedback pass (`Frame::feedback`).
    #[doc(hidden)]
    pub feedback: Option<super::feedback::Feedback>,
    /// Low-res HDR 2D water volumes and interpolated wave heights staged for this frame.
    pub(crate) water: WaterBatch,
    /// Live GPU SDF Fog of War viewers recorded this frame (ADR-0003).
    #[doc(hidden)]
    pub fog_viewers: [FogViewer; MAX_FOG_VIEWERS],
    #[doc(hidden)]
    pub fog_viewer_count: usize,
    /// Optional CPU `FogMap` explored bitset staged for this frame (plain `Copy`, zero allocation).
    #[doc(hidden)]
    pub fog_map: Option<voidlith_sim::sim::FogMap>,
    /// What a transition does to this frame (SPEC 9.10).
    pub transition: TransitionLook,
    /// The custom passes this frame asked for, and the uniforms it gave them (SPEC 10.2).
    pub(crate) passes: super::custom::PassRequests,
    /// Contiguous Pass 13 overlay draw runs with their virtual-pixel UI Clip scissor rectangles.
    #[doc(hidden)]
    pub overlay_clips: Vec<OverlayClip>,
    clip_stack: [[u32; 4]; MAX_UI_CLIP_DEPTH],
    clip_depth: usize,
    clip_overflow: usize,
    clip_run_start: u32,
    #[doc(hidden)]
    pub has_ui_clips: bool,
    #[doc(hidden)]
    pub clip_virtual: (u32, u32),
    /// Per-material 256-byte Material Uniform updates recorded this frame (SPEC 10.3).
    #[doc(hidden)]
    pub material_uniforms: MaterialUniformRequests,
    scratch: SpriteInstance,
    pub(crate) lanes: super::split::Lanes,
}

/// Per-material 256-byte Material Uniform updates staged on a frame (`Frame::material_uniform`).
/// Preallocated once on `FrameData` and cleared via `set = 0` each frame (rule R4).
#[cfg(feature = "gfx-custom-shaders")]
#[doc(hidden)]
pub struct MaterialUniformRequests {
    pub set: u32,
    pub uniforms: Box<[[u8; MATERIAL_UNIFORM_BYTES]; MAX_MATERIALS]>,
}

#[cfg(feature = "gfx-custom-shaders")]
impl Default for MaterialUniformRequests {
    fn default() -> Self {
        MaterialUniformRequests { set: 0, uniforms: Box::new([[0; MATERIAL_UNIFORM_BYTES]; MAX_MATERIALS]) }
    }
}

#[cfg(feature = "gfx-custom-shaders")]
impl MaterialUniformRequests {
    pub(crate) fn clear(&mut self) {
        self.set = 0;
    }

    pub(crate) fn write_bytes(&mut self, i: usize, bytes: &[u8]) {
        let dst = &mut self.uniforms[i];
        dst[..bytes.len()].copy_from_slice(bytes);
        dst[bytes.len()..].fill(0);
        self.set |= 1 << i;
    }
}

#[cfg(not(feature = "gfx-custom-shaders"))]
#[derive(Default)]
#[doc(hidden)]
pub struct MaterialUniformRequests;

#[cfg(not(feature = "gfx-custom-shaders"))]
const _: () = assert!(std::mem::size_of::<MaterialUniformRequests>() == 0);

#[cfg(not(feature = "gfx-custom-shaders"))]
impl MaterialUniformRequests {
    pub(crate) fn clear(&mut self) {}
    pub(crate) fn write_bytes(&mut self, _i: usize, _bytes: &[u8]) {}
}

/// The frame's sprites that a pass of their own draws, by their index in its sprites,
/// plus preallocated Contact Shadows staged for this frame.
pub(crate) struct Marks {
    /// Drawn in the translucent pass with their blend (`SpriteBuilder::translucent`); at most
    /// `GfxConfig::max_translucent`.
    pub translucent: Vec<Marked>,
    /// Drawn with a custom material (`SpriteBuilder::material`); at most
    /// `GfxConfig::max_material_sprites`.
    pub materials: Vec<MaterialMark>,
    /// Depth-tested, sky-clipped Contact Shadows staged for this frame.
    pub contact_shadows: ContactShadowBatch,
    pub treads: TreadMarks,
}

impl Marks {
    pub(crate) fn new(max_translucent: usize, max_material_sprites: usize) -> Marks {
        Marks { translucent: Vec::with_capacity(max_translucent), materials: Vec::with_capacity(max_material_sprites), contact_shadows: ContactShadowBatch::new(), treads: TreadMarks::new() }
    }

    pub(crate) fn clear(&mut self) {
        self.translucent.clear();
        self.materials.clear();
        self.contact_shadows.clear();
        self.treads.clear();
    }
}

/// Built-in 3x5 font covering ASCII 32..=95. Each row is 3 bits, left pixel highest.
#[rustfmt::skip]
pub const FONT: [[u8; 5]; 64] = [
    [0,0,0,0,0],[2,2,2,0,2],[5,5,0,0,0],[5,7,5,7,5],[3,6,2,3,6],[5,1,2,4,5],[2,5,2,5,3],[2,2,0,0,0],
    [1,2,2,2,1],[4,2,2,2,4],[0,5,2,5,0],[0,2,7,2,0],[0,0,0,2,4],[0,0,7,0,0],[0,0,0,0,2],[1,1,2,4,4],
    [7,5,5,5,7],[2,6,2,2,7],[7,1,7,4,7],[7,1,3,1,7],[5,5,7,1,1],[7,4,7,1,7],[7,4,7,5,7],[7,1,1,2,2],
    [7,5,7,5,7],[7,5,7,1,7],[0,2,0,2,0],[0,2,0,2,4],[1,2,4,2,1],[0,7,0,7,0],[4,2,1,2,4],[7,1,2,0,2],
    [7,5,7,4,7],[2,5,7,5,5],[6,5,6,5,6],[3,4,4,4,3],[6,5,5,5,6],[7,4,6,4,7],[7,4,6,4,4],[3,4,5,5,3],
    [5,5,7,5,5],[7,2,2,2,7],[1,1,1,5,2],[5,5,6,5,5],[4,4,4,4,7],[5,7,7,5,5],[6,5,5,5,5],[2,5,5,5,2],
    [6,5,6,4,4],[2,5,5,7,3],[6,5,6,5,5],[3,4,2,1,6],[7,2,2,2,2],[5,5,5,5,7],[5,5,5,5,2],[5,5,7,7,5],
    [5,5,2,5,5],[5,5,2,2,2],[7,1,2,4,7],[3,2,2,2,3],[4,4,2,1,1],[6,2,2,2,6],[2,5,0,0,0],[0,0,0,0,7],
];

impl FrameData {
    #[cfg_attr(not(feature = "debug-overlay"), allow(unused_variables))]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        max_sprites: usize,
        max_overlay: usize,
        max_fx: usize,
        max_lights: usize,
        max_distort: usize,
        max_distort_sprites: usize,
        max_debug: usize,
        max_translucent: usize,
        max_material_sprites: usize,
        max_prim_verts: u32,
        max_prim_indices: u32,
    ) -> FrameData {
        FrameData {
            sprites: Vec::with_capacity(max_sprites),
            overlay: Vec::with_capacity(max_overlay),
            distort_sprites: Vec::with_capacity(max_distort_sprites),
            fluid_splats: Vec::with_capacity(super::fluid::MAX_FLUID_SPLATS),
            pushes: [PushRaw::zeroed(); MAX_PUSHES],
            push_count: 0,
            bursts: Vec::with_capacity(super::particles::MAX_BURSTS),
            shatters: Vec::with_capacity(super::particles::MAX_SHATTERS),
            fx: Vec::with_capacity(max_fx),
            lights: Vec::with_capacity(max_lights),
            vol_lights: Vec::with_capacity(MAX_VOLUMETRIC_LIGHTS),
            distort: Vec::with_capacity(max_distort),
            palette_regions: Vec::with_capacity(MAX_PALETTE_REGIONS),
            palette_masks: Vec::with_capacity(MAX_PALETTE_MASKS),
            camera: Vec2::ZERO,
            camera_zoom: 1.0,
            shake: Vec2::ZERO,
            reduce_flashes: false,
            dropped: 0,
            window: glam::UVec2::ZERO,
            #[cfg(feature = "debug-overlay")]
            debug: Vec::with_capacity(max_debug),
            #[cfg(feature = "debug-overlay")]
            debug_boxes: Vec::with_capacity(super::debug_layer::MAX_DEBUG_BOXES),
            #[cfg(feature = "debug-overlay")]
            debug_labels: Vec::with_capacity(super::debug_layer::MAX_DEBUG_LABELS),
            fonts: Vec::new(),
            icons: TextIcons::new(),
            silhouettes: Vec::with_capacity(MAX_SILHOUETTES),
            silhouette_instances: Vec::with_capacity(MAX_SILHOUETTES),
            marks: Marks::new(max_translucent, max_material_sprites),
            grass: GrassFrame::new(),
            prims: PrimBatch::new(max_prim_verts, max_prim_indices),
            raster: RasterTable::new(),
            feedback: None,
            water: WaterBatch::new(),
            fog_viewers: [FogViewer::circle(Vec2::ZERO, 0.0); MAX_FOG_VIEWERS],
            fog_viewer_count: 0,
            fog_map: None,
            transition: TransitionLook::NONE,
            passes: Default::default(),
            overlay_clips: Vec::with_capacity(MAX_UI_CLIPS),
            clip_stack: [[0; 4]; MAX_UI_CLIP_DEPTH],
            clip_depth: 0,
            clip_overflow: 0,
            clip_run_start: 0,
            has_ui_clips: false,
            clip_virtual: (0, 0),
            material_uniforms: Default::default(),
            scratch: SpriteInstance::zeroed(),
            lanes: super::split::Lanes::none(),
        }
    }

    fn active_clip_rect(&self, full_rect: [u32; 4]) -> [u32; 4] {
        if self.clip_depth > 0 { self.clip_stack[self.clip_depth - 1] } else { full_rect }
    }

    fn flush_overlay_clip_run(&mut self, full_rect: [u32; 4]) {
        let end = self.overlay.len() as u32;
        if end > self.clip_run_start {
            let rect = self.active_clip_rect(full_rect);
            if rect[2] > 0 && rect[3] > 0 {
                if self.overlay_clips.len() < self.overlay_clips.capacity() {
                    self.overlay_clips.push(OverlayClip { start: self.clip_run_start, end, rect });
                } else {
                    self.dropped += 1;
                }
            }
            self.clip_run_start = end;
        }
    }

    /// Flushes any trailing overlay sprites recorded under the active UI Clip before Pass 13 draws.
    #[doc(hidden)]
    pub fn finalize_ui_clips(&mut self, ui_w: u32, ui_h: u32) {
        self.flush_overlay_clip_run([0, 0, ui_w, ui_h]);
    }

    /// Applies opt-in fluid blast and distortion ring coupling for an accepted Particle Burst,
    /// counting capacity overflows in `dropped`. Fluid coupling is skipped while `fluid_active` is false.
    #[doc(hidden)]
    pub fn apply_burst_coupling(&mut self, b: &super::particles::Burst, fluid_active: bool) {
        let pos = b.sanitized_pos();
        let radius = b.coupling_radius();
        if fluid_active && b.fluid_push > 0.0 && b.fluid_push.is_finite() {
            if self.fluid_splats.len() < self.fluid_splats.capacity() {
                self.fluid_splats.push(super::fluid::FluidSplat::Burst { pos, speed: b.fluid_push, radius });
            } else {
                self.dropped += 1;
            }
        }
        if b.distortion > 0.0 && b.distortion.is_finite() {
            if self.distort.len() < self.distort.capacity() {
                self.distort.push(DistortRaw { center: pos.into(), radius, width: 6.0, strength: b.distortion, _pad: [0.0; 3] });
            } else {
                self.dropped += 1;
            }
        }
    }

    pub fn clear(&mut self) {
        self.sprites.clear();
        self.overlay.clear();
        self.distort_sprites.clear();
        self.fluid_splats.clear();
        self.push_count = 0;
        self.bursts.clear();
        self.shatters.clear();
        self.fx.clear();
        self.fx.push(FxEntry::IDENTITY);
        self.lights.clear();
        self.vol_lights.clear();
        self.distort.clear();
        self.palette_regions.clear();
        self.palette_masks.clear();
        self.camera_zoom = 1.0;
        self.shake = Vec2::ZERO;
        self.dropped = 0;
        self.transition = TransitionLook::NONE;
        self.passes.clear();
        self.material_uniforms.clear();
        self.silhouettes.clear();
        self.marks.clear();
        self.grass.clear();
        self.prims.clear();
        self.raster.clear();
        self.feedback = None;
        self.water.clear();
        self.fog_viewer_count = 0;
        self.fog_map = None;
        self.overlay_clips.clear();
        self.clip_depth = 0;
        self.clip_overflow = 0;
        self.clip_run_start = 0;
        self.has_ui_clips = false;
        #[cfg(feature = "debug-overlay")]
        {
            self.debug.clear();
            self.debug_boxes.clear();
            self.debug_labels.clear();
        }
    }

    /// Records a world sprite directly into `FrameData` without constructing a `Frame` wrapper.
    pub(crate) fn push_sprite(&mut self, sprite: Sprite, pos: Vec2) -> SpriteBuilder<'_> {
        let inst = SpriteInstance { pos: pos.into(), sprite: sprite.0, fx: 0, layer: 0, order: 0, flags: 0, opacity: 255 };
        let FrameData { sprites, scratch, dropped, fx, silhouettes, marks, .. } = self;
        let cap = fx.capacity();
        Frame::push(sprites, scratch, fx, cap, dropped, inst, Some(silhouettes), Some(marks), None)
    }

    /// Records a light directly into `FrameData` without constructing a `Frame` wrapper.
    pub(crate) fn push_light(&mut self, l: Light) {
        if self.lights.len() == self.lights.capacity() {
            self.dropped += 1;
            return;
        }
        let c = l.color;
        // A directional light is marked by a radius of 0; a spot by a cone above -2.
        let (radius, dir, cone) = match l.kind {
            LightKind::Point => (l.radius, Vec2::ZERO, [-2.0; 2]),
            LightKind::Spot { dir, half_angle, edge } => (l.radius, dir.normalize_or_zero(), spot_cone(half_angle, edge)),
            LightKind::Directional { dir } => (0.0, dir.normalize_or(Vec2::Y), [-2.0; 2]),
        };
        if radius <= 0.0 && !matches!(l.kind, LightKind::Directional { .. }) {
            return;
        }
        let (cookie_id, cookie_xform, cookie_offset) = match l.cookie {
            Some(sprite) => {
                let angle = if l.cookie_angle.is_finite() { l.cookie_angle } else { 0.0 };
                let (sin_a, cos_a) = angle.sin_cos();
                let default_scale = if matches!(l.kind, LightKind::Directional { .. }) { 64.0 } else { 1.0 };
                let scale = if l.cookie_scale.is_finite() && l.cookie_scale > 0.0 { l.cookie_scale } else { default_scale };
                let offset = if l.cookie_offset.is_finite() { l.cookie_offset } else { Vec2::ZERO };
                (sprite.0 as u32 + 1, [cos_a, sin_a, scale, 0.0], offset.into())
            }
            None => (0, [1.0, 0.0, 1.0, 0.0], [0.0; 2]),
        };
        self.lights.push(LightRaw {
            pos: l.pos.into(),
            height: l.height,
            radius,
            color: [c.r * l.intensity, c.g * l.intensity, c.b * l.intensity],
            softness: match l.shadow {
                Shadow::None => 0.0,
                Shadow::Hard => 64.0,
                Shadow::Soft(s) => s.max(0.5),
            },
            dir: dir.into(),
            cone,
            cookie_xform,
            cookie_offset,
            cookie_id,
            _cookie_pad: 0,
        });
        if l.volumetric > 0.0 && l.volumetric.is_finite() {
            if self.vol_lights.len() < self.vol_lights.capacity() {
                self.vol_lights.push(VolLightRaw {
                    pos_rad_str: [l.pos.x, l.pos.y, radius, l.volumetric],
                    color: [c.r * l.intensity, c.g * l.intensity, c.b * l.intensity, 1.0],
                    dir_cone: [dir.x, dir.y, cone[0], cone[1]],
                    cookie_xform,
                    cookie_offset,
                    cookie_id,
                    _cookie_pad: 0,
                });
            } else {
                self.dropped += 1;
            }
        }
    }
}

/// Handed to `Game::draw`. Records what to show this frame.
pub struct Frame<'a> {
    #[doc(hidden)]
    pub d: &'a mut FrameData,
    #[doc(hidden)]
    pub alpha: f32,
    #[doc(hidden)]
    pub virt: Vec2,
    #[doc(hidden)]
    pub guard: u32,
    #[doc(hidden)]
    pub time: f32,
    #[doc(hidden)]
    pub tick: u32,
    /// The game's input, for prompts that name its controls. Set by the engine.
    #[doc(hidden)]
    pub input: Option<&'a Input>,
    /// The game's tuned values, for `tune` in `draw`. Set by the engine.
    #[doc(hidden)]
    pub tuning: Option<&'a mut crate::tuning::Tuning>,
    /// Active localization tables, for `tr` and localized `hint` in `draw`. Set by the engine.
    #[doc(hidden)]
    pub locale: Option<&'a voidlith_sim::locale::Localization>,
    /// Time is held going back (`Time::rewinding`). Set by the engine.
    #[doc(hidden)]
    pub rewinding: bool,
}

/// What `Frame::input` gives for a frame that was handed no input.
static NO_INPUT: Input = Input::NONE;

/// What `Frame::locale` gives for a frame that was handed no localization state.
static NO_LOCALE: voidlith_sim::locale::Localization = voidlith_sim::locale::Localization::EMPTY;

impl<'a> Frame<'a> {
    /// Fraction of a tick since the last update, for blending previous and current positions.
    pub fn alpha(&self) -> f32 {
        self.alpha
    }

    /// The game's input, as it is now, for prompts on screen: `frame.input().hint("{jump}
    /// JUMP")` names the jump's control on the device the player is using (`Input::device`),
    /// and changes as soon as they pick up a pad or go back to the keyboard. Live even while
    /// the game is paused or replaying. A frame the engine did not make (`Renderer::begin_frame`
    /// called by hand) has an input with nothing bound, unless `with_input` gave it one.
    pub fn input(&self) -> &'a Input {
        self.input.unwrap_or(&NO_INPUT)
    }

    /// Is time held going back (`Time::rewinding`)? The moment shown is one the world is
    /// stepping back through, for `draw` to give a look of its own.
    pub fn rewinding(&self) -> bool {
        self.rewinding
    }

    /// Hands the frame an input for `input()` to give.
    pub fn with_input(mut self, input: &'a Input) -> Frame<'a> {
        self.input = Some(input);
        self
    }

    /// Active localization state, live even while paused or replaying (ADR-0016).
    pub fn locale(&self) -> &'a voidlith_sim::locale::Localization {
        self.locale.unwrap_or(&NO_LOCALE)
    }

    /// Hands the frame a `Localization` table for `locale()`, `tr()`, and `hint()` to read.
    pub fn with_locale(mut self, locale: &'a voidlith_sim::locale::Localization) -> Frame<'a> {
        self.locale = Some(locale);
        self
    }

    /// Translates `key` through the active -> default -> raw-key fallback chain with `{name}`
    /// placeholder substitution into `out` with zero heap allocations.
    pub fn write_tr(&self, key: &str, args: &[(&str, &str)], out: &mut impl std::fmt::Write) {
        self.locale().write_tr(key, args, out);
    }

    /// Translates `key` through the active -> default -> raw-key fallback chain with `{name}`
    /// placeholder substitution.
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.locale().tr(key, args)
    }

    /// Zero-allocation raw template lookup with active -> default -> raw-key fallback.
    pub fn tr_raw<'b>(&'b self, key: &'b str) -> &'b str {
        self.locale().get(key)
    }

    /// Resolves a localized control-hint template (a locale key or literal template with inline
    /// `{tr:key}` references) for the active input device.
    pub fn hint(&self, template_or_key: &str) -> String {
        self.locale().hint(self.input(), template_or_key)
    }

    /// Like `Frame::hint`, targeting a specific `InputDevice`.
    pub fn hint_on(&self, template_or_key: &str, device: voidlith_sim::input::InputDevice) -> String {
        self.locale().hint_on(self.input(), template_or_key, device)
    }

    /// Like `Frame::hint`, also substituting `{name}` placeholders from `args`.
    pub fn hint_with(&self, template_or_key: &str, args: &[(&str, &str)]) -> String {
        self.locale().hint_with(self.input(), template_or_key, args)
    }

    /// Sets the world position at the centre of the view.
    pub fn camera(&mut self, center: Vec2) {
        self.d.camera = center;
    }

    pub fn camera_center(&self) -> Vec2 {
        self.d.camera
    }

    /// Sets the camera zoom for this frame (`1.0` = 1:1 virtual size, `2.0` = 2× zoomed in,
    /// `0.5` = 2× zoomed out). Clamped to `0.05..=64.0`; non-finite values default to `1.0`.
    pub fn camera_zoom(&mut self, zoom: f32) {
        self.d.camera_zoom = if zoom.is_finite() { zoom.clamp(0.05, 64.0) } else { 1.0 };
    }

    /// The camera zoom set for this frame (`1.0` by default).
    pub fn camera_zoom_level(&self) -> f32 {
        self.d.camera_zoom
    }

    /// What a transition does to this frame: a fade, a mosaic or a wipe, applied by the
    /// quantizer. `ctx.fx.transition` sets it for you; set it by hand to drive one yourself.
    pub fn transition(&mut self, look: TransitionLook) {
        self.d.transition = look;
    }

    /// Runs a custom pass (SPEC 10.2) in this frame; a pass not asked for does not run.
    /// `.uniform(value)` on the result gives it this frame's uniform.
    pub fn pass(&mut self, id: super::custom::PassId) -> super::custom::PassFrame<'_> {
        let i = id.0 as usize % super::custom::MAX_CUSTOM_PASSES;
        self.d.passes.ask(i);
        super::custom::PassFrame { r: &mut self.d.passes, i }
    }

    /// Sets the 256-byte Material Uniform (`Params` at `@group(3) @binding(0)`) for custom
    /// material `id` on this frame (SPEC 10.3). Shared by frame sprites, tile layers, and
    /// `StaticBatch` chunks using `id`; persists across frames until overwritten.
    pub fn material_uniform<T: Pod>(&mut self, id: MaterialId, value: T) {
        const { assert!(std::mem::size_of::<T>() <= MATERIAL_UNIFORM_BYTES, "a material's uniform holds at most 256 bytes") };
        let i = id.0 as usize;
        if i >= MAX_MATERIALS {
            return;
        }
        self.d.material_uniforms.write_bytes(i, bytemuck::bytes_of(&value));
    }

    /// Visible world rectangle as (top-left, bottom-right).
    pub fn view_bounds(&self) -> (Vec2, Vec2) {
        let view = self.virt / self.d.camera_zoom.max(1e-3);
        let tl = self.d.camera - view * 0.5;
        (tl, tl + view)
    }

    pub fn virtual_size(&self) -> Vec2 {
        self.virt
    }

    /// Records `inst` in `list` if it has room, else counts it as dropped. Effect entries go
    /// to `fx`, at most `fx_cap` of them.
    /// A sprite of the world names `silhouettes` and `marks`; a `StaticBatch` sprite passes
    /// `batch_materials` instead of `marks` (no translucent pass or contact shadows, but custom
    /// materials are supported).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push<'b>(
        list: &'b mut Vec<SpriteInstance>,
        scratch: &'b mut SpriteInstance,
        fx: &'b mut Vec<FxEntry>,
        fx_cap: usize,
        dropped: &'b mut u32,
        inst: SpriteInstance,
        silhouettes: Option<&'b mut Vec<u32>>,
        marks: Option<&'b mut Marks>,
        batch_materials: Option<&'b mut Vec<MaterialMark>>,
    ) -> SpriteBuilder<'b> {
        if list.len() < list.capacity() {
            list.push(inst);
            let index = (list.len() - 1) as u32;
            SpriteBuilder { inst: list.last_mut().unwrap(), fx, fx_cap, dropped, lost: false, index, silhouettes, marks, batch_materials, full: 0 }
        } else {
            *dropped += 1;
            *scratch = inst;
            SpriteBuilder { inst: scratch, fx, fx_cap, dropped, lost: true, index: 0, silhouettes: None, marks: None, batch_materials: None, full: 0 }
        }
    }

    /// Draws a sprite in the world. Returns a builder for optional settings.
    pub fn sprite(&mut self, sprite: Sprite, pos: Vec2) -> SpriteBuilder<'_> {
        self.d.push_sprite(sprite, pos)
    }

    /// Draws a sprite on the overlay, in screen pixels. Unlit and never quantized.
    pub fn ui_sprite(&mut self, sprite: Sprite, pos: Vec2) -> SpriteBuilder<'_> {
        let inst = SpriteInstance { pos: pos.into(), sprite: sprite.0, fx: 0, layer: 0, order: 0, flags: 0, opacity: 255 };
        let FrameData { overlay, scratch, dropped, fx, .. } = &mut *self.d;
        let cap = fx.capacity();
        Self::push(overlay, scratch, fx, cap, dropped, inst, None, None, None)
    }

    /// Pushes a hardware UI Clip scissor rectangle covering `[min, min + size]` in virtual screen
    /// pixels onto Pass 13 (`overlay`), intersecting with any active parent UI Clip.
    /// Non-finite or non-positive rectangles clamp to an empty region that hides inner overlay
    /// draws without error. Nesting past `MAX_UI_CLIP_DEPTH` or recording more than `MAX_UI_CLIPS`
    /// runs counts in `Renderer::dropped` with zero heap allocation.
    pub fn ui_clip(&mut self, min: Vec2, size: Vec2) {
        let (vw, vh) = self.d.clip_virtual;
        self.d.has_ui_clips = true;
        if self.d.clip_depth >= MAX_UI_CLIP_DEPTH {
            self.d.dropped += 1;
            self.d.clip_overflow += 1;
            return;
        }
        self.d.flush_overlay_clip_run([0, 0, vw, vh]);
        let clamped = clamp_ui_clip(min, size, vw, vh);
        let rect = if self.d.clip_depth > 0 { intersect_ui_clip(self.d.clip_stack[self.d.clip_depth - 1], clamped) } else { clamped };
        self.d.clip_stack[self.d.clip_depth] = rect;
        self.d.clip_depth += 1;
    }

    /// Pops the innermost UI Clip pushed by `Frame::ui_clip`, restoring the parent scissor region
    /// or full-screen overlay drawing when the stack empties. No-op when no clip is active.
    pub fn ui_unclip(&mut self) {
        if self.d.clip_overflow > 0 {
            self.d.clip_overflow -= 1;
            return;
        }
        if self.d.clip_depth == 0 {
            return;
        }
        let (vw, vh) = self.d.clip_virtual;
        self.d.flush_overlay_clip_run([0, 0, vw, vh]);
        self.d.clip_depth -= 1;
    }

    /// Runs `f` with a hardware UI Clip scissor rectangle `[min, min + size]` active on Pass 13
    /// (`overlay`), popping it automatically before returning `f`'s result.
    pub fn with_ui_clip<R>(&mut self, min: Vec2, size: Vec2, f: impl FnOnce(&mut Frame<'a>) -> R) -> R {
        self.ui_clip(min, size);
        let r = f(self);
        self.ui_unclip();
        r
    }

    /// Flushes and clears any unclosed game UI Clip stack before engine HUD passes draw on Pass 13.
    #[doc(hidden)]
    pub fn reset_ui_clips(&mut self) {
        if self.d.clip_depth > 0 || self.d.clip_overflow > 0 {
            let (vw, vh) = self.d.clip_virtual;
            self.d.flush_overlay_clip_run([0, 0, vw, vh]);
            self.d.clip_depth = 0;
            self.d.clip_overflow = 0;
        }
    }

    /// Draws a crisp pixel-snapped line from `a` to `b` (1 px wide by default; call `.width(px)` to widen).
    pub fn line(&mut self, a: Vec2, b: Vec2, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.line(a, b, color, dropped)
    }

    /// Draws a filled pixel-snapped axis-aligned rectangle from `min` with `size`.
    pub fn rect(&mut self, min: Vec2, size: Vec2, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.rect(min, size, color, dropped)
    }

    /// Draws a pixel-snapped axis-aligned rectangle outline of `thickness` pixels (4 non-overlapping edge rects).
    pub fn rect_outline(&mut self, min: Vec2, size: Vec2, thickness: f32, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.rect_outline(min, size, thickness, color, dropped)
    }

    /// Draws an exact symmetric pixel-art filled circle centered at `center` with `radius` pixels.
    pub fn circle(&mut self, center: Vec2, radius: f32, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.circle(center, radius, color, dropped)
    }

    /// Draws an exact symmetric pixel-art ring centered at `center` with outer `radius` and `thickness` pixels.
    pub fn ring(&mut self, center: Vec2, radius: f32, thickness: f32, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.ring(center, radius, thickness, color, dropped)
    }

    /// Draws connected miter/bevel line segments of `width` pixels through `points`.
    pub fn polyline(&mut self, points: &[Vec2], width: f32, color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.polyline(points, width, color, dropped)
    }

    /// Draws a filled simple polygon (convex or concave) using deterministic zero-alloc ear-clipping.
    pub fn polygon(&mut self, points: &[Vec2], color: Color) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.polygon(points, color, dropped)
    }

    /// Draws a variable-width, per-vertex coloured ribbon along `points` with continuous `(u, v)` coordinates
    /// (call `.sprite(sprite)` for nearest-neighbor atlas sampling).
    pub fn ribbon(&mut self, points: &[RibbonPoint]) -> PrimBuilder<'_> {
        let FrameData { prims, dropped, .. } = &mut *self.d;
        prims.ribbon(points, dropped)
    }

    pub fn light(&mut self, l: Light) {
        self.d.push_light(l);
    }

    /// Adds a distortion ring. `strength` is the push in pixels at the ring's crest.
    /// Pushes the fluid: adds `velocity`, in pixels a tick, in a disc of `radius` at `pos`
    /// (SPEC 12). Nothing while the fluid is off. At most 32 splats a frame; more are dropped
    /// and counted.
    pub fn fluid_impulse(&mut self, pos: Vec2, velocity: Vec2, radius: f32) {
        self.fluid_splat(super::fluid::FluidSplat::Impulse { pos, velocity, radius });
    }

    /// Adds dye to the fluid in a disc: `dye` is density, temperature (hot dye rises) and
    /// two free channels.
    pub fn fluid_emit(&mut self, pos: Vec2, dye: [f32; 4], radius: f32) {
        self.fluid_splat(super::fluid::FluidSplat::Emit { pos, dye, radius });
    }

    fn fluid_splat(&mut self, s: super::fluid::FluidSplat) {
        if self.d.fluid_splats.len() < self.d.fluid_splats.capacity() {
            self.d.fluid_splats.push(s);
        } else {
            self.d.dropped += 1;
        }
    }

    /// Uploads active impulses from a deterministic CPU `PushField` for interactive `.sway()`
    /// foliage this frame (ADR-0002). Up to `MAX_PUSHES` entries total per frame; excess entries
    /// drop cleanly and increment `Renderer::dropped()`. Zero heap allocations.
    pub fn push_field(&mut self, field: &PushField) {
        let mut dropped = 0u32;
        field.write_raw(&mut self.d.pushes, &mut self.d.push_count, &mut dropped);
        self.d.dropped += dropped;
    }

    /// Records a one-frame directional wake impulse (`age = 0`) at world `pos` with velocity `vel`
    /// and radial reach `radius` for interactive `.sway()` foliage. Non-finite inputs or
    /// non-positive `radius` are ignored.
    pub fn push_wake(&mut self, pos: Vec2, vel: Vec2, radius: f32) {
        if !pos.is_finite() || !vel.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return;
        }
        if self.d.push_count < MAX_PUSHES {
            self.d.pushes[self.d.push_count] = PushRaw::wake(pos, vel, radius, 1.0);
            self.d.push_count += 1;
        } else {
            self.d.dropped += 1;
        }
    }

    /// Records a one-frame radial outward blast impulse (`age = 0`) at world `pos` with `speed`
    /// and radial reach `radius` for interactive `.sway()` foliage. Non-finite inputs or
    /// non-positive `radius` are ignored.
    pub fn push_blast(&mut self, pos: Vec2, speed: f32, radius: f32) {
        if !pos.is_finite() || !speed.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return;
        }
        if self.d.push_count < MAX_PUSHES {
            self.d.pushes[self.d.push_count] = PushRaw::blast(pos, speed, radius, 1.0);
            self.d.push_count += 1;
        } else {
            self.d.dropped += 1;
        }
    }

    /// How many Push Field impulses were recorded on this frame (`0..=MAX_PUSHES`).
    pub fn push_count(&self) -> usize {
        self.d.push_count
    }

    pub fn distort_ring(&mut self, center: Vec2, radius: f32, width: f32, strength: f32) {
        if self.d.distort.len() < self.d.distort.capacity() {
            self.d.distort.push(DistortRaw { center: center.into(), radius, width, strength, _pad: [0.0; 3] });
        } else {
            self.d.dropped += 1;
        }
    }

    /// Emits a GPU-expanded Particle Burst this frame. Up to `MAX_BURSTS` per frame
    /// (shared with `Renderer::burst`); excess bursts are dropped and counted in
    /// `Renderer::dropped`. When `fluid_push > 0` or `distortion > 0`, also couples a radial
    /// fluid blast and/or distortion ring. A burst with `count == 0` is a no-op.
    pub fn burst(&mut self, b: super::particles::Burst) {
        if b.count == 0 {
            return;
        }
        if self.d.bursts.len() < self.d.bursts.capacity() {
            self.d.bursts.push(b);
        } else {
            self.d.dropped += 1;
        }
    }

    /// Breaks a sprite into particles on this frame, as `Renderer::shatter` does and with the
    /// same rules. Up to `MAX_SHATTERS` per frame; the rest are dropped and counted in
    /// `Renderer::dropped`.
    pub fn shatter(&mut self, s: super::particles::Shatter) {
        if self.d.shatters.len() < self.d.shatters.capacity() {
            self.d.shatters.push(s);
        } else {
            self.d.dropped += 1;
        }
    }

    /// Composes a per-row raster shift and linear RGB colour multiplier onto virtual row `vy`
    /// (`0..virt_h`, SPEC 9.9). Horizontal shifts add and tints multiply with earlier raster
    /// writes on the same row. Rows outside `0..virt_h` are ignored.
    pub fn raster_row(&mut self, vy: u32, shift_x: f32, tint: Color) {
        let virt_h = self.virt.y as u32;
        self.d.raster.compose_row(vy, virt_h, self.guard, shift_x, tint);
    }

    /// Replaces virtual row `vy` (`0..virt_h`) in the raster table with `row` (SPEC 9.9).
    /// Non-negative `row.src_y` is interpreted as a virtual row index and translated by `guard`.
    pub fn set_raster_row(&mut self, vy: u32, row: RasterRow) {
        let virt_h = self.virt.y as u32;
        self.d.raster.set_row(vy, virt_h, self.guard, row);
    }

    /// Visits every virtual row `0..virt_h` in the raster table in place (SPEC 9.9).
    pub fn raster_rows(&mut self, f: impl FnMut(u32, &mut RasterRow)) {
        let virt_h = self.virt.y as u32;
        self.d.raster.edit_rows(virt_h, self.guard, f);
    }

    /// Composes a built-in raster preset (wave, heat shimmer, or waterline mirror) into this
    /// frame's per-row raster table (SPEC 9.9). Multiple calls compose cleanly: horizontal
    /// shifts add, linear tints multiply, and waterline mirrors set `src_y`.
    pub fn raster(&mut self, preset: RasterPreset) {
        let virt_h = self.virt.y as u32;
        self.d.raster.apply_preset(preset, virt_h, self.guard, self.time);
    }

    /// Whether any raster effects have been recorded on this frame.
    pub fn has_raster(&self) -> bool {
        self.d.raster.active
    }

    /// Overrides `Settings::feedback` for this frame only.
    /// Passing `Feedback::off()` skips the built-in Feedback pass for this frame.
    pub fn feedback(&mut self, feedback: super::feedback::Feedback) {
        self.d.feedback = Some(feedback);
    }

    /// Records a live GPU SDF Fog of War sight viewer for Pass 9d (ADR-0003).
    /// Up to `MAX_FOG_VIEWERS` (`8`) viewers per frame; excess viewers are dropped and counted
    /// in `Renderer::dropped`. Zero heap allocations.
    pub fn fog_viewer(&mut self, viewer: FogViewer) {
        if self.d.fog_viewer_count < MAX_FOG_VIEWERS {
            self.d.fog_viewers[self.d.fog_viewer_count] = viewer;
            self.d.fog_viewer_count += 1;
        } else {
            self.d.dropped += 1;
        }
    }

    /// How many live Fog of War viewers were recorded on this frame (`0..=MAX_FOG_VIEWERS`).
    pub fn fog_viewer_count(&self) -> usize {
        self.d.fog_viewer_count
    }

    /// Supplies the deterministic CPU `FogMap` explored memory for Pass 9d this frame (ADR-0003). Plain `Copy` into preallocated `FrameData` storage with zero heap allocation;
    /// GPU texture upload is dirty-tracked by `(origin, cell_size, generation)`.
    pub fn fog_map(&mut self, map: &voidlith_sim::sim::FogMap) {
        self.d.fog_map = Some(*map);
    }

    /// Records a world-space 2D water volume covering `[min, min + size]` and returns a fluent
    /// `WaterBuilder` mutating the entry in place with zero heap allocation.
    /// Up to `MAX_WATER_VOLUMES` per frame; excess volumes drop cleanly and increment `Renderer::dropped()`.
    pub fn water(&mut self, min: Vec2, size: Vec2) -> WaterBuilder<'_> {
        let FrameData { water, dropped, .. } = &mut *self.d;
        water.push(min, size, self.alpha, dropped)
    }

    /// How many 2D water volumes were recorded on this frame.
    pub fn water_volume_count(&self) -> usize {
        self.d.water.len()
    }

    /// Records a depth-tested, sky-clipped Contact Shadow centered at world `pos` with elliptical
    /// `radius` (`(rx, ry)` in pixels) and returns a fluent `ContactShadowBuilder` mutating the
    /// entry in place with zero heap allocation. Up to `MAX_CONTACT_SHADOWS` per
    /// frame (combined with `SpriteBuilder::contact_shadow`); excess shadows drop cleanly and
    /// increment `Renderer::dropped()`.
    pub fn contact_shadow(&mut self, pos: Vec2, radius: Vec2) -> ContactShadowBuilder<'_> {
        let FrameData { marks, dropped, .. } = &mut *self.d;
        marks.contact_shadows.push(pos, radius, dropped)
    }

    /// How many Contact Shadows (standalone and sprite-attached combined) were recorded on this frame.
    pub fn contact_shadow_count(&self) -> usize {
        self.d.marks.contact_shadows.len()
    }

    /// Overrides the active palette inside a world-space circle (`center`, `radius`) with
    /// `palette`. Up to `MAX_PALETTE_REGIONS` regions per frame; later regions win where they
    /// overlap. Chain `.feather(px)` and `.rim(color)` on the returned builder.
    pub fn palette_circle(&mut self, center: Vec2, radius: f32, palette: PaletteId) -> PaletteRegionBuilder<'_> {
        if !radius.is_finite() || radius <= 0.0 || !center.is_finite() {
            return PaletteRegionBuilder::new(None);
        }
        if self.d.palette_regions.len() < self.d.palette_regions.capacity() {
            self.d.palette_regions.push(PaletteRegionRaw::circle(center, radius, Some(palette)));
            PaletteRegionBuilder::new(self.d.palette_regions.last_mut())
        } else {
            self.d.dropped += 1;
            PaletteRegionBuilder::new(None)
        }
    }

    /// Overrides the active palette inside a world-space axis-aligned rectangle (`min`..`max`)
    /// with `palette`. Up to `MAX_PALETTE_REGIONS` regions per frame; later regions win where they
    /// overlap. Chain `.feather(px)` and `.rim(color)` on the returned builder.
    pub fn palette_rect(&mut self, min: Vec2, max: Vec2, palette: PaletteId) -> PaletteRegionBuilder<'_> {
        if !min.is_finite() || !max.is_finite() || min.x == max.x || min.y == max.y {
            return PaletteRegionBuilder::new(None);
        }
        if self.d.palette_regions.len() < self.d.palette_regions.capacity() {
            self.d.palette_regions.push(PaletteRegionRaw::rect(min, max, Some(palette)));
            PaletteRegionBuilder::new(self.d.palette_regions.last_mut())
        } else {
            self.d.dropped += 1;
            PaletteRegionBuilder::new(None)
        }
    }

    /// How many analytic palette regions were recorded on this frame.
    pub fn palette_region_count(&self) -> usize {
        self.d.palette_regions.len()
    }

    /// Stamps a sprite's opaque silhouette (`alpha >= 0.5`) into the optional sprite palette
    /// mask (`r8uint`) with `palette`. Skipped at zero GPU cost when no masks are recorded.
    /// Up to `MAX_PALETTE_MASKS` per frame; later masks win where they overlap.
    pub fn palette_mask(&mut self, sprite: Sprite, pos: Vec2, palette: PaletteId) -> PaletteMaskBuilder<'_> {
        if !pos.is_finite() {
            return PaletteMaskBuilder::new(None);
        }
        if self.d.palette_masks.len() < self.d.palette_masks.capacity() {
            self.d.palette_masks.push(PaletteMaskInstance {
                pos: pos.into(),
                transform: [1.0, 0.0, 0.0, 1.0],
                sprite: sprite.0,
                _pad0: 0,
                layer: 0,
                palette: palette.0,
                flags: 0,
                _pad1: 0,
            });
            PaletteMaskBuilder::new(self.d.palette_masks.last_mut())
        } else {
            self.d.dropped += 1;
            PaletteMaskBuilder::new(None)
        }
    }

    /// How many sprite palette masks were recorded on this frame.
    pub fn palette_mask_count(&self) -> usize {
        self.d.palette_masks.len()
    }

    /// Bends the picture inside a sprite's shape instead of drawing the sprite: heat haze over
    /// lava, the pull of a portal, a ripple you painted. The sprite's alpha is how much of the
    /// effect each pixel gets, so soft edges fade it out. Pushes from several sprites and from
    /// rings add up, and the sum is rounded to whole pixels.
    pub fn distort(&mut self, sprite: Sprite, pos: Vec2, how: Distort) -> DistortBuilder<'_> {
        let FrameData { distort_sprites, scratch, dropped, fx, .. } = &mut *self.d;
        let params = match how {
            Distort::Haze { strength, wavelength, speed } => [strength, 0.0, wavelength, speed],
            Distort::Map { strength } => [strength, 1.0, 0.0, 0.0],
        };
        // Without room for its settings the sprite would bend nothing in particular, so it is dropped.
        let fx_index = if fx.len() < fx.capacity() && distort_sprites.len() < distort_sprites.capacity() {
            fx.push(FxEntry { params, ..FxEntry::IDENTITY });
            Some((fx.len() - 1) as u16)
        } else {
            None
        };
        let inst = SpriteInstance { pos: pos.into(), sprite: sprite.0, fx: fx_index.unwrap_or(0), layer: 0, order: 0, flags: 0, opacity: 255 };
        match fx_index {
            Some(_) => {
                distort_sprites.push(inst);
                DistortBuilder { inst: distort_sprites.last_mut().unwrap() }
            }
            None => {
                *dropped += 1;
                *scratch = inst;
                DistortBuilder { inst: scratch }
            }
        }
    }

    /// Pushes one sprite per glyph of `text` in `font`, top-left of the first line at `pos`.
    /// With a box, lines wrap within its width and sit in it as `Align` says. Returns how
    /// many glyphs found no room.
    #[allow(clippy::too_many_arguments)]
    fn glyphs(list: &mut Vec<SpriteInstance>, font: &Font, fx: u16, pos: Vec2, text: &str, layer: u8, flags: u8, boxed: Option<(f32, Align)>) -> u32 {
        let mut dropped = 0;
        let mut put = |list: &mut Vec<SpriteInstance>, sprite: super::atlas::Sprite, at: [f32; 2]| {
            if list.len() < list.capacity() {
                list.push(SpriteInstance { pos: at, sprite: sprite.0, fx, layer, order: 0, flags, opacity: 255 });
            } else {
                dropped += 1;
            }
        };
        let Some((wrap, align)) = boxed else {
            // No box: one pass, a new line at each `\n`.
            let (mut pen, mut top, mut prev) = (0.0f32, pos.y, None);
            for c in text.chars() {
                if c == '\n' {
                    (pen, top, prev) = (0.0, top + font.line_height(), None);
                    continue;
                }
                if let Some(p) = prev {
                    pen += font.kern(p, c) as f32;
                }
                let g = font.glyph(c);
                if let Some(sprite) = g.sprite {
                    put(list, sprite, [pos.x + pen + g.offset.0 as f32, top + g.offset.1 as f32]);
                }
                pen += g.advance as f32;
                prev = Some(c);
            }
            return dropped;
        };
        let wrap = Some(wrap);
        for (n, (line, width)) in font.lines(text, wrap).enumerate() {
            let room = wrap.unwrap_or(width) - width;
            let left = pos.x
                + match align {
                    Align::Left => 0.0,
                    Align::Center => (room * 0.5).floor(),
                    Align::Right => room,
                };
            let top = pos.y + n as f32 * font.line_height();
            font.walk(line, |_, g, pen| {
                if let Some(sprite) = g.sprite {
                    put(list, sprite, [left + pen + g.offset.0 as f32, top + g.offset.1 as f32]);
                }
            });
        }
        dropped
    }

    /// The font `id`, or the built-in one if the renderer has no such font.
    pub(super) fn font_of(fonts: &[Font], id: FontId) -> &Font {
        fonts.get(id.0 as usize).unwrap_or(&fonts[0])
    }

    fn tint_entry(fx: &mut Vec<FxEntry>, dropped: &mut u32, c: Color) -> u16 {
        if fx.len() >= fx.capacity() {
            *dropped += 1;
            return 0;
        }
        fx.push(FxEntry { tint: [c.r, c.g, c.b, 0.0], ..FxEntry::IDENTITY });
        (fx.len() - 1) as u16
    }

    /// Draws text on the overlay in screen pixels, with a 1-pixel shadow. Built-in 3x5 font, upper case.
    pub fn ui_text(&mut self, pos: Vec2, text: &str, color: Color) {
        let FrameData { overlay, fx, fonts, dropped, .. } = &mut *self.d;
        let shadow = Self::tint_entry(fx, dropped, Color::BLACK);
        let tint = Self::tint_entry(fx, dropped, color);
        *dropped += Self::glyphs(overlay, &fonts[0], shadow, pos + Vec2::ONE, text, 0, 0, None);
        *dropped += Self::glyphs(overlay, &fonts[0], tint, pos, text, 0, 0, None);
    }

    /// Draws unlit text in the world in the built-in font: `text_in(FontId::BUILTIN, ..)`
    /// with a tint, unlit, on `layer`.
    pub fn text(&mut self, pos: Vec2, text: &str, color: Color, layer: u8) {
        let FrameData { sprites, fx, fonts, dropped, .. } = &mut *self.d;
        let tint = Self::tint_entry(fx, dropped, color);
        *dropped += Self::glyphs(sprites, &fonts[0], tint, pos, text, layer, UNLIT, None);
    }

    /// Draws text in the world in `font`, one sprite per glyph, top-left of the first line at
    /// `pos`; `\n` starts a new line. The glyphs are sprites like any other, lit and on layer
    /// 0 unless told otherwise, and the builder sets every sprite effect on all of them:
    /// `frame.text_in(font, pos, "Hello").tint(gold).layer(30).unlit()`.
    pub fn text_in(&mut self, font: FontId, pos: Vec2, text: &str) -> TextBuilder<'_> {
        let FrameData { sprites, fx, fonts, dropped, .. } = &mut *self.d;
        let start = sprites.len();
        *dropped += Self::glyphs(sprites, Self::font_of(fonts, font), 0, pos, text, 0, 0, None);
        TextBuilder { glyphs: &mut sprites[start..], fx, dropped }
    }

    /// Draws text on the overlay, in screen pixels, in `font`. Unlit and never quantized, as
    /// everything on the overlay is; no shadow is added.
    pub fn ui_text_in(&mut self, font: FontId, pos: Vec2, text: &str) -> TextBuilder<'_> {
        let FrameData { overlay, fx, fonts, dropped, .. } = &mut *self.d;
        let start = overlay.len();
        *dropped += Self::glyphs(overlay, Self::font_of(fonts, font), 0, pos, text, 0, 0, None);
        TextBuilder { glyphs: &mut overlay[start..], fx, dropped }
    }

    /// Draws text in the world in a box `width` pixels wide whose top-left is `pos`: lines
    /// break at each `\n` and wrap at spaces to stay within the width (a word wider than the
    /// box is split), and each line sits left, centred or right in the box. `Font::measure`
    /// with the same width gives the size it takes.
    pub fn text_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, text: &str) -> TextBuilder<'_> {
        let FrameData { sprites, fx, fonts, dropped, .. } = &mut *self.d;
        let start = sprites.len();
        *dropped += Self::glyphs(sprites, Self::font_of(fonts, font), 0, pos, text, 0, 0, Some((width, align)));
        TextBuilder { glyphs: &mut sprites[start..], fx, dropped }
    }

    /// `text_box` on the overlay, in screen pixels.
    pub fn ui_text_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, text: &str) -> TextBuilder<'_> {
        let FrameData { overlay, fx, fonts, dropped, .. } = &mut *self.d;
        let start = overlay.len();
        *dropped += Self::glyphs(overlay, Self::font_of(fonts, font), 0, pos, text, 0, 0, Some((width, align)));
        TextBuilder { glyphs: &mut overlay[start..], fx, dropped }
    }

    /// Draws **Rich Text** in the world inside a box `width` pixels wide whose top-left is `pos`.
    /// Supports `{color:#rrggbb}` / `{c:#rrggbb}`, `{wave}`, `{shake}`,
    /// `{icon:name}`, `{/}`, and `{{`/`}}` escapes with zero heap allocations. Wraps against the
    /// full unrevealed text before applying `style.reveal`, so words never jump lines mid-typewriter.
    pub fn rich_text_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, text: &str, style: RichTextStyle) {
        let FrameData { sprites, fx, fonts, icons, dropped, .. } = &mut *self.d;
        super::rich_text::draw(sprites, fx, dropped, Self::font_of(fonts, font), icons, pos, width, align, text, style, self.time, self.tick, false);
    }

    /// `rich_text_box` on the overlay, in screen pixels. Unlit and never quantized.
    pub fn ui_rich_text_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, text: &str, style: RichTextStyle) {
        let FrameData { overlay, fx, fonts, icons, dropped, .. } = &mut *self.d;
        super::rich_text::draw(overlay, fx, dropped, Self::font_of(fonts, font), icons, pos, width, align, text, style, self.time, self.tick, true);
    }

    /// Formats `template` (resolving any matching localization key via `self.locale().get` first)
    /// against `self.input()` (emitting inline `{icon:...}` pictures for registered button icons
    /// and family-accurate text labels otherwise) and draws it in the world via **Rich Text**
    /// with zero heap allocations.
    pub fn hint_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, template: &str, style: RichTextStyle) {
        let mut buf = StackStr::<512>::new();
        let resolved = self.locale().get(template);
        self.input().write_hint(resolved, &mut buf);
        self.rich_text_box(font, pos, width, align, buf.as_str(), style);
    }

    /// `hint_box` on the overlay, in screen pixels. Unlit, never quantized, and zero-allocation.
    pub fn ui_hint_box(&mut self, font: FontId, pos: Vec2, width: f32, align: Align, template: &str, style: RichTextStyle) {
        let mut buf = StackStr::<512>::new();
        let resolved = self.locale().get(template);
        self.input().write_hint(resolved, &mut buf);
        self.ui_rich_text_box(font, pos, width, align, buf.as_str(), style);
    }

    pub fn sprite_count(&self) -> usize {
        self.d.sprites.len()
    }

    /// How many sprites this frame will draw a silhouette of.
    pub fn silhouette_count(&self) -> usize {
        self.d.silhouettes.len()
    }

    pub fn light_count(&self) -> usize {
        self.d.lights.len()
    }

    /// Offsets the camera for this frame only.
    pub fn shake(&mut self, offset: Vec2) {
        self.d.shake += offset;
    }
}

/// Edits the distortion sprite that was just recorded.
pub struct DistortBuilder<'a> {
    inst: &'a mut SpriteInstance,
}

impl<'a> DistortBuilder<'a> {
    /// The layer whose parallax the sprite follows. It does not decide what is bent: distortion applies to the whole picture.
    pub fn layer(self, layer: u8) -> Self {
        self.inst.layer = layer;
        self
    }
    pub fn flip_x(self, on: bool) -> Self {
        if on {
            self.inst.flags |= FLIP_X;
        }
        self
    }
    pub fn flip_y(self, on: bool) -> Self {
        if on {
            self.inst.flags |= FLIP_Y;
        }
        self
    }
}

/// Edits the sprite that was just recorded. Unused setters cost nothing.
pub struct SpriteBuilder<'a> {
    inst: &'a mut SpriteInstance,
    fx: &'a mut Vec<FxEntry>,
    /// The most effect entries `fx` may hold: its capacity in a frame, which never grows.
    fx_cap: usize,
    dropped: &'a mut u32,
    /// The sprite or its effect entry was dropped and already counted, so its effect settings go nowhere.
    lost: bool,
    /// This sprite's index in its list.
    index: u32,
    /// The frame's list of silhouettes, for a sprite in the world; `None` on the overlay,
    /// which has no depth to be hidden behind, and once this sprite has asked for one.
    silhouettes: Option<&'a mut Vec<u32>>,
    /// The frame's lists of translucent sprites, sprites with a material, and contact shadows;
    /// `None` on the overlay and in a static batch.
    marks: Option<&'a mut Marks>,
    /// Growable per-sprite material list when building into a `StaticBatch`; `None` elsewhere.
    batch_materials: Option<&'a mut Vec<MaterialMark>>,
    /// The side lists that were full when this sprite asked, by bit (1 translucent, 2
    /// material, 4 contact shadow), so that asking again counts it once.
    full: u8,
}

impl<'a> SpriteBuilder<'a> {
    /// A builder for a sprite that stands for others, a glyph of a text or a piece of a panel:
    /// it is kept out of the frame's lists of silhouettes, translucent sprites and materials.
    pub(super) fn detached(inst: &'a mut SpriteInstance, fx: &'a mut Vec<FxEntry>, dropped: &'a mut u32) -> SpriteBuilder<'a> {
        let fx_cap = fx.capacity();
        SpriteBuilder { inst, fx, fx_cap, dropped, lost: false, index: 0, silhouettes: None, marks: None, batch_materials: None, full: 0 }
    }

    pub(super) fn world(inst: &'a mut SpriteInstance, index: u32, fx: &'a mut Vec<FxEntry>, dropped: &'a mut u32, silhouettes: &'a mut Vec<u32>, marks: &'a mut Marks) -> SpriteBuilder<'a> {
        let fx_cap = fx.capacity();
        SpriteBuilder { inst, fx, fx_cap, dropped, lost: false, index, silhouettes: Some(silhouettes), marks: Some(marks), batch_materials: None, full: 0 }
    }

    pub(super) fn lost(scratch: &'a mut SpriteInstance, fx: &'a mut Vec<FxEntry>, dropped: &'a mut u32) -> SpriteBuilder<'a> {
        *dropped += 1;
        let fx_cap = fx.capacity();
        SpriteBuilder { inst: scratch, fx, fx_cap, dropped, lost: true, index: 0, silhouettes: None, marks: None, batch_materials: None, full: 0 }
    }

    pub fn layer(self, layer: u8) -> Self {
        self.inst.layer = layer;
        self
    }
    pub fn order(self, order: u8) -> Self {
        self.inst.order = order;
        self
    }
    pub fn flip_x(self, on: bool) -> Self {
        if on {
            self.inst.flags |= FLIP_X;
        }
        self
    }
    pub fn flip_y(self, on: bool) -> Self {
        if on {
            self.inst.flags |= FLIP_Y;
        }
        self
    }
    /// Ignore lighting; always full brightness.
    pub fn unlit(self) -> Self {
        self.inst.flags |= UNLIT;
        self
    }
    /// Block light and collide particles.
    pub fn casts_shadow(self) -> Self {
        self.inst.flags |= SHADOW;
        self
    }
    /// 0..1. Below 1 the sprite is dithered, not blended; a translucent sprite
    /// (`translucent`) is blended by it instead.
    pub fn opacity(self, a: f32) -> Self {
        self.inst.opacity = (a.clamp(0.0, 1.0) * 255.0) as u8;
        self
    }
    /// Draws the sprite in the translucent pass (SPEC 8.7) instead of the opaque one: its
    /// soft alpha, times its opacity, blends it over what is behind it by `blend`, for glows,
    /// smoke and anti-aliased art. Translucent sprites are sorted back to front by layer and
    /// order (by row on a y-sorted layer), hidden behind nearer opaque pixels, lit by the
    /// light where they are (`Blend::Multiply` is not lit), and quantized with the rest of
    /// the picture. They keep their flips and the effects that move or recolour them: tint,
    /// flash, emissive, swap, wobble, sway and the transform; an outline, a dissolve, a
    /// trail, paint and casting a shadow are for opaque sprites. Each costs a sort on the CPU
    /// and blending on the graphics card, so keep them few; dithered `opacity` is the cheap
    /// way. Past `GfxConfig::max_translucent` in a frame a sprite is drawn opaque and counted
    /// in `Renderer::dropped`. Not on the overlay, nor in a static batch.
    pub fn translucent(mut self, blend: Blend) -> Self {
        if let Some(marks) = self.marks.as_deref_mut() {
            let list = &mut marks.translucent;
            if let Some(last) = list.last_mut().filter(|m| m.index == self.index) {
                last.blend = blend;
            } else if list.len() < list.capacity() {
                list.push(Marked { index: self.index, blend });
            } else if self.full & 1 == 0 {
                *self.dropped += 1;
                self.full |= 1;
            }
        }
        self
    }

    /// Draws the sprite with a custom material (SPEC 10.3, `Renderer::material`): the
    /// material's WGSL function decides the colour, normal, glow, occluder and light of each
    /// of its pixels, from what the engine would draw there. The sprite keeps its shape, flips,
    /// opacity and every effect of SPEC 8.4; the material is given the colour they make.
    /// Sprites with one material are drawn in one draw call of the opaque pass, after the
    /// frame's other sprites, so at equal depth they win. A translucent sprite ignores its
    /// material. Past `GfxConfig::max_material_sprites` in a frame a sprite is drawn without
    /// its material and counted in `Renderer::dropped`. Supported on `Frame::sprite` and
    /// `StaticBatch::sprite`; ignored on the overlay.
    pub fn material(mut self, id: MaterialId) -> Self {
        if let Some(marks) = self.marks.as_deref_mut() {
            let list = &mut marks.materials;
            if let Some(last) = list.last_mut().filter(|m| m.index == self.index) {
                last.material = id;
            } else if list.len() < list.capacity() {
                list.push(MaterialMark { index: self.index, material: id });
            } else if self.full & 2 == 0 {
                *self.dropped += 1;
                self.full |= 2;
            }
        } else if let Some(list) = self.batch_materials.as_deref_mut() {
            if let Some(last) = list.last_mut().filter(|m| m.index == self.index) {
                last.material = id;
            } else {
                list.push(MaterialMark { index: self.index, material: id });
            }
        }
        self
    }

    /// Anchors an automatic depth-tested, sky-clipped Contact Shadow (`strength` in `0.0..=1.0`)
    /// at this sprite's bottom-center on `layer.saturating_sub(1)` with radii proportional to the
    /// sprite's rendered dimensions. Chaining `.layer()`, `.flip_x()`, `.scale()`,
    /// or `.crop()` after `.contact_shadow()` is supported. Ignored on overlay sprites, text, and
    /// `StaticBatch`. Shares the `MAX_CONTACT_SHADOWS` per-frame budget with `Frame::contact_shadow`.
    pub fn contact_shadow(mut self, strength: f32) -> Self {
        if let Some(marks) = self.marks.as_deref_mut() {
            marks.contact_shadows.mark_sprite(self.index, strength, self.dropped, &mut self.full);
        }
        self
    }

    /// This sprite is a **Treader**: a body `width` pixels wide that stands on the ground at its
    /// sprite's base row. Grass on its layer parts round it, and the tufts in front of it are
    /// squashed. Its feet are worked out when the frame is rendered, from the sprite as drawn,
    /// so later calls on the builder count and the row is the one its depth comes from. Leave
    /// it out while the character is off the ground.
    ///
    /// Each meadow takes the first `MAX_TREADERS` in reach of the view, in recording order, so
    /// draw the player first. Those left out, and marks past `MAX_TREAD_MARKS`, are counted in
    /// `Renderer::dropped`. A width below 0 or not a number is ignored, as is a
    /// sprite on the overlay, in text or in a batch.
    pub fn treads(mut self, width: f32) -> Self {
        if let Some(marks) = self.marks.as_deref_mut() {
            marks.treads.mark(self.index, width, self.dropped, &mut self.full);
        }
        self
    }

    fn entry(&mut self) -> Option<&mut FxEntry> {
        if self.lost {
            return None;
        }
        if self.inst.fx == 0 {
            if self.fx.len() >= self.fx_cap {
                *self.dropped += 1;
                self.lost = true;
                return None;
            }
            self.fx.push(FxEntry::IDENTITY);
            self.inst.fx = (self.fx.len() - 1) as u16;
        }
        self.fx.get_mut(self.inst.fx as usize)
    }

    pub fn tint(mut self, c: Color) -> Self {
        if let Some(e) = self.entry() {
            e.tint[0] = c.r;
            e.tint[1] = c.g;
            e.tint[2] = c.b;
        }
        self
    }
    /// Overrides texture filtering for this sprite draw (`Linear` or `Nearest`).
    pub fn filter(mut self, filter: TextureFilter) -> Self {
        if let Some(e) = self.entry() {
            e.tint[3] = match filter {
                TextureFilter::Linear => 1.0,
                TextureFilter::Nearest => -1.0,
            };
        }
        self
    }
    /// Draws this sprite with point-sampled nearest-neighbour filtering.
    pub fn nearest(self) -> Self {
        self.filter(TextureFilter::Nearest)
    }
    /// Draws this sprite with bilinear + mipmap filtering.
    pub fn linear(self) -> Self {
        self.filter(TextureFilter::Linear)
    }
    /// Blends the sprite towards a flat colour: hit flashes.
    pub fn flash(mut self, c: Color, amount: f32) -> Self {
        if amount > 0.0
            && let Some(e) = self.entry() {
                e.flash = [c.r, c.g, c.b, amount.clamp(0.0, 1.0)];
            }
        self
    }
    /// Glow strength: the sprite adds its own colour regardless of lighting.
    pub fn emissive(mut self, strength: f32) -> Self {
        if let Some(e) = self.entry() {
            e.params[0] = strength;
        }
        self
    }
    /// 0..1. Leaves a trail behind the sprite as it moves, which fades over `Settings::trail_ticks`.
    /// `amount` is how solid the trail starts out: 1 begins as a full copy of the sprite.
    /// Draw it only on some ticks for separate afterimages. Does nothing while trails are off.
    pub fn trail(mut self, amount: f32) -> Self {
        if amount > 0.0
            && let Some(e) = self.entry() {
                e.params[2] = amount.clamp(0.0, 1.0);
            }
        self
    }
    /// 0..1. Eats the sprite away with a burning edge.
    pub fn dissolve(mut self, amount: f32) -> Self {
        if amount > 0.0
            && let Some(e) = self.entry() {
                e.params[1] = amount.clamp(0.0, 1.0);
            }
        self
    }
    /// Where nearer pixels hide the sprite, draws its shape in a flat colour instead: a
    /// player behind a wall or a tree (SPEC 8.4). A second draw of the sprite with the depth
    /// test turned round; only sprites that ask for it are drawn twice. Unlit, so the colour
    /// shows as it is; the hiding pixels still block light. Not on the overlay or text.
    pub fn silhouette(mut self, c: Color) -> Self {
        if self.silhouettes.is_none() {
            return self;
        }
        if let Some(e) = self.entry() {
            e.silhouette[..3].copy_from_slice(&[c.r, c.g, c.b]);
            if let Some(list) = self.silhouettes.take() {
                if list.len() < list.capacity() {
                    list.push(self.index);
                } else {
                    *self.dropped += 1;
                }
            }
        }
        self
    }
    /// Wobbles the sprite: each row shifts sideways by whole pixels, `amplitude` at most, in
    /// a wave of `frequency` waves a row that travels at `speed` waves a second of game time
    /// (SPEC 8.4). For water, heat, drunkenness and ghosts. The quad widens to fit.
    pub fn wobble(mut self, amplitude: f32, frequency: f32, speed: f32) -> Self {
        if let Some(e) = self.entry() {
            (e.more[1], e.more[2], e.more[3]) = (amplitude, frequency, speed);
            self.inst.flags |= WOBBLE;
        }
        self
    }
    /// Turns and scales the sprite about its pivot by the matrix `[a b; c d]`, which takes a
    /// point of the sprite to the screen as (a x + b y, c x + d y); it multiplies any
    /// transform set before. Each screen pixel shows the one texel its centre maps back to,
    /// so no colour the sprite does not have appears (rule R1). The quad grows to fit.
    pub fn transform(mut self, a: f32, b: f32, c: f32, d: f32) -> Self {
        if let Some(e) = self.entry() {
            let [p, q, r, s] = e.transform;
            e.transform = [a * p + b * r, a * q + b * s, c * p + d * r, c * q + d * s];
            self.inst.flags |= TRANSFORM;
        }
        self
    }
    /// Turns the sprite by `radians` about its pivot, clockwise on screen (y points down).
    pub fn rotate(self, radians: f32) -> Self {
        let (s, c) = radians.sin_cos();
        self.transform(c, -s, s, c)
    }
    /// Scales the sprite about its pivot, by `x` across and `y` down.
    pub fn scale(self, x: f32, y: f32) -> Self {
        self.transform(x, 0.0, 0.0, y)
    }
    /// Turns the sprite by quarter turns, clockwise: exact, every pixel kept.
    pub fn rot90(self, turns: i32) -> Self {
        let (s, c) = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][turns.rem_euclid(4) as usize];
        self.transform(c, -s, s, c)
    }
    /// Overrides `Settings::clean_rotation` for this sprite: `true` enables Clean Rotation
    /// (`CleanEdge` exact-texel slope reconstruction) on non-axis-aligned transforms, `false`
    /// disables it. Leaving this unset inherits `Settings::clean_rotation`.
    pub fn clean_rotation(mut self, enabled: bool) -> Self {
        if let Some(e) = self.entry() {
            e.crop[3] = if enabled { 1.0 } else { -1.0 };
        }
        self
    }
    /// Draws the sprite through a palette swap set (`Renderer::add_swap_set`): each of its
    /// pixels whose colour is one of the set's "from" colours shows that pair's "to" colour.
    /// For enemy variants and team colours from one picture.
    pub fn swap(mut self, set: SwapSet) -> Self {
        if let Some(e) = self.entry() {
            e.more[0] = set.0 as f32 + 1.0;
        }
        self
    }
    /// A 1 px outline in `c` round the sprite's opaque pixels, outside them: the quad grows
    /// by a pixel on every side. Follows flips and sway.
    pub fn outline(mut self, c: Color) -> Self {
        if let Some(e) = self.entry() {
            e.outline = [c.r, c.g, c.b, 2.0];
            self.inst.flags |= OUTLINE;
        }
        self
    }
    /// A 1 px outline in `c` on the sprite's own edge pixels, inside it: its size is unchanged.
    pub fn outline_inner(mut self, c: Color) -> Self {
        if let Some(e) = self.entry() {
            e.outline = [c.r, c.g, c.b, 1.0];
            self.inst.flags |= OUTLINE;
        }
        self
    }
    /// Shows only the sprite's top-left `w` by `h` pixels, as if it were that small; 0 keeps
    /// the whole width or height. Flips mirror the part that is shown. For bars that fill
    /// and for the last, partly shown repeat of a panel's edge (`Frame::panel`).
    pub fn crop(mut self, w: u32, h: u32) -> Self {
        if (w > 0 || h > 0)
            && let Some(e) = self.entry() {
                e.crop[0] = w as f32;
                e.crop[1] = h as f32;
            }
        self
    }
    /// Per-sprite specular gloss in `0.0..=1.0`, combined with any `gloss` layer / `_g.png`
    /// via `max(sprite_gloss, aux_gloss)` and written into `normal.a` (SPEC 9.1, 9.4).
    pub fn gloss(mut self, gloss: f32) -> Self {
        let g = gloss.clamp(0.0, 1.0);
        if g > 0.0
            && let Some(e) = self.entry()
        {
            e.crop[2] = g;
        }
        self
    }
    /// Sways in the wind (SPEC 8.4): each row shifts sideways by whole pixels, the top row by
    /// `amount × wind_at(base)` (the wind of `Settings::wind`, with its gusts, at the middle
    /// of the sprite's bottom row) and less the nearer a row is to the base, which stays
    /// still. For grass, reeds, banners and small trees. With no wind it is drawn as it is.
    /// A negative amount leans against the wind. `sway_with` adds a stir of the sprite's own
    /// and a stiff trunk.
    pub fn sway(self, amount: f32) -> Self {
        self.sway_with(Sway::new(amount))
    }
    /// Sways as `sway` does, with the stir and the stiffness of `Sway` (SPEC 8.4). They are held to
    /// their range, and one that is not finite takes the value `Sway::new` gives.
    pub fn sway_with(mut self, sway: Sway) -> Self {
        let sway = sway.sanitized();
        if sway.amount != 0.0
            && let Some(e) = self.entry() {
                e.params[3] = sway.amount;
                e.silhouette[3] = sway.packed();
                self.inst.flags |= SWAY;
            }
        self
    }
}

/// Settings for every glyph of a piece of text (`Frame::text_in`): each method does what the
/// same method of `SpriteBuilder` does, to all of them. They share one effect entry.
pub struct TextBuilder<'a> {
    glyphs: &'a mut [SpriteInstance],
    fx: &'a mut Vec<FxEntry>,
    dropped: &'a mut u32,
}

impl<'a> TextBuilder<'a> {
    /// Applies `f` to the first glyph as a sprite, then gives the others what it set.
    fn each(self, f: impl FnOnce(SpriteBuilder<'_>) -> SpriteBuilder<'_>) -> Self {
        if let Some((first, rest)) = self.glyphs.split_first_mut() {
            f(SpriteBuilder::detached(first, &mut *self.fx, &mut *self.dropped));
            for g in rest {
                (g.fx, g.layer, g.order, g.flags, g.opacity) = (first.fx, first.layer, first.order, first.flags, first.opacity);
            }
        }
        self
    }

    /// How many glyphs were drawn: characters that draw nothing, such as space, are not counted.
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    pub fn layer(self, layer: u8) -> Self {
        self.each(|s| s.layer(layer))
    }
    pub fn order(self, order: u8) -> Self {
        self.each(|s| s.order(order))
    }
    pub fn unlit(self) -> Self {
        self.each(|s| s.unlit())
    }
    pub fn casts_shadow(self) -> Self {
        self.each(|s| s.casts_shadow())
    }
    pub fn opacity(self, a: f32) -> Self {
        self.each(|s| s.opacity(a))
    }
    pub fn tint(self, c: Color) -> Self {
        self.each(|s| s.tint(c))
    }
    pub fn flash(self, c: Color, amount: f32) -> Self {
        self.each(|s| s.flash(c, amount))
    }
    pub fn emissive(self, strength: f32) -> Self {
        self.each(|s| s.emissive(strength))
    }
    pub fn gloss(self, gloss: f32) -> Self {
        self.each(|s| s.gloss(gloss))
    }
    pub fn trail(self, amount: f32) -> Self {
        self.each(|s| s.trail(amount))
    }
    pub fn dissolve(self, amount: f32) -> Self {
        self.each(|s| s.dissolve(amount))
    }
    pub fn sway(self, amount: f32) -> Self {
        self.each(|s| s.sway(amount))
    }
    pub fn outline(self, c: Color) -> Self {
        self.each(|s| s.outline(c))
    }
    pub fn swap(self, set: SwapSet) -> Self {
        self.each(|s| s.swap(set))
    }
    pub fn wobble(self, amplitude: f32, frequency: f32, speed: f32) -> Self {
        self.each(|s| s.wobble(amplitude, frequency, speed))
    }
    pub fn outline_inner(self, c: Color) -> Self {
        self.each(|s| s.outline_inner(c))
    }
    pub fn filter(self, filter: TextureFilter) -> Self {
        self.each(|s| s.filter(filter))
    }
    pub fn nearest(self) -> Self {
        self.each(|s| s.nearest())
    }
    pub fn linear(self) -> Self {
        self.each(|s| s.linear())
    }
}
