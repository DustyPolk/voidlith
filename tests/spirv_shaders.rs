//! Integration tests for the build-time SPIR-V shader adapter (`gfx-precompiled-spirv`).
//!
//! Works under default features (WGSL adapter), `--all-features` (SPIR-V passthrough + WGSL
//! parity comparison), and minimal SPIR-V builds (`--no-default-features --features
//! "wgpu-vulkan,gfx-precompiled-spirv"`).

use voidlith::gfx::LayerCfg;
use voidlith::gfx::font::Align;
use voidlith::gfx::translucent::Blend;
use voidlith::gfx::paint::Paint;
use voidlith::gfx::particles::{ParticleKind, ParticleRamp, ParticleRampStop};
use voidlith::gfx::{Burst, RichTextStyle};
use voidlith::headless::Headless;
use voidlith::prelude::*;
use voidlith::sim::push::PushField;

fn test_cfg() -> GfxConfig {
    GfxConfig {
        virtual_size: (96, 64),
        guard: 8,
        max_sprites: 256,
        max_particles: 256,
        ..Default::default()
    }
}

fn setup_rich_scene(renderer: &mut Renderer, with_palette: bool) {
    let s = renderer.add_sprite(8, 8, &[210u8, 150, 90, 255].repeat(64), None, (4, 4)).unwrap();
    let s2 = renderer.add_sprite(6, 6, &[80u8, 180, 230, 200].repeat(36), None, (3, 3)).unwrap();

    renderer.settings.lighting = true;
    renderer.settings.ao_strength = 0.4;
    renderer.settings.clean_rotation = true;
    renderer.settings.bloom = 0.25;
    renderer.set_layer(2, LayerCfg { parallax: Vec2::ONE, y_sort: false, paint: 1 });
    renderer.paint(1, Paint::sprite(s, Vec2::new(40.0, 34.0)));

    let ramp = ParticleRamp::two(
        ParticleRampStop::new(Color::rgb8(255, 220, 120), 0.0).emissive(1.5),
        ParticleRampStop::new(Color::rgb8(200, 80, 40), 1.0),
    );
    renderer.particles.set_kind(1, ParticleKind { ramp: Some(ramp), ..Default::default() });

    let mut pushes = PushField::new();
    pushes.wake(Vec2::new(48.0, 32.0), Vec2::new(4.0, 0.0), 16.0, 12.0);

    if with_palette {
        renderer.set_palette(Some(Palette::from_hex(&[0x101018, 0x3a2c44, 0x705038, 0xb08050, 0xd8a060, 0xfff0c0])));
    }

    let font = renderer.small_font();
    {
        let mut f = renderer.begin_frame();
        f.camera(Vec2::new(48.0, 32.0));
        f.push_field(&pushes);
        f.sprite(s, Vec2::new(48.0, 32.0))
            .layer(2)
            .rotate(0.4)
            .sway(1.0)
            .contact_shadow(0.5);
        f.sprite(s2, Vec2::new(56.0, 30.0))
            .layer(3)
            .translucent(Blend::Alpha);
        f.circle(Vec2::new(30.0, 24.0), 6.0, Color::rgb8(180, 220, 100)).layer(2);
        f.light(Light::point(Vec2::new(40.0, 28.0), 48.0).color(Color::rgb8(255, 230, 190)));
        f.burst(Burst::new(Vec2::new(48.0, 32.0), 16).kind(1));
        f.distort_ring(Vec2::new(48.0, 32.0), 12.0, 3.0, 1.5);
        f.ui_rich_text_box(font, Vec2::new(4.0, 4.0), 80.0, Align::Left, "{color:ffd080}SPIRV", RichTextStyle::default());
    }
    renderer.sim_steps = 1;
}

#[test]
fn spirv_adapter_status_and_rendering_match_feature_configuration() {
    let mut h = Headless::new(test_cfg(), 2).unwrap();
    let on_vulkan = h.renderer.gpu.info.backend == wgpu::Backend::Vulkan;
    if cfg!(feature = "gfx-precompiled-spirv") && on_vulkan {
        assert!(h.renderer.uses_precompiled_spirv(), "Vulkan build with gfx-precompiled-spirv must use SPIR-V passthrough");
    } else if !cfg!(feature = "gfx-precompiled-spirv") {
        assert!(!h.renderer.uses_precompiled_spirv(), "default WGSL build must not use SPIR-V passthrough");
    }

    setup_rich_scene(&mut h.renderer, false);
    h.render();
    let (_, _, rgba) = h.renderer.read_final();
    assert_eq!(rgba.len(), (96 * 64 * 4) as usize);
    let lit = rgba.chunks_exact(4).filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0).count();
    assert!(lit > 100, "expected rich lit scene pixels, got {lit}");
}

