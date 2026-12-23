//! Pure-CPU frame planning, pass-fusion routing, uniform packing, and world staging.
//!
//! This module contains zero `wgpu` types or GPU handles so every camera calculation,
//! pass-activation rule, target-chaining decision, uniform layout, and world-to-`FrameData`
//! staging step can be tested directly on the CPU (even under `VOIDLITH_NO_GPU=1`) and
//! stays allocation-free in steady state (Rule R4).

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use voidlith_sim::bubbles::Bubbles;
use voidlith_sim::color::Color;
use voidlith_sim::sim_state::WorldSlot;
use voidlith_sim::transition::{TransitionLook, Wipe};

use crate::atlas::{Sprite, TextureFilter};
use crate::feedback::Feedback;
use crate::frame::FrameData;
use crate::inspect_pass::BufferView;
use crate::{Scaling, Settings};

/// How a frame maps the window onto the world, for converting between window and world positions.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct ViewMap {
    pub dst_origin: Vec2,
    pub dst_size: Vec2,
    pub world_top_left: Vec2,
    pub world_size: Vec2,
    pub virt: Vec2,
}

impl ViewMap {
    /// Where the world point `at` is drawn in the window.
    pub fn to_window(self, at: Vec2) -> Vec2 {
        let span = if self.world_size.x > 0.0 && self.world_size.y > 0.0 { self.world_size } else { self.virt };
        self.dst_origin + (at - self.world_top_left) / span * self.dst_size
    }

    /// Converts a window position in physical pixels to a world position.
    pub fn to_world(self, px: Vec2) -> Vec2 {
        if self.dst_size.x <= 0.0 || self.dst_size.y <= 0.0 {
            return Vec2::ZERO;
        }
        let span = if self.world_size.x > 0.0 && self.world_size.y > 0.0 { self.world_size } else { self.virt };
        self.world_top_left + (px - self.dst_origin) / self.dst_size * span
    }

    /// Converts a window position in physical pixels to virtual screen pixels (`0..virt`).
    pub fn to_screen(self, px: Vec2) -> Vec2 {
        if self.dst_size.x <= 0.0 || self.dst_size.y <= 0.0 {
            return Vec2::ZERO;
        }
        (px - self.dst_origin) / self.dst_size * self.virt
    }

    /// Output upscale ratio (`dst / virtual`), or `1.0` when unset.
    pub fn scale(self) -> f32 {
        if self.virt.x > 0.0 && self.dst_size.x > 0.0 {
            self.dst_size.x / self.virt.x
        } else {
            1.0
        }
    }
}

/// Camera and display geometry computed purely on CPU for one frame.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct ViewGeometry {
    pub zoom: f32,
    pub origin: Vec2,
    pub cam_frac: Vec2,
    pub view: ViewMap,
}

/// Maximum repeated image pieces recorded for a single Tiled image layer in one frame.
pub const MAX_MAP_IMAGE_PIECES: u32 = 4096;

/// Plain CPU staging inputs for [`stage_world`].
#[derive(Copy, Clone, Debug)]
pub struct StageWorldInput<'a> {
    pub internal: (u32, u32),
    pub origin: Vec2,
    pub tile_ms: u64,
    pub pixel_snap: bool,
    pub layers: &'a [[f32; 4]],
    pub any_soft_alpha: bool,
    pub palette_regions_enabled: bool,
}

/// Counts of entities staged into [`FrameData`] by [`stage_world`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct StageWorldReport {
    pub flying_staged: usize,
    pub map_images_staged: usize,
    pub map_objects_staged: usize,
    pub map_lights_staged: usize,
    pub bubble_regions_staged: usize,
    pub soft_alpha_promoted: usize,
}

/// Stages pure-CPU world visuals into `data` with zero GPU dependencies:
/// flying terrain pixels, Tiled map image layers, map tile objects, map lights,
/// Time Bubble palette regions, and smooth-HD soft-alpha translucent promotions.
pub fn stage_world(
    data: &mut FrameData,
    world: &WorldSlot,
    bubbles: &Bubbles,
    input: StageWorldInput<'_>,
    sprite_extent: impl Fn(Sprite) -> Option<((u32, u32), (i32, i32))>,
    has_soft_alpha: impl Fn(Sprite) -> bool,
) -> StageWorldReport {
    let mut report = StageWorldReport::default();

    #[cfg(not(feature = "sim-world"))]
    let _ = (world, &sprite_extent);

    #[cfg(feature = "sim-world")]
    {
        // 1. Flying terrain pixels (SPEC 13.3).
        if let Some(t) = &world.terrain {
            for p in t.flying() {
                let glow = t.material_def(p.material).glow;
                let s = data.push_sprite(Sprite::WHITE, t.origin + p.pos.floor()).tint(Color::rgb8(p.rgba[0], p.rgba[1], p.rgba[2])).layer(t.layer);
                if glow > 0.0 {
                    s.emissive(glow);
                }
                report.flying_staged += 1;
            }
        }

        // 2. Tiled map image layers (SPEC 8.8), before tile objects.
        if world.tilemaps.iter().any(|m| !m.images().is_empty()) {
            let view = Vec2::new(input.internal.0 as f32, input.internal.1 as f32) / data.camera_zoom.max(1e-3);
            for map in &world.tilemaps {
                for img in map.images() {
                    let opacity = img.opacity;
                    if !img.visible || opacity <= 0.0 || img.size.x < 1.0 || img.size.y < 1.0 {
                        continue;
                    }
                    let scroll = if input.pixel_snap { (input.origin * img.parallax + 0.5).floor() } else { input.origin * img.parallax };
                    let shift = input.origin - scroll;
                    let pieces = |at: f32, size: f32, lo: f32, hi: f32, repeat: bool| -> std::ops::Range<i32> {
                        let (lo, hi) = (lo - 1.0, hi + 1.0);
                        if !repeat {
                            return if at + size > lo && at < hi { 0..1 } else { 0..0 };
                        }
                        let first = ((lo - at) / size).floor() as i32;
                        first..((hi - at) / size).ceil() as i32
                    };
                    let xs = pieces(img.pos.x, img.size.x, scroll.x, scroll.x + view.x, img.repeat.0);
                    let ys = pieces(img.pos.y, img.size.y, scroll.y, scroll.y + view.y, img.repeat.1);
                    let mut left = MAX_MAP_IMAGE_PIECES;
                    'rows: for ky in ys {
                        for kx in xs.clone() {
                            if left == 0 {
                                break 'rows;
                            }
                            left -= 1;
                            report.map_images_staged += 1;
                            let at = img.pos + Vec2::new(kx as f32 * img.size.x, ky as f32 * img.size.y) + shift;
                            data.push_sprite(img.sprite, at).layer(img.layer).opacity(opacity);
                        }
                    }
                }
            }
        }

        // 3. Tiled map tile objects (SPEC 8.8).
        if world.tilemaps.iter().any(|m| !m.object_draws().is_empty()) {
            let view = Vec2::new(input.internal.0 as f32, input.internal.1 as f32);
            for map in &world.tilemaps {
                for d in map.object_draws() {
                    let o = &map.objects[d.index as usize];
                    let Some(tile) = o.tile.filter(|_| o.drawn && o.opacity > 0.0) else { continue };
                    let sprite = map.frame_at(tile.0 as u32, input.tile_ms).map_or(tile, |w| Sprite((w & 0xffff) as u16));
                    let Some(((w, h), (px, py))) = sprite_extent(sprite) else { continue };
                    let lay = input.layers[o.layer as usize];
                    let lo = (input.origin * Vec2::new(lay[0], lay[1]) + 0.5).floor() - 1.0;
                    let (a, b) = o.tile_bounds(w, h);
                    if b.x < lo.x || b.y < lo.y || a.x > lo.x + view.x + 2.0 || a.y > lo.y + view.y + 2.0 {
                        continue;
                    }
                    let pivot = Vec2::new(if o.flip_x { w as i32 - px } else { px } as f32, if o.flip_y { h as i32 - py } else { py } as f32);
                    let scale = if o.size.x > 0.0 && o.size.y > 0.0 { o.size / Vec2::new(w as f32, h as f32) } else { Vec2::ONE };
                    let turned = o.rotation.rem_euclid(360.0) != 0.0;
                    let at = if turned || scale != Vec2::ONE { o.tile_point(pivot, w, h) } else { o.pos + pivot };
                    let s = data.push_sprite(sprite, at).layer(o.layer).flip_x(o.flip_x).flip_y(o.flip_y).opacity(o.opacity * o.tint[3]);
                    let s = if turned || scale != Vec2::ONE {
                        let (x, y) = (o.turn(Vec2::new(scale.x, 0.0)), o.turn(Vec2::new(0.0, scale.y)));
                        s.transform(x.x, y.x, x.y, y.y)
                    } else {
                        s
                    };
                    if d.shadow {
                        s.casts_shadow();
                    }
                    report.map_objects_staged += 1;
                }
            }
        }

        // 4. Tiled map lights (SPEC 8.8).
        let (lo, hi) = (input.origin, input.origin + Vec2::new(input.internal.0 as f32, input.internal.1 as f32));
        for map in &world.tilemaps {
            for &i in map.light_objects() {
                let o = &map.objects[i as usize];
                let Some(l) = o.light().filter(|_| o.drawn) else { continue };
                if l.pos.cmpge(lo - l.radius).all() && l.pos.cmple(hi + l.radius).all() {
                    data.push_light(l);
                    report.map_lights_staged += 1;
                }
            }
        }
    }

    // 5. Time Bubble visuals -> analytic palette regions (up to MAX_PALETTE_REGIONS).
    if input.palette_regions_enabled {
        for b in bubbles.iter() {
            let Some(raw) = crate::palette_regions::PaletteRegionRaw::from_bubble(b) else {
                continue;
            };
            if data.palette_regions.len() >= data.palette_regions.capacity() {
                data.dropped += 1;
                continue;
            }
            data.palette_regions.push(raw);
            report.bubble_regions_staged += 1;
        }
    }

    // 6. Smooth HD soft-alpha promotion into premultiplied translucent pass.
    if !input.pixel_snap && input.any_soft_alpha {
        let explicit_t = data.marks.translucent.len();
        let mut t_cur = 0usize;
        let mut m_cur = 0usize;
        let mut s_cur = 0usize;
        let mut i = 0u32;
        while (i as usize) < data.sprites.len() && data.marks.translucent.len() < data.marks.translucent.capacity() {
            let inst = data.sprites[i as usize];
            if inst.opacity > 0
                && (inst.flags & (crate::frame::OUTLINE | crate::frame::SHADOW)) == 0
                && has_soft_alpha(Sprite(inst.sprite))
                && data.fx[inst.fx as usize].params[2] <= 0.0
            {
                while t_cur < explicit_t && data.marks.translucent[t_cur].index < i {
                    t_cur += 1;
                }
                while m_cur < data.marks.materials.len() && data.marks.materials[m_cur].index < i {
                    m_cur += 1;
                }
                while s_cur < data.silhouettes.len() && data.silhouettes[s_cur] < i {
                    s_cur += 1;
                }
                let already_t = t_cur < explicit_t && data.marks.translucent[t_cur].index == i;
                let already_m = m_cur < data.marks.materials.len() && data.marks.materials[m_cur].index == i;
                let already_s = s_cur < data.silhouettes.len() && data.silhouettes[s_cur] == i;
                if !already_t && !already_m && !already_s {
                    data.marks.translucent.push(crate::translucent::Marked { index: i, blend: crate::translucent::Blend::Alpha });
                    report.soft_alpha_promoted += 1;
                }
            }
            i += 1;
        }
    }

    report
}

