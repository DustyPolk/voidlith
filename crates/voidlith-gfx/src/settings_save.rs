//! World Save serialization, validation, and restore for renderer gameplay/visual [`Settings`].
//!
//! Local display and debugging preferences (`scaling`, `show_stats`, `gpu_timings`,
//! `buffer_view`) are intentionally excluded from saves and preserved across loads.

use super::feedback::{Feedback, FeedbackBlend};
use super::fluid::{FluidLook, FluidSettings};
use super::fog::FogSettings;
use super::gi_pass::Gi;
use super::quantize_pass::{DitherAnchor, DitherPattern};
use super::volumetrics::VolumetricSettings;
use super::{ScreenFilters, Settings};
use voidlith_sim::color::Color;
use crate::cycles::Cycle;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DitherPatternSave {
    Bayer2,
    Bayer4,
    Bayer8,
    BlueNoise,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DitherAnchorSave {
    World,
    Screen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GiSave {
    Off,
    RadianceCascades { cascades: u32, interval: f32, strength: f32, bounce: f32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FluidLookSave {
    pub thin: [f32; 3],
    pub thick: [f32; 3],
    pub warm: [f32; 3],
    pub hot: [f32; 3],
    pub opacity: f32,
    pub glow: f32,
    pub lit: bool,
    pub gi_emit: f32,
    pub smoke_occlude: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FluidSettingsSave {
    pub half: bool,
    pub iterations: u32,
    pub buoyancy: f32,
    pub keep_dye: f32,
    pub keep_velocity: f32,
    #[serde(default = "default_fluid_wind", skip_serializing_if = "is_default_fluid_wind")]
    pub wind: f32,
    #[serde(default = "default_fluid_liquid_push", skip_serializing_if = "is_default_fluid_liquid_push")]
    pub liquid_push: f32,
    pub look: FluidLookSave,
}

fn default_fluid_wind() -> f32 {
    FluidSettings::default().wind
}

fn is_default_fluid_wind(v: &f32) -> bool {
    v.to_bits() == default_fluid_wind().to_bits()
}

fn default_fluid_liquid_push() -> f32 {
    FluidSettings::default().liquid_push
}

fn is_default_fluid_liquid_push(v: &f32) -> bool {
    v.to_bits() == default_fluid_liquid_push().to_bits()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CycleSave {
    pub ramp: usize,
    pub speed: f32,
    pub reverse: bool,
    pub blend: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VolumetricSettingsSave {
    pub enabled: bool,
    pub steps: u32,
    pub density: f32,
    pub dust_strength: f32,
    pub dust_scale: f32,
    pub dust_speed: f32,
    pub bands: u32,
    pub sun_volumetric: f32,
    pub moon_volumetric: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScreenFiltersSave {
    pub crt_scanlines: f32,
    pub crt_mask: f32,
    pub crt_curvature: f32,
    pub chromatic_aberration: f32,
    pub vignette: f32,
    pub affect_ui: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FeedbackBlendSave {
    Max,
    Mix,
    Add,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedbackSave {
    pub decay: f32,
    pub zoom: f32,
    pub center: [f32; 2],
    pub offset: [f32; 2],
    pub threshold: f32,
    pub tint: [f32; 3],
    pub world_locked: bool,
    pub blend: FeedbackBlendSave,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FogSettingsSave {
    pub enabled: bool,
    pub unexplored_color: [f32; 3],
    pub explored_tint: [f32; 3],
    pub explored_desaturate: f32,
    pub penetration: f32,
    pub soft_edge: f32,
}

fn default_liquid_waves() -> f32 {
    1.0
}

fn is_default_liquid_waves(v: &f32) -> bool {
    v.to_bits() == 1.0f32.to_bits()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsSave {
    pub lighting: bool,
    pub ambient: [f32; 3],
    pub ambient_bottom: Option<[f32; 3]>,
    pub sky_top: [f32; 3],
    pub sky_bottom: [f32; 3],
    pub emissive_scale: f32,
    pub light_bands: f32,
    pub penetration: f32,
    pub dither: f32,
    pub dither_bias: f32,
    pub dither_hold: f32,
    pub dither_pattern: DitherPatternSave,
    pub dither_anchor: DitherAnchorSave,
    pub bloom: f32,
    pub bloom_threshold: f32,
    pub gi: GiSave,
    pub fluid: Option<FluidSettingsSave>,
    pub trail_ticks: f32,
    pub ramp_lighting: f32,
    pub reduce_flashes: bool,
    pub wind: [f32; 2],
    pub gust: f32,
    pub gust_length: f32,
    pub gust_speed: f32,
    pub cycles: Vec<CycleSave>,
    pub volumetrics: VolumetricSettingsSave,
    pub specular_strength: f32,
    pub specular_shininess: f32,
    pub rim_strength: f32,
    pub wet_gloss: f32,
    pub ao_strength: f32,
    pub ao_radius: f32,
    pub ao_bias: [f32; 2],
    pub screen_filters: ScreenFiltersSave,
    pub feedback: FeedbackSave,
    pub clean_rotation: bool,
    pub fog: FogSettingsSave,
    #[serde(default = "default_liquid_waves", skip_serializing_if = "is_default_liquid_waves")]
    pub liquid_waves: f32,
}

fn c_arr(c: Color) -> [f32; 3] {
    [c.r, c.g, c.b]
}

fn c_from(a: [f32; 3]) -> Color {
    Color::linear(a[0], a[1], a[2])
}

fn all_finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

impl Settings {
    /// Captures gameplay and visual renderer settings for a World Save, excluding local
    /// display/debug preferences (`scaling`, `show_stats`, `gpu_timings`, `buffer_view`).
    pub fn to_save(&self) -> SettingsSave {
        let Settings {
            scaling: _,
            pixel_snap: _,
            default_filter: _,
            lighting,
            ambient,
            ambient_bottom,
            sky_top,
            sky_bottom,
            emissive_scale,
            light_bands,
            penetration,
            dither,
            dither_bias,
            dither_hold,
            dither_pattern,
            dither_anchor,
            bloom,
            bloom_threshold,
            show_stats: _,
            gpu_timings: _,
            buffer_view: _,
            gi,
            fluid,
            trail_ticks,
            ramp_lighting,
            reduce_flashes,
            wind,
            gust,
            gust_length,
            gust_speed,
            cycles,
            volumetrics,
            specular_strength,
            specular_shininess,
            rim_strength,
            wet_gloss,
            ao_strength,
            ao_radius,
            ao_bias,
            screen_filters,
            feedback,
            clean_rotation,
            fog,
            liquid_waves,
        } = self;
        SettingsSave {
            lighting: *lighting,
            ambient: c_arr(*ambient),
            ambient_bottom: ambient_bottom.map(c_arr),
            sky_top: c_arr(*sky_top),
            sky_bottom: c_arr(*sky_bottom),
            emissive_scale: *emissive_scale,
            light_bands: *light_bands,
            penetration: *penetration,
            dither: *dither,
            dither_bias: *dither_bias,
            dither_hold: *dither_hold,
            dither_pattern: match dither_pattern {
                DitherPattern::Bayer2 => DitherPatternSave::Bayer2,
                DitherPattern::Bayer4 => DitherPatternSave::Bayer4,
                DitherPattern::Bayer8 => DitherPatternSave::Bayer8,
                DitherPattern::BlueNoise => DitherPatternSave::BlueNoise,
                DitherPattern::Custom => DitherPatternSave::Custom,
            },
            dither_anchor: match dither_anchor {
                DitherAnchor::World => DitherAnchorSave::World,
                DitherAnchor::Screen => DitherAnchorSave::Screen,
            },
            bloom: *bloom,
            bloom_threshold: *bloom_threshold,
            gi: match *gi {
                Gi::Off => GiSave::Off,
                Gi::RadianceCascades { cascades, interval, strength, bounce } => GiSave::RadianceCascades { cascades, interval, strength, bounce },
            },
            fluid: fluid.map(|f| FluidSettingsSave {
                half: f.half,
                iterations: f.iterations,
                buoyancy: f.buoyancy,
                keep_dye: f.keep_dye,
                keep_velocity: f.keep_velocity,
                wind: f.wind,
                liquid_push: f.liquid_push,
                look: FluidLookSave {
                    thin: c_arr(f.look.thin),
                    thick: c_arr(f.look.thick),
                    warm: c_arr(f.look.warm),
                    hot: c_arr(f.look.hot),
                    opacity: f.look.opacity,
                    glow: f.look.glow,
                    lit: f.look.lit,
                    gi_emit: f.look.gi_emit,
                    smoke_occlude: f.look.smoke_occlude,
                },
            }),
            trail_ticks: *trail_ticks,
            ramp_lighting: *ramp_lighting,
            reduce_flashes: *reduce_flashes,
            wind: (*wind).into(),
            gust: *gust,
            gust_length: *gust_length,
            gust_speed: *gust_speed,
            cycles: cycles.iter().map(|c| CycleSave { ramp: c.ramp, speed: c.speed, reverse: c.reverse, blend: c.blend }).collect(),
            volumetrics: VolumetricSettingsSave {
                enabled: volumetrics.enabled,
                steps: volumetrics.steps,
                density: volumetrics.density,
                dust_strength: volumetrics.dust_strength,
                dust_scale: volumetrics.dust_scale,
                dust_speed: volumetrics.dust_speed,
                bands: volumetrics.bands,
                sun_volumetric: volumetrics.sun_volumetric,
                moon_volumetric: volumetrics.moon_volumetric,
            },
            specular_strength: *specular_strength,
            specular_shininess: *specular_shininess,
            rim_strength: *rim_strength,
            wet_gloss: *wet_gloss,
            ao_strength: *ao_strength,
            ao_radius: *ao_radius,
            ao_bias: (*ao_bias).into(),
            screen_filters: ScreenFiltersSave {
                crt_scanlines: screen_filters.crt_scanlines,
                crt_mask: screen_filters.crt_mask,
                crt_curvature: screen_filters.crt_curvature,
                chromatic_aberration: screen_filters.chromatic_aberration,
                vignette: screen_filters.vignette,
                affect_ui: screen_filters.affect_ui,
            },
            feedback: FeedbackSave {
                decay: feedback.decay,
                zoom: feedback.zoom,
                center: feedback.center.into(),
                offset: feedback.offset.into(),
                threshold: feedback.threshold,
                tint: c_arr(feedback.tint),
                world_locked: feedback.world_locked,
                blend: match feedback.blend {
                    FeedbackBlend::Max => FeedbackBlendSave::Max,
                    FeedbackBlend::Mix => FeedbackBlendSave::Mix,
                    FeedbackBlend::Add => FeedbackBlendSave::Add,
                },
            },
            clean_rotation: *clean_rotation,
            fog: FogSettingsSave {
                enabled: fog.enabled,
                unexplored_color: c_arr(fog.unexplored_color),
                explored_tint: c_arr(fog.explored_tint),
                explored_desaturate: fog.explored_desaturate,
                penetration: fog.penetration,
                soft_edge: fog.soft_edge,
            },
            liquid_waves: *liquid_waves,
        }
    }

    /// Validates a saved settings payload without mutating live state.
    pub fn check_save(save: &SettingsSave) -> Result<(), String> {
        let base_ok = all_finite(&save.ambient)
            && save.ambient_bottom.is_none_or(|c| all_finite(&c))
            && all_finite(&save.sky_top)
            && all_finite(&save.sky_bottom)
            && all_finite(&[
                save.emissive_scale,
                save.light_bands,
                save.penetration,
                save.dither,
                save.dither_bias,
                save.dither_hold,
                save.bloom,
                save.bloom_threshold,
                save.trail_ticks,
                save.ramp_lighting,
                save.wind[0],
                save.wind[1],
                save.gust,
                save.gust_length,
                save.gust_speed,
                save.specular_strength,
                save.specular_shininess,
                save.rim_strength,
                save.wet_gloss,
                save.ao_strength,
                save.ao_radius,
                save.ao_bias[0],
                save.ao_bias[1],
                save.volumetrics.density,
                save.volumetrics.dust_strength,
                save.volumetrics.dust_scale,
                save.volumetrics.dust_speed,
                save.volumetrics.sun_volumetric,
                save.volumetrics.moon_volumetric,
                save.screen_filters.crt_scanlines,
                save.screen_filters.crt_mask,
                save.screen_filters.crt_curvature,
                save.screen_filters.chromatic_aberration,
                save.screen_filters.vignette,
                save.feedback.decay,
                save.feedback.zoom,
                save.feedback.center[0],
                save.feedback.center[1],
                save.feedback.offset[0],
                save.feedback.offset[1],
                save.feedback.threshold,
                save.feedback.tint[0],
                save.feedback.tint[1],
                save.feedback.tint[2],
                save.fog.unexplored_color[0],
                save.fog.unexplored_color[1],
                save.fog.unexplored_color[2],
                save.fog.explored_tint[0],
                save.fog.explored_tint[1],
                save.fog.explored_tint[2],
                save.fog.explored_desaturate,
                save.fog.penetration,
                save.fog.soft_edge,
                save.liquid_waves,
            ]);
        let gi_ok = match save.gi {
            GiSave::Off => true,
            GiSave::RadianceCascades { interval, strength, bounce, .. } => all_finite(&[interval, strength, bounce]),
        };
        let fluid_ok = save.fluid.as_ref().is_none_or(|f| {
            all_finite(&[
                f.buoyancy,
                f.keep_dye,
                f.keep_velocity,
                f.wind,
                f.liquid_push,
                f.look.opacity,
                f.look.glow,
                f.look.gi_emit,
                f.look.smoke_occlude,
            ]) && all_finite(&f.look.thin)
                && all_finite(&f.look.thick)
                && all_finite(&f.look.warm)
                && all_finite(&f.look.hot)
        });
        let cycles_ok = save.cycles.iter().all(|c| c.speed.is_finite());
        if !(base_ok && gi_ok && fluid_ok && cycles_ok) {
            return Err("world save settings contain a non-finite number".into());
        }
        Ok(())
    }

    /// Applies gameplay and visual settings while preserving local display/debug preferences
    /// (`scaling`, `pixel_snap`, `default_filter`, `show_stats`, `gpu_timings`, `buffer_view`).
    pub fn apply_save(&mut self, src: &SettingsSave) {
        let (scaling, pixel_snap, default_filter, show_stats, gpu_timings, buffer_view) = (self.scaling, self.pixel_snap, self.default_filter, self.show_stats, self.gpu_timings, self.buffer_view);
        *self = Settings {
            scaling,
            pixel_snap,
            default_filter,
            show_stats,
            gpu_timings,
            buffer_view,
            lighting: src.lighting,
            ambient: c_from(src.ambient),
            ambient_bottom: src.ambient_bottom.map(c_from),
            sky_top: c_from(src.sky_top),
            sky_bottom: c_from(src.sky_bottom),
            emissive_scale: src.emissive_scale,
            light_bands: src.light_bands,
            penetration: src.penetration,
            dither: src.dither,
            dither_bias: src.dither_bias,
            dither_hold: src.dither_hold,
            dither_pattern: match src.dither_pattern {
                DitherPatternSave::Bayer2 => DitherPattern::Bayer2,
                DitherPatternSave::Bayer4 => DitherPattern::Bayer4,
                DitherPatternSave::Bayer8 => DitherPattern::Bayer8,
                DitherPatternSave::BlueNoise => DitherPattern::BlueNoise,
                DitherPatternSave::Custom => DitherPattern::Custom,
            },
            dither_anchor: match src.dither_anchor {
                DitherAnchorSave::World => DitherAnchor::World,
                DitherAnchorSave::Screen => DitherAnchor::Screen,
            },
            bloom: src.bloom,
            bloom_threshold: src.bloom_threshold,
            gi: match src.gi {
                GiSave::Off => Gi::Off,
                GiSave::RadianceCascades { cascades, interval, strength, bounce } => Gi::RadianceCascades { cascades, interval, strength, bounce },
            },
            fluid: src.fluid.as_ref().map(|f| FluidSettings {
                half: f.half,
                iterations: f.iterations,
                buoyancy: f.buoyancy,
                keep_dye: f.keep_dye,
                keep_velocity: f.keep_velocity,
                wind: f.wind,
                liquid_push: f.liquid_push,
                look: FluidLook {
                    thin: c_from(f.look.thin),
                    thick: c_from(f.look.thick),
                    warm: c_from(f.look.warm),
                    hot: c_from(f.look.hot),
                    opacity: f.look.opacity,
                    glow: f.look.glow,
                    lit: f.look.lit,
                    gi_emit: f.look.gi_emit,
                    smoke_occlude: f.look.smoke_occlude,
                },
            }),
            trail_ticks: src.trail_ticks,
            ramp_lighting: src.ramp_lighting,
            reduce_flashes: src.reduce_flashes,
            wind: src.wind.into(),
            gust: src.gust,
            gust_length: src.gust_length,
            gust_speed: src.gust_speed,
            cycles: src.cycles.iter().map(|c| Cycle { ramp: c.ramp, speed: c.speed, reverse: c.reverse, blend: c.blend }).collect(),
            volumetrics: VolumetricSettings {
                enabled: src.volumetrics.enabled,
                steps: src.volumetrics.steps,
                density: src.volumetrics.density,
                dust_strength: src.volumetrics.dust_strength,
                dust_scale: src.volumetrics.dust_scale,
                dust_speed: src.volumetrics.dust_speed,
                bands: src.volumetrics.bands,
                sun_volumetric: src.volumetrics.sun_volumetric,
                moon_volumetric: src.volumetrics.moon_volumetric,
            },
            specular_strength: src.specular_strength,
            specular_shininess: src.specular_shininess,
            rim_strength: src.rim_strength,
            wet_gloss: src.wet_gloss,
            ao_strength: src.ao_strength,
            ao_radius: src.ao_radius,
            ao_bias: src.ao_bias.into(),
            screen_filters: ScreenFilters {
                crt_scanlines: src.screen_filters.crt_scanlines,
                crt_mask: src.screen_filters.crt_mask,
                crt_curvature: src.screen_filters.crt_curvature,
                chromatic_aberration: src.screen_filters.chromatic_aberration,
                vignette: src.screen_filters.vignette,
                affect_ui: src.screen_filters.affect_ui,
            },
            feedback: Feedback {
                decay: src.feedback.decay,
                zoom: src.feedback.zoom,
                center: src.feedback.center.into(),
                offset: src.feedback.offset.into(),
                threshold: src.feedback.threshold,
                tint: c_from(src.feedback.tint),
                world_locked: src.feedback.world_locked,
                blend: match src.feedback.blend {
                    FeedbackBlendSave::Max => FeedbackBlend::Max,
                    FeedbackBlendSave::Mix => FeedbackBlend::Mix,
                    FeedbackBlendSave::Add => FeedbackBlend::Add,
                },
            },
            clean_rotation: src.clean_rotation,
            fog: FogSettings {
                enabled: src.fog.enabled,
                unexplored_color: c_from(src.fog.unexplored_color),
                explored_tint: c_from(src.fog.explored_tint),
                explored_desaturate: src.fog.explored_desaturate,
                penetration: src.fog.penetration,
                soft_edge: src.fog.soft_edge,
            },
            liquid_waves: if src.liquid_waves.is_finite() { src.liquid_waves.max(0.0) } else { 0.0 },
        };
    }
}
