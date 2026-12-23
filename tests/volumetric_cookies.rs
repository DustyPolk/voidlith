//! Volumetric SDF god rays with atlas-backed Light Cookies (ADR-0001).

use voidlith::headless::{Headless, HeadlessGame};
use voidlith::prelude::*;
use voidlith::gfx::BufferView;
use std::f32::consts::FRAC_PI_2;
use std::path::{Path, PathBuf};

const W: u32 = 96;
const H: u32 = 96;

fn headless(atlas_page_size: u32, atlas_pages: u32) -> Headless {
    let cfg = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        atlas_page_size,
        atlas_pages,
        ..Default::default()
    };
    let mut h = Headless::new(cfg, 1).unwrap();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::BLACK;
    h.renderer.settings.sky_top = Color::BLACK;
    h.renderer.settings.sky_bottom = Color::BLACK;
    h.renderer.settings.volumetrics.dust_strength = 0.0;
    h
}

fn px(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i], img.2[i + 1], img.2[i + 2]]
}

fn luma(rgb: [u8; 3]) -> u32 {
    rgb[0] as u32 + rgb[1] as u32 + rgb[2] as u32
}

/// 16x16 stained-glass cookie:
/// - top-left: red opaque
/// - top-right: blue opaque
/// - bottom-left: green opaque
/// - bottom-right: transparent (alpha = 0, RGB = magenta to catch non-premultiplied bleed)
fn stained_glass_cookie(r: &mut Renderer) -> Sprite {
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = match (x < 8, y < 8) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 0, 255, 255],
                (true, false) => [0, 255, 0, 255],
                (false, false) => [255, 0, 255, 0],
            };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    r.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap()
}