/// Computes world-space origin, fractional camera remainder, zoom, and window letterbox [`ViewMap`].
#[allow(clippy::too_many_arguments)]
pub fn compute_view(
    virtual_size: (u32, u32),
    guard: u32,
    out_size: (u32, u32),
    camera: Vec2,
    camera_zoom: f32,
    shake: Vec2,
    pixel_snap: bool,
    scaling: Scaling,
) -> ViewGeometry {
    let virt = Vec2::new(virtual_size.0 as f32, virtual_size.1 as f32);
    let guard_f = guard as f32;
    let zoom = camera_zoom.max(1e-3);
    let world_view = virt / zoom;
    let top_left = camera - world_view * 0.5 + shake / zoom;
    let (cam_frac, origin) = if pixel_snap {
        let cam_i = top_left.floor();
        (top_left - cam_i, cam_i - Vec2::splat(guard_f / zoom))
    } else {
        (Vec2::ZERO, top_left - Vec2::splat(guard_f / zoom))
    };
    let out_px = Vec2::new(out_size.0 as f32, out_size.1 as f32);
    let fit = (out_px.x / virt.x).min(out_px.y / virt.y);
    let dst_size = match scaling {
        Scaling::Integer => virt * fit.floor().max(1.0),
        Scaling::Fit => virt * fit,
        Scaling::Stretch => out_px,
    };
    let dst_origin = if pixel_snap { ((out_px - dst_size) * 0.5).floor() } else { (out_px - dst_size) * 0.5 };
    let view = ViewMap { dst_origin, dst_size, world_top_left: top_left, world_size: world_view, virt };
    ViewGeometry { zoom, origin, cam_frac, view }
}

/// Global uniform buffer (`@group(0) @binding(0)`) shared by every scene and UI pass.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct Globals {
    pub origin: [f32; 2],
    pub internal: [f32; 2],
    pub virt: [f32; 2],
    pub cam_frac: [f32; 2],
    pub guard: f32,
    pub time: f32,
    pub tick: f32,
    pub alpha: f32,
    pub ambient: [f32; 4],
    pub sky_top: [f32; 4],
    pub sky_bottom: [f32; 4],
    pub params: [f32; 4],
    pub params2: [f32; 4],
    /// x bloom threshold, y bloom strength, z ramp-aware lighting, w the ms animated tiles
    /// show their frames by (`set_tile_clock`), its bits a `u32`.
    pub params3: [f32; 4],
    /// x, y the wind, z gust, w gust length.
    pub wind: [f32; 4],
    /// x gust speed, y dither pattern (0 Bayer4, 1 Bayer2, 2 Bayer8, 3 BlueNoise, 4 Custom),
    /// z dither anchor (0 World, 1 Screen), w 1 for Clean Rotation.
    pub wind2: [f32; 4],
    /// Wet ground (SPEC 15.5): x wetness (0, off), y how deep it soaks in pixels, z how much
    /// it darkens at full wetness, w 1 when it mirrors (wet, and the rain's `detail` at least
    /// 0.5).
    pub wet: [f32; 4],
    /// A transition (SPEC 9.10): x brightness, y mosaic block, z wipe kind, w wipe progress.
    pub trans: [f32; 4],
    /// x, y the circle wipe's centre in internal pixels, z its radius when open.
    pub trans2: [f32; 4],
    /// The wipe's colour, linear.
    pub trans3: [f32; 4],
    /// The ambient light at the bottom of the view; w 1 for a gradient, 0 for flat.
    pub ambient2: [f32; 4],
    /// Specular and rim lighting (SPEC 9.4): x strength, y shininess (2..128), z rim strength, w wet gloss.
    pub spec: [f32; 4],
    /// SDF Cavity AO: x strength (0..1, 0 off), y radius in pixels (1..32), zw directional pixel bias.
    pub ao: [f32; 4],
    /// Foresight's film (SPEC 6), as `film.wgsl` reads it: x 0 for none, 1 for the held
    /// present alone, 2 for a film by its marks; y 1 + the present's palette slot, 0 for
    /// the cold tint.
    pub film: [f32; 4],
    /// View/filtering parameters: x camera zoom, y pixel_snap (1.0/0.0), z default_filter_nearest (1.0/0.0), w atlas_page_size.
    pub view: [f32; 4],
}

/// Uniform parameters for Pass 14 (`upscale`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct UpscaleParams {
    pub dst_origin: [f32; 2],
    pub dst_size: [f32; 2],
    pub src_origin: [f32; 2],
    pub src_size: [f32; 2],
    /// x: crt_scanlines, y: crt_mask, z: crt_curvature, w: chromatic_aberration (0..=1).
    pub filters0: [f32; 4],
    /// x: vignette (0..=1), y: affect_ui (1.0 or 0.0), z: hdr_src (1.0 when sampling HDR lit directly), w: pixel_snap (1.0 or 0.0).
    pub filters1: [f32; 4],
}

/// How Pass 11a (bloom) writes its vertical blur pass.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum BloomMode {
    /// Bloom is disabled (`settings.bloom <= 0.0`).
    #[default]
    Off,
    /// Pass 10 (`distort`) is bypassed: vertical bloom blends additively onto `t.lit[0]`.
    AddToLit,
    /// Pass 10 (`distort`) runs: vertical bloom writes `bloom.b` for distorted sampling.
    ToBloomB,
}

/// Where the Virtual Frame's final image lives after Pass 12 (or its bypass).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FinalSrc {
    /// `t.final_` already holds this frame's sRGB output.
    #[default]
    Final = 0,
    /// Pass 12 was bypassed; the active linear HDR scene lives in `t.lit[0]`.
    Lit0 = 1,
    /// Pass 12 was bypassed; the active linear HDR scene lives in `t.lit[1]`.
    Lit1 = 2,
}

impl FinalSrc {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Foresight film mode without GPU/world borrows.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum FilmMode {
    #[default]
    Off,
    Held {
        present_palette: Option<u8>,
        playing: bool,
    },
}

impl FilmMode {
    pub const fn is_active(self) -> bool {
        !matches!(self, FilmMode::Off)
    }

