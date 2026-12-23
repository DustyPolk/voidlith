//! Lazy optional GPU pass & target adapters + opt-in Atlas color-histogram tests.

use voidlith::gfx::BufferView;
use voidlith::gfx::fluid::FluidSettings;
use voidlith::gfx::fog::{FogSettings, FogViewer};
use voidlith::gfx::palette_regions::PaletteId;
use voidlith::gfx::raster::RasterPreset;
use voidlith::gfx::{DitherPattern, Feedback, Gi};
use voidlith::headless::Headless;
use voidlith::prelude::*;

const COMPACT_W: u32 = 960;
const COMPACT_H: u32 = 540;
const MIB: u64 = 1024 * 1024;

fn compact_cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (COMPACT_W, COMPACT_H),
        ..Default::default()
    }
}

fn small_cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (64, 36),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    }
}

#[test]
fn boot_skips_unused_optional_targets_and_pipelines_at_960x540() {
    let mut h = Headless::new(compact_cfg(), 1).unwrap();

    // Baseline before T5: 114.63 MiB render-target VRAM and 48 compiled pipelines (47 without debug-overlay).
    // With lazy optional targets & passes, boot must stay well under 53 MiB (~61.9+ MiB saved)
    // and compile at most 21 pipelines (~27+ fewer than 48).
    let boot_vram = h.renderer.render_target_vram_bytes();
    let boot_pipes = h.renderer.compiled_pipeline_count();
    assert!(
        boot_vram <= 53 * MIB,
        "expected <= 53 MiB render-target VRAM at boot (saving >= 61.6 MiB vs 114.6 MiB baseline), got {:.2} MiB ({boot_vram} bytes)",
        boot_vram as f64 / MIB as f64
    );
    assert!(
        boot_pipes <= 21,
        "expected <= 21 compiled pipelines at boot (saving >= 27 vs 48 baseline), got {boot_pipes}"
    );

    // Rendering a basic true-color sprite frame without optional passes must keep VRAM and pipeline counts flat.
    let s = h.renderer.add_sprite(8, 8, &[200u8, 120, 60, 255].repeat(64), None, (4, 4)).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(480.0, 270.0));
        f.sprite(s, Vec2::new(480.0, 270.0)).layer(4);
    }
    h.render();
    assert_eq!(h.renderer.render_target_vram_bytes(), boot_vram, "plain sprite frame must not materialize optional targets");
    assert_eq!(h.renderer.compiled_pipeline_count(), boot_pipes, "plain sprite frame must not compile optional pipelines");
}

#[test]
fn atlas_skips_color_histogram_when_track_palette_colors_is_false() {
    let mut cfg = small_cfg();
    cfg.track_palette_colors = false;
    let mut h = Headless::new(cfg, 1).unwrap();

    assert!(!h.renderer.atlas.tracks_colors());

    // Upload sprite with 2 opaque pixels (alpha 255, 128) and 2 transparent pixels (alpha 127, 0).
    let rgba = [
        10, 20, 30, 255,
        200, 50, 60, 128,
        99, 99, 99, 127,
        123, 234, 45, 0,
    ];
    let s = h.renderer.add_sprite(2, 2, &rgba, None, (0, 0)).unwrap();

    // Opaque texel count (for shatter) must still be accurate, while BTreeMap histogram stays empty.
    assert_eq!(h.renderer.atlas.opaque_texels(s), 2);
    assert!(h.renderer.atlas.color_counts().is_empty(), "color_counts must remain empty when track_palette_colors is false");
    let err = h.renderer.palette_from_assets(256).unwrap_err();
    assert!(err.contains("track_palette_colors"), "expected clear error mentioning track_palette_colors, got: {err}");

    // Replace and free must also keep histogram empty while updating opaque_texels.
    h.renderer.replace_sprite(s, 1, 1, &[255, 0, 0, 255], None, (0, 0)).unwrap();
    assert_eq!(h.renderer.atlas.opaque_texels(s), 1);
    assert!(h.renderer.atlas.color_counts().is_empty());
    assert!(h.renderer.free_sprite(s));
    assert!(h.renderer.atlas.color_counts().is_empty());
}

