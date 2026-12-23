//! Integration tests for additive `gfx-*` pass feature gates.
//!
//! Designed to run cleanly under BOTH default features (all 12 `gfx-*` enabled) and minimal
//! features (`--no-default-features --features "wgpu-vulkan,wgpu-wgsl"`).

use voidlith::gfx::LayerCfg;
use voidlith::gfx::custom::{Buf, Stage};
use voidlith::gfx::font::Align;
use voidlith::gfx::paint::Paint;
use voidlith::gfx::particles::{ParticleKind, ParticleRamp, ParticleRampStop};
use voidlith::gfx::{Burst, RichTextStyle};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::push::PushField;

fn small_cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (96, 64),
        guard: 8,
        max_sprites: 256,
        max_particles: 256,
        ..Default::default()
    }
}

#[test]
fn compact_core_pipeline_renders_cleanly_with_or_without_optional_gfx_features() {
    let mut h = Headless::new(small_cfg(), 1).unwrap();
    let s = h.renderer.add_sprite(8, 8, &[210u8, 150, 90, 255].repeat(64), None, (4, 4)).unwrap();

    // Exercise core compact-preset features: lighting, Cavity AO, Contact Shadow, Clean Rotation,
    // Particle Burst + Ramp, Push Field sway, paint, bloom, distortion ring, Rich Text, and
    // palette quantization (which uses the palette_regions stub when gfx-palette-regions is off).
    h.renderer.settings.lighting = true;
    h.renderer.settings.ao_strength = 0.4;
    h.renderer.settings.clean_rotation = true;
    h.renderer.settings.bloom = 0.2;
    h.renderer.set_layer(2, LayerCfg { parallax: Vec2::ONE, y_sort: false, paint: 1 });
    h.renderer.paint(1, Paint::sprite(s, Vec2::new(48.0, 32.0)));

    let ramp = ParticleRamp::two(
        ParticleRampStop::new(Color::rgb8(255, 220, 120), 0.0).emissive(1.5),
        ParticleRampStop::new(Color::rgb8(200, 80, 40), 1.0),
    );
    h.renderer.particles.set_kind(1, ParticleKind { ramp: Some(ramp), ..Default::default() });

    let mut pushes = PushField::new();
    pushes.wake(Vec2::new(48.0, 32.0), Vec2::new(4.0, 0.0), 16.0, 12.0);

    let font = h.renderer.small_font();
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.push_field(&pushes);
        f.sprite(s, Vec2::new(48.0, 32.0))
            .layer(2)
            .rotate(0.4)
            .sway(1.0)
            .contact_shadow(0.5);
        f.light(Light::point(Vec2::new(40.0, 28.0), 48.0).color(Color::rgb8(255, 230, 190)));
        f.burst(Burst::new(Vec2::new(48.0, 32.0), 16).kind(1));
        f.distort_ring(Vec2::new(48.0, 32.0), 12.0, 3.0, 1.5);
        f.ui_rich_text_box(font, Vec2::new(4.0, 4.0), 80.0, Align::Left, "{color:ffd080}HI", RichTextStyle::default());
    }
    h.renderer.sim_steps = 1;
    h.render();

    // Verify rendered output contains visible non-black pixels in both true-color and quantized modes.
    let (w, h_px, rgba) = h.renderer.read_final();
    assert_eq!((w, h_px), (96, 64));
    let lit_pixels = rgba.chunks_exact(4).filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0).count();
    assert!(lit_pixels > 20, "expected lit core scene, got only {lit_pixels} non-black pixels");

    // Verify `composite.wgsl` + `quantize.wgsl` work with a default palette even without `gfx-palette-regions`.
    h.renderer.set_palette(Some(Palette::from_hex(&[0x101018, 0x705038, 0xd8a060, 0xfff0c0])));
    {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.sprite(s, Vec2::new(48.0, 32.0)).layer(2);
        f.light(Light::point(Vec2::new(40.0, 28.0), 48.0));
    }
    h.render();
    let (_, _, q_rgba) = h.renderer.read_final();
    let q_lit = q_rgba.chunks_exact(4).filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0).count();
    assert!(q_lit > 20, "expected quantized scene to render cleanly, got {q_lit} non-black pixels");
}

