//! HD 2D hand-drawn renderer verification (1080p default, aspect-preserving Fit scaling,
//! sub-pixel motion, floating-point zoom, linear + mipmap filtering with zero neighbor bleed,
//! opt-in Nearest filtering, halo-free premultiplied alpha, sRGB round-trip, and 4096x4096 textures).

use voidlith::gfx::Scaling;
use voidlith::gfx::gpu::Gpu;
use voidlith::headless::Headless;
use voidlith::prelude::*;

fn px_rgb(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn render_to_size(r: &mut Renderer, world: &World, out_size: (u32, u32)) -> (u32, u32, Vec<u8>) {
    let target = r.gpu.tex("hd_out", out_size.0, out_size.1, wgpu::TextureFormat::Rgba8UnormSrgb);
    r.render(&target.view, out_size, world);
    (out_size.0, out_size.1, r.gpu.read_rgba8(&target.tex))
}

#[test]
fn default_config_and_settings_target_1080p_hd() {
    let gfx = GfxConfig::default();
    assert_eq!(gfx.virtual_size, (1920, 1080));
    assert_eq!(gfx.atlas_page_size, 4096);
    assert_eq!(gfx.atlas_pages, 2);

    let cfg = Config::new("HD Game");
    assert_eq!(cfg.window_scale, 1);
    assert_eq!(cfg.gfx.virtual_size, (1920, 1080));

    let settings = Settings::default();
    assert_eq!(settings.scaling, Scaling::Fit);
    assert!(!settings.pixel_snap);
    assert_eq!(settings.default_filter, TextureFilter::Linear);

    let retro_gfx = GfxConfig::pixel_art();
    assert_eq!(retro_gfx.virtual_size, (320, 180));
    assert_eq!(retro_gfx.atlas_page_size, 2048);

    let retro_settings = Settings::pixel_art();
    assert_eq!(retro_settings.scaling, Scaling::Integer);
    assert!(retro_settings.pixel_snap);
    assert_eq!(retro_settings.default_filter, TextureFilter::Nearest);
}

fn assert_look(settings: &Settings, want: &Settings, preset: &str) {
    assert_eq!(settings.scaling, want.scaling, "{preset} starts with its scaling");
    assert_eq!(settings.pixel_snap, want.pixel_snap, "{preset} starts with its pixel snap");
    assert_eq!(settings.default_filter, want.default_filter, "{preset} starts with its filter");
}

#[test]
fn a_renderer_starts_with_its_configs_look() {
    let fmt = wgpu::TextureFormat::Rgba8UnormSrgb;
    for (name, cfg, want) in [
        ("GfxConfig::default", GfxConfig::default(), Settings::default()),
        ("GfxConfig::pixel_art", GfxConfig::pixel_art(), Settings::pixel_art()),
        ("GfxConfig::compact", GfxConfig::compact(), Settings::pixel_art()),
    ] {
        let r = Renderer::new(Gpu::headless().unwrap(), cfg, fmt).unwrap();
        assert_look(&r.settings, &want, name);
    }
    assert_eq!(Settings::default().scaling, Scaling::Fit);
    assert_eq!(Settings::pixel_art().scaling, Scaling::Integer);
}

#[test]
fn config_pixel_art_sets_size_pages_look_and_window_and_keeps_the_rest() {
    let mut cfg = Config::new("Pixel Game");
    cfg.gfx.max_sprites = 77;
    cfg.gfx.max_lights = 9;
    cfg.gfx.atlas_pages = 3;
    let cfg = cfg.pixel_art(320, 180);
    assert_eq!(cfg.gfx.virtual_size, (320, 180));
    assert_eq!(cfg.gfx.atlas_page_size, GfxConfig::pixel_art().atlas_page_size);
    assert_look(&cfg.gfx.settings, &Settings::pixel_art(), "Config::pixel_art");
    assert_eq!((cfg.gfx.max_sprites, cfg.gfx.max_lights, cfg.gfx.atlas_pages), (77, 9, 3), "other gfx fields set before it are kept");
    assert_eq!(cfg.window_scale, 4, "a 320-wide game opens 1280 pixels wide");

    assert_eq!(Config::new("Wide").pixel_art(640, 360).window_scale, 2);
    assert_eq!(Config::new("Odd").pixel_art(400, 225).window_scale, 3);
    assert_eq!(Config::new("Big").pixel_art(1600, 900).window_scale, 1, "never below 1");
    assert_eq!(Config::new("Own").pixel_art(320, 180).window_scale(2).window_scale, 2, "a scale set after it wins");
}

#[test]
fn aspect_ratio_fit_scales_cleanly_across_resolutions() {
    let cfg = GfxConfig {
        virtual_size: (1920, 1080),
        guard: 32,
        atlas_page_size: 256,
        atlas_pages: 1,
        ..GfxConfig::headless_test((1920, 1080))
    };
    let gpu = Gpu::headless().unwrap();
    let mut r = Renderer::new(gpu, cfg, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
    let world = World::default();
    assert_eq!(r.settings.scaling, Scaling::Fit);

    let bg = r.add_sprite(4, 4, &[40, 80, 140, 255].repeat(16), None, (0, 0)).unwrap();
    let sq = r.add_sprite(4, 4, &[240, 200, 60, 255].repeat(16), None, (2, 2)).unwrap();

    let draw_scene = |r: &mut Renderer| {
        let mut f = r.begin_frame();
        f.camera(Vec2::new(960.0, 540.0));
        f.sprite(bg, Vec2::ZERO).scale(480.0, 270.0).layer(1);
        // 360x360 square centered in 1920x1080 (aspect 1:1 in world space).
        f.sprite(sq, Vec2::new(960.0, 540.0)).scale(90.0, 90.0).layer(2);
    };

    // 720p, 1080p, 1440p: 16:9 exact fit, zero letterbox/pillarbox.
    for (w, h) in [(1280u32, 720u32), (1920, 1080), (2560, 1440)] {
        draw_scene(&mut r);
        let out = render_to_size(&mut r, &world, (w, h));
        assert_eq!(px_rgb(&out, 4, 4), [40, 80, 140], "{w}x{h} corner should fill with scene");
        assert_eq!(px_rgb(&out, w / 2, h / 2), [240, 200, 60], "{w}x{h} center square");
    }

    // Ultrawide 2560x1080: black pillarbox bars on left (0..320) and right (2240..2560),
    // square stays 360x360 physical pixels (1:1 aspect ratio).
    draw_scene(&mut r);
    let uw = render_to_size(&mut r, &world, (2560, 1080));
    assert_eq!(px_rgb(&uw, 100, 540), [0, 0, 0], "ultrawide left pillarbox");
    assert_eq!(px_rgb(&uw, 2460, 540), [0, 0, 0], "ultrawide right pillarbox");
    assert_eq!(px_rgb(&uw, 340, 540), [40, 80, 140], "ultrawide inside active view");
    let sq_w = (0..2560).filter(|&x| px_rgb(&uw, x, 540)[0] > 200).count();
    let sq_h = (0..1080).filter(|&y| px_rgb(&uw, 1280, y)[0] > 200).count();
    assert!((sq_w as i32 - sq_h as i32).abs() <= 2, "ultrawide square distorted: {sq_w}x{sq_h}");

    // 4:3 1600x1200: black letterbox bars on top (0..150) and bottom (1050..1200),
    // square stays 1:1 physical aspect ratio.
    draw_scene(&mut r);
    let fb = render_to_size(&mut r, &world, (1600, 1200));
    assert_eq!(px_rgb(&fb, 800, 50), [0, 0, 0], "4:3 top letterbox");
    assert_eq!(px_rgb(&fb, 800, 1150), [0, 0, 0], "4:3 bottom letterbox");
    assert_eq!(px_rgb(&fb, 800, 180), [40, 80, 140], "4:3 inside active view");
    let sq_w = (0..1600).filter(|&x| px_rgb(&fb, x, 600)[0] > 200).count();
    let sq_h = (0..1200).filter(|&y| px_rgb(&fb, 800, y)[0] > 200).count();
    assert!((sq_w as i32 - sq_h as i32).abs() <= 2, "4:3 square distorted: {sq_w}x{sq_h}");
}

#[test]
fn sub_pixel_sprite_movement_and_camera_zoom_round_trip() {
    let mut h = Headless::new(GfxConfig::headless_test((128, 64)), 1).unwrap();
    assert!(!h.renderer.settings.pixel_snap);

    // 16x16 sprite: left half black, right half white, so shifting by 0.25/0.5/0.75 px
    // moves the internal seam smoothly across column x=28.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let i = (y * 16 + x) * 4;
            let v = if x < 8 { 0 } else { 255 };
            rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let seam = h.renderer.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap();

    let mut seam_luma = Vec::new();
    for step in [0.0f32, 0.25, 0.5, 0.75] {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(64.0, 32.0));
        f.sprite(seam, Vec2::new(20.0 + step, 24.0)).layer(1);
        h.render();
        let img = h.renderer.read_final();
        seam_luma.push(px_rgb(&img, 28, 32)[0]);
    }
    assert!(
        seam_luma[0] > seam_luma[1] && seam_luma[1] > seam_luma[2] && seam_luma[2] > seam_luma[3],
        "sub-pixel sprite shift must transition smoothly across the seam, got {seam_luma:?}"
    );

    // Floating-point camera zoom scales rendered world geometry and window_to_world matches.
    let box_sp = h.renderer.add_sprite(16, 16, &[255, 255, 255, 255].repeat(16 * 16), None, (8, 8)).unwrap();
    let measure_width = |h: &mut Headless, zoom: f32| -> usize {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(100.0, 50.0));
        f.camera_zoom(zoom);
        f.sprite(box_sp, Vec2::new(100.0, 50.0)).layer(1);
        h.render();
        // Verify window_to_world center & corners at this zoom.
        let center_w = h.renderer.window_to_world(Vec2::new(64.0, 32.0));
        assert!((center_w - Vec2::new(100.0, 50.0)).length() < 1e-3, "zoom {zoom}: center {center_w}");
        let tl_w = h.renderer.window_to_world(Vec2::ZERO);
        let expected_tl = Vec2::new(100.0, 50.0) - Vec2::new(64.0, 32.0) / zoom;
        assert!((tl_w - expected_tl).length() < 1e-3, "zoom {zoom}: top-left {tl_w} vs {expected_tl}");
        let img = h.renderer.read_final();
        (0..128).filter(|&x| px_rgb(&img, x, 32)[0] > 128).count()
    };

    let w_half = measure_width(&mut h, 0.5);
    let w_one = measure_width(&mut h, 1.0);
    let w_two = measure_width(&mut h, 2.0);
    assert!((w_half as i32 - 8).abs() <= 1, "0.5x zoom width {w_half}");
    assert!((w_one as i32 - 16).abs() <= 1, "1.0x zoom width {w_one}");
    assert!((w_two as i32 - 32).abs() <= 1, "2.0x zoom width {w_two}");
}