    pub fn uniform(self) -> [f32; 4] {
        match self {
            FilmMode::Off => [0.0; 4],
            FilmMode::Held { present_palette, playing } => [
                if playing { 2.0 } else { 1.0 },
                present_palette.map_or(0.0, |id| 1.0 + id as f32),
                0.0,
                0.0,
            ],
        }
    }
}

/// Compiled Cargo features that gate optional GPU passes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CompiledFeatures {
    pub gfx_feedback: bool,
    pub gfx_custom_shaders: bool,
    pub gfx_inspect: bool,
    pub gfx_volumetrics: bool,
    pub gfx_water: bool,
    pub gfx_fog: bool,
    pub gfx_fluid: bool,
    pub gfx_trails: bool,
    pub gfx_palette_regions: bool,
}

impl CompiledFeatures {
    pub const CURRENT: Self = Self {
        gfx_feedback: cfg!(feature = "gfx-feedback"),
        gfx_custom_shaders: cfg!(feature = "gfx-custom-shaders"),
        gfx_inspect: cfg!(feature = "gfx-inspect"),
        gfx_volumetrics: cfg!(feature = "gfx-volumetrics"),
        gfx_water: cfg!(feature = "gfx-water"),
        gfx_fog: cfg!(feature = "gfx-fog"),
        gfx_fluid: cfg!(feature = "gfx-fluid"),
        gfx_trails: cfg!(feature = "gfx-trails"),
        gfx_palette_regions: cfg!(feature = "gfx-palette-regions"),
    };

    pub const ALL: Self = Self {
        gfx_feedback: true,
        gfx_custom_shaders: true,
        gfx_inspect: true,
        gfx_volumetrics: true,
        gfx_water: true,
        gfx_fog: true,
        gfx_fluid: true,
        gfx_trails: true,
        gfx_palette_regions: true,
    };
}

/// Pure-CPU summary of the active custom passes requested on this frame.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomPassSummary {
    pub live_mask: u32,
    pub reads_sdf: bool,
    pub reads_history: bool,
    pub uses_lit: bool,
    pub reads_final: bool,
    pub any_after_opaque: bool,
    pub any_after_lighting: bool,
    pub any_before_quantize: bool,
    pub any_after_quantize: bool,
    pub any_screen: bool,
}

/// Explicit pure-CPU inputs to [`FramePlan::build`].
pub struct FramePlanInput<'a> {
    pub settings: &'a Settings,
    pub virtual_size: (u32, u32),
    pub guard: u32,
    pub internal: (u32, u32),
    pub out_size: (u32, u32),
    pub camera: Vec2,
    pub camera_zoom: f32,
    pub shake: Vec2,
    pub tick: u64,
    pub world_tick: u64,
    pub tile_ms: u64,
    pub alpha: f32,
    pub tick_rate: f32,
    pub effective_sky: [Color; 3],
    pub wet: [f32; 4],
    pub impact: f32,
    pub any_palette: bool,
    pub film: FilmMode,
    pub atlas_page_size: u32,
    pub transition: TransitionLook,
    pub has_distort_rings: bool,
    pub has_distort_sprites: bool,
    pub has_palette_regions: bool,
    pub has_palette_masks: bool,
    pub has_vol_lights: bool,
    pub has_water: bool,
    pub raster_active: bool,
    pub frame_feedback: Option<Feedback>,
    pub has_silhouettes: bool,
    pub batches_has_silhouettes: bool,
    pub has_overlay: bool,
    pub overlay_clear: bool,
    pub sim_steps: u32,
    pub particles_any_live: bool,
    pub custom: CustomPassSummary,
    pub features: CompiledFeatures,
}

/// Pure-CPU frame plan describing geometry, packed uniforms, pass activations, and target routing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FramePlan {
    pub geometry: ViewGeometry,
    pub globals: Globals,
    pub ui_globals: Globals,
    pub upscale: UpscaleParams,
    pub custom_passes: u32,
    pub has_regions: bool,
    pub mask_active: bool,
    pub distorts: bool,
    pub wet_mirror: bool,
    pub run_distort: bool,
    pub bloom_mode: BloomMode,
    pub palette_active: bool,
    pub inspect_active: bool,
    pub run_quantize: bool,
    pub hdr_src: bool,
    pub particles_simulate: bool,
    pub volumetrics_run: bool,
    pub run_fluid: bool,
    pub run_water: bool,
    pub run_fog: bool,
    pub run_trails: bool,
    pub run_raster: bool,
    pub sdf_read: bool,
    pub feedback: Feedback,
    pub feedback_active: bool,
    pub frame_history_needed: bool,
    pub need_silhouette: bool,
    pub copy_lit0_to_lit1_for_custom: bool,
    pub expected_lit_idx: usize,
    pub final_src: FinalSrc,
    pub run_overlay: bool,
}

impl FramePlan {
    /// Index into the renderer's `[t.final_, t.lit[0], t.lit[1]]` upscale bind-group table.
    #[inline]
    pub const fn upscale_idx(&self) -> usize {
        self.final_src.as_u8() as usize
    }