#[test]
fn spot_and_point_volumetric_cookies_cast_coloured_shafts_and_no_cookie_is_bit_identical() {
    let mut h = headless(256, 4);
    let cookie = stained_glass_cookie(&mut h.renderer);
    let center = Vec2::new(48.0, 48.0);

    // 1. Baseline volumetric spot without cookie (R9 determinism & bit-identical check).
    let plain_spot = Light::spot(Vec2::new(48.0, 8.0), 80.0, Vec2::Y, 0.7)
        .edge(0.05)
        .color(Color::WHITE)
        .intensity(1.8)
        .shadow(Shadow::None)
        .volumetric(2.0);
    let render_both = |h: &mut Headless, light: Light| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(center);
            f.light(light);
        }
        h.render();
        (h.renderer.read_buffer(BufferView::Volumetrics), h.renderer.read_final())
    };

    let (base_vol_a, base_fin_a) = render_both(&mut h, plain_spot);
    let (base_vol_b, base_fin_b) = render_both(&mut h, plain_spot);
    assert_eq!(base_vol_a.2, base_vol_b.2, "plain volumetric buffer must be bit-identical");
    assert_eq!(base_fin_a.2, base_fin_b.2, "plain volumetric final image must be bit-identical");

    // Invalid sprite ID falls back cleanly to unmodulated volumetric shaft.
    let (invalid_vol, invalid_fin) = render_both(&mut h, plain_spot.cookie(Sprite(9999)));
    assert_eq!(invalid_vol.2, base_vol_a.2, "invalid cookie sprite must not alter volumetric buffer");
    assert_eq!(invalid_fin.2, base_fin_a.2, "invalid cookie sprite must not alter final output");

    // 2. Stained-glass Spot light cookie: near-left = red, near-right = blue, far-left = green, far-right = dark (alpha=0).
    let (spot_vol, spot_fin) = render_both(&mut h, plain_spot.cookie(cookie));
    for (label, img) in [("Volumetrics", &spot_vol), ("final", &spot_fin)] {
        let near_l = px(img, 38, 30);
        let near_r = px(img, 58, 30);
        let far_l = px(img, 36, 56);
        let far_r = px(img, 60, 56);
        assert!(near_l[0] > 90 && near_l[1] < 10 && near_l[2] < 10, "{label} spot near-left must be red: {near_l:?}");
        assert!(near_r[2] > 90 && near_r[0] < 10 && near_r[1] < 10, "{label} spot near-right must be blue: {near_r:?}");
        assert!(far_l[1] > 40 && far_l[0] < 10 && far_l[2] < 10, "{label} spot far-left must be green: {far_l:?}");
        assert_eq!(far_r, [0, 0, 0], "{label} spot far-right transparent pane must be dark: {far_r:?}");
    }

    // 3. Point light cookie: casts patterned radial volumetric glow, rotates cleanly, and darkens outside bounds.
    let base_point = Light::point(center, 44.0).color(Color::WHITE).intensity(1.8).shadow(Shadow::None).volumetric(2.0);
    let (pt_vol, pt_fin) = render_both(&mut h, base_point.cookie(cookie));
    for (label, img) in [("Volumetrics", &pt_vol), ("final", &pt_fin)] {
        let tl = px(img, 38, 38);
        let tr = px(img, 58, 38);
        let bl = px(img, 38, 58);
        let br = px(img, 58, 58);
        assert!(tl[0] > 90 && tl[1] < 10 && tl[2] < 10, "{label} point top-left must be red: {tl:?}");
        assert!(tr[2] > 90 && tr[0] < 10 && tr[1] < 10, "{label} point top-right must be blue: {tr:?}");
        assert!(bl[1] > 90 && bl[0] < 10 && bl[2] < 10, "{label} point bottom-left must be green: {bl:?}");
        assert_eq!(br, [0, 0, 0], "{label} point bottom-right transparent quadrant must be dark: {br:?}");
    }

    // Rotate +90 deg clockwise (+FRAC_PI_2): red moves top-left -> top-right, blue -> bottom-right, green -> top-left, dark -> bottom-left.
    let (rot_vol, _) = render_both(&mut h, base_point.cookie(cookie).cookie_angle(FRAC_PI_2));
    let r_tr = px(&rot_vol, 58, 38);
    let r_br = px(&rot_vol, 58, 58);
    let r_tl = px(&rot_vol, 38, 38);
    let r_bl = px(&rot_vol, 38, 58);
    assert!(r_tr[0] > 90 && r_tr[1] < 10 && r_tr[2] < 10, "rotated volumetric top-right must be red: {r_tr:?}");
    assert!(r_br[2] > 90 && r_br[0] < 10 && r_br[1] < 10, "rotated volumetric bottom-right must be blue: {r_br:?}");
    assert!(r_tl[1] > 90 && r_tl[0] < 10 && r_tl[2] < 10, "rotated volumetric top-left must be green: {r_tl:?}");
    assert_eq!(r_bl, [0, 0, 0], "rotated volumetric bottom-left must be dark: {r_bl:?}");

    // Sprite::WHITE (Sprite(0)) with cookie_scale(0.35) must crop the volumetric glow, proving 0 != sentinel.
    let (pt_plain_vol, _) = render_both(&mut h, base_point);
    let (pt_white_vol, _) = render_both(&mut h, base_point.cookie(Sprite::WHITE).cookie_scale(0.35));
    assert!(luma(px(&pt_plain_vol, 24, 48)) > 30, "plain point volumetric glow reaches x=24");
    assert!(luma(px(&pt_white_vol, 48, 48)) > 90, "Sprite::WHITE volumetric center stays bright");
    assert_eq!(px(&pt_white_vol, 24, 48), [0, 0, 0], "outside scaled Sprite::WHITE cookie bounds must be dark");
}