#[cfg(all(feature = "gfx-precompiled-spirv", feature = "wgpu-wgsl"))]
#[test]
fn spirv_passthrough_matches_wgsl_adapter_pixel_for_pixel() {
    use voidlith::gfx::gpu::Gpu;

    let make_wgsl = || {
        let mut gpu = Gpu::headless().unwrap();
        assert_eq!(gpu.info.backend, wgpu::Backend::Vulkan, "expected Vulkan backend for SPIR-V parity test");
        gpu.disable_precompiled_spirv();
        let cfg = test_cfg();
        let out_size = (cfg.virtual_size.0 * 2, cfg.virtual_size.1 * 2);
        let out = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("wgsl parity output"),
            size: wgpu::Extent3d { width: out_size.0, height: out_size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let out_view = out.create_view(&Default::default());
        let renderer = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        assert!(!renderer.uses_precompiled_spirv());
        (renderer, out, out_view, out_size)
    };

    for with_palette in [false, true] {
        let mut h_spv = Headless::new(test_cfg(), 2).unwrap();
        assert!(h_spv.renderer.uses_precompiled_spirv());
        setup_rich_scene(&mut h_spv.renderer, with_palette);
        h_spv.render();
        let final_spv = h_spv.renderer.read_final().2;
        let out_px_spv = h_spv.read_output().2;

        let (mut r_wgsl, out_wgsl, view_wgsl, size_wgsl) = make_wgsl();
        setup_rich_scene(&mut r_wgsl, with_palette);
        r_wgsl.render(&view_wgsl, size_wgsl, &h_spv.world);
        let final_wgsl = r_wgsl.read_final().2;
        let out_px_wgsl = r_wgsl.gpu.read_rgba8(&out_wgsl);

        let max_final_diff = final_spv.iter().zip(&final_wgsl).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
        let max_out_diff = out_px_spv.iter().zip(&out_px_wgsl).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
        assert!(
            max_final_diff <= 1,
            "SPIR-V vs WGSL final target mismatch (with_palette={with_palette}): max_diff={max_final_diff}"
        );
        assert!(
            max_out_diff <= 1,
            "SPIR-V vs WGSL upscaled output mismatch (with_palette={with_palette}): max_diff={max_out_diff}"
        );
    }
}

#[cfg(all(
    feature = "gfx-precompiled-spirv",
    feature = "wgpu-wgsl",
    feature = "gfx-gi",
    feature = "gfx-fluid",
    feature = "gfx-water",
    feature = "gfx-fog",
    feature = "gfx-volumetrics",
    feature = "gfx-trails",
    feature = "gfx-feedback",
    feature = "gfx-world-mirrors",
    feature = "sim-world",
    feature = "gfx-inspect",
    feature = "gfx-palette-regions",
    feature = "debug-overlay",
))]
#[test]
fn spirv_optional_passes_compile_and_match_wgsl_pixel_for_pixel() {
    use voidlith::gfx::BufferView;
    use voidlith::gfx::fluid::FluidSettings;
    use voidlith::gfx::fog::{FogSettings, FogViewer};
    use voidlith::gfx::gpu::Gpu;
    use voidlith::gfx::{Feedback, Gi};

    let run = |use_spirv: bool| {
        let mut gpu = Gpu::headless().unwrap();
        assert_eq!(gpu.info.backend, wgpu::Backend::Vulkan);
        if !use_spirv {
            gpu.disable_precompiled_spirv();
        }
        let cfg = test_cfg();
        let out_size = (cfg.virtual_size.0 * 2, cfg.virtual_size.1 * 2);
        let out = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("optional parity output"),
            size: wgpu::Extent3d { width: out_size.0, height: out_size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let out_view = out.create_view(&Default::default());
        let mut r = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        assert_eq!(r.uses_precompiled_spirv(), use_spirv);

        let s = r.add_sprite(8, 8, &[200u8, 160, 110, 255].repeat(64), None, (4, 4)).unwrap();
        let mut world = voidlith::world::World::new();
        world.create_terrain(32, 32, Vec2::new(8.0, 28.0), 1);
        world.solids.add_box(IVec2::new(16, 16), UVec2::new(10, 10)).unwrap();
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
        world.add_tilemap(Vec2::new(40.0, 20.0), (4, 4), (8, 8), vec![layer], Vec::new());

        let alt = r.register_palette(Palette::from_hex(&[0x101018, 0x7090b0, 0xd0e0ff])).unwrap();
        r.settings.lighting = true;
        r.settings.gi = Gi::radiance_cascades();
        r.settings.fluid = Some(FluidSettings::default());
        r.settings.fog = FogSettings::on();
        r.settings.trail_ticks = 6.0;
        r.settings.feedback = Feedback::echo(0.5);
        r.settings.bloom = 0.2;

        let font = r.small_font();
        for _ in 0..2 {
            let mut f = r.begin_frame();
            f.camera(Vec2::new(48.0, 32.0));
            f.sprite(s, Vec2::new(48.0, 32.0)).layer(2).emissive(1.2).trail(1.0);
            f.light(Light::point(Vec2::new(48.0, 24.0), 42.0).volumetric(0.8));
            f.water(Vec2::new(16.0, 42.0), Vec2::new(64.0, 16.0));
            f.fog_viewer(FogViewer::circle(Vec2::new(48.0, 32.0), 36.0));
            f.fluid_emit(Vec2::new(48.0, 32.0), [1.0, 0.5, 0.0, 0.0], 8.0);
            f.palette_circle(Vec2::new(48.0, 32.0), 20.0, alt);
            f.palette_mask(s, Vec2::new(60.0, 32.0), alt);
            f.debug_rect(Vec2::new(4.0, 4.0), Vec2::new(16.0, 8.0), Color::rgb8(255, 80, 80));
            f.debug_text(font, Vec2::new(4.0, 16.0), "DBG", Color::rgb8(255, 255, 255));
            drop(f);
            r.render(&out_view, out_size, &world);
        }

        let (_, _, inspect_px) = r.read_buffer(BufferView::Albedo);
        let out_px = r.gpu.read_rgba8(&out);
        (out_px, inspect_px)
    };

    let (out_spv, insp_spv) = run(true);
    let (out_wgsl, insp_wgsl) = run(false);

    let max_out_diff = out_spv.iter().zip(&out_wgsl).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
    let max_insp_diff = insp_spv.iter().zip(&insp_wgsl).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
    assert!(max_out_diff <= 1, "optional passes SPIR-V vs WGSL output mismatch: max_diff={max_out_diff}");
    assert!(max_insp_diff <= 1, "optional passes SPIR-V vs WGSL inspect mismatch: max_diff={max_insp_diff}");
}

#[cfg(all(feature = "gfx-precompiled-spirv", feature = "wgpu-wgsl"))]
#[test]
fn spirv_passthrough_reduces_pipeline_startup_time_vs_wgsl() {
    use voidlith::gfx::gpu::Gpu;
    use std::time::Instant;

    let measure = |use_spirv: bool| {
        let mut samples_ms = Vec::with_capacity(5);
        for _ in 0..5 {
            let mut gpu = Gpu::headless().unwrap();
            assert_eq!(gpu.info.backend, wgpu::Backend::Vulkan);
            if !use_spirv {
                gpu.disable_precompiled_spirv();
            }
            let cfg = GfxConfig::compact();
            let t0 = Instant::now();
            let r = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(r.uses_precompiled_spirv(), use_spirv);
            samples_ms.push(elapsed_ms);
        }
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        samples_ms
    };

    // Warm up driver shader cache once before timing.
    let _ = Renderer::new(Gpu::headless().unwrap(), GfxConfig::compact(), wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();

    let wgsl = measure(false);
    let spirv = measure(true);
    let wgsl_med = wgsl[wgsl.len() / 2];
    let spirv_med = spirv[spirv.len() / 2];
    eprintln!(
        "Renderer::new startup (5 runs): WGSL median={wgsl_med:.2} ms ({wgsl:.2?}) vs SPIR-V median={spirv_med:.2} ms ({spirv:.2?}), speedup={:.2}x",
        wgsl_med / spirv_med.max(0.001)
    );
    // Precompiled SPIR-V skips Naga WGSL parsing, validation, and SPIR-V codegen at startup.
    assert!(
        spirv_med < wgsl_med,
        "expected SPIR-V Renderer::new ({spirv_med:.2} ms) to be faster than WGSL ({wgsl_med:.2} ms)"
    );
}