#[test]
fn disabled_optional_passes_allocate_no_gpu_resources_and_fail_gracefully() {
    let mut h = Headless::new(small_cfg(), 1).unwrap();
    let _s = h.renderer.add_sprite(8, 8, &[200u8, 160, 120, 255].repeat(64), None, (4, 4)).unwrap();

    // Custom passes & materials: must error cleanly when `gfx-custom-shaders` is off.
    let pass_res = h.renderer.custom_pass_wgsl(
        "noop.wgsl",
        "fn custom(in: PassIn) -> vec4f { return in.color; }",
        Stage::BeforeQuantize,
        &[Buf::History],
    );
    let mat_res = h.renderer.material_wgsl(
        "noop_mat.wgsl",
        "fn material(in: MaterialIn) -> MaterialOut { return standard(in); }",
    );
    if cfg!(feature = "gfx-custom-shaders") {
        assert!(pass_res.is_ok(), "custom pass should succeed when gfx-custom-shaders is enabled: {pass_res:?}");
        assert!(mat_res.is_ok(), "custom material should succeed when gfx-custom-shaders is enabled: {mat_res:?}");
    } else {
        assert!(pass_res.unwrap_err().contains("gfx-custom-shaders"));
        assert!(mat_res.unwrap_err().contains("gfx-custom-shaders"));
        assert_eq!(h.renderer.custom_pass_count(), 0);
        assert_eq!(h.renderer.material_count(), 0);
    }

    // Hot reload: no-op when `gfx-hot-reload` is off.
    if !cfg!(feature = "gfx-hot-reload") {
        let report = h.renderer.reload_shaders();
        assert!(report.reloaded.is_empty());
        assert!(report.errors.is_empty());
        assert!(h.renderer.engine_shader_dir().is_none());
    }

    // When ALL 12 optional pass features are disabled, activating every optional pass setting and
    // world mirror must add ZERO VRAM and ZERO compiled pipelines.
    #[cfg(not(any(
        feature = "gfx-gi",
        feature = "gfx-fluid",
        feature = "gfx-water",
        feature = "gfx-fog",
        feature = "gfx-volumetrics",
        feature = "gfx-trails",
        feature = "gfx-feedback",
        feature = "gfx-world-mirrors",
        feature = "gfx-custom-shaders",
        feature = "gfx-inspect",
        feature = "gfx-palette-regions",
    )))]
    {
        use voidlith::gfx::BufferView;
        use voidlith::gfx::fluid::FluidSettings;
        use voidlith::gfx::fog::{FogSettings, FogViewer};
        use voidlith::gfx::{Feedback, Gi};

        let s = _s;
        let v0 = h.renderer.render_target_vram_bytes();
        let p0 = h.renderer.compiled_pipeline_count();

        #[cfg(feature = "sim-world")]
        {
            h.world.create_terrain(32, 32, Vec2::ZERO, 1);
            h.world.solids.add_box(IVec2::new(4, 4), UVec2::new(8, 8)).unwrap();
            let layer = voidlith::world::tilemap::LayerDesc {
                name: "ground".into(),
                layer: 1,
                cells: vec![voidlith::world::tilemap::encode_cell(Some(s), 0, false); 16],
                visible: true,
                material: None,
                parallax: Vec2::ONE,
                offset: Vec2::ZERO,
                opacity: 1.0,
            };
            h.world.add_tilemap(Vec2::ZERO, (4, 4), (8, 8), vec![layer], Vec::new());
        }

        let alt = h.renderer.register_palette(Palette::from_hex(&[0x101018, 0xd0e0ff])).unwrap();
        h.renderer.settings.lighting = true;
        h.renderer.settings.gi = Gi::radiance_cascades();
        h.renderer.settings.fluid = Some(FluidSettings::default());
        h.renderer.settings.fog = FogSettings::on();
        h.renderer.settings.trail_ticks = 6.0;
        h.renderer.settings.feedback = Feedback::echo(0.5);
        h.renderer.settings.buffer_view = BufferView::Albedo;

        {
            let mut f = h.renderer.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(s, Vec2::new(48.0, 32.0)).layer(1).emissive(1.5).trail(1.0);
            f.light(Light::point(Vec2::new(48.0, 32.0), 40.0).volumetric(1.0));
            f.water(Vec2::new(16.0, 32.0), Vec2::new(64.0, 24.0));
            f.fog_viewer(FogViewer::circle(Vec2::new(48.0, 32.0), 32.0));
            f.fluid_emit(Vec2::new(48.0, 32.0), [1.0, 0.5, 0.0, 0.0], 8.0);
            f.palette_circle(Vec2::new(48.0, 32.0), 20.0, alt);
            f.palette_mask(s, Vec2::new(48.0, 32.0), alt);
        }
        h.render();

        assert_eq!(h.renderer.render_target_vram_bytes(), v0, "disabled optional passes must allocate 0 VRAM");
        assert_eq!(h.renderer.compiled_pipeline_count(), p0, "disabled optional passes must compile 0 pipelines");
        #[cfg(feature = "sim-world")]
        assert_eq!(h.renderer.moving_solids_in_view(&h.world), 0);

        let (bw, bh, black) = h.renderer.read_buffer(BufferView::Albedo);
        assert_eq!((bw, bh), (96, 64));
        assert!(black.chunks_exact(4).all(|px| px == [0, 0, 0, 255]), "disabled inspect must return opaque black");
    }
}