#[test]
fn mipmaps_minify_smoothly_without_neighbor_atlas_bleed() {
    let mut h = Headless::new(GfxConfig::headless_test((128, 128)), 1).unwrap();
    assert!(h.renderer.atlas.mip_level_count() >= 4);
    assert!(h.renderer.atlas.padding() >= 4);

    // Pack bright magenta and bright green neighbors immediately before and after a 64x64 1px checkerboard.
    let magenta = [255u8, 0, 255, 255].repeat(64 * 64);
    let green = [0u8, 255, 0, 255].repeat(64 * 64);
    let mut checker = vec![0u8; 64 * 64 * 4];
    for y in 0..64 {
        for x in 0..64 {
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            let i = (y * 64 + x) * 4;
            checker[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let _before = h.renderer.add_sprite(64, 64, &magenta, None, (0, 0)).unwrap();
    let target = h.renderer.add_sprite(64, 64, &checker, None, (32, 32)).unwrap();
    let _after = h.renderer.add_sprite(64, 64, &green, None, (0, 0)).unwrap();

    // Render at 0.25x zoom (64x64 sprite covers 16x16 screen pixels, hitting mip level 2).
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 64.0));
    f.camera_zoom(0.25);
    f.sprite(target, Vec2::new(64.0, 64.0)).layer(1);
    h.render();

    let img = h.renderer.read_final();
    let mut interior = Vec::new();
    for y in 58..70 {
        for x in 58..70 {
            let c = px_rgb(&img, x, y);
            // Neutral grey (linear 0.5 -> sRGB ~188), zero magenta/green bleed from atlas neighbors.
            assert!(c[0].abs_diff(c[1]) <= 2 && c[1].abs_diff(c[2]) <= 2, "neighbor atlas bleed at ({x},{y}): {c:?}");
            assert!((165..=210).contains(&c[0]), "expected smooth mip-averaged mid-grey at ({x},{y}), got {c:?}");
            interior.push(c[0]);
        }
    }
    let min_v = *interior.iter().min().unwrap();
    let max_v = *interior.iter().max().unwrap();
    assert!(max_v - min_v <= 6, "mipminified checkerboard should be uniform without aliasing: range {min_v}..={max_v}");
}

#[test]
fn opt_in_nearest_filter_coexists_with_linear_in_same_frame() {
    let mut h = Headless::new(GfxConfig::headless_test((128, 48)), 1).unwrap();

    // 4x4 sprite: left 2 columns pure red, right 2 columns pure blue.
    let mut rgba = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..4 {
            let i = (y * 4 + x) * 4;
            let c = if x < 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
            rgba[i..i + 4].copy_from_slice(&c);
        }
    }
    let linear_sp = h.renderer.add_sprite(4, 4, &rgba, None, (0, 0)).unwrap();
    let nearest_sp = h.renderer.add_sprite_with_filter(4, 4, &rgba, None, (0, 0), TextureFilter::Nearest).unwrap();
    assert_eq!(h.renderer.sprite_filter(linear_sp), TextureFilter::Linear);
    assert_eq!(h.renderer.sprite_filter(nearest_sp), TextureFilter::Nearest);

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 24.0));
    // Scale 4x (each sprite becomes 16x16): linear blends at seam, nearest stays sharp.
    f.sprite(linear_sp, Vec2::new(8.0, 16.0)).scale(4.0, 4.0).layer(1);
    f.sprite(nearest_sp, Vec2::new(40.0, 16.0)).scale(4.0, 4.0).layer(1);
    f.sprite(linear_sp, Vec2::new(72.0, 16.0)).scale(4.0, 4.0).nearest().layer(1);
    h.render();

    let img = h.renderer.read_final();
    let has_blend = |x0: u32, x1: u32| -> bool {
        (x0..x1).any(|x| {
            let c = px_rgb(&img, x, 24);
            c[0] > 30 && c[2] > 30
        })
    };
    assert!(has_blend(8, 24), "Linear sprite scaled 4x must blend smoothly across the red/blue seam");
    assert!(!has_blend(40, 56), "Per-sprite Nearest must stay crisp with zero intermediate purple pixels");
    assert!(!has_blend(72, 88), "Per-draw .nearest() override must stay crisp with zero intermediate purple pixels");
}