    /// Builds a complete, immutable pure-CPU [`FramePlan`] from explicit inputs.
    pub fn build(input: &FramePlanInput<'_>) -> FramePlan {
        let s = input.settings;
        let f = input.features;
        let geometry = compute_view(
            input.virtual_size,
            input.guard,
            input.out_size,
            input.camera,
            input.camera_zoom,
            input.shake,
            s.pixel_snap,
            s.scaling,
        );
        let virt = geometry.view.virt;
        let guard_f = input.guard as f32;
        let origin = geometry.origin;
        let cam_frac = geometry.cam_frac;
        let zoom = geometry.zoom;

        let has_regions = f.gfx_palette_regions && input.has_palette_regions;
        let mask_active = f.gfx_palette_regions && input.has_palette_masks;
        let film_state = input.film.uniform();

        let c4 = |c: Color| [c.r, c.g, c.b, 1.0];
        let [ambient, sky_top, sky_bottom] = input.effective_sky;
        let mut globals = Globals {
            origin: origin.into(),
            internal: [input.internal.0 as f32, input.internal.1 as f32],
            virt: virt.into(),
            cam_frac: cam_frac.into(),
            guard: guard_f,
            time: (input.tick as f32 + input.alpha) / input.tick_rate,
            tick: voidlith_sim::wind::gust_tick(input.world_tick),
            alpha: input.alpha,
            ambient: c4(ambient),
            sky_top: c4(sky_top),
            sky_bottom: c4(sky_bottom),
            params: [if s.lighting { 1.0 } else { 0.0 }, s.emissive_scale, s.light_bands, s.penetration],
            params2: [if input.any_palette || has_regions || mask_active || film_state[1] > 0.0 { 1.0 } else { 0.0 }, s.dither, s.dither_bias, input.impact],
            params3: [s.bloom_threshold, s.bloom, if input.any_palette { s.ramp_lighting.clamp(0.0, 1.0) } else { 0.0 }, f32::from_bits(input.tile_ms as u32)],
            wind: [s.wind.x, s.wind.y, s.gust, s.gust_length],
            wind2: [s.gust_speed, s.dither_pattern.shader_id(), s.dither_anchor.shader_id(), if s.clean_rotation { 1.0 } else { 0.0 }],
            wet: input.wet,
            trans: [1.0, 1.0, 0.0, 0.0],
            trans2: [0.0; 4],
            trans3: [0.0; 4],
            ambient2: s.ambient_bottom.map_or([0.0; 4], |c| [c.r, c.g, c.b, 1.0]),
            spec: [s.specular_strength.max(0.0), s.specular_shininess.clamp(2.0, 128.0), s.rim_strength.max(0.0), s.wet_gloss.clamp(0.0, 1.0)],
            ao: [
                if s.ao_strength.is_finite() { s.ao_strength.clamp(0.0, 1.0) } else { 0.0 },
                if s.ao_radius.is_finite() { s.ao_radius.clamp(1.0, 32.0) } else { 8.0 },
                if s.ao_bias.x.is_finite() { s.ao_bias.x } else { 0.0 },
                if s.ao_bias.y.is_finite() { s.ao_bias.y } else { 0.0 },
            ],
            film: film_state,
            view: [
                zoom,
                if s.pixel_snap { 1.0 } else { 0.0 },
                if s.default_filter == TextureFilter::Nearest { 1.0 } else { 0.0 },
                input.atlas_page_size as f32,
            ],
        };
        let look = input.transition;
        if !look.is_none() {
            let kind = match look.wipe {
                None => 0.0,
                Some(Wipe::Dither) => 1.0,
                Some(Wipe::Circle(at)) => {
                    let c = at - origin;
                    let (lo, hi) = (Vec2::splat(guard_f), Vec2::splat(guard_f) + virt);
                    let far = (c - lo).abs().max((c - hi).abs()).length();
                    globals.trans2 = [c.x, c.y, far.max(1.0), 0.0];
                    2.0
                }
                Some(Wipe::Mask) => 3.0,
            };
            globals.trans = [1.0 - look.fade.clamp(0.0, 1.0), look.mosaic.max(1.0).round(), kind, look.wipe_progress.clamp(0.0, 1.0)];
            globals.trans3 = c4(look.color);
        }
        let mut ui_globals = globals;
        ui_globals.origin = [0.0, 0.0];
        ui_globals.internal = virt.into();
        ui_globals.guard = 0.0;
        ui_globals.view[0] = 1.0;

        let distorts = input.has_distort_rings || input.has_distort_sprites;
        let wet_mirror = input.wet[3] > 0.5;
        let run_distort = distorts || wet_mirror;
        let bloom_mode = if s.bloom > 0.0 {
            if run_distort { BloomMode::ToBloomB } else { BloomMode::AddToLit }
        } else {
            BloomMode::Off
        };

        let palette_active = input.any_palette || has_regions || mask_active;
        let inspect_active = f.gfx_inspect && s.buffer_view != BufferView::Off;
        let run_quantize = !inspect_active
            && (palette_active
                || input.film.is_active()
                || !look.is_none()
                || input.custom.any_after_quantize
                || input.custom.reads_final);
        let hdr_src = !inspect_active && !run_quantize;

        let particles_simulate = input.sim_steps > 0 && input.particles_any_live;
        let volumetrics_run = f.gfx_volumetrics && s.volumetrics.enabled && s.volumetrics.density > 0.0 && input.has_vol_lights;
        let run_fluid = f.gfx_fluid && s.fluid.is_some();
        let run_water = f.gfx_water && input.has_water;
        let run_fog = f.gfx_fog && s.fog.enabled;
        let run_trails = f.gfx_trails && s.trail_ticks > 0.0;
        let run_raster = input.raster_active;

        let ao_active = s.ao_strength.is_finite() && s.ao_strength > 0.0;
        let sdf_read = s.lighting
            || ao_active
            || run_fog
            || (f.gfx_inspect && s.buffer_view == BufferView::Sdf)
            || particles_simulate
            || run_fluid
            || volumetrics_run
            || run_water
            || input.custom.reads_sdf;

        let feedback = input.frame_feedback.unwrap_or(s.feedback).sanitized();
        let feedback_active = f.gfx_feedback && feedback.decay > 0.0;
        let frame_history_needed = (f.gfx_feedback || f.gfx_custom_shaders)
            && (feedback_active || input.custom.reads_history || (f.gfx_inspect && s.buffer_view == BufferView::FrameHistory));

        let need_silhouette = input.has_silhouettes || input.batches_has_silhouettes;

        // Target routing chain for `t.lit[0..2]` across distort, raster, feedback, and custom passes.
        let mut lit_idx: usize = 0;
        if run_distort {
            lit_idx = 1;
        }
        if run_raster {
            lit_idx = 1 - lit_idx;
        }
        if feedback_active {
            lit_idx = 1 - lit_idx;
        }
        let copy_lit0_to_lit1_for_custom = f.gfx_custom_shaders && lit_idx == 0 && input.custom.uses_lit;
        if copy_lit0_to_lit1_for_custom {
            lit_idx = 1;
        }
        let expected_lit_idx = lit_idx;

        let final_src = if inspect_active || run_quantize {
            FinalSrc::Final
        } else if expected_lit_idx == 0 {
            FinalSrc::Lit0
        } else {
            FinalSrc::Lit1
        };

        let clamp01 = |v: f32| if v > 0.0 { v.min(1.0) } else { 0.0 };
        let sf = s.screen_filters;
        let upscale = UpscaleParams {
            dst_origin: geometry.view.dst_origin.into(),
            dst_size: geometry.view.dst_size.into(),
            src_origin: (Vec2::splat(guard_f) + cam_frac).into(),
            src_size: virt.into(),
            filters0: [clamp01(sf.crt_scanlines), clamp01(sf.crt_mask), clamp01(sf.crt_curvature), clamp01(sf.chromatic_aberration)],
            filters1: [
                clamp01(sf.vignette),
                if sf.affect_ui { 1.0 } else { 0.0 },
                if hdr_src { 1.0 } else { 0.0 },
                if s.pixel_snap { 1.0 } else { 0.0 },
            ],
        };

        let run_overlay = input.has_overlay || !input.overlay_clear;

        FramePlan {
            geometry,
            globals,
            ui_globals,
            upscale,
            custom_passes: input.custom.live_mask,
            has_regions,
            mask_active,
            distorts,
            wet_mirror,
            run_distort,
            bloom_mode,
            palette_active,
            inspect_active,
            run_quantize,
            hdr_src,
            particles_simulate,
            volumetrics_run,
            run_fluid,
            run_water,
            run_fog,
            run_trails,
            run_raster,
            sdf_read,
            feedback,
            feedback_active,
            frame_history_needed,
            need_silhouette,
            copy_lit0_to_lit1_for_custom,
            expected_lit_idx,
            final_src,
            run_overlay,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScreenFilters;

    fn base_input<'a>(settings: &'a Settings) -> FramePlanInput<'a> {
        FramePlanInput {
            settings,
            virtual_size: (320, 180),
            guard: 16,
            internal: (352, 212),
            out_size: (640, 360),
            camera: Vec2::new(160.0, 90.0),
            camera_zoom: 1.0,
            shake: Vec2::ZERO,
            tick: 60,
            world_tick: 60,
            tile_ms: 1000,
            alpha: 0.5,
            tick_rate: 60.0,
            effective_sky: [Color::linear(0.2, 0.3, 0.4), Color::linear(0.1, 0.1, 0.2), Color::linear(0.05, 0.05, 0.1)],
            wet: [0.0; 4],
            impact: 0.0,
            any_palette: false,
            film: FilmMode::Off,
            atlas_page_size: 2048,
            transition: TransitionLook::NONE,
            has_distort_rings: false,
            has_distort_sprites: false,
            has_palette_regions: false,
            has_palette_masks: false,
            has_vol_lights: false,
            has_water: false,
            raster_active: false,
            frame_feedback: None,
            has_silhouettes: false,
            batches_has_silhouettes: false,
            has_overlay: false,
            overlay_clear: true,
            sim_steps: 0,
            particles_any_live: false,
            custom: CustomPassSummary::default(),
            features: CompiledFeatures::ALL,
        }
    }

    #[test]
    fn view_map_integer_fit_and_stretch_letterboxing() {
        // 320x180 virtual into 1000x600 window: fit = min(3.125, 3.333) = 3.125.
        let int_g = compute_view((320, 180), 16, (1000, 600), Vec2::new(160.0, 90.0), 1.0, Vec2::ZERO, true, Scaling::Integer);
        assert_eq!(int_g.view.dst_size, Vec2::new(960.0, 540.0));
        assert_eq!(int_g.view.dst_origin, Vec2::new(20.0, 30.0));
        assert_eq!(int_g.view.scale(), 3.0);

        let fit_g = compute_view((320, 180), 16, (1000, 600), Vec2::new(160.0, 90.0), 1.0, Vec2::ZERO, false, Scaling::Fit);
        assert_eq!(fit_g.view.dst_size, Vec2::new(1000.0, 562.5));
        assert_eq!(fit_g.view.dst_origin, Vec2::new(0.0, 18.75));
        assert_eq!(fit_g.view.scale(), 3.125);

        let stretch_g = compute_view((320, 180), 16, (1000, 600), Vec2::new(160.0, 90.0), 1.0, Vec2::ZERO, false, Scaling::Stretch);
        assert_eq!(stretch_g.view.dst_size, Vec2::new(1000.0, 600.0));
        assert_eq!(stretch_g.view.dst_origin, Vec2::ZERO);

        // Round-trip world <-> window conversion.
        let world_pt = Vec2::new(80.0, 45.0);
        let win_pt = int_g.view.to_window(world_pt);
        assert_eq!(win_pt, Vec2::new(20.0 + 240.0, 30.0 + 135.0));
        assert!((int_g.view.to_world(win_pt) - world_pt).length() < 1e-4);
    }

    #[test]
    fn view_geometry_zoom_shake_and_pixel_snap() {
        // Zoom = 2.0 halves visible world span (160x90) and guard offset (8px).
        let snap = compute_view((320, 180), 16, (640, 360), Vec2::new(100.3, 50.7), 2.0, Vec2::new(2.0, -4.0), true, Scaling::Integer);
        // top_left = (100.3, 50.7) - (80, 45) + (1, -2) = (21.3, 3.7)
        // cam_i = (21, 3), cam_frac = (0.3, 0.7), origin = (21 - 8, 3 - 8) = (13, -5)
        assert_eq!(snap.zoom, 2.0);
        assert!((snap.cam_frac - Vec2::new(0.3, 0.7)).length() < 1e-5);
        assert!((snap.origin - Vec2::new(13.0, -5.0)).length() < 1e-5);
        assert_eq!(snap.view.world_size, Vec2::new(160.0, 90.0));

        // Smooth HD mode (`!pixel_snap`): cam_frac is zero, origin is continuous.
        let smooth = compute_view((320, 180), 16, (640, 360), Vec2::new(100.3, 50.7), 2.0, Vec2::new(2.0, -4.0), false, Scaling::Fit);
        assert_eq!(smooth.cam_frac, Vec2::ZERO);
        assert!((smooth.origin - Vec2::new(13.3, -4.3)).length() < 1e-5);

        // Degenerate zero zoom clamps to 1e-3 without NaN/Inf.
        let clamped = compute_view((320, 180), 16, (640, 360), Vec2::ZERO, 0.0, Vec2::ZERO, false, Scaling::Fit);
        assert_eq!(clamped.zoom, 1e-3);
        assert!(clamped.origin.is_finite());
    }