#[test]
fn optional_passes_materialize_cleanly_on_first_use() {
    let mut h = Headless::new(small_cfg(), 1).unwrap();
    let s = h.renderer.add_sprite(8, 8, &[220u8, 160, 90, 255].repeat(64), None, (4, 4)).unwrap();

    let v0 = h.renderer.render_target_vram_bytes();
    let p0 = h.renderer.compiled_pipeline_count();

    // 1. Activate GI
    h.renderer.settings.lighting = true;
    h.renderer.settings.gi = Gi::radiance_cascades();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1).emissive(1.5);
    }
    h.render();
    let v_gi = h.renderer.render_target_vram_bytes();
    let p_gi = h.renderer.compiled_pipeline_count();
    assert!(v_gi > v0, "GI must allocate its render targets on first use");
    assert!(p_gi >= p0 + 4, "GI must compile its 4 pipelines on first use");
    h.renderer.settings.gi = Gi::Off;

    // 2. Activate Trails
    h.renderer.settings.trail_ticks = 6.0;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1).trail(1.0);
    }
    h.render();
    let v_trails = h.renderer.render_target_vram_bytes();
    let p_trails = h.renderer.compiled_pipeline_count();
    assert!(v_trails > v_gi, "Trails must allocate its render targets on first use");
    assert_eq!(p_trails, p_gi + 1, "Trails must compile its pipeline on first use");
    h.renderer.settings.trail_ticks = 0.0;

    // 3. Activate Feedback (and FrameHistory)
    h.renderer.settings.feedback = Feedback::echo(0.5);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
    }
    h.render();
    let v_fb = h.renderer.render_target_vram_bytes();
    let p_fb = h.renderer.compiled_pipeline_count();
    assert!(v_fb > v_trails, "Feedback must allocate FrameHistory targets on first use");
    assert_eq!(p_fb, p_trails + 1, "Feedback must compile its pipeline on first use");
    h.renderer.settings.feedback = Feedback::off();

    // 4. Activate Volumetrics
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.light(Light::point(Vec2::new(32.0, 18.0), 40.0).volumetric(1.0));
    }
    h.render();
    let v_vol = h.renderer.render_target_vram_bytes();
    let p_vol = h.renderer.compiled_pipeline_count();
    assert!(v_vol > v_fb, "Volumetrics must allocate its target on first use");
    assert_eq!(p_vol, p_fb + 1, "Volumetrics must compile its pipeline on first use");

    // 5. Activate Water
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.water(Vec2::new(8.0, 16.0), Vec2::new(48.0, 16.0));
    }
    h.render();
    let p_water = h.renderer.compiled_pipeline_count();
    assert_eq!(p_water, p_vol + 1, "Water must compile its pipeline on first use");

    // 6. Activate Fog of War
    h.renderer.settings.fog = FogSettings::on();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.fog_viewer(FogViewer::circle(Vec2::new(32.0, 18.0), 30.0));
    }
    h.render();
    let v_fog = h.renderer.render_target_vram_bytes();
    let p_fog = h.renderer.compiled_pipeline_count();
    assert!(v_fog > v_vol, "Fog must allocate its mask + map targets on first use");
    assert_eq!(p_fog, p_water + 1, "Fog must compile its pipeline on first use");
    h.renderer.settings.fog.enabled = false;

    // 7. Activate Raster
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.raster(RasterPreset::wave(1.0, 8.0, 1.0));
    }
    h.render();
    let p_raster = h.renderer.compiled_pipeline_count();
    assert_eq!(p_raster, p_fog + 1, "Raster must compile its pipeline on first use");

    // 8. Activate PaletteMask + dither_hold + BlueNoise
    let alt = h.renderer.register_palette(Palette::from_hex(&[0x101018, 0xd0e0ff])).unwrap();
    h.renderer.set_palette(Some(Palette::from_hex(&[0x101018, 0xffd080])));
    h.renderer.settings.dither_hold = 0.02;
    h.renderer.settings.dither_pattern = DitherPattern::BlueNoise;
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.palette_mask(s, Vec2::new(32.0, 18.0), alt);
    }
    h.render();
    let v_pmask = h.renderer.render_target_vram_bytes();
    let p_pmask = h.renderer.compiled_pipeline_count();
    assert!(v_pmask > v_fog, "PaletteMask + choices + blue_noise must allocate on first use");
    assert_eq!(p_pmask, p_raster + 2, "PaletteMask + quant_hold must compile on first use");
    h.renderer.settings.dither_hold = 0.0;
    h.renderer.remove_palette(alt);
    h.renderer.set_palette(None);
    assert_ne!(alt, PaletteId::DEFAULT);

    // 9. Activate Fluid
    h.renderer.settings.fluid = Some(FluidSettings::default());
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.fluid_emit(Vec2::new(32.0, 18.0), [1.0, 0.5, 0.0, 0.0], 8.0);
    }
    h.render();
    let v_fluid = h.renderer.render_target_vram_bytes();
    let p_fluid = h.renderer.compiled_pipeline_count();
    assert!(v_fluid > v_pmask, "Fluid must allocate its grid targets on first use");
    assert_eq!(p_fluid, p_pmask + 10, "Fluid must compile its 10 pipelines on first use");
    h.renderer.settings.fluid = None;

    // 10. Activate Inspect via read_buffer(&self)
    let _img = h.renderer.read_buffer(BufferView::Albedo);
    let p_inspect = h.renderer.compiled_pipeline_count();
    assert_eq!(p_inspect, p_fluid + 1, "Inspect must compile its pipeline on first read_buffer");

    // 11. Activate World Mirrors (Terrain, MovingSolids, Tilemap)
    h.world.create_terrain(32, 32, Vec2::ZERO, 1);
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
    }
    h.render();
    let p_terrain = h.renderer.compiled_pipeline_count();
    assert_eq!(p_terrain, p_inspect + 1, "Terrain must compile its pipeline on first use");

    h.world.solids.add_box(IVec2::new(4, 4), UVec2::new(8, 8)).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
    }
    h.render();
    let p_solids = h.renderer.compiled_pipeline_count();
    assert_eq!(p_solids, p_terrain + 1, "MovingSolids must compile its pipeline on first use");

    let layer = voidlith::world::tilemap::LayerDesc {
        name: "ground".into(),
        layer: 1,
        cells: vec![voidlith::world::tilemap::encode_cell(Some(s), 0, false); 16],
        visible: true,
        material: None,
        parallax: Vec2::ONE,
        offset: Vec2::ZERO,
        opacity: 1.0,
        tint: [1.0; 4],
    };
    h.world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![layer], Vec::new());
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
    }
    h.render();
    let p_tilemap = h.renderer.compiled_pipeline_count();
    assert_eq!(p_tilemap, p_solids + 1, "Tilemap must compile its pipeline on first use");

    // 12. With every Optional Pass built, a saved `common.wgsl` (in every shader) rebuilds each
    // pass's pipelines and installs them into the same pass (ADR-0008).
    #[cfg(feature = "gfx-hot-reload")]
    {
        let dir = std::env::temp_dir().join(format!("voidlith-lazy-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for e in std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")).unwrap() {
            let e = e.unwrap();
            std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
        }
        h.renderer.set_engine_shader_dir(Some(dir.clone()));
        assert!(h.renderer.reload_shaders().reloaded.is_empty(), "a copy of the same text rebuilds nothing");
        let common = std::fs::read_to_string(dir.join("common.wgsl")).unwrap();
        std::fs::write(dir.join("common.wgsl"), format!("{common}\n// saved\n")).unwrap();
        let done = h.renderer.reload_shaders();
        assert!(done.errors.is_empty(), "{:?}", done.errors);
        assert!(done.reloaded.iter().any(|n| n.ends_with("common.wgsl")), "{:?}", done.reloaded);
        assert_eq!(h.renderer.compiled_pipeline_count(), p_tilemap, "a reload rebuilds the pipelines it had, no more and no fewer");
        h.render();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn compact_profile_saves_over_61_mib_vram_and_27_pipelines_at_boot() {
    let mut h = Headless::new(compact_cfg(), 1).unwrap();
    let boot_vram = h.renderer.render_target_vram_bytes();
    let boot_pipes = h.renderer.compiled_pipeline_count();
    let baseline_vram: u64 = 120_198_144; // 114.63 MiB measured before T5 at 960x540 (1024x604 internal)
    let baseline_pipes: usize = if cfg!(feature = "debug-overlay") { 48 } else { 47 };

    // Boot savings before any optional pass or bloom:
    let boot_vram_saved = baseline_vram - boot_vram;
    let boot_pipes_saved = baseline_pipes - boot_pipes;
    eprintln!(
        "[T5 metrics] boot VRAM: {:.2} MiB (saved {:.2} MiB vs 114.63 MiB), boot pipelines: {} (saved {} vs {})",
        boot_vram as f64 / MIB as f64,
        boot_vram_saved as f64 / MIB as f64,
        boot_pipes,
        boot_pipes_saved,
        baseline_pipes
    );
    assert!(boot_vram_saved >= 70 * MIB, "expected >= 70 MiB boot VRAM saved before bloom, got {:.2} MiB", boot_vram_saved as f64 / MIB as f64);
    assert!(boot_pipes_saved >= 28, "expected >= 28 fewer pipelines at boot, got {boot_pipes_saved}");

    // Even after activating bloom + contact shadows + distortion ring (full combat feature set),
    // VRAM savings must still be >= 61.9 MiB and unused optional passes must stay uncompiled.
    h.renderer.settings.lighting = true;
    h.renderer.settings.bloom = 0.18;
    let s = h.renderer.add_sprite(8, 8, &[200u8, 120, 60, 255].repeat(64), None, (4, 4)).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(480.0, 270.0));
        f.sprite(s, Vec2::new(480.0, 270.0)).layer(4).contact_shadow(0.5);
        f.distort_ring(Vec2::new(480.0, 270.0), 16.0, 4.0, 2.0);
    }
    h.render();
    let combat_vram = h.renderer.render_target_vram_bytes();
    let combat_pipes = h.renderer.compiled_pipeline_count();
    let combat_vram_saved = baseline_vram - combat_vram;
    eprintln!(
        "[T5 metrics] Compact-active VRAM: {:.2} MiB (saved {:.2} MiB), pipelines: {} (saved {} vs {})",
        combat_vram as f64 / MIB as f64,
        combat_vram_saved as f64 / MIB as f64,
        combat_pipes,
        baseline_pipes - combat_pipes,
        baseline_pipes
    );
    assert!(
        combat_vram_saved >= 61 * MIB,
        "expected >= 61 MiB VRAM saved even with bloom+distortion active, got {:.2} MiB",
        combat_vram_saved as f64 / MIB as f64
    );
    assert!(
        baseline_pipes - combat_pipes >= 24,
        "expected >= 24 fewer compiled pipelines even with bloom+contact_shadows+rings active, got {}",
        baseline_pipes - combat_pipes
    );
}

