//! GPU rendering facade re-exported from `voidlith-gfx`.
//!
//! Colour cycling (`cycles`) and weather presentation (`weather_look`) live canonically under
//! `voidlith::world::{cycles, weather_look}` rather than being duplicated here.

pub use voidlith_gfx::{
    BufferView, Burst, BurstShape, Color, DitherAnchor, DitherPattern, Feedback, FeedbackBlend, FogSettings, FogViewer, Font, FontId, Frame, FrameMenu, GfxConfig, Gi, GrassLook, GrassSpring, GrassStats, InteractiveMenu, InteractiveMenuMut, KeyCaptureOutcome, LIGHT_TILE, LayerCfg, Light, LightKind, ListResult,
    MATERIAL_UNIFORM_BYTES, MAX_BURSTS, MAX_CASCADES, MAX_FOG_VIEWERS, MAX_INTERNAL_SIZE, MAX_MEADOWS, MAX_MENU_ITEMS, MAX_RAMP_STOPS, MAX_TEXT_ICONS, MAX_TILE_LIGHTS, MAX_TREAD_MARKS, MAX_TREADERS, MAX_UI_CLIP_DEPTH, MAX_UI_CLIPS, MeadowId, Menu, MenuDirection, MenuState, Palette, ParticleRamp,
    ParticleRampStop, RawSprite, Renderer, RichTextMetrics, RichTextStyle, RopeDraw, Scaling, ScreenFilters, Settings, Shadow, Sprite, SpriteSheetUnload, Sway, TextFieldResult, TextureFilter, UiStyle, atlas, batch, contact_shadow, custom,
    custom_material, feedback, film, fluid, fog, font, frame, frame_plan, gpu, grass, menu, paint, palette, palette_regions, panel, particles, primitives, raster, rich_text, sim_draw, timing, translucent, volumetrics, water,
};
#[cfg(feature = "save")]
pub use voidlith_gfx::{
    CycleSave, DitherAnchorSave, DitherPatternSave, FeedbackBlendSave, FeedbackSave, FluidLookSave, FluidSettingsSave, FogSettingsSave, GiSave, ScreenFiltersSave, SettingsSave,
    VolumetricSettingsSave, gpu_save, settings_save,
};
#[doc(hidden)]
pub use voidlith_gfx::Targets;
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub use voidlith_gfx::MAX_DEBUG_BOXES;