#[test]
fn premultiplied_alpha_eliminates_dark_halos_on_soft_edges() {
    let mut h = Headless::new(GfxConfig::headless_test((128, 128)), 1).unwrap();

    // Pure white disc with a wide anti-aliased soft-alpha fringe, transparent pixels [0, 0, 0, 0].
    let mut disc = vec![0u8; 64 * 64 * 4];
    for y in 0..64 {
        for x in 0..64 {
            let dx = x as f32 + 0.5 - 32.0;
            let dy = y as f32 + 0.5 - 32.0;
            let d = (dx * dx + dy * dy).sqrt();
            let a = ((24.0 - d) / 8.0).clamp(0.0, 1.0);
            let ab = (a * 255.0).round() as u8;
            let i = (y * 64 + x) * 4;
            if ab > 0 {
                disc[i..i + 4].copy_from_slice(&[255, 255, 255, ab]);
            }
        }
    }
    let white_bg = h.renderer.add_sprite(8, 8, &[255, 255, 255, 255].repeat(64), None, (0, 0)).unwrap();
    let soft_disc = h.renderer.add_sprite(64, 64, &disc, None, (32, 32)).unwrap();
    assert!(h.renderer.atlas.has_soft_alpha(soft_disc));

    // Draw white soft-edge disc over pure white background at fractional scale & rotation,
    // relying on automatic premultiplied soft-alpha blending (no manual .translucent()).
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(64.0, 64.0));
    f.sprite(white_bg, Vec2::ZERO).scale(16.0, 16.0).layer(1);
    f.sprite(soft_disc, Vec2::new(64.3, 64.7)).rotate(0.41).scale(1.37, 1.37).layer(2);
    h.render();

    let img = h.renderer.read_final();
    let mut min_channel = 255u8;
    for y in 16..112 {
        for x in 16..112 {
            let c = px_rgb(&img, x, y);
            min_channel = min_channel.min(c[0]).min(c[1]).min(c[2]);
        }
    }
    assert!(min_channel >= 252, "premultiplied alpha must leave white-on-white soft fringe pure white (no dark halo), min channel was {min_channel}");
}