#[test]
fn directional_canopy_volumetric_cookie_tiles_scales_scrolls_and_respects_occluders() {
    let mut h = headless(256, 4);
    let center = Vec2::new(48.0, 48.0);

    // 16x16 canopy cookie: left half bright warm sunlight, right half dark foliage shadow.
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let color = if x < 8 { [255, 220, 140, 255] } else { [0, 0, 0, 255] };
            let i = ((y * 16 + x) * 4) as usize;
            rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    let canopy = h.renderer.add_sprite(16, 16, &rgba, None, (0, 0)).unwrap();

    // Solid roof slab to verify SDF occlusion composes with directional cookies.
    let roof_px = [60u8, 60, 70, 255].repeat(20 * 8);
    let roof = h.renderer.add_sprite(20, 8, &roof_px, None, (0, 0)).unwrap();

    let render_dir = |h: &mut Headless, light: Light, cam: Vec2, with_roof: bool| {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(cam);
            if with_roof {
                f.sprite(roof, Vec2::new(0.0, 8.0)).layer(10).casts_shadow();
            }
            f.light(light);
        }
        h.render();
        (h.renderer.read_buffer(BufferView::Volumetrics), h.renderer.read_final())
    };

    let base = Light::directional(Vec2::Y).color(Color::WHITE).intensity(1.4).shadow(Shadow::None).volumetric(1.8).cookie(canopy);
    let (default_vol, _) = render_dir(&mut h, base, center, false);
    let (zero_scale_vol, _) = render_dir(&mut h, base.cookie_scale(0.0), center, false);
    assert_eq!(default_vol.2, zero_scale_vol.2, "non-positive directional cookie_scale falls back to default 64 px");

    // Default 64 px period: x=16 bright, x=48 dark, x=80 bright (seamless wrap).
    assert!(luma(px(&default_vol, 16, 40)) > 150, "first canopy shaft bright: {:?}", px(&default_vol, 16, 40));
    assert_eq!(px(&default_vol, 48, 40), [0, 0, 0], "first canopy shadow dark");
    assert_eq!(px(&default_vol, 80, 40), px(&default_vol, 16, 40), "second tile wraps seamlessly");

    // cookie_scale(32.0) halves tile period: bright at x=8, 40, 72; dark at x=24, 56, 88.
    let (tiled_vol, tiled_fin) = render_dir(&mut h, base.cookie_scale(32.0), center, false);
    for (label, img) in [("Volumetrics", &tiled_vol), ("final", &tiled_fin)] {
        for x in [8u32, 40, 72] {
            let c = px(img, x, 40);
            assert!(c[0] > 80 && c[1] > 60 && c[0] > c[2], "{label} 32px warm shaft at x={x}: {c:?}");
        }
        for x in [24u32, 56, 88] {
            assert_eq!(px(img, x, 40), [0, 0, 0], "{label} 32px shadow gap at x={x}");
        }
    }

    // cookie_offset(16.0, 0.0) shifts canopy shafts by half a tile, inverting bright and dark columns.
    let (scrolled_vol, _) = render_dir(&mut h, base.cookie_scale(32.0).cookie_offset(Vec2::new(16.0, 0.0)), center, false);
    for x in [8u32, 40, 72] {
        assert_eq!(px(&scrolled_vol, x, 40), [0, 0, 0], "scrolled shadow gap at x={x}");
    }
    for x in [24u32, 56, 88] {
        assert!(luma(px(&scrolled_vol, x, 40)) > 150, "scrolled warm shaft at x={x}: {:?}", px(&scrolled_vol, x, 40));
    }

    // Camera scroll by +5 world pixels keeps directional cookie shafts world-anchored.
    let (shifted_vol, _) = render_dir(&mut h, base.cookie_scale(32.0), Vec2::new(53.0, 48.0), false);
    // World x=40 is screen x=40 at cam=48 and screen x=35 at cam=53; world x=56 is screen x=51.
    assert_eq!(px(&shifted_vol, 35, 40), px(&tiled_vol, 40, 40), "volumetric cookie must stay world-anchored across camera scroll");
    assert_eq!(px(&shifted_vol, 51, 40), [0, 0, 0], "volumetric cookie shadow gap must stay world-anchored");

    // Occluder roof at x=0..20 blocks the bright canopy shaft at x=8 while leaving x=40 lit.
    let (occluded_vol, _) = render_dir(&mut h, base.cookie_scale(32.0), center, true);
    assert_eq!(px(&occluded_vol, 8, 40), [0, 0, 0], "roof occluder must block volumetric cookie shaft underneath");
    assert!(luma(px(&occluded_vol, 40, 40)) > 150, "unoccluded canopy shaft at x=40 stays bright");
}