#[test]
fn custom_pass_history_and_engine_shader_reload_respect_laziness() {
    use voidlith::gfx::custom::{Buf, Stage};

    let mut h = Headless::new(small_cfg(), 1).unwrap();
    let v0 = h.renderer.render_target_vram_bytes();
    let p0 = h.renderer.compiled_pipeline_count();

    // Registering a custom pass that reads Buf::History must lazily materialize FrameHistory
    // without allocating unrelated optional passes (GI, Fog, Trails, etc.).
    let pass_id = h
        .renderer
        .custom_pass_wgsl(
            "hist_copy.wgsl",
            "fn custom(in: PassIn) -> vec4f { return vec4f(history_at(vec2i(in.scene)).rgb, 1.0); }",
            Stage::BeforeQuantize,
            &[Buf::History],
        )
        .unwrap();
    let v_after_pass = h.renderer.render_target_vram_bytes();
    let p_after_pass = h.renderer.compiled_pipeline_count();
    assert!(v_after_pass > v0, "Buf::History custom pass must allocate FrameHistory targets");
    assert_eq!(p_after_pass, p0 + 1, "only the custom pass pipeline should be added");

    // Materialize one optional pass (Raster) and verify engine shader reload preserves exact counts.
    let s = h.renderer.add_sprite(8, 8, &[200u8, 120, 60, 255].repeat(64), None, (4, 4)).unwrap();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(32.0, 18.0));
        f.sprite(s, Vec2::new(32.0, 18.0)).layer(1);
        f.raster(RasterPreset::wave(1.0, 8.0, 1.0));
        f.pass(pass_id);
    }
    h.render();
    let v_before_reload = h.renderer.render_target_vram_bytes();
    let p_before_reload = h.renderer.compiled_pipeline_count();
    assert_eq!(p_before_reload, p_after_pass + 1, "Raster pipeline should compile on first use");

    // Copy engine shaders into a temp dir, touch raster.wgsl, and reload: must succeed and NOT
    // eagerly compile unmaterialized optional passes.
    let tmp = std::env::temp_dir().join(format!("voidlith-t154-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for entry in std::fs::read_dir(&src_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().and_then(|e| e.to_str()) == Some("wgsl") {
            std::fs::copy(entry.path(), tmp.join(entry.file_name())).unwrap();
        }
    }
    h.renderer.set_engine_shader_dir(Some(tmp.clone()));
    let raster_path = tmp.join("raster.wgsl");
    let text = std::fs::read_to_string(&raster_path).unwrap();
    std::fs::write(&raster_path, format!("// reload test\n{text}")).unwrap();

    let report = h.renderer.reload_shaders();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(report.errors.is_empty(), "engine shader reload failed: {:?}", report.errors);
    assert_eq!(report.reloaded.len(), 1, "expected raster.wgsl reload: {:?}", report.reloaded);
    assert_eq!(
        h.renderer.render_target_vram_bytes(),
        v_before_reload,
        "engine shader reload must not allocate unmaterialized optional targets"
    );
    assert_eq!(
        h.renderer.compiled_pipeline_count(),
        p_before_reload,
        "engine shader reload must only rebuild materialized pipelines"
    );
}