#[test]
fn srgb_color_round_trip_is_accurate() {
    let mut h = Headless::new(GfxConfig::headless_test((96, 32)), 1).unwrap();
    let swatches = [[64u8, 128, 192], [230, 90, 45], [128, 128, 128]];
    let sprites: Vec<Sprite> = swatches
        .iter()
        .map(|&rgb| h.renderer.add_sprite(16, 16, &[rgb[0], rgb[1], rgb[2], 255].repeat(16 * 16), None, (0, 0)).unwrap())
        .collect();

    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(48.0, 16.0));
    for (i, &sp) in sprites.iter().enumerate() {
        f.sprite(sp, Vec2::new(8.0 + i as f32 * 28.0, 8.0)).layer(1);
    }
    h.render();

    let img = h.renderer.read_final();
    for (i, &want) in swatches.iter().enumerate() {
        let got = px_rgb(&img, 16 + i as u32 * 28, 16);
        let diff = got.iter().zip(want).map(|(&a, b)| a.abs_diff(b)).max().unwrap();
        assert!(diff <= 1, "swatch {i} sRGB round-trip drifted: got {got:?}, want {want:?}");
    }
}

#[test]
fn large_4096_texture_uploads_and_renders_cleanly() {
    let cfg = GfxConfig {
        virtual_size: (128, 128),
        guard: 8,
        atlas_page_size: 4096,
        atlas_pages: 2,
        ..GfxConfig::headless_test((128, 128))
    };
    let mut h = Headless::new(cfg, 1).unwrap();

    // 4096x4096 texture with four distinct solid quadrants (fits on page 1 at 0 padding).
    let mut big = vec![0u8; 4096 * 4096 * 4];
    for y in 0..4096usize {
        let row_off = y * 4096 * 4;
        let bottom = y >= 2048;
        let left_px: [u8; 4] = if bottom { [40, 60, 220, 255] } else { [220, 50, 50, 255] };
        let right_px: [u8; 4] = if bottom { [230, 210, 40, 255] } else { [40, 200, 70, 255] };
        for x in 0..2048 {
            big[row_off + x * 4..row_off + x * 4 + 4].copy_from_slice(&left_px);
        }
        for x in 2048..4096 {
            big[row_off + x * 4..row_off + x * 4 + 4].copy_from_slice(&right_px);
        }
    }
    let sp = h.renderer.add_sprite(4096, 4096, &big, None, (0, 0)).unwrap();
    assert_eq!(h.renderer.atlas.size(sp), (4096, 4096));

    // Sample all four quadrants by centering the camera at the 4096x4096 midpoint.
    let mut f = h.renderer.begin_frame();
    f.camera(Vec2::new(2048.0, 2048.0));
    f.sprite(sp, Vec2::ZERO).layer(1);
    h.render();

    let img = h.renderer.read_final();
    assert_eq!(px_rgb(&img, 16, 16), [220, 50, 50], "top-left quadrant");
    assert_eq!(px_rgb(&img, 112, 16), [40, 200, 70], "top-right quadrant");
    assert_eq!(px_rgb(&img, 16, 112), [40, 60, 220], "bottom-left quadrant");
    assert_eq!(px_rgb(&img, 112, 112), [230, 210, 40], "bottom-right quadrant");
}