#[test]
fn volumetric_cookie_survives_atlas_page_growth_rebind_with_zero_neighbour_bleed() {
    let mut h = headless(64, 8);
    let center = Vec2::new(48.0, 48.0);

    // Render an initial volumetric frame while the atlas only has page 0.
    {
        let mut f = h.renderer.begin_frame();
        f.camera(center);
        f.light(Light::point(center, 40.0).color(Color::WHITE).intensity(1.5).shadow(Shadow::None).volumetric(2.0));
    }
    h.render();

    // Fill page 0 with red 32x32 sprites so subsequent sprites allocate on page 1+.
    let red32 = [255u8, 0, 0, 255].repeat(32 * 32);
    for _ in 0..4 {
        h.renderer.add_sprite(32, 32, &red32, None, (0, 0)).unwrap();
    }

    // Pack bright magenta and white sprites immediately around a dark-bordered green cookie on page 1+.
    let magenta = [255u8, 0, 255, 255].repeat(16 * 16);
    let white = [255u8, 255, 255, 255].repeat(16 * 16);
    let mut green_cookie_rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let inside = (3..13).contains(&x) && (3..13).contains(&y);
            let color = if inside { [0, 255, 0, 255] } else { [0, 0, 0, 255] };
            let i = ((y * 16 + x) * 4) as usize;
            green_cookie_rgba[i..i + 4].copy_from_slice(&color);
        }
    }
    let _left = h.renderer.add_sprite(16, 16, &magenta, None, (0, 0)).unwrap();
    let cookie = h.renderer.add_sprite(16, 16, &green_cookie_rgba, None, (0, 0)).unwrap();
    let _right = h.renderer.add_sprite(16, 16, &white, None, (0, 0)).unwrap();
    let _below_a = h.renderer.add_sprite(16, 16, &magenta, None, (0, 0)).unwrap();
    let _below_b = h.renderer.add_sprite(16, 16, &white, None, (0, 0)).unwrap();

    // Test Point (clamped), Spot (clamped), and Directional (wrapped) on the grown atlas page.
    // Keep peak HDR scatter <= 1.0 so `soft_clip` does not roll pure green toward white.
    for (kind, light) in [
        (
            "point",
            Light::point(center, 44.0).color(Color::WHITE).intensity(1.0).shadow(Shadow::None).volumetric(1.4).cookie(cookie),
        ),
        (
            "spot",
            Light::spot(Vec2::new(48.0, 8.0), 80.0, Vec2::Y, 0.7)
                .edge(0.05)
                .color(Color::WHITE)
                .intensity(1.0)
                .shadow(Shadow::None)
                .volumetric(1.4)
                .cookie(cookie),
        ),
        (
            "directional",
            Light::directional(Vec2::Y)
                .color(Color::WHITE)
                .intensity(1.0)
                .shadow(Shadow::None)
                .volumetric(1.8)
                .cookie(cookie)
                .cookie_scale(32.0),
        ),
    ] {
        {
            let mut f = h.renderer.begin_frame();
            f.camera(center);
            f.light(light);
        }
        h.render();
        let vol = h.renderer.read_buffer(BufferView::Volumetrics);
        let mut max_g = 0u8;
        for y in 0..H {
            for x in 0..W {
                let c = px(&vol, x, y);
                assert_eq!((c[0], c[2]), (0, 0), "{kind} neighbour/page bleed at ({x}, {y}): {c:?}");
                max_g = max_g.max(c[1]);
            }
        }
        assert!(max_g > 90, "{kind} green cookie on grown page must project brightly: max_g={max_g}");
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn copy_engine_shaders(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("voidlith-vol-cookies-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            if entry.path().extension().is_some_and(|e| e == "wgsl") {
                std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
            }
        }
        Self(dir)
    }

    fn edit(&self, name: &str, from: &str, to: &str) {
        let path = self.0.join(name);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{name} missing {from:?}");
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn placed_volumetric_light_with_cookie_and_shader_hot_reload_work_cleanly() {
    let dir = TempDir::copy_engine_shaders("reload");
    thread_local! {
        static SHADER_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    }
    SHADER_DIR.with(|d| *d.borrow_mut() = Some(dir.0.clone()));

    #[derive(Clone)]
    struct HotVolCookieGame;

    impl HotVolCookieGame {
        fn init(ctx: &mut Ctx) -> Self {
            ctx.hot_reload.enabled = true;
            let shader_dir = SHADER_DIR.with(|d| d.borrow().clone());
            ctx.gfx.set_engine_shader_dir(shader_dir);
            ctx.gfx.settings.lighting = true;
            ctx.gfx.settings.ambient = Color::BLACK;
            (ctx.gfx.settings.sky_top, ctx.gfx.settings.sky_bottom) = (Color::BLACK, Color::BLACK);
            ctx.gfx.settings.volumetrics.dust_strength = 0.0;
            let green = [0u8, 255, 0, 255].repeat(8 * 8);
            let cookie = ctx.gfx.add_sprite(8, 8, &green, None, (0, 0)).unwrap();
            ctx.lights
                .place(
                    Light::point(Vec2::new(48.0, 48.0), 44.0)
                        .color(Color::WHITE)
                        .intensity(1.0)
                        .shadow(Shadow::None)
                        .volumetric(1.4)
                        .cookie(cookie),
                )
                .unwrap();
            HotVolCookieGame
        }
    }

    impl Game for HotVolCookieGame {
        fn update(&mut self, _: &mut Ctx) {}
        fn draw(&self, f: &mut Frame) {
            f.camera(Vec2::new(48.0, 48.0));
        }
    }

    let mut cfg = Config::new("hot_vol_cookie");
    cfg.gfx = GfxConfig {
        virtual_size: (W, H),
        guard: 8,
        max_sprites: 128,
        max_particles: 64,
        ..Default::default()
    };
    let mut h = HeadlessGame::new(&cfg, 1, HotVolCookieGame::init).unwrap();
    h.step();
    let before = px(&h.engine.renderer.read_buffer(BufferView::Volumetrics), 48, 48);
    assert!(
        before[1] > 100 && before[0] < 10 && before[2] < 10,
        "before reload placed volumetric cookie should be green: {before:?}"
    );

    // 1. Edit `light_cookie.wgsl`: swizzle `.grb` on clamped sample -> green becomes red in volumetrics.
    dir.edit("light_cookie.wgsl", "return mix(c0, c1, f.y);", "return mix(c0, c1, f.y).grb;");
    for _ in 0..31 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "light_cookie reload errors: {:?}", h.engine.renderer.shader_errors());
    let after_cookie = px(&h.engine.renderer.read_buffer(BufferView::Volumetrics), 48, 48);
    assert!(
        after_cookie[0] > 100 && after_cookie[1] < 10 && after_cookie[2] < 10,
        "after light_cookie.wgsl reload should swizzle green -> red: {after_cookie:?}"
    );

    // 2. Edit `volumetrics.wgsl`: swizzle `.gbr` on `lcolor *= ck;` -> red becomes blue.
    dir.edit(
        "volumetrics.wgsl",
        "lcolor *= ck;\n                }\n            }\n            let vis = march_local",
        "lcolor *= ck.gbr;\n                }\n            }\n            let vis = march_local",
    );
    for _ in 0..31 {
        h.step();
    }
    assert!(h.engine.renderer.shader_errors().is_empty(), "volumetrics reload errors: {:?}", h.engine.renderer.shader_errors());
    let after_vol = px(&h.engine.renderer.read_buffer(BufferView::Volumetrics), 48, 48);
    assert!(
        after_vol[2] > 100 && after_vol[0] < 10 && after_vol[1] < 10,
        "after volumetrics.wgsl reload should swizzle red -> blue: {after_vol:?}"
    );
}