    #[test]
    fn globals_ui_globals_circle_wipe_and_upscale_params_pack_exact_values() {
        let mut settings = Settings::pixel_art();
        settings.lighting = true;
        settings.ambient_bottom = Some(Color::linear(0.1, 0.2, 0.3));
        settings.bloom = 0.75;
        settings.bloom_threshold = 1.1;
        settings.ramp_lighting = 1.5; // clamped to 1.0 when palette active
        settings.ao_strength = f32::NAN; // sanitized to 0.0
        settings.ao_radius = 99.0; // clamped to 32.0
        settings.ao_bias = Vec2::new(f32::INFINITY, -2.0); // x sanitized to 0.0
        settings.specular_shininess = 1.0; // clamped to 2.0
        settings.wet_gloss = 2.0; // clamped to 1.0
        settings.clean_rotation = true;
        settings.screen_filters = ScreenFilters {
            crt_scanlines: 1.5,
            crt_mask: -0.2,
            crt_curvature: 0.4,
            chromatic_aberration: 0.25,
            vignette: 0.6,
            affect_ui: false,
        };

        let mut input = base_input(&settings);
        input.any_palette = true;
        input.film = FilmMode::Held { present_palette: Some(2), playing: true };
        input.transition = TransitionLook {
            fade: 0.25,
            mosaic: 3.4,
            wipe: Some(Wipe::Circle(Vec2::new(160.0, 90.0))),
            wipe_progress: 0.5,
            color: Color::linear(0.8, 0.4, 0.2),
        };

        let plan = FramePlan::build(&input);

        // Globals basics.
        assert_eq!(plan.globals.origin, [-16.0, -16.0]);
        assert_eq!(plan.globals.internal, [352.0, 212.0]);
        assert_eq!(plan.globals.virt, [320.0, 180.0]);
        assert_eq!(plan.globals.guard, 16.0);
        assert!((plan.globals.time - (60.5 / 60.0)).abs() < 1e-6);
        assert_eq!(plan.globals.params, [1.0, settings.emissive_scale, settings.light_bands, settings.penetration]);
        assert_eq!(plan.globals.params2[0], 1.0);
        assert_eq!(plan.globals.params3[0], 1.1);
        assert_eq!(plan.globals.params3[1], 0.75);
        assert_eq!(plan.globals.params3[2], 1.0);
        assert_eq!(plan.globals.params3[3].to_bits(), 1000u32);
        assert_eq!(plan.globals.wind2[3], 1.0);
        assert_eq!(plan.globals.ambient2, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(plan.globals.spec, [settings.specular_strength, 2.0, 0.0, 1.0]);
        assert_eq!(plan.globals.ao, [0.0, 32.0, 0.0, -2.0]);
        assert_eq!(plan.globals.film, [2.0, 3.0, 0.0, 0.0]);
        assert_eq!(plan.globals.view, [1.0, 1.0, 1.0, 2048.0]);

        // Circle wipe geometry: center at world (160, 90) -> internal (176, 106), farthest corner distance = hypot(160, 90).
        let expected_far = Vec2::new(160.0, 90.0).length();
        assert_eq!(plan.globals.trans, [0.75, 3.0, 2.0, 0.5]);
        assert!((plan.globals.trans2[0] - 176.0).abs() < 1e-5);
        assert!((plan.globals.trans2[1] - 106.0).abs() < 1e-5);
        assert!((plan.globals.trans2[2] - expected_far).abs() < 1e-4);
        assert_eq!(plan.globals.trans3, [0.8, 0.4, 0.2, 1.0]);

        // ui_globals overrides origin/internal/guard/zoom while keeping transition & palette fields.
        assert_eq!(plan.ui_globals.origin, [0.0, 0.0]);
        assert_eq!(plan.ui_globals.internal, [320.0, 180.0]);
        assert_eq!(plan.ui_globals.guard, 0.0);
        assert_eq!(plan.ui_globals.view[0], 1.0);
        assert_eq!(plan.ui_globals.trans2, plan.globals.trans2);

        // UpscaleParams clamps screen filters and records hdr_src=0 (quantize ran) & pixel_snap=1.
        assert_eq!(plan.upscale.dst_origin, [0.0, 0.0]);
        assert_eq!(plan.upscale.dst_size, [640.0, 360.0]);
        assert_eq!(plan.upscale.src_origin, [16.0, 16.0]);
        assert_eq!(plan.upscale.src_size, [320.0, 180.0]);
        assert_eq!(plan.upscale.filters0, [1.0, 0.0, 0.4, 0.25]);
        assert_eq!(plan.upscale.filters1, [0.6, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn minimal_frame_bypasses_all_optional_passes_and_routes_hdr_lit0() {
        let settings = Settings::default();
        let input = base_input(&settings);
        let plan = FramePlan::build(&input);

        assert!(!plan.sdf_read);
        assert!(!plan.particles_simulate);
        assert!(!plan.volumetrics_run);
        assert!(!plan.run_fluid);
        assert!(!plan.run_water);
        assert!(!plan.run_fog);
        assert!(!plan.run_trails);
        assert!(!plan.run_raster);
        assert!(!plan.distorts);
        assert!(!plan.wet_mirror);
        assert!(!plan.run_distort);
        assert_eq!(plan.bloom_mode, BloomMode::Off);
        assert!(!plan.palette_active);
        assert!(!plan.inspect_active);
        assert!(!plan.run_quantize);
        assert!(plan.hdr_src);
        assert_eq!(plan.upscale.filters1[2], 1.0);
        assert!(!plan.feedback_active);
        assert!(!plan.frame_history_needed);
        assert!(!plan.need_silhouette);
        assert!(!plan.copy_lit0_to_lit1_for_custom);
        assert_eq!(plan.expected_lit_idx, 0);
        assert_eq!(plan.upscale_idx(), 1);
        assert_eq!(plan.final_src, FinalSrc::Lit0);
        assert!(!plan.run_overlay);
    }

    #[test]
    fn sdf_read_triggers_independently_for_every_reader_and_respects_features() {
        // 1. Lighting
        let mut s = Settings::default();
        s.lighting = true;
        assert!(FramePlan::build(&base_input(&s)).sdf_read);

        // 2. Cavity AO (finite > 0 triggers; NaN or 0 does not)
        let mut s = Settings::default();
        s.ao_strength = 0.4;
        assert!(FramePlan::build(&base_input(&s)).sdf_read);
        s.ao_strength = f32::NAN;
        assert!(!FramePlan::build(&base_input(&s)).sdf_read);

        // 3. Fog of War (requires gfx-fog feature)
        let mut s = Settings::default();
        s.fog.enabled = true;
        assert!(FramePlan::build(&base_input(&s)).sdf_read);
        let mut input = base_input(&s);
        input.features.gfx_fog = false;
        assert!(!FramePlan::build(&input).sdf_read);

        // 4. BufferView::Sdf (requires gfx-inspect feature)
        let mut s = Settings::default();
        s.buffer_view = BufferView::Sdf;
        assert!(FramePlan::build(&base_input(&s)).sdf_read);
        let mut input = base_input(&s);
        input.features.gfx_inspect = false;
        assert!(!FramePlan::build(&input).sdf_read);

        // 5. Particle simulation (requires BOTH sim_steps > 0 AND particles_any_live)
        let s = Settings::default();
        let mut input = base_input(&s);
        input.sim_steps = 1;
        assert!(!FramePlan::build(&input).particles_simulate);
        assert!(!FramePlan::build(&input).sdf_read);
        input.particles_any_live = true;
        let plan = FramePlan::build(&input);
        assert!(plan.particles_simulate);
        assert!(plan.sdf_read);

        // 6. Fluid (requires gfx-fluid feature)
        let mut s = Settings::default();
        s.fluid = Some(crate::fluid::FluidSettings::default());
        assert!(FramePlan::build(&base_input(&s)).sdf_read);
        let mut input = base_input(&s);
        input.features.gfx_fluid = false;
        assert!(!FramePlan::build(&input).sdf_read);

        // 7. Volumetrics (requires gfx-volumetrics, enabled, density > 0, and vol lights)
        let mut s = Settings::default();
        s.volumetrics.enabled = true;
        s.volumetrics.density = 0.5;
        let mut input = base_input(&s);
        assert!(!FramePlan::build(&input).volumetrics_run);
        assert!(!FramePlan::build(&input).sdf_read);
        input.has_vol_lights = true;
        let plan = FramePlan::build(&input);
        assert!(plan.volumetrics_run);
        assert!(plan.sdf_read);
        input.features.gfx_volumetrics = false;
        assert!(!FramePlan::build(&input).volumetrics_run);
        assert!(!FramePlan::build(&input).sdf_read);

        // 8. Water volumes (requires gfx-water feature)
        let s = Settings::default();
        let mut input = base_input(&s);
        input.has_water = true;
        assert!(FramePlan::build(&input).sdf_read);
        input.features.gfx_water = false;
        assert!(!FramePlan::build(&input).sdf_read);

        // 9. Custom pass reading Buf::Sdf
        let s = Settings::default();
        let mut input = base_input(&s);
        input.custom.reads_sdf = true;
        assert!(FramePlan::build(&input).sdf_read);
    }

    #[test]
    fn bloom_and_distort_fusion_matrix() {
        let mut s = Settings::default();
        s.bloom = 0.8;

        // Bloom without distortion fuses vertical blur onto lit[0].
        let p = FramePlan::build(&base_input(&s));
        assert_eq!(p.bloom_mode, BloomMode::AddToLit);
        assert!(!p.run_distort);
        assert_eq!(p.expected_lit_idx, 0);

        // Distortion ring switches bloom to ToBloomB and routes distort -> lit[1].
        let mut input = base_input(&s);
        input.has_distort_rings = true;
        let p = FramePlan::build(&input);
        assert_eq!(p.bloom_mode, BloomMode::ToBloomB);
        assert!(p.distorts);
        assert!(p.run_distort);
        assert_eq!(p.expected_lit_idx, 1);
        assert_eq!(p.upscale_idx(), 2);
        assert_eq!(p.final_src, FinalSrc::Lit1);

        // Distortion sprite has the same effect.
        let mut input = base_input(&s);
        input.has_distort_sprites = true;
        let p = FramePlan::build(&input);
        assert_eq!(p.bloom_mode, BloomMode::ToBloomB);
        assert!(p.distorts);
        assert!(p.run_distort);

        // Wet mirror (wet[3] > 0.5) runs distort without distortion accumulation target (`distorts == false`).
        let mut input = base_input(&s);
        input.wet = [1.0, 4.0, 0.3, 1.0];
        let p = FramePlan::build(&input);
        assert!(!p.distorts);
        assert!(p.wet_mirror);
        assert!(p.run_distort);
        assert_eq!(p.bloom_mode, BloomMode::ToBloomB);
        assert_eq!(p.expected_lit_idx, 1);
    }

    #[test]
    fn quantize_inspector_and_feedback_history_decisions() {
        let s = Settings::default();

        // Each quantize trigger individually disables HDR bypass and routes upscale to t.final_ (0).
        let triggers: [&str; 7] = ["palette", "regions", "masks", "film", "transition", "after_quantize", "reads_final"];
        for name in triggers {
            let mut input = base_input(&s);
            match name {
                "palette" => input.any_palette = true,
                "regions" => input.has_palette_regions = true,
                "masks" => input.has_palette_masks = true,
                "film" => input.film = FilmMode::Held { present_palette: None, playing: false },
                "transition" => input.transition = TransitionLook { fade: 0.5, ..TransitionLook::NONE },
                "after_quantize" => input.custom.any_after_quantize = true,
                "reads_final" => input.custom.reads_final = true,
                _ => unreachable!(),
            }
            let p = FramePlan::build(&input);
            assert!(p.run_quantize, "trigger {name} must enable run_quantize");
            assert!(!p.hdr_src, "trigger {name} must disable hdr_src");
            assert_eq!(p.upscale_idx(), 0, "trigger {name} must upscale t.final_");
            assert_eq!(p.final_src, FinalSrc::Final, "trigger {name} must report FinalSrc::Final");
        }

        // Inspector overrides Pass 12 (run_quantize=false, hdr_src=false, upscale_idx=0, FinalSrc::Final).
        let mut s_insp = Settings::default();
        s_insp.buffer_view = BufferView::Lit;
        let mut input = base_input(&s_insp);
        input.any_palette = true;
        let p = FramePlan::build(&input);
        assert!(p.inspect_active);
        assert!(!p.run_quantize);
        assert!(!p.hdr_src);
        assert_eq!(p.upscale_idx(), 0);
        assert_eq!(p.final_src, FinalSrc::Final);

        // Frame History triggers: settings feedback, frame override feedback, custom Buf::History, BufferView::FrameHistory.
        let mut s_fb = Settings::default();
        s_fb.feedback = Feedback::echo(0.6);
        let p = FramePlan::build(&base_input(&s_fb));
        assert!(p.feedback_active);
        assert!(p.frame_history_needed);
        assert_eq!(p.expected_lit_idx, 1);

        // Per-frame Feedback::off() overrides settings.feedback.
        let mut input = base_input(&s_fb);
        input.frame_feedback = Some(Feedback::off());
        let p = FramePlan::build(&input);
        assert!(!p.feedback_active);
        assert!(!p.frame_history_needed);
        assert_eq!(p.expected_lit_idx, 0);

        // Custom pass reading Buf::History requires Frame History without feedback pass.
        let mut input = base_input(&s);
        input.custom.reads_history = true;
        let p = FramePlan::build(&input);
        assert!(!p.feedback_active);
        assert!(p.frame_history_needed);

        // BufferView::FrameHistory requires Frame History when feedback or custom shaders compiled.
        let mut s_fh = Settings::default();
        s_fh.buffer_view = BufferView::FrameHistory;
        assert!(FramePlan::build(&base_input(&s_fh)).frame_history_needed);
        let mut input = base_input(&s_fh);
        input.features.gfx_feedback = false;
        input.features.gfx_custom_shaders = false;
        assert!(!FramePlan::build(&input).frame_history_needed);
    }

    #[test]
    fn target_routing_chains_lit_ping_pong_and_custom_uses_lit_exhaustively() {
        let s = Settings::default();

        // Exhaustively test every combination of (distort, raster, feedback, custom_uses_lit, quantize).
        for &distort in &[false, true] {
            for &raster in &[false, true] {
                for &feedback in &[false, true] {
                    for &uses_lit in &[false, true] {
                        for &quantize in &[false, true] {
                            let mut input = base_input(&s);
                            input.has_distort_rings = distort;
                            input.raster_active = raster;
                            if feedback {
                                input.frame_feedback = Some(Feedback::echo(0.5));
                            }
                            input.custom.uses_lit = uses_lit;
                            input.any_palette = quantize;

                            let p = FramePlan::build(&input);

                            // Independent oracle following the exact pipeline pass order:
                            // composite -> lit[0], distort -> lit[1], raster -> flip, feedback -> flip, custom uses_lit -> copy if 0.
                            let mut lit = 0usize;
                            if distort {
                                lit = 1;
                            }
                            if raster {
                                lit = 1 - lit;
                            }
                            if feedback {
                                lit = 1 - lit;
                            }
                            let expect_copy = uses_lit && lit == 0;
                            if expect_copy {
                                lit = 1;
                            }

                            assert_eq!(
                                p.copy_lit0_to_lit1_for_custom, expect_copy,
                                "copy mismatch for distort={distort} raster={raster} feedback={feedback} uses_lit={uses_lit}"
                            );
                            assert_eq!(
                                p.expected_lit_idx, lit,
                                "lit_idx mismatch for distort={distort} raster={raster} feedback={feedback} uses_lit={uses_lit}"
                            );
                            if quantize {
                                assert_eq!(p.upscale_idx(), 0);
                                assert_eq!(p.final_src, FinalSrc::Final);
                            } else {
                                assert_eq!(p.upscale_idx(), 1 + lit);
                                assert_eq!(p.final_src, if lit == 0 { FinalSrc::Lit0 } else { FinalSrc::Lit1 });
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn silhouettes_and_overlay_clear_decisions() {
        let s = Settings::default();

        let mut input = base_input(&s);
        input.has_silhouettes = true;
        assert!(FramePlan::build(&input).need_silhouette);

        let mut input = base_input(&s);
        input.batches_has_silhouettes = true;
        assert!(FramePlan::build(&input).need_silhouette);

        // Overlay runs when sprites present OR previous frame's overlay was not cleared.
        let mut input = base_input(&s);
        input.has_overlay = false;
        input.overlay_clear = false;
        assert!(FramePlan::build(&input).run_overlay);

        let mut input = base_input(&s);
        input.has_overlay = true;
        input.overlay_clear = true;
        assert!(FramePlan::build(&input).run_overlay);
    }

    fn test_frame_data(max_sprites: usize, max_translucent: usize, max_lights: usize) -> FrameData {
        let mut d = FrameData::new(max_sprites, 64, 256, max_lights, 16, 16, 16, max_translucent, 64, 64, 192);
        d.clear();
        d
    }

    fn default_layers() -> Vec<[f32; 4]> {
        vec![[1.0, 1.0, 0.0, 0.0]; 256]
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn stage_world_flying_pixels_sets_position_tint_layer_and_glow() {
        use voidlith_sim::world::World;
        use voidlith_sim::world::materials::Material;

        let mut world = World::new();
        let terrain = world.create_terrain(32, 32, Vec2::new(10.0, 20.0), 7);
        terrain.generate(|x, y| {
            if (8..24).contains(&x) && (8..24).contains(&y) {
                Some([200, 100, 50, 255])
            } else {
                None
            }
        });
        // Set a glowing material (Lava) on some pixels before exploding.
        terrain.paint_material(Vec2::new(10.0 + 16.0, 20.0 + 16.0), 3.0, [255, 80, 20, 255], Material::Lava);
        let thrown = terrain.explode(Vec2::new(10.0 + 16.0, 20.0 + 16.0), 6.0, 0, |_| {});
        assert!(thrown > 0 && !terrain.flying().is_empty());

        let mut data = test_frame_data(512, 64, 16);
        let layers = default_layers();
        let report = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (352, 212),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );

        let expected_count = world.terrain.as_ref().unwrap().flying().len();
        assert_eq!(report.flying_staged, expected_count);
        assert_eq!(data.sprites.len(), expected_count);
        for (inst, p) in data.sprites.iter().zip(world.terrain.as_ref().unwrap().flying()) {
            assert_eq!(inst.sprite, Sprite::WHITE.0);
            assert_eq!(inst.layer, 7);
            assert_eq!(inst.pos, [10.0 + p.pos.x.floor(), 20.0 + p.pos.y.floor()]);
            let fx = data.fx[inst.fx as usize];
            let expected_rgb = Color::rgb8(p.rgba[0], p.rgba[1], p.rgba[2]);
            assert_eq!([fx.tint[0], fx.tint[1], fx.tint[2]], [expected_rgb.r, expected_rgb.g, expected_rgb.b]);
            let glow = world.terrain.as_ref().unwrap().material_def(p.material).glow;
            assert_eq!(fx.params[0], glow);
        }
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn stage_world_map_images_repeat_zoom_parallax_and_cap() {
        use voidlith_sim::world::World;
        use voidlith_sim::world::tilemap::MapImage;

        let mut world = World::new();
        let idx = world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), Vec::new(), Vec::new());

        // 1. Non-repeating visible vs offscreen vs hidden/zero-opacity/tiny images.
        world.tilemaps[idx].set_images(vec![
            MapImage { sprite: Sprite(10), pos: Vec2::new(20.0, 10.0), size: Vec2::new(32.0, 16.0), layer: 3, parallax: Vec2::ONE, repeat: (false, false), opacity: 0.5, visible: true },
            MapImage { sprite: Sprite(11), pos: Vec2::new(500.0, 10.0), size: Vec2::new(32.0, 16.0), layer: 3, parallax: Vec2::ONE, repeat: (false, false), opacity: 1.0, visible: true },
            MapImage { sprite: Sprite(12), pos: Vec2::new(20.0, 10.0), size: Vec2::new(32.0, 16.0), layer: 3, parallax: Vec2::ONE, repeat: (false, false), opacity: 1.0, visible: false },
            MapImage { sprite: Sprite(13), pos: Vec2::new(20.0, 10.0), size: Vec2::new(32.0, 16.0), layer: 3, parallax: Vec2::ONE, repeat: (false, false), opacity: 0.0, visible: true },
            MapImage { sprite: Sprite(14), pos: Vec2::new(20.0, 10.0), size: Vec2::new(0.5, 16.0), layer: 3, parallax: Vec2::ONE, repeat: (false, false), opacity: 1.0, visible: true },
        ]);

        let mut data = test_frame_data(5000, 64, 16);
        let layers = default_layers();
        let report = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        assert_eq!(report.map_images_staged, 1);
        assert_eq!(data.sprites[0].sprite, 10);
        assert_eq!(data.sprites[0].layer, 3);
        assert_eq!(data.sprites[0].opacity, (0.5f32 * 255.0) as u8);

        // 2. Repeating along X with zoom 0.5 covers twice the width; parallax shifts position.
        world.tilemaps[idx].set_images(vec![MapImage {
            sprite: Sprite(20),
            pos: Vec2::ZERO,
            size: Vec2::new(32.0, 32.0),
            layer: 4,
            parallax: Vec2::new(0.5, 0.5),
            repeat: (true, false),
            opacity: 1.0,
            visible: true,
        }]);
        data.clear();
        data.camera_zoom = 1.0;
        let r_z1 = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (96, 32),
                origin: Vec2::new(10.0, 0.0),
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        // scroll = floor(10*0.5 + 0.5) = 5, shift = 10 - 5 = 5.
        assert_eq!(data.sprites[0].pos[0] % 32.0, 5.0);

        data.clear();
        data.camera_zoom = 0.5;
        let r_z05 = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (96, 32),
                origin: Vec2::new(10.0, 0.0),
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        assert!(r_z05.map_images_staged > r_z1.map_images_staged, "zoom 0.5 must cover wider span than zoom 1.0");

        // 3. MAX_MAP_IMAGE_PIECES (4096) caps a 1x1 image repeating across a huge view.
        world.tilemaps[idx].set_images(vec![MapImage {
            sprite: Sprite(21),
            pos: Vec2::ZERO,
            size: Vec2::ONE,
            layer: 1,
            parallax: Vec2::ONE,
            repeat: (true, true),
            opacity: 1.0,
            visible: true,
        }]);
        data.clear();
        let r_cap = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (200, 200),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        assert_eq!(r_cap.map_images_staged, MAX_MAP_IMAGE_PIECES as usize);
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn stage_world_map_objects_pivot_flip_rotation_animation_shadow_and_cull() {
        use voidlith_sim::world::World;
        use voidlith_sim::world::tilemap::{MapObject, ObjectDraw, TileAnimation, TileFrame};

        let make_obj = |id: u32, pos: Vec2, tile: Sprite| MapObject {
            id,
            name: String::new(),
            class: String::new(),
            pos,
            size: Vec2::new(16.0, 16.0),
            props: Vec::new(),
            tile: Some(tile),
            flip_x: false,
            flip_y: false,
            rotation: 0.0,
            layer: 5,
            drawn: true,
            opacity: 1.0,
            tint: [1.0, 1.0, 1.0, 0.5],
            picture: None,
            points: Vec::new(),
            closed: false,
        };

        // 0: plain flipped object with shadow
        let mut obj_flip = make_obj(1, Vec2::new(20.0, 30.0), Sprite(50));
        obj_flip.flip_x = true;
        // 1: rotated + scaled object
        let mut obj_rot = make_obj(2, Vec2::new(40.0, 50.0), Sprite(51));
        obj_rot.size = Vec2::new(32.0, 16.0);
        obj_rot.rotation = 90.0;
        // 2: offscreen culled object
        let obj_off = make_obj(3, Vec2::new(500.0, 500.0), Sprite(50));
        // 3: hidden object (`drawn = false`)
        let mut obj_hid = make_obj(4, Vec2::new(20.0, 30.0), Sprite(50));
        obj_hid.drawn = false;

        let mut world = World::new();
        let idx = world.add_tilemap(Vec2::ZERO, (4, 4), (16, 16), Vec::new(), vec![obj_flip, obj_rot, obj_off, obj_hid]);
        world.tilemaps[idx].set_object_draws(vec![
            ObjectDraw { index: 0, shadow: true },
            ObjectDraw { index: 1, shadow: false },
            ObjectDraw { index: 2, shadow: false },
            ObjectDraw { index: 3, shadow: false },
        ]);
        // Animate Sprite(50) -> Sprite(60) at t=0..100ms, Sprite(61) at t=100..200ms.
        world.tilemaps[idx].set_animations(&[TileAnimation {
            tile: Sprite(50),
            frames: vec![
                TileFrame { sprite: Sprite(60), ms: 100, solid: false },
                TileFrame { sprite: Sprite(61), ms: 100, solid: false },
            ],
        }]);

        let mut data = test_frame_data(64, 16, 16);
        let layers = default_layers();
        // Sprite(61) has size (16, 16) and pivot (2, 4); Sprite(51) has size (16, 16) and pivot (0, 0).
        let extent = |s: Sprite| match s.0 {
            60 | 61 => Some(((16, 16), (2, 4))),
            51 => Some(((16, 16), (0, 0))),
            _ => None,
        };

        let report = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (128, 128),
                origin: Vec2::ZERO,
                tile_ms: 150,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            extent,
            |_| false,
        );

        assert_eq!(report.map_objects_staged, 2);
        assert_eq!(data.sprites.len(), 2);

        // Object 0: animated frame 61, flip_x mirrors pivot x=2 -> 14, shadow set, opacity = 1.0 * 0.5.
        let s0 = data.sprites[0];
        assert_eq!(s0.sprite, 61);
        assert_eq!(s0.pos, [20.0 + 14.0, 30.0 + 4.0]);
        assert_eq!(s0.layer, 5);
        assert_eq!(s0.opacity, (0.5f32 * 255.0) as u8);
        assert_ne!(s0.flags & crate::frame::FLIP_X, 0);
        assert_ne!(s0.flags & crate::frame::SHADOW, 0);
        assert_eq!(s0.flags & crate::frame::TRANSFORM, 0);

        // Object 1: scaled (2, 1) and rotated 90 deg clockwise -> TRANSFORM set and columns rotated.
        let s1 = data.sprites[1];
        assert_eq!(s1.sprite, 51);
        assert_ne!(s1.flags & crate::frame::TRANSFORM, 0);
        assert_eq!(s1.flags & crate::frame::SHADOW, 0);
        let xform = data.fx[s1.fx as usize].transform;
        // 90 deg cw: (2, 0) -> (0, 2); (0, 1) -> (-1, 0) => [a, b, c, d] = [0, -1, 2, 0].
        assert!(xform[0].abs() < 1e-4 && (xform[1] + 1.0).abs() < 1e-4 && (xform[2] - 2.0).abs() < 1e-4 && xform[3].abs() < 1e-4);
    }

    #[cfg(feature = "sim-world")]
    #[test]
    fn stage_world_map_lights_culls_by_radius_and_drawn_flag() {
        use voidlith_sim::world::World;
        use voidlith_sim::world::tilemap::{MapObject, Prop};

        let make_light = |id: u32, pos: Vec2, radius: f32, drawn: bool| MapObject {
            id,
            name: String::new(),
            class: "light".into(),
            pos,
            size: Vec2::ZERO,
            props: vec![("radius".into(), Prop::Number(radius as f64))],
            tile: None,
            flip_x: false,
            flip_y: false,
            rotation: 0.0,
            layer: 0,
            drawn,
            opacity: 1.0,
            tint: [1.0; 4],
            picture: None,
            points: Vec::new(),
            closed: false,
        };

        let mut world = World::new();
        // Inside view (radius 20 reaches view [0..100, 0..60]), outside view (x=200, radius=20), undrawn inside view.
        world.add_tilemap(
            Vec2::ZERO,
            (4, 4),
            (8, 8),
            Vec::new(),
            vec![
                make_light(1, Vec2::new(-10.0, 30.0), 20.0, true),
                make_light(2, Vec2::new(200.0, 30.0), 20.0, true),
                make_light(3, Vec2::new(50.0, 30.0), 20.0, false),
            ],
        );

        let mut data = test_frame_data(64, 16, 16);
        let layers = default_layers();
        let report = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );

        assert_eq!(report.map_lights_staged, 1);
        assert_eq!(data.lights.len(), 1);
        assert_eq!(data.lights[0].pos, [-10.0, 30.0]);
    }

    #[test]
    fn stage_world_time_bubble_palette_regions_and_overflow_drop() {
        use voidlith_sim::bubbles::{BubbleShape, BubbleVisual};
        use voidlith_sim::types::PaletteId;

        let mut bubbles = Bubbles::EMPTY;
        bubbles.set(1, BubbleShape::Circle { center: Vec2::new(50.0, 40.0), radius: 24.0 }, 0.5);
        bubbles.set_visual(1, BubbleVisual { palette: Some(PaletteId(2)), rim: Some(Color::linear(1.0, 0.5, 0.0)), feather: 3.0 });
        // Bubble 2 has no visual -> skipped.
        bubbles.set(2, BubbleShape::Circle { center: Vec2::new(10.0, 10.0), radius: 10.0 }, 0.5);

        let world = WorldSlot::new();
        let layers = default_layers();
        let mut data = test_frame_data(64, 16, 16);
        let report = stage_world(
            &mut data,
            &world,
            &bubbles,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        assert_eq!(report.bubble_regions_staged, 1);
        assert_eq!(data.palette_regions.len(), 1);
        assert_eq!(data.palette_regions[0].shape, [50.0, 40.0, 24.0, 0.0]);
        assert_eq!(data.palette_regions[0].params, [0.0, 2.0, 3.0, 1.0]);

        // Disabled feature flag stages nothing.
        data.clear();
        let r_off = stage_world(
            &mut data,
            &world,
            &bubbles,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: false,
            },
            |_| None,
            |_| false,
        );
        assert_eq!(r_off.bubble_regions_staged, 0);
        assert!(data.palette_regions.is_empty());

        // Fill palette_regions to capacity and verify overflow increments `dropped`.
        data.clear();
        while data.palette_regions.len() < data.palette_regions.capacity() {
            data.palette_regions.push(crate::palette_regions::PaletteRegionRaw::circle(Vec2::ZERO, 5.0, Some(PaletteId(1))));
        }
        let r_full = stage_world(
            &mut data,
            &world,
            &bubbles,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: false,
                palette_regions_enabled: true,
            },
            |_| None,
            |_| false,
        );
        assert_eq!(r_full.bubble_regions_staged, 0);
        assert_eq!(data.dropped, 1);
    }

    #[test]
    fn stage_world_soft_alpha_promotion_and_exclusion_rules() {
        use crate::custom_material::MaterialId;
        use crate::translucent::Blend;

        let world = WorldSlot::new();
        let layers = default_layers();
        let soft_sprite = Sprite(100);
        let hard_sprite = Sprite(101);

        let build_sprites = |data: &mut FrameData| {
            // 0: eligible soft-alpha sprite -> MUST be promoted
            data.push_sprite(soft_sprite, Vec2::new(1.0, 1.0));
            // 1: hard-alpha sprite -> excluded
            data.push_sprite(hard_sprite, Vec2::new(2.0, 1.0));
            // 2: opacity == 0 -> excluded
            data.push_sprite(soft_sprite, Vec2::new(3.0, 1.0)).opacity(0.0);
            // 3: OUTLINE flag -> excluded
            data.push_sprite(soft_sprite, Vec2::new(4.0, 1.0)).outline(Color::WHITE);
            // 4: SHADOW flag -> excluded
            data.push_sprite(soft_sprite, Vec2::new(5.0, 1.0)).casts_shadow();
            // 5: trail > 0 -> excluded
            data.push_sprite(soft_sprite, Vec2::new(6.0, 1.0)).trail(0.5);
            // 6: already explicitly translucent (Additive) -> excluded (keeps Additive, no duplicate)
            data.push_sprite(soft_sprite, Vec2::new(7.0, 1.0)).translucent(Blend::Additive);
            // 7: custom material -> excluded
            data.push_sprite(soft_sprite, Vec2::new(8.0, 1.0)).material(MaterialId(0));
            // 8: silhouette -> excluded
            data.push_sprite(soft_sprite, Vec2::new(9.0, 1.0)).silhouette(Color::WHITE);
            // 9: second eligible soft-alpha sprite -> MUST be promoted
            data.push_sprite(soft_sprite, Vec2::new(10.0, 1.0));
        };

        // pixel_snap=true suppresses soft-alpha promotion completely.
        let mut data = test_frame_data(64, 16, 16);
        build_sprites(&mut data);
        let r_snap = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: true,
                layers: &layers,
                any_soft_alpha: true,
                palette_regions_enabled: true,
            },
            |_| None,
            |s| s == soft_sprite,
        );
        assert_eq!(r_snap.soft_alpha_promoted, 0);
        assert_eq!(data.marks.translucent.len(), 1); // only explicit sprite 6

        // Smooth HD (`!pixel_snap && any_soft_alpha`) promotes ONLY indices 0 and 9.
        data.clear();
        build_sprites(&mut data);
        let r_hd = stage_world(
            &mut data,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: false,
                layers: &layers,
                any_soft_alpha: true,
                palette_regions_enabled: true,
            },
            |_| None,
            |s| s == soft_sprite,
        );
        assert_eq!(r_hd.soft_alpha_promoted, 2);
        assert_eq!(data.marks.translucent.len(), 3);
        assert_eq!(data.marks.translucent[0].index, 6);
        assert_eq!(data.marks.translucent[0].blend, Blend::Additive);
        assert_eq!(data.marks.translucent[1].index, 0);
        assert_eq!(data.marks.translucent[1].blend, Blend::Alpha);
        assert_eq!(data.marks.translucent[2].index, 9);
        assert_eq!(data.marks.translucent[2].blend, Blend::Alpha);

        // Translucent capacity cap stops promotion cleanly without panic or allocation.
        let mut small = test_frame_data(64, 2, 16);
        build_sprites(&mut small);
        let r_cap = stage_world(
            &mut small,
            &world,
            &Bubbles::EMPTY,
            StageWorldInput {
                internal: (100, 60),
                origin: Vec2::ZERO,
                tile_ms: 0,
                pixel_snap: false,
                layers: &layers,
                any_soft_alpha: true,
                palette_regions_enabled: true,
            },
            |_| None,
            |s| s == soft_sprite,
        );
        assert_eq!(r_cap.soft_alpha_promoted, 1);
        assert_eq!(small.marks.translucent.len(), 2);
    }
}
